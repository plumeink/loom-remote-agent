mod api;
mod attachments;
mod bus;
mod catalog;
mod chat;
mod config;
mod context;
mod database;
mod dispatch;
mod engine;
mod host_projection;
mod store;

use anyhow::Result;
use config::{Config, EventBusConfig, Provider};
use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
    time::Duration,
};
use store::StoreError;

// Compose uses SIGTERM. Keep the bus, lease renewals and meter client alive
// until the current step has reached its durable boundary.
async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = term.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

#[derive(Clone)]
pub struct App {
    cfg: Arc<Config>,
    db: store::Store,
    catalog: catalog::Catalog,
    http: reqwest::Client,
    notes: Arc<context::NoteStore>,
    ready: Arc<tokio::sync::Notify>,
    suggestion_slots: Arc<tokio::sync::Semaphore>,
    models: Arc<RwLock<ModelRoutes>>,
}

/// The routes a process loaded last from the shared state. `version` is the
/// committed change they belong to; API and worker processes compare it with
/// the shared version before resolving a route or reading the model catalog.
#[derive(Default)]
pub(crate) struct ModelRoutes {
    version: u64,
    routes: BTreeMap<String, Provider>,
}

const LOCK_POISONED: &str = "model route lock poisoned";

impl App {
    fn loaded_version(&self) -> Result<u64, StoreError> {
        self.models
            .read()
            .map(|loaded| loaded.version)
            .map_err(|_| StoreError::Storage(LOCK_POISONED.into()))
    }

    /// Loads route changes committed by any process sharing the HOME and
    /// reports whether the in-memory copy changed.
    pub(crate) fn refresh_model_routes(&self) -> Result<bool, StoreError> {
        let committed = self.db.model_routes_version()?;
        if self.loaded_version()? == committed {
            return Ok(false);
        }
        let (version, routes) = self.db.load_model_routes()?;
        let ids = {
            let mut loaded = self
                .models
                .write()
                .map_err(|_| StoreError::Storage(LOCK_POISONED.into()))?;
            // A concurrent reload may already hold a newer commit.
            if loaded.version >= version {
                return Ok(false);
            }
            loaded.version = version;
            loaded.routes = routes;
            loaded.routes.keys().cloned().collect::<Vec<_>>()
        };
        self.catalog
            .set_models(ids.into_iter())
            .map(|_| true)
            .map_err(StoreError::Storage)
    }

    pub(crate) fn model(&self, id: &str) -> Result<Option<Provider>, StoreError> {
        self.refresh_model_routes()?;
        let loaded = self
            .models
            .read()
            .map_err(|_| StoreError::Storage(LOCK_POISONED.into()))?;
        Ok(loaded.routes.get(id).cloned())
    }

    pub(crate) fn model_ids(&self) -> Result<Vec<String>, StoreError> {
        self.refresh_model_routes()?;
        self.models
            .read()
            .map(|loaded| loaded.routes.keys().cloned().collect())
            .map_err(|_| StoreError::Storage(LOCK_POISONED.into()))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    database::configure()?;
    let cfg = Arc::new(Config::load()?);
    let state = cfg.home.join("state");
    std::fs::create_dir_all(&state)?;
    let db = store::Store::open(state.join("loom.db"))?;
    db.import_model_routes(&cfg.models)?;
    let (version, routes) = db.load_model_routes()?;
    let catalog = catalog::Catalog::open(&cfg.home)
        .map_err(anyhow::Error::msg)?
        .with_models(routes.keys().cloned());
    let app = App {
        db: db.with_catalog(catalog.clone())?,
        catalog,
        notes: Arc::new(context::NoteStore::new(cfg.home.clone())),
        cfg: cfg.clone(),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(90))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        ready: Default::default(),
        suggestion_slots: Arc::new(tokio::sync::Semaphore::new(4)),
        models: Arc::new(RwLock::new(ModelRoutes { version, routes })),
    };
    let instance = uuid::Uuid::new_v4().simple().to_string();
    let bus: Arc<dyn bus::EventBus> = match &cfg.event_bus {
        EventBusConfig::Local => Arc::new(bus::LocalBus::new(app.db.clone())),
        EventBusConfig::Redis { url, stream } => {
            let stream = match stream {
                Some(name) => name.clone(),
                None => format!("loom:{}:events", app.db.instance_id()?),
            };
            Arc::new(bus::RedisBus::new(url, &stream)?)
        }
    };
    println!("loom-harness event bus: {}", cfg.event_bus.name());
    store::native::start(app.clone())?;
    let _bus = bus::spawn_bus(
        app.db.clone(),
        bus.clone(),
        instance.clone(),
        vec![bus::Subscription::runtime()],
    );
    let _plugins =
        bus::spawn_plugin_bus(app.db.clone(), bus, instance.clone(), app.catalog.clone());
    let (stop, draining) = tokio::sync::watch::channel(false);
    let mut steps = tokio::task::JoinSet::new();
    if cfg.role != "api" {
        chat::start(app.clone(), draining.clone());
        tokio::spawn(dispatch::wakeup_pump(app.clone()));
        tokio::spawn(dispatch::pump(app.clone(), dispatch::retry_schedule()?));
        for i in 0..cfg.workers {
            steps.spawn(engine::worker(
                app.clone(),
                format!("{instance}-{i}"),
                draining.clone(),
            ));
        }
    }
    let mut server = if cfg.role != "worker" {
        if let Err(error) = api::oi_connect::bootstrap_local(&app).await {
            eprintln!("Local OIS workspace setup failed: {error}");
        }
        tokio::spawn(app.catalog.clone().sync_oi_instances());
        let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
        println!("loom-harness listening on {}", listener.local_addr()?);
        let mut shutdown = draining.clone();
        tokio::spawn(async move {
            axum::serve(listener, api::router(app))
                .with_graceful_shutdown(async move {
                    let _ = shutdown.wait_for(|value| *value).await;
                })
                .await
        })
    } else {
        tokio::spawn(async move {
            let mut shutdown = draining;
            let _ = shutdown.wait_for(|value| *value).await;
            Ok(())
        })
    };
    tokio::select! {
        result = &mut server => return Ok(result??),
        result = shutdown_signal() => result?,
    }
    stop.send_replace(true);
    // Do not release a busy lease or re-admit an uncertain provider call.
    // If the orchestrator enforces a deadline, normal crash recovery applies.
    while let Some(done) = steps.join_next().await {
        done?;
    }
    // Long-lived WebUI event streams can reconnect to the other replica.
    if let Ok(result) = tokio::time::timeout(Duration::from_secs(3), server).await {
        result??;
    }
    Ok(())
}
