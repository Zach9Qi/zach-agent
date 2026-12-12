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
     - `src/features/chat/state/`：`session-helpers.ts`、`chat-coordinator.ts`（原 `workbench-coordinator.ts`）、`use-session-transcript-actions.ts`、`use-chat-sessions.ts`、`use-chat-stream-runner.ts`、`use-session-approvals.ts`、`use-session-approval-mode.ts`、`use-session-workspace.ts`、`use-session-rewind.ts`、`use-session-compaction.ts`、全部同级 hook 单测，以及对外薄聚合入口 `use-chat-domain.ts`；
     - `src/features/settings/state/`：`use-runtime-settings.ts`；
     - `src/features/terminal/state/`：`use-terminal-sessions.ts`；
     - `src/features/right-pane/state/`：`use-right-pane.ts`。
  3. **瘦身 `src/app/` 为极薄组合壳**：`src/app/hooks/` 仅保留 `use-workbench-controller.ts`（串联 4 个领域状态入口及少量跨面板回调，如 `onApiKeyReady`、提交 `Workspace` 信任后 `refreshSecurityPolicy`、切模型后 `refreshSessionContextStatus`、窄屏侧栏/右栏互斥及主题/窗口壳控制）；精简 `src/app/App.tsx` 中间切片透传。
  4. **升级 `eslint.config.js` 分层守卫与同步文档**：
     - 在 `boundaries/files` 中将 `src/services/window.ts` 标注为 `services-shell`，禁止 `app` 层导入非 `services-shell` 的业务 `services`（报错信息指明迁入 `src/features/<domain>/state/`）；
     - 保持 `features` 间禁止互相 import、同 `feature` 子目录互引放行、`services` 独占 `@tauri-apps/*` 与 `App.tsx` 独占 `dev-only` 全部既有不变量；
     - 在 `src/test/layering.test.ts` 补齐 `app -> 业务 services` 拦截、`app -> services-shell` 放行与 `features/<domain>/state -> services` 放行正反样例；
     - 同步更新 `docs/architecture/overview.md` 与 `docs/architecture/adr/0003-layering-enforcement.md`（状态维持 `accepted` 并注明由 `ADR-0029` 演进）。
- 不做：
  - 不修改任何 Rust 文件、`Cargo.toml`、`src/types/ipc-*.ts` 或 `harness/`（与 `T-112` 在 Wave 1 并行零代码冲突）。
  - 不改变任何用户可见 UI 布局、样式、文案或交互行为。

## 行为规格
1. **`app` 层防回流机械守卫**：
   - 给定 `src/app/` 下任意文件导入 `@/services/chat`、`@/services/settings`、`@/services/terminal`、`@/services/app-info`、`@/services/opener` 或 `@/services/ipc-error`，当运行 `bun run lint` 时，那么必须触发 `boundaries/dependencies` 报错并给出迁入 `src/features/<domain>/state/` 的修复提示；当导入 `@/services/window` 时正常放行。
2. **特性隔离零松动**：
   - 给定 `src/features/chat/state/*` 导入 `@/features/settings/*` 或 `@/features/terminal/*`，当运行 `bun run lint` 时，那么必须继续被拦截；导入同域 `@/features/chat/*`、`@/services/*`、`@/shared/*`、`@/lib/*`、`@/types/*` 正常放行。
3. **运行期交互与视觉零回归**：
   - 给定现有全部 `App*.test.tsx`、各 feature 单测及 Playwright 冒烟/核心交互套件，当完成状态机迁移后运行时，那么所有测试零回归且工作台冷启动、流式对话、审批、设置保存、终端与右栏切换行为完全一致。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `eslint.config.js` 新分层规则与 `layering.test.ts` 正反样例全绿，全仓零死导出/死重导出 | `bun run lint` 与 `bun run test -- src/test/layering.test.ts src/test/frontend-hygiene.test.ts` |
| A2 | `src/app/hooks/` 仅保留顶层工作台组合根，全量前端单测与构建全绿 | `bun run test` 与 `bun run build` |
| A3 | 顶层壳层 `App.tsx` 改动经定向 Playwright E2E 验证零布局/交互回归 | `bunx playwright test e2e/smoke.spec.ts e2e/approval-workspace.spec.ts` |
| A4 | 完整本地门禁全绿（含 `design-guard`、`arch`、`docs`） | `python harness/bin/hx.py gate` |

## 设计要点
- 10 份 `src/app/App*.test.tsx` 与 `desktop-harness.test.helper.ts` 均仅通过 `./App` 交互，不直引 `src/app/hooks/*`，迁移成本可控；4+ 份 `hooks/*.test.*` 随源码平行迁入 `src/features/chat/state/`。
- 注意 `use-chat-domain.ts` 返回对象须避免挂入全仓未读字段（防止触发 `H-057` 间接保活未消费服务导出）。
- 与 `T-112` 在 Wave 1 并行，合并阶段仅需在 `docs/architecture/overview.md`（若双方触碰）做轻量行合并。

## 待澄清
无。
