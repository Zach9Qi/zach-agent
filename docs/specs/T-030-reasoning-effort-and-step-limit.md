---
status: draft
updated: 2026-12-03
task: T-030
---

# T-030 按模型推理强度与可配置执行步数

## 目标
用户能在输入舱为每个连接配置下的每个模型单独选择推理强度，三种协议（含经 OpenAI 兼容端点接入的 Gemini）都按所选档位发出请求；单轮执行默认不再被 16 步截断，需要时可在设置页设一个上限。契约见 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)。

## 范围
- 做：
  - `crates/agent-core`：`ReasoningEffort` 改为七值并集（`Off`→`none`、`XHigh`→`xhigh`），`ReasoningConfig` 收敛为 `{ effort }` 并删除 `budget_tokens`；新增 `ProtocolKind::supported_reasoning_efforts()`；`TurnRequest.max_steps` 改为 `Option<NonZeroU32>`，删除 `DEFAULT_MAX_STEPS` 与 `max_steps == 0` 校验；删除死变体 `CoreError::MaxStepsExceeded` 及 `src-tauri/src/dto.rs` 中的映射分支；`ContextInput` 新增 `max_output_tokens: Option<u64>`，由 `AgentRuntime` 从 `TurnRequest.max_tokens` 填入。
  - `crates/provider-anthropic`：改为 `thinking: {type: "adaptive"}` + `output_config.effort`，删除 `type: "enabled"`/`budget_tokens` 路径；新增 `default_max_tokens(effort)`（`32_000` / `64_000`），删除 `DEFAULT_MAX_TOKENS`、`AnthropicConfig.default_max_tokens` 与 `encode_request` 的同名参数；收到 `none`/`minimal`、或推理与 `temperature` 同时设置时返回 `InvalidInput`。
  - `crates/context-budget`：新增 `effective_output_tokens(window, &config)`，与 `compute_input_budget` 共用封顶算法；`ContextBudgetPlugin` 以 `input.max_output_tokens` 优先作为输出预留。
  - `crates/provider-openai-chat`、`crates/provider-openai-responses`：七值原样映射为 `reasoning_effort` / `reasoning.effort`。
  - `src-tauri`：Profile 新增 `reasoningEfforts`（按模型）与派生的 `supportedReasoningEfforts`，Anthropic 选项新增 `maxOutputTokens`，根新增 `maxSteps`；`save_provider_profile` 复制并收敛 `reasoningEfforts`，加载时丢弃无效条目、越界的 `maxSteps`/`maxOutputTokens` 重置为 `null`，不整文件回退；Anthropic 运行按 ADR-0014 决策 8 计算 `max_tokens`；新增 `set_model_reasoning_effort`、`set_max_steps` 两条命令与 capability 授权（16 → 18）；`send_message` 快照读取写入 `TurnRequest`；`ChatRuntime` 不再内置 16 步默认值。
  - 前端：`ModelSwitcher` 每个模型行加可展开的内联推理强度单选组（不用 portal `Select`）、触发按钮显示“模型名 · 档位”；Anthropic 连接配置表单加“最大输出 Token”；设置页“通用”加“单轮最大步数”行；`src/types/chat.ts`、`src/services/chat.ts`、设置搜索关键词与 IPC 金标同步。
  - 同步修订 ADR-0007（第 18 行 `ReasoningConfig`、第 67 行 `ContextInput` 字段列表、第 76～77 行 `CoreError` 列表与 `max_steps` 表述）与 ADR-0013（第 2 节 `connection.json` 结构、第 4 节命令计数、第 5 节 `ModelSwitcher`）。
  - 因行为变更而删除或改写的既有断言（`hx check tests` 净减断言须在此登记）：
    - `crates/agent-core/tests/react_loop.rs` 中 `max_steps = 0` 返回 `InvalidInput` 的断言（类型已排除 0）；
    - `crates/agent-core/tests/ir_capability.rs` 中 `CoreError::MaxStepsExceeded` 的构造与 Display 断言（变体删除）；
    - `crates/provider-anthropic/src/encode.rs` 中 `thinking: {type: "enabled", budget_tokens}` 与 `DEFAULT_MAX_TOKENS` 相关断言（改为 adaptive/effort 与档位 `max_tokens` 断言）；
    - `crates/provider-openai-chat`、`crates/provider-openai-responses` 测试夹具中的 `budget_tokens` 字段（字段删除，断言不减）；
    - `src-tauri` 中依赖默认 16 步的测试改为显式 `max_steps`。
