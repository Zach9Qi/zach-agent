---
status: accepted
updated: 2026-12-15
---

# ADR-0033 Prompt Caching 架构重构：不可变系统前缀、增量运行时上下文、Forked 压缩与三协议缓存策略（演进 0007、0025、0032）

## 背景

ADR-0032 落地了三段 `SystemPrompt`（`static_blocks` / `session_blocks` / `dynamic_tail`）与多协议缓存适配，但在实际前缀 KV Cache 机制下存在四项根本性结构缺陷：

1. **`dynamic_tail` 仍位于 `system` / `instructions` 内**：Anthropic（`tools -> system -> messages`）与 OpenAI（`instructions + tools -> input`）均为严格线性前缀匹配。`dynamic_tail` 包含本轮 `Explicit Skills Requested`、当前 `Approval Mode` 与 `Date`（且运行期未传本地日期而回退为 UTC 日期，导致东八区工作时段 08:00 跨日），任一字段变化都会击穿紧随其后的整段历史对话缓存。
2. **第 2 层摘要压缩 0% 命中热缓存且在 Anthropic 多付 25% 写费**：`context-manager` 的 `compact_context` 更换了 `system`、清空了 `tools` 与 `reasoning` 并将历史重排为一次性 `<transcript>`；同时 `provider-anthropic` 硬编码无条件发送顶层与块级 `cache_control: ephemeral`，导致冷启动摘要既不命中已有缓存，还被按 1.25x 写入永不复用的缓存。
3. **扩展缓存保留期缺失与模型分流缺位**：OpenAI 支持免费 `24h` 缓存保留（`gpt-4.1`、`gpt-5`、`gpt-5.1`..`gpt-5.5`）及新一代 `prompt_cache_options.ttl: "12h"`（`gpt-5.6` / `gpt-6` 族系，付费写价），但向不支持模型（如 `gpt-4o` / `o3`）或第三方网关发送未知字段会触发 HTTP 400；Anthropic 的 `1h` 扩展 TTL（写价 2x）亦无开关控制。
4. **OpenAI 官方 Chat Completions 通道未发路由键且兼容网关缓存计数缺漏**：直连 `api.openai.com` 的 Chat Completions 未透传 `prompt_cache_key` 与模型安全保留参数；SSE 解码仅读 `prompt_tokens_details.cached_tokens`，未兜底兼容 `prompt_cache_hit_tokens`。

首个正式版本前不做旧契约兼容，一次性在核心 IR、编译器、压缩管线、三协议适配器与配置/IPC 层彻底根治上述问题（分 `T-163` 后端核心契约与 `T-164` 前端预览/设置 UI 两批交付）。

## 决策

1. **`SystemPrompt` 净化为纯不可变双段前缀，轮次动态上下文迁入 Append-Only `ContentBlock::RuntimeContext`**
   - `crates/agent-core` 的 `SystemPrompt` 移除 `dynamic_tail` 字段与 `dynamic_text()`，仅保留 `static_blocks`（L0 内核）、`session_blocks`（L1 预设/画像/全局规则/技能索引 + L2 工作区规则 + 会话级 `<workspace_context>`）与 `cache_key`。`compute_context_fingerprint` 同步仅覆盖 `static_blocks` 与 `session_blocks`，避免切换审批模式或跨日失效上下文用量锚点。
   - `ContentBlock` 新增 `RuntimeContext { text: String }`：仅允许附着在 `Role::User` 消息中随消息原子落盘（存于既有 `messages.content_json`，零 SQLite Schema 升级）；三协议编码器在出站时将其编码为对应文本块；`session_projection.rs` 投影用户消息给前端时仅取 `Text`/`ImageRef`，自动对气泡隐藏；会话回退时自动随消息一并裁切。
   - `crates/prompt-kit` 将工作区路径与信任态移入 `session_blocks` 的 `<workspace_context>` 块；`CompiledPrompt` 新增结构化 `turn_context: TurnRuntimeContext { local_date, approval_mode, explicit_skills }`，并提供纯函数 `render_turn_runtime_context_delta(current, active_messages)`：逆序扫描当前活跃历史（最新检查点之后）已注入的 `RuntimeContext`，仅对首次出现或相对上次发生变化的 `Date` / `Approval Mode` 及非空 `explicit_skills` 输出 `<runtime_context>` 块；全部未变时返回 `None`（零额外 token、历史前缀 100% Append-Only 稳定）。
   - `crates/agent-runtime` 通过本机本地时区获取真实 `YYYY-MM-DD` 传入 `CompilePromptInput.local_date`，消除 UTC 跨日导致的白昼缓存击穿；在文本与图片附件两条落盘路径中统一按需向当轮首条 `User` 消息追加 `ContentBlock::RuntimeContext`。

