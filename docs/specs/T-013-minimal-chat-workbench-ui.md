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
  - **前端类型、基础原语增强与 IPC 服务（严守 `types → lib → services → features → app`）**：
    - `src/types/chat.ts`：定义与 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 及 [T-012](T-012-tauri-chat-bridge.md) 逐项对齐的请求/响应/流式 DTO 与前端对话消息模型。
    - `src/lib/theme.ts`：实现主题偏好切换（`system` / `light` / `dark`），更新 `document.documentElement.dataset.theme` 并仅将外观偏好写入 `localStorage`（严禁写密钥或连接参数）。
    - `src/lib/ui/list-row.tsx`：补齐 `disabled:pointer-events-none disabled:text-fg-tertiary` 禁用态样式（对齐 [tokens.md](../design/tokens.md) 第 2.2 节）。
    - `src/services/chat.ts` 与 `src/services/window.ts`：独占 `@tauri-apps/*` 调用。`window.ts` 统一以 `isTauri() && Boolean(window.__TAURI_INTERNALS__)` 判定桌面运行时。`chat.ts` 严格使用 `{ input }` / `{ input, onEvent }` 键名调用后端命令，为 `sendMessage` 创建 `Channel<ChatStreamEnvelope>`、按 `runId` 隔离过期流、收到 `run_finished` 后将 `channel.onmessage` 重置为空操作 `() => {}` 并丢弃引用。
  - **通顶双栏窗口壳与跨平台顶栏**（对齐 [patterns.md](../design/patterns.md) 第 1 节与 [tokens.md](../design/tokens.md)）：
    - **左栏（Sidebar）**：`bg-surface-sidebar` 与右侧 `border-hairline`，可收折，顶部 `data-tauri-drag-region` 拖拽区；`macOS` 下为原生 `Overlay` 交通灯预留左侧安全距，顶部含收起按钮与“新建会话”入口（基于 `ListRow`）；底部 `border-hairline` 上方固定排列 `知识库`、`插件`、`用量与审计`（显式 `disabled` 禁用占位并标明后续版本开放）与可用入口 `设置`。
    - **右栏（Main Canvas）**：`bg-surface-canvas`，顶部 `.surface-glass` 粘性导航条（`role="banner"`），其空白与标题区域同样挂接 `data-tauri-drag-region`（不阻断内部按钮交互）；**当左栏收折且宿主机为 `macOS` 时，导航条左侧动态追加安全内边距再放置“展开侧栏”按钮**。仅在 Windows/Linux 的 Tauri 桌面环境下在最右侧渲染最小化、最大化、关闭三个 `lucide-react` 线性按钮（悬停 `bg-fill-hover`，关闭 `bg-danger text-on-danger`），`macOS` 与浏览器预览自动隐藏三键。
  - **顶层状态保留、对话流与悬浮输入舱**（对齐 [patterns.md](../design/patterns.md) 第 3、6、8 节）：
    - **状态保留**：`activeSessionId`、消息列表、流式增量与 `activeRunId` 由顶层常驻状态（`App` 或顶层状态容器）持有；切换至“设置”视图后返回，绝不卸载或清空正在进行中或已完成的对话转录。
    - **空状态与内联错误**：居中展示单个 `lucide-react` 线性图标、事实标题与说明；未配置 API Key 时引导前往“设置”。发生 `MISSING_API_KEY`、`RUN_ALREADY_ACTIVE` 或 `PROVIDER_ERROR` 时在触发区附近展示内联 `role="alert"` 错误提示（`bg-danger-soft text-danger text-ui rounded-sm`）。
    - **消息流与输入舱**：用户消息右对齐（`bg-surface-subtle text-fg text-body rounded-lg`）；助手消息零气泡、零边框、零头像铺在 `bg-surface-canvas` 上（`text-body text-fg`），流式增量按段落换行安全渲染。输入舱（`bg-surface-raised rounded-lg shadow-composer` + `focus-within:ring-accent`）支持 `Enter` 发送、`Shift+Enter` 换行，左下放模型轻量入口，右下唯一实心墨色按钮（`bg-ink text-on-ink hover:bg-ink-hover`）空输入禁用、生成中切为停止键（含 `Escape` 触发 `cancelRun`）。流式进行中点击“新建会话”先调 `cancelRun` 再重置会话并屏蔽旧 `runId`。
  - **最小设置视图与关于诊断**（对齐 [patterns.md](../design/patterns.md) 第 7 节）：
    - 复用 `SettingsGroup` / `SettingsRow`：「外观」（跟随系统/浅色/深色）、「模型与凭据（Anthropic）」（模型名、Base URL、认证模式、API Key 密码框，留空不传 `apiKey`、保存后立即清空输入态、仅显示钥匙串配置状态与“清除密钥”，失败时内联 `role="alert"` 报错且不损坏既有状态指示）与「关于」（由 `src/app/` 经 slot 传入 `AppInfoPanel`）。
  - **单测与 E2E 同步升级（严格只加强断言）**：
    - Vitest 覆盖分层与 `design-guard`、`ListRow` 禁用态、主题切换与 `localStorage` 零密钥、`Channel` 流拼接/`runId` 隔离/`() => {}` 清理、切设置后返回保留对话、保存/流错误内联提示、禁用占位入口不可点击及 `DEV` 样板隔离；
    - `e2e/tauri-mock.ts` 同步注入 `window.isTauri = true`、`transformCallback`/`unregisterCallback` 与新命令替身（无 Tauri 测试分支不注入）；`e2e/smoke.spec.ts` 升级覆盖双栏布局、Windows 三键与 `macOS` 隐藏三键/左栏及收折后顶栏安全距、设置录入与报错、切设置返回保留对话、流式多轮与停止取消、主题切换、`app_info` 与无 Tauri 运行时降级。
