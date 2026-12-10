---
status: done
updated: 2026-12-10
task: T-077
---

# T-077 前端 shared/dev-only 分层落地、ipc-app-info 与运行态分离、样板页迁出及死代码清零

## 目标
将前端分层演进为 `types → lib（纯通用原语）→ shared / services → features → app` 与独立的 `dev-only`（`src/dev/`）隔离层，使基础 UI 原语彻底摆脱业务 IPC 耦合、开发样板页从 `src/features/` 独立隔离、IPC 类型与前端运行态严格分离，并清零前端死导出、退化 barrel、死 CSS Token 与跨模块重复纯逻辑。

## 范围
- 做：
  - `eslint.config.js` 落地 `shared`（`src/shared/`）与 `dev-only`（`src/dev/`）分层策略（仅 `app-shell` 即 `src/app/App.tsx` 允许依赖 `dev-only`，非 `App.tsx` 的 `src/app/*` 亦禁止依赖），并进一步收紧 `lib` 禁止依赖 `src/types/ipc-*` 与 `src/types/ui-*`；在 `src/test/layering.test.ts` 补齐正/负向违规用例及全仓禁止非 `App.tsx` 静态/动态导入 `src/dev/` 的结构断言，并在 `src/test/frontend-hygiene.test.ts` 统一排除 `src/dev/` 对生产死导出、死 `@utility`、孤儿 `:root` 变量与 `@theme` Token 的消费计数。
  - 将 `provider-icon.tsx`（含单测）、`terminal-shell-icon.tsx`（含单测）、`model-name.tsx`、`model-name-parts.ts`、`settings-group.tsx`（含单测）从 `src/lib/ui/` 迁入 `src/shared/`，同步更新 `harness/eslint/design-guard.js`（`BRAND_ICON_FILE` 与提示信息）、`src/test/design-guard.test.ts` 与相关设计文档路径。
  - 将 `src/types/app-info.ts` 重命名为 `src/types/ipc-app-info.ts`，纳入 `types-ipc` 与 `src/test/ipc-golden-contract.test.ts`（含 `fetchAppInfo` 往返与 Rust `AppInfo` 字段对齐校验）；将 `src/types/ipc-chat.ts` 中仅前端产生的 `"running"` 状态迁入 `src/types/ui-chat.ts`（`TimelineToolCallStatus` / `TimelineStepStatus`），同步更新全部调用方与 `ipc-golden-contract.test.ts`。
  - 将 `src/features/design-specimen/` 迁至 `src/dev/design-specimen/`，更新 `src/app/App.tsx` 动态懒加载路径、`src/app/App.test.tsx`、`src/test/design-tokens.test.ts` 与 `src/test/frontend-hygiene.test.ts`；按 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 3 节与 [testing-strategy.md](../quality/testing-strategy.md) 第 1 节删除样板页高耦合自测 `DesignSpecimen.test.tsx` 与样板页副本 `ApprovalCard.test.tsx`，并在 `harness/test-waivers.json` 登记全部移动/删除测试文件的完整豁免清单。
  - 清零 `harness/arch-baseline.json` 中全部 `dead_exports`（7 项存量及连带失活的 `formatStepMetrics`、`formatDirectionalTokens`，共 9 项）、`dead_reexports`（删除退化 barrel `src/features/chat/trace-steps.ts` 并由调用方直引底层原子模块）与 `unused_css_tokens`（清理 `src/styles.css`、`src/dev/design-specimen/Scales.tsx`、`src/test/design-tokens.test.ts` 与 `docs/design/tokens.md` 中的 `--color-on-accent` / `--on-accent`）；保留 `max_prod_lines` 与 `component_complexity` 供后续批次处理。
  - 抽取跨模块重复前端纯逻辑至 `src/shared/` 与 `src/lib/`：多词搜索分词与 AND 匹配（`src/lib/search-query.ts`）、服务商协议简称与模型合并（`src/shared/provider-models.ts`）、内置工具元数据与文件读取行窗口辅助（`src/shared/builtin-tools.ts`）、剪贴板复制自动复位反馈 Hook（`src/lib/ui/use-copy-feedback.ts`）、选项列表键盘漫游索引（`src/lib/ui/option-navigation.ts`）及通用首行/补零/有界整数解析（`src/lib/format.ts`）。
- 不做：
  - 不修改任何后端 Rust 代码（`crates/`、`src-tauri/`、`Cargo.toml`）。
  - 不重构 `src/app/hooks/` 状态网，不拆解 `ProviderProfileDialog` / `ModelSwitcher` / `ChatWorkspace` / `SettingsView` 复杂度基线（归入 Wave 2 下一批次）。
  - 不合并双份 Tauri IPC Mock 或拆分前端大型单测文件（归入 Wave 3）。

