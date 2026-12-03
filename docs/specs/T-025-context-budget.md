---
status: todo
updated: 2026-12-03
task: T-025
---

# T-025 基础上下文预算插件

## 目标
新增官方底座插件 crate `crates/context-budget/` 实现 `agent_core::Context` SPI 并接入 `src-tauri` 运行时组装，在不修改持久化会话历史的前提下，按激活模型上下文窗口确定性裁剪多轮对话与工具调用交互，防止长对话超出模型输入上限或破坏三协议结构合法性。

## 范围
- **做**：
  - 新建 `crates/context-budget/`（包名 `context-budget`，由根 `Cargo.toml` `members = ["crates/*", "src-tauri"]` 自动纳入，不改动根 `Cargo.toml`）。
  - 在 `crates/context-budget/Cargo.toml` 配置 `[lints]\nworkspace = true`（满足 `crates/agent-core/tests/manifest.rs` 校验），`src/lib.rs` 顶行声明 `#![forbid(unsafe_code)]`；`[dependencies]` 仅依赖 `agent-core`、`serde`（仅用于 `ContextBudgetConfig`）与 `serde_json`；`[dev-dependencies]` 仅允许无 I/O 的 `futures-core`（用于集成测试实现 mock `ModelStream`）与 `toml`（用于清单/lints 自检），**严禁引入网络、异步运行时、数据库、文件系统、Tauri 或在线下载 tokenizer 依赖**。
  - 实现模型上下文窗口解析纯函数 `resolve_model_context_window(protocol: ProtocolKind, model: &str) -> u64`、可配置 `ContextBudgetConfig` 与预算计算函数 `compute_input_budget`、离线确定性 Token 估算器、协议不变量预处理与两级裁剪/兜底算法，并实现 `agent_core::Context`（`ContextBudgetPlugin`）。
  - 接入 `src-tauri`：
    - `src-tauri/Cargo.toml` 新增 `context-budget = { path = "../crates/context-budget" }` 依赖；
    - `src-tauri/src/runtime.rs` 为 `ChatRuntime` 增加 `context: Arc<dyn Context>` 字段（默认 `Arc::new(ContextBudgetPlugin::default())`）与 `.with_context(...)` 构造器；在 `spawn_message_run` 构造 `AgentRuntime` 时调用 `.with_context(Arc::clone(&self.context))`，并按激活 Profile 的 `(protocol, active_model)` 调用 `resolve_model_context_window` 写入 `turn_request.max_context_tokens = Some(window)`。
  - 在 `crates/context-budget/`（单测 + `AgentRuntime` 集成测试）与 `src-tauri/tests/`（三协议适配器真实编码往返测试 + `ChatRuntime` 全链路裁剪与 `Storage` 保留测试）补齐全部可机械验证测试。
- **不做**：
  - 不修改 `crates/agent-core/`（直接复用既有 `Context`、`ContextInput`、`PreparedContext` 与 `TurnRequest.max_context_tokens`）；
  - 不新增或修改 Tauri IPC 命令、`capabilities/` 权限、SQLite Schema 或前端 UI；
  - 不新建 ADR（沿用 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 第 3 节 `Context` SPI）；
  - 不实现超长会话自动摘要压缩或混合检索（留待 M3，见 [vision](../product/vision.md)）。

## 行为规格
- **模型窗口解析与优先级**：
  - 给定包含大小写差异、首尾空白、网关路径前缀（如 `anthropic/claude-sonnet-4-5`、`openrouter/anthropic/claude-3-5-sonnet`、`openai/gpt-4o`、`anthropic.claude-3-5-sonnet-20241022-v2:0`）、`@YYYYMMDD`/`:free` 标签及日期/通道后缀（`-YYYYMMDD`、`-YYYY-MM-DD`、`-latest`）的模型名，当调用 `resolve_model_context_window`，那么先规范化再按静态模型族表解析，主流模型（Claude 4/4.5/3 系 `200_000`、GPT-5 `400_000`、GPT-4.1/Gemini `1_000_000`、GPT-4o/DeepSeek V3&R1/Qwen3/2.5/GLM-4/Kimi-K2 `128_000`、o3/o4-mini `200_000`、GPT-4 `8_192`）返回对应窗口；未命中已知族或为空串的未知/自定义模型返回保守默认 `32_768`。
  - 给定 `ContextInput.max_context_tokens` 为 `Some(n)`（`n > 0`），当调用 `Context::prepare`，那么优先以 `n` 作为总上下文窗口覆盖 `ContextBudgetConfig.default_context_window`；为 `None` 时使用 `config.default_context_window`；传入 `Some(0)` 或配置 `default_context_window == 0` 时返回 `Err(CoreError::InvalidInput { .. })`。
