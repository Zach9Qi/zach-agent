---
status: accepted
updated: 2026-12-12
---

# ADR-0028 审批机制全面重构：会话权限模式、硬边界守卫、分级信任与 Hook 管线（演进 0007、0008、0010、0012、0013、0021、0022、0024，落地时取代 0009）

## 背景

既有审批体系（[ADR-0009](0009-approval-policy-and-workspace-boundary.md)、[ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md)、[ADR-0013](0013-multi-profile-providers-and-persistent-policy.md)）暴露出五类结构性问题：

1. **硬编码工具集与脆弱推断**：`agent-runtime` 针对 7 个内置工具写死策略装配，且 `approval-policy` 在工具未声明元数据时回退猜测 10 个路径默认键与 2 个命令默认键，M2 外部/插件工具无法 fail-closed 接入。
2. **模式与安全边界混杂**：设置页 `7 工具 × 3 态` 与 8 字段 `customRules` 将“协作自主度”“路径防逃逸”和“高危底线”耦合在同一规则表，`exec` 默认直通把高压全部推给通用词法器。
3. **无记忆闭环与 `RiskLevel` 噪声**：`SessionAlwaysScope` 只有 4 个固定桶，无法按安全命令前缀或外部目录精确授权并落盘工作区；`RiskLevel` 贯穿内核与 UI 却不参与真正安全边界裁决。
4. **`command-guard` 过度复杂**：为匹配泛化 `commandPattern` 维护了完整语句/子命令/包装器拆解，代码体积大且受限于 PowerShell 词法差距（`D-006`）。
5. **伪工作区耦合**：未绑定工作区时用 `policy_path.parent()` / `temp_dir` 拼凑假目录并落盘 `__unbound__` 键，造成心智混乱与潜在越界风险。

## 决策

### 1. `agent-core` 工具能力 SPI 与参数自述（取代 `ToolPolicyMetadata`）

删除 `ToolPolicyMetadata`、`PathArgAccess`、`PathArgSpec`、`CommandArgSpec`、`SessionAlwaysScope`、`RiskLevel` 以及 `approval-policy` 的默认键猜测常量（`DEFAULT_PATH_ARG_KEYS`、`DEFAULT_COMMAND_ARG_KEYS`）。`crates/agent-core/src/spi.rs` 声明以下最小 SPI：

- **`ToolCapability`**（`#[serde(rename_all = "snake_case")]`）：
  - `ReadOnly`：`read`、`grep`、`find`、`terminals` 及只读插件；
  - `WorkspaceWrite`：`write`、`edit`；
  - `ShellExec`：`exec`；
  - `#[default] ExternalAction`：M2 外部写工具/插件，同时为未显式声明 `capability()` 的 **fail-closed** 默认值。
- **参数自述**：`PathAccessKind::{Read, Write}` 与 `ExtractedPathArg { raw_path: String, access: PathAccessKind }`；`Tool` trait 替换 `policy_metadata` 为：
  - `fn capability(&self) -> ToolCapability { ToolCapability::ExternalAction }`
  - `fn extract_paths(&self, _arguments: &Value) -> Vec<ExtractedPathArg> { Vec::new() }`
  - `fn extract_command(&self, _arguments: &Value) -> Option<String> { None }`
  - 内置 7 工具落点：`read`/`grep`/`find`（`"path"`，后两者缺省 `"."`）为 `ReadOnly`+`Read`；`terminals` 为 `ReadOnly` 无路径；`write`/`edit`（`"path"`）为 `WorkspaceWrite`+`Write`；`exec` 为 `ShellExec`+可选 `"cwd"`（`Read`）+`"command"`。