## 行为规格
- 给定任意 `src/lib/` 文件尝试导入 `src/types/ipc-*.ts`、`src/types/ui-*.ts`、`src/shared/*` 或 `src/dev/*`，当运行 ESLint 检查，那么 `boundaries/dependencies` 立即报错并给出修复指引。
- 给定任意 `src/shared/` 文件尝试导入 `src/services/*`、`src/features/*`、`src/app/*`、`src/dev/*` 或 `@tauri-apps/*`，当运行 ESLint 检查，那么 `boundaries/dependencies` 立即报错拦截；而导入 `src/types/*`、`src/lib/*` 与 `src/shared/*` 放行。
- 给定任意 `types`/`lib`/`shared`/`services`/`features`/`main.tsx` 导入 `src/dev/*`，当运行 ESLint 检查，那么 `boundaries/dependencies` 立即报错拦截；仅 `src/app/App.tsx` 允许经 `import.meta.env.DEV ? lazy(() => import("@/dev/design-specimen/DesignSpecimen")) : null` 动态加载，且生产构建 `dist/` 不含 `data-design-specimen`。
- 给定 `src/types/ipc-chat.ts` 与 `src/types/ui-chat.ts`，那么 `ToolCallStatus` 仅含 `"completed" | "error" | "cancelled"`，`TraceStepStatus` 仅含 `"completed" | "cancelled" | "failed"`，前端实时运行态 `"running"` 归入 `TimelineToolCallStatus` / `TimelineStepStatus` 且由 `ipc-golden-contract.test.ts` 锁死双向对齐；`src/types/ipc-app-info.ts` 纳入 `types-ipc` 与 `AppInfo` 字段对齐断言。
- 给定所有生产源码与样式表，当运行 `frontend-hygiene.test.ts` 与 `hx check arch`，那么 `dead_exports`、`dead_reexports`、`unused_css_tokens` 全部归零且全站无新增死导出或重复辅助逻辑；所有 UI 交互行为与迁移前保持一致。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `shared` / `dev-only` / `lib` 分层规则、零循环依赖与 `design-guard` 品牌图标路径收口正反样例全部通过 | `bun run test -- src/test/layering.test.ts src/test/design-guard.test.ts src/test/design-tokens.test.ts` |
| A2 | `ipc-app-info` 规范化、`"running"` 前端态分离与 G-09 双端契约扫描全部通过 | `bun run test -- src/test/ipc-golden-contract.test.ts src/features/app-info/AppInfoPanel.test.tsx src/features/chat/trace-steps.test.ts` |
| A3 | 死导出、退化 barrel、死 CSS Token 基线清零与跨模块抽取逻辑单测、全量前端单测/类型/Lint 全绿 | `bun run typecheck; bun run lint; bun run test` |
| A4 | 生产构建成功且 `dist/` 不包含 `data-design-specimen`，核心烟雾 E2E 通过 | `bunx vite build; bunx playwright test e2e/smoke.spec.ts` |
| A5 | 完整门禁（含 `hx check docs/arch/slop/tests` 与全量测试）全绿，所有移动/删除测试均在 `harness/test-waivers.json` 登记完整理由 | `python harness/bin/hx.py gate` |

## 设计要点
- 遵循 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 3 节与 [mechanical-guards.md](../quality/mechanical-guards.md) `G-02`/`G-03`/`G-09`。
- `src/lib/ui/` 迁出 5 个业务组件后对 `src/types/` 零引用，在 `eslint.config.js` 将 `lib` 收紧为仅依赖 `lib` 与非 Tauri 第三方库；`shared` 与 `services` 作为平级层互不依赖。
- Rust 侧 `ToolCallStatusDto` / `TraceStepStatusDto` 在本 PR 不作修改（遵守前后端轨道零交集边界），在 `ipc-golden-contract.test.ts` 中通过显式 `frontendOnlyVariants` 声明同时锁死 `ipc-chat.ts` 不含 `"running"` 且 `ui-chat.ts` 精确承接 `"running"`。
- `harness/test-waivers.json` 登记 3 个迁至 `src/shared/` 的旧路径测试及 2 个删除的 `design-specimen` 样板测试（所有测试覆盖均在生产对应测试文件中保留）；含新增 `test-waivers.json` 条目须由人类合并批准。

## 待澄清
无。
