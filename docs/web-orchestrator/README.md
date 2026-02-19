# Codex Web Orchestrator 文档索引

版本：v1.0  
日期：2026-02-18

## 文档结构

1. `docs/web-orchestrator/01-目标与范围.md`
2. `docs/web-orchestrator/02-功能与非功能需求.md`
3. `docs/web-orchestrator/03-架构与模块设计.md`
4. `docs/web-orchestrator/04-接口设计.md`
5. `docs/web-orchestrator/05-数据模型与存储.md`
6. `docs/web-orchestrator/06-流程与异常处理.md`
7. `docs/web-orchestrator/07-里程碑风险验收.md`
8. `docs/web-orchestrator/08-前端设计方案.md`

## 当前约束

1. 后端唯一实现路线：Rust（Axum + Tokio）。
2. 当前使用模式：单用户 `admin`。
3. 开发初期：实例配置使用 SQLite 持久化；任务/会话事件可先内存态，后续落库。
