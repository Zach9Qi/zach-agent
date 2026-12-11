---
status: done
updated: 2026-12-11
task: T-094
---

# T-094 前端终端面板收口为用户全局终端与对话内嵌终端样式

## 目标
右侧/底部终端面板纯粹承载人启动的全局终端（去除 Agent 标签与跨栏跳转），对话时间轴中点开 `terminal_exec` 命令时呈现与实际终端样式一致、支持亮/暗双模式与安全 ANSI 色彩的嵌入式只读终端面，并完成全仓文档与 E2E 同步。

## 范围
- 做：
  - 终端工作面板收口：
    - 精简 `src/features/terminal/{TerminalHeader,TerminalPane,terminal-view-model,XtermViewport}.tsx` 与 `src/app/hooks/use-terminal-sessions.ts`：去除 `Agent` 徽标、`commandLabels` 与按会话过滤逻辑，人打开的终端跨会话全局可见；新建终端以当前会话工作区（若有）作为初始 `cwd`。
    - 移除 `src/app/App.tsx`、`use-workbench-controller.ts`、`session-helpers.ts`、`ChatWorkspace.tsx`、`StepTimeline.tsx`、`ProcessStream.tsx`、`StepTimelineRows.tsx`、`tool-presenters.tsx` 中的 `TimelineTerminalLink`、`handleOpenTerminal`、`TerminalLinkButton`、「在终端中查看/接管终端」横幅及 `extractTerminalCommandLabels`。
  - 对话内嵌终端样式与安全 ANSI 渲染：
    - 新增纯函数模块 `src/features/chat/timeline/ansi-render.ts`：解析安全 SGR 转义序列（标准 16 色/亮色、256 色、真彩色、粗体/斜体/下划线/暗淡/反显）映射到 `--terminal-ansi-0..15` / `--terminal-fg` / `--terminal-bg`，并正确折叠运行期 `\r` 原地行覆盖。
    - 升级 `src/features/chat/timeline/tool-details.tsx`、`tool-presenters.tsx`、`StepTimelineRows.tsx` 与 `terminal-output.ts`：`terminal_exec` 展开区改为与实际终端视觉一致的嵌入式只读终端块（`bg-terminal-bg text-terminal-fg`、`13px / 1.5` 等宽字体、Oh My Zsh 风格 `➜ <目录名> <command>` 顶部命令行与精简退出码/运行状态，去 `terminal_exec`/`stdout:` 内部标签，零框套框）；实时输出（`liveOutput`）采用 `useLayoutEffect` 同步贴底（手动上翻暂不抢滚），终态与历史重载优先消费 `output.displayText` 呈现彩色并兼容纯文本回退；`terminal_list`/`terminal_read` 更新为精简中文语义展示。
  - 文档与验收同步：
    - 同步更新 `docs/product/vision.md`、`docs/design/patterns.md`、`docs/architecture/overview.md` 与 `e2e/smoke.spec.ts`（覆盖对话内嵌终端样式与全局用户终端跨会话可见性）。
- 不做：
  - 不修改 Rust 后端、IPC 契约或安全策略（归属 `T-093`）。
  - 不在每条历史命令中挂载重型 `@xterm/xterm` 实例。

## 行为规格
1. **全局用户终端面板**：
   - 给定用户在会话 A 打开一个终端，当切换至会话 B 或新建空白会话时，该终端标签仍保持可见与连接不断开；面板中不再出现任何 Agent 终端标签或徽标。
2. **对话内嵌终端块样式与色彩**：
   - 给定 Agent 执行 `terminal_exec`，当在过程叙事流或按步回溯视图展开该命令时，展开块以 `bg-terminal-bg` / `text-terminal-fg` 与真实终端同色板渲染，顶部显示 `➜ <目录名> <command>` 与运行态/退出码，实时与历史输出均正确呈现安全 ANSI 色彩并折叠 `\r` 进度刷新；不再出现「在终端中查看」「接管终端」按钮及 `terminal_exec` / `stdout` 内部标签。
3. **分层与双模式视觉守恒**：
   - `chat`/`terminal`/`right-pane` 保持零互导；样式仅使用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错；亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节无溢出与对比度回归。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `ansi-render` 解析/折叠 `\r` 与 `tool-presenters`、`TerminalPane`、`terminal-view-model` 前端单测全绿 | `bun run test` |
| A2 | 样式与分层门禁（`design-guard`、`boundaries`、`design-tokens`、`frontend-hygiene`）与类型检查全绿 | `python harness/bin/hx.py gate` |
| A3 | 端到端冒烟与亮/暗双模式视觉验收通过（含全局用户终端切会话保活与对话内嵌终端面） | `bun run test:e2e -- e2e/smoke.spec.ts` |
| A4 | 产品、设计与架构文档与 [ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 同步一致 | `python harness/bin/hx.py check` |

## 设计要点
- 架构依据：[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 第 1、3、5 节、[patterns.md](../design/patterns.md) 第 1、4 节。
- 样式一致性：直接复用 `src/styles.css` 已由 `design-tokens.test.ts` 锁定的 `--terminal-bg`、`--terminal-fg`、`--terminal-ansi-0..15` 与 `font-mono` / `text-code`，亮暗主题切换自动与右侧 `XtermViewport` 保持像素级配色一致。
- 性能与可用性：对话内嵌终端采用纯 React `<span>` 渲染轻量 SGR 片段，避免多条历史命令同时创建 `@xterm/xterm` 实例带来的内存占用、定高裁剪与文本复制换行失真。

## 待澄清
无。
