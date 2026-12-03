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
  - `crates/agent-core`：`ReasoningEffort` 改为七值并集（`Off`→`none`、`XHigh`→`xhigh`），`ReasoningConfig` 收敛为 `{ effort }` 并删除 `budget_tokens`；新增 `ProtocolKind::supported_reasoning_efforts()`；`TurnRequest.max_steps` 改为 `Option<NonZeroU32>`，删除 `DEFAULT_MAX_STEPS` 与 `max_steps == 0` 校验。
  - `crates/provider-anthropic`：改为 `thinking: {type: "adaptive"}` + `output_config.effort`，删除 `type: "enabled"`/`budget_tokens` 路径；默认 `max_tokens` 按档位取 `32_000` / `64_000`，替换 `DEFAULT_MAX_TOKENS = 4096`；收到 `none`/`minimal` 返回 `InvalidInput`。
  - `crates/provider-openai-chat`、`crates/provider-openai-responses`：七值原样映射为 `reasoning_effort` / `reasoning.effort`。
  - `src-tauri`：Profile 新增 `reasoningEfforts`（按模型）与派生的 `supportedReasoningEfforts`，根新增 `maxSteps`；可用模型变化时收敛 `reasoningEfforts`；新增 `set_model_reasoning_effort`、`set_max_steps` 两条命令与 capability 授权（16 → 18）；`send_message` 快照读取写入 `TurnRequest`；`ChatRuntime` 不再内置 16 步默认值。
  - 前端：`ModelSwitcher` 每个模型行加推理强度选择、触发按钮显示“模型名 · 档位”；设置页“通用”加“单轮最大步数”行；`src/types/chat.ts`、`src/services/chat.ts`、设置搜索关键词与 IPC 金标同步。
  - 同步修订 ADR-0007（`ReasoningConfig`、`max_steps` 表述）与 ADR-0013（命令清单计数、`connection.json` 结构）。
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
  - 给定 Chat Completions 请求 `reasoning = Some(effort)`（七值各一条），那么请求体 `reasoning_effort` 为同名字符串；`None` 时不含该键。
  - 给定 Responses 请求 `reasoning = Some(effort)`（七值各一条），那么请求体 `reasoning == {"effort": "<档位>", "summary": "auto"}`；`None` 时不含 `reasoning`。
- **上游拒绝**
  - 给定上游对所选档位返回 400，当运行，那么前端收到 `run_finished(failed)`，错误为脱敏后的 `PROVIDER_ERROR`，消息保留上游说明，不自动换档重试。
- **持久化与 IPC**
  - 给定没有 `reasoningEfforts` / `maxSteps` 字段的旧 `connection.json`，当加载，那么每个 Profile 的 `reasoningEfforts` 为空表，`maxSteps` 为 `null`。
  - 给定 Profile `p1`（Anthropic）可用模型含 `m1`，当 `set_model_reasoning_effort({ profileId: "p1", model: "m1", effort: "xhigh" })`，那么 `connection.json` 原子写入 `p1.reasoningEfforts.m1 = "xhigh"`，返回的 `RuntimeStatusDto` 中该 Profile 同步更新；传 `effort: null` 删除该条目。
  - 给定同一 Profile 的模型 `m1`、`m2`，当分别设为 `high`、`low`，那么两者互不影响；切换激活模型后 `send_message` 使用新模型自己的档位。
  - 给定 Profile 不存在、模型不在该 Profile 可用列表、或对 Anthropic Profile 传 `none`/`minimal`，当调用 `set_model_reasoning_effort`，那么返回 `INVALID_INPUT` 且文件不变。
  - 给定 `m1` 已设档位，当保存 Profile 或同步模型后 `m1` 不再可用，那么 `reasoningEfforts` 中的 `m1` 被删除。
  - 给定 `set_max_steps({ maxSteps: 0 })` 或 `1001`，那么返回 `INVALID_INPUT` 且文件不变；`1`、`1000`、`null` 均成功。
  - 给定激活 `(p1, m1)` 且 `m1` 档位为 `high`、`maxSteps = 5`，当 `send_message`，那么 `TurnRequest.reasoning == Some({ effort: High })` 且 `max_steps == Some(5)`；无档位条目且 `maxSteps = null` 时分别为 `None`、`None`。
  - 给定运行中调用 `set_model_reasoning_effort` 或 `set_max_steps`，那么当前运行沿用发送时的快照，下一次 `send_message` 才生效。
