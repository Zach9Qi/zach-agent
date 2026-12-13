---
status: active
updated: 2026-12-13
---

# 多张图片精确指代、统一外置存储与工具读图全链路执行计划

## 目标与完成标准

按修订版 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 完成多模态图片存储、工具读图安全校验、全链路水化、OpenAI 工具图片编码、第 1 层微裁剪与三级静默清理闭环，在保留用户上传图既有交互能力的同时，彻底消除 SQLite/IPC Base64 膨胀与保留期墓碑包袱。

完成标准：
1. 第一阶段（`T-122`～`T-125`）与第二阶段（`T-129`～`T-131`）全部任务达到各自规格验收标准且合并回 `main`。
2. `python harness/bin/hx.py gate`、目标集成测试、`bun run ipc:check` 与 `design-guard` 全绿。
3. 单 PR 控制生产代码 `<= 800` 行、总 diff `<= 1,500` 行、变更文件 `<= 30` 个。

## 第一阶段（已完成）

| 波次 | 任务 | 风险 | 依赖 | 状态 |
|---|---|---|---|---|
| Wave 1A | [T-122](../../specs/T-122-image-storage-and-lifecycle.md) | high | - | done |
| Wave 1B | [T-123](../../specs/T-123-vision-catalog-and-retention-config.md) | high | - | done |
| Wave 2 | [T-124](../../specs/T-124-image-anchoring-rehydration-and-ipc.md) | high | T-122, T-123 | done |
| Wave 3 | [T-125](../../specs/T-125-chat-image-composer-and-reference-ui.md) | medium | T-124 | done |

## 第二阶段（架构收敛重构）

| 波次 | 任务 | 风险 | 依赖 | PR 重点与边界 |
|---|---|---|---|---|
| Wave 4 | [T-129](../../specs/T-129-unified-media-storage-and-safe-tool-read.md) | high | - | `agent-core` `ToolImageRef`/二态 `AttachmentContent`/工具 Base64 自动外置、`tool-fs/src/read.rs` 魔数宽高校验输出 `LocalFile`、`storage-sqlite` Schema v12（统一 `origin`、禁存 Base64、先 `tool` 后 `user` 500 MiB LRU、Mark-and-Sweep）与 `InMemoryStorage` 对拍 |
| Wave 5 | [T-130](../../specs/T-130-tool-image-hydration-openai-and-micro-prune.md) | high | T-129 | `ImageHydrationHook` 覆盖 User+Tool（含 `LocalFile` 安全复读与非视觉降级）、`provider-openai-responses` 与 `provider-openai-chat` 工具图编码、三协议 `ImageRef` fail-closed、`context-manager` `micro_prune` 旧工具图裁剪与估算水位一致性 |
| Wave 6 | [T-131](../../specs/T-131-remove-retention-ttl-ipc-zero-base64.md) | high | T-130 | 移除 `attachmentRetentionDays`/`set_attachment_retention_days`/`expiredAtMs`/`Expired` 与 `ToolOutputDto` `Base64`（40 -> 39 命令）、`get_attachment_data` 与历史投影支持 LRU 清理态、前端移除保留期设置并适配缺失降级态与时间轴图片元信息 |

## 决策日志

- **2026-12-13（第二阶段立项收敛）**：在保留用户图 `#N`、锚点、回注与受控选图/拖放基础上，剔除按天 TTL、`expired_at_ms` 墓碑与设置页开关；Schema 升至 `v12` 引入 `sessions.attachment_seq_counter` 与 `session_attachments.origin`；严禁 Base64 落盘 SQLite 与跨 `ToolOutputDto`；将整个架构改造拆为互相正交的三份 `high` 规格依次实施并按分级送审合并。