- **Hook 上下文**：`BeforeToolCall<'a>` 携带 `{ session_id, step_index, tool_use_id, tool_name, capability, paths, command, arguments }`；`Hook::before_tool(&self, call: &BeforeToolCall<'_>)` 与 `ApprovalHandler` 共用 `ToolHookDecision::{ Allow, RequireApproval(ApprovalPrompt), Deny { reason } }`。`agent-core` 的 `tool_dispatch` 直接从 `&dyn Tool` 采集自述一次构造 `BeforeToolCall`，消除 `BTreeMap<String, ToolPolicyMetadata>` 复制层。

### 2. 三档会话权限模式 `ApprovalMode` 与 SQLite v9 Schema

- 定义 `ApprovalMode`（`#[serde(rename_all = "snake_case")]`，默认 `AutoEdit`，不设第 4 档 `ask_all`）：
  - `read_only`（仅查看）：工作区内 `ReadOnly` 自动放行；`WorkspaceWrite`/`ShellExec`/`ExternalAction` 直接 `Deny`（不弹窗，向模型返回仅查看提示）；工作区外读取询问、写入直接 `Deny`。
  - `auto_edit`（标准协作，**新会话默认**）：工作区内 `ReadOnly` 与 `WorkspaceWrite` 自动放行（由 [ADR-0023](0023-message-timestamps-and-session-rewind.md) 文件快照兜底）；`ShellExec`（除内置安全只读命令白名单外）与 `ExternalAction` 询问；越界路径询问。
  - `full_auto`（完全自主）：工作区内全能力自动放行；硬安全底线与越界路径检查仍全量生效（越界路径仍须询问）。
- **SQLite v9（`crates/storage-sqlite/src/schema.rs`）**：首个正式版本前不做迁移与兼容层，直接删旧库重建，`CURRENT_SCHEMA_VERSION` 由 `8` 升至 `9`。`sessions` 表新增列 `approval_mode TEXT NOT NULL DEFAULT 'auto_edit' CHECK (approval_mode IN ('read_only', 'auto_edit', 'full_auto'))`；`SessionRecord` 新增 `approval_mode: ApprovalMode`；`Storage` trait 新增 `update_session_approval_mode(&self, id: &str, mode: ApprovalMode) -> Result<Option<SessionRecord>, CoreError>`（不改写 `updated_at_ms`）。

### 3. `approval-policy` 6 步线性决策管线与实时信任注入

重写 `crates/approval-policy/`（删除 `rule_eval.rs` 与全部 `PolicyRule`/边界规则表）。为保持 `approval-policy` 零依赖 `agent-runtime` 的分层边界且使同轮内新增授权下一步立即生效，在 `crates/approval-policy` 定义只读 `TrustLookup: Send + Sync` trait（`has_command_prefix(shell, prefix)`、`allows_external_dir(canonical_path, access)`、`allows_tool(tool_name)`，默认提供空实现 `NoopTrustLookup`）；`agent-runtime` 在每轮装配引擎时注入绑定 `(session_id, canonical_workspace_root)` 的实时 `RuntimeTrustView`（内部读取 `SessionTrust` 与最新 `WorkspaceTrust`）。

`ApprovalPolicyEngine` 以 `Hook::before_tool` 接入 `AgentRuntime::with_hooks`，与任意外部扩展 `Hook` 同列注册并由 `agent-core::evaluate_before_tool` 汇聚。单次评估严格遵守以下不可越级顺序：

