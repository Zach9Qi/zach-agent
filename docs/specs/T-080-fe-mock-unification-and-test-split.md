---
status: doing
updated: 2026-12-10
task: T-080
---

# T-080 前端测试收敛：Tauri Mock 单核合并、脆测改写与巨型测试拆分

## 目标

合并重复维护的 E2E 与 Vitest 两套 Tauri IPC Mock（原计 3,134 行），收敛 Playwright 通用辅助函数，改写锁死 Tailwind 样式类名的脆弱断言并等价精简重复纯 Mock E2E 用例，同时将 5 个 1,350～3,060 行巨型前端/E2E 测试文件拆分为高内聚的兄弟测试文件，降低维护成本且不削弱任何行为与视觉不变量覆盖。

## 范围

- 做：
  - 新增共享内核 `src/test/tauri-mock-core.ts`（零运行时外部依赖，预设源取自黄金夹具 `src/test/fixtures/session-ipc-golden.json`），将 `e2e/tauri-mock.ts` 与 `src/app/tests/desktop-harness.test.helper.ts` 改为薄适配层。
  - 新增 `e2e/helpers.ts`，收口跨 spec 重复的页面异常监听、过渡等待、自定义 Select 选择、发消息、切设置与主题及真实计算色值校验样板。
  - 按 [testing-strategy.md](../quality/testing-strategy.md) 第 1、4、5 节排查并改写 `src/**/*.test.*` 与 `e2e/*.spec.ts` 中锁死 Tailwind 工具类与图标类名的脆测，改用角色、`aria-*`、`data-*`、可观测行为或在 Chromium 中使用真实计算样式断言。
  - 按单一归属层原则等价精简已被 Vitest 完整覆盖且不含真实浏览器几何/滚动/视觉锚点价值的纯 Mock E2E 用例，保留全部 9 个 `requiredVisualDarkAnchors` 与核心冒烟/物理布局用例。
  - 将 `src/features/chat/StepTimeline.test.tsx`、`src/features/chat/ChatWorkspace.test.tsx`、`src/features/chat/trace-steps.test.ts`、`src/app/App.stream.test.tsx`、`e2e/step-timeline.spec.ts` 拆分为单文件 ≤ 800 行的同目录兄弟测试文件（保留全部原文件名，零测试文件删除）。
- 不做：
  - 不修改任何后端 Rust 代码（`crates/`、`src-tauri/`、`Cargo.toml`）。
  - 不修改任何前端生产代码行为。
  - 不修改 `harness/test-waivers.json`、`harness/bin/ci_scope.py`、`harness/arch-baseline.json` 等门禁配置。

## 行为规格

- 给定 Vitest jsdom 运行 `src/app/App*.test.tsx`、以及 Chromium Playwright 运行全量 `e2e/*.spec.ts`，当两套适配层统一调用 `src/test/tauri-mock-core.ts` 时，那么 25+ 项 Tauri IPC 命令的状态机、参数校验、工作区与审批流、会话回退与流式通道行为保持完全兼容且不再存在双份命令路由实现。
- 给定 `src/test/tauri-mock-core.ts` 不含 `.test.` 文件名片段且不含任何官方服务商域名字面量，当 `ci_scope.py` 分类变更路径或 `provider-source-scan.test.ts` 扫描源码时，那么自动命中 `frontend` + `e2e` 双域并通过单源域名守卫。
- 给定改写后的组件单测与 E2E 用例，当样式类名或纯展示包装重构时，那么断言仅依赖可访问角色、`aria-*`、`data-*`、文本与真实浏览器几何/计算样式，不再因视觉工具类微调误报；且零新增 `.skip` / `.only` 标记、零删除既有测试文件。
- 给定拆分后的 5 组前端/E2E 测试文件，当执行全量 Vitest、Playwright E2E 与 `e2e-guards` 时，那么全部原测试文件名保留、拆分后单文件体量控制在约 700～800 行以内、日常单模式与 `E2E_ALL_SCHEMES=1` 双模式注册不变量及全部暗色视觉锚点保持全绿。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端 lint、类型检查、Vitest 单测、E2E 守卫与 `hx check` 全绿 | `python harness/bin/hx.py gate` |
| A2 | 真实 Chromium 全量 Playwright E2E 通过（含统一后的 `tauri-mock-core.ts` 与拆分后的 `step-timeline*.spec.ts`） | `bun run test:e2e` |
| A3 | 配色分流、AST 条件注册守卫与 9 项 `requiredVisualDarkAnchors` 全绿 | `bun run test:e2e-guards` |
| A4 | 零测试文件删除、`harness/test-waivers.json` 无变更，5 组拆分文件单文件 ≤ 800 行 | `git diff --stat main..HEAD` |

## 设计要点

- **双运行态共享机制**：`src/test/tauri-mock-core.ts` 仅含 `import type` 与标准 ES2023 运行时（零 Node 专用 API、零外部运行时导入）。Vitest 适配层 `src/app/tests/desktop-harness.test.helper.ts` 直接 ESM 导入并注入 `vi.fn`、`act()` 与延迟 Promise 钩子；Playwright 适配层 `e2e/tauri-mock.ts` 在 Node 侧通过 `typescript` 的 `ts.transpileModule` 一次性转译为浏览器 IIFE 脚本并通过 `page.addInitScript({ content })` 挂载至 `window.__ZACH_TAURI_MOCK_CORE__`，彻底避开 `addInitScript(fn)` 闭包含有模块级辅助函数无法序列化的问题。
- **服务商预设单源**：`desktop-harness.test.helper.ts` 同步改从 `src/test/fixtures/session-ipc-golden.json` 读取 `providerPresets`，消除此前硬编码的 7 项服务商域名。
- **依赖关系**：本任务依赖 `T-079` 完成前端 `src/features/chat/` 目录化与 hooks/组件拆解。

## 待澄清

无。
