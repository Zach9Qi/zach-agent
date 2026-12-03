---
status: done
updated: 2026-12-03
task: T-028
---

# T-028 自定义 Select 原语、独立多 Tab 可搜索设置页与纯选择工作区选择器

## 目标
统一消除全站原生 `<select>` 的跨浏览器样式割裂，将设置升级为脱离对话侧栏的独立多 Tab 可搜索页面，并将工作区绑定改为纯选择交互（可选“不使用工作区”、历史已选工作区或打开系统文件夹，移除手动路径输入框）。

## 范围
- **做**：
  - **自定义 Select 原语（`src/lib/ui/select.tsx`）**：
    - 封装受控 `Select` 组件（`role="combobox"` + Portal 渲染 `role="listbox"` / `role="option"`），遵循 [tokens.md](../design/tokens.md) 与 [patterns.md](../design/patterns.md) 语义类（`bg-surface-canvas` / `border-border-strong` / `rounded-sm` / `shadow-popover` / `bg-fill-selected` / `bg-fill-hover` / `ChevronsUpDown` / `Check`）。
    - 与 `SettingsRow` 的 `ids`（`id` + `aria-describedby`）原生 `<label htmlFor>` 关联兼容；自动计算视口内上/下展开位置与最小宽度，防止被滚动容器裁切或溢出视口。
    - 完整键盘交互：`Enter`/`Space`/`ArrowDown`/`ArrowUp` 打开与移动高亮、`Home`/`End` 跳转、`Enter`/`Space` 确认、`Escape` 捕获阶段关闭并归还焦点、`Tab`/点击外部关闭；支持禁用态与单选项禁用。
    - 替换全站全部业务与样板原生 `<select>`：`SettingsView.tsx`、`ProviderProfilesSection.tsx`、`SecurityPolicySection.tsx`、`design-specimen/SettingsPanel.tsx`（含 `src/lib/ui/select.test.tsx` 单测）。
  - **独立多 Tab 可搜索设置页（`src/features/settings/*` 与 `src/app/App.tsx`）**：
    - 进入设置时隐藏聊天会话侧栏，整个窗口切换为独立设置全页（类 macOS System Settings）：
      - 左侧设置专属导航栏（`bg-surface-sidebar border-r border-hairline`，macOS 顶部预留 `72px` 安全距）：顶部简洁返回对话图标按钮（`ArrowLeft`，`aria-label="返回对话"`）+ “设置”标题、设置搜索框（左侧 `Search` 图标，输入后显示 `X` 清除图标按钮，使用 `bg-surface-canvas` 而非 `bg-surface-subtle`）、垂直分类 Tab 列表（`role="tablist"`）：`通用`（`SlidersHorizontal`）、`模型与连接`（`Plug`）、`安全与权限`（`Shield`）、`关于`（`Info`）。
      - 右侧设置内容画布（`bg-surface-canvas`）：复用 `TitleBar`（保留 `.surface-glass` 粘性顶栏与 Windows/Linux 窗口控制按钮），居中 `max-w-[640px]` 展示当前 Tab 设置分组；适量使用图标，减少冗余按钮文字。
      - 支持实时跨分类搜索：按分类、分组标题、设置项标签、说明、关键字以及动态内容（已保存的连接配置名/URL/模型、自定义规则、禁用路径）实时过滤并直接渲染匹配的可交互设置分组，提供“进入对应分类”快捷跳转与空结果态（含清除搜索按钮）。
      - 从 `ModelSwitcher`（“管理连接与模型...”）及 `ChatEmptyState`/错误提示（缺配置/模型/密钥）进入设置时直达「模型与连接」Tab；从侧栏“设置”或预览态进入默认打开「通用」Tab；切入/切出设置绝不中断后台流式会话运行，切换 Tab 时保留未保存编辑状态。
  - **纯选择工作区选择器（`src/features/chat/WorkspacePicker.tsx`、`ChatWorkspace.tsx`、`App.tsx`）**：
    - 彻底移除手动输入路径文本框（`aria-label="工作区目录路径"`）与“绑定”按钮，以及前端对应 `handleApplyWorkspacePath` / `onApplyWorkspacePath`。
    - 升级为与 `ModelSwitcher` 视觉和交互一致的选择器浮层（`shadow-popover`）：
      - 选项包含“不使用工作区”（纯对话，未绑定时勾选，已绑定时点击即解除绑定）与已使用工作区列表（从 `sessions` 中按最近序去重提取 + 本进程新选目录，绝不写入 `localStorage`）；
      - 底部操作区提供“打开文件夹...”按钮调用原生目录选择器（`pickWorkspaceDirectory` / `plugin:dialog|open`）绑定新目录；
      - 保留运行态禁用、浏览器预览态说明提示与 `INVALID_WORKSPACE` 报错恢复（“重选工作区” / “解除绑定”）。
  - **文档与测试同步**：
    - 同步更新 [patterns.md](../design/patterns.md)、[ADR-0012](../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md) 与 [ADR-0013](../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md)。
    - 更新并扩充前端单测与 Playwright E2E（只增不减，覆盖自定义 Select、独立多 Tab 与搜索、纯选择工作区及亮/暗双模式截图）。
