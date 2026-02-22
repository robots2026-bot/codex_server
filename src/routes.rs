use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    response::sse::{Event, KeepAlive, Sse},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::convert::Infallible;
use std::path::{Path as StdPath, PathBuf};
use tokio::sync::mpsc;
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
use tower_http::services::ServeDir;

use crate::{
    AppState, db,
    error::AppError,
    models::{
        CreateConversationRequest, CreateConversationResponse, CreateInstanceRequest,
        InstanceStatus, ListRecordedConversationsResponse, ResumeConversationRequest,
        ResumeConversationResponse, SendMessageRequest, SendMessageResponse,
    },
};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/instances", get(list_instances).post(create_instance))
        .route("/api/fs/dirs", get(list_directories))
        .route("/api/instances/{id}", delete(delete_instance))
        .route("/api/instances/{id}/start", post(start_instance))
        .route("/api/instances/{id}/stop", post(stop_instance))
        .route(
            "/api/instances/{id}/conversations",
            post(create_conversation),
        )
        .route(
            "/api/instances/{id}/conversations/recorded",
            get(list_recorded_conversations),
        )
        .route(
            "/api/instances/{id}/conversations/resume",
            post(resume_conversation),
        )
        .route("/api/instances/{id}/message", post(send_message))
        .route(
            "/api/instances/{id}/message/stream",
            post(send_message_stream),
        )
        .layer(DefaultBodyLimit::max(25 * 1024 * 1024))
        .fallback_service(ServeDir::new("web").append_index_html_on_directories(true))
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}

#[derive(Debug, Deserialize)]
struct ListDirectoriesQuery {
    path: Option<String>,
}

#[derive(Debug, Serialize)]
struct DirectoryItem {
    name: String,
    path: String,
}

#[derive(Debug, Serialize)]
struct ListDirectoriesResponse {
    current: String,
    parent: Option<String>,
    dirs: Vec<DirectoryItem>,
}

async fn list_directories(
    Query(query): Query<ListDirectoriesQuery>,
) -> Result<Json<ListDirectoriesResponse>, AppError> {
    let base = resolve_browse_path(query.path.as_deref())?;
    let mut dirs: Vec<DirectoryItem> = std::fs::read_dir(&base)
        .map_err(|e| AppError::BadRequest(format!("cannot read directory: {e}")))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let ty = entry.file_type().ok()?;
            if !ty.is_dir() {
                return None;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path().to_string_lossy().to_string();
            Some(DirectoryItem { name, path })
        })
        .collect();
    dirs.sort_by_key(|d| d.name.to_ascii_lowercase());

    let parent = base.parent().map(|p| p.to_string_lossy().to_string());
    Ok(Json(ListDirectoriesResponse {
        current: base.to_string_lossy().to_string(),
        parent,
        dirs,
    }))
}

fn resolve_browse_path(raw: Option<&str>) -> Result<PathBuf, AppError> {
    let candidate = match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => std::env::current_dir().map_err(AppError::internal)?,
    };
    let absolute = if candidate.is_absolute() {
        candidate
    } else {
        std::env::current_dir()
            .map_err(AppError::internal)?
            .join(candidate)
    };
    let normalized = absolute
        .canonicalize()
        .map_err(|e| AppError::BadRequest(format!("invalid path: {e}")))?;
    if !normalized.is_dir() {
        return Err(AppError::BadRequest(
            "selected path is not a directory".to_string(),
        ));
    }
    Ok(normalized)
}

async fn list_instances(
    State(state): State<AppState>,
) -> Result<Json<Vec<InstanceStatus>>, AppError> {
    let instances = db::list_instances(&state.pool)
        .await
        .map_err(AppError::internal)?;
    let mut out = Vec::with_capacity(instances.len());
    for item in instances {
        let running = state.process_manager.get_running_info(&item.id).await;
        out.push(InstanceStatus {
            id: item.id,
            name: item.name,
            configured_port: opt_i64_to_u16(item.port).map_err(AppError::BadRequest)?,
            cwd: item.cwd,
            running: running.is_some(),
            pid: running.as_ref().map(|v| v.pid),
            ws_url: running.map(|v| v.ws_url),
            active_conversation_id: item.active_conversation_id,
        });
    }
    Ok(Json(out))
}