- **小窗口感知输入预算计算**：
  - 给定总窗口 `W` 与配置 `(output_reserve_tokens, safety_margin_tokens, max_reserve_percent)`（默认 `4_096`、`1_024`、`25`），当计算可用输入预算，那么总预留扣减受 `W * max_reserve_percent / 100` 封顶且至少为输入保留 `1` token（`effective_reserve = desired.min(cap).min(W - 1)`）：大窗口（如 `200_000`）完整预留 `5_120` 得 `194_880`；小窗口（如 `Some(500)` 得 `375`、`Some(200)` 得 `150`、`Some(1)` 得 `1`）不会归零。
- **离线确定性 Token 估算**：
  - 给定纯中文、纯英文与中英混排文本，当估算 Token，那么 ASCII 字符按每 4 字符 1 token 向上取整、非 ASCII 字符按每字符 2 tokens 计算（同一长度中文估算显著高于英文，不低估中文）；全程使用 `saturating_add`/`saturating_mul`，对极大长度无溢出 panic。
  - 给定包含极短与 100 KiB 超长 Base64 数据的 `ContentBlock::Image` 与 `ToolResultContent::Image`，当估算 Token，那么两者均按固定常量 `1_600` tokens 估算，结果完全相等（严禁读取或换算 `Base64.data.len()` / `Url.url.len()`）。
  - 给定包含 `system`、`tools`（`ToolDefinition`）以及全部 6 种 `ContentBlock`（`Text`、`Image`、`ToolUse`、`ToolResult`、`Thinking`、`RedactedThinking`）的输入，当估算 Token，那么各部分均计入结构开销，其中 `Thinking` 同时计入 `text` 与可选 `opaque.payload`/`item_id`，`RedactedThinking` 计入 `opaque.payload`/`item_id`。
- **异常历史预处理与协议不变量**：
  - 给定空 `history`（`[]`），当调用 `prepare`，那么返回 `Ok(PreparedContext { system: input.system, messages: vec![] })`。
  - 给定无任何有效 `User` 消息（含非空 `Text` 或 `Image`）的历史、或首部混有前导 `Assistant`/`Tool` 消息、或历史中存在孤立 `ToolResult`（无前序配对 `ToolUse`）与残缺 `ToolUse`（缺失对应 `ToolResult`），当调用 `prepare`，那么先剥离孤立 `ToolResult` 与残缺 `ToolUse`（消息若还有合法文本则保留，变空则移除）并清理首条有效 `User` 锚点之前的全部前导碎片，绝不向模型输出孤立工具块或非 `User` 首条消息；若清理后无有效消息则返回空 `messages`。
- **两级裁剪、配对保护、UTF-8 安全截断与兜底**：
  - 给定超预算的多轮会话，当调用 `prepare`，那么 `system` 原样透传、保留剩余消息原始相对顺序、绝不修改持久化 `Storage`，并先从最旧“用户轮次（User-anchored turn）”整轮丢弃直到满足 `input_budget` 或仅剩最新轮次。
  - 给定仅剩最新轮次仍超预算且包含多步工具调用交互（覆盖单 `Assistant` 多并行 `ToolUse`、拆分为多条 `Role::Tool` 或仅含 `ToolResult` 的 `Role::User` 消息返回结果、以及同轮多步链式调用），当裁剪，那么固定保留该轮首条锚定 `User` 消息，并将每组 `Assistant[ToolUse...]` 与其配对的全部工具结果消息绑定为不可分割的原子组，从最旧原子组向新整组丢弃（同留同删），优先保住最新工具调用交互。
  - 给定丢弃旧原子组后仅剩 `[anchor_user, 最新工具交互组]` 仍超预算，当执行第 4 阶段内容级处理，那么先在 UTF-8 字符边界安全截断该最新组中超长 `ToolResultContent::Text` 并附加截断提示（含多字节中文与 Emoji 零 panic）；若截断 `ToolResult` 文本后仍超预算（如含多图或 `anchor_user` 超大），则整组丢弃该最新工具组（保持配对），对 `anchor_user` 文本按 UTF-8 字符边界安全截断且绝不将唯一 `User.Text` 截为空串；若包含最小合法单元 `[anchor_user]` + `system` + `tools` 仍超 `input_budget`，保底返回该最小合法单元以防保守估算误杀正常对话。
