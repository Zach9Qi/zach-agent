---
status: active
updated: 2026-12-13
---

# 执行计划：极简 SHA-256 单轨去重图片链路重构

## 目标与完成标准

按 [ADR-0031](../../architecture/adr/0031-minimal-dedup-image-pipeline.md) 完成图片链路彻底瘦身并取代 ADR-0030：
1. 精简回退 `#255`（原 T-134）与 `#254`（原 T-133）引入的后端同轮快照、水化缓存、离散压小、服务端缩放/预算与流前图片降级循环，卸载 `image` crate，恢复固定 `IMAGE_TOKEN_ESTIMATE = 1600` 与轻量单文件 `image_hydration.rs`；保留 `#253` 前端 EXIF 方向缩放。
2. 所有来源图片按 SHA-256 单轨去重存入 `attachments/{sha256}.{ext}`，SQLite 升至 Schema v13（删库重建、无 `origin`/`seq_no`/`filename`/`attachment_seq_counter`）。
3. 移除跨轮 `#N` 引用与 `reattached`，单条用户消息内 1-based `[Image 1]` 锚点水化，保留视觉守卫、三协议编码与 `micro_prune`。
4. 落地 `attachment://` 协议与原生 `onDragDropEvent` + `read_image_files`，淘汰 `get_attachment_data`、`watch_image_drops`、`DetailOpenProvider` 与前端 Base64 缓存池，输入舱/气泡/工具详情去文件名与冗余标签并共用灯箱。
5. 全波次合入后将 ADR-0030 标记为 `superseded`、ADR-0031 标记为 `accepted`，并将本计划移至 `docs/exec-plans/completed/`。

## 任务拆分

| 任务 | 依赖 | 风险 | 状态 |
|---|---|---|---|
| [T-135](../../specs/T-135-revert-image-snapshot-cache-and-tiers.md) 精简回退同轮快照、跨步水化缓存与两档离散压小 | - | high | todo |
| [T-136](../../specs/T-136-revert-image-budget-scaling-and-fallback.md) 精简回退服务端缩放、预算、流前降级循环与按尺寸估算 | T-135 | high | todo |
| [T-137](../../specs/T-137-ui-remove-cross-turn-refs-and-filename-labels.md) 前端前置减负：移除跨轮 `#N` 引用与标签，保留 EXIF 缩放 | - | medium | todo |
| [T-138](../../specs/T-138-attachment-protocol-and-minimal-drag-drop.md) `attachment://` 受控协议、原生 `onDragDropEvent` 与 `read_image_files` | - | high | todo |
| [T-139](../../specs/T-139-single-track-tool-images-and-timeline-view.md) 工具读图单轨外置、`image_intake` 瘦身与工具详情直连 `attachment://` | T-136, T-138 | high | todo |
| [T-140](../../specs/T-140-runtime-per-message-image-hydration.md) 运行时移除跨轮回注与单条消息局部编号精准水化 | T-137, T-139 | high | todo |
| [T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md) `ImageRef` 增补 `sha256`、淘汰 `get_attachment_data` 与切流 `attachment://` | T-137, T-138, T-139, T-140 | high | todo |
| [T-142](../../specs/T-142-schema-v13-dedup-storage-and-filename-removal.md) SQLite Schema v13、`ImageRef` 删旧字段、`Storage` SPI 收口与去 `filename` | T-141 | high | todo |

## 决策日志

- 2026-12-13：因 `origin/main` 合入 `#253`、`#254`（占 T-133）、`#255`（占 T-134），重排为 8 个正交纵切波次 `T-135`～`T-142`：先以 `T-135`、`T-136` 逆序净拆 `#255`、`#254`，再依次推进极简重构；其中 `T-136` 删除红区文件 `crates/agent-core/tests/image_fallback_loop.rs` 按 `harness/test-waivers.json` 登记 4 个测试函数并交由人类合并。
- 2026-12-13：保留 `#253` 中前端 Canvas `naturalWidth`/`naturalHeight` EXIF 方向缩放；重编码后缀同步与缓存淘汰重拉分别随 64 项缓存池淘汰（`T-141`）与全链路去 `filename`（`T-142`）收口清理。
- 2026-12-13：`attachmentUrl`（带非桌面与 `convertFileSrc` 存在性守卫）移至首个消费波 `T-139` 导出，`DetailOpenProvider` 与 `image_intake.rs` 分别随 `ToolAttachmentPreview` 和 `LocalFile` 退场于 `T-139` 同步删除，`formatAttachmentBytes` 在 `T-137` 与 `T-139`/`T-141` 双向收口；`ContentBlock::ImageRef` 于 `T-141` 先补 `#[serde(default)] sha256` 再于 `T-142` 随 Schema v13 删旧字段；图片空文本首轮新会话标题统一兜底 `"图片消息"`。

## 进展

待 `T-135`、`T-137`、`T-138` 起按依赖推进；完成后更新 ADR-0030 为 `superseded`、ADR-0031 为 `accepted`，并将本计划移至 `docs/exec-plans/completed/`。
