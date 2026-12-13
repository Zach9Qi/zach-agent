---
status: todo
updated: 2026-12-13
task: T-130
---

# T-130：工具图片全链路水化、OpenAI 多模态工具编码与第 1 层微裁剪

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)；前置依赖 [T-129](T-129-unified-media-storage-and-safe-tool-read.md)。

## 目标

打通工具图片从持久化轻量化引用到模型请求的完整链路：`ImageHydrationHook` 覆盖用户与工具图片并按视觉能力/磁盘可达性安全水化或降级，`provider-openai-responses` 与 `provider-openai-chat` 支持原生多模态工具结果编码，第 1 层 `micro_prune` 裁剪旧工具图片并保持估算与水位一致。

## 范围

- 做：
  - `agent-runtime`：
    - `image_intake.rs` 抽出受控安全读图辅助（支持显式字节上限 `MAX_IMAGE_FILE_BYTES`、防符号链接漂移、`policy.protected_paths` 与 `inspect_image_bytes` 校验）；
    - `image_hydration.rs` 扩展 `ImageHydrationHook::before_model` 同时覆盖 `Role::User` `ContentBlock::ImageRef` 与 `Role::Tool`/`ContentBlock::ToolResult` 内 `ToolResultContent::ImageRef`（含 `LocalFile` 安全复读与 `Attachment` 仓库读取）及 `ToolResultContent::Image`；`supports_vision == Some(false)` 时用户与工具图全部确定性降级为占位文本；磁盘缺失、被清理或校验失效时统一降级为 `"local image cleaned up or missing"` 等占位文本；将 `policy.protected_paths` 注入 `ImageHydrationHook`；更新 `prep.rs` 中 `resolve_reattached_attachments` 基于 `load_attachment` 判定活跃状态（替代已移除的 `expired_at_ms`）。
  - `provider-anthropic`、`provider-openai-responses`、`provider-openai-chat`：
    - 三家 `encode.rs` 对未水化的 `ContentBlock::ImageRef` 与 `ToolResultContent::ImageRef` 一律 fail-closed 返回 `CoreError::Internal`；
    - `provider-openai-responses/src/encode.rs` 支持原生多模态 `function_call_output`（含图片编码为 `input_text`/`input_image` 数组，纯文本保持字符串）；
    - `provider-openai-chat/src/encode.rs` 当 `Role::Tool` 结果含图片时，先写完同消息群所有 `role: "tool"` 项再紧跟一条关联 `role: "user"` 图片消息（含 `tool_call_id` 提示文本与 `image_url`），纯文本保持原编码。
  - `context-manager`：
    - `estimate.rs` 将 `ToolResultContent::ImageRef` 按 `IMAGE_TOKEN_ESTIMATE` 计入 `media_tokens`（与水化前后严格一致）；
    - `pipeline/summarize.rs` 将 `ToolResultContent::ImageRef` 转录为紧凑来源标记；
    - `pipeline/micro_prune.rs` 保留当前最新步（默认 `micro_prune_keep_recent_tool_image_steps = 1`）工具图片，将更早步工具图片降级为含路径/文件名/尺寸提示的轻量占位文本，严禁触碰用户 `#N` 图并兼容 Prompt Cache 前缀规则；同步处理 `waterline.rs` 在紧邻 `last_usage` 锚点步工具图被新裁剪时回退至 `Estimated`。
- 不做：
  - 不修改 SQLite Schema（已在 [T-129](T-129-unified-media-storage-and-safe-tool-read.md) 完成）。
  - 不删除 `attachmentRetentionDays` 配置、IPC 命令或更新前端组件（归 [T-131](T-131-remove-retention-ttl-ipc-zero-base64.md)）。

## 行为规格

1. **`ImageHydrationHook` 全链路覆盖与安全降级**：
   - `LocalFile` 水化复用 `image_intake` 安全读图（校验无符号链接、`protected_paths`、扩展名与魔数一致性、`<= MAX_IMAGE_FILE_BYTES`）；若原文件被删、损坏或命中受保护规则，确定性降级为占位文本，绝不毒化模型请求。
   - `supports_vision == Some(false)` 时，窗口内用户 `ImageRef` 与工具 `ImageRef`/`Image` 均降级为可读占位文本。
2. **三协议工具图片编码与 fail-closed**：
   - Anthropic 保持原生 `tool_result` 内 `image` 块；OpenAI Responses 含图 `function_call_output.output` 编码为 `[{type: "input_text"}, {type: "input_image"}]`；OpenAI Chat 在收齐同批 `role: "tool"` 响应后紧跟关联 `role: "user"` 图片消息；未水化 `ImageRef`（用户与工具）均返回 `CoreError::Internal`。
3. **第 1 层 `micro_prune` 旧工具图片裁剪与估算对齐**：
   - 当前最新步（`msg_idx >= latest_step_start_idx`）工具图片原样保留；更早步工具图片降级为含来源与尺寸信息的可读占位，释放每张 `IMAGE_TOKEN_ESTIMATE`（1600）预算；用户上传图（含 `reattached: true`）绝不被裁剪。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 三协议对未水化用户/工具 `ImageRef` fail-closed、OpenAI Responses 多模态 `function_call_output` 与 Chat Completions `tool` + `user` 关联图片编码单测通过 | `cargo test -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A2 | `context-manager` 对 `ToolResultContent::ImageRef` 估算一致、`micro_prune` 保留最新步裁剪旧工具图、不碰用户图及 `waterline` 水位校准单测通过 | `cargo test -p context-manager` |
| A3 | `agent-runtime` 覆盖 `read` 本地读图与 `Attachment` 工具图水化、切纯文本降级、原文件丢失/损坏降级与符号链接拦截集成测试 | `cargo test -p agent-runtime` |
| A4 | 全仓门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- OpenAI Chat Completions 必须确保 `assistant(tool_calls)` 后的全部 `role: "tool"` 响应项连续输出完结后再追加 `role: "user"` 图片消息，防止并行多工具调用时被 `user` 消息打断触发 HTTP 400。
- `micro_prune` 对不同形态工具图统一产出含路径/来源、尺寸与重新读取提示的文本，避免重复拼接。

## 待澄清

无。
