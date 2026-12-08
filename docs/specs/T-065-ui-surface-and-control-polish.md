---
status: done
updated: 2026-12-08
task: T-065
---

# T-065 亮/暗双模式视觉色阶、控件质感与设置页比例校准

## 目标
统一并校准全站亮/暗双模式的表面色阶、边框力度、控件材质与设置页尺寸节奏，消除亮色分组过重与棋盘反色、暗色开关圆点发黑与弹窗塌陷、同屏控件高度与字号参差及切页侧栏跳宽问题。

## 范围
- 做：
  - 校准 `src/styles.css` 亮/暗语义 Token：`--surface-subtle`（亮 `#F7F7F8` / 暗 `#232326`）、`--surface-raised`（暗 `#2A2A2D`）、`--fill-hover`（亮 `0.035`）、`--hairline`（亮 `0.065` / 暗 `0.075`）、`--border-strong`（亮 `0.12` / 暗 `0.13`）、`--radius-lg`（`16px`），同步 `[data-theme-preview]` 与 `src/test/design-tokens.test.ts`。
  - 新增 3 个控件语义 Token：`--control-track`（亮 `#EBEBEF` / 暗 `#161618`）、`--control-active`（亮 `#FFFFFF` / 暗 `#303035`）、`--control-knob`（亮 `#FFFFFF` / 暗 `#F5F5F7`），并将 `control-track` / `control-active` 的文字配对纳入 WCAG AA 对比度矩阵测试。
  - 升级现有共享 UI 原语并补齐缺失原语：
    - `Button`：`outline` 变体改用 `bg-surface-raised`（在分组卡片内不再透灰似禁用态），新增显式 `size` 档位（`xs` / `sm` / `md` / `icon-xs` / `icon-sm` / `icon-md`），图标按钮收口 `rounded-xs`。
    - `SegmentedControl`：重做为“凹槽 `bg-control-track` + 抬升滑块 `bg-control-active`”，高度精确收口 `md = h-8`（32px / `text-ui`）、`sm = h-7`（28px / `text-meta`）。
    - 新增 `Switch` 原语（`src/lib/ui/switch.tsx`，不收 `className`）：统一轨道 `h-5.5 w-10` 与 `bg-control-knob` 亮白圆点，替代两处手写开关。
    - 新增 `SearchField` 原语（`src/lib/ui/search-field.tsx`）：统一设置侧栏搜索、模型广场卡片内搜索与弹窗模型筛选。
    - `TextField` / `Select` / `SearchField` 聚焦态收口为 `focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent`。
    - `Dialog` 面板表面切回 `bg-surface-raised`（与 `tokens.md` 一致），`SettingsGroup` 分组标题切为 `text-meta font-medium text-fg-secondary` 拉开与行标签层级。
  - 校准设置域与关于页比例与细节：设置侧栏统一 `w-[248px]` 与聊天侧栏同宽；内容列收敛至 `max-w-[600px]`；区块间距统一 `space-y-6`（弹窗 `space-y-5`），自定义块内边距统一 `p-4`；安全策略页与规则弹窗 `SegmentedControl` 升为默认 `md`（32px）与输入框/下拉框等高同字号；同步 `docs/design/` 与开发态 `DesignSpecimen`。
  - 在 `e2e/layout-invariants.ts` 扩展设置行控件高度一致（32px ± 1px）与双侧栏等宽（248px ± 1px）几何断言。
- 不做：
  - 不更改聊天主画布阅读列宽（`680px`）、`surface-canvas`（亮 `#FFFFFF` / 暗 `#1C1C1E`）与 `surface-sidebar`（亮 `#F5F5F7` / 暗 `#141416`）基线色。
  - 不修改后端 IPC、持久化 Schema 或放宽任何门禁与审查规则。

## 行为规格
- 给定亮/暗双模式，当解析 `src/styles.css` 运行对比度与结构测试时，所有新增与调整后的语义 Token 三组主题块键完全一致、两份暗色值一致、`[data-theme-preview]` 与主主题块逐项一致，且含 `control-track` / `control-active` 在内的全部配对矩阵达标 WCAG AA、填充层通道差 ≥ 7/255。
- 给定 `Switch` 原语在开启/关闭与亮/暗模式下渲染，那么滑块圆点始终使用 `bg-control-knob`（非 `bg-on-accent`），支持点击与禁用态，并透传可访问标签与描述。
- 给定 `SegmentedControl`（默认 `md`）与 `TextField`、`Select` 出现在同一设置弹窗（如添加规则对话框），那么三者渲染高度均为 32px（误差 ≤ 1px），`field` 档控件宽度 240px 且右缘对齐。
- 给定从聊天主视图切换到设置视图，那么主侧栏与设置导航侧栏渲染宽度均为 248px（误差 ≤ 1px），竖向分隔线零跳动。
- 给定 `SearchField` 在设置侧栏与模型列表中使用，那么输入文字后展示清空按钮、按 `Escape` 可清空当前词且不关闭外层对话框。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `styles.css` 结构、亮/暗配对、WCAG AA 对比度矩阵（含新增控件 Token）与填充层可分辨度全绿 | `bunx vitest run src/test/design-tokens.test.ts` |
| A2 | `Button`、`Switch`、`SearchField`、`SegmentedControl`、`SettingsGroup`、`TextField`、`Select`、`Dialog` 单测与 `design-guard` 零未豁免报错 | `bunx vitest run src/lib/ui/ src/test/design-guard.test.ts` |
| A3 | 全量前端单测与构建通过 | `bun run test`；`bun run build` |
| A4 | 亮/暗双模式 E2E 行为、宽度/高度/侧栏等宽几何断言通过，并落盘 PNG 逐图核对 `docs/design/anti-patterns.md` 第 2 节 | `$env:E2E_SCREENSHOTS='1'; bunx playwright test e2e/smoke.spec.ts e2e/settings-providers-policy.spec.ts` |
| A5 | 全量门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 所有视觉调整严格留在 `src/styles.css` 单一真相源与 `src/lib/ui/*` 共享原语层，零 `design-waiver`。
- `Switch` 滑块圆点单独拆出 `--control-knob` 而非复用 `--on-accent`，原因是 `--on-accent` 为暗色高对比文字锚点（`#0A1929`），直接用于物理开关滑块会导致暗色蓝轨嵌黑点。
- `Button` 保留 `className` 以兼容聊天/窗口顶栏等既有调用点，同时在设置域内全部迁用显式 `size` 档位收口高度与圆角。

## 待澄清
无。