- **不做**：
  - 不修改 Rust 后端（`crates/*` 与 `src-tauri/`）、IPC 命令清单、DTO 结构与 SQLite Schema；不新增原生独立子窗口；不向 `localStorage` 写入除主题偏好外的任何数据。

## 行为规格
- 给定任意使用 `Select` 原语的设置行，当点击标签/触发器或按 `ArrowDown`/`Enter`/`Space`，那么经 Portal 渲染的自定义列表展开且不被容器裁切，支持方向键/Home/End 导航、Enter 确认与 Escape 关闭并归还焦点；全站业务代码与 `design-specimen` 不再存在原生 `<select>`。
- 给定用户从对话界面进入设置，当渲染设置页时，那么聊天会话侧栏隐藏、左侧展示设置专属导航（返回图标按钮、搜索框与 4 个分类 Tab：通用/模型与连接/安全与权限/关于），右侧顶部保留窗口控制条与当前分类标题；切换 Tab 展示对应设置面板，且点击返回按钮回到原会话且后台运行中会话不被中断。
- 给定用户在设置搜索框输入关键字（如“主题”“Anthropic”“terminal_exec”“版本”或不存在词），当输入变化时，那么右侧即时展示跨分类匹配的可交互设置区块（无匹配时展示空态与清除搜索入口），点击任意分类 Tab 或清除按钮即退出搜索态。
- 给定用户从 `ModelSwitcher` 点击“管理连接与模型...”或因缺少配置/模型/密钥点击“前往设置”，那么进入独立设置页并直接选中「模型与连接」Tab。
- 给定用户点击输入舱工作区选择器，当弹层打开时，那么界面不存在任何手动路径输入框，可选择“不使用工作区”进入/退回纯对话、点选历史已用工作区目录（仍经 Rust 路径校验），或点击“打开文件夹...”调起系统目录选择器选择新目录。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 自定义 `Select` 单测通过，且业务与样板代码（`src/features/`、`src/app/`、`src/lib/ui/`）零原生 `<select>` | `bun run test src/lib/ui/select.test.tsx` |
| A2 | 前端单测（`SettingsView`、`ChatWorkspace`、`App`、`WindowChrome`、`DesignSpecimen`）、lint（含 `design-guard` 零未豁免报错）、类型检查、无样板生产构建、Playwright E2E 与机械检查全部通过 | `bun run lint && bun run typecheck && bun run test && bun run build && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs && bun run test:e2e` |
| A3 | 亮/暗双模式截图验收自定义 Select 弹层、独立多 Tab 设置页（4 个 Tab + 搜索态 + 空搜索态）与纯选择工作区弹层，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类 | 运行 Playwright 生成亮/暗双模式截图并用视觉审阅逐项核验 |

## 设计要点
- 遵守前端单向分层 `types → lib → services → features → app`：`Select` 原语置于 `src/lib/ui/select.tsx`，不依赖任何 feature 或 service；设置页搜索元数据索引置于 `src/features/settings/settings-index.ts`，`AppInfoPanel` 继续由 `src/app/App.tsx` 通过 `aboutSlot` 注入。
- 严守 `docs/design/anti-patterns.md` 与 `design-guard`：左栏搜索框使用 `bg-surface-canvas`（左栏禁 `bg-surface-subtle`）；Portal 定位 `style` 仅传字面量对象且键限白名单（`top`/`left`/`minWidth`/`maxHeight`）；图标仅用中性 `lucide-react` 图标，不引入 AI 俗套图标与 Emoji。
- 遵循 `hx check tests` 测试只增不减原则：替换原手填路径与原生 `<select>` 断言时，以等量或更多的新交互断言覆盖。

## 待澄清
无。
