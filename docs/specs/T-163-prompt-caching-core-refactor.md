---
status: doing
updated: 2026-12-15
task: T-163
---

# T-163 Prompt Caching 根本重构：双段不可变系统前缀、增量 RuntimeContext、Forked 压缩与三协议缓存策略

## 目标
彻底消除动态尾注、UTC 跨日、冷启动压缩与协议参数缺位导致的 Prompt Cache 击穿与写缓存溢价，让 Anthropic、OpenAI Responses 与 OpenAI Chat 三协议在多轮对话与上下文压缩中最大化命中前缀缓存。

## 范围
- 做：
  - `crates/agent-core`：`SystemPrompt` 移除 `dynamic_tail`（仅留 `static_blocks`/`session_blocks`/`cache_key`）；`ContentBlock` 新增 `RuntimeContext { text }`；新增 `PromptCacheTtl` / `PromptCachePolicy` 接入 `ModelRequest`、`TurnRequest`、`CompactionRequest`（并补 `CompactionRequest.reasoning`）；更新 `compute_context_fingerprint`。
  - `crates/prompt-kit`：工作区绑定与信任态迁入 `session_blocks` 的 `<workspace_context>`；移除 `PromptLayer::DynamicL3` 与 `dynamic_tail_tokens`（替换为 `workspace_context_tokens`）；`CompiledPrompt` 产出 `turn_context: TurnRuntimeContext` 并实现基于活跃历史增量比对的 `render_turn_runtime_context_delta` 与预览渲染。
  - `crates/provider-common`、`provider-anthropic`、`provider-openai-responses`、`provider-openai-chat`：支持 `ContentBlock::RuntimeContext` 编码；Anthropic 支持 `Disabled` 零 `cache_control`、`Default`（5m）与 `Extended`（1h）TTL 及 `cache_creation` 细分回退解析；OpenAI Responses & 官方 Chat 共享模型分流保留策略（免费 `24h` 自动开启、付费 `12h` 随 `Extended` 开启、不支持模型与第三方网关绝不发送）；OpenAI Chat 官方端点透传 `prompt_cache_key` 且 SSE 兼容 `prompt_cache_hit_tokens`。
  - `crates/context-manager`：升级 `compact_context` 为 Forked Cache-Preserving Compaction 主路径（原样复用 `system`/`tools`/`reasoning`/`cache_policy` 与微裁剪后完整历史前缀）+ 异常/超窗/未水化图自动降级 `PromptCachePolicy::Disabled` 的 `<transcript>` 兜底。
  - `crates/runtime-config`、`crates/runtime-dto`、`crates/agent-runtime`：`settings.json` 与 `PromptSettingsDto` / `UpdatePromptSettingsInput` 增 `extended_prompt_cache_ttl`（默认 `false`）；`ResolvedConnection` 增 `supports_openai_cache_params`；`EffectivePromptPreviewDto` 移除 `Dynamic` 分段并增 `turn_context_preview`；运行期传入本机本地日期 `YYYY-MM-DD`，并在文本与图片消息落盘路径按需注入 `ContentBlock::RuntimeContext`（前端投影自动隐藏）；同步 TS 契约并做前端最小编译与测试适配。
- 不做：
  - 不新增设置页「延长缓存保留」开关控件与生效提示词弹窗的「轮次动态上下文预览」新版 UI 排版（交由 `T-164` 独立 UI PR 交付）。
  - 不修改工具返回图片“当步送原图、下一步折叠占位”的微裁剪策略。
  - 不升级 SQLite Schema 版本（`ContentBlock::RuntimeContext` 复用既有 `messages.content_json`）。

## 行为规格
1. **不可变系统前缀与增量动态注入**：给定任意会话，第 1 轮发送普通消息时 `SystemPrompt` 仅含 `static_blocks` 与 `session_blocks`（含 `<workspace_context>`），`User` 消息自动附带含本地日期与审批模式的 `ContentBlock::RuntimeContext` 并落盘；当第 2 轮同日同审批模式且无显式技能点名时，`User` 消息不重复附带 `RuntimeContext`，第 1 轮历史字节完全不变；当第 3 轮切换审批模式或传入 `/skill:<id>` 时，`SystemPrompt` 字节与指纹不变，仅第 3 轮 `User` 消息附带对应变更行，第 4 轮普通提问也不改写第 3 轮历史；前端投影的 `ChatMessageDto.content` 绝不包含 `<runtime_context>` 文本。
2. **Anthropic 缓存控制**：给定 `PromptCachePolicy::Disabled`，请求 JSON 中顶层与所有 `system`/`tools` 块均不含 `cache_control`；给定 `Enabled { Default }`，顶层与 `static`/`session` 块均发 `{"type":"ephemeral"}`；给定 `Enabled { Extended }`，均发 `{"type":"ephemeral","ttl":"1h"}`；总断点恒 `<= 3`。
3. **OpenAI 模型安全分流与通道隔离**：给定官方端点（`Openai` 预设或 `api.openai.com` 自定义连接）且 `Enabled`，Responses 与 Chat 均透传 `prompt_cache_key`；对 `gpt-4.1*` / `gpt-5` / `gpt-5.1*`..`gpt-5.5*` 发 `prompt_cache_retention: "24h"`；对 `gpt-5.6*` / `gpt-6*` 仅在 `Extended` 时发 `prompt_cache_options: {"ttl":"12h"}`；对 `gpt-4o*` / `o3*` / 未知模型不发保留参数；对第三方网关（DeepSeek、智谱等）不发 `prompt_cache_key` 及保留参数；`Disabled` 时全通道省略。
4. **Forked 压缩与无缓存兜底**：给定非 `OverflowRecovery`、无未水化图片且总估算在预算内的会话压缩，`compact_context` 发出的 `ModelRequest` 与主对话具有完全一致的 `system`、`tools`、`reasoning`、`cache_policy` 与微裁剪历史前缀，并在末尾追加禁止工具调用的 `User` 摘要指令；当不满足条件或 Forked 返回空文本/工具调用/超窗错误时，自动降级为 `PromptCachePolicy::Disabled` 的有界 `<transcript>` 请求。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`prompt-kit`、`provider-*`、`context-manager`、`runtime-config`、`runtime-dto`、`agent-runtime` 全部单测与集成测试通过 | `cargo test --workspace` |
| A2 | TS 契约零漂移、前端类型检查、ESLint 与 Vitest 通过 | `bun run ipc:check; bun run typecheck; bun run lint; bun run test` |
| A3 | 仓库全量门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
完整架构决策与取舍见 [ADR-0033](../architecture/adr/0033-prompt-caching-architecture.md)。

## 待澄清
无。
