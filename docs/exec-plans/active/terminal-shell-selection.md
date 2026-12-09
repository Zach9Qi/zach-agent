---
status: active
updated: 2026-12-09
---

# 执行计划：受控终端 shell 可选择

## 目标与完成标准
Windows 上 `terminal_exec` 不再使用 `cmd.exe`，用户可在设置页选择 PowerShell 7、Windows PowerShell 5.1、Git Bash（Unix 为自动 `/bin/sh`、bash、zsh），审批授权按真实执行 shell 的语法判定。完成标准：T-067～T-069 全部 `done`，ADR-0022 为 `accepted`。契约见 [ADR-0022](../../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md)。

## 任务拆分
| 任务 | 依赖 | 风险 | 状态 |
|---|---|---|---|
| [T-067](../../specs/T-067-terminal-powershell-and-syntax-scoped-approval.md) 移除 cmd.exe、自动 PowerShell、守卫按语法、会话规则绑定 shell | - | high | todo |
| [T-068](../../specs/T-068-terminal-shell-preference-and-ipc.md) 偏好持久化、Git Bash 与 bash/zsh、IPC | T-067 | high | todo |
| [T-069](../../specs/T-069-terminal-shell-settings-ui.md) 设置页选择与不可用提示 | T-068 | medium | todo |

## 决策日志
- 2026-12-09：拆成三份而不是两份，因为后端单 PR 预估生产代码约 1,100 行、总 diff 约 2,300 行，超过 800/1,500 上限；按“先把执行与授权改安全（T-067），再开放选择（T-068）”顺序合并，`main` 在每一步都不会出现执行 shell 与授权语义不一致的状态。
- 2026-12-09：WSL 放第二期，不在本计划内立项。

## 进展
完成后移到 docs/exec-plans/completed/，并把 status 改成 done。
