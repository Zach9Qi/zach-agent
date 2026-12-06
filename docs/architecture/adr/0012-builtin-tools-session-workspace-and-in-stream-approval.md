---
status: accepted
updated: 2026-12-06
---

# ADR-0012 内置工具沙箱、按会话工作区与流内审批闭环契约

## 背景

[M1 执行计划](../../exec-plans/active/M1-desktop-assistant.md) 前四批已完成内核循环（`T-009`）、三协议适配（`T-010`/`T-014`/`T-015`）、SQLite 存储与时间轴（`T-016`/`T-018`/`T-019`/`T-021`/`T-026`）及审批策略引擎（`T-020`）。第五批（[T-027](../../specs/T-027-tool-file-sandbox.md)、[T-022](../../specs/T-022-tool-controlled-terminal.md)、[T-023](../../specs/T-023-in-stream-approval-and-workspace-binding.md)）需落地官方文件沙箱工具、受控终端工具与流内审批闭环。本决策演进 [ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)、[ADR-0009](0009-approval-policy-and-workspace-boundary.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md) 与 [ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md)。

## 决策

### 1. 内置文件沙箱工具（`crates/tool-fs/`，`T-027`）

- **包边界**：新建 `crates/tool-fs/`（`package = "tool-fs"`，受根 `Cargo.toml` `members = ["crates/*", "src-tauri"]` 纳管），`Cargo.toml` 必须显式配置 `[lints]\nworkspace = true` 且 `src/lib.rs` 顶行声明 `#![forbid(unsafe_code)]`；仅依赖 `agent-core`、`approval-policy`、`serde`、`serde_json`、`tokio`，不改 `agent-core`、`approval-policy` 与 `src-tauri/`。
- **工具清单与 JSON Schema（`strict: None`，入参均为对象）**：
  - `file_read`：必填 `path: string`；可选 `offset: integer >= 1`（默认 `1`）、`limit: integer >= 1`（默认 `200`，上限 `1000`）。拒绝目录与二进制/非 UTF-8 文件（含 `\0` 或无效 UTF-8 均返回 `ToolOutput { is_error: true }`）；采用固定有界字节块（如 `8 KiB` 缓冲）流式按字节扫描换行、`\0` 与 UTF-8 边界，**严禁使用无界 `BufRead::read_line`**（防超长单行 OOM）；含行号前缀与 `[已截断：共 N 行，当前展示第 A-B 行；可使用 offset/limit 继续读取]` 提示在内的**最终返回总文本严格 ≤ `65536` 字节（`64 KiB`）**，超限按 UTF-8 字符边界安全截断。
  - `file_write`：必填 `path: string`、`content: string`。`content` 上限 `2 MiB`（2097152 字节），超限直接返回 `is_error: true`。仅在路径校验通过后创建缺失父目录并写入。
  - `file_edit`：必填 `path: string`、`old_string: string`（非空）、`new_string: string`；可选 `replace_all: boolean`（默认 `false`）。目标文件上限 `2 MiB`；未命中返回 `is_error: true`；`replace_all == false` 且命中超过 1 处时拒绝写入并提示提供更长上下文或设 `replace_all: true`。
  - `file_list`：必填 `path: string`（枚举根目录传 `"."`，保证 `PathToolSpec::required("file_list", ["path"])` 与时间轴目标提取一致）；可选 `max_depth: integer >= 1`（默认 `2`，上限 `5`）、`limit: integer >= 1`（默认 `200`，上限 `500`）。遍历必须使用 `symlink_metadata` / `DirEntry::file_type()`，仅对真实目录（`!is_symlink() && is_dir()`）递归，**严禁跟随目录符号链接与 Windows Directory Junction**（软链条目可标注 `[symlink]` 且不递归进入）；遍历期跳过命中 `denied_path_patterns` 的文件或目录，不暴露 `.env` / `secrets/**` 目录结构。按字典序稳定输出，超限时附 `[已截断：仅显示前 N 项]`。
