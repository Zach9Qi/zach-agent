---
status: todo
updated: 2026-12-13
task: T-131
---

# T-131：移除保留期配置与 IPC 墓碑、`ToolOutputDto` 零 Base64 及前端缺失态适配

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 与 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md)；前置依赖 [T-130](T-130-tool-image-hydration-openai-and-micro-prune.md)。

## 目标

清理按天 TTL 与设置页保留期开关，将 IPC 命令集收敛至 39 项并使 `AttachmentDataDto` 二态化、彻底禁止 `ToolOutputDto` 携带 Base64，同时适配历史气泡缺失降级展示、灯箱提示与时间轴 `read` 图片元信息预览。

## 范围

- 做：
  - `runtime-config`：移除 `attachmentRetentionDays` 及默认常量 `DEFAULT_ATTACHMENT_RETENTION_DAYS`/`MAX_ATTACHMENT_RETENTION_DAYS`、`validate_attachment_retention_days` 与加载容错字段处理。
  - `runtime-dto`：移除 `SetAttachmentRetentionDaysInput`、`RuntimeStatusDto.attachment_retention_days`、`SessionAttachmentDto.expired_at_ms`；`AttachmentDataStatusDto` 简化为二态（`Active` | `Missing`）；`ImageSourceDto` 移除 `Base64` 仅保留 `Url`，新增 `ToolImageRefDto` 与 `ToolResultContentDto::ImageRef`，确保 `ToolOutputDto` 零 Base64 跨 IPC；更新 `tests/dto_contract.rs` 并运行 `bun run ipc:sync`。
  - `agent-runtime`：移除 `set_attachment_retention_days` 与 `RuntimeStatusDto` 保留天数字段；`get_attachment_data` 当 `load_attachment` 返回 `None` 时核对会话历史消息中是否确含该 `attachment_id`，命中已 LRU 清理附件返回 `{ status: "missing" }`，跨会话越权或未知 ID 仍返回 `InvalidInput`；`session_projection.rs` 在 `session_attachments` 被 LRU 删除后直接从用户 `ImageRef` 元信息重建 `SessionAttachmentDto`。
  - `src-tauri`：移除 `set_attachment_retention_days` 命令、自动生成权限文件、ACL 与配置契约（40 -> 39 命令），同步 `build.rs`、`commands.rs`、`lib.rs`、`capabilities/default.json`、`config_contract.rs`、`ipc_contract/` 及 `session-ipc-golden.json`。
  - `src/` 前端适配：移除 `AttachmentRetentionGroup.tsx` 及 `SettingsView.tsx`、`settings-index.ts`、`services/settings.ts`、`use-runtime-settings.ts` 与 `tauri-mock` 相关条目；移除前端 `expiredAtMs` 分支，改为根据 `getAttachmentData` 二态缓存统一渲染“本地图片已清理或缺失”降级占位与灯箱提示；更新 `tool-output-parsers.ts`、`tool-result-views.tsx` 与 `step-format.ts` 适配无 Base64 的 `image_ref` 元信息（`attachment` 变体支持按需经 `getAttachmentData` 懒加载预览）。
- 不做：
  - 不修改存储 Schema 与核心水化逻辑（已在 [T-129](T-129-unified-media-storage-and-safe-tool-read.md) 与 [T-130](T-130-tool-image-hydration-openai-and-micro-prune.md) 完成）。
  - 不改变现有工作台三栏布局与视觉 Token 体系。

## 行为规格

1. **配置、IPC 与 `ToolOutputDto` 零 Base64 契约**：
   - `runtime-config` 不再序列化或校验 `attachmentRetentionDays`；Tauri 命令白名单收缩为 39 项；`AttachmentDataStatus` 仅含 `"active" | "missing"`，`SessionAttachmentDto` 不再含 `expiredAtMs`。
   - `ToolOutputDto` 在类型层面不含任何 `Base64` 载荷；`ToolResultContentDto::ImageRef` 仅传轻量元信息/引用。
2. **LRU 清理后的历史气泡重建与跨会话鉴权**：
   - 历史消息里的非回注 `ImageRef` 即使已被 LRU 从 `session_attachments` 删除，`get_session_detail` 仍重建对应 `SessionAttachmentDto`；`get_attachment_data` 校验属于该会话历史后返回 `{ status: "missing" }`，非本会话或虚假 ID 返回 `InvalidInput`。
3. **前端缺失降级态与工具图片展示**：
   - 移除设置页保留期分组后无死导出、死索引或死 mock 路由；
   - 历史气泡与灯箱在 `status === "missing"` 时展示“已清理或缺失”降级态；`ReadDetailView` 与 `formatToolOutput` 清晰展示 `image_ref` 的路径、MIME、尺寸与体积。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `runtime-config`、`runtime-dto --features ts-export` 与 `bun run ipc:check`（6 份生成文件零漂移且零 `null`）通过 | `cargo test -p runtime-config`; `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check` |
| A2 | `agent-runtime`、`config_contract`（39 命令）与 `ipc_contract`（含零 `Base64` / 二态 `AttachmentDataDto` / LRU 投影与鉴权）通过 | `cargo test -p agent-runtime`; `cargo test -p zach-agent --test integration config_contract`; `cargo test -p zach-agent --test integration ipc_contract` |
| A3 | 前端单测、TypeScript 类型检查、ESLint（含 `design-guard`）与全仓门禁全绿 | `bun run test`; `bun run typecheck`; `bun run lint`; `python harness/bin/hx.py gate` |
| A4 | 内置浏览器亮/暗双模式核对设置页移除保留期分组、缺失降级气泡/灯箱及 `read` 图片元信息展示符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 内置浏览器亮/暗双模式核验 |

## 设计要点

- 删除 `AttachmentRetentionGroup.tsx` 后须确保 `SettingsView.tsx`、`settings-index.ts` 与测试夹具零残留引用或死样式。
- `ToolImageRefDto::LocalFile` 仅透传 `displayPath`（工作区相对路径或规范展示路径）及尺寸/MIME/字节数，避免不必要地透传内部底层字段。

## 待澄清

无。
