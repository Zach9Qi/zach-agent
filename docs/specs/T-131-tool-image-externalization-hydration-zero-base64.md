---
status: done
updated: 2026-12-13
task: T-131
---

# T-131：工具图外置、全链路水化与 SQLite/`ToolOutputDto` 零 Base64

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)；前置依赖 [T-130](T-130-remove-retention-ttl-and-schema-v12.md)。

## 目标

彻底杜绝 SQLite（`messages` 与 `traces`）与 `ToolOutputDto` 落盘或跨 IPC 传输原始 Base64：工作区 `read` 图以 `LocalFile` 轻量化引用流转，无本地原件的工具二进制图由 `tool_dispatch` 全路径外置入统一存储，运行期 `ImageHydrationHook` 覆盖 User 与 Tool 全链路水化与非视觉安全降级，前端时间轴适配无 Base64 元信息展示。

## 范围

- 做：
  - `agent-core`：
    - 新增 `ToolImageRef`（`LocalFile { path, display_path, media_type, width, height, byte_size }` | `Attachment { attachment_id, media_type, width, height, byte_size, source_label? }`）与 `ToolResultContent::ImageRef(ToolImageRef)`；`ToolOutput::map_text_and_url_with_display` / `map_text_and_url` 同步处理 `ImageRef`；
    - `ir/image.rs` 新增零依赖纯 Rust `decode_base64_strict`；
    - `runtime/tool_dispatch.rs` 在所有保留工具输出进入 `ctx.step`/`ctx.tool_result_blocks` 或 `ToolCallFinished` 的路径（正常完成、进度排空期 `DriveOutcome::Cancelled(Some(Ok(output)))`、`after_tool` 取消或报错）之前，统一外置 `ToolResultContent::Image(ImageSource::Base64)`: 合法图经 `Storage::persist_tool_attachment` 落盘为 `ToolImageRef::Attachment`，坏图、超 `MAX_IMAGE_FILE_BYTES` 或取消路径无法落盘/持久化失败时确定性降级为文本占位，绝不向 `messages`/`traces` 放行裸 Base64。
  - `tool-fs`：`read.rs` 输出 `[Text("[image <display_path> <w>x<h> <len>B]"), ToolResultContent::ImageRef(ToolImageRef::LocalFile { .. })]`，移除 `base64` 依赖。
  - `storage-sqlite` & `InMemoryStorage`：`messages.rs`、`traces.rs` 与 `redact.rs` 严禁并拒绝任何包含 `ImageSource::Base64` 的 `append_messages` / `append_traces` 调用（返回 `CoreError::InvalidInput`）。
  - `agent-runtime`：
    - `image_intake.rs` 抽出受控读图辅助函数，支持显式 `max_bytes` 上限（`MAX_IMAGE_FILE_BYTES`）及传入可选会话 `workspace_root` 与相对 `display_path`，按 `inside_workspace = true` 语义同步复核 `policy.protected_paths`（防止相对通配模式漏放）；
    - `image_hydration.rs` 扩展 `ImageHydrationHook` 同时水化与降级 `Role::User` 与 `Role::Tool`（及 `ContentBlock::ToolResult`）内的图片引用/图片块（含 `LocalFile` 安全复读、`Attachment` 读仓、`supports_vision == Some(false)` 全部降级占位、缺失/损坏/受保护统一降级占位）；`prep.rs` 注入 `workspace_root` 与 `protected_paths`；
    - `attachment_ops.rs` `get_attachment_data` 历史核验同时匹配用户 `ImageRef` 与 `ToolImageRef::Attachment`。
  - `provider-*`（三家适配器）与 `context-manager`：三协议 `encode.rs` 对任何未水化的用户/工具 `ImageRef` 一律 fail-closed 返回 `CoreError::Internal`；`context-manager` `estimate.rs`、`summarize.rs`、`micro_prune.rs` 全面支持 `ToolResultContent::ImageRef` 并保证水化前后估算一致。
  - `runtime-dto`、`src-tauri` 与 `src/`：`ImageSourceDto` 移除 `Base64`、新增 `ToolImageRefDto` 与 `ToolResultContentDto::ImageRef`（`LocalFile` 仅透传 `displayPath` 与尺寸/MIME/字节数）；同步 `bun run ipc:sync`、`ipc_contract/`、`session-ipc-golden.json`；前端 `tool-output-parsers.ts`、`tool-result-views.tsx`、`step-format.ts` 适配 `image_ref` 元信息与按需 `Attachment` 懒加载预览。
- 不做：
  - 不修改 SQLite Schema 结构与保留期设置（已在 [T-130](T-130-remove-retention-ttl-and-schema-v12.md) 完成）。

## 行为规格

1. **工具图外置与禁存 SQLite Base64 边界**：
   - `read` 工具产出 `LocalFile` 引用且不写 `attachment_blobs`；工具返回 `Image(Base64)` 时，`tool_dispatch` 在正常、排空期取消与 `after_tool` 取消/报错全路径外置或安全降级；`append_messages`/`append_traces` 拒绝任何 `ImageSource::Base64`。
2. **全链路安全水化与协议 fail-closed**：
   - `ImageHydrationHook` 复读 `LocalFile` 时以工作区内相对路径语义复核 `protected_paths`、拒绝符号链接/坏图/超 5 MiB；`supports_vision == Some(false)` 时用户与工具图全部降级；三家 `encode.rs` 遇到未水化用户/工具 `ImageRef` 报错。
3. **`ToolOutputDto` 零 Base64 与 LRU 清理态预览**：
   - `ToolOutputDto` 在类型层面无 `Base64` 载荷；工具 `Attachment` 被 LRU 删除后调用 `get_attachment_data` 返回 `{ status: "missing" }`，跨会话仍返回 `InvalidInput`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` `decode_base64_strict`、`tool_dispatch` 正常/取消/失败路径工具 Base64 外置与降级及 `tool-fs` `LocalFile` 输出通过 | `cargo test -p agent-core -p tool-fs` |
| A2 | `storage-sqlite` 与 `InMemoryStorage` 拒绝 `messages`/`traces` 持久化 `Base64` 对拍通过 | `cargo test -p storage-sqlite`; `cargo test -p agent-runtime memory_storage_parity` |
| A3 | `ImageHydrationHook`（User+Tool、`LocalFile` 相对 `protected_paths`/坏图/缺失降级、非视觉降级）、`get_attachment_data` 工具附件 LRU `missing`、三协议 fail-closed 与 `context-manager` `ImageRef` 估算一致通过 | `cargo test -p agent-runtime -p context-manager -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A4 | `ToolOutputDto` 零 Base64 契约、`bun run ipc:check`、前端单测/lint/typecheck 与全仓门禁通过，内置浏览器亮/暗双模式核验时间轴 `read` 图片元信息无回归 | `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `cargo test -p zach-agent --test integration ipc_contract`; `bun run test`; `bun run typecheck`; `bun run lint`; `python harness/bin/hx.py gate` |

## 设计要点

- `ToolImageRef::LocalFile` 在 `agent-core` 保留 `path` 供后端安全复读、在 `ToolImageRefDto::LocalFile` 仅暴露 `displayPath` 避免不必要暴露底层主机路径。
- `get_attachment_data` 回查历史采用统一辅助函数同时扫描用户与工具引用，零重复。

## 待澄清

无。
