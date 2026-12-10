---
status: doing
updated: 2026-12-10
task: T-079
---

# T-079 前端 hooks 状态网解耦、超限组件拆解与 chat 子域目录化

## 目标
清零 `harness/arch-baseline.json` 中全部剩余前端体量与组件复杂度基线，以显式协调控制器与窄接口取代 `src/app/hooks/` 跨 hook 裸传可变 `RefObject`，并将 `src/features/chat/` 生产文件整理为无环、无退化 barrel 的职责子目录。

## 范围
- 做：
  - 拆解 `src/features/settings/ProviderProfileDialog.tsx` 的草稿模型探测逻辑（`use-profile-draft-probes.ts`）及连接凭据/高级选项表单分区（`ProviderProfileFormSections.tsx`），主文件生产行数降至 ≤ 500 行，清零 `max_prod_lines` 基线。
  - 将 `src/features/chat/ChatWorkspace.tsx#ChatWorkspaceProps`（原 32 字段）与 `src/features/settings/SettingsView.tsx#SettingsViewProps`（原 27 字段）按领域语义分组为结构化 Props 对象，满足 `G-06`（`Props <= 15`），同步拆出 `ChatMessageList` 保持 `ChatWorkspace.tsx` ≤ 500 行且 `composer-fade` 仍位于唯一白名单文件。
  - 将 `src/features/chat/model-switcher/ModelSwitcher.tsx` 的浮层交互、筛选与思考强度/收藏状态抽离至 `use-model-switcher.ts` 并拆分右侧面板组件，满足 `G-06`（`useState <= 8`、`useRef <= 8`）。
  - 彻底清零 `harness/arch-baseline.json` 全部基线字段（`max_prod_lines`、`component_complexity` 等全为空）。
  - 重构 `src/app/hooks/`：新增 `workbench-coordinator.ts` 与 `use-workbench-controller.ts`，以显式同步协调控制器和最小权限窄端口取代 `App.tsx` 与 `use-chat-sessions`、`use-chat-stream-runner`、`use-session-workspace`、`use-session-rewind` 之间裸传 `coordRef`/`runsRef` 及 `setSessions`/`setTranscripts`/`setDrafts` 等内部 React setter，完整保留多会话并发竞态防线，并补充协调器单测。
  - 将 `src/features/chat/` 平铺生产文件按职责迁入 `approval/`、`composer/`、`message/`、`metrics/`、`model-switcher/`、`timeline/` 子目录，保留 `ChatWorkspace.tsx`、`RewindConfirmDialog.tsx`、`MarkdownContent.tsx` 在根级，零循环依赖（`G-02`）、无退化 barrel（`H-045`）；保留所有既有 `src/features/chat/*.test.ts(x)` 文件路径不变，仅更新导入路径，零测试文件删除且不触碰 `harness/test-waivers.json`。
- 不做：
  - 不修改任何后端 Rust 代码（`crates/`、`src-tauri/`、`Cargo.toml`）或 `harness/test-waivers.json`。
  - 不合并双份 Tauri IPC Mock、不拆分巨型前端测试文件（归入 Wave 3）。
  - 不改变既有产品交互、视觉布局与 IPC 契约。

## 行为规格
- 给定全仓前端源码与 `harness/arch-baseline.json`，当运行 `hx check arch` 与 `src/test/arch-guard.test.ts`，那么 `arch-baseline.json` 全部基线为空，且 `ProviderProfileDialog`、`ModelSwitcher`、`ChatWorkspace`、`SettingsView` 及全部新建模块满足 `G-04`（≤ 650 行，改动文件 ≤ 500 行）与 `G-06`（`useState <= 8`、`useRef <= 8`、`Props <= 15`）。
- 给定切会话、新建空白会话、ack 到达前切离、ack 到达前取消、后台流持续输出、会话删除防复活、并发工作区保存与回退预览失效保护，当经 `WorkbenchCoordinator` 与各领域 hook 执行并发序列，那么所有竞态防线行为与重构前一致。
- 给定 `src/features/chat/` 嵌套子目录模块，当运行 ESLint `boundaries`、`src/test/layering.test.ts` 与 `src/test/frontend-hygiene.test.ts`，那么同 feature 内部互引放行、跨 feature 依赖仍被拦截、全仓零静态运行时循环依赖且零死导出/死重导出。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `harness/arch-baseline.json` 彻底清零，G-04/G-06/G-10、分层边界、零循环依赖与前端卫生守卫全绿 | `python harness/bin/hx.py check arch; bun run test -- src/test/arch-guard.test.ts src/test/layering.test.ts src/test/frontend-hygiene.test.ts src/test/design-tokens.test.ts` |
| A2 | `src/app/hooks/` 协调控制器及全部前端单测、类型检查与 ESLint 全绿，零测试文件删除 | `bun run typecheck; bun run lint; bun run test` |
| A3 | 生产构建与核心烟雾 E2E 路径全绿 | `bunx vite build; bunx playwright test e2e/smoke.spec.ts` |
| A4 | 完整门禁全绿且无新增 `test-waivers.json` 改动 | `python harness/bin/hx.py gate` |

UI 任务核对：样式全部沿用既有 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，视觉布局与行为零回归并通过 `e2e/smoke.spec.ts` 验证。

## 设计要点
- `WorkbenchCoordinator`（`src/app/hooks/workbench-coordinator.ts`）以纯 TypeScript 封装会话视图序号（`loadSeq`/`listSeq`/`newSessionViewId`）、加载/删除/重命名集合、活跃/待 ack 运行注册表与进程内终态快照缓存，并按最小权限拆出 `SessionStoreCoordPort`、`StreamRunnerCoordPort`、`WorkspaceCoordPort`、`RewindCoordPort` 四个窄接口供各 hook 消费，通过 `useState(createWorkbenchCoordinator)` 持有稳定实例避免渲染期触碰 ref。
- `useChatSessions` 成为会话列表、转录、草稿与加载错误的唯一写入方，向 `useChatStreamRunner` 暴露领域语义化的 `StreamSessionSink`（代替 6 个裸 `Dispatch<SetStateAction<...>>`）。
- `ChatWorkspaceProps` 按 `runtime` / `conversation` / `workspace` / `approvals` / `rewind` / `scroll` 6 个语义切片组织（顶层 9 字段）；`SettingsViewProps` 按 `appearance` / `runtime` / `security` / `terminal` 4 个语义切片组织（顶层 12 字段）。
- `src/features/chat/` 按 `approval/`、`composer/`、`message/`、`metrics/`、`model-switcher/`、`timeline/` 建子目录，各调用方直引具体模块不引入退化 barrel；全部既有 `*.test.ts(x)` 保持原路径确保不触碰 `harness/test-waivers.json`。

## 待澄清
无。
