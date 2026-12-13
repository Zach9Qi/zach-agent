---
status: active
updated: 2026-12-13
---

# 执行计划：极简 SHA-256 单轨去重图片链路重构

## 目标与完成标准

按 [ADR-0031](../../architecture/adr/0031-minimal-dedup-image-pipeline.md) 落地“导入保存原件 + 发送前按需最小处理”极简单轨方案并取代 ADR-0030：
1. 清理 `#255` 同轮快照、64 MiB 水化缓存、两档离散压小与 `#254` 流前自动重试循环及历史图静默淘汰；保留最小 `image` crate 与按需 fast-path/EXIF/透明度/GIF 静态化，将目标发送尺寸纯函数收口至 `agent-core` 并与 `context-manager` 估算共享（缺尺寸/未知规则回退 `1600`）。
2. 所有来源原始字节按 SHA-256 精确去重存入 `attachments/{sha256}.{ext}`，用户原件 `20 MiB`、工具 `read` `5 MiB`、发送副本默认 `<= 5 MiB`，文件选择/拖放直接入库零大图往返，移除前端 Canvas 缩放重编。
3. SQLite 升至 Schema v13（删库重建、无 `origin`/`seq_no`/`filename`/`attachment_seq_counter`）；单条用户消息内 1-based `[Image 1]` 锚点水化；落地 `attachment://` 协议与原生 `onDragDropEvent` + `read_image_files`，淘汰 `get_attachment_data`、`watch_image_drops`、`DetailOpenProvider` 与 64 项缓存池。
4. 全波次合入且验证全部 4 项端到端场景与 5 轮压测基准后，将 ADR-0030 标为 `superseded`、ADR-0031 标为 `accepted`，并将本计划移至 `docs/exec-plans/completed/`。

## 任务拆分

| 任务 | 依赖 | 风险 | 状态 |
|---|---|---|---|
| [T-135](../../specs/T-135-revert-image-snapshot-cache-and-tiers.md) 精简回退同轮快照、跨步水化缓存与两档离散压小 | - | high | todo |
| [T-136](../../specs/T-136-revert-image-budget-scaling-and-fallback.md) 清除流前重试与静默淘汰，收敛按需发送处理与统一估算尺寸 | T-135 | high | todo |
| [T-137](../../specs/T-137-ui-remove-cross-turn-refs-and-filename-labels.md) 前端前置减负：移除跨轮 `#N` 引用与标签，暂留 EXIF 缩放 | - | medium | todo |
| [T-138](../../specs/T-138-attachment-protocol-and-minimal-drag-drop.md) `attachment://` 受控协议、原生 `onDragDropEvent` 与 `read_image_files` | - | high | todo |
| [T-139](../../specs/T-139-single-track-tool-images-and-timeline-view.md) 工具读图单轨外置、`image_intake` 瘦身与工具详情直连 `attachment://` | T-136, T-138 | high | todo |
| [T-140](../../specs/T-140-runtime-per-message-image-hydration.md) 运行时移除跨轮回注与单条消息局部编号精准水化 | T-137, T-139 | high | todo |
| [T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md) `ImageRef` 增补 `sha256`、淘汰 `get_attachment_data` 与切流 `attachment://` | T-137, T-138, T-139, T-140 | high | todo |
| [T-142](../../specs/T-142-schema-v13-dedup-storage-and-filename-removal.md) SQLite Schema v13、`ImageRef` 删旧字段、`Storage` SPI 收口与去 `filename` | T-141 | high | todo |
| [T-143](../../specs/T-143-raw-blob-intake-and-final-validation.md) 原件直入库零大图往返、20 MiB 契约、移除前端缩放与验证收尾 | T-142 | high | todo |

## 决策日志

- 2026-12-13：结合《ADR-0031 评审意见书》重排为 `T-135`～`T-143`（9 波次）：不再先删后建地卸载 `image` 依赖与退回固定 `1600`，而是在 `T-136` 直接清理流前重试循环与历史图静默淘汰、保留最小 `image` crate 并收口统一发送尺寸计算至 `agent-core`；在 `T-143` 落地用户原件 `20 MiB` 直入库、移除前端 Canvas 缩放重编并执行 4 项端到端验证及 5 轮性能基线记录。
- 2026-12-13：完整保留此前经审查修正的跨波次守卫细节（`desktop-harness.test.helper.ts`、`attachmentUrl` 安全守卫与 `DetailOpenProvider` 移除、`[Image 1]`、`prep.rs::build_user_attachment_message`、先补 `#[serde(default)] sha256` 再随 Schema v13 删旧字段等）。

## 进展

待 `T-135`、`T-137`、`T-138` 起按依赖推进；`T-143` 收尾归档本计划并切换 ADR 状态。
