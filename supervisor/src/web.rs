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

async fn supervisor_logs(State(state): State<AppState>) -> Json<ApiResponse<Vec<SupervisorLogEntry>>> {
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
        <button onclick="stopSupervisor()" style="border-color:#f1b1a8;color:#842a1d;">Stop Supervisor</button>
        <button onclick="refreshStatus()">Refresh</button>
      </div>
      <div class="meta" id="summary">loading...</div>
      <div class="meta" id="cmdline" style="margin-top:6px;"></div>
      <div class="meta" id="logfile" style="margin-top:4px;"></div>
      <h3 style="margin:12px 0 8px;">Codex Server 参数配置</h3>
      <div class="row">
        <input id="cfg_target_host" placeholder="target host" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;" />
        <input id="cfg_target_port" type="number" placeholder="target port" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;width:120px;" />
        <input id="cfg_target_bin" placeholder="target bin" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;min-width:280px;" />
      </div>
      <div class="row" style="margin-top:8px;">
        <input id="cfg_target_cwd" placeholder="target cwd" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;min-width:320px;" />
        <input id="cfg_target_log_file" placeholder="target log file" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;min-width:260px;" />
      </div>
      <div class="row" style="margin-top:8px;">
        <input id="cfg_orch_host" placeholder="ORCH_HOST" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;" />
        <input id="cfg_orch_db_path" placeholder="ORCH_DB_PATH" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;min-width:280px;" />
        <input id="cfg_orch_codex_bin" placeholder="ORCH_CODEX_BIN" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;min-width:220px;" />
      </div>
      <div class="row" style="margin-top:8px;">
        <input id="cfg_orch_port_start" type="number" placeholder="ORCH_PORT_START" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;width:150px;" />
        <input id="cfg_orch_port_end" type="number" placeholder="ORCH_PORT_END" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;width:150px;" />
        <input id="cfg_orch_shutdown_timeout_sec" type="number" placeholder="ORCH_SHUTDOWN_TIMEOUT_SEC" style="padding:8px;border:1px solid #d8e0ea;border-radius:8px;width:220px;" />
        <label style="display:flex;gap:6px;align-items:center;">
          <input id="cfg_orch_takeover" type="checkbox" />
          ORCH_TAKEOVER
        </label>
      </div>
      <div class="row" style="margin-top:8px;">
        <button onclick="saveConfig()">保存配置</button>
        <button onclick="loadConfig()">重新加载配置</button>
      </div>
      <pre id="json"></pre>
      <h3 style="margin:12px 0 8px;">Supervisor Logs</h3>
      <pre id="supervisor_logs" style="margin-top:8px;max-height:220px;"></pre>
      <h3 style="margin:12px 0 8px;">Target Logs</h3>
      <pre id="target_logs" style="margin-top:8px;max-height:220px;"></pre>
      <h3 style="margin:12px 0 8px;">Operation Output</h3>
      <pre id="oplog" style="margin-top:8px;"></pre>
    </div>
  </main>
  <script>
    async function api(path, method = 'GET') {
      const r = await fetch(path, { method, headers: { 'content-type': 'application/json' }});
      return await r.json();
    }
    async function apiPost(path, body) {
      const r = await fetch(path, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body || {})
      });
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
    function setVal(id, value) {
      const el = document.getElementById(id);
      if (!el) return;
      if (el.type === 'checkbox') {
        el.checked = !!value;
        return;
      }
      el.value = value ?? '';
    }
    function getVal(id) {
      const el = document.getElementById(id);
      if (!el) return null;
      if (el.type === 'checkbox') return !!el.checked;
      const raw = (el.value || '').trim();
      return raw === '' ? null : raw;
    }
    function getNum(id) {
      const raw = getVal(id);
      if (raw === null) return null;
      const n = Number(raw);
      return Number.isFinite(n) ? n : null;
    }
    async function loadConfig() {
      const resp = await api('/api/config');
      const c = resp.data || {};
      setVal('cfg_target_host', c.target_host);
      setVal('cfg_target_port', c.target_port);
      setVal('cfg_target_bin', c.target_bin);
      setVal('cfg_target_cwd', c.target_cwd);
      setVal('cfg_target_log_file', c.target_log_file);
      setVal('cfg_orch_host', c.orch_host);
      setVal('cfg_orch_db_path', c.orch_db_path);
      setVal('cfg_orch_codex_bin', c.orch_codex_bin);
      setVal('cfg_orch_port_start', c.orch_port_start);
      setVal('cfg_orch_port_end', c.orch_port_end);
      setVal('cfg_orch_shutdown_timeout_sec', c.orch_shutdown_timeout_sec);
      setVal('cfg_orch_takeover', c.orch_takeover);
    }
    async function saveConfig() {
      const payload = {
        target_host: getVal('cfg_target_host'),
        target_port: getNum('cfg_target_port'),
        target_bin: getVal('cfg_target_bin'),
        target_cwd: getVal('cfg_target_cwd'),
        target_log_file: getVal('cfg_target_log_file'),
        orch_host: getVal('cfg_orch_host'),
        orch_db_path: getVal('cfg_orch_db_path'),
        orch_codex_bin: getVal('cfg_orch_codex_bin'),
        orch_port_start: getNum('cfg_orch_port_start'),
        orch_port_end: getNum('cfg_orch_port_end'),
        orch_shutdown_timeout_sec: getNum('cfg_orch_shutdown_timeout_sec'),
        orch_takeover: getVal('cfg_orch_takeover'),
      };
      const resp = await apiPost('/api/config', payload);
      document.getElementById('oplog').textContent = JSON.stringify(resp.data, null, 2);
      await loadConfig();
      await refreshStatus();
      await refreshLogs();
    }
    async function act(name) {
      await api(`/api/${name}`, 'POST');
      await refreshStatus();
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
    loadConfig();
    refreshLogs();
  </script>
</body>
</html>"#;