- **执行期纵深防御**：构造配置 `FsSandboxConfig` 持规范化 `workspace_root`、`extra_allowed_roots`、`denied_path_patterns` 与 `outside_workspace: OutsidePolicy`（默认 `OutsidePolicy::Deny`；仅当宿主明确装配 `ApprovalPolicyEngine` + `ApprovalHandler` 时启用 `OutsidePolicy::AllowViaApprovalGate`）。每次 `Tool::execute` 内部复用 `WorkspacePathValidator` 与 `denied_path_patterns` 校验路径：
  1. `PathViolation::is_hard_deny()`（空串、`\0`、驱动器相对路径、UNC、设备路径、`DeniedByPattern`）、`DanglingSymlink`、`TraversalInNonExistentTail`、`Unresolvable` 一律无条件返回 `is_error: true`；
  2. `OutsideWorkspace` 在 `OutsidePolicy::Deny` 时直接拒绝，在 `OutsidePolicy::AllowViaApprovalGate` 时仅放行校验返回的安全规范化路径，并在打开/写入前二次核对 `symlink_metadata`/`canonicalize` 缩小 TOCTOU 窗口。

### 2. 受控终端工具（`crates/tool-terminal/`，`T-022`）

- **包边界**：新建 `crates/tool-terminal/`（`package = "tool-terminal"`），`Cargo.toml` 必须显式配置 `[lints]\nworkspace = true` 且 `src/lib.rs` 顶行声明 `#![forbid(unsafe_code)]`；仅依赖 `agent-core`、`approval-policy`、`serde`、`serde_json`、`tokio`（含 `process`/`io-util`/`time`/`sync`/`rt`）及 Unix 平台 `nix`（`features = ["signal"]`，`default-features = false`）。
- **工具契约与跨平台 Shell**：`terminal_exec`（`strict: None`）：必填 `command: string`；可选 `cwd: string`（默认 `workspace_root`，相对路径基于 `workspace_root` 解析）、`timeout_ms: integer`（默认 `30_000`，钳位区间 `[1_000, 120_000]`，可在 `TerminalConfig` 中配置测试上限）。
  - Unix 固定 `/bin/sh -c <command>`；
  - Windows 固定 `cmd.exe /D /S /C` 并通过标准库 `std::os::windows::process::CommandExt::raw_arg(format!("\"{command}\""))` 传入命令行（`/D` 禁用 AutoRun，`/S /C` 仅剥离最外层双引号以保留内部引号与 `&&`/`||`/`|`，零 `unsafe`）。
- **子进程隔离、超时与进程树清理**：
  - `Stdio::null()` 关闭标准输入，注入 `CI=true`、`TERM=dumb`、`NO_COLOR=1`、`GIT_TERMINAL_PROMPT=0`，并从继承环境中剔除名含 `API_KEY`、`SECRET`、`TOKEN`、`PASSWORD`、`CREDENTIAL`、`AWS_ACCESS_KEY_ID`、`AWS_SECRET_ACCESS_KEY`、`AWS_SESSION_TOKEN`（ASCII 大小写不敏感）的敏感变量。
  - **并发有界采集**：双协程流式读取 `stdout`/`stderr`，单流内存缓存上限 `128 KiB`，合并格式化输出截断至 `64 KiB`（UTF-8 边界安全，附 `[输出已截断：丢弃了 N 字节]`），防止无限输出导致 OOM。非 0 退出码、信号终止与超时均返回 `ToolOutput { is_error: true }`。2026-12-04 修订（[ADR-0015](0015-streaming-tool-output-channel.md) 第 4 节，随 [T-033](../../specs/T-033-streaming-tool-output-core.md) 生效）：读协程同时经 `ToolProgress` 按 UTF-8 边界、每流 50 ms 或 8 KiB 推送增量，单流累计 128 KiB 后停止推送；本条的捕获上限、64 KiB 最终截断与状态头格式不变。
  - **进程树清理与 `race_cancel` 兼容**：因 `agent-core::AgentRuntime` 的 `race_cancel` 在取消就绪时会立即 `Drop` `tool.execute` Future，子进程句柄必须由显式 RAII `ProcessTreeGuard` 托管；**子进程正常退出并在准备 `wait` 回收前必须显式调用 `guard.disarm()`**，防止 PID 回收复用后 `Drop` 误杀其他进程：
    - Unix：`CommandExt::process_group(0)` 建独立进程组；异步取消/超时先发 `nix::sys::signal::killpg(..., SIGTERM)` 等待 `200ms` 后 `SIGKILL`；`Drop` 中同步 `SIGKILL` 整组。
    - Windows：`CommandExt::creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)`；异常/超时/取消清理顺序固定为**先执行 `taskkill /PID <pid> /T /F`（带 `CREATE_NO_WINDOW`），再调用 `start_kill()` 与 `wait` 回收**（`Drop` 同序同步清理并兜底 `kill_on_drop(true)`），防止父进程先退导致孙进程逃逸。
