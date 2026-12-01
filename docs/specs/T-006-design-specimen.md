---
status: done
updated: 2026-12-01
task: T-006
---

# T-006 开发态 Design Specimen 视觉样板页与双模式校准

## 目标
提供一个仅开发态可见的交互式视觉样板页（`?specimen=1`），在 M1 业务开发前通过内置浏览器亮/暗双模式肉眼校准整体基调，把 M1 要复用的基础原语沉淀进 `src/lib/ui/`，同时以真实复杂界面压测 [T-005](T-005-ui-design-guard.md) 的 `design-guard` 零误报。

## 范围
- **做**：
  - 引入 `lucide-react` 图标依赖；
  - 在 `src/lib/ui/` 补齐 M1 直接复用的基础原语，按 [patterns.md](../design/patterns.md) 定样式：
    - `Button` 增加 `ink`（实心墨色）、`outline`（描边）变体，保留 `plain`、`danger`；
    - `ListRow`（左栏会话项与底部入口，含中性选中态）；
    - ~~`SettingsGroup` + `SettingsRow`~~：按“设计要点”的拆分条款移至 [T-007](T-007-settings-group.md)；
  - 在 `src/features/design-specimen/` 实现样板页，只负责组合上述原语与演示数据。`src/app/App.tsx` 在 `import.meta.env.DEV` 分支内用 `lazy(() => import(...))` 加载，并且仅当 URL 查询参数 `specimen=1` 时挂载；样板页根节点带 `data-design-specimen` 标记。
  - 样板页覆盖 patterns.md 核心元素：
    - 顶部主题切换条（`浅色` / `深色` / `跟随系统`，实时切换 `html[data-theme]`）；
    - 通顶双栏工作台实景：左栏实体静谧灰（新建会话、时间分组列表、中性选中态、底部固定入口 `知识库`/`插件`/`用量与审计`/`设置`）+ `1px` 发丝线 + 右栏纯画布与 `.surface-glass` 粘性顶栏；
    - 居中 `740px` 对话流实景：右对齐用户轻灰块、零气泡无头像助手文档流（含标题、列表、代码块）、可原位展开/收折的发丝线步骤时间轴（含 `animate-breathe` 运行态圆点、`tabular-nums` 耗时与可展开入参/出参）、流内审批卡（普通与高危两种风险级别，三段按钮与默认焦点规则）、底部悬浮输入舱（实色焦点环）；
    - 底部标尺分区：全部语义色卡、六档字号阶梯、4 档圆角与 2 档阴影对照。
  - 样板页全部代码通过 `design-guard`；仅色卡展示原始色值时可带原因使用 `design-waiver`。
  - 用内置浏览器在亮色与暗色下完成交互与视觉校准并留存截图，逐项给出以下校准结论（需要改值的，同 PR 改 `src/styles.css`、tokens.md 并复跑 T-004 测试）：
    - 左栏悬停（`fill-hover`）与选中（`fill-selected`）在亮/暗下是否可分辨；
    - `surface-subtle` 在 canvas 上的用户消息块与代码块是否可分辨；
    - `740px` 阅读列下中文与英文段落的实际行长是否需要收窄。
- **不做**：
  - 不改动默认 `/` 生产入口页面与 `e2e/smoke.spec.ts`；
  - 不接入真实 Tauri IPC、后端模型调用或 SQLite 存储（全部使用本地静态演示数据）；
  - 不引入 `motion` 依赖（时间轴展开使用 `duration-180 ease-apple`）。

## 行为规格
- 给定应用以开发模式运行且访问 `/`（不带 `specimen=1`），当页面加载，那么渲染现有默认主页，不渲染任何样板页元素。
- 给定访问 `/?specimen=1`，当点击“深色”与“浅色”，那么 `document.documentElement.dataset.theme` 同步切换为 `"dark"` / `"light"`；点击“跟随系统”时移除该属性。
- 给定处于样板页对话流预览区，当点击步骤汇总条，那么原位展开 1px 竖向导轨步骤时间轴，再次点击收折；点击单步可展开/收折等宽入参出参块。
- 给定高危审批卡渲染，当卡片出现，那么焦点在 `拒绝` 上且不渲染 `始终允许`；普通审批卡渲染三个按钮，焦点同样在 `拒绝`。
- 给定执行生产构建 `bun run build`，当在 `dist/` 中搜索 `data-design-specimen`，那么无结果。
- 给定样板页与新原语全部源码，当运行单测、lint 与 slop，那么零分层违规且零未经豁免的 `design-guard` 报错。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 单测覆盖默认 `/` 隔离、`?specimen=1` 渲染、主题切换、时间轴展开收折、审批卡焦点与高危隐藏、新原语变体 | `bun run test` |
| A2 | 分层、`design-guard`、slop 与生产构建通过，产物不含样板页，既有 E2E 冒烟不回归 | `bun run lint && python harness/bin/hx.py check slop && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e` |
| A3 | 内置浏览器亮/暗双模式验收（含时间轴展开与两种审批卡），对照 [anti-patterns.md](../design/anti-patterns.md) 第 2、3 节，附截图与三项校准结论 | 先起 `bun run dev`，内置浏览器打开 `http://127.0.0.1:1420/?specimen=1` |

## 设计要点
- 严格遵循 [overview.md](../architecture/overview.md) 前端 5 层结构：原语在 `src/lib/ui/`（只依赖 `types` 与第三方包），样板页在 `src/features/design-specimen/`，不依赖其他 `features/*` 与 `@tauri-apps/*`。
- 用 `lazy` 动态导入而不是静态 import：静态 import 在 `DEV` 为 `false` 时能否被摇树删除取决于模块副作用判断，动态导入随死分支一起删除，A2 的 `grep` 负责验证。
- 本任务同时充当 `design-guard` 的首个复杂真实界面回归基准；暴露误报或漏报时，在同一 PR 中校准规则与 `src/test/design-guard.test.ts`。
- diff 估算接近 400 行上限；超出时把 `SettingsGroup` / `SettingsRow` 与设置面板演示拆为后续任务。

## 校准结论（A3，2026-12-01）
截图在本机 `test-results/t006-specimen/`（不入库），视口 1280x860，亮/暗各一遍。
- 左栏悬停与选中：亮色原值 0.045 / 0.065 合成后每通道只差 4.9/255，并排几乎只能靠字重区分，悬停降到 0.03（差 8.6/255）；暗色差约 7.05/255，可分辨，不改。亮色 canvas / raised 上的悬停底随之从 11.5/255 降到 7.7/255。已同步 `src/styles.css`、[tokens.md](../design/tokens.md)，并在 `src/test/design-tokens.test.ts` 用 7/255 下限锁住。
- `surface-subtle` 在 canvas 上：用户消息块与代码块亮/暗均可分辨，不改。
- 阅读列行长：740px（正文 692px）实测每行约 49 汉字、英文 108 字符，收窄到 680px（正文 632px，约 45 汉字、英文 100 字符），已同步 [patterns.md](../design/patterns.md)。
- 实际 diff 约 1000 行，超出约 400 行指导线；设置分组已拆出，其余部分互相依赖，未再拆。
- reviewer 审查后补的门禁：CI 新增生产构建 + `data-design-specimen` 产物检查，`src/app/App.test.tsx` 锁住 DEV 守卫下的动态 import 形态，时间轴收折态断言 `inert`。

## 待澄清
（无）
