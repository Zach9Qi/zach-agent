---
status: done
updated: 2026-12-09
task: T-069
---

# T-069 设置页受控终端 shell 选择与不可用提示

## 目标
用户在设置页“通用”里选择受控终端使用的 shell（自动或本机探测到的候选），能看到当前实际生效的 shell；已选 shell 被卸载时看到回退提示。后端契约由 [T-068](T-068-terminal-shell-preference-and-ipc.md) 提供，语义见 [ADR-0022](../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md) 第 1、7 节。

## 范围
- 做：
  - `src/features/settings/TerminalShellGroup.tsx`（新文件）：`SettingsGroup` 内一行 `Select`，选项为“自动（`effective.label`）”加 `options` 全部候选；不可用候选禁用并标注未检测到；选择即调用 `setTerminalShell`，失败时回滚到上一次成功值并在组内显示错误。
  - 组内说明文字传达两件事：切换从下一轮对话生效（人类已确认的按轮快照语义）；切换成功后所有会话已授予的“会话内始终允许”规则立即清空，切回原 shell 也需重新授权（与 T-068 `set_terminal_shell` 在生效 shell 改变时调用 `clear_all()` 一致；选择后生效 shell 不变时不清空，文案不承诺“每次选择都清空”）。
  - 提示：`selectedUnavailable` 为真时显示“已选的 X 未检测到，当前使用 Y”类提示；`effective` 为 `null` 时显示终端工具不可用提示。
  - `src/features/settings/SettingsView.tsx`：在“通用”页“执行”分组后挂载，沿用常驻挂载 + `hidden` 切换；非桌面环境（`isDesktop` 为假）禁用。
  - `src/features/settings/settings-index.ts`：新增终端分组关键词（终端、shell、PowerShell、pwsh、Git Bash、bash、zsh），搜索“终端”同时命中本分组与安全页既有条目。
  - `src/app/App.tsx` 及相关 hook：打开设置页时调用 `getTerminalShells`，向 `SettingsView` 传入数据与回调。
- 不做：
  - 后端探测、持久化与 IPC（T-068）；按会话或按工作区设置；显示 shell 版本号；审批卡展示 shell。
- 删除的行为与对应断言：无。

## 行为规格
- 给定 `selected: null`、`effective.label` 为“PowerShell 7”，当打开设置页“通用”时，那么终端分组的选择器显示自动项且自动项文本包含“PowerShell 7”。
- 给定 `options` 中 `gitBash` 为 `available: false`，当展开选择器时，那么 Git Bash 项可见但不可选。
- 给定用户选择“Windows PowerShell 5.1”，当 `setTerminalShell` 成功时，那么选择器显示新值；当返回 `INVALID_INPUT` 时，那么选择器回到原值并在组内显示错误原因。
- 给定 `selected: "gitBash"`、`selectedUnavailable: true`、`effective.label` 为“PowerShell 7”，当打开设置页时，那么组内显示回退提示，提示中同时出现 Git Bash 与 PowerShell 7。
- 给定 `effective: null`，当打开设置页时，那么组内提示终端工具当前不可用。
- 给定在设置搜索框输入“Git Bash”，当过滤时，那么终端分组可见。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 选项与提示推导纯函数：自动项文本含 `effective.label`、不可用项禁用、回退提示与无可用 shell 提示的触发条件 | `bun run test -- src/features/settings/terminal-shell-options.test.ts` |
| A2 | 交互主路径（jsdom）：选择后调用 `setTerminalShell`，失败回滚并显示错误 | `bun run test -- src/features/settings/SettingsView.test.tsx` |
| A3 | 搜索“Git Bash”“终端”命中终端分组 | `bun run test -- src/features/settings/settings-index.test.ts` |
| A4 | 样式只用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错；亮/暗双模式用内置浏览器（或既有 `E2E_SCREENSHOTS=1` 截图）核对 `docs/design/anti-patterns.md` 第 2 节，PR 描述附截图说明 | `bun run lint` |
| A5 | 门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 选项与提示的推导放在 `src/features/settings/terminal-shell-options.ts` 纯函数中，组件只负责渲染与回调，A1 在 Node 层覆盖分支，A2 只测一条主路径，不为静态文案写断言。
- 控件宽度沿用 `src/lib/ui/control-width.ts` 的既有档位；提示使用 `tokens.md` 中的提示/警示语义类，不新增色值。
- 选择器数据在设置页打开时拉取一次；保存成功后以 `setTerminalShell` 返回的 `TerminalShellsDto` 覆盖本地状态，不再额外请求。
- 预估：生产代码约 180 行，含测试总 diff 约 350 行，变更文件约 8 个。
- 风险 `medium`：单个设置分组 UI，不碰顶层布局与滚动壳层。

## 待澄清
无。