- **不做**：
  - 不做完整 Markdown AST 与语法高亮、汇总胶囊与步骤时间轴（`T-019`）、流内审批卡（`T-023`）；
  - 不做历史会话列表读取/删除（`T-018`）、文件挂载选择器或跨协议设置（`T-024`）；
  - 不修改 `src-tauri/` 后端与 Rust crates。

## 行为规格
- 给定应用在 Windows 桌面运行时启动，当打开首页，那么渲染通顶双栏与左栏“新建会话”、底部三项禁用入口（不可点击且不切换视图）和可用“设置”，右栏 `banner` 显示三键；当 `get_runtime_status` 返回 `macOS` 时不渲染三键、左栏顶部预留交通灯安全距，且收折左栏后右栏导航条左侧仍保留安全距并保留拖拽区；当无 `isTauri`/`__TAURI_INTERNALS__` 时不渲染三键并显示清晰降级提示且无异常。
- 给定处于设置视图，当切换外观，那么 `html[data-theme]` 同步更新且页面实时换肤；当提交新 API Key 成功，那么输入栏清空、状态切为“已存入系统钥匙串”且 `localStorage` 零密钥；若 `save_connection_config` 拒绝非法 URL 或报错，那么设置表单内联展示 `role="alert"` 错误且不丢失既有配置指示。
- 给定已配置密钥发起对话并发送消息，那么 `send_message` 经 `{ input, onEvent }` 收到 `text_delta` 增量实时拼接至零气泡助手消息块，期间发送键切为“停止生成”；切入“设置”再切回“对话”，那么既有对话历史与 `activeSessionId` 完整保留；带 `sessionId` 发送下一句续接上下文；生成中按停止或 `Escape` 调用 `cancelRun` 收敛，流内报错（`RUN_ALREADY_ACTIVE`/`PROVIDER_ERROR`）内联展示；进行中点“新建会话”先取消再切至新空会话隔离旧 `runId`。
- 给定开发态 `/?specimen=1` 仍可访问样板页而生产 `dist/` 不含 `data-design-specimen`；源码通过 `design-guard` 零未豁免报错。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端全量单测（分层、Token 对比度、`design-guard` 规则、`ListRow` 禁用态、主题、切设置保留对话、错误态、流式与取消、零密钥存 `localStorage`、`DEV` 样板隔离）通过 | `bun run test` |
| A2 | ESLint（零警告）、TypeScript 类型检查、生产构建不含样板页、Playwright E2E 与全量机械检查通过 | `bun run lint && bun run typecheck && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A3 | 内置浏览器亮/暗双模式截图验收，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 1. 纯浏览器（覆盖无运行时降级态、设置页、亮/暗主题与 `/?specimen=1`）：起 `bun run dev` 访问 `http://127.0.0.1:1420/`；2. 流式对话中/完成后亮暗双模式：用 `bun run tauri dev`（真桌面流）或挂载 `e2e/tauri-mock.ts` 的 Playwright 截图验证脚本采集（随 E2E 或临时验证脚本输出截图目录核验） |

## 设计要点
- 对齐 [ADR-0006](../architecture/adr/0006-ui-design-system-and-harness.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 与 [docs/design/](../design/README.md)；所有颜色、字号、圆角、阴影、动效均只使用 `tokens.md` 语义类。
- `eslint.config.js` 禁止 `features/*` 间互相 import：`AppInfoPanel` 通过 `src/app/App.tsx` 的 prop/slot 注入设置视图。
- 升级 `e2e/smoke.spec.ts` 与 `src/app/App.test.tsx` 时保证单文件断言总数净增加，且在 PR 描述写明行为变更供 `reviewer` 核验。

## 待澄清
（无）