1. **硬安全底线（不可覆盖）**：`ApprovalPolicyEngine` 首先调用 `workspace-sandbox` 校验每个路径参数（拦截非法语法、设备命名空间、UNC、悬空符号链接、NTFS ADS 等）与 `protectedPaths` 黑名单（支持相对与规范化绝对匹配），并调用 `command-guard` 7 类毁灭性命令基线与空语句检查检测 `command` → 命中任一直接返回 `Deny`；`evaluate_before_tool` 严格按 `Deny > RequireApproval > Allow` 汇聚，确保任何扩展 Hook 绝不能放行第 1 步。
2. **扩展 `Hook::before_tool` 收紧汇聚**：`evaluate_before_tool` 遍历全部注册 Hook：任一 Hook 返回 `Deny` 立即收敛为 `Deny`；若存在除策略引擎外的扩展 Hook 返回 `RequireApproval`（或多个 Hook 同时要求审批），汇聚结果合并 `reason` 并**清空 `remember_options`**（防策略引擎的记忆选项绕过外部插件 Hook 的审批约束，从而使扩展 Hook 严格只紧不松）。
3. **`read_only` 模式拦截（先于路径边界检查）**：`mode == ReadOnly` 且 `capability != ReadOnly` → 直接返回 `Deny`（绝不弹窗），封堵 `read_only` 下通过区外 `Read` 路径（如 `exec.cwd` 或 `ExternalAction` 读参）绕过拒绝并转为弹窗放行的路径。
4. **工作区路径边界与读写分权**：`ApprovalPolicyEngine` 检查每个 `ExtractedPathArg` 是否位于 `workspace_root`、经 `TrustLookup::allows_external_dir(canonical_path, access)` 命中的已授权外部目录（`Read` 请求可命中 `Read` 或 `Write` 授权；`Write` 请求仅命中 `Write` 授权，禁止只读授权在 `auto_edit` 下静默升级为写权限），或仅限 `PathAccessKind::Read` 的内部只读溢写日志目录 `read_only_allowed_roots` 之内。任一路径越界一律返回 `RequireApproval`：提取记忆目录时，若规范目标为**已存在目录**（如 `find`/`grep` 的目录参数或 `exec.cwd`）直接取该规范目录本身，仅当目标为已存在文件或尚不存在路径时回溯至最深已存在父目录；当该目录经 `workspace-sandbox` 判定非盘符根/系统根/用户家目录且未命中 `protectedPaths` 时，附带同权限级 `ExternalDirectory { canonical_dir, access }` 记住选项（`read_only` 模式仅可能产生 `access: Read`）。
5. **信任记忆命中**：通过 `TrustLookup` 与内置白名单依次检查 ① `command-guard` 保守只读命令白名单（`ShellExec`）；② 本会话内存 `SessionTrust`；③ 本工作区持久 `WorkspaceTrust` → 命中则 `Allow`（仍受第 2 步外部 Hook 汇聚约束，若外部 Hook 返回 `Deny` 或 `RequireApproval` 则无法放行）。
6. **最终裁决矩阵**：按 `(ApprovalMode, ToolCapability)` 终判：`full_auto` 下所有能力 `Allow`；`read_only` 仅剩 `ReadOnly` 为 `Allow`；`auto_edit` 下 `ReadOnly`/`WorkspaceWrite` 为 `Allow`，`ShellExec` 为 `RequireApproval`（经保守单命令安全前缀提取与危险参数复检通过才带 `CommandPrefix` 记住选项，否则 `remember_options` 为空），`ExternalAction` 为 `RequireApproval`（带 `Tool { tool_name }` 记住选项）。

### 4. 单一真源 `ApprovalPrompt`、两级 `RememberScope` 与异步验权模型

- 为保持 `agent-core` 零新增外部 crate 依赖，`ShellKind`（6 枚举：`Pwsh | WindowsPowerShell | GitBash | Sh | Bash | Zsh`）定义于 `agent-core` 并由 `terminal-pty` 原样 `pub use` 再导出；`ShellKind` 必须保持 `#[serde(rename_all = "camelCase")]`（产出 `"windowsPowerShell"`、`"gitBash"`），与 `TerminalShellKindDto`、`settings.json`、`policy.json` 及前端 `src/types/ipc-terminal.ts` 完全同构；`ShellKind -> command_guard::ShellSyntax` 映射保留在 `terminal-pty` 与 `approval-policy`。
- **内核类型契约**（`crates/agent-core/src/ir.rs`）：
  - `RememberScope::{ Session, Workspace }`；
  - `RememberPayload`（`#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]`）：`CommandPrefix { shell: ShellKind, prefix: Vec<String> }`、`ExternalDirectory { canonical_dir: PathBuf, access: PathAccessKind }`、`Tool { tool_name: String }`；
  - `RememberOption { option_id: String, label: String, payload: RememberPayload }`（`option_id` 由载荷确定性生成）；
  - `ApprovalPrompt { tool_use_id: String, tool_name: String, reason: String, remember_options: Vec<RememberOption> }`；
  - `ApprovalRequest { session_id, step_index, prompt: ApprovalPrompt, arguments }`；
  - 内核 `ApprovalDecision` 保持极简边界：`Approve` 与 `Deny { reason: Option<String> }`（拒绝时向 `AgentEvent::ApprovalResolved` 与模型 `ToolOutput` 回传用户反馈）；`agent-core` 不承担信任落盘职责。