- **执行期纵深防御**：`execute` 内部同步校验 `command.trim().is_empty()`、`command.contains('\0')` 并运行 `CommandAnalyzer::analyze` 与 `WorkspacePathValidator`——若存在上述非法入参、`analysis.simple_commands.is_empty()`（如 `";;;"`）、命中任意 `HighRiskMatch` 或 `cwd` 命中硬拒绝/悬空/不可解析违规，无条件直接返回 `ToolOutput { is_error: true }` 且绝不拉起 Shell；`cwd` 越界受 `OutsidePolicy` 约束。

### 3. 按会话绑定工作区与 SQLite Schema v3（演进 ADR-0007 / ADR-0008 / ADR-0011）

- **`agent-core` 最小扩展**：
  - `SessionRecord`（`ir.rs`）增 `#[serde(default, skip_serializing_if = "Option::is_none")] pub workspace_root: Option<String>`。
  - `Storage` trait（`spi.rs`）由 9 方法扩至 10 方法，新增 `update_session_workspace(&self, session_id: &str, workspace_root: Option<&str>)`（校验非空与无 `\0`，仅更新 `workspace_root`、不改 `updated_at_ms`；同步更新全部 7 个 `Storage` 实现）。
- **SQLite Schema v3（`crates/storage-sqlite/`）**：`CURRENT_SCHEMA_VERSION` 由 `2` 升至 `3`，`sessions` 表新增 `workspace_root TEXT NULL`；单版本直建（仅认 `0` 与 `3`，拒绝 `1`/`2`/未来/负数版本提示删库重建，不写迁移）。
- **未绑定、失效与切换时机规则**：
  - **路径校验**：绑定与运行前复核调用 `validate_and_canonicalize_workspace_root`（拒绝空串、`\0`、相对路径、UNC/设备路径，执行 `fs::canonicalize` 并验证 `is_dir()`，Windows 剥离 `\\?\`）。
  - **未绑定会话（`workspace_root == None`）**：允许纯对话，不注册 `tool-fs` 与 `tool-terminal`（测试 `with_tools` 仍保留）；模型幻觉调用未注册工具由 `AgentRuntime` 原生返回 `is_error: true`。
  - **失效工作区（`workspace_root == Some(path)` 但磁盘目录已删除、不再是目录或不可访问）**：`send_message` 同步校验失败并返回专用错误码 `IpcErrorCode::InvalidWorkspace`（`"INVALID_WORKSPACE"`），前端凭该错误码内联提供重选/清除操作；运行中途目录被删时 `Tool::execute` 失败关闭。
  - **防 TOCTOU 并发锁**：`RunRegistry::SessionSlot` 扩为 `Running { run_id, cancel, approval_broker } | Deleting | UpdatingWorkspace`；运行中调用 `set_session_workspace` 返回 `RUN_ALREADY_ACTIVE`；更新期间持独占槽位拦截并发 `send_message`/`delete_session`；`send_message` 在抢占 `Running` 槽位后二次读库确认 `session.workspace_root` 并为整轮快照装配工具与不可变基线引擎。
- **目录选择器与无 Dialog 回退**：引入 `tauri-plugin-dialog = "2"` 与前端 `@tauri-apps/plugin-dialog`（仅限 `src/services/` 导入），`capabilities/default.json` 仅新增 `"dialog:allow-open"`（严禁 `"dialog:default"`）。浏览器预览（`!isTauriDesktop()`）禁用选择并提示，不调用插件；E2E 拦截 `plugin:dialog|open`；桌面端弹层仅提供纯选择交互（“不使用工作区”、历史已选工作区列表与原生“打开文件夹...”对话框，不提供手动路径输入框，所有切换仍由 Rust 校验规范化；演进自 `T-028`）。

### 4. 多会话审批防碰撞与运行期内存“始终允许”边界（演进 ADR-0007 / ADR-0009）

- **每运行绑定 `ApprovalBroker` 与复合键防碰撞**：`crates/agent-core/src/approval.rs` 保留单参数方法并新增 `(session_id, tool_use_id)` 复合键方法 `pending_request_for`、`is_pending_for`、`resolve_for`；同时宿主层在 `RunRegistry::SessionSlot::Running` 为每次运行绑定独立 `Arc<ApprovalBroker>`，彻底隔离跨会话与跨 `runId` 槽位。
- **默认基线策略（仅当工作区已绑定且构建不可变 `Arc<ApprovalPolicyEngine>` 时生效）**：
  - `file_read`、`file_list`（`PathToolSpec::required(..., ["path"])`）配 `InsideWorkspace -> Allow`；`file_write`、`file_edit` 与 `terminal_exec`（`CommandToolSpec::new("terminal_exec", "command").with_optional_cwd("cwd")`）不配默认放行，自动回退 `RequireApproval(Medium)`；
  - 禁用路径基线默认含 `**/.env`、`**/.env.*`、`**/secrets/**`、`secrets/**`、`**/*.pem`、`**/*.key`、`**/*.p12`、`**/*.pfx`、`**/.git/credentials`；命令高危基线默认开启；越界路径与不可解析命令按 ADR-0009 升格 `RequireApproval(High)`。
- **运行期内存“始终允许”作用域与安全前缀白名单（不注入 `PolicyConfig.rules`）**：
  - 仅存内存，`SessionApprovalStore` 按 `(session_id, canonical_workspace_root)` 隔离；`set_session_workspace`（切换或清空）与 `delete_session` 时立即清除该 `session_id` 全部规则。
  - **严格粒度**：不将 `<前缀> *` 写入 `ApprovalPolicyEngine` 通配规则，保持基线 `ApprovalPolicyEngine` 不可变。文件工具仅存允许工具名集合（命中时还须本次全路径为 `InsideWorkspace`）。`terminal_exec` 规则按 **`WorkspaceBoundary::Any` 语义**求值（省略 `cwd` 时仍匹配；显式越界 `cwd` 已先在基线引擎判为 `Ask(High)` 拦截），逐条检查 `CommandAnalysis.simple_commands`：
    - 仅当简单命令**无未加引号重定向（`>`/`>>`/`<`/`>&`/`&>`/`2>`/`1>`/`0<` 等）与通配符（`*`/`?`）**，且命中受控白名单时方可展开为安全前缀规则：
      - `git status`
      - `git diff`（拦截 `--no-index`、`--ext-diff`、`--output`、`--output=*`）
      - `git log`（拦截 `--output`、`--output=*`）
      - `cargo check` / `cargo test` / `cargo clippy` / `cargo fmt --check`（拦截 `--manifest-path`、`--manifest-path=*`、`--config`、`--config=*`）
      - `bun test`、`bun run lint`、`bun run typecheck`（不展开宽泛 `bun run *`）
    - 其余全部命令（含 `cat`/`head`/`tail`/`ls`/`dir`/`rg`/`grep`/`wc`、`git branch`、不带 `--check` 的 `cargo fmt`、任意 `bun run <script>`、`rm`/`mv`/`python`/`sh`、带重定向或含通配符命令）**仅存入 `exact_terminal_commands` 精确字面匹配单条 `SimpleCommand.raw`**。
- **`SessionApprovalHook::before_tool` 裁决流程与 `resolve_approval` 串行原子协议**：
  - **`SessionApprovalHook`** 持有不可变 `Arc<ApprovalPolicyEngine>` + `Arc<SessionApprovalStore>`：先调 `let eval = base_engine.evaluate(call)`：① `Allow` 原样放行；② `Deny` 或 `RequireApproval(High)` 原样返回；③ 仅当 `RequireApproval(Low | Medium)` 时，核验 `eval.matched_rule_ids` 在 `base_engine.config().rules` 中**不含任何 `PolicyEffect::Ask` 规则**、`eval.path_checks` 无任何违规且（若为命令工具）无 `high_risk_matches` / `parse_issues` 且 `simple_commands` 非空；随后由 `SessionApprovalStore` 对文件工具校验 `tool_name` 且全部受控路径均为 `InsideWorkspace`、对终端工具要求全部 `simple_commands` 在**每次调用期词法/重定向/通配符/禁用参数复检**后均命中安全前缀或 `exact_terminal_commands`，全部成立才改判 `Allow`，否则原样返回 `eval.decision`。
  - **`resolve_approval` 串行解析与 Rust 硬防线**：按每会话互斥锁原子串行执行：① 校验槽位处于 `Running` 且 `slot.run_id == input.run_id`（不匹配即返回 `{ resolved: false }`，不读任何其他槽位或规则）；② 仅从本次运行绑定的 `run_broker` 取 `pending_request_for(&session_id, &tool_use_id)`（缺失即返回 `{ resolved: false }`）；③ 若 `decision == "always"`，对照上述 `risk_level != High`、无显式 `Ask`、无越界/违规路径、无命令解析异常/高危基线规则重评，不符则返回 `INVALID_INPUT` 且不解锁；④ 写入 `SessionApprovalStore`（保留回滚句柄）并立即在同一锁内调用 `run_broker.resolve_for(&session_id, &tool_use_id, Approve)`，若返回 `false` 立即回滚规则并返回 `{ resolved: false }`。

### 5. IPC 命令、流事件 DTO 与前端流内审批卡（演进 ADR-0010 / ADR-0011）

- **11 项应用命令与最小授权**：新增 `set_session_workspace`（`allow-set-session-workspace`）与 `resolve_approval`（`allow-resolve-approval`），同步登记 `commands.rs`、`lib.rs`、`build.rs`、`capabilities/default.json`（含 `"dialog:allow-open"`）与 `tests/config_contract.rs`。
- **新增与扩展 DTO（`camelCase`，输入结构体均 `deny_unknown_fields`）**：
  - `IpcErrorCode` 新增 `InvalidWorkspace`（序列化 `"INVALID_WORKSPACE"`）。
  - `SendMessageInput` 增 `workspaceRoot?: string | null`（仅 `sessionId == null` 时允许传入）；`StartRunAck` 与 `SessionSummaryDto` 增 `workspaceRoot?: string`。
  - `SetSessionWorkspaceInput`：`{ sessionId: string, workspaceRoot?: string | null }` -> `Result<SessionSummaryDto, IpcError>`。
  - `ResolveApprovalInput`：`{ sessionId: string, runId: string, toolUseId: string, decision: "once" | "always" | "deny", reason?: string | null }` -> `Result<ResolveApprovalAck, IpcError>`（`{ resolved: boolean }`）。
  - `ChatStreamEvent` 新增：`approval_requested { stepIndex, toolUseId, toolName, arguments, reason, riskLevel }` 与 `approval_resolved { stepIndex, toolUseId, approved, reason? }`（入参/原因经 `storage_sqlite::redact_*` 与 `redact_sensitive_text` 脱敏）。
- **前端行为与视觉规范（对齐 [patterns.md](../../design/patterns.md) §5/§6 与 [tokens.md](../../design/tokens.md)）**：
  - 正式组件置于 `src/features/chat/ApprovalCard.tsx`（严禁跨 feature import `design-specimen/`）：默认焦点落 `拒绝`，`riskLevel === "high"` 隐藏 `始终允许` 并用 `bg-warning-soft` 展示完整命令或路径。
  - 并发与状态保留：`App.tsx` 按 `sessionId` 保存待审卡队列，后台会话不抢当前会话焦点，切回保留待审卡，仅当前可见会话最新未决卡拿初始焦点；`run_finished`（`cancelled`/`failed`）立即将未决卡收敛为不可交互已中止态。2026-12-06 演进（[ADR-0017](0017-step-aggregated-turn-timeline.md) 第 4 节，随 [T-036](../../specs/T-036-step-aggregated-timeline-ui.md) 生效）：流内审批卡改按 `(runId, stepIndex)` 嵌入触发它的步骤内部展示，折叠态下未决卡强制穿透可见与可交互，安全焦点与高风险规则不变。
  - 正式输入舱位于 `src/features/chat/ChatWorkspace.tsx`（可按需拆出 `src/features/chat/WorkspacePicker.tsx`，严禁误改 `src/features/design-specimen/Composer.tsx`），左侧模型触发器旁新增轻量工作区按钮与 `shadow-popover` 弹层（运行态禁用），仅凭 `error.code === "INVALID_WORKSPACE"` 渲染内联重选/清除入口。

## 备选方案与放弃原因

- **将 `<前缀> *` 写入 `PolicyConfig.rules` 通配规则**：会被 `ls > .env`、`ls /etc/*` 等单命令重定向或通配符绕过，且需可变重写策略引擎；改为不可变基线引擎 + `SessionApprovalStore` 每次调用期词法/参数复检。
- **使用全局 `cwd` 或仅按 `tool_use_id` 跨运行全局解析审批**：分别会导致多会话工作区污染及并发/过期 `runId` 撞号误批；改为会话绑定工作区 + 每运行独立 `ApprovalBroker` 与复合键解析。
- **使用 `unsafe` 调用 OS API 做进程树清理**：违背根 `Cargo.toml` `unsafe_code = "forbid"`；通过 `nix` 安全封装、`raw_arg` + `taskkill /T /F` 与 `ProcessTreeGuard::disarm` 在零 `unsafe` 下实现安全回收。

## 后果（好的和坏的）

- **好**：`T-027` 与 `T-022` 完全解耦并行；`SessionApprovalHook` 不可变基线 + 词法复检与 per-run `ApprovalBroker` 堵住重定向、越界读取、显式 `Ask` 覆盖与过期 `runId` 竞态。
- **坏**：Schema v3 需重建本地库；`Storage` 扩至 10 方法需同步 7 处实现；`T-023` 跨全栈变更须在 `T-027`/`T-022` 后实施并经 `reviewer` 审查。

## 如何机械地守住这个决策

- `crates/agent-core/tests/manifest.rs`（`T-023` 补齐）：新增 workspace 级结构测试遍历根 `Cargo.toml` 展开的全部 `crates/*` 与 `src-tauri` 成员，断言各自 `Cargo.toml` 均配置 `lints.workspace = true`（`T-027`/`T-022` 亦各自锁定本 crate 清单与 `#![forbid(unsafe_code)]`）。
- `crates/tool-fs/` 与 `crates/tool-terminal/` 各自测试锁定 64 KiB 总输出上限与有界分块读（超长单行不 OOM）、`file_list` 禁跟软链/Junction 与禁用目录过滤、跨平台引号/管道、环境变量隔离及 `race_cancel` 进程树清理与 `disarm`。
- `crates/agent-core/`、`crates/storage-sqlite/` 与 `src-tauri/tests/` 锁定 Schema v3、`ApprovalBroker::*_for`、11 命令 + `dialog:allow-open`、`INVALID_WORKSPACE` 错误码、安全前缀词法复检（拦截重定向/通配符/危险参数）、显式 `Ask` 不被覆盖、过期 `runId` 拒绝与并发 `"always"`/`"deny"` 互斥；前端单测 + `design-guard` + E2E + 双模式截图锁定审批卡焦点、工作区弹层与无运行时提示。
