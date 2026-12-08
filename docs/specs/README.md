---
status: active
updated: 2026-12-08
---

# 任务规格

这张表就是当前活跃任务表。每个任务一份 spec，文件名 `T-xxx-短名.md`，模板在 harness/templates/spec.md，验收项写在 spec 里。

任务状态只写在各 spec 的 frontmatter `status` 中（`todo / doing / blocked / done`）。验收通过准备提 PR 时，在同一 PR 内把对应 spec 的 frontmatter `status` 改为 `done`；卡住时改成 `blocked` 并在 spec 的“待澄清”写明原因。按表中顺序取第一个 frontmatter 为 `todo` 且依赖已完成的任务。

里程碑收尾时只将已完成条目归档至 `archive-M*.md` 子索引，不移动原 `T-xxx-*.md` 文件，以保持 ADR 与跨文档链接稳定（下一可用编号：`T-067`）。

| 任务 | 规格 | 风险 | 依赖 |
|---|---|---|---|
| T-035 | [按步聚合的步骤正文 DTO 与历史投影契约](T-035-step-text-projection-and-dto.md) | high | - |
| T-036 | [前端按步聚合时间轴、流内审批归位与流式同构](T-036-step-aggregated-timeline-ui.md) | high | T-035 |
| T-037 | [单步模型名、首字/模型计时、Schema v4 与流事件/DTO 契约](T-037-step-model-timing-metrics-contract.md) | high | - |
| T-038 | [单步模型、首字/速率与上下行 Token 展示 UI](T-038-step-metrics-and-directional-tokens-ui.md) | medium | T-037 |
| T-039 | [实时模型进度流事件契约与双端最小接入](T-039-live-model-progress-ipc.md) | high | - |
| T-040 | [全链路动态计时、审批暂停与结构化步头指标 UI](T-040-live-timers-and-structured-step-ui.md) | medium | T-039 |
| T-041 | [指标带 Token 平滑与缩写、流中逐步收起](T-041-smooth-compact-step-metrics.md) | medium | T-040 |
| T-042 | [macOS 风格细滚动条与对话贴底跟随](T-042-mac-scrollbar-and-auto-follow.md) | medium | - |
| T-043 | [对话流快速回到底部悬浮按钮](T-043-scroll-to-bottom-button.md) | medium | T-042 |
| T-044 | [输入舱底缝正文遮挡](T-044-composer-bottom-veil.md) | medium | T-043 |
| T-045 | [抽离安全脱敏与工作区沙箱原语 crate](T-045-security-redact-and-workspace-sandbox-crates.md) | high | - |
| T-046 | [抽离 provider-common 并拆解 Responses SSE](T-046-provider-common-and-responses-sse-split.md) | high | T-045 |
| T-047 | [抽离 command-guard、Tool 策略元数据与 approval-policy 拆分](T-047-tool-policy-metadata-and-command-split.md) | high | T-045 |
| T-048 | [拆分 Rust 运行时与 DTO、收口审批锁生命周期与 context-budget 去重](T-048-rust-runtime-and-dto-split.md) | high | T-045, T-046, T-047 |
| T-049 | [拆分前端 types/chat.ts、时间轴与步骤模块、抽离浮层关闭 Hook 并清理渲染期状态补丁](T-049-frontend-types-and-timeline-split.md) | medium | - |
| T-050 | [拆分 App.tsx 为领域 hooks 与薄壳、拆分设置域组件](T-050-app-hooks-and-settings-split.md) | medium | T-049 |
| T-051 | [流内审批卡视觉层级、去重挂起态与授权文案重设计](T-051-approval-card-redesign.md) | medium | T-049 |
| T-052 | [会话双模式时间轴：运行态过程叙事流、终态全步展开回溯与轻量视图切换](T-052-dual-mode-chat-timeline.md) | medium | T-051 |
| T-053 | [流内审批裁决后退场、无卡兜底紧凑状态行与探索簇恢复合并](T-053-resolved-approval-dismissal.md) | medium | T-052 |
| T-054 | [Anthropic Messages 请求开启提示缓存](T-054-anthropic-prompt-caching.md) | medium | - |
| T-055 | [单步与单会话提示缓存命中率展示](T-055-cache-hit-rate-ui.md) | medium | T-054 |
| T-056 | [回合汇总条平均 Token 速率与缓存命中率展示](T-056-turn-summary-rate-and-cache.md) | medium | T-055 |
| T-057 | [拆分 connection.json 为 providers.json 与 settings.json，并阻断旧钥匙串条目继承](T-057-split-providers-and-settings-config.md) | high | - |
| T-058 | [服务商预设注册表、路径前缀与连接 Schema/DTO 收敛](T-058-provider-presets-contract.md) | high | T-057 |
| T-059 | [新增 refresh_provider_models 命令、最小授权与双端契约](T-059-refresh-provider-models-command.md) | high | T-058 |
| T-060 | [设置页按服务商预设新建连接、高级折叠与保存后按需同步模型](T-060-provider-presets-settings-ui.md) | medium | T-059 |
| T-061 | [新增 test_provider_model 模型实际连通测试命令与双端契约](T-061-test-provider-model-command.md) | high | T-059 |
| T-062 | [全站文案减负、现代设置原语与通用/安全/关于页重设计](T-062-ui-declutter-and-settings-redesign.md) | medium | - |
| T-063 | [模型广场重设计：人性化表达、厂商图标、模型搜索滚动窗与实际连通测试](T-063-model-plaza-and-connectivity-test.md) | medium | T-061, T-062 |
| T-064 | [设置行控件宽度阶梯、TextField 原语与宽度门禁](T-064-control-width-ladder.md) | medium | T-063 |
| T-065 | [亮/暗双模式视觉色阶、控件质感与设置页比例校准](T-065-ui-surface-and-control-polish.md) | medium | T-064 |
| T-066 | [厂商图标换用构建期内联的官方彩色 logo](T-066-iconify-provider-icons.md) | medium | T-063 |

## 已归档索引
- [M1（含工程骨架与设计系统，T-001～T-034，共 33 项）](archive-M1.md)
