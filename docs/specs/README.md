---
status: active
updated: 2026-12-05
---

# 任务规格

这张表就是任务表。每个任务一份 spec，文件名 `T-xxx-短名.md`，模板在 harness/templates/spec.md，验收项写在 spec 里。

状态：todo / doing / blocked / done。验收通过准备提 PR 时，在同一 PR 内把本表状态和对应 spec 的 frontmatter status 一并改为 done（`hx check docs` 会检查两端一致）；卡住时改成 blocked 并在 spec 的“待澄清”写明原因。按表中顺序取第一个依赖已完成的 todo。

| 任务 | 规格 | 状态 | 风险 | 依赖 |
|---|---|---|---|---|
| T-001 | [搭建工程骨架并接入门禁](T-001-scaffold.md) | done | medium | - |
| T-002 | [架构分层规则机械化](T-002-layering-lint.md) | done | low | T-001 |
| T-003 | [端到端冒烟测试](T-003-e2e-smoke.md) | done | low | T-001 |
| T-004 | [语义 Token 真相源与对比度测试](T-004-ui-design-system.md) | done | low | T-002 |
| T-005 | [防 AI 味 UI 门禁 design-guard](T-005-ui-design-guard.md) | done | medium | T-004 |
| T-006 | [开发态 Design Specimen 视觉样板页与双模式校准](T-006-design-specimen.md) | done | low | T-005 |
| T-007 | [设置分组原语 SettingsGroup / SettingsRow](T-007-settings-group.md) | done | low | T-006 |
| T-008 | [agent-core 协议无关 IR 与插件 SPI](T-008-ir-and-spi.md) | done | medium | - |
| T-009 | [可中断 ReAct 循环](T-009-react-loop.md) | done | medium | T-008 |
| T-010 | [首个协议适配 crate：Anthropic Messages](T-010-provider-anthropic.md) | done | medium | T-008 |
| T-011 | [系统钥匙串凭据存取](T-011-keychain-credentials.md) | done | high | T-008 |
| T-012 | [Tauri 对话桥接与最小运行时组装](T-012-tauri-chat-bridge.md) | done | high | T-009、T-010、T-011 |
| T-013 | [最小双栏对话工作台 UI（能对话里程碑）](T-013-minimal-chat-workbench-ui.md) | done | medium | T-012 |
| T-014 | [OpenAI Chat Completions 适配 crate](T-014-provider-openai-chat.md) | done | medium | T-010 |
| T-015 | [OpenAI Responses 适配 crate](T-015-provider-openai-responses.md) | done | medium | T-010 |
| T-016 | [SQLite 会话与 Trace 存储插件（含原 T-017）](T-016-storage-sqlite.md) | done | high | T-009 |
| T-018 | [左栏会话持久化、列表与切换](T-018-session-list-and-sqlite-persistence.md) | done | high | T-013、T-016 |
| T-019 | [汇总胶囊与步骤时间轴（含 Trace 全链路落盘与读取）](T-019-trace-timeline-and-persistence.md) | done | high | T-013、T-016、T-018 |
| T-020 | [审批策略引擎](T-020-approval-policy.md) | done | high | T-009 |
| T-021 | [SQLite Schema 单版本直建，删除 v1→v2 迁移](T-021-sqlite-schema-single-version.md) | done | low | T-019 |
| T-026 | [Trace 工具调用显式 cancelled 状态](T-026-tool-call-cancelled-status.md) | done | high | T-019 |
| T-027 | [文件沙箱工具](T-027-tool-file-sandbox.md) | done | high | T-020 |
| T-022 | [受控终端工具](T-022-tool-controlled-terminal.md) | done | high | T-020 |
| T-023 | [流内审批卡 UI、恢复执行 IPC、按会话工作区绑定与运行时装配](T-023-in-stream-approval-and-workspace-binding.md) | done | high | T-012、T-013、T-019、T-020、T-022、T-027 |
| T-024 | [设置页 UI、三协议多配置切换、模型同步与持久化安全策略](T-024-settings-multi-profile-and-policy.md) | done | high | T-011、T-014、T-015、T-023 |
| T-025 | [基础上下文预算插件](T-025-context-budget.md) | done | medium | T-009、T-012 |
| T-028 | [自定义 Select 原语、独立多 Tab 可搜索设置页与纯选择工作区选择器](T-028-ui-select-settings-page-and-workspace-picker.md) | done | medium | T-023、T-024 |
| T-029 | [设置模态对话框原语、复合表单弹窗化与输入舱自适应上限收紧](T-029-settings-dialogs-and-composer-height.md) | done | medium | T-028 |
| T-030 | [按模型推理强度与可配置执行步数](T-030-reasoning-effort-and-step-limit.md) | done | high | T-024、T-025 |
| T-031 | [助手消息 Markdown 渲染与外链安全打开](T-031-assistant-markdown-rendering.md) | done | high | T-019、T-023 |
| T-032 | [内置工具调用的语义化展示](T-032-tool-call-presentation.md) | done | medium | T-019、T-022、T-027 |
| T-033 | [工具增量输出：Tool SPI、内核事件与终端边读边推](T-033-streaming-tool-output-core.md) | done | high | T-022、T-023 |
| T-034 | [工具增量输出：IPC 事件、行级脱敏与时间轴实时显示](T-034-streaming-tool-output-ui.md) | done | high | T-032、T-033 |
| T-035 | [pi 宿主接入 harness 钩子与门禁](T-035-pi-hook-host.md) | done | medium | - |
