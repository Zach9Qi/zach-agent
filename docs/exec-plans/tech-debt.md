---
status: active
updated: 2026-12-12
---

# 技术债

每条写清：问题、位置、影响、建议的处理方式。处理完删掉该行，并在提交信息里引用。

| 编号 | 问题 | 位置 | 影响 | 建议 |
|---|---|---|---|---|
| D-001 | e2e 只覆盖 Vite dev server，没有驱动真实 Tauri 窗口 | e2e/ | IPC 权限配置错误在 e2e 里发现不了 | 引入 tauri-driver + WebdriverIO，Windows 先行 |
| D-006 | PowerShell 环境下高危毁灭命令基线仍沿用 POSIX 风格语句拆分（见 [ADR-0022](../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md) 后果与 [ADR-0028](../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md) 决策 5） | `crates/command-guard/` | `ADR-0028` 移除 `customRules`/`commandPattern` 与默认直通 `exec` 后，自定义规则与 `auto_edit` 常规命令已不再受该项影响；残余边界仅存于 `full_auto` 模式（及前置基线判定）中，PowerShell 特有分隔/反引号逃逸（如 `\;`、``Re`move-Item``、`@(...)`）可能绕过基于 POSIX 拆分的高危毁灭基线（安全前缀记忆与内置只读白名单均由 `ShellSyntax::PowerShell` 严格白名单守住） | 择机独立立项实现 PowerShell 专用词法器，按 PowerShell 真实语义拆分语句后复核毁灭命令基线 |
