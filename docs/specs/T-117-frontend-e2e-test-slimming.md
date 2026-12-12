---
status: done
updated: 2026-12-12
task: T-117
---

# T-117 前端与 E2E 冗余测试瘦身、Vitest 提速、关闭 H-064 守卫与测试治理计划收口

## 目标
消除 Vitest 守卫测试与 `bun run lint` 重复的全仓 ESLint 扫描，按单一归属层原则精简前端与 E2E 跨层重复测试、拆解超百行多幕剧并改写锁样式类名脆断言，将热态 `bun run test` 压降至 `<= 10s`；同步收紧 `H-064` 对比度静态守卫并将 `test-governance-and-perf` 全部 6 会话执行计划归档收口。

## 范围
- 做：
  1. **消除重复全仓 ESLint 扫描**：移除 `src/test/arch-guard.test.ts` 与 `src/test/design-guard.test.ts` 中对全仓 `src/**/*.{ts,tsx}` 重复执行 `lintFiles` 的步骤（真实全仓校验由 `bun run lint` 强制执行）；完整保留正反内存样例（`lintText`）、真实 `eslint.config.js` 规则启用/路径装配校验（`calculateConfigForFile`）、`arch-baseline.json` 零僵尸基线检查以及全仓源码零 `design-waiver` 轻量文本扫描。
  2. **Vitest 提速与前端测试瘦身（目标热态 `<= 10s`）**：
     - 消除 `vite.config.ts` 中非 DOM 守卫项目（`node-guards`/`e2e-guards`/`harness-guards`）对 jsdom/RTL `setup.ts` 的无效加载；
     - 消除 `@testing-library/user-event` 默认 `delay: 0` 在 Windows 15.6ms 时钟粒度下引发的数十秒空等（统一采用官方 `userEvent.setup({ delay: null })` 并将非逐键场景的长串 `user.type` 收敛为单次粘贴）；
     - 按 `docs/quality/testing-strategy.md` 收敛 Settings、StepTimeline、ChatWorkspace 与 App 层的跨层重复用例，拆解超百行多幕剧，改写锁定 Tailwind 样式类名的脆弱断言为语义/行为断言；不整文件删除任何测试文件，不新增 `harness/test-waivers.json`。
  3. **E2E 跨层冗余精简**：按单一归属层原则收敛 `e2e/smoke.spec.ts`、`e2e/approval-workspace.spec.ts`、`e2e/settings-providers-policy.spec.ts` 与 `e2e/step-timeline-live.spec.ts` 中与组件/App 单测重复的纯 Mock 状态机/表单校验/IPC 载荷分支与锁 `.shadow-card` 类名的脆断言，完整保留全部 10 项 `requiredVisualDarkAnchors` 与真实浏览器几何/滚动物理/溢出/剪贴板/主题回归用例。
  4. **关闭 `H-064` 守卫**：在 `harness/eslint/design-guard-jsx.js` 将 `bg-surface-subtle` 纳入 `DARK_ACCENT_SOFT_SURFACES`，同步更新 `harness/eslint/design-guard.js` 报错文案与 `src/test/design-guard.test.ts` 正反单测，验证 `bun run lint` 全仓零违规，并将 `H-064` 从 `docs/exec-plans/harness-backlog.md` 归档至 `docs/exec-plans/completed/harness-changelog.md`。
  5. **归档收口 `test-governance-and-perf.md`**：将 `docs/exec-plans/active/test-governance-and-perf.md` 迁至 `docs/exec-plans/completed/test-governance-and-perf.md`（frontmatter `status: done`、更新任务表与全 6 会话最终实测数据），并更新 `docs/exec-plans/README.md`。
- 不做：
  - 不整文件删除任何测试文件，不向 `harness/test-waivers.json` 新增任何条目。
  - 不跳过任何测试、不放宽现有门禁或新增 `design-waiver`。
  - 不修改 Rust 后端、IPC 契约或生产业务行为（除非 `H-064` 扫描发现全仓仍有未迁移的 `bg-surface-subtle` + `bg-accent-soft text-accent` 组合）。

## 行为规格
1. **ESLint 守卫单测职责收口**：
   - 给定 `src/test/arch-guard.test.ts` 与 `src/test/design-guard.test.ts` 执行；
   - 那么不再调用全仓 `lintFiles(["src/**/*.{ts,tsx}"])`，而继续通过 `calculateConfigForFile` 验证真实 `eslint.config.js` 规则启用/路径排除、通过 `lintText` 验证全部正反样例、通过定向文件核验 `arch-baseline.json` 零僵尸基线，并通过轻量源码扫描验证全仓零 `design-waiver`。
