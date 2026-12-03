---
status: done
updated: 2026-12-03
task: T-023
---

# T-023 流内审批卡 UI、恢复执行 IPC、按会话工作区绑定与运行时装配

## 目标
打通微内核、SQLite v3、Tauri 宿主与前端双栏工作台的工具审批与按会话工作区闭环：会话可独立绑定或切换本地工作区，工具调用按策略自动放行、拦截或流内展开审批卡片并在人工确认后恢复执行。

## 范围
- **做**：
  - **微内核与 Workspace 门禁扩充（`crates/agent-core/`）**：
    - `SessionRecord` 增可选字段 `workspace_root: Option<String>`；`Storage` trait 扩至 10 方法，新增 `update_session_workspace`（不改 `updated_at_ms`），同步更新全部 7 个 `Storage` 实现。
    - `ApprovalBroker` 新增复合键 `(session_id, tool_use_id)` 方法 `pending_request_for`、`is_pending_for`、`resolve_for`，消除多会话并发复用短 `tool_use_id` 的跨会话误解析风险。
    - 在 `crates/agent-core/tests/manifest.rs` 新增 workspace 级结构测试（补齐 `ADR-0012` `gate_gap`）：遍历根 `Cargo.toml` 展开的全部 `crates/*` 与 `src-tauri` 成员 `Cargo.toml`，断言均包含 `lints.workspace = true`。
  - **SQLite Schema v3（`crates/storage-sqlite/`）**：
    - `CURRENT_SCHEMA_VERSION` 升至 `3`，`sessions` 表增 `workspace_root TEXT NULL`，保持单版本直建（拒绝 `1`/`2`/未来/负版本并提示删库重建，不做迁移）。
  - **宿主运行时、策略闭环与 IPC（`src-tauri/`）**：
    - 引入 `tool-fs`（`T-027`）、`tool-terminal`（`T-022`）、`approval-policy` 与 `tauri-plugin-dialog`（`.plugin(tauri_plugin_dialog::init())`）；`capabilities/default.json` 仅增 `allow-set-session-workspace`、`allow-resolve-approval` 与 `"dialog:allow-open"`（全表 11 命令，同步 `commands.rs`/`lib.rs`/`build.rs`/`tests/config_contract.rs`）。
    - 新增 `IpcErrorCode::InvalidWorkspace`（`"INVALID_WORKSPACE"`）；实现 `validate_and_canonicalize_workspace_root`、`RunRegistry` 槽位 `Running { run_id, cancel, approval_broker } | Deleting | UpdatingWorkspace`（每运行绑定独立 `Arc<ApprovalBroker>`，并加每会话审批解析互斥锁）、`SendMessageInput.workspaceRoot?` / `StartRunAck.workspaceRoot?` / `SessionSummaryDto.workspaceRoot?`；未绑定会话纯对话无内置工具，已绑定路径磁盘失效时 `send_message` 同步返回 `INVALID_WORKSPACE`。
    - 实现不可变基线 `Arc<ApprovalPolicyEngine>` + `SessionApprovalStore`（按 `(session_id, canonical_workspace_root)` 内存隔离，切换/清空工作区与删除会话时清空）+ `SessionApprovalHook`：绝不将 `<前缀> *` 写入 `PolicyConfig.rules`，每次 `before_tool` 在前置校验（非 `Deny`/非 `High`、无显式 `PolicyEffect::Ask`、无路径违规、无高危/解析异常）后对命中安全前缀（`git status`、受限 `git diff`/`git log`、`cargo check/test/clippy/fmt --check`、`bun test`/`bun run lint`/`bun run typecheck`）的命令逐条执行词法重定向/通配符/禁用参数复检，其余命令（含 `cat`/`ls`/`rg` 等）仅作 `exact_terminal_commands` 精确匹配，终端规则按 `WorkspaceBoundary::Any` 求值。
    - `resolve_approval` 串行校验 `Running` 槽位 `run_id == input.run_id` 与该运行专属 `run_broker` 槽位；`decision: "always"` 强制拒绝对 `RiskLevel::High`、基线 `Deny`、显式 `Ask`、命令解析异常与越界路径的升级（返回 `INVALID_INPUT` 且不解锁），通过后先写内存规则再唤醒 `run_broker.resolve_for`（返回 `false` 时立即回滚）。
    - 扩展 `ChatStreamEvent`（`approval_requested`、`approval_resolved`，入参/原因经 `storage_sqlite::redact_*` 与 `redact_sensitive_text` 脱敏），同步更新共享黄金夹具 `src/test/fixtures/session-ipc-golden.json`。
  - **前端审批卡、工作区绑定与状态联动（`src/` 与 `e2e/`）**：
    - 引入 `@tauri-apps/plugin-dialog`（仅限 `src/services/` 导入）；更新 `src/types/chat.ts`、`src/services/chat.ts`（含 `!isTauriDesktop()` 预览守卫）。
    - 在 `src/features/chat/ApprovalCard.tsx` 实现正式流内审批卡（严守 [patterns.md](../design/patterns.md) 第 5 节与 [tokens.md](../design/tokens.md)，不 import `design-specimen/`）：默认焦点落 `拒绝`，`riskLevel === "high"` 隐藏 `始终允许` 并切 `bg-warning-soft` 完整展示命令/路径，收到 `approval_resolved` 或 `run_finished`（`cancelled`/`failed`）后即时收敛；多会话切屏保留各自待审批卡且后台不抢当前焦点。
    - 在正式输入舱 `src/features/chat/ChatWorkspace.tsx`（可拆出 `src/features/chat/WorkspacePicker.tsx`，严禁误改 `src/features/design-specimen/Composer.tsx`）左侧新增轻量工作区触发器与 `shadow-popover` 浮层（原生选目录、手动输入与解除绑定，运行态禁用），仅凭 `error.code === "INVALID_WORKSPACE"` 渲染内联重选/清除操作（不匹配中文文案）；更新 `e2e/tauri-mock.ts` 与端到端审批/工作区 E2E 用例。
