---
status: active
updated: 2026-12-13
---

# 执行计划：极简 SHA-256 单轨去重图片链路重构

## 目标与完成标准

按 [ADR-0031](../../architecture/adr/0031-minimal-dedup-image-pipeline.md) 完成图片链路彻底瘦身并取代 ADR-0030：
1. 所有来源图片按 SHA-256 单轨去重存入 `attachments/{sha256}.{ext}`，SQLite 升至 Schema v13（删库重建、无 `origin`/`seq_no`/`filename`/`attachment_seq_counter`）。
2. 移除跨轮 `#N` 引用体系与 `reattached` 回注，单条用户消息内 1-based `[Image 1]` 锚点水化，保留视觉守卫、三协议编码与 `micro_prune`。
3. 落地 Tauri `attachment://` 自定义受控协议与原生 `onDragDropEvent` + `read_image_files`，淘汰 `get_attachment_data`、`watch_image_drops`、`DetailOpenProvider` 与前端 Base64 缓存池。
4. 输入舱、气泡与 `read` 工具详情改为无文件名/无标签堆砌的极简缩略图与统一灯箱。
5. 每波 PR 独立编译并通过 `python harness/bin/hx.py gate`、`bun run ipc:check` 与单测；全波次合入后将 ADR-0030 标记为 `superseded`，ADR-0031 标记为 `accepted`。

## 任务拆分

| 任务 | 依赖 | 风险 | 状态 |
|---|---|---|---|
| [T-133](../../specs/T-133-ui-remove-cross-turn-refs-and-filename-labels.md) 前端前置减负：移除跨轮 `#N` 交互与重构极简预览/气泡 | - | medium | todo |
| [T-134](../../specs/T-134-attachment-protocol-and-minimal-drag-drop.md) `attachment://` 自定义协议与原生受控拖放替换 | - | high | todo |
| [T-135](../../specs/T-135-single-track-tool-images-and-timeline-view.md) 工具读图单轨外置、`image_intake` 瘦身与工具详情直连 `attachment://` | T-134 | high | todo |
| [T-136](../../specs/T-136-runtime-per-message-image-hydration.md) 运行时移除跨轮回注与单条消息 `[Image 1]` 精准水化 | T-133, T-135 | high | todo |
| [T-137](../../specs/T-137-attachment-url-cutover-and-drop-get-data.md) 全量切流 `attachment://`、淘汰 `get_attachment_data` 与前端缓存池 | T-133, T-134, T-135, T-136 | high | todo |
| [T-138](../../specs/T-138-schema-v13-dedup-storage-and-filename-removal.md) SQLite Schema v13、`ImageRef` 定稿、`Storage` SPI 收口与清除 `filename` | T-137 | high | todo |

## 决策日志

- 2026-12-13：将重构拆为 6 个严格递增的纵切 PR（T-133 纯 UI 先行解耦跨轮引用，T-134 先建 `attachment://` 与原生拖放，T-135 统一工具图轨并随 `LocalFile` 移除同步瘦身 `image_intake`，T-136 收口 `[Image N]` 水化，T-137 增补 `ImageRef.sha256` 完成 `attachment://` 切流并淘汰 `get_attachment_data`，T-138 落地 Schema v13、移除 `ImageRef` 旧字段与全链路 `filename`），保证每波不破坏 Schema v12 回退计数与安全单测、满足 PR 预算。
- 2026-12-13：彻底移除 `filename`（含 `ImageAttachmentInput`/`PickedImageFileDto`/`NewAttachment`/`SessionAttachmentDto`），图片首轮空文本会话标题固定回退 `"图片消息"`，避免无意义的跨层字符串清洗与传参。
- 2026-12-13：评估 `watch_image_drops` 私有通道 vs 原生 `getCurrentWebview().onDragDropEvent` + `read_image_files(paths)`，选择后者：仅放开最小只读 `core:event:allow-listen/allow-unlisten`，严格保持 `allow-emit*`/`default`/`*` 拒绝并在 `read_image_files` 内强校验受保护路径与图片魔数。

## 进展

待 `T-133` 起按序推进；完成后更新 ADR-0030 为 `superseded`、ADR-0031 为 `accepted`，并将本计划移至 `docs/exec-plans/completed/`。