2. **`H-064` 对比度静态拦截**：
   - 给定 JSX 中在 `bg-surface-subtle` 自身或其子树内（未经 `bg-surface-canvas` / `bg-surface-raised` 隔断）同时使用 `bg-accent-soft` 与 `text-accent`；
   - 那么 `design/design-guard` 立即报 `darkSurfaceAccentSoft` 错误并提示改用不透明 `bg-accent-tint`；使用 `bg-accent-tint text-accent`、经 `bg-surface-raised`/`bg-surface-canvas` 隔断或仅使用 `bg-accent-soft text-fg` 的写法照常放行。
3. **Vitest 提速与测试瘦身**：
   - 给定连续 2 次热态运行 `bun run test`；
   - 那么全部测试通过且每次总耗时 `<= 10s`，同时保留全部行为契约覆盖、零测试文件删除、零 `test-waivers.json` 条目。
4. **E2E 不变量与全量通过**：
   - 给定运行 `bun run test:e2e-guards` 与全量 `bunx playwright test`；
   - 那么全部 E2E 守卫（含 10 项 `requiredVisualDarkAnchors`、light/dark 1:1 孪生与无非白名单条件注册）与全部浏览器 E2E 用例 100% 通过。
5. **计划与文档收口**：
   - 给定执行 `python harness/bin/hx.py check docs`；
   - 那么归档后的 `docs/exec-plans/completed/test-governance-and-perf.md`、`docs/exec-plans/README.md`、`docs/exec-plans/harness-backlog.md`、`docs/exec-plans/completed/harness-changelog.md` 与本 spec 全部零错误零提醒。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `H-064` 守卫正反样例、去重后的 `arch-guard`/`design-guard` 与全仓 `bun run lint` 全绿 | `bunx vitest run src/test/arch-guard.test.ts src/test/design-guard.test.ts` 与 `bun run lint` |
| A2 | 热态 `bun run test` 连续 2 次全绿且均 `<= 10s` | `bun run test`（连续 2 次计时） |
| A3 | E2E 守卫与全量 Playwright E2E 100% 通过 | `bun run test:e2e-guards` 与 `bunx playwright test` |
| A4 | 完整 `hx gate`、`hx check docs/arch/slop/tests` 零 error 且 `harness/test-waivers.json` 为 `{}` | `python harness/bin/hx.py gate` |

## 设计要点
- **`design-guard-jsx.js` 纯收紧**：将 `"bg-surface-subtle"` 加入 `DARK_ACCENT_SOFT_SURFACES`（复用既有 `findDangerousSurface` 与祖先 `bg-accent-soft` + 子节点 `text-accent` 双路径检测，`OPAQUE_ACCENT_SOFT_SAFE_SURFACES` 保持 `bg-surface-canvas` / `bg-surface-raised`）。
- **Vitest 提速根因**：基线分析显示三大主因——(1) `arch-guard.test.ts`（6.3s）与 `design-guard.test.ts`（3.2s）重复执行全仓 ESLint `lintFiles`；(2) `@testing-library/user-event` 默认 `delay: 0` 在每次交互间执行 `setTimeout(resolve, 0)`，在 Windows 15.6ms 默认时钟粒度下叠加造成超过 50s 的纯空等；(3) `design-guard`/`frontend-hygiene`/`layering` 各自用 `import.meta.glob("?raw")` 展开数百个虚拟模块，且 `node-guards` 采用 `forks` 与低并发上限。去重全仓 `lintFiles`、抽离 `src/test/src-fs.ts`（`ts.sys`）直接读取源码原文、统一 `userEvent.setup({ delay: null })`、仅对 `ui` 挂载 `setup.ts`、测试态跳过 `@tailwindcss/vite`、`node-guards` 切至 `threads` 并放宽多核并发上限，同时收敛跨层冗余/多幕剧测试，即可将热态耗时稳定压至 `~5.3s`（远低于 `<= 10s` 目标）。
- **不删文件原则**：遵守 `test-governance-and-perf.md` 决策日志，所有既有测试文件均保留，仅做用例收敛、拆解与脆断言改写，`harness/test-waivers.json` 保持 `{}`。

## 待澄清
无。
