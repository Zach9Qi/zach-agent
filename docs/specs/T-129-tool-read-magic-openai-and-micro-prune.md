---
status: todo
updated: 2026-12-13
task: T-129
---

# T-129：工具读图魔数校验、OpenAI 工具图编码与第 1 层微裁剪

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)。

## 目标

在不破坏既有读图、存储与 IPC 链路的前提下，补齐 `tool-fs/src/read.rs` 二进制魔数与宽高校验防坏图毒化，打通 OpenAI Responses 与 Chat Completions 对工具返回图片的编码支持，并在 `context-manager` 第 1 层 `micro_prune` 中对更早步工具图片执行确定性微裁剪。

## 范围

- 做：
  - `tool-fs/src/read.rs`：读入图片字节（非空且 `<= MAX_IMAGE_FILE_BYTES`）后强制调用 `agent_core::inspect_image_bytes` 验证真实魔数、非零 `(width, height)` 与扩展名格式一致；伪造扩展名、坏图或尺寸为 `0` 返回工具错误；合法图片暂时保持返回 `[Text("[image <display_path> <w>x<h> <len>B]"), Image(Base64)]`（待 [T-131](T-131-tool-image-externalization-hydration-zero-base64.md) 切换为 `LocalFile` 引用）。
  - `provider-openai-responses/src/encode.rs`：支持原生多模态 `function_call_output`（工具结果含图片时将 `output` 编码为含 `input_text` 与 `input_image` 的数组；纯文本工具结果保持字符串）。
  - `provider-openai-chat/src/encode.rs`：工具结果含图片时，在当前 `Role::Tool` 消息群所有 `role: "tool"` 项输出完结后紧跟一条聚合 `role: "user"` 图片消息（含 `tool_call_id` 文本提示与 `image_url`），避免多工具调用配对被打断触发 HTTP 400；纯文本保持原编码。
  - `context-manager`：
    - `pipeline/micro_prune.rs`：保留当前最新步（`msg_idx >= latest_step_start_idx`）的工具图片，将更早步骤的 `ToolResultContent::Image` 降级为含工具来源提示与媒体信息的轻量文本占位，严禁触碰 `Role::User` 图片（含 `reattached`）；
    - `pipeline/waterline.rs`：结合锚点生成前的输入前缀（`seq < anchor.through_seq`，排除位于 `seq == anchor.through_seq` 的 `Role::Assistant` 产出消息本身）判定是否存在“上一步未被裁剪、本步被新裁剪”的工具图片，存在时放弃失效的 `last_usage` 锚点并诚实回退至 `Estimated`，防止虚高估算或陈旧 `Exact`；保证无工具图被新裁剪时既有 `Exact`/`ExactPlusDelta` 行为不变。
- 不做：
  - 不修改 SQLite Schema、`Storage` SPI、配置或前端 UI（归 [T-130](T-130-remove-retention-ttl-and-schema-v12.md) 与 [T-131](T-131-tool-image-externalization-hydration-zero-base64.md)）。

## 行为规格

1. **`tool-fs` 魔数与扩展名校验**：
   - `read` 遇到伪造扩展名（如 `.png` 实为 JPEG 或文本垃圾）或损坏头/零宽高图片时返回 `Ok(ToolOutput { is_error: true, .. })`，绝不把无效图片放行进会话历史。
2. **OpenAI 双协议工具返回图片编码**：
   - `provider-openai-responses`：纯文本 `ToolResult` 输出 `output: "..."`；含图 `ToolResult`（含 `is_error == true` 带图片场景）输出 `output: [{"type":"input_text",...}, {"type":"input_image",...}]`。
   - `provider-openai-chat`：同 `Role::Tool` 消息包含 1 个或多个工具结果且至少 1 个含图片时，先顺序写完所有 `role: "tool"` 消息，再紧跟一条 `role: "user"` 消息（逐一附带 `tool_call_id` 提示文本与 `image_url` 块）；纯文本消息不产生多余 `user` 消息。
3. **第 1 层 `micro_prune` 旧工具图片裁剪与水位校准**：
   - 最新步 `ToolResult` 图片原样保留；更早步 `ToolResult` 图片替换为轻量文本占位（含来源提示与重新读取提示），释放 `IMAGE_TOKEN_ESTIMATE`（1600）预算；用户上传图完全不受影响。
   - 若在 `anchor.through_seq` 对应模型调用的实际输入前缀（`seq < anchor.through_seq`，不含该步产出的 `Role::Assistant` 消息本身）中存在上一步未裁剪、本步被新裁剪的工具图片，`waterline` 回退 `Estimated`；否则保持 `Exact`/`ExactPlusDelta`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `tool-fs` `read` 魔数/尺寸校验、伪装扩展名拒绝及合法图片通过 | `cargo test -p tool-fs` |
| A2 | `provider-openai-responses` 与 `provider-openai-chat`（含单工具与并行多工具含图）编码及 `provider-anthropic` 回归通过 | `cargo test -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A3 | `context-manager` `micro_prune` 旧工具图裁剪、最新步与用户图保护及按真实 `Role::Assistant` `through_seq` 触发多步/下轮追问 `waterline` 回退 `Estimated` 单测通过 | `cargo test -p context-manager` |
| A4 | 全仓门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 通过将无 Schema/SPI 耦合的三项改造合入 Wave 4，所有既有 `read` 读图、IPC 与设置行为在合并后保持全量可用。
- `micro_prune` 返回 `MicroPruneOutcome { applied, pruned_image_seqs }`，`waterline` 保持 `seq == Some(anchor.through_seq)` 的锚点存在性检查后，对 `cleaned` 中 `seq < anchor.through_seq`（即排除 `seq == anchor.through_seq` 的 `Role::Assistant` 产出消息本身）子集复算锚点时刻的 `latest_step_start_idx`，将 `pruned_image_seqs` 中锚点时刻位于最新步（`idx >= anchor_latest_step_start_idx`）且本步新裁剪的工具图片识别为“新失效锚点”。

## 待澄清

无。