- **运行时异步 IPC 决策契约与防伪造不变量**（`crates/agent-runtime/`）：
  - IPC 层 `ApprovalDecisionDto`（`#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase", deny_unknown_fields)]`）定义三种用户动作：`ApproveOnce`、`ApproveAndRemember { option_id: String, scope: RememberScope }`、`Deny { feedback: Option<String> }`。
  - `src-tauri/src/commands.rs` 与 `ChatRuntime::resolve_approval` 及活跃槽位 `resolve_lock` 升级为 `async`（`tokio::sync::Mutex`），避免与 `RuntimeConfigState::policy_write_lock`（`tokio::sync::Mutex`）冲突。
  - `resolve_approval` 处理 `ApproveAndRemember` 时，先从 `ApprovalBroker::pending_request_for` 读取挂起请求的 `prompt.remember_options` 并核验 `option_id` 存在；若选择 `Workspace`，会话必须已绑定 `workspace_root` 且目标路径不得为盘符根/系统根/家目录，否则返回 `INVALID_INPUT` 且不释放挂起审批；对 `Workspace` 作用域在 `policy_write_lock` 保护下基于最新权威内存配置**增量追加**单条信任项并原子写盘 `policy.json`（规范化 Windows 键合并重复工作区键），再向 `ApprovalBroker` 提交 `ApprovalDecision::Approve`；若唤醒失败则在 `policy_write_lock` 保护下**仅精确移除本次新增项**（本调用前已存在则不误删），绝不以旧快照覆盖并发的 `save_security_policy` 或 `revoke_workspace_trust` 写入。
  - 处理 `Deny { feedback }` 时将非空 `feedback` 规范化后作为 `ApprovalDecision::Deny { reason }` 提交给 `ApprovalBroker`，回传模型作为下步纠正依据。
  - `SessionTrust`（内存，不再按工具区分旧 `SessionAlwaysScope`）在以下任一事件发生时立即失效：会话删除、`rewind_session`、通过 `set_session_workspace` 变更工作区、通过 `set_terminal_shell` 变更实际生效 `ShellKind`。

### 5. 极简 `policy.json`、未绑定工作区解耦与 `command-guard` 瘦身

