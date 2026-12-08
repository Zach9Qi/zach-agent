---
status: accepted
updated: 2026-12-08
---

# ADR-0014 按模型推理强度与默认不设上限的执行步数契约

> 部分取代（[ADR-0021](0021-config-file-split-and-provider-presets.md) 与 2026-12-08 全局思考修订）：决策 7 的 `maxSteps` 与决策 6 的推理强度均改存 `app_config_dir/settings.json`（`AppSettingsConfig { maxSteps, reasoningEffort }`）；推理强度由按模型 `providers.json` 表与 `set_model_reasoning_effort` 改为全局单一档位与 `set_reasoning_effort`，可选档位收口为三协议通用五档（`UNIVERSAL_REASONING_EFFORTS`：`low` / `medium` / `high` / `xhigh` / `max`，由 `RuntimeStatusDto.reasoningEffort` 与 `RuntimeStatusDto.supportedReasoningEfforts` 下发，`null` 表示关闭思考不发送推理参数），前端由 `ModelSwitcher` 全局“思考”开关与五档分段控件统一控制；决策 8 的 `maxOutputTokens` 上提为 `providers.json` 中 Profile 顶层字段。下文保留原始背景与编码器/上下文预算决策细节。

## 背景

[ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md) 冻结的 `ReasoningConfig { effort: Option<ReasoningEffort>, budget_tokens: Option<u32> }` 与三档 `ReasoningEffort { Low, Medium, High }` 已和上游协议脱节。2026-12-03 对照官方文档核对的结论：

