use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::manager::{OperationView, StatusView, SupervisorManager};

#[derive(Clone)]
pub struct AppState {
    pub manager: Arc<Mutex<SupervisorManager>>,
}

#[derive(Serialize)]
struct ApiResponse<T: Serialize> {
    ok: bool,
    data: T,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/status", get(status))
        .route("/api/start", post(start))
        .route("/api/stop", post(stop))
        .route("/api/restart", post(restart))
        .route("/api/check", post(check))
        .route("/api/rebuild", post(rebuild))
        .route("/api/redeploy", post(redeploy))
        .route("/api/logs", get(logs))
        .with_state(state)
}

async fn index() -> impl IntoResponse {
    Html(INDEX_HTML)
}

async fn status(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let s = manager.status().await;
    Json(ApiResponse { ok: true, data: s })
}

async fn start(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let _ = manager.start().await;
    let s = manager.status().await;
    Json(ApiResponse { ok: true, data: s })
}

async fn stop(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let _ = manager.stop().await;
    let s = manager.status().await;
    Json(ApiResponse { ok: true, data: s })
}

async fn restart(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let _ = manager.restart_takeover("manual_restart_takeover").await;
    let s = manager.status().await;
    Json(ApiResponse { ok: true, data: s })
}

async fn check(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let _ = manager.manual_health_check().await;
    let s = manager.status().await;
    Json(ApiResponse { ok: true, data: s })
}

async fn rebuild(State(state): State<AppState>) -> Json<ApiResponse<OperationView>> {
    let mut manager = state.manager.lock().await;
    let result = manager.rebuild().await;
    Json(ApiResponse {
        ok: result.success,
        data: result,
    })
}

async fn redeploy(State(state): State<AppState>) -> Json<ApiResponse<OperationView>> {
    let mut manager = state.manager.lock().await;
    let result = manager.redeploy().await;
    Json(ApiResponse {
        ok: result.success,
        data: result,
    })
}

async fn logs(State(state): State<AppState>) -> Json<ApiResponse<String>> {
    let manager = state.manager.lock().await;
    let text = manager.read_target_log_tail(12000);
    Json(ApiResponse {
        ok: true,
        data: text,
    })
}

const INDEX_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Codex Supervisor</title>
  <style>
    :root { --bg:#f2f5f9; --panel:#fff; --line:#d8e0ea; --ink:#102033; --muted:#5a6d82; --ok:#147a47; --bad:#b9372b; }
    * { box-sizing: border-box; }
    body { margin:0; font-family: "Segoe UI", "Noto Sans SC", sans-serif; background:var(--bg); color:var(--ink); }
    main { max-width:920px; margin:20px auto; padding:0 12px; }
    .card { background:var(--panel); border:1px solid var(--line); border-radius:14px; padding:14px; }
    .row { display:flex; gap:8px; flex-wrap:wrap; align-items:center; }
    button { border:1px solid var(--line); background:#fff; border-radius:10px; padding:8px 12px; cursor:pointer; }
    button:hover { background:#f6fbff; }
    .meta { color:var(--muted); font-size:13px; }
    .ok { color:var(--ok); font-weight:700; }
    .bad { color:var(--bad); font-weight:700; }
    pre { background:#f8fbff; border:1px solid var(--line); border-radius:10px; padding:10px; overflow:auto; }
  </style>
</head>
<body>
  <main>
    <div class="card">
      <h2>Codex Server Supervisor</h2>
      <div class="row" style="margin-bottom:10px;">
        <button onclick="act('start')">Start</button>
        <button onclick="act('stop')">Stop</button>
        <button onclick="act('restart')">Restart</button>
        <button onclick="act('check')">Force Health Check</button>
        <button onclick="runBuild()">Rebuild</button>
        <button onclick="runRedeploy()">Redeploy</button>
        <button onclick="loadLogs()">View Logs</button>
        <button onclick="refreshStatus()">Refresh</button>
      </div>
      <div class="meta" id="summary">loading...</div>
      <div class="meta" id="cmdline" style="margin-top:6px;"></div>
      <div class="meta" id="logfile" style="margin-top:4px;"></div>
      <pre id="json"></pre>
      <pre id="oplog" style="margin-top:8px;"></pre>
    </div>
  </main>
  <script>
    async function api(path, method = 'GET') {
      const r = await fetch(path, { method, headers: { 'content-type': 'application/json' }});
      return await r.json();
    }
    function fmt(data) {
      const run = data.running ? '<span class="ok">running</span>' : '<span class="bad">stopped</span>';
      const health = data.healthy ? '<span class="ok">healthy</span>' : '<span class="bad">unhealthy</span>';
      const owner = data.managed_by_supervisor ? 'managed' : 'external';
      return `status=${run} owner=${owner} pid=${data.pid ?? 'none'} health=${health} restart_count=${data.restart_count} unhealthy_count=${data.unhealthy_count} target_port=${data.target_port}`;
    }
    async function refreshStatus() {
      const resp = await api('/api/status');
      const data = resp.data;
      document.getElementById('summary').innerHTML = fmt(data);
      document.getElementById('cmdline').textContent = `spawn: ${data.last_spawn_command || '(none)'}`;
      document.getElementById('logfile').textContent = `log file: ${data.target_log_file || '(none)'}`;
      document.getElementById('json').textContent = JSON.stringify(data, null, 2);
    }
    async function act(name) {
      await api(`/api/${name}`, 'POST');
      await refreshStatus();
    }
    async function runBuild() {
      const resp = await api('/api/rebuild', 'POST');
      document.getElementById('oplog').textContent = JSON.stringify(resp.data, null, 2);
      await refreshStatus();
    }
    async function runRedeploy() {
      const resp = await api('/api/redeploy', 'POST');
      document.getElementById('oplog').textContent = JSON.stringify(resp.data, null, 2);
      await refreshStatus();
    }
    async function loadLogs() {
      const resp = await api('/api/logs', 'GET');
      document.getElementById('oplog').textContent = resp.data || '(empty logs)';
    }
    setInterval(async () => { await refreshStatus(); }, 3000);
    refreshStatus();
    loadLogs();
  </script>
</body>
</html>"#;