- **不做**：
  - 不做设置页全量 UI、多模型三协议切换或“始终允许”跨重启持久化规则配置（留给 `T-024`）；不做上下文预算裁剪（`T-025`）。

## 行为规格
- 给定未绑定工作区的会话，当发送普通问答消息，那么正常回复且不暴露 `file_*` 与 `terminal_exec` 工具；给定绑定路径在磁盘已失效的会话，当发送消息，那么在启动运行前即返回 `INVALID_WORKSPACE` 触发前端内联重选/清除操作；运行中调用 `set_session_workspace` 返回 `RUN_ALREADY_ACTIVE` 且前端入口禁用。
- 给定两个并发运行会话 `S1` 与 `S2` 同用 `tool_use_id = "call_1"` 挂起，当对 `S2`（匹配其 `runId`）提交 `resolve_approval`，仅 `S2` 恢复；给定过期 `runId` 携带 `"always"` 撞上复用同 `tool_use_id` 的新运行，返回 `{ resolved: false }` 且不污染规则或误放行；同槽位并发 `"always"` 与 `"deny"` 仅一方生效且无规则泄漏。
- 给定已绑定工作区且启用内存“始终允许”：
  - 工作区内 `file_write` 设始终允许后同工作区再写免再问，切换工作区或换会话后失效；
  - 已始终允许 `git status`（省略 `cwd`）可直接放行，显式传越界 `cwd` 仍弹高风险审批；
  - 已始终允许安全前缀后追加重定向或通配符（如 `> .env`、`/*`）或禁用参数（如 `git diff --no-index`/`--output=...`、`cargo test --manifest-path=...`）仍须审批；
  - 已始终允许 `cat README.md` 后，`cat .env` 与 `cat ~/.ssh/id_rsa` 仍被策略拦截或弹高风险审批；
  - 当基线规则存在显式 `PolicyEffect::Ask(Medium)` 时，即使内存存在始终允许条目也绝不改判为 `Allow`；
  - 越界路径 `file_read` 仅显示高风险卡（无 `始终允许`），手造 IPC `decision: "always"` 被 Rust 返回 `INVALID_INPUT` 且不解锁；高危命令策略直拒不弹卡；挂起期间停止/按 `Escape` 立即中止运行并收敛审批卡。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`（`workspace_root`、`update_session_workspace`、`ApprovalBroker::resolve_for` 与 `manifest.rs` 全工作区 `lints.workspace = true` 检查）及 `storage-sqlite` Schema v3 测试通过 | `cargo test -p agent-core && cargo test -p storage-sqlite && cargo test -p approval-policy` |
| A2 | `src-tauri` 11 命令 + `dialog:allow-open` 最小 ACL、`INVALID_WORKSPACE` 校验、TOCTOU 锁、重定向/通配符/危险参数复检、`cat` 越界/`.env` 不放行、显式 `Ask` 不被覆盖、过期 `runId`/并发 `"always"`+`"deny"` 隔离、高风险越权拒绝及黄金 DTO 测试通过 | `cargo test -p zach-agent` |
| A3 | 全工作区 Rust 门禁、前端单测（`ApprovalCard` 焦点/高低风险/多会话/收口、`ChatWorkspace` 工作区绑定与 `INVALID_WORKSPACE` 分支、黄金 DTO）、lint、类型检查、无样板构建、E2E 与机械检查通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run test && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A4 | 内置浏览器亮/暗双模式截图核验流内审批卡（普通风险、高风险、已拒绝/已中止态）与 `ChatWorkspace` 输入舱工作区入口/弹层/`INVALID_WORKSPACE` 报错，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 1. 无运行时浏览器预览：起 `bun run dev` 核验工作区不可用提示；2. 亮/暗双模式各态：运行挂载 `e2e/tauri-mock.ts` 的 Playwright 截图并核对 |

## 设计要点
- 完整跨模块契约见 [ADR-0012](../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md)，验收通过后将 ADR-0012 状态升为 `accepted`。须先合并 [T-027](T-027-tool-file-sandbox.md) 与 [T-022](T-022-tool-controlled-terminal.md) 再实施本任务。
- 涉及安全边界、SQLite Schema v3 与 IPC 权限变更（`risk: high`），门禁全绿后须调用 `reviewer` 审查。
- 测试只能加强：更新 `src-tauri/tests/config_contract.rs` 预期命令至 11 项及 `dialog:allow-open`，并同步扩展 `src/test/fixtures/session-ipc-golden.json` 覆盖 `workspaceRoot`、`INVALID_WORKSPACE`（如有错误码测试）与 `approval_*` 流事件样本；既有 `chat_bridge.rs` 中不传 `workspaceRoot` 的 `with_tools` 用例保持通过，不净减既有断言。

## 待澄清
无。
