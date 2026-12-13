---
status: todo
updated: 2026-12-13
task: T-143
---

# T-143：原件直入库零大图往返、20 MiB 契约、移除前端缩放与验证收尾

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0003](../architecture/adr/0003-layering-enforcement.md) 与 [ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md)；前置依赖 [T-142](T-142-schema-v13-dedup-storage-and-filename-removal.md)。

## 目标

落地用户原件 `20 MiB` / 工具 `read` `5 MiB` / 发送副本默认 `<= 5 MiB` 的分轨字节契约，改为由 Rust 端直存选图与拖放原件（消除 20 MiB 大图跨 IPC Base64 往返），彻底移除前端 Canvas 缩放重编流水线，完成全链路 4 项关键场景与 5 轮性能基准验收并收尾归档 ADR/执行计划。

## 范围

- 做：
  - `crates/agent-core`：在 `ir/image.rs` 拆分共享常量 `MAX_USER_IMAGE_BYTES = 20 * 1024 * 1024`（替代 `MAX_RAW_IMAGE_INTAKE_BYTES`）、`MAX_TOOL_IMAGE_BYTES = 5 * 1024 * 1024` 与默认发送副本上限 `MAX_OUTBOUND_IMAGE_BYTES = 5 * 1024 * 1024`，同步更新 `tests/layering.rs` `IMAGE_LIMIT_CONSTS` 单源守卫；扩展 `Storage` SPI 支持无会话预暂存 `stage_attachment_blob(&self, attachment: NewAttachment, staged_at_ms: i64) -> Result<SessionAttachmentRecord, CoreError>` 与按 `BlobRef { sha256 } | Inline(NewAttachment)` 关联用户消息入库。
  - `crates/storage-sqlite`、`crates/agent-runtime::InMemoryStorage` 与 `crates/tool-fs/src/read.rs`：`tool-fs::read` 使用 `MAX_TOOL_IMAGE_BYTES`（5 MiB）；存储双实现落地 `stage_attachment_blob`——无论新建还是 `sha256` 去重命中均执行 `ON CONFLICT(sha256) DO UPDATE SET staged_at_ms = MAX(COALESCE(staged_at_ms, 0), excluded.staged_at_ms)`（磁盘原件缺失时同步补写），而 `persist_user_message_with_attachments` 与 `persist_tool_attachment` 不写入 `staged_at_ms`；`delete_session`、`rewind_session` 与 `cleanup_attachments` 三者在零引用回收 `attachment_blobs` 时统一跳过 `staged_at_ms` 处于宽限窗口（如 10 分钟）内的 `sha256`（普通未暂存会话删除仍即时回收）；在 `storage_sqlite.rs` 与 `memory_storage_parity.rs` 补充双实现对拍的并发暂存回收单测（会话 A 提交旧时间戳 H -> 会话 B 对同字节调用 `stage_attachment_blob` -> `delete_session(A)` / `rewind_session(A)` 后宽限期内 `load_attachment_blob(H)` 仍为 `Some`；未暂存普通删除仍即时回收）；`agent-runtime` 将 `pick_image_files`、`read_image_files` 与粘贴入库统一按 `MAX_USER_IMAGE_BYTES`（20 MiB）与 `inspect_image_bytes` 校验落盘，并在 `turn_runner.rs` 调用 `resolve_run_workspace_and_session`（`create_session`）与消息落盘之前同步完成 `BlobRef { sha256 }` 存在性/文件头校验及按 `prepare_outbound_image` 缩放后出站字节核算的第 0 步整请求预算（缺失或超限时同步返回 `IpcError`，绝不建空会话、绝不写消息、绝不发 `StartRunAck`；预检产出的合规发送副本按 `sha256` 一次性移交首次模型请求复用并在请求构筑后释放，避免首步重复压缩且零跨步缓存；在 `tests/chat_bridge/image_attachments.rs` 补全“新会话传缺失 `BlobRef` 或超限组合同步返 `Err` 且全库零空会话行残留”契约测试）。
  - `crates/runtime-dto` & `src-tauri`：`PickedImageFileDto` 移除 `base64Data`，收敛为轻量原件引用 `{ sha256, mediaType, width, height, byteSize }`；`ImageAttachmentInput` 改为枚举（`BlobRef { sha256 }` | `Inline { mediaType, base64Data }`）；同步 `bun run ipc:sync`、`dto_contract.rs`、`config_contract.rs` 与 `acl.rs`。
  - `src/`：移除 `image-attachments.ts` 中前端 Canvas 缩放、透明通道扫描与三档重编码流水线（`computeScaledDimensions`、`detectAlphaChannel`、`defaultBrowserRasterLoader`、`EXPORT_QUALITIES`、`normalizePickedImage` 重编路径），仅保留受支持光栅格式/20 MiB 预检及剪贴板粘贴/非桌面 `<input type="file">` 本地预览（预览副本绝不入库）；`use-composer-attachments.ts` 与 `AttachmentViews.tsx` 对桌面选图/拖放直接通过 `attachmentUrl(sha256, mediaType)` 展示输入舱方图，`use-chat-stream-runner.ts` 对桌面选图/拖放传 `BlobRef`、对剪贴板粘贴及非桌面文件传 `Inline`；同步更新 `tauri-mock`、`frontend-hygiene.test.ts` 与前端单测（移除 Canvas 缩放用例，保留 20 MiB 限额、粘贴与拒收保草稿顺序用例）。
  - 收尾文档：将 `docs/architecture/adr/0030-multimodal-image-attachments-and-retention.md` 标为 `superseded`，将 `ADR-0031` 标为 `accepted`，并将 `docs/exec-plans/active/minimal-image-pipeline.md` 归档至 `docs/exec-plans/completed/`。
