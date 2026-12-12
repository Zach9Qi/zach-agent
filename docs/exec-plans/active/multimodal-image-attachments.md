---
status: active
updated: 2026-12-12
---

# 多张图片精确指代、分层保留生命周期与 Quiet Precision 多模态交互执行计划

## 目标与完成标准

按 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 落地多图附件完整纵切能力，使单会话内图片拥有唯一递增 `#N` 编号、SHA-256 去重落盘与 4 重防膨胀清理、压缩摘要与显式 `#N` 按需回注、非视觉模型守卫与降级，以及符合 [设计规范](../../design/README.md) 的多模态输入与双向引用灯箱界面。

完成标准：
1. `T-119`、`T-120`、`T-121` 全部达到各自规格验收标准且合并回 `main`。
2. `python harness/bin/hx.py gate`、目标集成测试、`bun run catalog:check`、`bun run ipc:check` 与 `design-guard` 全绿。
3. 单 PR 严格控制在生产代码 `<= 800` 行、含测试 `<= 1,500` 行、变更文件 `<= 25` 个内。

## 任务拆分

| 顺序 | 任务 | 风险 | 依赖 | PR 重点与边界 |
|---|---|---|---|---|
| 1 | [T-119](../../specs/T-119-image-storage-lifecycle-and-vision-catalog.md) | high | - | `agent-core` 图像字节校验/Storage SPI、`storage-sqlite` Schema v10 与 4 重清理、`InMemoryStorage` 对齐、`runtime-config`/`runtime-dto` 设置与 `supportsVision` 目录生成 |
| 2 | [T-120](../../specs/T-120-image-anchoring-rehydration-and-ipc.md) | high | T-119 | `agent-core` `ContentBlock::ImageRef`、`context-manager` 摘要与 `#N` 转录、三协议 `ImageRef` fail-closed、`ImageHydrationHook`（交错锚点/跨压缩回注/非视觉降级）、`send_message` 与投影接线、3 项 IPC 命令与 `ts-rs` 契约 |
| 3 | [T-121](../../specs/T-121-chat-image-composer-and-reference-ui.md) | medium | T-120 | 前端 Canvas 缩放、粘贴/拖拽/选图、缩略图条、`@`/`#` 候选浮层、气泡 `#N` 芯片双向联动与 `Dialog` 灯箱、设置页保留期 `Select` |

## 决策日志

- **2026-12-12**：确认会话级单调 `#N` 编号跨轮递增；三协议采用 `[Image #N | filename: <name>]` + `Image` 交错锚点与低水位零前缀扰动；前端 Canvas `<= 2048px` 缩放 + `agent-core` 纯 Rust 魔数/头解析（`5 MiB` / 单轮 `10` 张）；Schema 直接从 `v9` 升至 `v10` 不做兼容迁移；不修改 [patterns.md](../../design/patterns.md)（已近 18,000 字符上限），界面契约落入 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [T-121](../../specs/T-121-chat-image-composer-and-reference-ui.md)。

## 进展

- **2026-12-12**：完成 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 `T-119`～`T-121` 高风险契约立项，待依次执行实现。
