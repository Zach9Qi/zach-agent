---
status: todo
updated: 2026-12-12
task: T-113
---

# T-113 修订前端分层守卫并将 `src/app/hooks/` 领域状态机下沉至 `features/<domain>/state/`

## 目标
将滞留在 `src/app/hooks/` 的 10+ 个单域业务状态机与纯转换迁回各自 `src/features/<domain>/state/`，让 `src/app/` 回归极薄工作台组合壳，并通过 ESLint 机械守卫禁止 `app` 层直接导入业务 `services` 以杜绝回潮（见 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 第 2 节，演进 [ADR-0003](../architecture/adr/0003-layering-enforcement.md)）。

## 范围
- 前置依赖：须在 [T-108](T-108-approval-core-and-ipc-redesign.md)、[T-109](T-109-chat-approval-mode-and-card-ui.md) 与 [T-110](T-110-settings-security-policy-redesign.md) 全部合并入 `main` 后实施（确保涵盖 `T-109` 新增的 `use-session-approval-mode.ts` 与 `T-108` 新增的 `refreshSecurityPolicy`/`revokeWorkspaceTrust`）。
- 做：
  1. **共享纯工具抽离**：将 `detectFallbackPlatform` 从 `session-helpers.ts` 迁入 `src/shared/platform.ts`，消除 `settings` 对 `chat` helper 的跨引。
  2. **按领域迁入 `src/features/<domain>/state/`**：
     - `src/features/chat/state/`：`session-helpers.ts`、`chat-coordinator.ts`（原 `workbench-coordinator.ts`）、`use-session-transcript-actions.ts`、`use-chat-sessions.ts`、`use-chat-stream-runner.ts`、`use-session-approvals.ts`、`use-session-approval-mode.ts`、`use-session-workspace.ts`、`use-session-rewind.ts`、`use-session-compaction.ts`、全部同级 hook 单测，以及对外薄聚合入口 `use-chat-domain.ts`（同时将原 `use-workbench-controller.ts:3,207` 的 `parseCompactSlashCommand` 消费收口进 `use-chat-domain.ts`）；
     - `src/features/settings/state/`：`use-runtime-settings.ts`；
     - `src/features/terminal/state/`：`use-terminal-sessions.ts`；
     - `src/features/right-pane/state/`：`use-right-pane.ts`（同步更新 `src/app/App.window-resize.test.tsx:6,251` 对 `use-right-pane` 的导入路径，或将该纯 hook 单测迁入 `src/features/right-pane/state/`）。
  3. **瘦身 `src/app/` 为极薄组合壳**：`src/app/hooks/` 仅保留 `use-workbench-controller.ts`（串联 4 个领域状态入口及少量跨面板回调，如 `onApiKeyReady`、提交 `Workspace` 信任后 `refreshSecurityPolicy`、切模型后 `refreshSessionContextStatus`、窄屏侧栏/右栏互斥及主题/窗口壳控制）；精简 `src/app/App.tsx` 中间切片透传。
  4. **升级 `eslint.config.js` 分层守卫与同步路由/文档**：
     - 在 `boundaries/files` 中将 `src/services/window.ts` 标注为 `services-shell`；在 `boundaries/dependencies` 的 `app` 策略中先 `disallow` `services`（报错信息指明迁入 `src/features/<domain>/state/`），再在其后显式 `allow` `services-shell`（利用 `boundaries` 后匹配生效机制，`eslint.config.js:143`）；
     - 保持 `features` 间禁止互相 import、同 `feature` 子目录互引放行、`services` 独占 `@tauri-apps/*` 与 `App.tsx` 独占 `dev-only` 全部既有不变量；
     - 在 `src/test/layering.test.ts` 补齐 `app -> 业务 services` 拦截、`app -> services-shell` 放行与 `features/<domain>/state -> services` 放行正反样例；
     - 同步清理 `harness/bin/ci_scope.py:114` 中因迁出已不存在的 `src/app/hooks/use-right-pane.ts` 单文件条目（`E2E_SMOKE_PREFIXES` 已包含 `src/features/right-pane/`）并更新 `harness/tests/test_ci_scope.py:313`（确保 `test_e2e_hint_mappings_point_to_existing_repo_paths` 绿灯）；
     - 同步更新 `docs/architecture/overview.md` 前端分层章节与 `docs/architecture/adr/0003-layering-enforcement.md`（维持 `accepted` 并注明由 `ADR-0029` 演进）。
- 不做：
  - 不修改任何 Rust 文件、`Cargo.toml`、`src/types/ipc-*.ts` 或 `harness/policy.json`（与 `T-112` 在 Wave 1 保持零生产代码冲突）。
  - 不改变任何用户可见 UI 布局、样式、文案或交互行为。

## 行为规格
1. **`app` 层防回流机械守卫**：
   - 给定 `src/app/` 下任意文件导入 `@/services/chat`、`@/services/settings`、`@/services/terminal`、`@/services/app-info`、`@/services/opener` 或 `@/services/ipc-error`，当运行 `bun run lint` 时，那么必须触发 `boundaries/dependencies` 报错并给出迁入 `src/features/<domain>/state/` 的修复提示；当导入 `@/services/window` 时正常放行。
2. **特性隔离零松动**：
   - 给定 `src/features/chat/state/*` 导入 `@/features/settings/*` 或 `@/features/terminal/*`，当运行 `bun run lint` 时，那么必须继续被拦截；导入同域 `@/features/chat/*`、`@/services/*`、`@/shared/*`、`@/lib/*`、`@/types/*` 正常放行。
3. **运行期交互、路径映射与视觉零回归**：
   - 给定全部 `App*.test.tsx`、各 feature 单测、`test_ci_scope.py` 及 Playwright 冒烟/审批套件，当完成状态机迁移后运行时，那么所有测试零回归且工作台冷启动、流式对话、审批、设置保存、终端与右栏切换行为完全一致。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `eslint.config.js` 新分层规则、`layering.test.ts` 与 `test_ci_scope.py` 全绿，全仓零死导出/死重导出 | `bun run lint`、`bun run test -- src/test/layering.test.ts src/test/frontend-hygiene.test.ts` 与 `python -m unittest harness/tests/test_ci_scope.py` |
| A2 | `src/app/hooks/` 仅保留顶层工作台组合根，全量前端单测与构建全绿 | `bun run test` 与 `bun run build` |
| A3 | 顶层壳层 `App.tsx` 改动经定向 Playwright E2E 验证零布局/交互回归 | `bunx playwright test e2e/smoke.spec.ts e2e/approval-workspace.spec.ts` |
| A4 | 完整本地门禁全绿（含 `design-guard`、`arch`、`docs`） | `python harness/bin/hx.py gate` |

## 设计要点
- 除 `src/app/App.window-resize.test.tsx:6,251` 直接单测 `use-right-pane` 外，其余 9 份 `src/app/App*.test.tsx` 与 `desktop-harness.test.helper.ts` 均仅通过 `./App` 交互，零直引 `src/app/hooks/*`；4+ 份 `hooks/*.test.*` 随源码平行迁入 `src/features/chat/state/`。
- `use-chat-domain.ts` 返回对象须避免挂入全仓未读字段（防止触发 `H-057` 间接保活未消费服务导出）。
- 与 `T-112` 在 Wave 1 并行，仅在 `ci_scope.py` / `test_ci_scope.py` / `overview.md` 存在互不相交的局部行更新。

## 待澄清
无。