- 不做：
  - 不引入感知哈希；不更改既定单轨去重 Schema v13 表结构与极简 UI 视觉结构。

## 行为规格

1. **原件直入库、跨会话暂存安全与前置零泄漏校验**：
   - 给定 `1080×10000` 约 `2 MiB` PNG 同时由用户文件选择/拖放上传与 `read` 工具读取，磁盘 `attachments/` 与 `attachment_blobs` 全局只存一份原件，`PickedImageFileDto` 零 Base64 返回，输入舱与历史气泡预览方向和尺寸与原件一致；会话 A 提交同哈希旧图后会话 B 暂存同图再并发删/回退会话 A，宽限期内原件保留不裂图，而普通未暂存会话删除仍即时回收；`send_message` 若遇到缺失 `BlobRef` 或按缩放后出站字节核算超限，必须在 `create_session`、落盘与 `StartRunAck` 前同步报错（零空会话残留、前端保留草稿正文与待发图片顺序）。
2. **多模型尺寸重生成、精确估算与超限保草稿**：
   - 给定同一长图先后切换默认模型（`2000px`）与高分模型（如 `claude-opus-4-7` `2576px`）发送，后端均从同一原件按目标规则生成完整发送副本；多图长对话缩放尺寸与 `context-manager` 估算输入完全一致（无已知规则回退 `1600`），整请求超张数或总编码字节直接拒绝报错且保留草稿与图片顺序。
3. **5 轮大图连续请求性能基准**：
   - 给定同一组大图连续请求 `5` 轮，在测试/PR 说明中记录出站编码耗时、峰值内存与磁盘占用基准，确认零持久衍生副本膨胀与可控内存峰值。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 单源字节上限与尺寸纯函数、`storage-sqlite` 宽限防误删/同图去重/`BlobRef` 校验、`tool-fs` 5 MiB 与 `agent-runtime` 20 MiB/5 轮压测基准及切换高分模型重生成全绿 | `cargo test -p agent-core -p storage-sqlite -p tool-fs -p context-manager -p agent-runtime -- --nocapture` |
| A2 | `runtime-dto --features ts-export`、`bun run ipc:check`、`src-tauri` 集成契约、前端无 Canvas 缩放单测与全仓门禁通过 | `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `cargo test -p zach-agent`; `bun run test`; `bun run typecheck`; `python harness/bin/hx.py gate` |

## 设计要点

- 选图与拖放改传 `BlobRef { sha256 }` 后彻底消除前端 20 MiB 原图先读回 JS 再随 `send_message` 重复回传 Rust 的双倍 IPC 开销；仅剪贴板粘贴因内存无磁盘路径而保留 `Inline` 原字节上传并统一入库去重。

## 待澄清

无。
