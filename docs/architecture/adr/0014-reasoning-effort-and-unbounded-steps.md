---
status: proposed
updated: 2026-12-03
---

# ADR-0014 五档推理强度与默认不设上限的执行步数契约

## 背景

[ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md) 冻结的 `ReasoningConfig { effort: Option<ReasoningEffort>, budget_tokens: Option<u32> }` 与三档 `ReasoningEffort { Low, Medium, High }` 已和上游协议脱节（2026-12-03 对照官方文档核对）：

- Anthropic Messages 用 `output_config.effort` 控制推理深度，取值 `low` / `medium` / `high` / `xhigh` / `max`，不传时用模型默认值（Opus 5.5、Haiku 5.5 为 `medium`，其余为 `high`），且并非所有模型都支持全部五档（如 Opus 4.6、Sonnet 4.6 有 `max` 无 `xhigh`）。`thinking: {type: "enabled", budget_tokens}` 已废弃，4.7 及以后的模型收到会返回 400；Opus 5.5 不能关闭思考，`thinking: {type: "disabled"}` 返回 400。来源：[Effort](https://platform.claude.com/docs/en/build-with-claude/effort)、[Extended thinking](https://platform.claude.com/docs/en/build-with-claude/extended-thinking)。
- `crates/provider-anthropic/src/encode.rs` 仍按 `budget_tokens` 编码 `thinking: {type: "enabled"}`。目前运行时从未填 `reasoning`，所以没有触发；一旦接上，新模型会直接 400。
- OpenAI 的 `reasoning_effort`（Chat Completions）与 `reasoning.effort`（Responses）取值随模型变化，已知有 `none` / `minimal` / `low` / `medium` / `high` / `xhigh`，`max` 是否存在未能确认。
- 内核 `DEFAULT_MAX_STEPS = 16` 写死，桌面端没有配置入口；连续读写文件、执行命令的任务常超过 16 步后以 `MaxStepsExceeded` 结束。人类已决定步数默认不设上限（2026-12-03）。

本决策演进 ADR-0007 的 `ReasoningConfig` 与 `TurnRequest.max_steps`，演进 [ADR-0013](0013-multi-profile-providers-and-persistent-policy.md) 的 `connection.json`、`RuntimeStatusDto` 与 IPC 命令清单。不改 SQLite Schema v3。

## 决策

1. **IR 五档推理强度**：`ReasoningEffort` 改为 `Low` / `Medium` / `High` / `XHigh` / `Max`，线上序列化名依次为 `low` / `medium` / `high` / `xhigh` / `max`（`XHigh` 显式 `#[serde(rename = "xhigh")]`，避免 `snake_case` 生成 `x_high`）。`ReasoningConfig` 收敛为 `{ effort: ReasoningEffort }`，删除 `budget_tokens`。`ModelRequest.reasoning` / `TurnRequest.reasoning` 为 `None` 表示“模型默认”，适配器不发送任何推理参数。
2. **不悄悄降档**：三个适配器把 IR 档位原样映射为线上同名字符串，不按模型裁剪或降级。模型不支持某档时由上游返回 4xx，按现有 `PROVIDER_ERROR` 路径脱敏后原样展示给用户。
3. **Anthropic 编码**：`reasoning` 为 `Some` 时发送 `thinking: {type: "adaptive"}` 与 `output_config: {effort}`；为 `None` 时两个字段都不发送。删除 `type: "enabled"` 与 `budget_tokens` 编码路径。默认 `max_tokens` 按档位取值：未设置与 `low` / `medium` / `high` 为 `32_000`，`xhigh` / `max` 为 `64_000`（官方建议 `xhigh`/`max` 从 64k 起步；思考与回复共用该上限）。`TurnRequest.max_tokens` 显式给值时以显式值为准。
4. **OpenAI 编码**：Chat Completions 发送 `reasoning_effort: "<档位>"`；Responses 发送 `reasoning: {effort: "<档位>", summary: "auto"}` 并保留 `include: ["reasoning.encrypted_content"]`。`None` 时均不发送。
5. **步数默认不设上限**：`TurnRequest.max_steps` 改为 `Option<NonZeroU32>`，`None` 表示不设上限，删除 `DEFAULT_MAX_STEPS`。`TurnRequest::new` 默认 `None`。`max_steps == 0` 由类型排除，删除对应运行期校验。不设上限时循环以 `u32::MAX` 作为步序号的物理边界，届时按 `MaxStepsExceeded` 收口。`RunOutcome::MaxStepsExceeded` 与 `CoreError::MaxStepsExceeded { max_steps }` 保留，仅在设置了上限时可达（及上述物理边界）。用户靠停止按钮与 `cancel_run` 终止失控循环；上下文由 `context-budget` 裁剪。
6. **持久化与 IPC**：`connection.json` 根结构新增 `reasoningEffort: "low" | "medium" | "high" | "xhigh" | "max" | null` 与 `maxSteps: number | null`（`null` 表示不设上限，非空时取值 `1..=1000`），缺省均为 `null`。两项为全局设置，与 `activeModel` 一样不随会话保存。`RuntimeStatusDto` 增加同名两个字段。新增 2 个命令，IPC 命令清单由 16 项增至 18 项，`capabilities/default.json` 同步授权：
   - `set_reasoning_effort({ input: { effort: ReasoningEffortDto | null } }) -> RuntimeStatusDto`
   - `set_max_steps({ input: { maxSteps: number | null } }) -> RuntimeStatusDto`，越界返回 `INVALID_INPUT`。
   `send_message` 在既有单次快照里一并读取这两项，同一次运行内修改设置不影响正在进行的运行。
7. **前端**：输入舱 `ModelSwitcher` 旁增加推理强度选择（“默认 / 低 / 中 / 高 / 极高 / 最高”），对三种协议都显示全部档位。设置页“通用”分组增加“单轮最大步数”行（“不限”开关 + 数值输入）。

## 备选方案与放弃原因

- **保留 `budget_tokens` 作为旧模型兜底**：仅 Opus 4.5、Haiku 4.5 等旧模型需要，且 Opus 4.5 已进入弃用流程；按“发布前不做兼容”直接删除。
- **按模型名维护档位支持表并在 UI 隐藏不支持的档位**：模型列表来自 `/v1/models` 同步或自定义，网关模型名不可枚举，表格会持续过期；交给上游报错更诚实。
- **按会话保存推理强度（写入 SQLite）**：需要升 Schema，而激活模型本身就是全局设置，两者分开保存会让“当前会话用的是什么”更难解释。
- **步数上限给一个更大的默认值（如 50）**：人类决定默认不设上限。
- **`max_steps` 用 `0` 表示不限**：魔法值，类型上不可区分；`Option<NonZeroU32>` 让非法值不可表示。
- **步数上限放进 `policy.json` 或新文件**：`policy.json` 是安全策略；新文件需要新的原子写与读取路径。`connection.json` 已承载 `activeModel` 这类运行偏好，复用其原子写与 `RuntimeStatusDto` 通道。

## 后果（好的和坏的）

- 好：五档推理强度在三协议上有统一语义；Anthropic 新模型不再因废弃字段 400；长任务不再被 16 步截断。
- 好：IR 删除 `budget_tokens`，适配器少一条分支。
- 坏：模型不支持所选档位时要等请求发出后才报错。
- 坏：不设上限时，模型陷入工具循环会持续消耗 Token，直到用户点停止。
- 坏：Anthropic 默认 `max_tokens` 从 4096 提高到 32000/64000，输出上限低于 32000 的旧模型会返回 400，错误按决策 2 原样展示。
- 中性：`connection.json` 两个新字段带 `#[serde(default)]`，旧文件缺字段时读为 `null`；这是字段缺省语义，不是兼容层。

## 如何机械地守住这个决策

- `crates/agent-core` 单测：`ReasoningEffort` 五档序列化为 `low`/`medium`/`high`/`xhigh`/`max` 并可往返；`TurnRequest::new` 的 `max_steps` 为 `None`；`None` 时 mock provider 连续 `ToolUse` 超过 16 步仍继续、取消后以 `Cancelled` 收口。
- 三个适配器的编码单测逐档断言请求体：Anthropic 含 `thinking.type == "adaptive"` 与 `output_config.effort`，且全仓 `crates/provider-anthropic/src` 不再出现 `"enabled"` 与 `budget_tokens`（结构测试 grep）；`None` 时请求体不含 `thinking` / `output_config` / `reasoning_effort` / `reasoning`。
- `src-tauri/tests/ipc_contract.rs` 金标：`RuntimeStatusDto` 新字段、两个新命令入参与 `INVALID_INPUT` 越界；`capabilities/default.json` 命令数 18 的 ACL 正/负向测试。
- `src/test/ipc-golden-contract.test.ts` 同步金标，前端类型与 Rust DTO 一致。
