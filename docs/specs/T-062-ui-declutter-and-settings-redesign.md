---
status: done
updated: 2026-12-08
task: T-062
---

# T-062 全站文案减负、现代设置原语与通用/安全/关于页重设计

## 目标
去掉界面上自明位置的冗余小字说明与重复标题，引入现代原生设置控件（`SegmentedControl`、微型主题视觉预览卡、分组标题动作、紧凑路径 Tag 流与即时保存），让通用、安全与权限、关于页与主工作台具备干净克制的现代桌面设计感。

## 范围
- 做：
  - **基础原语与视觉层**：
    - `src/styles.css`、`src/test/design-tokens.test.ts`、`docs/design/tokens.md`：新增局部作用域 `[data-theme-preview="light"]` / `[data-theme-preview="dark"]`（锁定与 `:root` / `:root[data-theme="dark"]` 对应变量逐项一致），供主题预览卡在任意当前主题下准确绘制亮/暗微型窗口示意图，零 `design-waiver`。
    - `src/lib/ui/segmented-control.tsx` 与 `segmented-control.test.tsx`（新）：WAI-ARIA `radiogroup`/`radio` 分段切换原语，支持键盘左右/Home/End 导航、禁用态与可选图标。
    - `src/lib/ui/settings-group.tsx` 与 `settings-group.test.tsx`：`SettingsGroup` 增加可选标题行右侧 `action` 插槽与 `border border-hairline` 精致发丝轮廓；`SettingsRow` 增加可选左侧 `icon` 插槽（仍不收 `className`）。
  - **设置页骨架与通用/安全/关于页重设计**：
    - `src/features/settings/SettingsView.tsx`、`SettingsSidebar.tsx`、`ThemePicker.tsx`（新）、`ExecutionStepsGroup.tsx`：移除分类副标题与右栏顶栏重复标题；外观改为 3 枚微型 UI 视觉预览卡（浅色 / 深色 / 跟随系统）；步数上限去除冗余说明，默认“不限”开启时收起数字框与保存按钮，关闭后原位展开。
    - `src/features/settings/SecurityPolicySection.tsx`、`SecurityDeniedPathsGroup.tsx`、`SecurityRuleDialog.tsx`、`security-policy-draft.ts`：
      - 5 项工具权限改为纯中文名 + 图标 + 3 段式 `SegmentedControl`（`允许 / 询问 / 拒绝`），去掉英文函数名括号与逐行说明书；
      - `高危终端命令拦截` 改为组底单行默认收折状态行，点击展开查看拦截范围；
      - `自定义规则` 将 `+ 添加规则` 移到分组标题右侧，精简空态，弹窗去掉冗余说明并用 `SegmentedControl` 替代动作/风险/边界下拉；
      - `禁止访问的路径` 将 `恢复默认` 移到分组标题右侧，列表改为紧凑等宽 Tag 流式胶囊；
      - 安全策略由“底部常驻大按钮手动提交”改为**自动即时保存**（含并发串行化/最新优先与失败回滚报错）。
    - `src/features/app-info/AppInfoPanel.tsx`、`AppInfoPanel.test.tsx` 与 `src/app/App.tsx`：重构“关于”页为顶部品牌身份卡（带一键复制环境信息）+ 运行环境键值表，消除四重“关于”重叠。
    - `src/features/settings/settings-index.ts` 与 `settings-index.test.ts`：同步更新界面词索引，确保搜索路由与新文案一致。
  - **主工作台与侧栏减负**：
    - `src/features/chat/ChatWorkspace.tsx`、`WorkspacePicker.tsx`、`src/features/window-chrome/Sidebar.tsx`：移除新对话空态冗余副句，缩短输入舱占位符，去掉工作区“不使用工作区”冗余说明，隐藏侧栏底部 3 个未开放的“后续版本”禁用占位入口（仅保留 `设置`）。
  - **设计规范与测试**：
    - 更新 `docs/design/patterns.md` 固化“控件自明即零说明”原则与新设置页组件模式。
    - 更新受影响的组件测试与 E2E，并产出亮/暗双模式截图核验 `docs/design/anti-patterns.md` 第 2 节。
- 不做：
  - 模型广场（原“模型与连接”）改名、厂商图标、卡片模型搜索滚动窗与连通性测试 UI（留作 `T-063`）。
  - 任何后端 Rust / IPC / DTO 变更。
- 删除的行为与对应断言（供 `tests-integrity` 与审查核对）：
  - 移除主题外观下拉框（改为 `radiogroup` 微型主题视觉预览卡）、安全页底部“保存安全策略”常驻按钮（改为即时自动保存）、主侧栏 3 个“后续版本”未开放禁用占位项、输入舱过长快捷键说明 placeholder、新对话空态模型说明副句与多处自明 `description`：
    - `src/features/window-chrome/WindowChrome.test.tsx`：移除对 3 个“后续版本开放”禁用占位行的断言，改为反向断言未开放占位不渲染、底部仅保留“设置”入口。
    - `src/features/chat/ChatWorkspace.test.tsx`：更新输入舱默认占位符断言为 `输入消息…`、反向断言新对话空态不渲染多余引导句。
    - `src/features/settings/SettingsView.test.tsx`、`src/app/App.test.tsx`、`e2e/smoke.spec.ts`、`e2e/settings-providers-policy.spec.ts`：将主题切换从 `combobox` 更新为 `radiogroup`/`radio`（浅色/深色/跟随系统），将安全策略从“改完再点保存安全策略”更新为每次变更自动触发 `save_security_policy` 并验证失败回滚与重试，同步工具纯中文标签、分段器与路径 Tag 交互断言。
    - `src/features/app-info/AppInfoPanel.test.tsx`：适配重构后的品牌头 + 运行环境键值行断言，并新增平台展示与一键复制诊断信息断言。

