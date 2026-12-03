---
status: draft
updated: 2026-12-03
task: T-030
---

# T-030 五档推理强度与可配置执行步数

## 目标
用户能在输入舱为当前对话选择推理强度（默认 / 低 / 中 / 高 / 极高 / 最高），三种协议都按所选档位发出请求；单轮执行默认不再被 16 步截断，需要时可在设置里设一个上限。契约见 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)。

## 范围
- 做：
  - `crates/agent-core`：`ReasoningEffort` 扩为五档（`XHigh` 序列化为 `xhigh`），`ReasoningConfig` 收敛为 `{ effort }` 并删除 `budget_tokens`；`TurnRequest.max_steps` 改为 `Option<NonZeroU32>`，删除 `DEFAULT_MAX_STEPS` 与 `max_steps == 0` 校验。
  - `crates/provider-anthropic`：改为 `thinking: {type: "adaptive"}` + `output_config.effort`，删除 `type: "enabled"`/`budget_tokens` 路径；默认 `max_tokens` 按档位取 `32_000` / `64_000`，替换现有 `DEFAULT_MAX_TOKENS = 4096`。
  - `crates/provider-openai-chat`、`crates/provider-openai-responses`：五档原样映射为 `reasoning_effort` / `reasoning.effort`。
  - `src-tauri`：`connection.json` 根新增 `reasoningEffort`、`maxSteps`；`RuntimeStatusDto` 同名字段；新增 `set_reasoning_effort`、`set_max_steps` 两条命令与 capability 授权（16 → 18）；`send_message` 快照读取两项写入 `TurnRequest`；删除 `ChatRuntime::with_max_steps` 的默认 16 步（测试改用显式上限）。
  - 前端：`ModelSwitcher` 旁增加推理强度选择；设置页“通用”增加“单轮最大步数”行；`src/types/chat.ts`、`src/services/chat.ts`、设置搜索关键词与 IPC 金标同步。
  - 同步修订 ADR-0007 第 18 行 `ReasoningConfig` 描述与 `max_steps` 相关表述，ADR-0013 命令清单计数。
- 不做：
  - 不维护按模型的档位支持表，不在 UI 隐藏或降级档位（ADR-0014 决策 2）。
  - 不开放 OpenAI 的 `none` / `minimal` 档位（见待澄清 2）。
  - 不做按会话保存推理强度，不改 SQLite Schema v3。
  - 不做 Anthropic 按消息切换 effort（per-message `output_config`）。
  - 不处理 Responses 在“默认”档位下不请求 `reasoning.encrypted_content` 的既有行为（另记技术债）。

