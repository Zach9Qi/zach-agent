---
status: active
updated: 2026-12-11
---

# 执行计划：左中右三栏工作台、可扩展右侧面板与真 PTY 内置终端

已起草并登记 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md)（`proposed`），本计划给出新会话可直接执行的视觉排布蓝图、6 个可独立合并的纵切任务（`T-087`～`T-092`）与验收边界。

## 目标与完成标准

1. 将主工作台演进为**左栏会话导航 + 中栏主对话画布 + 右侧按需展开工作面板**的三栏结构，为内置终端、后续内置浏览器与预览面板建立统一容器，冷启动默认收起右栏并保持双栏零回归。
2. 落地跨平台真 PTY 内置终端（Windows ConPTY / Unix PTY）与 OSC 633 Shell Integration，终端具备与真实系统终端一致的输入输出体验（彩色、原地进度刷新、持久环境与后台服务、人工交互输入），视觉采用 macOS / Oh My Zsh 风格并完全受现有 Quiet Precision 设计系统与 `design-guard` 守护。
3. 打通 Agent 对内置终端的受控执行、只读观测与中断控制闭环，维持既有审批策略、高危命令拦截、敏感环境变量剔除与 `security-redact` 脱敏底线。

完成标准：
- `T-087`～`T-092` 全部合并且各自 spec 标为 `done`，`python harness/bin/hx.py gate`、定向 `e2e/smoke.spec.ts` 与亮/暗双模式视觉验收全绿。
- [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 转为 `accepted`，同步更新 [patterns.md](../../design/patterns.md) 与 [overview.md](../../architecture/overview.md)。

## 三栏显示与右侧扩展蓝图

```text
+-------------------+-------------------------------------------------------------------+
| 左栏 Sidebar      | 共享 44px TitleBar（标题 · 工作区徽标 · [右栏开关] · [- □ ×]）       |
| 248px（可收折）   +-----------------------------------+-------------------------------+
| macOS 交通灯区    | 中栏对话画布 [data-canvas-scroll]  | 右栏 [data-right-pane]（按需） |
|                   | min-w-[420px] flex-1              | 默认 460px（320px ~ 65% 可拖） |
| - 新建会话        |                                   | +---------------------------+ |
| - 会话列表        | - 对话流与步骤时间轴              | | 36px 面板头：             | |
|                   | - 终端块「在终端中查看」联动      | | [模块切换(>=2时)] 标签 +  | |
|                   |                                   | +---------------------------+ |
|                   |                                   | | 视口容器（暴露 DOMRect）：| |
|                   |                                   | | - 首期：xterm.js 真终端   | |
| ----------------- | [ 悬浮输入舱 + 会话指标带 ]       | | - 后续：Tauri 子 Webview  | |
| 设置              |                                   | |   内置浏览器 / 预览       | |
+-------------------+-----------------------------------+-------------------------------+
```

关键布局不变量：
- **中右共享 `44px` 顶栏**：Windows/Linux 三键永远钉在窗口右上角贴角热区，右栏开关与拖拽宽度不导致三键移位。
- **默认收起与窄屏保护**：启动默认隐藏右栏；窗口宽 `< 1040px` 且展开右栏时自动临时收折左栏，确保中栏 `>= 420px`、右栏 `>= 360px` 且横向零溢出；切入全页设置时暂隐右栏但不销毁后台 PTY。
- **零占位项原则**：首期仅启用终端模块，面板头不展示灰置“浏览器（敬请期待）”按钮；后续注册 `browser` 模块时顶部自动显现模块切换。

## 任务拆分（规划队列，待立项登记至 `docs/specs/README.md`）

按 `harness/agents/planner.md` 控制单 PR 体量（生产代码 `<= 800` 行、文件 `<= 25`），`high` 契约批次按需提前立 spec，`medium` 任务 spec 与实现同 PR：

| 规划编号 | 任务范围与核心产出 | 依赖 | 风险 | 建议阶段 |
|---|---|---|---|---|
| `T-087` | **三栏工作台布局壳层与可扩展右栏骨架**：新增 `src/features/right-pane/` 模块壳层与注册表；演进 `App.tsx` / `TitleBar.tsx` 为中右共享 `44px` 顶栏、右栏开关（`Ctrl/Cmd+J`）、可拖拽分隔线（含宽度持久化）与 `< 1040px` 自动收折左栏；预留视口 `DOMRect` 观测钩子；补齐 `e2e/smoke.spec.ts` 三栏展开/收起与 `880×560` 窄屏布局不变量（不引入 PTY 与 `xterm.js`） | - | medium | 阶段 1 |
| `T-088` | **独立 PTY 引擎与 OSC 633 Shell Integration（`crates/terminal-pty/`）**：新建零 Tauri/DB 依赖、`#![forbid(unsafe_code)]` crate；引入 `portable-pty` 与 `vt100`；实现多会话 `PtyManager`、5 种 shell（pwsh / PS 5.1 / Git Bash / bash / zsh）OSC 633 初始化脚本与命令边界解析、转义序列白名单（禁 OSC 52/自动按键回注）、`vt100` 纯文本脱敏输出、Windows ConPTY + Job Object 进程树零孤儿清理与跨平台集成测试 | - | high | 阶段 2 |
| `T-089` | **无头运行时终端编排、IPC 与最小权限契约**：`agent-runtime` 接入 `Arc<PtyManager>` 与会话/工作区/删除清理生命周期；新增 6 项终端 IPC 命令（`terminal_create` / `terminal_attach` / `terminal_write_input` / `terminal_resize` / `terminal_close` / `terminal_list_sessions`）与独立终端流 `Channel`；同步 `src-tauri/src/commands.rs`、`capabilities/default.json`、`src/services/terminal.ts`、`src/types/ipc-terminal.ts` 与双端黄金契约测试 | T-088 | high | 阶段 3 |
| `T-090` | **前端右栏真终端 UI 与 macOS Zsh 风格主题**：引入 `@xterm/xterm` 与 `@xterm/addon-fit`（按需 WebGL + Canvas 回退）；在 `src/styles.css` 新增配对的终端与 ANSI 16 色语义 Token（还原冷暗石板 Oh My Zsh 风格并通过 `design-tokens.test.ts`/`design-guard`）；实现 `src/features/terminal/` 多标签栏、新建/清屏/关闭、键盘焦点隔离（不误触发全局 `Escape` 停流）、`ResizeObserver` 同步 `cols/rows`、浏览器预览空态与亮暗双模式视觉验收 | T-087、T-089 | medium | 阶段 4 |
| `T-091` | **Agent 读写与操作内置终端闭环**：演进 `terminal_exec` 优先复用当前会话的 `Agent` 托管 PTY（支持 `background` 与超时保活返回 `terminal_id`）；新增 `terminal_list`、`terminal_read`（读取 `Agent` 终端工作区内放行，读取 `User` 终端走审批，全部输出经 `security-redact` 脱敏）、`terminal_interrupt`（仅控 `Agent` 终端）；守住自由写键仅限人类 UI 的审批红线与取消/回退一致性测试 | T-089 | high | 阶段 5 |
| `T-092` | **时间轴终端块双向联动、交互微调与收尾**：时间轴 `terminal_exec` 卡片优化贴底（`useLayoutEffect`）并新增「在终端中查看/接管」按钮一键展开右栏并聚焦对应标签；处理“等待人工交互”轻提示与自动展开偏好；同步 [patterns.md](../../design/patterns.md)、[overview.md](../../architecture/overview.md) 并将 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 改为 `accepted`、本计划归档至 `completed/` | T-090、T-091 | medium | 阶段 6 |

并行说明：`T-087`（纯前端三栏壳层）与 `T-088`（纯 Rust PTY crate）互不相交，可串行亦可 `git worktree` 并行推进；`T-090` 与 `T-091` 在 `T-089` 合入后同样可并行。

## 关键风险与防回归控制

1. **顶层窗口壳层回归**：`T-087` 改动 `App.tsx` 与 `TitleBar.tsx`，合并前必跑定向 `e2e/smoke.spec.ts` 并核对 Windows 三键坐标、macOS 交通灯 `72px` 安全距与 `gapBelowComposer`。
2. **Windows ConPTY 清理与尾输出截断**：`T-088` 须在 Windows 实测 `pwsh`、Windows PowerShell 5.1 与 Git Bash 下的取消/超时/关闭标签场景，确认 `conhost.exe` 与孙进程无残留。
3. **安全底线不回退**：`T-089` 与 `T-091` 须以测试锁定“Agent 无法调用 `terminal_write_input`”“用户密码击键不进 Trace 与模型输出”“`terminal_read` 对含密钥输出 100% 脱敏”“OSC 52 剪贴板序列被剥离”。
4. **未来内置浏览器零返工**：`T-087` 在右栏内容视口容器预留稳定几何边界与模块注册表，后续浏览器直接按 Tauri 2 子 Webview（`tauri::WebviewBuilder`）接入，不改顶层三栏结构。

## 决策日志

- 2026-12-11：起草 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 与本计划，确立“左栏通顶 + 中右共享 `44px` 顶栏 + 右侧按需可扩展面板”与“独立 `crates/terminal-pty` + OSC 633 + `@xterm/xterm`”整体路线。
- 2026-12-11：待人类确认 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md)“待人类拍板项”中的 4 项细节默认值（亮色下终端底色、读取用户终端默认权限、运行终端命令是否自动展开右栏、标签按会话归属策略）；确认后在新会话先为 `T-088`/`T-089`/`T-091` 立高风险 spec 或直接开启 `T-087`。

## 新会话开工步骤

1. 阅读 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 与本计划，与人类确认 4 项待拍板默认值（或直接按推荐默认值执行）。
2. 在 `docs/specs/README.md` 按需登记当前批次任务（先做 `T-087` 可直接 spec 与实现同 PR；进入 `T-088`/`T-089` 前先立高风险 spec 并核对 `workspace_layering` 与 `config_contract`）。
3. 每步遵循 `AGENTS.md`：分支开发 → 定向单测 → `python harness/bin/hx.py gate` → 按风险分级调用 `reviewer` → 合并并更新本计划进展；全部完成后将本文件移至 `docs/exec-plans/completed/` 并将 `status` 改为 `done`。

## 进展

- 2026-12-11：在分支 `docs/workbench-pane-and-pty-terminal-plan` 完成总体方案落盘（`ADR-0026` 草案与 6 阶段执行计划），待新会话确认细节后按序实施。