- **`policy.json`（删除 `builtinDefaults` 与 `customRules`）**：顶层字段仅 `defaultMode`（默认 `"auto_edit"`）、`protectedPaths`（默认沿用 9 项敏感路径 glob）、`workspaceTrust`（以经 `workspace-sandbox::strip_display_path` 规范化后的工作区路径为键，Windows 读写与撤销按 `workspace_roots_equivalent` 归并，值为 `{ commandPrefixes: [{ shell, prefix }], extraDirs: [{ canonicalDir, access }], allowedTools: string[] }`）。`extraDirs` 按规范化 `canonicalDir`（Windows 复用 `workspace_roots_equivalent`）唯一去重：同目录由 `read` 升级为 `write` 时覆盖为 `write`，反之不降级。`workspaceTrust` 的唯一新增入口是 `resolve_approval`，前端无法通过 `save_security_policy` 构造或写入信任项，设置页仅通过 `revoke_workspace_trust` 单向收缩撤销，且不因旧工作区目录已移动/删除而阻塞撤销。
- **未绑定工作区解耦**：`PolicyConfig.workspace_root` 改为 `Option<PathBuf>`，彻底移除 `RuntimeConfigState::unbound_policy_anchor_dir`、`UNBOUND_WORKSPACE_APPROVAL_KEY`（`"__unbound__"`）与 `build_unbound_terminal_tools_and_engine`。`workspace_root == None` 时模型仅可见 `terminals` 及不依赖工作区的外部工具，隐藏 `read`/`write`/`edit`/`grep`/`find`/`exec`；`workspace-sandbox` 提供无根目录独立路径合法性校验，遇相对路径直接拒绝、绝对路径仍走非法语法/符号链接/`protectedPaths` 检查。
- **`command-guard` 大瘦身与 `D-006` 收敛**：删除为 `commandPattern` 服务的 `CommandAnalyzer`、`SimpleCommand`、`CommandParseIssue` 与跨语句通配匹配，仅保留并精简 3 项职责：
  1. **完整 7 类高危毁灭性命令基线与空语句检查**（由 `approval-policy` 与 `tool-terminal::TerminalTool::validate_command` 共享唯一入口函数）：① 根目录/系统根/家目录递归强制删除、② 磁盘格式化/分区/裸设备写入、③ **系统关机或重启**（`shutdown`/`reboot`/`halt`/`poweroff`/`init 0|6`/`Stop-Computer`/`Restart-Computer`）、④ Fork 炸弹、⑤ 远程脚本直连管道执行与编码混淆执行（`-EncodedCommand`/`-enc`）、⑥ **提权命令**（`sudo`/`su`/`doas`/`runas`/`pkexec`/`gsudo`/`Start-Process -Verb RunAs`）与根目录/系统目录破坏性权限/ACL 变更、⑦ 空命令与跨语句原始高危特征；
  2. **保守单命令安全前缀提取与第 5 步双复检器**：按 `ShellSyntax` 严格拦截一切元字符、管道、分号、重定向、子表达式与转义隐患；**切分粒度**为常见子命令工具（`git`/`cargo`/`bun`/`npm`/`pnpm`/`yarn`/`uv`/`pip`/`docker`/`kubectl`/`gh`/`go`/`dotnet`/`rustup`）取 2 段 `[program, subcommand]`，其余允许单命令取 1 段 `[program]`；**禁止提取前缀的工具黑名单**涵盖全部 Shell 与解释器（`sh`/`bash`/`zsh`/`dash`/`pwsh`/`powershell`/`cmd`/`python`/`python3`/`node`/`deno`/`ruby`/`perl`/`php`/`awk`/`sed`）、包中继执行器（`npx`/`bunx`/`pnpx`）及间接执行/权限/删除/下载工具（`env`/`xargs`/`find`/`exec`/`eval`/`nohup`/`timeout`/`watch`/`sudo`/`su`/`doas`/`runas`/`pkexec`/`gsudo`/`chmod`/`chown`/`icacls`/`takeown`/`rm`/`del`/`erase`/`rd`/`rmdir`/`Remove-Item`/`mv`/`Move-Item`/`dd`/`curl`/`wget`/`iwr`/`Invoke-WebRequest`/`Invoke-RestMethod`）；**提取期与第 5 步匹配期必须强制复检危险参数禁区**（完整继承现仓 `whitelist.rs`：`git` 禁 `-c`/`-C`/`--git-dir`/`--work-tree`/`--ext-diff`/`--output`/`--no-index`/`--exec-path`；`cargo` 禁 `--config`/`--manifest-path`/`-Z`；`bun`/`npm`/`pnpm` 禁 `--preload`/`-r`/`--config`/`-c`/`--cwd`/`--eval`/`-e`），任一命中均既不生成前缀选项也不命中已保存前缀；
  3. **保守内置只读命令白名单**：`git status`、`git diff`、`git log`、`git branch` 只读查看、`ls`、`pwd`，同样经无元字符白名单与上述危险参数禁区双复检。
  对应更新 [tech-debt.md](../../exec-plans/tech-debt.md) `D-006`，移除已作废的 `customRules` 影响，保留 `full_auto` 下 PowerShell 混淆绕过毁灭基线的残余边界。

