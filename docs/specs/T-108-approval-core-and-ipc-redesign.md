---
status: done
updated: 2026-12-12
task: T-108
---

# T-108 审批重构后端核心、IPC 黄金契约与前端最小绿灯收敛

> 架构契约见 [ADR-0028](../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md) 与 [执行计划](../exec-plans/completed/approval-redesign.md)。

## 目标
落地 `ToolCapability` SPI、三档会话 `ApprovalMode`（SQLite v9）、6 步线性 `approval-policy` 管线与实时 `TrustLookup`、`command-guard` 瘦身（保留完整 7 类高危基线与危险参数复检）、极简 `policy.json`（含读写分权 `workspaceTrust`）、未绑定工作区解耦、单源 `ApprovalPrompt` / `RememberOption` / 异步 `resolve_approval`、新增第 35/36 项 IPC 命令（`set_session_approval_mode` 与 `revoke_workspace_trust`）及前端共享契约与旧消费点最小绿灯收敛。

## 范围
- **Rust 侧全量落地**：
  - `crates/agent-core/`：删除 `ToolPolicyMetadata`、`PathArgAccess`、`PathArgSpec`、`CommandArgSpec`、`SessionAlwaysScope`、`RiskLevel`；新增 `ToolCapability`（`ReadOnly | WorkspaceWrite | ShellExec | ExternalAction`，默认 `ExternalAction`）、`PathAccessKind`、`ExtractedPathArg`、`BeforeToolCall`、`ApprovalMode`、`RememberScope`、`RememberPayload`（其中 `ExternalDirectory { canonical_dir, access: PathAccessKind }` 区分读写权限）、`RememberOption`、`ApprovalPrompt`、`ShellKind`（从 `terminal-pty` 迁入、保持 `#[serde(rename_all = "camelCase")]` 并由 `terminal-pty` 再导出）；更新 `Tool::{capability, extract_paths, extract_command}`、`Hook::before_tool`、`ApprovalRequest`、`ApprovalDecision::{Approve, Deny { reason }}`、`SessionRecord.approval_mode`、`Storage::update_session_approval_mode`、`tool_approval.rs`（多 Hook 汇聚：`Deny > RequireApproval > Allow`，多 `RequireApproval` 或扩展 Hook 收紧时清空 `remember_options`）与 `tool_dispatch.rs`。
  - `crates/workspace-sandbox/`：完整保留跨平台防逃逸能力，补充无工作区根目录的独立路径合法性校验，以及外部目录目标提取（已存在目录取其本身、文件/不存在路径回溯最深已存在父目录）与禁止记忆目录判别（盘符根 / 系统根 / 用户家目录）。
  - `crates/command-guard/`：瘦身删除 `CommandAnalyzer`、`SimpleCommand`、`CommandParseIssue` 与泛化 `commandPattern` 解析，保留：① **完整 7 类高危毁灭性命令基线**（含 `shutdown`/`reboot`/`Stop-Computer` 关机重启与 `sudo`/`su`/`doas`/`runas`/`pkexec`/`gsudo`/`Start-Process -Verb RunAs` 提权）及空语句检查唯一入口（供 `approval-policy` 与 `tool-terminal` 共享）；② 按 `ShellSyntax` 保守单命令安全前缀提取与匹配双复检器（子命令工具取 2 段、其余取 1 段；禁止 Shell/解释器/`npx`/`bunx`/`pnpx`/`env`/`xargs`/`find`/`chmod`/`chown`/`icacls`/`takeown`/删除/下载工具；提取与匹配期均强制复检 `git`/`cargo`/`bun`/`npm`/`pnpm` 危险参数禁区，含 `bun -c`）；③ 保守内置只读命令白名单（`git status` / `git diff` / `git log` / `git branch` 只读查看 / `ls` / `pwd`，同样经无元字符与危险参数双复检）。
  - `crates/approval-policy/`：删除 `rule_eval.rs`、`DEFAULT_PATH_ARG_KEYS`、`DEFAULT_COMMAND_ARG_KEYS` 与自定义规则/风险等级模型；定义零运行时依赖 `TrustLookup: Send + Sync` trait（含 `NoopTrustLookup`）；重写 6 步线性管线（1 硬底线 → 2 扩展 `Hook::before_tool` 只紧不松 → 3 `read_only` 非只读直接 `Deny` → 4 工作区边界与读写分权 `extraDirs` → 5 内置只读白名单 / 实时 `TrustLookup` → 6 `(ApprovalMode, ToolCapability)`）；`PolicyConfig.workspace_root` 改为 `Option<PathBuf>`，保留仅限只读的 `read_only_allowed_roots`（供 `exec` 溢写日志读取）。
  - `crates/tool-fs/`、`crates/tool-terminal/`：7 个内置工具移除 `policy_metadata`，实现 `capability` / `extract_paths` / `extract_command`；将 `crates/tool-terminal/src/lib.rs`（`TerminalTool::validate_command` 移除 `CommandAnalyzer` 依赖并迁移至瘦身后 `command-guard` 高危基线与空语句入口）及 `tool-terminal` 相关测试（`tests/pty_tools.rs`、`src/tests/process.rs`）同步迁移。
  - `crates/terminal-pty/`：`pub use agent_core::ShellKind`（保持 `camelCase`），保留 `ShellKind -> ShellSyntax` 映射。
  - `crates/storage-sqlite/`：`CURRENT_SCHEMA_VERSION` 升至 `9`（不写旧版迁移），`sessions` 表新增 `approval_mode TEXT NOT NULL DEFAULT 'auto_edit'` 及 `CHECK` 约束，实现 `update_session_approval_mode`，并核对 `sessions.rs` 与 `snapshots.rs` 共用 `map_session_row` 同步读取 `approval_mode`。
  - `crates/agent-runtime/`：重写 `policy_config.rs`（`defaultMode`、`protectedPaths`、含读写分权且按 `canonicalDir` 去重升级的 `extraDirs` 的 `workspaceTrust`）；重写 `approval/session.rs`（`SessionTrust` 与实时只读视图 `RuntimeTrustView: TrustLookup`，于删会话/回退/切工作区/切有效 `ShellKind` 清空）；重写 `approval/assembly.rs` 并删除 `unbound_policy_anchor_dir`、`UNBOUND_WORKSPACE_APPROVAL_KEY` 与 `build_unbound_terminal_tools_and_engine`（未绑定工作区仅装配 `terminals` 与不依赖工作区的外部工具）；更新 `dto/{approval, policy, session, stream}.rs`（定义带 `rename_all_fields = "camelCase"` 的 `ApprovalDecisionDto` 与 `RevokeWorkspaceTrustInput`/`RevokeTrustTargetDto` 四变体，收窄 `SaveSecurityPolicyInput` 为 `{ defaultMode, protectedPaths }` 并加 `deny_unknown_fields`）；将 `resolve_approval` 与槽位 `resolve_lock` 升级为 `async`（`tokio::sync::Mutex`），在 `policy_write_lock` 保护下增量追加单条工作区信任并原子写盘、唤醒失败时仅精确回滚本次新增项；`save_security_policy` 须在持 `policy_write_lock` 后读取最新 `workspaceTrust` 合并写盘；实现 `set_session_approval_mode` 与 `revoke_workspace_trust`（单向收缩撤销）。
  - `src-tauri/`：新增 `set_session_approval_mode` 与 `revoke_workspace_trust` 命令，并将 `resolve_approval` 改为 `async`；更新 `commands.rs`、`lib.rs`、`build.rs`、`capabilities/default.json`、`permissions/`、`tests/config_contract.rs`（**36** 项命令）、`tests/ipc_contract/`（含 `RevokeWorkspaceTrustInput`/`ApprovalDecisionDto`/`RememberPayload` 的 `camelCase` 黄金线协议与反向契约测试锁定 `save_security_policy` 拒绝携带 `workspaceTrust` 或未知字段）、`tests/layering.rs`（G-11 守卫对齐新结构）与 `tests/workspace_layering/anti_copy_and_guards.rs`（G-07 登记瘦身后 `command-guard` 唯一高危基线入口）。