- **跨三协议合法性与运行时接入**：
  - 给定任意正常或异常历史经 `ContextBudgetPlugin::prepare` 处理后的非空 `PreparedContext`（搭配原始 `system` 与 `tools`），当分别交由 `provider-anthropic`、`provider-openai-chat`、`provider-openai-responses` 向本地 mock HTTP 服务发送请求时，三个协议适配器均成功编码出合法请求体（不因孤立工具块、空消息、或首条非 `user` 消息报 `InvalidInput`）。
  - 给定 `src-tauri` `ChatRuntime` 装配 `SqliteStorage` 与本地 mock provider，连续进行多轮对话超出对应模型窗口时，当调用 `send_message`，那么发往 mock provider 的请求体仅包含裁剪后窗口内消息（最早轮次已裁去），而 `get_session_detail` 与 `Storage::load_messages` 仍完整保留全部历史消息及 `ReasoningOpaque`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `crates/context-budget` 窗口规范化与查找表、小窗口预算公式、离线估算器（中英文差异、Image 与 ToolResult::Image 不读 base64 长度、6 种 ContentBlock、饱和算术）、异常历史预处理、多轮裁剪、多并行/多步工具原子组裁剪、UTF-8 多字节安全截断、极端兜底单测与清单 `[lints] workspace = true`/无禁用依赖自检通过 | `cargo test -p context-budget --lib` |