2. **协议无关 `PromptCachePolicy` 与三协议精准缓存策略**
   - `crates/agent-core` 新增 `PromptCacheTtl { Default, Extended }` 与 `PromptCachePolicy { Enabled { ttl }, Disabled }`（默认 `Enabled { ttl: Default }`），挂载至 `ModelRequest`、`TurnRequest` 与 `CompactionRequest`；`CompactionRequest` 同步补齐 `reasoning: Option<ReasoningConfig>`。
   - **`provider-anthropic`**：`Disabled` 时完全省略顶层 `cache_control` 与所有 `system`/`tools` 块级 `cache_control`；`Enabled { Default }` 发送 `{"type":"ephemeral"}`（官方默认 5m）；`Enabled { Extended }` 发送 `{"type":"ephemeral","ttl":"1h"}`；`static_blocks` 与 `session_blocks` 各自使用同级 TTL 断点并保留顶层自动缓存（总断点数恒 `<= 3`，严守 4 断点上限及长 TTL 不晚于短 TTL 规则）。SSE 解码在 `cache_creation_input_tokens` 缺失时兜底汇总 `cache_creation.ephemeral_5m_input_tokens` 与 `ephemeral_1h_input_tokens`。
   - **`provider-common` 共享 OpenAI 模型分流规则**：仅当连接目标为 OpenAI 官方端点（`ResolvedConnection.supports_openai_cache_params == true`，即 `Openai` 预设或主机名小写全等 `api.openai.com` 的自定义连接）且策略为 `Enabled` 时生效：
     - 免费 `24h` 模型族（裸模型名匹配 `gpt-4.1` / `gpt-4.1-*` / `gpt-5` / `gpt-5-*` / `gpt-5.1*`..`gpt-5.5*`）：自动发送 `prompt_cache_retention: "24h"`；
     - 付费长保留模型族（裸模型名匹配 `gpt-5.6*` / `gpt-6*`）：仅当 `ttl == Extended` 时发送 `prompt_cache_options: { "ttl": "12h" }`，`Default` 时省略以沿用官方默认 30m；
     - 其余模型（`gpt-4o*`、`o1*`、`o3*`、`o4*` 及未知模型）：绝不发送保留参数，避免 HTTP 400。
   - **`provider-openai-responses`**：`Enabled` 时发送 `prompt_cache_key` 并按上述规则发送保留参数；`Disabled` 时全部省略。
   - **`provider-openai-chat`**：仅当 `supports_prompt_cache_params == true` 且 `Enabled` 时透传 `prompt_cache_key` 与模型安全保留参数，第三方兼容网关零未知字段；SSE 解码在 `prompt_tokens_details.cached_tokens` 缺失时回退读取 `prompt_cache_hit_tokens`。

3. **第 2 层摘要压缩升级为 Forked Cache-Preserving Compaction + 零写费兜底**
   - `crates/context-manager` 的 `compact_context` 优先尝试 **Forked 路径**：在非 `OverflowRecovery`、按与主对话同口径（`assemble -> sanitize -> apply_micro_prune`）整理后的历史不含未水化图片且总估算落在摘要输入预算内时，直接复用主对话完全一致的 `system`、`tools`、`reasoning`、`cache_policy` 与完整历史消息前缀（绝不修改 `tools`/`tool_choice`/`thinking`），仅在末尾追加一条禁止调用工具的 `Role::User` 摘要指令，使主对话热缓存高比例命中。
   - 当不满足 Forked 准入条件，或 Forked 调用返回空文本/超窗错误时，自动降级至有界 `<transcript>` 兜底路径，并显式设置 `cache_policy: PromptCachePolicy::Disabled`，彻底消除 Anthropic 对一次性摘要文本收取 1.25x 写缓存溢价的问题。

