# Codex App-Server 多实例 Web 重构方案

## 1. 目标

1. 用一个 Web 服务统一管理多个 `codex app-server`。
2. 在网页里完成任务对话和命令执行。
3. 支持实例隔离（不同端口、不同工作目录）。

## 2. 总体架构

1. 浏览器控制台（Web UI）
- 选择实例、创建会话、发送任务、查看结果。

2. Orchestrator（本项目新增）
- 管理 `codex app-server` 进程生命周期。
- 把 HTTP 请求转换为 JSON-RPC over WebSocket。
- 汇总事件并返回给 UI。

3. 多个 `codex app-server` 实例
- 每个实例独立监听 `ws://127.0.0.1:<port>`。
- 每个实例可绑定不同 `cwd`。

## 3. 关键设计点

1. 实例注册
- 文件：`web-orchestrator/instances.json`
- 字段：`id/name/port/cwd`

2. 进程管理
- 接口：`/api/instances/{id}/start|stop`
- 启动命令：`codex app-server --listen ws://127.0.0.1:<port>`

3. 会话与消息
- 创建会话：`/api/instances/{id}/conversations`
- 发送消息：`/api/instances/{id}/message`
- 后端内部依次调用：
  - `initialize`
  - `addConversationListener`
  - `sendUserMessage`
  - 等待 `turn/completed`

## 4. 已完成交付

1. 归档旧方案与旧协议产物到：
- `archive/2026-02-18-redesign`

2. 新增 MVP 工程：
- `web-orchestrator/backend/main.py`
- `web-orchestrator/frontend/index.html`
- `web-orchestrator/instances.json`
- `web-orchestrator/requirements.txt`
- `web-orchestrator/README.md`

## 5. 当前限制

1. 暂无用户鉴权和权限分级。
2. 返回为“请求-响应型”，非持续推送会话（可后续升级 WebSocket 前端流式）。
3. 事件持久化尚未接入数据库。

## 6. 下一步建议

1. 增加登录和 API Token。
2. 将消息和事件落库（SQLite/Postgres）。
3. 增加任务队列（queued/running/success/failed）。
4. 前端升级为实时流式事件视图。