## 行为规格
- 给定 `ReasoningEffort` 五个值，当用 serde 序列化，那么依次得到 `"low"`、`"medium"`、`"high"`、`"xhigh"`、`"max"`，并能反序列化回原值。
- 给定 `TurnRequest::new(..)`，那么 `max_steps` 为 `None`。
- 给定 `max_steps` 为 `None` 且 mock provider 连续 20 步返回 `ToolUse`、第 21 步返回 `EndTurn`，当运行 `run_turn`，那么返回 `Ok(RunOutcome::Completed)` 且 `steps_completed == 21`。
- 给定 `max_steps` 为 `None` 且 mock provider 一直返回 `ToolUse`，当第 5 步后触发取消，那么以 `RunOutcome::Cancelled` 收口，不出现 `MaxStepsExceeded`。
- 给定 `max_steps = Some(3)` 且模型一直返回 `ToolUse`，那么第 3 步后以 `MaxStepsExceeded` 收口（保持 T-009 既有行为）。
- 给定 Anthropic 请求 `reasoning = Some(effort)`，当编码，那么请求体含 `"thinking": {"type": "adaptive"}` 与 `"output_config": {"effort": "<档位>"}`，五档各一条断言；`max_tokens` 在 `low`/`medium`/`high` 为 `32000`，在 `xhigh`/`max` 为 `64000`；显式 `max_tokens = Some(1024)` 时为 `1024`。
- 给定 Anthropic 请求 `reasoning = None`，当编码，那么请求体不含 `thinking` 与 `output_config`，`max_tokens` 为 `32000`。
- 给定 Chat Completions 请求 `reasoning = Some(effort)`，那么请求体 `reasoning_effort` 为同名字符串；`None` 时不含该键。
- 给定 Responses 请求 `reasoning = Some(effort)`，那么请求体 `reasoning == {"effort": "<档位>", "summary": "auto"}` 且 `include` 含 `"reasoning.encrypted_content"`；`None` 时不含 `reasoning` 与 `include`。
- 给定上游对所选档位返回 400，当运行，那么前端收到 `run_finished(failed)`，错误为脱敏后的 `PROVIDER_ERROR`，消息保留上游说明，不自动换档重试。
- 给定没有 `reasoningEffort` / `maxSteps` 字段的旧 `connection.json`，当加载，那么两项都为 `null`。
- 给定 `set_reasoning_effort({ effort: "xhigh" })`，那么 `connection.json` 原子写入 `"reasoningEffort": "xhigh"`，返回的 `RuntimeStatusDto.reasoningEffort == "xhigh"`；传 `null` 恢复默认。
- 给定 `set_max_steps({ maxSteps: 0 })` 或 `1001`，那么返回 `INVALID_INPUT` 且文件不变；`1`、`1000`、`null` 均成功。
- 给定 `maxSteps = null`，当 `send_message`，那么 `TurnRequest.max_steps == None`；`maxSteps = 5` 时为 `Some(5)`。
- 给定运行中调用 `set_reasoning_effort` 或 `set_max_steps`，那么当前运行沿用发送时的快照，下一次 `send_message` 才生效。
- 给定输入舱，当打开推理强度选择，那么显示“默认 / 低 / 中 / 高 / 极高 / 最高”六项，选中项与 `RuntimeStatusDto.reasoningEffort` 一致；选择后调用 `set_reasoning_effort`，失败时回退选中态并提示错误。
- 给定设置页“通用”，当打开“单轮最大步数”的“不限”开关，那么调用 `set_max_steps(null)` 且数值输入禁用；关闭开关并输入 `1..=1000` 的整数后保存，越界或非整数时就地提示且不调用命令。
- 给定设置搜索输入“步数”或“推理”，那么命中对应设置行。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | agent-core 五档序列化、`max_steps` 不设上限/设上限/取消三条路径通过 | `cargo test -p agent-core` |
| A2 | 三个适配器逐档编码断言通过；`crates/provider-anthropic/src` 无 `budget_tokens` 与 `"enabled"` | `cargo test -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A3 | `connection.json` 新字段缺省读入、两条新命令与越界校验、`send_message` 快照、18 项 ACL 正负向测试通过 | `cargo test -p zach-agent` |
| A4 | 全工作区格式与 clippy 零警告 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings` |
| A5 | 前端 `ModelSwitcher` 推理强度、设置页步数行、IPC 金标与搜索关键词测试通过 | `bun run lint && bun run typecheck && bun run test` |
| A6 | 内置浏览器亮/暗双模式截图：输入舱推理强度选择与设置页步数行，逐条核对 `docs/design/anti-patterns.md` 第 2 节；`design-guard` 零未豁免报错 | `bun run test:e2e`（截图路径写入 PR） |
| A7 | 文档门禁 | `python harness/bin/hx.py check docs` |

## 设计要点
- 契约全部在 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)；本任务风险定 `high`（改 IR、IPC 契约与持久化配置），合并前需 `reviewer` 审查。
- 循环实现：`max_steps` 为 `None` 时上界取 `u32::MAX`，`for step_index in 0..limit`，步序号仍为 `u32`，Trace ID `{run_id}:step:{step_index}` 不变。
- `ReasoningEffortDto` 在 `src-tauri/src/dto.rs` 定义并与 IR 互转，前端类型 `ReasoningEffort = "low" | "medium" | "high" | "xhigh" | "max"`。
- 推理强度选择复用 T-028 的 `Select` 原语，放在 `ModelSwitcher` 触发按钮右侧；步数行复用 `SettingsRow`。
- 历史投影中 `max_steps_exceeded` 的推断逻辑（ADR-0011）不变：设置了上限的运行仍可能出现该状态。

## 待澄清
1. **推理强度放在哪里设置**：本 spec 按“输入舱切换、全局保存（与激活模型一致）”编写。人类尚未确认，如需改为按会话保存或仅设置页配置，需修订 ADR-0014 决策 6、7。
2. **OpenAI 的 `none` / `minimal` 档位是否开放**：目前不开放；`max` 是否被 OpenAI 接受未确认，按决策 2 原样发送、由上游报错。
3. **Anthropic 默认 `max_tokens`**：本 spec 取 `32_000`（`xhigh`/`max` 取 `64_000`），依据是官方对 `xhigh`/`max` 建议 64k 起步。输出上限更低的旧模型会 400，是否接受。
4. **步数上限取值范围 `1..=1000`** 是否合适。