4. **配置与 IPC 契约同步演进（零兼容残留）**
   - `crates/runtime-config`：`AppSettingsConfig` 新增 `extended_prompt_cache_ttl: bool`（默认 `false`）；`ResolvedConnection` 新增 `supports_openai_cache_params: bool`。
   - `crates/runtime-dto`：`PromptSettingsDto` 与 `UpdatePromptSettingsInput` 新增 `extended_prompt_cache_ttl: bool`；`PromptSegmentKindDto` 移除 `Dynamic`、`PromptLayerDto` 移除 `DynamicL3`、`SystemPromptBreakdownDto` 将 `dynamic_tail_tokens` 替换为 `workspace_context_tokens`；`EffectivePromptPreviewDto` 新增 `turn_context_preview: String`。
   - 工具返回图片继续保持“返回当步送原图、下一步由 `micro_prune` 折叠为文本占位”的既定策略（ADR-0030/0031）。

## 备选方案与放弃原因

1. **保留 `SystemPrompt.dynamic_tail` 但不打断点**：无法防止下游整段 `messages` 历史缓存失效，治标不治本。
2. **仅在内存送模前向最新 `User` 消息拼入 `<runtime_context>` 而不落盘**：下轮重放时上一条 `User` 消息缺失该段文本，反而直接改写历史前缀导致全缓存失效。
3. **对所有 OpenAI 模型硬编码发送 `prompt_cache_retention: "24h"`**：在 `gpt-4o`、`o3` 及 `gpt-6` 系列与第三方网关上会触发 HTTP 400 拒绝请求。
4. **Forked Compaction 时传 `tool_choice: none` 或关闭 `thinking`**：Anthropic 官方前缀规则中修改 `tool_choice` 或 `thinking` 参数均会使消息前缀缓存失效；保持完全一致并在异常输出时降级无缓存兜底更稳妥。

## 后果（好的和坏的）

- **正向后果**：常规多轮对话、切换审批模式、使用 `/skill:<id>` 与东八区白昼跨日均不再击穿历史前缀缓存；主路径上下文压缩从 0% 命中 + 1.25x 写费转为高命中热缓存读取，兜底路径彻底消除 25% 写缓存溢价；OpenAI 支持模型免费享 24h 缓存保留，同时保留 1h/12h 延长开关供长间隔工作流选用。
- **负向后果与注意点**：首次升级前已落盘的 `settings.json` 不含 `extendedPromptCacheTtl` 时会经 `#[serde(default)]` 默认回落为 `false`；`SystemPrompt` 与 `EffectivePromptPreviewDto` 的契约移除 `dynamic_tail` 需要前端预览与设置页同步适配（`T-163` 做最小类型编译对齐，`T-164` 补齐完整预览与设置开关 UI）。

## 如何机械地守住这个决策

- `crates/agent-core` 与 `crates/prompt-kit` 单测：锁死 `SystemPrompt` 仅含 `static_blocks`/`session_blocks`、`<workspace_context>` 落入 `session_blocks`、`render_turn_runtime_context_delta` 仅在首次或字段变化时产出增量且无变化返回 `None`、`compute_context_fingerprint` 不受动态上下文影响。
- `crates/provider-{anthropic,openai-responses,openai-chat}` 单测：锁死 `PromptCachePolicy::Disabled` 零 `cache_control` / 零 `prompt_cache_key`、Anthropic `5m`/`1h` TTL 编码与 4 断点预算、OpenAI 模型族分流（`24h` / `12h` / 省略）、Chat 官方端点开关隔离与 `prompt_cache_hit_tokens` 回退解析。
- `crates/context-manager/src/tests/pipeline.rs`（红区测试）：锁死 Forked 压缩复用完全一致的 `system`/`tools`/`reasoning`/历史前缀、以及超窗/含未水化图/工具异常返回时降级 `Disabled` 缓存的 `<transcript>` 兜底。
- `crates/agent-runtime` 集成测试与 `crates/runtime-dto` 契约测试 + `bun run ipc:check`：锁死 `RuntimeContext` 随 `User` 消息原子落盘且前端气泡投影不可见、真实本地日期透传与跨端 TS 契约零漂移。
