# 监控与目标服务稳定性方案（Windows）

## 1. 目标
- 保证 `supervisor` 与 `codex_server` 的启动、停止、重建、重启稳定可预期。
- 解决“`rebuild` 后 `start` 自动停止”“端口看似未释放”问题。
- 提供可观察、可诊断、可回归验证的运维路径。

## 2. 默认运行基线
- `supervisor` 监听：`0.0.0.0:3925`
- `codex_server` 监听：`0.0.0.0:3025`
- 主入口脚本：`start-supervisor.ps1`
- 运行模式：由 `supervisor` 管理 `codex_server` 生命周期。

## 3. 启动与端口策略（硬编码）
- `codex_server` 在绑定端口时，遇到 `AddrInUse` 自动执行 takeover（硬编码启用）。
- 不再通过 `ORCH_TAKEOVER` 环境变量控制开关。
- Windows 上 takeover 执行顺序：
1. `netstat` 解析监听 PID。
2. 尝试 `taskkill /PID /T /F`。
3. PowerShell 兜底停止占用者。
4. 在短时间窗口内重试绑定端口。
- 若最终仍失败，返回带占用者信息的明确错误。

## 4. 生命周期硬约束
- `supervisor` 启动的 `codex_server` 进程加入 Windows Job Object（`KILL_ON_JOB_CLOSE`）。
- `supervisor` 退出时，子进程跟随退出，避免孤儿进程残留占端口。

## 5. 单一入口与职责边界
- 推荐只通过 `supervisor` 进行 `start/stop/rebuild/redeploy`。
- 避免手工多入口混启（手动拉起 `codex_server.exe` + supervisor 并行），防止状态漂移。

## 6. 监控页面行为约定
- `start`：仅表示发起启动，还需结合状态和日志确认健康。
- `stop`：停止 `supervisor` 管理的目标进程。
- `rebuild`：仅构建，不隐式修复端口冲突。
- `redeploy`：停止 -> 构建 -> 重启，适合发布变更。
- 日志查看：`Supervisor Logs` 看控制面，`Target Logs` 看业务面。

## 7. 故障分流（现场判断）
- 场景 A：`start` 后很快 `stopped`
1. 查 `Supervisor Logs` 是否出现 spawn 成功后 health 失败。
2. 查 `Target Logs` 是否出现端口冲突或启动异常。
- 场景 B：端口显示被占用但看不到进程
1. 优先判断为权限/会话可见性问题，而非“无主端口”。
2. 用管理员权限检查占用者，再做停止。
- 场景 C：`rebuild` 成功但服务不可用
1. 查构建输出是否含 warning/error。
2. 查新进程是否成功绑定 `3025`。

## 8. 回归验收清单
1. 空闲环境执行：`rebuild -> start`，服务保持运行。
2. 人工占用 `3025` 后执行 `start`，可自动接管并恢复。
3. 执行 `stop` 后，`3025` 不再由受管进程占用。
4. 关闭 `supervisor` 后，受管 `codex_server` 同步退出。
5. 连续多轮 `start/stop/redeploy`，无“启动即停”回归。

## 9. 已落实改动（本次）
- 去除 `ORCH_TAKEOVER` 相关环境变量依赖与配置项。
- `codex_server` 端口 takeover 改为默认硬编码启用。
- 启动脚本与服务安装脚本同步移除 `ORCH_TAKEOVER` 变量注入。
