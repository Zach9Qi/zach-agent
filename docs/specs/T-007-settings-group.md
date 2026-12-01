---
status: draft
updated: 2026-12-01
task: T-007
---

# T-007 设置分组原语 SettingsGroup / SettingsRow

## 目标
提供设置页与插件声明式面板共用的分组行原语，让 M1 的设置视图与用户 TS 插件 Schema 渲染复用同一套样式，不各自拼装。从 [T-006](T-006-design-specimen.md) 按其 400 行拆分条款拆出。

## 范围
- **做**：
  - `src/lib/ui/` 新增 `SettingsGroup`（分组标题 + 分组列表容器）与 `SettingsRow`（左侧标签与可选说明，右侧控件槽），样式按 [patterns.md](../design/patterns.md) 第 7 节；
  - 在 T-006 样板页 `src/features/design-specimen/` 增加一个设置面板演示区（`max-w-[640px]`，至少两个分组，行内控件含按钮与原生 select）。
- **不做**：
  - 不做 Switch、Select 等独立控件原语；
  - 不接入真实设置存储或插件 Schema 解析。

## 行为规格
- 给定 `SettingsGroup title="外观"` 包含多个 `SettingsRow`，当渲染，那么分组以标题命名（`role="group"` + 可访问名称），行之间以 `border-hairline` 分隔，首行上方与末行下方不出现分隔线。
- 给定 `SettingsRow` 传入 `label`、`description` 与控件，当渲染，那么标签与说明居左、控件居右，说明使用 `text-fg-secondary`。
- 给定 `SettingsRow` 的控件是表单元素，当以标签文字查询，那么能找到该控件（标签与控件可访问关联）。
- 给定样板页设置演示区与新原语源码，当运行 lint 与单测，那么零 `design-guard` 报错。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 单测覆盖分组命名、分隔线规则、标签与控件关联、说明样式 | `bun run test` |
| A2 | 分层、`design-guard`、slop 与构建通过，产物仍不含样板页 | `bun run lint && python harness/bin/hx.py check slop && bun run build && ! grep -rl "data-design-specimen" dist` |
| A3 | 内置浏览器亮/暗双模式截图，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节（重点：分组容器内不再嵌套带边框子卡片） | 先起 `bun run dev`，内置浏览器打开 `http://127.0.0.1:1420/?specimen=1` |

## 设计要点
- 分组容器在 canvas 上用 `bg-surface-subtle rounded-md` 或 `border border-hairline rounded-md` 二选一，样板页亮/暗对比后定一种写进 patterns.md，不两种并存。
- 原语只依赖 `types`、`lib` 与第三方包；插件面板后续只传数据，不注入类名。

## 待澄清
（无）
