---
status: done
updated: 2026-12-11
task: T-087
---

# T-087 三栏工作台布局壳层与设置页隐藏保活

## 目标
在不破坏现有双栏默认体验的前提下，将工作台顶层壳层演进为“左栏通顶 + 中右共享 44px 顶栏 + 右侧按需可扩展面板”的三栏骨架，并实现设置页切出保活、拖拽调宽与窄屏互斥，为后续内置终端与内置浏览器面板提供稳定容器与视口坐标契约。

## 范围
- 做：
  - 在 `src/types/ui-navigation.ts` 新增 `RightPaneModuleId`（`"terminal" | "browser" | "preview"`），由生产代码 `src/app/App.tsx` 与 `src/features/right-pane/` 直接消费，保证零死导出。
  - 新增 `src/features/right-pane/`：几何二次钳位与窄屏互斥纯函数、宽度持久化（`zach-agent:right-pane-width`，仅用户显式调整时写入）、`RightPane` 容器壳（`36px` 面板头、仅模块数 `>= 2` 时显示切换段、多模块后台 `hidden` + `inert` 保活、内容视口 `ResizeObserver` `DOMRect` 观测）与 `RightPaneResizer`（`1px` 布局占位、`7px` 绝对定位热区、拖拽/键盘微调/双击复位 `460px`、`bg-accent` 高亮）。
  - 演进 `src/features/window-chrome/TitleBar.tsx`：新增可选 `rightPaneToggle` 插槽，在标题与 Windows/Linux 三键之间条件渲染右栏开关（`PanelRight`，带可选 6px 呼吸点）；无注册模块时不渲染任何占位按钮。
  - 改造 `src/app/App.tsx` 与 `src/app/hooks/`：切入 `view === "settings"` 时不再卸载对话主工作面与右栏，改为 `hidden` + `inert` 保活；接入 `Ctrl/Cmd + J` 快捷键与 `1080px` 双向窄屏互斥；在 `import.meta.env.DEV` 且 URL 带 `?rightPanePreview=1|multi` 时按 `lazy()` 懒加载 `src/dev/right-pane-preview/` 内容辅助 E2E 与视觉验收，默认 `/` 与生产构建保持零占位模块且样板不进 dist。
  - 扩充 `e2e/layout-invariants.ts` 整窗与 `[data-canvas-sheet]` 横向溢出及 Windows 关闭键贴角断言，并在 `e2e/smoke.spec.ts` 新增 `1280×800`、`1080px` 临界态、`880×560` 双向互斥与切设置页/多模块保活验收用例。
- 不做：
  - 不引入 `@xterm/xterm`、不新增 Rust PTY 代码或任何 Tauri IPC 命令（归属后续内置终端与 PTY 批次，见 [执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)）。
  - 不在 `src/styles.css` 提前定义未消费的终端语义 Token（归属后续前端内置终端批次）。
  - 不在默认 `/` 渲染空右栏开关或灰置“终端/浏览器”占位按钮。

## 行为规格
1. **默认双栏零回归与零占位**：给定未注册任何右栏模块（生产构建或默认访问 `/`），当应用加载后，那么 `TitleBar` 不渲染右栏开关按钮，按 `Ctrl/Cmd + J` 不展开空面板，默认布局与既有双栏及 `localStorage` 内容完全一致。
2. **右栏展开、收起与快捷键**：给定已注册至少 1 个右栏模块且位于对话视图，当冷启动进入应用时右栏默认收起；当点击 `TitleBar` 右栏开关或按下 `Ctrl/Cmd + J` 时切换展开/收起，首次展开后收起仍以 `hidden` + `inert` 保留已挂载内容状态；在设置视图或模态弹窗开启时 `Ctrl/Cmd + J` 不误触发。
3. **动态二次钳位与持久化**：给定主工作面宽 `S = W - L`（左栏展开 `L = 248`，收折 `L = 0`）、分隔线 `D = 1`、中栏下限 `420`、右栏下限 `320`，那么右栏渲染宽严格为 `clamp(preferredWidth, min(320, upper), upper)`，其中 `upper = max(0, min(floor(S * 0.65), S - 421))`。拖拽分隔线、键盘 `ArrowLeft/ArrowRight/Home/End` 或双击复位（`460px`）时更新并持久化偏好宽；窗口缩窄触发的临时钳位不覆盖已保存偏好宽。
4. **窄屏 `1080px` 双向互斥**：
   - 当 `W >= 1080` 时左栏与右栏可并存（`1080px` 下右栏自动钳位至 `411px`，中栏 `420px`）。
   - 当 `W < 1080` 且手动展开右栏时，自动收折左栏。
   - 当右栏已展开且窗口拖窄跨过 `1080px` 时，自动收折左栏。
   - 当 `W < 1080` 且右栏展开态下点击 `TitleBar`「展开侧栏」时，自动收起右栏。
   - `1280×800`、`1080×800`、`880×560` 全场景整窗与 `[data-canvas-sheet]` 横向溢出 `<= 1px`，Windows 关闭键贴角 `<= 0.5px`。
