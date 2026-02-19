# codex_server

Rust Web orchestrator for managing multiple `codex app-server` instances.

## Run

```powershell
cargo run
```

Optional env vars:

1. `ORCH_HOST` default `127.0.0.1`
2. `ORCH_PORT` default `3000`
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

## Scripts

Start in foreground:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\start.ps1 -Port 3011
```

Start in background:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\start.ps1 -Port 3011 -Background -KillExisting
```

Self-test (start + checks + stop):

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\self-test.ps1 -Port 3011
```

Supervisor (restart + monitor):

```powershell
# one-time build + start monitor loop
powershell -ExecutionPolicy Bypass -File .\scripts\supervisor.ps1 -Action monitor -Port 3011 -Build

# status / stop (another terminal)
powershell -ExecutionPolicy Bypass -File .\scripts\supervisor.ps1 -Action status -Port 3011
powershell -ExecutionPolicy Bypass -File .\scripts\supervisor.ps1 -Action stop -Port 3011
```