### 6. Tauri IPC、DTO 与流事件契约（命令数 `34 -> 36`）

- 新增 2 项命令（`src-tauri/tests/config_contract.rs`、`build.rs`、`lib.rs`、`capabilities/default.json` 同步扩至 **36** 项命令并生成对应权限）：
  - `set_session_approval_mode({ sessionId, approvalMode }) -> SessionSummaryDto`（运行/删除/回退/压缩期间拒为 `RUN_ALREADY_ACTIVE`；不改 `updatedAtMs`）；
  - `revoke_workspace_trust({ workspaceKey, target }) -> SecurityPolicyDto`：单向收缩删除，`RevokeTrustTargetDto` 使用 `#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase", deny_unknown_fields)]`，定义四变体：`All`（清空该工作区全部持久信任）、`CommandPrefix { shell: ShellKind, prefix: Vec<String> }`、`ExtraDir { canonical_dir: String }`（按规范路径去重定位）、`Tool { tool_name: String }`；持 `policy_write_lock` 按 `workspace_roots_equivalent` 归并键并原子写盘。
- 演进既有命令与 DTO（全链路移除 `RiskLevel`、`BuiltinToolDefaultsDto`、`CustomPolicyRuleDto`）：
  - `SendMessageInput` 新增可选 `approvalMode?: ApprovalMode`（仅 `sessionId == null` 时允许；省略时取 `policy.defaultMode`）；`StartRunAck` 与 `SessionSummaryDto` 均包含 `approvalMode: ApprovalMode`。
  - `ResolveApprovalInput` 改为 `{ sessionId, runId, toolUseId, decision: ApprovalDecisionDto }`；`ChatStreamEvent::ApprovalRequested` 改为 `{ stepIndex, toolUseId, toolName, arguments, reason, rememberOptions }`。
  - `SecurityPolicyDto` 为 `{ defaultMode, protectedPaths, defaultProtectedPaths, workspaceTrust }`；`SaveSecurityPolicyInput` 收窄为 `{ defaultMode, protectedPaths }`（带 `deny_unknown_fields`，严禁前端经由保存接口写入 `workspaceTrust`）；`save_security_policy` 必须在持有 `policy_write_lock` 后读取最新内存 `workspaceTrust` 再合并写盘，禁止在加锁前快照 `workspaceTrust` 导致覆盖并发信任写入。
  - 设置页在打开时经 `openSettings` 及聊天提交 `Workspace` 作用域授权后刷新 `securityPolicy`（附单调序号防并发回写），确保新记住的工作区信任实时可见。

## 备选方案与放弃原因

- **保留第 4 档 `ask_all` 模式与 7 工具单独开关**：与“模式定自主度、护栏保底线、按需局部放行”目标相悖，增加前端状态切换负担；不采用。
- **继续保留 `customRules` + `commandPattern` 并重修 PowerShell 词法器**：规则表单复杂度高、用户维护成本大，且静态模式匹配难以覆盖复杂复合命令；改以可预期的按单命令前缀记忆 + 只读白名单替代。
- **保留 `RiskLevel` 在审批卡上的高低分栏样式**：实际审批卡片仅作为待确认门存在，是否允许生成 `RememberOption` 与文案说明已由后端管线单一真源裁决，删去 `RiskLevel` 可消除内核至前端的双套分级同步负担。
- **在 `T-108` 不收敛旧 UI 编译而留待后续任务修复**：会导致主分支在合并期无法通过 `hx gate` 且多 worktree 并行前即处于破损态；采用 `T-108` 完成契约+最小绿灯收敛，再并行展开 [T-109](../../specs/T-109-chat-approval-mode-and-card-ui.md) 与 [T-110](../../specs/T-110-settings-security-policy-redesign.md)。