- **前端契约与最小绿灯收敛**：
  - 更新 `src/types/{ipc-common, ipc-policy, ipc-chat, ui-chat}.ts`、`src/shared/builtin-tools.ts`、`src/services/chat.ts`（增 `setSessionApprovalMode`）、`src/services/settings.ts`（增 `revokeWorkspaceTrust`、更新 `saveSecurityPolicy` 签名）、`src/test/`（含 `ipc-golden-contract.test.ts` 与 `tauri-mock-core.ts`）、`e2e/tauri-mock.ts`。
  - 删除已作废的 `src/features/settings/SecurityRuleDialog.tsx`。
  - 对 `src/app/App.tsx`、`src/app/hooks/`（含 `use-runtime-settings.ts` 新增 `refreshSecurityPolicy` 与 `revokeWorkspaceTrust`，`use-workbench-controller.ts` 整包返回 `approvalMode` 切片并在 `App.tsx` 原样透传至 `<ChatWorkspace approvalMode={...} />` 与 `<SettingsView security={{ ..., onRevokeWorkspaceTrust }} />`）、`src/features/settings/SettingsView.tsx`（为 `SettingsSecuritySlice` 新增 `onRevokeWorkspaceTrust` 并透传至 `SecurityPolicySection`）、`ApprovalCard.tsx`、`SecurityPolicySection.tsx`、`security-policy-draft.ts`、`settings-index.ts` 及受破坏旧测试/E2E 断言做**最小编译与绿灯收敛**，不提前展开 `T-109` 与 `T-110` 的完整交互/样式重做。
  - 完成验收后将 [ADR-0028](../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md) 标为 `accepted` 并把 [ADR-0009](../architecture/adr/0009-approval-policy-and-workspace-boundary.md) 标为 `superseded`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` / `command-guard` / `workspace-sandbox` / `approval-policy` 核心契约测试全绿（含未知工具 `ExternalAction` fail-closed、`read_only` 下区外 `cwd` 的 `exec` 直接 `Deny`、外部目录 `Read`/`Write` 分权、目录参数取目录本身、7 类高危命令基线、`find`/`xargs`/`env`/`chmod`/`npx`/`bunx`/`pnpx` 及 `cargo`/`bun -c`/`git` 危险参数禁区回归矩阵） | `cargo test -p agent-core -p command-guard -p workspace-sandbox -p approval-policy` |
| A2 | `storage-sqlite` Schema v9 与 `sessions.approval_mode` 读写/更新/回退重读及 `tool-fs`/`tool-terminal`（含 `validate_command` 迁移）测试全绿 | `cargo test -p storage-sqlite -p tool-fs -p tool-terminal` |
| A3 | `agent-runtime` 与 `src-tauri` 集成/契约/分层测试全绿（36 命令、`option_id` 伪造拦截、`RevokeWorkspaceTrustInput`/`ApprovalDecisionDto`/`RememberPayload` `camelCase` 黄金线协议、`save_security_policy` 拒收 `workspaceTrust` 反向契约、异步 `resolve_approval`/`save_security_policy`/`revoke_workspace_trust` 并发交错与精确回滚、未绑定工作区仅 `terminals`、实时 `RuntimeTrustView` 同轮生效、G-07/G-11） | `cargo test -p agent-runtime -p zach-agent` |
| A4 | 双端黄金契约、前端单测、E2E 守卫与全仓门禁全绿（不引入类型逃逸与 `RiskLevel` 残留） | `python harness/bin/hx.py gate --base main` |

## 设计要点
- 所有记忆项授权统一经后端 `RememberOption` ID 与负载二次校验证实，前端绝不直接构造规则对象回写信任库。
- `T-108` 合并前确保 `App.tsx` 与 `SettingsView.tsx` 已预通整包 `ChatWorkspaceProps.approvalMode`、`refreshSecurityPolicy` 与 `SettingsSecuritySlice.onRevokeWorkspaceTrust`，使后续 [T-109](T-109-chat-approval-mode-and-card-ui.md) 与 [T-110](T-110-settings-security-policy-redesign.md) 彻底无共享文件冲突。

## 待澄清
无（核心设计决策已全部拍板，见 [ADR-0028](../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md)）。
