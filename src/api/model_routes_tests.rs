//! A route change committed by another process sharing the HOME reaches every
//! inference entrance without a restart: conversation Runs, structured
//! interpretation and reply suggestions all resolve through the shared version.
use super::*;
use crate::ModelRoutes;
use crate::config::{Config, EventBusConfig};
use axum::{Json, Router, routing::post};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::{net::TcpListener, sync::Mutex};

// A model endpoint that records every request and answers the shape each
// caller expects: a JSON object for interpretation, text otherwise.
async fn endpoint() -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observed = seen.clone();
    let model = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(request): Json<Value>| {
            let observed = observed.clone();
            async move {
                observed.lock().await.push(request.clone());
                let content = if request["response_format"]["type"] == "json_object" {
                    "{\"ok\":true}"
                } else {
                    "done"
                };
                Json(json!({"id":"fixture","model":"fixture","choices":[{"index":0,"finish_reason":"stop",
                    "message":{"role":"assistant","content":content}}],
                    "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}))
            }
        }),
    );
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, model).await.unwrap() });
    (url, seen)
}

fn route(url: &str) -> Provider {
    Provider {
        base_url: url.into(),
        model: "fixture".into(),
        api_key_env: None,
        images: false,
        replay_reasoning: false,
        api_key: None,
    }
}

// Opens a process the way main() does: the seed is imported once and the
// in-memory copy starts from the committed version.
fn open_app(home: &Path, endpoint: &str) -> App {
    let catalog = crate::catalog::Catalog::open(home).unwrap();
    let db = crate::store::Store::open(home.join("state/loom.db")).unwrap();
    let mut seed = BTreeMap::new();
    seed.insert("chat".to_owned(), route(endpoint));
    db.import_model_routes(&seed).unwrap();
    let (version, routes) = db.load_model_routes().unwrap();
    let catalog = catalog.with_models(routes.keys().cloned());
    let cfg = Config {
        home: home.to_owned(),
        bind: String::new(),
        event_bus: EventBusConfig::Local,
        role: "all".into(),
        workers: 1,
        lease_seconds: 10,
        tokens: BTreeMap::new(),
        models: BTreeMap::new(),
        default_model: Some("chat".into()),
        max_rounds: Some(4),
        note_threshold: 16384,
        note_budget: 65536,
        notification_targets: Vec::new(),
        workspace_service: None,
    };
    App {
        cfg: Arc::new(cfg),
        db: db.with_catalog(catalog.clone()).unwrap(),
        catalog,
        http: reqwest::Client::new(),
        notes: Arc::new(context::NoteStore::new(home.to_owned())),
        ready: Default::default(),
        suggestion_slots: Arc::new(tokio::sync::Semaphore::new(1)),
        models: Arc::new(RwLock::new(ModelRoutes { version, routes })),
    }
}

async fn start_run(app: &App, agent: &Value, session: &str, content: &str) -> anyhow::Result<String> {
    let event = app.db.post_event("u", json!({"content":content}), None)?;
    let delivery = app.db.deliver(
        "u",
        event["id"].as_str().unwrap(),
        json!({"action":"start_run","target":{"session_id":session},"agent_snapshot":agent}),
        None,
    )?;
    let run_id = delivery["run_id"].as_str().unwrap().to_owned();
    let run = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let run = app.db.get("u", "run", &run_id).unwrap();
            if matches!(
                run["status"].as_str(),
                Some("completed" | "failed" | "cancelled" | "waiting")
            ) {
                break run;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("run did not settle");
    assert_eq!(run["status"], "completed", "{run}");
    Ok(run_id)
}

fn ok(result: ApiResult) -> anyhow::Result<Value> {
    result.map_err(|e| anyhow::anyhow!("{}: {}", e.0, e.1))
}

#[tokio::test]
async fn routes_committed_by_another_process_reach_every_inference_entrance() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let (first, first_seen) = endpoint().await;
    let (second, second_seen) = endpoint().await;
    let app = open_app(home.path(), &first);
    let agent = app
        .catalog
        .create_agent(
            "u",
            false,
            json!({"id":"reader","template":"standard","model":"chat"}),
        )
        .unwrap();
    let session = app.db.create_session("u", json!({"agent_id":"reader"}))?;
    let sid = session["id"].as_str().unwrap();
    let (stop, draining) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(crate::engine::worker(
        app.clone(),
        "routes-worker".into(),
        draining,
    ));

    // A conversation before the change reaches the first endpoint.
    start_run(&app, &agent, sid, "first").await?;
    assert_eq!(first_seen.lock().await.len(), 1);
    assert_eq!(second_seen.lock().await.len(), 0);

    // An API process sharing the HOME re-points `chat`. It has its own
    // connection; the worker gets no notification and is not restarted.
    let other = crate::store::Store::open(home.path().join("state/loom.db"))?;
    other.save_model_route("chat", &route(&second), None)?;

    start_run(&app, &agent, sid, "second").await?;
    assert_eq!(first_seen.lock().await.len(), 1);
    assert_eq!(second_seen.lock().await.len(), 1);

    // The API process refreshes before it handles a request.
    app.refresh_model_routes()?;
    let who: Identity = serde_json::from_value(json!({"owner":"u"}))?;
    let interpreted = ok(interpret::run(
        &app,
        &who,
        "reader",
        json!({"instruction":"classify","input":{"text":"record"}}),
    )
    .await)?;
    assert_eq!(interpreted["model"], "chat");
    assert_eq!(interpreted["output"], json!({"ok":true}));
    assert_eq!(second_seen.lock().await.len(), 2);

    let history = app.db.history("u", sid)?;
    let items = history.as_array().unwrap();
    let last = items.last().unwrap();
    assert_eq!(last["role"], "assistant");
    let sample = ok(suggestion(
        &app,
        &who,
        sid,
        &json!({"expected_version":items.len(),"after_reply_id":last["run_id"]}),
    )
    .await)?;
    assert_eq!(sample["suggestion"], "done", "{sample}");
    assert_eq!(second_seen.lock().await.len(), 3);
    assert_eq!(first_seen.lock().await.len(), 1);

    // The catalog that authorizes routes follows the same reload.
    let extra_user = app
        .catalog
        .create_agent(
            "u",
            false,
            json!({"id":"extra-reader","template":"standard","model":"extra"}),
        )
        .unwrap();
    assert!(!app.catalog.matter_model_allowed(&extra_user, "extra"));
    other.save_model_route("extra", &route(&second), None)?;
    assert!(app.refresh_model_routes()?);
    assert!(app.model_ids()?.contains(&"extra".to_owned()));
    assert!(app.catalog.matter_model_allowed(&extra_user, "extra"));
    other.delete_model_route("extra")?;
    assert!(app.refresh_model_routes()?);
    assert!(!app.model_ids()?.contains(&"extra".to_owned()));
    assert!(!app.catalog.matter_model_allowed(&extra_user, "extra"));

    stop.send_replace(true);
    tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .expect("worker kept claiming after shutdown")
        .unwrap();
    Ok(())
}
