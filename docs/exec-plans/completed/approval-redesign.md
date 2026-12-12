---
status: done
updated: 2026-12-12
---

# 执行计划：审批机制全面重构（Mode × Guardrails × Trust × Hook）

## 目标与完成标准

按 [ADR-0028](../../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md) 落地新一版审批架构：用 `ToolCapability` 与工具自述提取取代硬编码 7 工具及猜键逻辑，引入三档按会话持久化 `ApprovalMode`（`read_only` / `auto_edit` / `full_auto`），以 6 步线性管线重写 `approval-policy`，收敛 `command-guard`、彻底解耦未绑定工作区、去除全链路 `RiskLevel`、升级单源 `ApprovalPrompt` + 两级 `RememberScope`（`Session` / `Workspace`）+ `workspaceTrust` 配置。

完成标准：
- `T-108` 合并后，Rust 全套 crate、Tauri 36 项命令/权限/黄金契约与前端最小编译适配全绿，未绑定工作区仅保留 `terminals` 及独立外部工具，`RiskLevel`/`builtinDefaults`/`customRules`/`SecurityRuleDialog` 彻底移除，`save_security_policy` 收窄且 `revoke_workspace_trust` 单向收缩落地，桌面与 CI 保持可用。
- `T-109` 与 `T-110` 在 `T-108` 合并后可在两个独立 worktree 并行实施且零文件冲突，交付对话区模式切换/升级审批卡交互与设置页三分组重构，并通过 `design-guard` 与亮/暗双模式视觉验证。

## 任务拆分与并行边界

| 阶段 | 任务 | 风险 | 依赖 | 文件所有权摘要 |
|---|---|---|---|---|
| Wave 1（阻塞前置） | [T-108](../../specs/T-108-approval-core-and-ipc-redesign.md)：后端全量重构、36 命令/IPC 黄金契约与前端最小绿灯收敛 | high | - | `crates/**`、`src-tauri/**`、`src/types/**`、`src/shared/builtin-tools.ts`、`src/services/**`、`src/test/**`、`e2e/tauri-mock.ts`、`src/app/App.tsx`、删 `SecurityRuleDialog.tsx` 及消费端最小适配 |
| Wave 2（并行左支） | [T-109](../../specs/T-109-chat-approval-mode-and-card-ui.md)：对话输入舱模式胶囊与升级审批卡 UI | medium | T-108 | 仅限 `src/features/chat/**`、`src/app/hooks/**`、`src/dev/design-specimen/{ApprovalCard,Composer,Conversation}.tsx`、`e2e/approval-workspace.spec.ts`、`e2e/step-timeline-live.spec.ts`、`e2e/screenshot.test.ts`（禁碰 `src/features/settings/` 与 `src/app/App.tsx`） |
| Wave 2（并行右支） | [T-110](../../specs/T-110-settings-security-policy-redesign.md)：`安全与权限` 设置页三分组重构与检索收敛 | medium | T-108 | 仅限 `src/features/settings/**`、`e2e/settings-providers-policy.spec.ts`、`e2e/smoke.spec.ts` 安全 Tab（禁碰 `src/features/chat/` 与 `src/app/`） |

## 关键约束与交接约定

1. **首个正式版本前不做兼容**：SQLite Schema 由 v8 直接升至 v9（删除旧库重建，不写迁移脚本）；`policy.json` 直接启用 `{ defaultMode, protectedPaths, workspaceTrust }` 新结构。
2. **并行零冲突接口**：`T-108` 在 `src/app/App.tsx` 与 `useWorkbenchController` 中预先透传 `ChatWorkspaceProps.approvalMode`（可选切片）与打开设置/工作区授权后的 `refreshSecurityPolicy()`，`SettingsSecuritySlice` 透传 `policy`、`onSavePolicy` 与 `onRevokeWorkspaceTrust`，使 `T-109` 与 `T-110` 各自工作区修改集合完全不相交。
3. **代码规模说明**：`T-108` 为跨端契约破坏性收口批次，包含大量 `command-guard`/`rule_eval`/`SecurityRuleDialog` 删减与跨层重构（预计触发 `hx check pr-size` 提醒）；为保持 `main` 每次合入均绿灯并解锁 `T-109`/`T-110` 并行，本批次保持整批原子合入，同时将完整交互与视觉打磨剥离至 `T-109`、`T-110`。

## 决策日志

- 2026-12-12：人类拍板全部核心架构决策（三档模式、6 步管线、极简 `policy.json`、两级 `RememberScope`、去 `RiskLevel`、未绑定解耦与 `command-guard` 瘦身），零待澄清。
- 2026-12-12：采用 `T-108` 契约+最小绿灯先行、Wave 2 `T-109`/`T-110` 双 worktree 并行交付；规格编号启用 `T-108`～`T-110`。

## 进展

- 2026-12-12：完成 [ADR-0028](../../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md)、本执行计划、[tech-debt.md](../tech-debt.md) `D-006` 更新及 `T-108`/`T-109`/`T-110` 规格创建（PR #208）。
- 2026-12-12：Wave 1 [T-108](../../specs/T-108-approval-core-and-ipc-redesign.md) 合入 `main`（PR #211），完成后端 6 步管线、SQLite v9、36 项 IPC 命令与前端最小绿灯收敛。
- 2026-12-12：Wave 2 并行交付 [T-110](../../specs/T-110-settings-security-policy-redesign.md)（PR #212，设置页「安全与权限」三分组重构）与 [T-109](../../specs/T-109-chat-approval-mode-and-card-ui.md)（PR #213，输入舱权限模式切换与流内审批卡升级），本计划全部完成并归档。