| A2 | `crates/context-budget/tests/` 验证挂载 `AgentRuntime` + `ContextBudgetPlugin` + `NoopStorage`/`MemoryStorage` 多步 ReAct 循环裁剪及 `Storage` 历史完整保留 | `cargo test -p context-budget --tests` |
| A3 | `src-tauri` 集成测试验证 `ChatRuntime` 按 `(protocol, active_model)` 解析窗口写入 `TurnRequest.max_context_tokens`、三协议 mock server 真实编码往返合法（含 `Assistant` 多并行 `ToolUse` 拆多条 `Tool` 返回经裁剪后送三协议）、以及裁剪后发往 mock provider 的消息已缩减而 `Storage` 仍保留全量历史 | `cargo test -p zach-agent --test context_budget --test chat_bridge --test ipc_contract --test layering` |
| A4 | 全工作区格式、严格 clippy（含 `manifest.rs` 全工作区 lints 守卫与 `agent-core` 依赖闭包守卫）、全量单测与机械文档/测试/slop 门禁通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
### 1. Crate 结构与公共接口（`crates/context-budget/src/`）
- `lib.rs`：`#![forbid(unsafe_code)]`，导出 `ContextBudgetPlugin`、`ContextBudgetConfig`、`resolve_model_context_window`、`compute_input_budget`、`estimate_text_tokens`、`estimate_request_tokens` 及常量。
- `window.rs`：`DEFAULT_CONTEXT_WINDOW_TOKENS = 32_768`。模型 ID 规范化管线：(1) `trim().to_ascii_lowercase()`；(2) 若含 `/`，取最后一个非空 `/` 段；(3) 剥离 `anthropic.` / `openai.` 前缀；(4) 截取首个 `@` 或 `:` 之前主干；(5) 剥离尾部 `-latest`、`-YYYY-MM-DD`、`-YYYYMMDD`。按具体到宽泛优先级匹配 Anthropic（`claude-2.0`/`claude-2`/`claude-instant*` `100_000`；`claude-*` `200_000`）、OpenAI（`gpt-4.1*` `1_000_000`；`gpt-5-chat*` `128_000`；`gpt-5*` `400_000`；`gpt-4o*`/`chatgpt-4o*`/`gpt-4-turbo*`/`gpt-4-1106*`/`gpt-4-0125*`/`gpt-4-vision*`/`gpt-oss*` `128_000`；`gpt-4-32k*` `32_768`；`gpt-4` 与 `gpt-4-0314`/`0613` `8_192`；`gpt-3.5*` `16_384`；`o1-preview*`/`o1-mini*` `128_000`；`o1*`/`o3*`/`o4-mini*`/`codex-mini*` `200_000`）与第三方常见族（`gemini-1.5/2.0/2.5*` & `qwen-long*` `1_000_000`；`qwen-max*` & `mistral-small*` & `mixtral*` `32_768`；`deepseek-*` & `qwen3/2.5/plus/turbo/qwq*` & `glm-4*` & `kimi*` & `moonshot-v1-128k*` & `minimax*`/`abab*` & `llama-3.1/3.2/3.3/4*` & `mistral-large*`/`codestral*` `128_000`；`moonshot-v1-32k*` `32_768`；`moonshot-v1-8k*` & `llama-3*` `8_192`）；未知默认 `32_768`。
- `budget.rs`：`ContextBudgetConfig { default_context_window: 32_768, output_reserve_tokens: 4_096, safety_margin_tokens: 1_024, max_reserve_percent: 25 }`（`#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]`）。`max_reserve_percent` 钳位上限 `90`；`compute_input_budget` 用纯整数饱和算术计算 `effective_reserve = (output_reserve + safety_margin).min(window * cap / 100).min(window - 1)`。
- `estimate.rs`：纯整数饱和累加。`REQUEST_OVERHEAD_TOKENS = 8`、`SYSTEM_OVERHEAD_TOKENS = 4`、`MESSAGE_OVERHEAD_TOKENS = 4`、`BLOCK_OVERHEAD_TOKENS = 2`、`TOOL_DEF_OVERHEAD_TOKENS = 16`、`TOOL_USE_OVERHEAD_TOKENS = 12`、`TOOL_RESULT_OVERHEAD_TOKENS = 8`、`THINKING_OVERHEAD_TOKENS = 4`、`OPAQUE_OVERHEAD_TOKENS = 4`、`IMAGE_TOKEN_ESTIMATE = 1_600`。`ToolDefinition` 与 `ToolUse.input` 经 `serde_json::to_string` 序列化后按文本估算（失败按空串计）。`Thinking` 与 `RedactedThinking` 均把 `opaque.payload`/`item_id` 按 ASCII 文本密度保守计入，防止同协议加密推理链过长导致超限。
- `prune.rs`：四阶段确定性流水线：(1) 参数与配置非零校验；(2) 协议不变量预处理（剥离孤立 `ToolResult`、缺失结果配对的残缺 `ToolUse`、以及首条有效 `User` 锚点前的所有前导消息；非 Tool 消息中纯空消息同步剔除）；(3) 两级裁剪：按有效 `User` 锚点划分轮次从旧整轮删除，仅剩末轮仍超限时保留 `anchor_user` 并把每组 `Assistant[ToolUse...]` + 紧随配对 `Tool` / 纯 `ToolResult` 消息群绑定为原子组，从最旧原子组向新整组删除；(4) 若 `[anchor_user, 最新组]` 仍超限，先对最新组 `ToolResult::Text` 按字符预算分配做 UTF-8 字符边界安全前缀截断（附加 `"\n...[内容已按上下文预算截断]"`，极小预算降级为 `"[已截断]"`）；仍超限则整组丢弃最新工具组退回 `[anchor_user]`，若 `anchor_user` 自身超限再对其 `Text` 安全截断且禁止变空串；最终仍超 `input_budget` 时保底返回该最小合法单元，不抛 `CoreError::Context` 阻断常规对话。
- **跨包改动限制**：`src-tauri/src/runtime.rs` 仅新增 `context` 字段、`.with_context(...)`、在 `spawn_message_run` 按 `active_profile.protocol` 与 `active_model` 注入窗口与上下文插件，不触碰 `commands.rs` 与 DTO。因不改变跨端持久化或 IPC 契约，风险为 `medium`；完成后按多代理流程调用 `reviewer` 静态审查跨模块对接与边界用例。

## 待澄清
无。
