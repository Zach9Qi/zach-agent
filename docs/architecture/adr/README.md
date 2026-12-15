---
status: active
updated: 2026-12-15
---

# 架构决策记录（ADR）

新决策复制 harness/templates/adr.md，编号递增，在下表登记。被替代的 ADR 状态改为 superseded，不删除。

| 编号 | 标题 | 状态 |
|---|---|---|
| [0001](0001-agent-harness.md) | AI 长期自主迭代的 harness 设计 | superseded（被 0004、0016 替代） |
| [0002](0002-tech-stack-and-workspace.md) | 技术栈、UI 原语方案与微内核 Cargo Workspace | accepted |
| [0003](0003-layering-enforcement.md) | 分层规则的机械检查方式 | accepted |
| [0004](0004-harness-slimming.md) | harness 瘦身：回归原生 Git/CI 门禁 | superseded（被 0016 替代） |
| [0005](0005-branch-isolated-session-handoff.md) | 按分支隔离的跨会话交接闭环 | superseded（被 0016 替代） |
| [0006](0006-ui-design-system-and-harness.md) | 苹果风设计系统与防 AI 味 UI Harness | accepted |
| [0007](0007-protocol-agnostic-ir-and-plugin-spi.md) | 协议无关 IR、插件 SPI 与微内核依赖边界 | accepted |
| [0008](0008-sqlite-storage-schema-and-trace-redaction.md) | 单文件 SQLite 存储 Schema、迁移与 Trace 脱敏契约 | accepted |
| [0009](0009-approval-policy-and-workspace-boundary.md) | 审批策略引擎规则模型与工作区路径边界安全契约 | superseded（被 0028 替代） |
| [0010](0010-tauri-ipc-streaming-and-window-shell.md) | Tauri IPC 事件流、运行生命周期、密钥边界与跨平台窗口契约 | accepted |
| [0011](0011-sqlite-persistence-and-trace-timeline-contract.md) | 会话持久化、Trace 全链路与步骤时间轴契约 | accepted |
| [0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) | 内置工具沙箱、按会话工作区与流内审批闭环契约 | accepted（第 2 节宿主 Shell 与第 4 节按平台词法复检部分被 0022 取代） |
| [0013](0013-multi-profile-providers-and-persistent-policy.md) | 多配置三协议连接、模型同步与持久化安全策略契约 | accepted（第 1 节 OpenAI Chat 端点拼接与第 2～4 节配置文件、Profile 形状、命令数部分被 0021 取代） |
| [0014](0014-reasoning-effort-and-unbounded-steps.md) | 按模型推理强度与默认不设上限的执行步数契约 | accepted（决策 7、8 的存放位置部分被 0021 取代） |
| [0015](0015-streaming-tool-output-channel.md) | 工具执行期增量输出通道契约（演进 0007、0011、0012） | accepted |
| [0016](0016-harness-v3.md) | harness v3：轻量化设计总纲 | accepted |
| [0017](0017-step-aggregated-turn-timeline.md) | 按步聚合的 Turn 时间轴、流内审批归位与正文投影契约（演进 0011、0012） | accepted |
| [0018](0018-step-model-timing-and-directional-tokens.md) | 单步模型名、首字/模型计时、ModelFinished 流事件与上下行 Token 契约（演进 0007、0008、0010、0011、0017） | accepted |
| [0019](0019-live-model-progress-and-structured-step-metrics-ui.md) | 实时模型进度流事件与全链路动态计时、结构化步指标 UI 契约（演进 0010、0015、0017、0018） | accepted |
| [0020](0020-architecture-boundaries-and-primitives-extraction.md) | 全仓架构边界重组、公共原语下沉与模块化拆分契约 | accepted |
| [0021](0021-config-file-split-and-provider-presets.md) | 配置文件拆分、服务商预设注册表、兼容选项收敛与保存后模型同步契约（部分取代 0013、0014） | accepted（模块落点、ChatRuntime 签名与集成测试由 0024 迁入 crates/agent-runtime/；命令数由 T-061、0022、0023、0025 扩至 27 项） |
| [0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md) | 受控终端 shell 可选择、移除 cmd.exe 与按 shell 语法授权契约（部分取代 0012） | accepted |
| [0023](0023-message-timestamps-and-session-rewind.md) | 对话消息时间戳、用户消息复制与会话回退（含文件快照还原）契约 | accepted |
| [0024](0024-headless-agent-runtime-and-turn-outcomes.md) | 无头运行时抽离、显式回合终态记录与前端共享/开发隔离层契约（演进 0003、0006、0010、0011、0020、0021、0023） | accepted |
| [0025](0025-context-management-and-compaction.md) | 独立上下文管理、四层管线与检查点滚动压缩契约（演进 0007、0008、0011、0021、0023、0024） | accepted |
| [0026](0026-three-column-workbench-and-pty-terminal.md) | 左中右三栏工作台、可扩展右侧面板与真 PTY 内置终端契约（演进 0006、0010、0012、0015、0022、0024） | accepted |
| [0027](0027-model-catalog-and-provider-overrides.md) | 自动生成内嵌模型目录、单模型稀疏覆写与微美元计费契约（演进 0021、0025） | accepted |
| [0028](0028-approval-mode-guardrails-and-trust-redesign.md) | 审批机制全面重构：会话权限模式、硬边界守卫、分级信任与 Hook 管线（演进 0007、0008、0010、0012、0013、0021、0022、0024，落地时取代 0009） | accepted |
| [0029](0029-runtime-crate-split-frontend-state-and-ts-codegen.md) | 无头运行时子 crate 拆分、前端领域状态机下沉与 `ts-rs` 契约代码生成（演进 0003、0010、0024、0026、0027、0028） | accepted |
| [0030](0030-multimodal-image-attachments-and-retention.md) | 统一多模态图片外置存储、工具读图全链路水化与三级静默清理 | superseded（已被 0031 取代） |
| [0031](0031-minimal-dedup-image-pipeline.md) | 极简 SHA-256 单轨去重图片链路与受控协议渲染（取代 ADR-0030） | accepted |
| [0032](0032-prompt-and-skill-system.md) | 统一提示词与技能（Prompt & Skill）体系契约（演进 0007、0008、0010、0025、0028、0029） | accepted（第 1、2 节动态尾注与缓存编码策略由 0033 演进） |
| [0033](0033-prompt-caching-architecture.md) | Prompt Caching 架构重构：不可变系统前缀、增量运行时上下文、Forked 压缩与三协议缓存策略（演进 0007、0025、0032） | accepted |
| [0034](0034-resilience-resumable-turns-and-run-control.md) | 执行韧性、可恢复回合（Resumable Turns）与统一 RunControl 架构（演进 0007、0008、0010、0011、0017、0018、0019、0023、0024、0028、0029） | accepted |
| [0035](0035-harness-operation-scheduling.md) | 操作依赖、质量证据与 Rust 工具边界 | proposed |
