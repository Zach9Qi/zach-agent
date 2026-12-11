---
status: done
updated: 2026-12-11
---

# 执行计划：左中右三栏工作台、可扩展右侧面板与真 PTY 内置终端

已落盘并接受 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md)（`accepted`），6 个纵切任务（`T-087`～`T-092`）与文档同步均已完成并归档。

## 目标与完成标准

1. 将主工作台演进为**左栏会话导航 + 中栏主对话画布 + 右侧按需展开工作面板**的三栏结构，为内置终端、后续内置浏览器与预览面板建立统一容器，冷启动默认收起右栏并保持双栏零回归。
2. 落地跨平台真 PTY 内置终端（Windows ConPTY / Unix PTY）与抗伪造 OSC 633 Shell Integration，具备与真实系统终端一致的输入输出体验（彩色、原地进度刷新、持久环境与后台服务、人工交互输入），视觉采用 macOS / Oh My Zsh 风格并完全受 Quiet Precision 设计系统与 `design-guard` 守护。
3. 打通 Agent 对内置终端的受控执行、只读观测与中断控制闭环，守住审批策略、持久 `cwd` 沙箱复检、忙碌禁写、跨会话隔离与 `security-redact` 脱敏底线。

完成标准：
- `T-087`～`T-092` 全部合并且各自 spec 标为 `done`，`python harness/bin/hx.py gate`、定向 `e2e/smoke.spec.ts` 与亮/暗双模式视觉验收全绿。
- [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 转为 `accepted`，同步更新 [vision.md](../../product/vision.md)、[patterns.md](../../design/patterns.md) 与 [overview.md](../../architecture/overview.md)。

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
- **中右共享 `44px` 顶栏**：Windows/Linux 三键永远钉在窗口右上角热区，右栏开关与拖拽调宽不导致三键移位。
- **二次宽度钳位与窄屏互斥**：右栏渲染宽严格受限于 `clamp(preferred, 320, min(floor(S * 0.65), S - 420 - 1))`；窗宽 `< 1080px` 时左栏与右栏严格双向互斥（含展开右栏、拖窄窗口与窄屏点击「展开侧栏」），确保 `880 × 560` 最小窗宽整窗零横向溢出。
- **设置页隐藏保活**：切入 `view === "settings"` 时以 `hidden` + `inert` 保留对话与右栏挂载，不卸载 `@xterm/xterm` 与终端 `Channel`。
- **零占位项原则**：无可用模块时不渲染空右栏开关；首期仅启用终端时不展示灰置“浏览器”占位按钮。

## 任务拆分（规划队列，待立项登记至 `docs/specs/README.md`）

按 `harness/agents/planner.md` 控制单 PR 体量（生产代码 `<= 800` 行、文件 `<= 25`），`high` 契约批次先立 spec 再实施，`medium` 任务 spec 与实现同 PR：

| 规划编号 | 任务范围与核心产出 | 依赖 | 风险 | 建议阶段 |
|---|---|---|---|---|
| `T-087` | **三栏工作台布局壳层与设置页隐藏保活**：改造 `App.tsx` 设置页早退为 `hidden` + `inert` 保活；新增 `src/features/right-pane/` 容器壳、拖拽分隔线（含宽度持久化）、`1080px` 双向窄屏互斥与视口 `DOMRect` 观测；由 `src/app/App.tsx` 直接挂载 `RightPane` 并消费 `RightPaneModuleId`（保证生产零死导出且不反向从 `src/dev/` 导入 `features/`）；演进 `TitleBar.tsx` 承载条件显示的右栏开关（`Ctrl/Cmd+J`，无注册模块时不露空壳按钮）；`T-090` 接入前可由 `App.tsx` 在 `import.meta.env.DEV` 下注入仅依赖 `types`/`lib`/`shared` 的 `src/dev/` 预览内容辅助 E2E 验收；扩充 `e2e/layout-invariants.ts` 整窗溢出检查与 `e2e/smoke.spec.ts` `1280×800`/`1080px`/`880×560` 用例 | - | medium | 阶段 1 |
| `T-088` | **独立 PTY 引擎与抗伪造 OSC 633（`crates/terminal-pty/`）**：新建零 `approval-policy`/`tool-*`/`tauri*`/DB 依赖且 `#![forbid(unsafe_code)]` 的 crate 并纳入 `workspace_layering/dep_closures.rs` 闭包守卫；引入 `portable-pty` 与 `vt100`；实现多会话 `PtyManager`、按角色区分环境变量（`PAGER=cat`/`GIT_TERMINAL_PROMPT=0` 仅限 `Agent`）、5 种 shell 带 `nonce` 的 OSC 633 脚本与边界解析、精确白名单转义过滤（含 C0/DEC 私有模式、剥离 OSC 52、禁 OSC 8 `file://`、Rust 代答 `CSI 6 n`）、`seq` 原子快照与 `vt100` 纯文本脱敏、Windows ConPTY + Job Object 零孤儿回收测试 | - | high | 阶段 2 |
| `T-089` | **无头运行时终端编排、状态通道与双端 IPC 契约**：`ChatRuntime` 接入 `Arc<PtyManager>` 及 `rewind_session` / `delete_session` / `set_session_workspace` / `RunEvent::Exit` 四类清理；新增 7 项 IPC 命令（`terminal_create` 固定 `User` + `cwd` 校验、`terminal_attach` 原子 `seq` 订阅、`terminal_watch_status` 状态推送流、`terminal_write_input` 人类独占、`terminal_resize`、`terminal_close`、`terminal_list_sessions`）及 `ChatStreamEvent::ToolTerminalBound`、`terminal_exec` 运行态文本头契约；同步 `capabilities/default.json`、`config_contract.rs`（含 OSC 8 协议门禁）与双端黄金契约 | T-088 | high | 阶段 3 |
| `T-090` | **前端右栏真终端 UI 与亮/暗双模式 macOS Zsh 风格主题**：引入 `@xterm/xterm` 与 `@xterm/addon-fit`（按需 WebGL + Canvas 回退）；在 `src/styles.css` 新增跟随应用主题切换的亮/暗终端与 ANSI 16 色语义 Token（亮色浅石板 / 暗色冷暗石板 Oh My Zsh 风格，过 `design-tokens.test.ts`/`design-guard`）；实现 `src/features/terminal/` 多标签栏、接入 `terminal_watch_status` 实时驱动顶栏 6px 呼吸点与角色标识、新建/清屏/关闭、终端焦点键盘隔离（不误触发全局 `Escape`）、`ResizeObserver` 同步 `cols/rows`、浏览器预览空态与亮暗双模式视觉验收 | T-087、T-089 | medium | 阶段 4 |
| `T-091` | **Agent 读写与操控内置终端闭环**：演进 `terminal_exec` 接入本会话 `Agent` 托管 PTY（持久 `cwd` 投影至无状态审批引擎重评沙箱、忙碌 PTY 绝对禁写、支持 `background` 与超时保活返回 `running: terminal_id=...`）；按安全语义拆分新增 `terminal_list`、`terminal_read`（仅本会话 `Agent` 终端）、`terminal_read_user`（仅 `User` 终端，默认 `Ask` 且 `SessionAlwaysScope::Disabled` 禁整工具升级）、`terminal_interrupt`（仅 `Agent` 终端），统一登记至 `BuiltinToolDefaultsDto`/`CONTROLLED_BUILTIN_TOOLS` 并守住 `G-01`/`G-11` 与回退/取消测试 | T-089 | high | 阶段 5 |
| `T-092` | **时间轴终端块双向联动、文档同步与收尾**：扩展 `terminal-output.ts` 解析 `running: terminal_id=...`；时间轴 `terminal_exec` 卡片改用 `useLayoutEffect` 贴底并接入 `ToolTerminalBound` 提供「在终端中查看/接管」一键展开右栏与聚焦对应标签；处理待交互轻提示与自动展开偏好；同步修订 [vision.md](../../product/vision.md)、[patterns.md](../../design/patterns.md)、[overview.md](../../architecture/overview.md)，将 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 转为 `accepted` 并将本计划归档至 `completed/` | T-090、T-091 | medium | 阶段 6 |

并行说明：`T-087`（纯前端三栏壳层）与 `T-088`（纯 Rust PTY crate）互不相交，可并行推进；因 `T-089` 已冻结 `terminal_watch_status` 状态流与 `ToolTerminalBound` 契约，`T-089` 合入后 `T-090` 与 `T-091` 亦可真正并行。

## 关键风险与防回归控制

1. **顶层窗口壳层与设置页保活回归**：`T-087` 改动 `App.tsx` 与 `TitleBar.tsx`，合并前必跑定向 `e2e/smoke.spec.ts` 并核对整窗溢出、Windows 三键贴角、macOS 交通灯安全距与切设置页状态保留。
2. **Windows ConPTY 清理与抗伪造边界**：`T-088` 须在 Windows 实测 `pwsh`、Windows PowerShell 5.1 与 Git Bash 下的取消/超时/关闭标签场景，确认零孤儿进程与子进程无法伪造 `633;D` 空闲。
3. **审批、沙箱与脱敏底线不回退**：`T-089` 与 `T-091` 以自动化测试锁死持久 `cd ..` 沙箱重评、忙碌 PTY 禁写、跨会话/跨角色拒绝、`terminal_read_user` 禁 `always`、Agent 无法调 `terminal_write_input`、密码不落盘、`terminal_read` 100% 脱敏及 OSC 52/OSC 8 `file://` 拦截。
4. **未来内置浏览器零返工**：`T-087` 在右栏内容视口容器预留稳定 `DOMRect` 与模块注册表，后续浏览器直接按 Tauri 2 原生子 Webview 接入。

## 决策日志

- 2026-12-11：起草 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 与本计划，确立“左栏通顶 + 中右共享 `44px` 顶栏 + 右侧按需可扩展面板”与“独立 `crates/terminal-pty` + 抗伪造 OSC 633 + `@xterm/xterm`”整体路线。
- 2026-12-11（首轮独立审查修订）：补齐持久 `cwd` 沙箱二次校验、忙碌 PTY 禁写与 `nonce` 抗伪造、`terminal_read`/`terminal_read_user` 语义拆工具守住 `G-01`/`G-11`、`seq` 原子快照与 `terminal_watch_status`/`ToolTerminalBound` 状态推送、C0/DEC 私有模式放行与禁 OSC 8 `file://`、`1080px` 三栏互斥钳位与 `App.tsx` 设置页隐藏保活，以及收尾同步 `vision.md`。
- 2026-12-11（人类拍板 5 项默认值）：终端底色跟随应用主题切换（亮色用浅色终端面、暗色用冷暗石板面）；其余 4 项采用推荐值（`terminal_read_user` 默认 `Ask` 且禁升级“始终允许”；Agent 跑命令默认不强行弹开右栏；Agent 终端按会话隔离且用户终端支持全局或随工作区；展示轨逐字低延迟渲染且模型/Trace 100% 脱敏）。确定由阶段 1 `T-087` 起手。

## 新会话开工步骤

1. 阅读 [ADR-0026](../../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 与本计划，与人类确认末尾 5 项待拍板默认值（或直接按推荐默认值定稿）。
2. 在 `docs/specs/README.md` 按当前批次登记任务（先做 `T-087` 可 spec 与实现同 PR；进入 `T-088`/`T-089`/`T-091` 前先立高风险 spec 并核对 `workspace_layering` 与 `config_contract`）。
3. 每步遵循 `AGENTS.md`：分支开发 → 定向单测 → `python harness/bin/hx.py gate` → 按风险分级调用 `reviewer` → 合并并更新本计划进展；全部完成后将本文件移至 `docs/exec-plans/completed/` 并将 `status` 改为 `done`。

## 进展

- 2026-12-11：在分支 `docs/workbench-pane-and-pty-terminal-plan` 完成总体方案落盘，并按首轮独立审查结论修补全部安全、契约与布局边界缺口。
- 2026-12-11：完成 5 项默认值人类拍板与阶段 1 `T-087`（三栏工作台布局壳层、右栏容器与设置页保活）。
- 2026-12-11：完成阶段 2 `T-088`（独立 `crates/terminal-pty/` 跨平台 PTY 引擎、抗伪造 OSC 633、转义白名单、`vt100` 脱敏与 Windows/Unix 零孤儿回收）。
- 2026-12-11：完成阶段 3 `T-089`（`ChatRuntime` 终端编排与四类生命周期清理、7 项最小授权 IPC 命令与双通道流、`ToolTerminalBound`、`terminal_exec` 运行态文本头契约、OSC 8 协议门禁与双端黄金契约）。
- 2026-12-11：完成阶段 4 `T-090`（前端右栏 `@xterm/xterm` 多标签真终端 UI、亮/暗双模式 macOS Zsh 风格语义 Token 与对比度锁死、自动查询应答拦截、键盘焦点隔离、浏览器预览空态与亮暗视觉验收）。
- 2026-12-11：完成阶段 5 `T-091`（`terminal_exec` 接入真 PTY 与持久 `cwd` 投影审批、忙碌禁写与后台/超时保活，按安全语义拆分新增 `terminal_list`/`terminal_read`/`terminal_read_user`/`terminal_interrupt` 4 项工具并同步 9 项内置工具策略、G-11 守卫与双端黄金契约）。
- 2026-12-11：完成阶段 6 `T-092`（时间轴 `running: terminal_id=...` 解析、`tool_terminal_bound` 绑定、`useLayoutEffect` 贴底、「在终端中查看 / 接管终端」一键展开聚焦与待输入轻提示；同步更新 `vision.md`/`patterns.md`/`overview.md`，将 `ADR-0026` 转为 `accepted` 并归档本计划与 `T-087`～`T-092` 规格索引）。