- 不做：
  - 不维护按模型名的档位支持表，不在 UI 按模型隐藏或降级档位（ADR-0014 决策 2、3）。
  - 不新增原生 Gemini 协议适配器（`thinking_level` / `thinking_budget`）。
  - 不在设置页的模型列表里重复提供推理强度入口。
  - 不做按会话保存推理强度，不改 SQLite Schema v3。
  - 不做 Anthropic 按消息切换 effort（per-message `output_config`）。

## 行为规格
- **IR**
  - 给定 `ReasoningEffort` 七个值，当用 serde 序列化，那么依次得到 `"none"`、`"minimal"`、`"low"`、`"medium"`、`"high"`、`"xhigh"`、`"max"`，并能反序列化回原值。
  - 给定三种 `ProtocolKind`，当调用 `supported_reasoning_efforts()`，那么 Anthropic 返回 `[Low, Medium, High, XHigh, Max]`，两种 OpenAI 协议返回 `[Off, Minimal, Low, Medium, High, XHigh, Max]`。
  - 给定 `TurnRequest::new(..)`，那么 `max_steps` 为 `None`。
- **步数**
  - 给定 `max_steps` 为 `None` 且 mock provider 连续 20 步返回 `ToolUse`、第 21 步返回 `EndTurn`，当运行 `run_turn`，那么返回 `Ok(RunOutcome::Completed)` 且 `steps_completed == 21`。
  - 给定 `max_steps` 为 `None` 且 mock provider 一直返回 `ToolUse`，当第 5 步后触发取消，那么以 `RunOutcome::Cancelled` 收口，不出现 `MaxStepsExceeded`。
  - 给定 `max_steps = Some(3)` 且模型一直返回 `ToolUse`，那么第 3 步后以 `MaxStepsExceeded` 收口（保持 T-009 既有行为）。
- **适配器编码**
  - 给定 Anthropic 请求 `reasoning = Some(effort)`（五个可选档位各一条），当编码，那么请求体含 `"thinking": {"type": "adaptive"}` 与 `"output_config": {"effort": "<档位>"}`；`max_tokens` 在 `low`/`medium`/`high` 为 `32000`，在 `xhigh`/`max` 为 `64000`；显式 `max_tokens = Some(1024)` 时为 `1024`。
  - 给定 Anthropic 请求 `reasoning = None`，那么请求体不含 `thinking` 与 `output_config`，`max_tokens` 为 `32000`。
  - 给定 Anthropic 请求 `reasoning` 为 `none` 或 `minimal`，那么编码返回 `CoreError::InvalidInput`，不发请求。
  - 给定 Anthropic 请求 `reasoning = Some(High)` 且 `temperature = Some(0.25)`，那么编码返回 `CoreError::InvalidInput`；`reasoning = None` 时 `temperature` 照常发送。
  - 给定 Chat Completions 请求 `reasoning = Some(effort)`（七值各一条），那么请求体 `reasoning_effort` 为同名字符串；`None` 时不含该键。
  - 给定 Responses 请求 `reasoning = Some(effort)`（七值各一条），那么请求体 `reasoning == {"effort": "<档位>", "summary": "auto"}`；`None` 时不含 `reasoning`。
- **上游拒绝**
  - 给定上游对所选档位返回 400，当运行，那么前端收到 `run_finished(failed)`，错误为脱敏后的 `PROVIDER_ERROR`，消息保留上游说明，不自动换档重试。