- **前端**
  - 给定输入舱打开 `ModelSwitcher`，那么每个模型行显示该模型当前档位；推理强度选项为“默认”加该 Profile 的 `supportedReasoningEfforts`（Anthropic 不出现“关闭”“最低”）。
  - 给定为某模型选择档位，那么调用 `set_model_reasoning_effort`，成功后浮层与触发按钮更新为“模型名 · 档位”；失败时回退选中态并提示错误；只改档位不会切换激活模型。
  - 给定设置页“通用”，当打开“单轮最大步数”的“不限”开关，那么调用 `set_max_steps(null)` 且数值输入禁用；关闭开关并输入 `1..=1000` 的整数后保存，越界或非整数时就地提示且不调用命令。
  - 给定设置搜索输入“步数”，那么命中“单轮最大步数”行。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | agent-core 七值序列化、协议可选档位表、`max_steps` 不设上限/设上限/取消三条路径通过 | `cargo test -p agent-core` |
| A2 | 三个适配器逐档编码与 Anthropic 非法档位断言通过；`crates/provider-anthropic/src` 无 `budget_tokens` | `cargo test -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A3 | `connection.json` 新字段缺省读入、按模型存取与收敛、两条新命令与校验分支、`send_message` 快照、18 项 ACL 正负向测试通过 | `cargo test -p zach-agent` |
| A4 | 全工作区格式与 clippy 零警告 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings` |
| A5 | 前端 `ModelSwitcher` 按模型档位、设置页步数行、IPC 金标与搜索关键词测试通过 | `bun run lint && bun run typecheck && bun run test` |
| A6 | 内置浏览器亮/暗双模式截图：`ModelSwitcher` 浮层档位选择与设置页步数行，逐条核对 `docs/design/anti-patterns.md` 第 2 节；`design-guard` 零未豁免报错 | `bun run test:e2e`（截图路径写入 PR） |
| A7 | 文档门禁 | `python harness/bin/hx.py check docs` |

## 设计要点
- 契约全部在 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)；风险 `high`（改 IR、IPC 契约与持久化配置），合并前需 `reviewer` 审查。
- 循环实现：`max_steps` 为 `None` 时上界取 `u32::MAX`，`for step_index in 0..limit`，Trace ID `{run_id}:step:{step_index}` 不变。
- `ReasoningEffortDto` 在 `src-tauri/src/dto.rs` 定义并与 IR 互转；`supportedReasoningEfforts` 由 `ProtocolKind::supported_reasoning_efforts()` 在组装 `ProviderProfileDto` 时派生，不落盘。
- `reasoningEfforts` 用 `BTreeMap<String, ReasoningEffortDto>`，保证 `connection.json` 键序稳定、diff 可读。收敛逻辑与 ADR-0013 激活态收敛放在同一函数。
- `ModelSwitcher` 模型行内的档位选择复用 T-028 的 `Select` 原语；步数行复用 `SettingsRow`。
- 历史投影中 `max_steps_exceeded` 的推断逻辑（ADR-0011）不变。

## 待澄清
无。人类 2026-12-03 已确认：按模型设置推理强度；OpenAI/Gemini 由代理调研后决定（结论见 ADR-0014 背景与决策 2）；Anthropic 按 `output_config.effort` 方案；步数默认不设上限、在设置页配置。步数上限取值范围 `1..=1000` 与 Anthropic 默认 `max_tokens` 32000/64000 由代理按 ADR-0014 取定，审查或实测发现问题再修订。
