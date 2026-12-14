---
status: todo
updated: 2026-12-14
task: T-152
---

# T-152：外部目录首次一次性信任 `Dialog` 与「安全与权限」信任态管理 UI

## 目标

在用户首次绑定未决信任的外部目录时弹出唯一一次标准信任确认对话框，并将工作区内容信任态的查看、一键切换与撤销收口至既有「安全与权限 → 工作区持久信任」与工作区胶囊中（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 3 节与 [patterns.md](../design/patterns.md) 第 7 节）。

## 范围

- **做**：
  - **跨 feature 共享状态提升与串行同步**（严守 `src/test/layering.test.ts`：`features/chat` 禁引 `features/settings`）：
    - `src/features/settings/state/use-runtime-settings.ts`：统一托管权威 `securityPolicy`（含初始异步加载态 `securityPolicy === null`）及串行化写操作 `setWorkspaceContentTrust`（与 `SecurityPolicySection.tsx` 的 `queueRef` 共用同一串行队列并在成功返回后以权威 `SecurityPolicyDto` 刷新共享态，杜绝聊天工作区授权后被设置页旧状态覆盖）；
    - `src/app/App.tsx` 与 `src/app/hooks/use-workbench-controller.ts`：将只读 `securityPolicy` 与 `onSetWorkspaceContentTrust` 双向透传给 `ChatWorkspace.tsx` 与 `SettingsView.tsx`；
    - `src/features/chat/ChatWorkspace.tsx`、`src/features/chat/state/use-chat-domain.ts`、`src/features/chat/state/use-session-workspace.ts`：承接工作区绑定时的信任判定与更新回调。
  - `src/features/chat/composer/`：新增 `WorkspaceContentTrustDialog.tsx`，在 `WorkspacePicker.tsx`（及会话绑定新目录路径）检测到 `securityPolicy !== null` 且所选目录在 `securityPolicy.workspaceTrust` 中尚无 `contentTrust`（既非 `"trusted"` 亦非 `"untrusted"`）时弹出唯一一次 `Dialog` 确认并调用 `onSetWorkspaceContentTrust`；在工作区胶囊内提供当前工作区内容信任态的轻量切换入口。
  - `src/features/settings/`：更新 `SettingsView.tsx`、`SecurityPolicySection.tsx`、`SecurityWorkspaceTrustGroup.tsx` 与 `settings-index.ts`，在每个工作区区块内并列展示「工作区规则与技能内容信任」状态行（与命令前缀、额外目录、外部工具同组，支持切换「已信任 / 暂不信任」或撤销重置为未确认），同步更新设置搜索词。
  - `harness/arch-baseline.json`：移除 `T-150` 暂记的 `src/services/settings.ts#setWorkspaceContentTrust` 死导出条目。
- **不做**：
  - 不修改 Rust 后端与 IPC 契约（已在 `T-150` 完成）；不新建第二套工作区信任管理页；不新增 E2E 文件（常规 UI 交互变更走组件单测 + `design-guard` + 主会话内置浏览器双模式验收）。

## 行为规格

1. **首次一次性弹窗、加载态守卫与焦点规则**：当 `securityPolicy === null`（初始异步加载尚未完成）时，绝不误判目录为未确认或弹出 `WorkspaceContentTrustDialog`；仅当 `securityPolicy !== null` 且用户绑定了一个 `contentTrust` 未记录的外部目录时，弹出标准 `Dialog`（`src/lib/ui/dialog.tsx`），说明“信任后将自动加载该目录内的规则文件与局部技能；文件写入与终端命令仍按会话权限模式审批”；默认焦点落在安全侧「暂不信任」（描边按钮），主动作「信任此工作区」（唯一实心按钮）居右；点「暂不信任」落盘 `"untrusted"`、点「信任此工作区」落盘 `"trusted"`、按 `Escape`/点遮罩取消保留未决但不自动加载。
2. **不重复打扰与跨页串行一致**：一旦目录已记录 `"trusted"` 或 `"untrusted"`，后续在该目录新建会话、切换回该目录或重新打开工作区均不再自动弹窗；在聊天工作区弹窗授权后立即切到设置页修改保护路径或默认模式，经统一串行队列消费最新 `SecurityPolicyDto`，绝不把刚写入的 `contentTrust` 覆盖回旧值；用户可在工作区胶囊或「安全与权限 → 工作区持久信任」随时手动切换。
3. **安全与权限统一收口**：`SecurityWorkspaceTrustGroup` 展示带有 `contentTrust`（哪怕其余三项命令/目录/工具为空）的工作区区块，支持一键在 `trusted`/`untrusted` 间切换（调 `setWorkspaceContentTrust`）、单项撤销（`revokeWorkspaceTrust({ target: { kind: "content_trust" } })`）及工作区「清空」（一并清空 `contentTrust`）；失败时回滚乐观状态并显示内联 `role="alert"`。
4. **样式与去 AI 味合规**：仅使用 [tokens.md](../design/tokens.md) 语义类，零卡片套卡片、零彩色左竖条、零硬编码色值、零原生表单控件，`design-guard` 零未豁免报错。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `securityPolicy === null` 加载态不误弹、首次绑定未决目录弹窗且默焦「暂不信任」、已决目录不重复弹窗、跨工作区/设置页串行写入无覆盖与失败回滚逻辑通过 | 前端组件与状态单测 | `bun run test -- src/features/chat/composer src/features/settings src/app/App.workbench.test.tsx` |
| A2 | `dead_exports` 清零、`design-guard` 零违规与全量门禁全绿；基于主会话内置浏览器核对亮/暗双模式符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 静态守卫 + 双模式视觉核查 | `bun run lint; bun run test -- src/test/frontend-hygiene.test.ts; python harness/bin/hx.py gate` |

## 设计要点

- **路径匹配一致性**：前端查找当前绑定目录是否已存在信任记录时，复刻与后端等价的展示路径规范化辅助函数（大小写与斜杠在 Windows 归一化），防止因路径表示差异误触发二次弹窗；最终落盘与权威判真仍以 Rust `policy_config` 为准。
- **与 `T-151` 并行零冲突**：本任务纯前端改动，仅依赖 `T-150` 导出的 `setWorkspaceContentTrust` 与 `SecurityPolicyDto.workspaceTrust[k].contentTrust`，可在 Wave 2 与 `T-151` 双 worktree 并行开发。

## 待澄清

- 无。
