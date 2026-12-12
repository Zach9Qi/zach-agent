---
status: active
updated: 2026-12-13
---

# 多张图片精确指代、分层保留生命周期与 Quiet Precision 多模态交互执行计划

## 目标与完成标准

按 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 落地多图附件完整纵切能力，使单会话内图片拥有唯一递增 `#N` 编号与原子用户轮落盘、SHA-256 去重与 4 重防膨胀清理、摘要与持久化跨压缩按需回注、非视觉模型守卫与降级、宿主受控读图安全边界，以及符合 [设计规范](../../design/README.md) 的多模态输入与双向引用灯箱界面。

完成标准：
1. `T-122`、`T-123`、`T-124`、`T-125` 全部达到各自规格验收标准且合并回 `main`。
2. `python harness/bin/hx.py gate`、目标集成测试、`bun run catalog:check`、`bun run ipc:check` 与 `design-guard` 全绿。
3. 单 PR 严格控制在生产代码 `<= 800` 行、含测试 `<= 1,500` 行、变更文件 `<= 25` 个内。

## 任务拆分（3 波次，Wave 1 双线并行）

| 波次 | 任务 | 风险 | 依赖 | PR 重点与边界（互不相交） |
|---|---|---|---|---|
| Wave 1A（并行） | [T-122](../../specs/T-122-image-storage-and-lifecycle.md) | high | - | `agent-core` 纯 Rust 图像校验/文件名清洗/默认实现 `Storage` SPI、`tool-fs` 复用常量、`storage-sqlite` Schema v11 原子落盘与 4 重清理、`InMemoryStorage` 对拍 |
| Wave 1B（并行） | [T-123](../../specs/T-123-vision-catalog-and-retention-config.md) | high | - | `runtime-config` `attachmentRetentionDays` 单字段容错、`runtime-dto`/`runtime-config`/`scripts` `supportsVision` 目录同步（含 `is_empty()` 与零 `null`）及 `ipc-provider.generated.ts` |
| Wave 2 | [T-124](../../specs/T-124-image-anchoring-rehydration-and-ipc.md) | high | T-122, T-123 | `agent-core` `ContentBlock::ImageRef` 与 `pre_persisted_user_seq`、`context-manager` 摘要与 `#N` 转录、三协议 fail-closed、`ImageHydrationHook` 与持久化跨压缩回注、纯图发送与非视觉守卫、受控读图 `image_intake.rs`、4 项受控 IPC（40 命令）与 `ts-rs` |
| Wave 3 | [T-125](../../specs/T-125-chat-image-composer-and-reference-ui.md) | medium | T-124 | 前端 Canvas 缩放、粘贴/拖放 `Channel`/选图、纯图发送、缩略图条、`@`/`#` 候选浮层、分区对比度 `#N` 芯片（跳过代码块）双向联动与 `Dialog` 灯箱、设置页保留期 `Select` |

## 决策日志

- **2026-12-12（立项与 R1/R2 收敛）**：确认会话级单调 `#N` 编号、三协议交错锚点与零前缀扰动、前端 Canvas `<= 2048px` + `agent-core` 纯 Rust 校验、宿主受控 `pick_image_files` + `watch_image_drops`（`Channel`，零路径跨 IPC 且不启用 `core:event:*`）、单事务原子落盘与 `UserMessagePersisted` 发射、结构化 `referencedAttachmentIds` 持久化回注 `ImageRef(reattached: true)` 与用户气泡芯片分区对比度。
- **2026-12-13（同步 `origin/main` PR #228、避开并发会话编号并拆分 Wave 1 并行）**：主线合并 `T-119`（`CURRENT_SCHEMA_VERSION = 10`）且本地并发会话已占用 `T-120`、`T-121`，故本计划同步将 SQLite 附件 Schema 顺延至 `v11`，将底座拆分为零文件冲突的 `T-122`（存储与图像校验）与 `T-123`（视觉目录与保留期设置）以独立 `git worktree` 双会话并行推进，后续为 `T-124`（运行期水化与 IPC）与 `T-125`（前端交互切片）。

## 进展

- **2026-12-13**：完成主线同步、`v11` 顺延与 Wave 1 并行拆分，拉起 `T-122` 与 `T-123` 两个独立工作树与会话并行实施。