async fn create_instance(
    State(state): State<AppState>,
    Json(payload): Json<CreateInstanceRequest>,
) -> Result<Json<InstanceStatus>, AppError> {
    validate_instance_input(&payload)?;
    match db::insert_instance(&state.pool, &payload).await {
        Ok(created) => Ok(Json(InstanceStatus {
            id: created.id,
            name: created.name,
            configured_port: opt_i64_to_u16(created.port).map_err(AppError::BadRequest)?,
            cwd: created.cwd,
            running: false,
            pid: None,
            ws_url: None,
            active_conversation_id: created.active_conversation_id,
        })),
        Err(err) => {
            let msg = err.to_string();
            if msg.contains("UNIQUE constraint failed") {
                return Err(AppError::Conflict("instance id already exists".to_string()));
            }
            Err(AppError::internal(msg))
        }
    }
}

async fn start_instance(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<InstanceStatus>, AppError> {
    let instance = get_required_instance(&state.pool, &id).await?;
    let all = db::list_instances(&state.pool)
        .await
        .map_err(AppError::internal)?;
    let mut configured_ports = Vec::new();
    for row in all {
        if row.id != id {
            if let Some(port) = opt_i64_to_u16(row.port).map_err(AppError::BadRequest)? {
                configured_ports.push(port);
            }
        }
    }

    let running = state
        .process_manager
        .start(&instance, &configured_ports)
        .await
        .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
    Ok(Json(InstanceStatus {
        id: instance.id,
        name: instance.name,
        configured_port: opt_i64_to_u16(instance.port).map_err(AppError::BadRequest)?,
        cwd: instance.cwd,
        running: true,
        pid: Some(running.pid),
        ws_url: Some(running.ws_url),
        active_conversation_id: instance.active_conversation_id,
    }))
}

async fn stop_instance(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    state
        .process_manager
        .stop(&id)
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    Ok(Json(serde_json::json!({ "stopped": true })))
}

async fn delete_instance(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let _instance = get_required_instance(&state.pool, &id).await?;
    if state.process_manager.get_running_info(&id).await.is_some() {
        state
            .process_manager
            .stop(&id)
            .await
            .map_err(|e| AppError::BadRequest(e.to_string()))?;
    }
    let affected = db::delete_instance(&state.pool, &id)
        .await
        .map_err(AppError::internal)?;
    if affected == 0 {
        return Err(AppError::NotFound(format!("instance `{id}` not found")));
    }
    Ok(Json(serde_json::json!({ "deleted": true })))
}

async fn create_conversation(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<CreateConversationRequest>,
) -> Result<Json<CreateConversationResponse>, AppError> {
    let instance = get_required_instance(&state.pool, &id).await?;
    if payload.model.is_none() {
        if let Some(conversation_id) = instance.active_conversation_id {
            return Ok(Json(CreateConversationResponse { conversation_id }));
        }
    }
    let running = state
        .process_manager
        .get_running_info(&id)
        .await
        .ok_or_else(|| AppError::BadRequest("instance is not running".to_string()))?;

    let conversation_id = state
        .rpc_client
        .create_conversation(&running.ws_url, payload.model)
        .await
        .map_err(|e| AppError::Upstream(e.to_string()))?;
    db::set_active_conversation(&state.pool, &id, &conversation_id)
        .await
        .map_err(AppError::internal)?;
    Ok(Json(CreateConversationResponse { conversation_id }))
}

async fn list_recorded_conversations(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<ListRecordedConversationsResponse>, AppError> {
    let instance = get_required_instance(&state.pool, &id).await?;
    let running = state
        .process_manager
        .get_running_info(&id)
        .await
        .ok_or_else(|| AppError::BadRequest("instance is not running".to_string()))?;
    let mut items = state
        .rpc_client
        .list_conversations(&running.ws_url)
        .await
        .map_err(|e| AppError::Upstream(e.to_string()))?;
    let target_cwd = normalize_cwd_for_compare(&instance.cwd);
    items.retain(|item| {
        item.cwd
            .as_ref()
            .map(|cwd| normalize_cwd_for_compare(cwd) == target_cwd)
            .unwrap_or(false)
    });
    Ok(Json(ListRecordedConversationsResponse { items }))
}

async fn resume_conversation(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<ResumeConversationRequest>,
) -> Result<Json<ResumeConversationResponse>, AppError> {
    if payload.conversation_id.trim().is_empty() {
        return Err(AppError::BadRequest(
            "conversation_id cannot be empty".to_string(),
        ));
    }
    let _instance = get_required_instance(&state.pool, &id).await?;
    let running = state
        .process_manager
        .get_running_info(&id)
        .await
        .ok_or_else(|| AppError::BadRequest("instance is not running".to_string()))?;
    let (conversation_id, initial_messages) = state
        .rpc_client
        .resume_conversation(&running.ws_url, payload.conversation_id.trim())
        .await
        .map_err(|e| AppError::Upstream(e.to_string()))?;
    db::set_active_conversation(&state.pool, &id, &conversation_id)
        .await
        .map_err(AppError::internal)?;
    Ok(Json(ResumeConversationResponse {
        conversation_id,
        initial_messages,
    }))
}

async fn send_message(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<SendMessageRequest>,
) -> Result<Json<SendMessageResponse>, AppError> {
    let text = payload.text.trim();
    if text.is_empty() {
        return Err(AppError::BadRequest("text cannot be empty".to_string()));
    }
    let timeout_sec = payload.timeout_sec.unwrap_or(90);
    let instance = get_required_instance(&state.pool, &id).await?;

    if let Some(command) = parse_slash_command(text)? {
        let response = match command {
            SlashCommand::NewConversation { model } => {
                let running = state
                    .process_manager
                    .get_running_info(&id)
                    .await
                    .ok_or_else(|| AppError::BadRequest("instance is not running".to_string()))?;
                let conversation_id = state
                    .rpc_client
                    .create_conversation(&running.ws_url, model)
                    .await
                    .map_err(|e| AppError::Upstream(e.to_string()))?;
                db::set_active_conversation(&state.pool, &id, &conversation_id)
                    .await
                    .map_err(AppError::internal)?;
                SendMessageResponse {
                    assistant_text: format!("Created conversation `{conversation_id}`."),
                    events: vec![],
                    conversation_id: Some(conversation_id),
                }
            }
            SlashCommand::Help => SendMessageResponse {
                assistant_text: "Available commands: /new [model], /model <name>, /help"
                    .to_string(),
                events: vec![],
                conversation_id: instance.active_conversation_id,
            },
        };
        return Ok(Json(response));
    }

    let running = state
        .process_manager
        .get_running_info(&id)
        .await
        .ok_or_else(|| AppError::BadRequest("instance is not running".to_string()))?;

    let provided = payload
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let conversation_id = match (instance.active_conversation_id, provided) {
        (Some(active), Some(given)) if active != given => {
            return Err(AppError::BadRequest(
                "single-conversation mode: conversation_id does not match active conversation"
                    .to_string(),
            ));
        }
        (Some(active), _) => active,
        (None, Some(given)) => {
            db::set_active_conversation(&state.pool, &id, &given)
                .await
                .map_err(AppError::internal)?;
            given
        }
        (None, None) => {
            let conversation_id = state
                .rpc_client
                .create_conversation(&running.ws_url, None)
                .await
                .map_err(|e| AppError::Upstream(e.to_string()))?;
            db::set_active_conversation(&state.pool, &id, &conversation_id)
                .await
                .map_err(AppError::internal)?;
            conversation_id
        }
    };

    let (assistant_text, events) = state
        .rpc_client
        .send_message(&running.ws_url, &conversation_id, text, timeout_sec)
        .await
        .map_err(|e| AppError::Upstream(e.to_string()))?;

    Ok(Json(SendMessageResponse {
        assistant_text,
        events,
        conversation_id: Some(conversation_id),
    }))
}

async fn send_message_stream(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<SendMessageRequest>,
) -> Result<Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>>, AppError> {
    let text = payload.text.trim();
    if text.is_empty() {
        return Err(AppError::BadRequest("text cannot be empty".to_string()));
    }
    let timeout_sec = payload.timeout_sec.unwrap_or(90);
    let instance = get_required_instance(&state.pool, &id).await?;
    let running = state
        .process_manager
        .get_running_info(&id)
        .await
        .ok_or_else(|| AppError::BadRequest("instance is not running".to_string()))?;

    let provided = payload
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let conversation_id = match (instance.active_conversation_id, provided) {
        (Some(active), Some(given)) if active != given => {
            return Err(AppError::BadRequest(
                "single-conversation mode: conversation_id does not match active conversation"
                    .to_string(),
            ));
        }
        (Some(active), _) => active,
        (None, Some(given)) => {
            db::set_active_conversation(&state.pool, &id, &given)
                .await
                .map_err(AppError::internal)?;
            given
        }
        (None, None) => {
            let conversation_id = state
                .rpc_client
                .create_conversation(&running.ws_url, None)
                .await
                .map_err(|e| AppError::Upstream(e.to_string()))?;
            db::set_active_conversation(&state.pool, &id, &conversation_id)
                .await
                .map_err(AppError::internal)?;
            conversation_id
        }
    };

    let (tx, rx) = mpsc::channel::<serde_json::Value>(64);
    let rpc = state.rpc_client.clone();
    let ws_url = running.ws_url.clone();
    let cid = conversation_id.clone();
    let text_owned = text.to_string();
    tokio::spawn(async move {
        if tx
            .send(serde_json::json!({
                "type": "start",
                "conversation_id": cid
            }))
            .await
            .is_err()
        {
            return;
        }
        let result = tokio::select! {
            _ = tx.closed() => {
                return;
            }
            result = rpc.send_message_stream(&ws_url, &cid, &text_owned, timeout_sec, tx.clone()) => result,
        };
        match result {
            Ok(assistant_text) => {
                let _ = tx
                    .send(serde_json::json!({
                        "type": "done",
                        "conversation_id": cid,
                        "assistant_text": assistant_text
                    }))
                    .await;
            }
            Err(err) => {
                let _ = tx
                    .send(serde_json::json!({
                        "type": "error",
                        "detail": format!("{err:#}")
                    }))
                    .await;
            }
        }
    });

    let stream = ReceiverStream::new(rx).map(|value| {
        Ok::<Event, Infallible>(Event::default().event("message").data(value.to_string()))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SlashCommand {
    NewConversation { model: Option<String> },
    Help,
}

fn parse_slash_command(text: &str) -> Result<Option<SlashCommand>, AppError> {
    if !text.starts_with('/') {
        return Ok(None);
    }
    let mut parts = text.split_whitespace();
    let cmd = parts.next().unwrap_or_default();
    let args: Vec<&str> = parts.collect();
    let parsed = match cmd {
        "/new" => {
            let model = if args.is_empty() {
                None
            } else {
                Some(args.join(" "))
            };
            SlashCommand::NewConversation { model }
        }
        "/model" => {
            if args.is_empty() {
                return Err(AppError::BadRequest("usage: /model <name>".to_string()));
            }
            SlashCommand::NewConversation {
                model: Some(args.join(" ")),
            }
        }
        "/help" => SlashCommand::Help,
        _ => {
            return Err(AppError::BadRequest(format!(
                "unknown command `{cmd}`. try /help"
            )));
        }
    };
    Ok(Some(parsed))
}

fn validate_instance_input(payload: &CreateInstanceRequest) -> Result<(), AppError> {
    if payload.id.trim().is_empty() {
        return Err(AppError::BadRequest("id cannot be empty".to_string()));
    }
    if payload.name.trim().is_empty() {
        return Err(AppError::BadRequest("name cannot be empty".to_string()));
    }
    if payload.cwd.trim().is_empty() {
        return Err(AppError::BadRequest("cwd cannot be empty".to_string()));
    }
    if !StdPath::new(&payload.cwd).exists() {
        return Err(AppError::BadRequest("cwd does not exist".to_string()));
    }
    Ok(())
}

async fn get_required_instance(
    pool: &SqlitePool,
    id: &str,
) -> Result<crate::models::InstanceRecord, AppError> {
    db::get_instance(pool, id)
        .await
        .map_err(AppError::internal)?
        .ok_or_else(|| AppError::NotFound(format!("instance `{id}` not found")))
}

fn opt_i64_to_u16(v: Option<i64>) -> Result<Option<u16>, String> {
    v.map(|n| u16::try_from(n).map_err(|_| format!("invalid port value {n}")))
        .transpose()
}

fn normalize_cwd_for_compare(raw: &str) -> String {
    let unified = raw.replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    trimmed.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    use async_trait::async_trait;
    use axum::{
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode},
    };
    use sqlx::sqlite::SqlitePoolOptions;
    use tokio::sync::mpsc;
    use tower::util::ServiceExt;

    use crate::{
        AppState,
        process_manager::{ChildHandle, ProcessManager, Spawner},
        rpc::RpcClient,
    };

    use super::{SlashCommand, parse_slash_command, router};

    struct DummyRpc;

    struct MockChild {
        pid: u32,
    }

    #[async_trait]
    impl ChildHandle for MockChild {
        async fn kill(&mut self) -> anyhow::Result<()> {
            Ok(())
        }

        fn pid(&self) -> u32 {
            self.pid
        }
    }

    struct MockSpawner {
        next_pid: AtomicU32,
    }

    #[async_trait]
    impl Spawner for MockSpawner {
        async fn spawn(
            &self,
            _codex_binary: &str,
            _cwd: &str,
            _port: u16,
        ) -> anyhow::Result<Box<dyn ChildHandle>> {
            let pid = self.next_pid.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(MockChild { pid }))
        }
    }

    #[async_trait]
    impl RpcClient for DummyRpc {
        async fn create_conversation(
            &self,
            _ws_url: &str,
            _model: Option<String>,
        ) -> anyhow::Result<String> {
            Ok("conv-1".to_string())
        }

        async fn send_message(
            &self,
            _ws_url: &str,
            _conversation_id: &str,
            _text: &str,
            _timeout_sec: u64,
        ) -> anyhow::Result<(String, Vec<serde_json::Value>)> {
            Ok(("ok".to_string(), vec![]))
        }

        async fn send_message_stream(
            &self,
            _ws_url: &str,
            _conversation_id: &str,
            _text: &str,
            _timeout_sec: u64,
            _event_tx: mpsc::Sender<serde_json::Value>,
        ) -> anyhow::Result<String> {
            Ok("ok".to_string())
        }

        async fn list_conversations(
            &self,
            _ws_url: &str,
        ) -> anyhow::Result<Vec<crate::models::RecordedConversationSummary>> {
            Ok(vec![])
        }

        async fn resume_conversation(
            &self,
            _ws_url: &str,
            conversation_id: &str,
        ) -> anyhow::Result<(String, Vec<crate::models::ChatMessage>)> {
            Ok((
                conversation_id.to_string(),
                vec![crate::models::ChatMessage {
                    role: "assistant".to_string(),
                    text: "resumed".to_string(),
                }],
            ))
        }
    }

    async fn test_app() -> axum::Router {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("pool");
        sqlx::query(
            r#"
            CREATE TABLE instances (
              id TEXT PRIMARY KEY,
              name TEXT NOT NULL,
              port INTEGER,
              cwd TEXT NOT NULL,
              auto_start INTEGER NOT NULL DEFAULT 0,
              active_conversation_id TEXT,
              created_at TEXT NOT NULL,
              updated_at TEXT NOT NULL
            );
            "#,
        )
        .execute(&pool)
        .await
        .expect("schema");

        let state = AppState {
            pool,
            process_manager: Arc::new(ProcessManager::new_with_spawner(
                "codex".to_string(),
                18081,
                18199,
                Arc::new(MockSpawner {
                    next_pid: AtomicU32::new(5000),
                }),
            )),
            rpc_client: Arc::new(DummyRpc),
        };
        router(state)
    }

    #[tokio::test]
    async fn health_endpoint_works() {
        let app = test_app().await;
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .method(Method::GET)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn create_and_list_instance() {
        let app = test_app().await;
        let cwd = std::env::current_dir().expect("cwd");
        let payload = serde_json::json!({
            "id": "node-a",
            "name": "Node A",
            "cwd": cwd.to_string_lossy(),
            "auto_start": false
        });

        let create_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/instances")
                    .method(Method::POST)
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(create_resp.status(), StatusCode::OK);

        let list_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/instances")
                    .method(Method::GET)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(list_resp.status(), StatusCode::OK);
        let bytes = to_bytes(list_resp.into_body(), 1_048_576)
            .await
            .expect("body");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        let arr = value.as_array().expect("array");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["id"], "node-a");
    }

    #[tokio::test]
    async fn root_serves_index_html() {
        let app = test_app().await;
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .method(Method::GET)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1_048_576).await.expect("body");
        let text = String::from_utf8(body.to_vec()).expect("utf8");
        assert!(text.contains("Orchestrator"));
    }

    #[tokio::test]
    async fn can_delete_instance() {
        let app = test_app().await;
        let cwd = std::env::current_dir().expect("cwd");
        let payload = serde_json::json!({
            "id": "node-del",
            "name": "Node Del",
            "cwd": cwd.to_string_lossy(),
            "auto_start": false
        });

        let _ = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/instances")
                    .method(Method::POST)
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");

        let del_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/instances/node-del")
                    .method(Method::DELETE)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(del_resp.status(), StatusCode::OK);

        let list_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/instances")
                    .method(Method::GET)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let bytes = to_bytes(list_resp.into_body(), 1_048_576)
            .await
            .expect("body");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        let arr = value.as_array().expect("array");
        assert!(arr.iter().all(|x| x["id"] != "node-del"));
    }

    #[tokio::test]
    async fn can_list_directories() {
        let app = test_app().await;
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/fs/dirs")
                    .method(Method::GET)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), 1_048_576).await.expect("body");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert!(value["current"].as_str().is_some());
        assert!(value["dirs"].is_array());
    }

    #[tokio::test]
    async fn message_stream_endpoint_emits_start_and_done() {
        let app = test_app().await;
        let cwd = std::env::current_dir().expect("cwd");
        let payload = serde_json::json!({
            "id": "node-stream",
            "name": "Node Stream",
            "cwd": cwd.to_string_lossy(),
            "auto_start": false
        });

        let _ = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/instances")
                    .method(Method::POST)
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");

        let _ = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/instances/node-stream/start")
                    .method(Method::POST)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .expect("request"),
            )
            .await
            .expect("response");

        let stream_payload = serde_json::json!({
            "conversation_id": null,
            "text": "hello",
            "timeout_sec": 10
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/instances/node-stream/message/stream")
                    .method(Method::POST)
                    .header("content-type", "application/json")
                    .body(Body::from(stream_payload.to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), 1_048_576).await.expect("body");
        let text = String::from_utf8(bytes.to_vec()).expect("utf8");
        assert!(text.contains("\"type\":\"start\""));
        assert!(text.contains("\"type\":\"done\""));
    }

    #[test]
    fn parse_new_command() {
        let got = parse_slash_command("/new gpt-5")
            .expect("ok")
            .expect("command");
        assert_eq!(
            got,
            SlashCommand::NewConversation {
                model: Some("gpt-5".to_string())
            }
        );
    }

    #[test]
    fn parse_plain_message_returns_none() {
        let got = parse_slash_command("hello world").expect("ok");
        assert!(got.is_none());
    }

    #[test]
    fn parse_model_without_name_fails() {
        let err = parse_slash_command("/model")
            .expect_err("expected bad request")
            .to_string();
        assert!(err.contains("usage: /model <name>"));
    }

    #[test]
    fn parse_resume_is_not_supported() {
        let err = parse_slash_command("/resume conv-123")
            .expect_err("expected bad request")
            .to_string();
        assert!(err.contains("unknown command"));
    }
}
