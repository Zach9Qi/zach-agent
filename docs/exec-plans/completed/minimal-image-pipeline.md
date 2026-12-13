---
status: done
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
| [T-135](../../specs/T-135-revert-image-snapshot-cache-and-tiers.md) 精简回退同轮快照、跨步水化缓存与两档离散压小 | - | high | done |
| [T-136](../../specs/T-136-revert-image-budget-scaling-and-fallback.md) 清除流前重试与静默淘汰，收敛按需发送处理与统一估算尺寸 | T-135 | high | done |
| [T-137](../../specs/T-137-ui-remove-cross-turn-refs-and-filename-labels.md) 前端前置减负：移除跨轮 `#N` 引用与标签，暂留 EXIF 缩放 | - | medium | done |
| [T-138](../../specs/T-138-attachment-protocol-and-minimal-drag-drop.md) `attachment://` 受控协议、原生 `onDragDropEvent` 与 `read_image_files` | - | high | done |
| [T-139](../../specs/T-139-single-track-tool-images-and-timeline-view.md) 工具读图单轨外置、`image_intake` 瘦身与工具详情直连 `attachment://` | T-136, T-138 | high | done |
| [T-140](../../specs/T-140-runtime-per-message-image-hydration.md) 运行时移除跨轮回注与单条消息局部编号精准水化 | T-137, T-139 | high | done |
| [T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md) `ImageRef` 增补 `sha256`、淘汰 `get_attachment_data` 与切流 `attachment://` | T-137, T-138, T-139, T-140 | high | done |
| [T-142](../../specs/T-142-schema-v13-dedup-storage-and-filename-removal.md) SQLite Schema v13、`ImageRef` 删旧字段、`Storage` SPI 收口与去 `filename` | T-141 | high | done |
| [T-143](../../specs/T-143-raw-blob-intake-and-final-validation.md) 原件直入库零大图往返、20 MiB 契约、移除前端缩放与验证收尾 | T-142 | high | done |

## 决策日志

- 2026-12-13：结合《ADR-0031 评审意见书》重排为 `T-135`～`T-143`（9 波次）：不再先删后建地卸载 `image` 依赖与退回固定 `1600`，而是在 `T-136` 直接清理流前重试循环与历史图静默淘汰、保留最小 `image` crate 并收口统一发送尺寸计算至 `agent-core`；在 `T-143` 落地用户原件 `20 MiB` 直入库、移除前端 Canvas 缩放重编并执行 4 项端到端验证及 5 轮性能基线记录。
- 2026-12-13：完整保留此前经审查修正的跨波次守卫细节（`desktop-harness.test.helper.ts`、`attachmentUrl` 安全守卫与 `DetailOpenProvider` 移除、`[Image 1]`、`prep.rs::build_user_attachment_message`、先补 `#[serde(default)] sha256` 再随 Schema v13 删旧字段等）。

## 进展

`T-135`～`T-143` 已全部完成并归档：
- 4 项端到端场景均已通过自动化集成测试验证：`1080×10000` 长 PNG 上传与 `read` 工具全局仅存一份原件且预览比例一致；同一原图在默认 `2000px` 与 `claude-opus-4-7`（`2576px`）间切换时均从存储原件重生成完整画面；多图长对话缩放尺寸与 `context-manager` 估算对齐、未知规则回退 `1600`，整请求超限同步拒收且前端保留草稿正文与待发图片顺序。
- **5 轮连续大图请求性能基准实测（Windows debug 构建）**：
  - 独立运行时基准（`e2e_scenario4_five_round_large_image_benchmark`，3 张大图共 `16,519,290 B` / `15.75 MiB`，含 `1080×10000`、`2400×1800`、`2200×1600` PNG；首次预暂存 `intake_ms = 407.17 ms`；测试前基线 `WorkingSet64 = 61.55 MiB`，`PeakWorkingSet64 = 63.34 MiB`）：
    - Round 1（请求含 3 图）：耗时 `3718.36 ms`，`WorkingSet64 = 64.92 MiB`，`PeakWorkingSet64 = 129.32 MiB`
    - Round 2（累计 6 图）：耗时 `3847.81 ms`，`WorkingSet64 = 69.54 MiB`，`PeakWorkingSet64 = 132.35 MiB`
    - Round 3（累计 9 图）：耗时 `3784.81 ms`，`WorkingSet64 = 76.55 MiB`，`PeakWorkingSet64 = 137.06 MiB`
    - Round 4（累计 12 图）：耗时 `3835.39 ms`，`WorkingSet64 = 85.83 MiB`，`PeakWorkingSet64 = 144.01 MiB`
    - Round 5（累计 15 图）：耗时 `3838.57 ms`，`WorkingSet64 = 97.66 MiB`，`PeakWorkingSet64 = 153.40 MiB`
  - SQLite 磁盘持久化 5 轮基准（`schema_v13_five_round_large_image_dedup_keeps_exact_single_disk_copy`，3 张大图共 `5,700,000 B` / `5.44 MiB`）：
    - Round 1..5 `BlobRef` 入库耗时分别为 `0.74 ms`、`0.56 ms`、`0.50 ms`、`0.45 ms`、`0.46 ms`；5 轮全过程中 `attachments/` 目录始终仅存 `3` 个原件文件、`5,700,000 B`（`1.00x` 原始字节），零衍生缩略图或缓存副本写入磁盘。