- **持久化与 IPC**
  - 给定没有 `reasoningEfforts` / `maxSteps` 字段的旧 `connection.json`，当加载，那么每个 Profile 的 `reasoningEfforts` 为空表，`maxSteps` 为 `null`。
  - 给定 Profile `p1`（Anthropic）可用模型含 `m1`，当 `set_model_reasoning_effort({ profileId: "p1", model: "m1", effort: "xhigh" })`，那么 `connection.json` 原子写入 `p1.reasoningEfforts.m1 = "xhigh"`，返回的 `RuntimeStatusDto` 中该 Profile 同步更新；传 `effort: null` 删除该条目。
  - 给定同一 Profile 的模型 `m1`、`m2`，当分别设为 `high`、`low`，那么两者互不影响；切换激活模型后 `send_message` 使用新模型自己的档位。
  - 给定 Profile 不存在、模型不在该 Profile 可用列表、或对 Anthropic Profile 传 `none`/`minimal`，当调用 `set_model_reasoning_effort`，那么返回 `INVALID_INPUT` 且文件不变。
  - 给定 `m1 = high`、`m2 = low`，当只改名保存 Profile，那么 `reasoningEfforts` 不变。
  - 给定 `m1` 已设档位，当保存的 Profile 模型列表（含经 `sync_provider_models` 获得后保存的列表）不再包含 `m1`，那么保存成功且 `m1` 条目被删除；只调用 `sync_provider_models` 不写盘。
  - 给定 OpenAI Chat Profile 的 `m1 = none`，当把该 Profile 改为 `anthropic_messages` 保存且保留 `m1`，那么保存成功且 `m1` 条目被删除。
  - 给定 `connection.json` 含不可用模型或协议不支持的档位条目，当加载，那么其他配置原样读入、无效条目被丢弃，不回退到默认配置。
  - 给定 Anthropic Profile 的 `maxOutputTokens` 为 `0` 或 `1_000_001`，当保存，那么返回 `INVALID_INPUT`；`null`、`1`、`8192` 均成功。
  - 给定 `connection.json` 中 `maxSteps: 5000` 或某 Anthropic Profile `maxOutputTokens: 0`，当加载，那么该值读为 `null`，其他 Profile 与设置原样保留，不回退到默认配置。
  - 给定 `set_max_steps({ maxSteps: 0 })` 或 `1001`，那么返回 `INVALID_INPUT` 且文件不变；`1`、`1000`、`null` 均成功。
  - 给定激活 `(p1, m1)` 且 `m1` 档位为 `high`、`maxSteps = 5`，当 `send_message`，那么 `TurnRequest.reasoning == Some({ effort: High })` 且 `max_steps == Some(5)`；无档位条目且 `maxSteps = null` 时分别为 `None`、`None`。
  - 给定 Anthropic Profile、模型窗口 200000、未填 `maxOutputTokens`，当 `send_message`，那么档位 `high` 时 `TurnRequest.max_tokens == Some(32000)`，`xhigh` 时为 `Some(48976)`（25% 封顶减安全余量）；填 `maxOutputTokens = 8192` 时任何档位都为 `Some(8192)`；三种情况下注入的 `Context` 收到的 `ContextInput.max_output_tokens` 都等于 mock server 收到的请求体 `max_tokens`，且 `output_config.effort` 仍按所选档位发送。
  - 给定 `ContextInput.max_output_tokens = Some(48976)`、窗口 200000 与超长历史，当 `ContextBudgetPlugin::prepare`，那么裁剪后输入估算 ≤ `200000 − 48976 − 1024`；为 `None` 时按 `config.output_reserve_tokens` 预留（T-025 既有行为）。
  - 给定运行中调用 `set_model_reasoning_effort` 或 `set_max_steps`，那么当前运行沿用发送时的快照，下一次 `send_message` 才生效。
