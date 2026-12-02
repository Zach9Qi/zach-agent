---
status: todo
updated: 2026-12-02
task: T-013
---

# T-013 最小双栏对话工作台 UI（能对话里程碑）

## 目标
替换占位首页为符合“静谧精密”规范的通顶双栏对话工作台，打通跨平台窗口控件、亮/暗手动与跟随系统切换、最小模型与钥匙串配置、新建与多轮对话流式文本输出及停止生成，完成 M1“能对话”纵向切片。

## 范围
- **做**：
  - **前端类型、主题工具与 IPC 服务（严守 `types → lib → services → features → app`）**：
    - `src/types/chat.ts`：定义前端对话消息模型与对应 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 的 IPC DTO。
    - `src/lib/theme.ts`：实现主题偏好切换（`system` / `light` / `dark`），同步更新 `document.documentElement.dataset.theme` 并仅将外观偏好持久化至 `localStorage`（严禁写入密钥或网关凭据）。
    - `src/services/chat.ts` 与 `src/services/window.ts`：独占 `@tauri-apps/*` 调用，封装 `getRuntimeStatus`、`saveConnectionConfig`、`sendMessage`（每次新建 `Channel`、校验 `runId` 隔离过期流、收到 `run_finished` 时清理回调与置空 `onmessage`）、`cancelRun`，并提供非 Tauri 浏览器环境检测。
  - **通顶双栏窗口壳与跨平台顶栏**（对齐 [patterns.md](../design/patterns.md) 第 1 节与 [tokens.md](../design/tokens.md)）：
    - **左栏（Sidebar）**：`bg-surface-sidebar` 与右侧 `border-hairline`，可收折，顶部 `data-tauri-drag-region` 拖拽区；在 `macOS` 宿主机模式下为原生 `Overlay` 交通灯预留左侧安全距，顶部含收起按钮与“新建会话”入口（基于 `ListRow`）；底部 `border-hairline` 上方固定排列 `知识库`、`插件`、`用量与审计`（显式 `disabled` 占位并标明后续版本开放）与可用入口 `设置`。
    - **右栏（Main Canvas）**：`bg-surface-canvas`，顶部 `.surface-glass` 粘性导航条（`role="banner"`）承载展开侧栏按钮、当前标题与右侧窗口控件；仅在 Windows/Linux 的 Tauri 桌面环境下渲染最小化、最大化、关闭三个 `lucide-react` 线性按钮（悬停使用 `bg-fill-hover`，关闭使用 `bg-danger text-on-danger`），`macOS` 与浏览器预览自动隐藏三键。
  - **主画布对话流与悬浮输入舱**（对齐 [patterns.md](../design/patterns.md) 第 3、6、8 节）：
    - **空状态**：居中展示单个 `lucide-react` 线性图标、事实标题与说明；当 `apiKeyConfigured === false` 时提示尚未配置 Anthropic 密钥并提供 1 个前往“设置”的主动作按钮；已配置时提示可直接发起对话。
    - **消息流**：居中阅读列；用户消息右对齐使用 `bg-surface-subtle text-fg text-body rounded-lg`；助手消息零气泡、零边框、零头像，直接左对齐铺在 `bg-surface-canvas` 上使用 `text-body text-fg`，按段落换行安全渲染流式增量文本。运行出错或缺失密钥尝试发送时在消息流或输入舱附近呈现内联错误提示（`bg-danger-soft text-danger text-ui rounded-sm`）。
    - **输入舱**：`bg-surface-raised rounded-lg shadow-composer` 与实色焦点环 `focus-within:ring-accent`；无边框自适应多行文本框带 `aria-label`（`Enter` 发送、`Shift+Enter` 换行）；底部左侧放置当前模型轻量触发按钮（点击跳转连接设置），右侧放置唯一实心墨色动作按钮（`bg-ink text-on-ink hover:bg-ink-hover`）：空输入禁用，流式生成中切换为停止按钮触发 `cancelRun`（支持 `Escape` 快捷中止）。
    - **新建会话**：流式进行中点击“新建会话”时先对当前运行调用 `cancelRun`，随后立即清空当前画布与会话标识并丢弃旧 `runId` 后续到达事件。
  - **最小设置视图与关于诊断**（对齐 [patterns.md](../design/patterns.md) 第 7 节）：
    - 在左栏选中“设置”时，右栏切换为单列设置视图，直接复用 `src/lib/ui/settings-group.tsx` 的 `SettingsGroup` / `SettingsRow`：
      - 「外观」分组：切换 `跟随系统` / `浅色` / `深色`；
      - 「模型与凭据（Anthropic）」分组：模型名、API Base URL、认证模式选择、API Key 密码输入框（`type="password"`，仅用于向后端提交新密钥、永不回显已存密钥，保存后立即清空输入态，界面仅展示“已存入系统钥匙串”或“未配置”状态及“清除密钥”按钮）；
      - 「关于」分组：由 `src/app/` 经 prop 槽位传入现有 `AppInfoPanel`（避免 `features` 间互相 import），保留应用版本读取与异常提示。
  - **单元测试与 E2E 同步升级（严格只加强断言）**：
    - Vitest 覆验分层与 `design-guard`、`App.test.tsx` 的 `DEV` 懒加载 `DesignSpecimen` 隔离与无样板页断言、主题切换与 `localStorage` 零密钥存储断言、`Channel` 事件拼接/`runId` 隔离/`run_finished` 清理、取消态收敛与新建会话隔离；
    - 升级 `e2e/tauri-mock.ts` 补齐 `transformCallback`/`unregisterCallback` 以驱动真实 `@tauri-apps/api/core` `Channel` 与新增命令替身；
    - 同步升级 `e2e/smoke.spec.ts`（确保断言数净增加以通过 `hx check tests`，行为变更由 `reviewer` 核验）：覆盖双栏工作台挂载与样式变量、Windows 三键显示与 `macOS` 隐藏三键+左侧安全距、设置录入密钥并校验 `localStorage` 无密钥、流式多轮对话与停止按钮取消、亮/暗/跟随系统切换、设置页 `app_info` 正常与报错路径，以及缺少 `__TAURI_INTERNALS__` 时的无崩溃降级提示。