5. **设置页保活与多模块后台保活**：给定右栏内模块存在局部运行态，当切入设置页（`view === "settings"`）再返回对话页，或在多模块（`>= 2`）面板头中切换标签再切回时，原模块均保持挂载、局部状态不丢失；切入设置页时对话侧栏与主工作面处于 `hidden` + `inert`，不可见且不可聚焦。
6. **可扩展面板头与视口 `DOMRect`**：仅当注册模块数 `>= 2` 时在 `36px` 面板头渲染模块切换标签栏，单模块时仅展示模块头内容/名称与收起按钮；右栏内容视口容器经 `ResizeObserver` 向上暴露当前 `DOMRect`（收起、切设置页或切入后台时报告 `null`）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 右栏几何钳位、边界宽度持久化、窄屏双向互斥与组件交互单测全绿 | `bun run test` |
| A2 | 分层零互导（`right-pane` / `window-chrome` / `chat` 零互导、`dev-only` 仅由 `App.tsx` 懒加载）、零死导出、复杂度与 `design-guard` 全绿 | `bun run lint` |
| A3 | TS 全项目类型检查与生产构建打包成功（`src/dev/right-pane-preview` 不进 `dist`） | `bun run build` |
| A4 | 顶层三栏壳层、整窗零溢出、`1280×800`/`1080px`/`880×560` 互斥、Windows 三键贴角与设置页保活 E2E 全绿 | `bun run test:e2e -- e2e/smoke.spec.ts` |
| A5 | 完整门禁通过，并在亮/暗双模式下核对 `docs/design/anti-patterns.md` 第 2 节无视觉违例 | `python harness/bin/hx.py gate` |

## 设计要点
- 架构依据：[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 第 1 节与第 5 节、[执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)。
- 分层边界：`RightPaneModuleId` 定义在 `src/types/ui-navigation.ts`；`src/features/right-pane/` 与 `src/features/window-chrome/`、`src/features/chat/` 严格零互导，统一由 `src/app/App.tsx` 与 `src/app/hooks/use-right-pane.ts` 编排组合；开发态预览组件放在 `src/dev/right-pane-preview/RightPanePreviewContent.tsx`，仅依赖 `types`/`lib`/`shared` 并仅在 `src/app/App.tsx` 中经 `import.meta.env.DEV ? lazy(...) : null` 懒加载。
- 宽度钳位与 `localStorage`：冷启动默认不写 `localStorage`，保持未调整宽度时的纯净存储（避免干扰既有零密钥与仅主题键断言）；用户拖拽松手、键盘微调或双击复位后写入 `zach-agent:right-pane-width`。
- 保活实现：`App.tsx` 单一根容器 `flex h-screen w-full overflow-hidden` 包裹常驻的 `[data-workbench-chat]`（切设置时切 `hidden` + `inert` + `className="hidden"`）与条件挂载的设置视图容器，确保既保留 `#root > div` 根布局几何，又在切入设置页时不卸载主对话与右栏实例。

## 待澄清
无。