## 行为规格

基础原语与预览作用域
- 给定 `SegmentedControl` 渲染一组选项，当点击或按 `ArrowRight`/`ArrowLeft`/`Home`/`End` 时，那么触发 `onValueChange` 并正确更新 `aria-checked` 与键盘焦点；禁用态下忽略交互。
- 给定 `[data-theme-preview="light"]` 与 `[data-theme-preview="dark"]`，那么其声明的每一项 CSS 变量值分别与 `:root` 亮色和 `:root[data-theme="dark"]` 暗色逐项一致。
- 给定 `SettingsGroup` 传入 `action`，那么 `action` 渲染在标题行右侧且列表容器保持 `divide-y divide-hairline rounded-md border border-hairline bg-surface-subtle`；`SettingsRow` 传入 `icon` 时左侧图标与标签对齐且保持可访问标签关联。

通用设置与骨架减负
- 给定进入独立设置页，那么右栏顶栏不重复展示分类标题，页眉仅渲染 `<h1>` 不再渲染复述型分类副标题。
- 给定打开“通用”分类，那么“外观”分组呈现 `浅色`、`深色`、`跟随系统` 三枚带微型窗口预览图的单选卡片（`role="radiogroup" name="主题外观"`），点击即实时切换 `html[data-theme]` 与 `localStorage`。
- 给定“执行”分组中“单轮步数上限”处于默认“不限”开启态，那么不渲染多余说明、数字输入框与保存按钮；关闭“不限”后原位露出 `1–1000` 输入框与“保存”按钮，输入合法整数回车或点击“保存”即持久化，输入非法值展示内联错误；重新开启“不限”立即保存 `null` 并收起输入框。

安全与权限（现代控件 + 自动即时保存）
- 给定打开“安全与权限”，那么“工具权限”分组 5 项工具展示纯中文名与线性图标（`读取文件`、`列举目录`、`写入文件`、`编辑文件`、`终端命令`），每行右侧为 3 段式 `SegmentedControl`（`允许` / `询问` / `拒绝`），无英文函数名括号与冗余说明。
- 给定用户切换任一工具权限、新增/编辑/删除自定义规则、添加/移除禁止访问路径或点击“恢复默认”，那么无需点击额外保存按钮，立即自动调用 `save_security_policy` 持久化并展示安静的 `已保存` 状态（无底部“保存安全策略”常驻按钮）。
- 给定用户在连续快速操作触发多次保存期间前一次请求尚未返回，那么后续请求按序排队或以最新状态串行提交，不丢弃最新修改；若保存失败，立即回滚到最新已持久化策略快照并在当前页（或规则弹窗内）展示 `role="alert"` 错误。
- 给定“高危终端命令拦截”行，那么默认收折为单行，点击展开后展示拦截类别明细，再次点击收起。
- 给定“自定义规则”与“禁止访问的路径”，那么 `+ 添加规则` 与 `恢复默认` 均位于各自 `SettingsGroup` 标题行右侧；禁止访问的路径以紧凑等宽 Tag 胶囊流式展示并支持逐个移除。

关于页与主工作台减负
- 给定打开“关于”分类，那么展示顶部品牌身份卡（`zach-agent`、壳层版本号、`复制信息` 按钮）与“运行环境”键值分组（内核、桌面壳、运行平台），不再嵌套重复的“关于”分组标题。
- 给定主工作台处于新对话空态，那么不渲染“当前模型为…在下方输入问题开始对话”废话副句，输入框 placeholder 为 `输入消息…`；工作区浮层“不使用工作区”不含冗余副句；左栏底部仅展示 `设置`，不渲染“后续版本”禁用占位。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | Token 预览作用域一致性与 `SegmentedControl` / `SettingsGroup` 原语单测全绿 | `bun run test -- src/test/design-tokens.test.ts src/lib/ui/segmented-control.test.tsx src/lib/ui/settings-group.test.tsx` |
| A2 | 设置页（通用主题预览卡、步数收放、安全即时保存/串行排队/失败回滚、分段器、路径 Tag、高危基线折叠、搜索路由）、关于页、侧栏与主工作台单测全绿 | `bun run test -- src/features/settings/ src/features/app-info/ src/features/window-chrome/ src/features/chat/ChatWorkspace.test.tsx src/app/App.test.tsx` |
| A3 | 亮/暗双模式视觉核验：更新 `e2e/settings-providers-policy.spec.ts` 与 `e2e/smoke.spec.ts` 覆盖通用主题预览卡、安全与权限新布局及即时保存、关于页新排版，产出亮/暗 PNG 并核对 `docs/design/anti-patterns.md` 第 2 节；`design-guard` 零未豁免报错 | `bun run test:e2e -- e2e/settings-providers-policy.spec.ts e2e/smoke.spec.ts` 与 `bun run lint` |
| A4 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 安全策略即时保存的并发控制：在 `SecurityPolicySection` 内用 `latestDraftRef` + 串行保存循环（`flushingRef`），无论用户多快连点 3 次工具权限，始终只保持 1 个在途 `onSavePolicy` 请求并在完成后自动以最新快照再提交一次，杜绝并发覆盖乱序；若任一次失败且无更新的待提交草稿，回滚乐观态至最近服务端 `policy` 并保留内联报错。规则弹窗提交时 `await` 当次保存完成后再关闭，失败时保留弹窗与报错以便修正。
- 风险 `medium`：前端原语与设置页/主工作台 UI 重设计，零后端与 IPC 契约改动。

## 待澄清
（无；人类已于 2026-12-08 拍板采纳：安全策略自动即时保存、macOS Sequoia 精致发丝描边质感、隐藏侧栏 3 个“后续版本”占位。）