- **不做**：
  - 不做完整 Markdown AST 解析与代码语法高亮（先安全纯文本分段渲染）；
  - 不做汇总胶囊与步骤时间轴（`T-019`）、流内审批卡（`T-023`）；
  - 不做会话列表持久化加载与重命名/删除（`T-018`）；
  - 不做文件挂载选择器或虚假可用工具栏按钮（左栏三项占位入口显式禁用）；
  - 不修改 `src-tauri/` 后端与 Rust crates。

## 行为规格
- 给定应用在 Windows 桌面运行时启动，当打开首页，那么渲染左栏（`bg-surface-sidebar`）与右栏（`bg-surface-canvas`）通顶双栏、左栏显示“新建会话”与底部三项禁用入口和可用“设置”、右栏 `banner` 显示最小化/最大化/关闭三键；当 `get_runtime_status` 返回 `macOS` 时不渲染右上三键且左栏顶部预留交通灯安全距；当缺失 `__TAURI_INTERNALS__` 时不渲染三键并显示可识别的桌面运行时不可用提示且无未捕获异常。
- 给定处于设置视图，当切换外观为“深色”/“浅色”/“跟随系统”，那么 `document.documentElement.dataset.theme` 同步变更并写入主题偏好、页面实时呈现对应语义色阶；当填写模型、Base URL 与新 API Key 并点击保存，那么调用 `save_connection_config`、输入栏立刻清空、状态显示“已存入系统钥匙串”，且 `localStorage` 中不存在任何密钥文本。
- 给定已配置密钥并停留在对话画布，当输入文本按 `Enter` 或点击发送，那么右侧立即出现用户轻灰消息块并向 `send_message` 传入 `Channel`，随着 `text_delta` 逐片到达在零气泡左对齐区域实时追加文本，期间发送键变为“停止生成”；当收到 `run_finished(completed)`，那么输入舱恢复发送态，带着返回的 `sessionId` 发送下一轮时后端续接上下文；若生成中点击“停止生成”或按 `Escape`，那么调用 `cancel_run` 并收敛到停止态。
- 给定正在流式接收回复，当点击左栏“新建会话”，那么触发 `cancel_run` 并立即切回空白新会话，随后仍抵达的旧 `runId` 残余事件被忽略，绝不污染新会话视图。
- 给定开发构建 `bun run dev` 访问 `/?specimen=1` 仍渲染样板页，而生产构建 `bun run build` 的 `dist/` 不含 `data-design-specimen`；全部源码通过 `design-guard` 零未豁免报错与前端分层校验。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端全部单测（分层、Token 对比度、`design-guard` 规则、主题、流式与取消、零密钥存 `localStorage`、`DEV` 样板隔离）通过 | `bun run test` |
| A2 | ESLint（含分层与 `design-guard` 零警告）、TypeScript 类型检查、生产构建不含样板页、Playwright 升级后 E2E 与全量机械检查通过 | `bun run lint && bun run typecheck && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A3 | 内置浏览器亮/暗双模式截图验收（对话空态、流式对话中/完成后、设置视图、响应式双栏），逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 先起 `bun run dev`，内置浏览器打开 `http://127.0.0.1:1420/`（分别以亮/暗模式核对，并确认 `/?specimen=1` 未退化） |

## 设计要点
- 严格遵守 [ADR-0006](../architecture/adr/0006-ui-design-system-and-harness.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 与 [docs/design/](../design/README.md)；所有颜色、字号、圆角、阴影、动效均使用 `tokens.md` 语义类。
- `eslint.config.js` 禁止 `features/*` 之间互相 import：可将左栏/消息流/输入舱置于 `src/features/chat/`，窗口按钮置于 `src/features/window-chrome/`，设置视图置于 `src/features/settings/`，版本面板留在 `src/features/app-info/`，统一由 `src/app/App.tsx` 通过 props / `aboutSlot` 组装。
- `e2e/smoke.spec.ts` 与 `src/app/App.test.tsx` 的旧单栏主页断言同步演进为双栏与设置诊断断言时，须保证单文件内新增断言数严格不少于移除断言数，且在 PR 描述写明行为变更供 `reviewer` 核验。
- 为保持 PR diff 紧凑，流式正文先按段落文本渲染，不提前引入额外 Markdown 解析或动画依赖；`T-018`、`T-019`、`T-024` 将分别在本工作台的左栏列表、消息块头部与设置视图直接扩展。

## 待澄清
（无）
