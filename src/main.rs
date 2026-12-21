mod api;
mod attachments;
mod bus;
mod catalog;
mod config;
mod context;
mod database;
mod dispatch;
mod engine;
mod host_projection;
mod store;

use anyhow::Result;
use config::{Config, EventBusConfig};
use config::Provider;
use std::{collections::BTreeMap, sync::{Arc, RwLock}, time::Duration};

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
    models: Arc<RwLock<BTreeMap<String, Provider>>>,
}

impl App {
    pub(crate) fn model(&self, id: &str) -> Option<Provider> {
        self.models.read().ok()?.get(id).cloned()
    }

    pub(crate) fn model_ids(&self) -> Vec<String> {
        self.models
            .read()
            .map(|routes| routes.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn replace_models(
        &self,
        routes: BTreeMap<String, Provider>,
    ) -> anyhow::Result<()> {
        {
            let mut current = self
                .models
                .write()
                .map_err(|_| anyhow::anyhow!("model route lock poisoned"))?;
            *current = routes;
        }
        self.catalog
            .set_models(self.model_ids().into_iter())
            .map_err(anyhow::Error::msg)
    }

    pub(crate) fn models(&self) -> BTreeMap<String, Provider> {
        self.models
            .read()
            .map(|routes| routes.clone())
            .unwrap_or_default()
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
    let mut routes = BTreeMap::new();
    for (id, mut provider, has_secret) in db.list_model_routes()? {
        if has_secret {
            provider.api_key = Some(db.model_route_secret(&id)?);
        }
        routes.insert(id, provider);
    }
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
        models: Arc::new(RwLock::new(routes)),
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
