use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Serialize;
use tokio::sync::{Mutex, oneshot};

use crate::manager::{
    OperationView, RuntimeConfigUpdate, RuntimeConfigView, StatusView, SupervisorLogEntry,
    SupervisorManager,
};

#[derive(Clone)]
pub struct AppState {
    pub manager: Arc<Mutex<SupervisorManager>>,
    pub shutdown_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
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
        .route("/api/repair-network-stack", post(repair_network_stack))
        .route("/api/shutdown", post(shutdown))
        .route("/api/config", get(config_get).post(config_set))
        .route("/api/logs", get(logs))
        .route("/api/supervisor-logs", get(supervisor_logs))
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
    let ok = manager.start().await.is_ok();
    let s = manager.status().await;
    Json(ApiResponse { ok, data: s })
}

async fn stop(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let ok = manager.stop().await.is_ok();
    let s = manager.status().await;
    Json(ApiResponse { ok, data: s })
}

async fn restart(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let ok = manager
        .restart_takeover("manual_restart_takeover")
        .await
        .is_ok();
    let s = manager.status().await;
    Json(ApiResponse { ok, data: s })
}

async fn check(State(state): State<AppState>) -> Json<ApiResponse<StatusView>> {
    let mut manager = state.manager.lock().await;
    let ok = manager.manual_health_check().await;
    let s = manager.status().await;
    Json(ApiResponse { ok, data: s })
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

async fn repair_network_stack(State(state): State<AppState>) -> Json<ApiResponse<OperationView>> {
    let mut manager = state.manager.lock().await;
    let result = manager.repair_network_stack().await;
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

async fn supervisor_logs(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<SupervisorLogEntry>>> {
    let manager = state.manager.lock().await;
    let items = manager.read_supervisor_log_tail(200);
    Json(ApiResponse {
        ok: true,
        data: items,
    })
}

async fn shutdown(State(state): State<AppState>) -> Json<ApiResponse<serde_json::Value>> {
    let mut tx = state.shutdown_tx.lock().await;
    let sent = tx
        .take()
        .map(|sender| sender.send(()).is_ok())
        .unwrap_or(false);
    Json(ApiResponse {
        ok: sent,
        data: serde_json::json!({
            "message": if sent { "shutdown triggered" } else { "shutdown already requested" }
        }),
    })
}

async fn config_get(State(state): State<AppState>) -> Json<ApiResponse<RuntimeConfigView>> {
    let manager = state.manager.lock().await;
    Json(ApiResponse {
        ok: true,
        data: manager.runtime_config(),
    })
}

async fn config_set(
    State(state): State<AppState>,
    Json(payload): Json<RuntimeConfigUpdate>,
) -> Json<ApiResponse<serde_json::Value>> {
    let mut manager = state.manager.lock().await;
    match manager.update_runtime_config(payload) {
        Ok(cfg) => Json(ApiResponse {
            ok: true,
            data: serde_json::json!({
                "message": "配置已更新（对下一次启动/重启生效）",
                "config": cfg
            }),
        }),
        Err(err) => Json(ApiResponse {
            ok: false,
            data: serde_json::json!({
                "message": err.to_string()
            }),
        }),
    }
}

const INDEX_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Codex Supervisor</title>
  <style>
    :root { --bg:#edf2f7; --panel:#fff; --line:#d8e0ea; --ink:#102033; --muted:#5a6d82; --ok:#147a47; --bad:#b9372b; --warn:#9a6700; }
    * { box-sizing: border-box; }
    body { margin:0; font-family: "Segoe UI", "Noto Sans SC", sans-serif; background:linear-gradient(180deg,#f6f8fb 0%,#edf2f7 100%); color:var(--ink); }
    main { max-width:1080px; margin:0 auto; padding:12px; display:grid; gap:12px; min-width:0; }
    .card { background:var(--panel); border:1px solid var(--line); border-radius:14px; padding:12px; box-shadow:0 1px 2px rgba(16,32,51,.06); min-width:0; overflow:hidden; }
    .head { display:flex; justify-content:space-between; gap:10px; align-items:center; margin-bottom:8px; }
    .head h2,.head h3 { margin:0; font-size:17px; }
    .hint { color:var(--muted); font-size:12px; }
    .action-grid { display:grid; grid-template-columns: repeat(2, minmax(0,1fr)); gap:8px; }
    button { border:1px solid var(--line); background:#fff; border-radius:10px; padding:10px 8px; cursor:pointer; font-weight:600; min-height:40px; }
    button:hover { background:#f6fbff; }
    .danger { border-color:#f1b1a8; color:#842a1d; }
    .meta { color:var(--muted); font-size:13px; margin-top:6px; }
    .ok { color:var(--ok); font-weight:700; }
    .bad { color:var(--bad); font-weight:700; }
    .status-line { background:#f8fbff; border:1px solid var(--line); border-radius:10px; padding:10px; }
    details { margin-top:8px; }
    details > summary { cursor:pointer; color:var(--muted); font-size:13px; }
    .log-grid { display:grid; grid-template-columns:1fr; gap:10px; min-width:0; }
    .log-grid > div { min-width:0; }
    pre { background:#f8fbff; border:1px solid var(--line); border-radius:10px; padding:10px; overflow:auto; margin:8px 0 0; font-size:12px; line-height:1.45; width:100%; max-width:100%; min-width:0; }
    #json, #supervisor_logs, #target_logs, #oplog { white-space:pre-wrap; overflow-wrap:anywhere; word-break:break-word; }
    #supervisor_logs, #target_logs { min-height:180px; max-height:320px; }
    #oplog { min-height:120px; max-height:220px; }
    @media (min-width: 860px) {
      .action-grid { grid-template-columns: repeat(4, minmax(0,1fr)); }
      .log-grid { grid-template-columns:1fr 1fr; }
      main { padding:16px; }
      .card { padding:14px; }
    }
  </style>
</head>
<body>
  <main>
    <div class="card">
      <div class="head">
        <h2>Supervisor 控制台</h2>
        <span class="hint">移动端优化布局</span>
      </div>
      <div class="action-grid">
        <button onclick="act('start')">Start</button>
        <button onclick="act('stop')">Stop</button>
        <button onclick="act('restart')">Restart</button>
        <button onclick="act('check')">Health Check</button>
        <button onclick="runBuild()">Rebuild</button>
        <button onclick="runRedeploy()">Redeploy</button>
        <button onclick="runRepairNetworkStack()">Repair Netstack</button>
        <button onclick="refreshStatus()">Refresh</button>
        <button onclick="stopSupervisor()" class="danger">Stop Supervisor</button>
      </div>
    </div>
    <div class="card">
      <div class="head"><h3>运行状态</h3></div>
      <div class="status-line" id="summary">loading...</div>
      <div class="meta" id="cmdline" style="margin-top:6px;"></div>
      <div class="meta" id="logfile" style="margin-top:4px;"></div>
      <details>
        <summary>查看完整状态 JSON</summary>
        <pre id="json"></pre>
      </details>
    </div>
    <div class="card">
      <div class="head"><h3>日志</h3><span class="hint">每 3 秒自动刷新</span></div>
      <div class="log-grid">
        <div>
          <div class="hint">Supervisor Logs</div>
          <pre id="supervisor_logs"></pre>
        </div>
        <div>
          <div class="hint">Target Logs</div>
          <pre id="target_logs"></pre>
        </div>
      </div>
    </div>
    <div class="card">
      <div class="head"><h3>操作输出</h3><span class="hint">单次 API 返回</span></div>
      <pre id="oplog"></pre>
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
      const resp = await api(`/api/${name}`, 'POST');
      document.getElementById('oplog').textContent = JSON.stringify({
        action: name,
        ok: !!resp.ok,
        status: resp.data || null,
      }, null, 2);
      await refreshStatus();
      await refreshLogs();
    }
    async function runBuild() {
      const resp = await api('/api/rebuild', 'POST');
      document.getElementById('oplog').textContent = JSON.stringify(resp.data, null, 2);
      await refreshStatus();
      await refreshLogs();
    }
    async function runRedeploy() {
      const resp = await api('/api/redeploy', 'POST');
      document.getElementById('oplog').textContent = JSON.stringify(resp.data, null, 2);
      await refreshStatus();
      await refreshLogs();
    }
    async function runRepairNetworkStack() {
      const ok = window.confirm('This will run netsh winsock reset and netsh int ip reset. Windows reboot is required after success. Continue?');
      if (!ok) return;
      const resp = await api('/api/repair-network-stack', 'POST');
      document.getElementById('oplog').textContent = JSON.stringify(resp.data, null, 2);
      await refreshStatus();
      await refreshLogs();
    }
    async function stopSupervisor() {
      const ok = window.confirm('确认停止监控程序吗？停止后将不再自动监控/重启目标服务。');
      if (!ok) return;
      const resp = await api('/api/shutdown', 'POST');
      document.getElementById('oplog').textContent = JSON.stringify(resp.data, null, 2);
    }
    async function loadTargetLogs() {
      const resp = await api('/api/logs', 'GET');
      document.getElementById('target_logs').textContent = resp.data || '(empty target logs)';
    }
    async function loadSupervisorLogs() {
      const resp = await api('/api/supervisor-logs', 'GET');
      const rows = (resp.data || []).map((x) => `${fmtTs(x.ts)} [${String(x.level || '').toUpperCase()}] ${x.message}`);
      document.getElementById('supervisor_logs').textContent = rows.join('\n') || '(empty supervisor logs)';
    }
    async function refreshLogs() {
      await Promise.all([loadSupervisorLogs(), loadTargetLogs()]);
    }
    function fmtTs(ts) {
      const n = Number(ts);
      if (!Number.isFinite(n)) return String(ts ?? '');
      const d = new Date(n * 1000);
      return new Intl.DateTimeFormat('zh-CN', {
        timeZone: 'Asia/Shanghai',
        hour12: false,
        year: 'numeric',
        month: '2-digit',
        day: '2-digit',
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      }).format(d).replace(/\//g, '-');
    }
    setInterval(async () => { await refreshStatus(); }, 3000);
    setInterval(async () => { await refreshLogs(); }, 3000);
    refreshStatus();
    refreshLogs();
  </script>
</body>
</html>"#;