## 后果（好的和坏的）

- **好的**：外部工具 fail-closed 默认安全；对话权限一键按会话切换；信任授权与业务代码解耦并持久可撤销；`command-guard` 体积大幅收敛；未绑定工作区彻底无假目录隐患。
- **坏的 / 残余边界**：SQLite v9 需删除本地旧库重建；`full_auto` 下 PowerShell 特殊词法绕过毁灭性命令基线仍属 `D-006` 残余边界（仅 `full_auto` 暴露面保留，其余模式不直通 `ShellExec`）；`T-108` 单次契约改造涉较多跨层文件，合并前需严格按文件边界收口。

## 如何机械地守住这个决策

- **`crates/agent-core` 与 `crates/approval-policy`**：核心 6 步管线单测锁定优先级（硬底线 > 扩展 Hook > `read_only` 拦截 > 工作区边界与 `Read`/`Write` 分权 > 实时 `TrustLookup` 信任记忆 > `(Mode, Capability)`）、`read_only` 下区外 `cwd` 的 `exec` 直接 `Deny`、区外只读授权在 `auto_edit` 下不得放行 `WorkspaceWrite`、目录参数记忆取目录本身而非父目录、未知/未覆写工具默认为 `ExternalAction`、伪造 `option_id` / 未绑定工作区请求 `Workspace` 作用域 / 盘符与系统家目录记住均返回错误；`workspace_layering/anti_copy_and_guards.rs`（G-07）继续拦截 `approval-policy` 硬编码内置工具名，并登记瘦身后 `command-guard` 唯一高危基线入口函数。
- **`crates/command-guard`**：锁定 7 类高危命令全覆盖矩阵（含 `sudo`/`runas`/`Start-Process -Verb RunAs` 与 `shutdown`/`Stop-Computer`）、PowerShell 引号/点号/冒号绕过矩阵、禁止前缀提取工具矩阵（`find`/`xargs`/`env`/`chmod`/`sh`/`python`/`npx`/`bunx`/`pnpx` 等）以及 `CommandPrefix` 提取与第 5 步匹配双复检危险参数禁区矩阵（`cargo --config`/`--manifest-path`、`bun --preload`/`-r`/`-c`、`git -c`/`--git-dir`/`--ext-diff`/`--output`）；移除旧 `CommandAnalyzer` 测试残留。
- **`crates/storage-sqlite`**：`schema.rs` 断言 `CURRENT_SCHEMA_VERSION == 9` 与 `sessions.approval_mode` 读写/更新/回退重读（`snapshots.rs`）及枚举约束。
- **`src-tauri`**：更新 `tests/config_contract.rs`（36 项命令、`capabilities/default.json`、`permissions`）、`tests/ipc_contract/`（`SecurityPolicyDto`/`SaveSecurityPolicyInput`/`RevokeWorkspaceTrustInput` 全 4 变体/`ApprovalDecisionDto`/`RememberPayload`/`ApprovalRequested`/`SetSessionApprovalModeInput` 的 `camelCase` 黄金线协议与未知字段拒绝断言，并含反向契约测试断言 `save_security_policy` 拒绝携带 `workspaceTrust`）、`agent-runtime` 并发写盘（含 `save_security_policy` 与 `resolve_approval(Workspace)`/`revoke_workspace_trust` 交错）与精确回滚测试及 `tests/layering.rs` G-11 守卫。
- **前端**：`src/test/ipc-golden-contract.test.ts` 与 Rust DTO 锁死双端字段；`design-guard` 与 E2E 守卫新对话模式切换与设置页分组交互。
