# codex_server

Rust Web orchestrator for managing multiple `codex app-server` instances.

文档：

1. `docs/监控程序使用说明.md`
2. `docs/监控程序稳定性方案.md`

## Project layout

1. `codex_server` (root crate): main orchestrator service + web UI.
2. `supervisor` (sub-crate): independent monitor/restart service with its own port and web page.

## Run codex_server

```powershell
cargo run -p codex_server
```

Optional env vars:

1. `ORCH_HOST` default `0.0.0.0`
2. `ORCH_PORT` default `3025`
3. `ORCH_DB_PATH` default `data/orchestrator.db`
4. `ORCH_CODEX_BIN` default `codex`
5. `ORCH_PORT_START` default `18081`
6. `ORCH_PORT_END` default `18199`

## Core API

1. `GET /health`
2. `GET /api/instances`
3. `POST /api/instances`
4. `POST /api/instances/{id}/start`
5. `POST /api/instances/{id}/stop`
6. `POST /api/instances/{id}/conversations`
7. `GET /api/instances/{id}/conversations/recorded`
8. `POST /api/instances/{id}/conversations/resume`
9. `POST /api/instances/{id}/message`

### Message command mapping

`POST /api/instances/{id}/message` now supports slash commands in `text`:

1. `/new [model]` recreate the single active conversation (optionally with model).
2. `/model <name>` recreate the single active conversation with model name.
3. `/help` show supported commands.

The project runs in single-conversation mode per instance. `conversation_id` in message responses always refers to that single active conversation.

## Test

```powershell
cargo test
```

## Run supervisor (Rust)

Main entry:

```powershell
.\start-supervisor.ps1
```

With custom ports:

```powershell
.\start-supervisor.ps1 -SupervisorPort 3925 -TargetPort 3025 -KillExisting
```

```powershell
# start supervisor web/API on 3925 and monitor codex_server on 3025
$env:SUP_BIND_PORT="3925"
$env:SUP_TARGET_PORT="3025"
$env:SUP_TARGET_BIN="target/debug/codex_server.exe"
cargo run -p supervisor
```

Supervisor page: `http://127.0.0.1:3925/`

Optional env vars for supervisor:

1. `SUP_BIND_HOST` default `0.0.0.0`
2. `SUP_BIND_PORT` default `3925`
3. `SUP_TARGET_HOST` default `0.0.0.0`
4. `SUP_TARGET_PORT` default `3025`
5. `SUP_TARGET_BIN` default `target/debug/codex_server.exe`
6. `SUP_TARGET_PACKAGE` default `codex_server`
7. `SUP_TARGET_CWD` default current workspace
8. `SUP_CHECK_INTERVAL_SEC` default `5`
9. `SUP_UNHEALTHY_THRESHOLD` default `3`
10. `SUP_RESTART_DELAY_SEC` default `2`
11. `SUP_TARGET_LOG_FILE` default `data/supervisor-rs/target.log`

Supervisor API:

1. `GET /api/status`
2. `POST /api/start`
3. `POST /api/stop`
4. `POST /api/restart`
5. `POST /api/check`
6. `POST /api/rebuild` (manual compile trigger)
7. `POST /api/redeploy` (stop -> build -> start)
8. `GET /api/logs` (tail target process logs)
9. `POST /api/repair-network-stack` (run `netsh winsock reset` + `netsh int ip reset`, reboot required)

Notes for `POST /api/repair-network-stack`:

1. Run supervisor as Administrator, otherwise `netsh` may fail with access denied.
2. Even when command returns success, Windows reboot is still required to take effect.

## Scripts

Start in foreground:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\start.ps1 -Port 3025
```

Start in background:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\start.ps1 -Port 3025 -Background -KillExisting
```

Self-test (start + checks + stop):

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\self-test.ps1 -Port 3025
```

Supervisor (restart + monitor):

```powershell
# legacy powershell watchdog script (process-level)
# one-time build + start monitor loop
powershell -ExecutionPolicy Bypass -File .\scripts\supervisor.ps1 -Action monitor -Port 3025 -Build

# status / stop (another terminal)
powershell -ExecutionPolicy Bypass -File .\scripts\supervisor.ps1 -Action status -Port 3025
powershell -ExecutionPolicy Bypass -File .\scripts\supervisor.ps1 -Action stop -Port 3025
```

Run Rust supervisor via PowerShell script directly:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\start-supervisor.ps1 -SupervisorPort 3925 -TargetPort 3025
```