- **前端**
  - 给定输入舱打开 `ModelSwitcher`，那么每个模型行显示该模型当前档位；推理强度选项为“默认”加该 Profile 的 `supportedReasoningEfforts`（Anthropic 不出现“关闭”“最低”）。
  - 给定用真实指针序列（`userEvent`，含 pointerdown）展开某模型行并点选档位，那么调用 `set_model_reasoning_effort`，浮层保持打开，该行与触发按钮更新为“模型名 · 档位”；失败时回退选中态并提示错误；只改档位不会切换激活模型。
  - 给定档位单选组展开时按 Escape，那么关闭整个浮层且不触发停止生成（沿用 ModelSwitcher 现有捕获阶段处理）。
  - 给定 Anthropic 连接配置表单，那么有“最大输出 Token”可选输入，留空保存为 `null`。
  - 给定设置页“通用”，当打开“单轮最大步数”的“不限”开关，那么调用 `set_max_steps(null)` 且数值输入禁用；关闭开关并输入 `1..=1000` 的整数后保存，越界或非整数时就地提示且不调用命令。
  - 给定设置搜索输入“步数”，那么命中“单轮最大步数”行。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | agent-core 七值序列化、协议可选档位表、`max_steps` 不设上限/设上限/取消三条路径通过 | `cargo test -p agent-core` |
| A2 | 三个适配器逐档编码、Anthropic 非法档位与温度冲突断言通过；`crates/provider-anthropic/src` 无 `budget_tokens`；`context-budget` `effective_output_tokens` 单测通过 | `cargo test -p provider-anthropic -p provider-openai-chat -p provider-openai-responses -p context-budget` |
| A3 | `connection.json` 新字段缺省读入、按模型存取/保存复制/改协议与移除模型收敛、加载不回退、`maxOutputTokens` 校验、两条新命令、`send_message` 快照与 `max_tokens` 窗口不变式、18 项 ACL 正负向测试通过 | `cargo test -p zach-agent` |
| A4 | 全工作区格式与 clippy 零警告 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings` |
| A5 | 前端 `ModelSwitcher` 按模型档位（真实指针序列）、Anthropic 最大输出 Token、设置页步数行、IPC 金标与搜索关键词测试通过 | `bun run lint && bun run typecheck && bun run test` |
| A6 | 内置浏览器亮/暗双模式截图：`ModelSwitcher` 浮层档位选择与设置页步数行，逐条核对 `docs/design/anti-patterns.md` 第 2 节；`design-guard` 零未豁免报错 | `bun run test:e2e`（截图路径写入 PR） |
| A7 | 文档门禁 | `python harness/bin/hx.py check docs` |

## 设计要点
- 契约全部在 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)；风险 `high`（改 IR、IPC 契约与持久化配置），合并前需 `reviewer` 审查。
- 循环实现：`max_steps` 为 `None` 时上界取 `u32::MAX`，`for step_index in 0..limit`，Trace ID `{run_id}:step:{step_index}` 不变。
- `ReasoningEffortDto` 在 `src-tauri/src/dto.rs` 定义并与 IR 互转；`supportedReasoningEfforts` 由 `ProtocolKind::supported_reasoning_efforts()` 在组装 `ProviderProfileDto` 时派生，不落盘。
- `reasoningEfforts` 用 `BTreeMap<String, ReasoningEffortDto>`，保证 `connection.json` 键序稳定、diff 可读。收敛逻辑与 ADR-0013 激活态收敛放在同一函数，保存与加载共用；加载路径只丢条目，不进 `validate_connection_store_config` 的失败分支。
- 输出预留经 `ContextInput.max_output_tokens` 传给上下文插件，`ChatRuntime` 继续共享注入的 `Arc<dyn Context>`，不按运行构造插件；`src-tauri/tests/context_budget.rs` 的 `RecordingContext` 扩展记录该字段。
- `ModelSwitcher` 档位单选组内联渲染，不用 T-028 基于 portal 的 `Select`（其浮层挂在 `document.body`，会被 `ModelSwitcher` 的外部点击判定当成外部点击）；步数行复用 `SettingsRow`。
- 历史投影中 `max_steps_exceeded` 的推断逻辑（ADR-0011）不变。

## 待澄清
无。人类 2026-12-03 已确认：按模型设置推理强度；OpenAI/Gemini 由代理调研后决定（结论见 ADR-0014 背景与决策 2）；Anthropic 按 `output_config.effort` 方案；步数默认不设上限、在设置页配置。Anthropic 连接配置增加可选“最大输出 Token”（人类在审查后选定）。步数上限取值范围 `1..=1000`、`maxOutputTokens` 范围 `1..=1_000_000` 与默认 `max_tokens` 32000/64000 由代理按 ADR-0014 取定，实测发现问题再修订。