- **Anthropic Messages**：用 `output_config.effort` 控制推理深度，取值 `low` / `medium` / `high` / `xhigh` / `max`。不传时用模型默认值（Opus 5.5、Haiku 5.5 为 `medium`，其余为 `high`），并非所有模型都支持全部五档（如 Opus 4.6、Sonnet 4.6 有 `max` 无 `xhigh`）。`thinking: {type: "enabled", budget_tokens}` 已废弃，4.7 及以后的模型收到会返回 400；Opus 5.5 不能关闭思考。来源：[Effort](https://platform.claude.com/docs/en/build-with-claude/effort)、[Extended thinking](https://platform.claude.com/docs/en/build-with-claude/extended-thinking)。
- **OpenAI**（Chat Completions `reasoning_effort`、Responses `reasoning.effort`）：取值随模型而定，全集为 `none` / `minimal` / `low` / `medium` / `high` / `xhigh` / `max`。部分模型拒绝 `none`（返回 400）或不支持 `minimal`；无状态模式下推理项默认带 `encrypted_content`，`include: ["reasoning.encrypted_content"]` 仍被接受但已非必需。来源：[Reasoning models](https://developers.openai.com/api/docs/guides/reasoning)。
- **Gemini**：本项目没有原生 Gemini 协议，Gemini 通过其 OpenAI 兼容端点按 Chat Completions 协议接入。兼容层把 `reasoning_effort` 映射到 Gemini 3 的 `thinking_level` 或 Gemini 2.5 的 `thinking_budget`，可用值是 `none` / `minimal` / `low` / `medium` / `high` 的子集，随模型而定（如 Gemini 3.1 Pro 把 `minimal` 当作 `low`，有 Gemini 3 Flash 拒绝 `minimal` 的报告）；Gemini 2.5 Pro 与 Gemini 3 系列不能关闭思考。不传时用模型默认值。来源：[OpenAI compatibility](https://ai.google.dev/gemini-api/docs/openai)、[Gemini 3 Developer Guide](https://ai.google.dev/gemini-api/docs/gemini-3)。
- `crates/provider-anthropic/src/encode.rs` 仍按 `budget_tokens` 编码 `thinking: {type: "enabled"}`。目前运行时从未填 `reasoning`，所以没有触发；一旦接上，新模型会直接 400。
- 内核 `DEFAULT_MAX_STEPS = 16` 写死，桌面端没有配置入口；连续读写文件、执行命令的任务常超过 16 步后以 `MaxStepsExceeded` 结束。

人类决定（2026-12-03）：推理强度按“连接配置 × 模型”单独设置，在输入舱选模型时可为该模型选择档位；Anthropic 采用 `output_config.effort` 方案；步数默认不设上限，在设置页单独配置。

本决策演进 ADR-0007 的 `ReasoningConfig`、`TurnRequest.max_steps` 与 `ContextInput`（新增 `max_output_tokens`），演进 [ADR-0013](0013-multi-profile-providers-and-persistent-policy.md) 的 `connection.json`、`ProviderProfileDto`、`RuntimeStatusDto` 与 IPC 命令清单。演进 [ADR-0013](0013-multi-profile-providers-and-persistent-policy.md) 时同步修订其第 2 节 `connection.json` 结构、第 4 节命令计数与第 5 节 `ModelSwitcher` 描述。不改 SQLite Schema v3。

## 决策

1. **IR 推理强度取值并集**：`ReasoningEffort` 改为 `Off` / `Minimal` / `Low` / `Medium` / `High` / `XHigh` / `Max` 七个值，线上序列化名依次为 `none` / `minimal` / `low` / `medium` / `high` / `xhigh` / `max`（`Off` 显式 `rename = "none"`，避免与 `Option::None` 混淆；`XHigh` 显式 `rename = "xhigh"`，避免 `snake_case` 生成 `x_high`）。`ReasoningConfig` 收敛为 `{ effort: ReasoningEffort }`，删除 `budget_tokens`。`reasoning` 为 `None` 表示“模型默认”，适配器不发送任何推理参数。
2. **按协议的可选档位**：可选档位由协议决定，不维护按模型名的支持表。

   | 协议 | 可选档位（“默认”之外） |
   |---|---|
   | `anthropic_messages` | `low` / `medium` / `high` / `xhigh` / `max` |
   | `openai_responses` | `none` / `minimal` / `low` / `medium` / `high` / `xhigh` / `max` |
   | `openai_chat_completions`（含 Gemini 等兼容网关） | `none` / `minimal` / `low` / `medium` / `high` / `xhigh` / `max` |

   单一真相源为 `agent-core` 的纯函数 `ProtocolKind::supported_reasoning_efforts()`；`src-tauri` 保存校验与前端选项都由它派生（前端经 `RuntimeStatusDto` 下发，不在 TS 里另抄一份）。
3. **不悄悄降档**：适配器把档位原样映射为线上同名字符串，不按模型裁剪或降级。具体模型不支持某档时由上游返回 4xx，按现有 `PROVIDER_ERROR` 路径脱敏后原样展示给用户。适配器收到本协议不支持的档位（只可能来自绕过保存校验的调用）时返回 `CoreError::InvalidInput`，不发请求。
4. **Anthropic 编码**：`reasoning` 为 `Some` 时发送 `thinking: {type: "adaptive"}` 与 `output_config: {effort}`；为 `None` 时两个字段都不发送。删除 `type: "enabled"` 与 `budget_tokens` 编码路径。`reasoning` 为 `Some` 且 `temperature` 为 `Some` 时返回 `CoreError::InvalidInput`，不发请求（思考与自定义温度不兼容；桌面端从不设 `temperature`）。
   - `provider-anthropic` 新增纯函数 `default_max_tokens(effort: Option<ReasoningEffort>) -> u32`：未设置与 `low` / `medium` / `high` 为 `32_000`，`xhigh` / `max` 为 `64_000`（官方建议 `xhigh`/`max` 从 64k 起步；思考与回复共用该上限）。
   - 编码器取 `request.max_tokens.unwrap_or(default_max_tokens(effort))`。删除 `DEFAULT_MAX_TOKENS`、`AnthropicConfig.default_max_tokens` 字段与 `encode_request` 的 `default_max_tokens` 参数，档位表是唯一来源。
5. **OpenAI 编码**：Chat Completions 发送 `reasoning_effort: "<档位>"`；Responses 发送 `reasoning: {effort: "<档位>", summary: "auto"}`。`None` 时均不发送。Responses 的 `include: ["reasoning.encrypted_content"]` 行为不变。
6. **按模型持久化**：`connection.json` 的每个 Profile 新增 `reasoningEfforts: { [model: string]: ReasoningEffortDto }`，缺省为空表；某模型没有条目即“默认”。`ProviderProfileDto` 增加同名字段与 `supportedReasoningEfforts: ReasoningEffortDto[]`。条目有效的条件是：键属于该 Profile 的可用模型（`syncedModels ∪ customModels`），且档位属于该 Profile 协议的可选档位。
   - **只由 `set_model_reasoning_effort` 写入**：`SaveProviderProfileInput` 不携带 `reasoningEfforts`。`save_provider_profile`（包括保存经 `sync_provider_models` 拿到的模型列表）从已存的同 ID Profile 复制原表，再删掉无效条目：模型不再可用，或改了协议后档位不在新协议可选档位内。保存从不因推理强度条目失败。`sync_provider_models` 只返回列表、不写盘（ADR-0013 第 2 节不变）。
   - **加载不失败**：读取 `connection.json` 时只按 serde 校验档位字符串；无效条目在内存里删掉，下次写盘时落定，不触发 `validate_connection_store_config` 的整文件回退。越界的 `maxSteps`（决策 7）与 `maxOutputTokens`（决策 8）同样在加载时重置为 `null`、其余配置保留；取值范围只在写入路径（`set_max_steps`、`save_provider_profile`）校验并返回 `INVALID_INPUT`。
   - 删除 Profile 时条目一并删除。
7. **步数默认不设上限**：`TurnRequest.max_steps` 改为 `Option<NonZeroU32>`，`None` 表示不设上限，删除 `DEFAULT_MAX_STEPS`；`TurnRequest::new` 默认 `None`；`max_steps == 0` 由类型排除，删除对应运行期校验。不设上限时循环以 `u32::MAX` 作为步序号的物理边界，届时按 `MaxStepsExceeded` 收口。`RunOutcome::MaxStepsExceeded` 保留。`CoreError::MaxStepsExceeded { max_steps }` 是从未被运行时构造的死变体，与 `src-tauri/src/dto.rs` 中的映射分支一并删除。用户靠停止按钮与 `cancel_run` 终止失控循环；上下文由 `context-budget` 裁剪。`connection.json` 根结构新增 `maxSteps: number | null`（`null` 不设上限，非空时取值 `1..=1000`），缺省 `null`；`RuntimeStatusDto` 增加同名字段。
8. **Anthropic 输出上限与上下文预算联动**：
   - `AnthropicProfileOptionsDto` 新增可选 `maxOutputTokens: number | null`（取值 `1..=1_000_000`，缺省 `null`），人类 2026-12-03 选定，供输出上限较小的旧模型与第三方兼容网关手动压低。[ADR-0021](0021-config-file-split-and-provider-presets.md) 将该字段上提为 Profile 顶层 `maxOutputTokens`（仅解析后协议为 `anthropic_messages` 时可非空），取值范围与加载规则不变。
   - `send_message` 对 Anthropic Profile 先算期望输出 `desired = maxOutputTokens ?? default_max_tokens(effort)`，再按 `context-budget` 的预留规则得到实际可用输出 `output = min(desired, window × 25% − safety_margin, …)`（`context-budget` 新增纯函数 `effective_output_tokens(window, &config) -> u64`，与 `compute_input_budget` 共用同一封顶算法，结果至少为 1），写入 `TurnRequest.max_tokens = Some(output)`。
   - 输出预留经 SPI 传递，只有一个来源：`agent-core` 的 `ContextInput` 新增 `max_output_tokens: Option<u64>`，由 `AgentRuntime` 从 `TurnRequest.max_tokens` 填入（与 `max_context_tokens` 并列）；`ContextBudgetPlugin` 以 `input.max_output_tokens.unwrap_or(config.output_reserve_tokens)` 作为输出预留。`ChatRuntime` 继续共享同一个注入的 `Context`，不按运行构造插件，也就没有注入与按运行构造谁优先的问题。
   - 不变式：`输入预算 + max_tokens + safety_margin ≤ 模型窗口`。例：200k 窗口下 `high` 发送 `32000`，`xhigh` 受 25% 封顶发送 `48976`（`50000 − 1024`）。这是按窗口收紧输出，不是换档：`output_config.effort` 照原值发送。
   - OpenAI 两协议不发 `max_tokens`，预留沿用 `context-budget` 默认值，不在本任务范围。
9. **IPC**：新增 2 个命令，命令清单由 16 项增至 18 项，`capabilities/default.json` 同步授权：
   - `set_model_reasoning_effort({ input: { profileId, model, effort: ReasoningEffortDto | null } }) -> RuntimeStatusDto`：Profile 不存在、模型不在该 Profile 可用列表、档位不在该协议可选档位内时返回 `INVALID_INPUT` 且文件不变；`null` 删除条目。
   - `set_max_steps({ input: { maxSteps: number | null } }) -> RuntimeStatusDto`：越界返回 `INVALID_INPUT` 且文件不变。
   `send_message` 在既有单次快照里按激活的 `(profileId, model)` 读取推理强度、读取 `maxSteps`，写入 `TurnRequest`；同一次运行内修改设置不影响正在进行的运行。
10. **前端**：输入舱 `ModelSwitcher` 浮层的每个模型行有展开按钮，展开后在该行下方内联显示单选组（`role="radiogroup"`，“默认”加该协议可选档位）。单选组渲染在 `ModelSwitcher` 自身 DOM 内，不用 T-028 基于 portal 的 `Select`，避免浮层的外部点击判定把选项点击当成外部点击而关闭浮层。只改档位不切换激活模型，选择后浮层保持打开。触发按钮显示“模型名 · 档位”（“默认”时只显示模型名）。Anthropic 连接配置表单增加“最大输出 Token”可选输入。设置页“通用”分组增加“单轮最大步数”行（“不限”开关加数值输入）。档位中文标签：`none` 关闭、`minimal` 最低、`low` 低、`medium` 中、`high` 高、`xhigh` 极高、`max` 最高。

## 备选方案与放弃原因

- **保留 `budget_tokens` 作为旧模型兜底**：仅 Opus 4.5、Haiku 4.5 等旧模型需要，且 Opus 4.5 已进入弃用流程；按“发布前不做兼容”直接删除。
- **按模型名维护档位支持表并在 UI 隐藏不支持的档位**：模型列表来自 `/v1/models` 同步或自定义，网关与 Gemini 兼容层的模型名不可枚举，支持情况随版本变化，表格会持续过期；交给上游报错更诚实。
- **新增原生 Gemini 协议适配器**（`thinking_level` / `thinking_budget`）：工作量是一个完整适配 crate，超出本任务；兼容端点的 `reasoning_effort` 已覆盖档位控制。
- **全局一个推理强度**：人类要求按模型分别设置。
- **按会话保存推理强度（写入 SQLite）**：需要升 Schema，且激活模型本身是全局设置，两者分开保存会让“当前会话用的是什么”更难解释。
- **`max_steps` 用 `0` 表示不限**：魔法值；`Option<NonZeroU32>` 让非法值不可表示。
- **步数上限放进 `policy.json` 或新文件**：`policy.json` 是安全策略；新文件需要新的原子写与读取路径。`connection.json` 已承载 `activeModel` 这类运行偏好，复用其原子写与 `RuntimeStatusDto` 通道。

## 后果（好的和坏的）

- 好：推理强度在三协议上有统一 IR 语义，Gemini 经兼容端点同样可调；Anthropic 新模型不再因废弃字段 400；长任务不再被 16 步截断。
- 好：可选档位只有一个真相源，前后端不会各抄一份。
- 坏：具体模型不支持所选档位时，要等请求发出后才报错。
- 坏：不设上限时，模型陷入工具循环会持续消耗 Token，直到用户点停止。
- 坏：Anthropic 默认 `max_tokens` 从 4096 提高到 32000/64000，输出上限低于该值的旧模型或网关会返回 400；用户需在连接配置里填“最大输出 Token”。
- 坏：Anthropic 每次运行的输入预算随输出上限变化，`xhigh`/`max` 下长对话更早触发裁剪。
- 中性：`connection.json` 新字段带 `#[serde(default)]`，旧文件缺字段时读为空表 / `null`；这是字段缺省语义，不是兼容层。

## 如何机械地守住这个决策

- `crates/agent-core` 单测：`ReasoningEffort` 七个值序列化为 `none`/`minimal`/`low`/`medium`/`high`/`xhigh`/`max` 并可往返；`supported_reasoning_efforts()` 三协议返回值与决策 2 的表逐项相等；`TurnRequest::new` 的 `max_steps` 为 `None`；`None` 时 mock provider 连续 `ToolUse` 超过 16 步仍继续、取消后以 `Cancelled` 收口。
- 三个适配器编码单测逐档断言请求体，Anthropic 测试经与 `lib.rs` 调用一致的 `encode_request(&request)` 签名；Anthropic 收到 `none`/`minimal`、或 `reasoning` 与 `temperature` 同时设置时返回 `InvalidInput`；结构测试断言 `crates/provider-anthropic/src` 不再出现 `budget_tokens`。
- `crates/context-budget` 单测：`ContextInput.max_output_tokens = Some(48976)`、窗口 200000 时，裁剪后输入估算不超过 `200000 − 48976 − 1024`；为 `None` 时沿用 `config.output_reserve_tokens`。
- `src-tauri/tests/context_budget.rs`：`RecordingContext` 记录 `input.max_output_tokens`，断言 Anthropic `xhigh`（200k 窗口）与填了 `maxOutputTokens` 两种情况下它等于 mock server 收到的请求体 `max_tokens`。
- `src-tauri/tests/ipc_contract.rs` 金标：`ProviderProfileDto`/`RuntimeStatusDto` 新字段、两个新命令的入参与 `INVALID_INPUT` 分支；保存 Profile 只改名时 `reasoningEfforts` 不变、移除模型或改协议后无效条目被删且保存成功；含无效条目的 `connection.json` 加载后不回退默认配置；18 项命令的 ACL 正/负向测试。
- `src/test/ipc-golden-contract.test.ts` 同步金标；前端档位选项只从 `supportedReasoningEfforts` 渲染（组件测试断言 Anthropic 配置下不出现“关闭”“最低”）；`ModelSwitcher` 组件测试用 `userEvent`（含 pointerdown）选择档位，断言命令被调用且浮层保持打开。
