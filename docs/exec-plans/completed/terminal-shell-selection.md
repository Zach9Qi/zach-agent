---
status: done
updated: 2026-12-10
---

# 执行计划：受控终端 shell 可选择

## 目标与完成标准
Windows 上 `terminal_exec` 不再使用 `cmd.exe`，用户可在设置页选择 PowerShell 7、Windows PowerShell 5.1、Git Bash（Unix 为自动 `/bin/sh`、bash、zsh），审批授权按真实执行 shell 的语法判定。完成标准：T-067～T-069 全部 `done`，ADR-0022 为 `accepted`。契约见 [ADR-0022](../../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md)。

## 任务拆分
| 任务 | 依赖 | 风险 | 状态 |
|---|---|---|---|
| [T-067](../../specs/T-067-terminal-powershell-and-syntax-scoped-approval.md) 移除 cmd.exe、自动 PowerShell、守卫按语法、会话规则绑定 shell | - | high | done |
| [T-068](../../specs/T-068-terminal-shell-preference-and-ipc.md) 偏好持久化、Git Bash 与 bash/zsh、IPC | T-067 | high | done |
| [T-069](../../specs/T-069-terminal-shell-settings-ui.md) 设置页选择与不可用提示 | T-068 | medium | done |
| 后续演进（已转记至 [tech-debt.md](../tech-debt.md) `D-006`）PowerShell 专用词法器：按 PowerShell 真实语义拆分语句与参数，供高危基线和 `Deny`/`Ask` `commandPattern` 规则使用，消除 ADR-0022“后果”中的残余风险 | T-067 | high | 转技术债 |

## 决策日志
- 2026-12-09：拆成三份而不是两份，因为后端单 PR 预估生产代码约 1,100 行、总 diff 约 2,300 行，超过 800/1,500 上限；按“先把执行与授权改安全（T-067），再开放选择（T-068）”顺序合并，`main` 在每一步都不会出现执行 shell 与授权语义不一致的状态。
- 2026-12-09：WSL 放第二期，不在本计划内立项。
- 2026-12-09（PR #139 首轮审查后人类确认）：默认 `terminal_exec` 工具级 `Allow` 下的 PowerShell 残余风险本阶段保持现状，之后由人类自定义放行/询问/拒绝规则；PowerShell 启动带 `-ExecutionPolicy RemoteSigned`；生效时机为按轮快照、下一轮生效。
- 2026-12-09：主动切换 shell（`set_terminal_shell` 改变生效 kind）时清空全部会话规则，切回也须重新授权；`ShellKind` 绑定只处理安装/卸载导致的被动切换。

## 进展
- 2026-12-09：`T-067`～`T-069` 全部完成并合并，[ADR-0022](../../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md) 转为 `accepted`。
- 2026-12-10：M2 前收尾归档至 `docs/exec-plans/completed/`，未立项的 PowerShell 专用词法器残余风险转记至 [tech-debt.md](../tech-debt.md) `D-006`。
