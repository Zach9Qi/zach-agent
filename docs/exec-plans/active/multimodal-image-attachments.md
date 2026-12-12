---
status: active
updated: 2026-12-12
---

# 多张图片精确指代、分层保留生命周期与 Quiet Precision 多模态交互执行计划

## 目标与完成标准

按 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 落地多图附件完整纵切能力，使单会话内图片拥有唯一递增 `#N` 编号与原子用户轮落盘、SHA-256 去重与 4 重防膨胀清理、摘要与持久化跨压缩按需回注、非视觉模型守卫与降级、宿主受控读图安全边界，以及符合 [设计规范](../../design/README.md) 的多模态输入与双向引用灯箱界面。

完成标准：
1. `T-119`、`T-120`、`T-121` 全部达到各自规格验收标准且合并回 `main`。
2. `python harness/bin/hx.py gate`、目标集成测试、`bun run catalog:check`、`bun run ipc:check` 与 `design-guard` 全绿。
3. 单 PR 严格控制在生产代码 `<= 800` 行、含测试 `<= 1,500` 行、变更文件 `<= 25` 个内。

## 任务拆分

| 顺序 | 任务 | 风险 | 依赖 | PR 重点与边界 |
|---|---|---|---|---|
| 1 | [T-119](../../specs/T-119-image-storage-lifecycle-and-vision-catalog.md) | high | - | `agent-core` 图像校验/文件名清洗/默认实现 `Storage` SPI、`storage-sqlite` Schema v10 原子落盘与 4 重清理、`InMemoryStorage` 对拍、`runtime-config`/`runtime-dto` 保留期容错与 `supportsVision` 目录生成 |
| 2 | [T-120](../../specs/T-120-image-anchoring-rehydration-and-ipc.md) | high | T-119 | `agent-core` `ContentBlock::ImageRef` 与 `pre_persisted_user_seq`、`context-manager` 摘要与 `#N` 转录、三协议 fail-closed、`ImageHydrationHook` 与持久化跨压缩回注、纯图发送与非视觉守卫、4 项受控 IPC（40 命令）与 `ts-rs` 契约 |
| 3 | [T-121](../../specs/T-121-chat-image-composer-and-reference-ui.md) | medium | T-120 | 前端 Canvas 缩放、粘贴/宿主受控拖拽与选图、纯图发送、缩略图条、`@`/`#` 候选浮层、分区对比度 `#N` 芯片（跳过代码块）双向联动与 `Dialog` 灯箱、设置页保留期 `Select` |

## 决策日志

- **2026-12-12（立项）**：确认会话级单调 `#N` 编号；三协议采用交错锚点与低水位零前缀扰动；前端 Canvas `<= 2048px` 缩放 + `agent-core` 纯 Rust 魔数/头解析（存储上限 `5 MiB` / 单轮 `10` 张）；Schema 直接由 `v9` 升至 `v10` 不做兼容迁移；不修改 [patterns.md](../../design/patterns.md)（已近 18,000 字符上限）。
- **2026-12-12（R1 审查收敛）**：取消任意路径 `read_image_file(path)`，改用宿主受控读图（40 命令，防跨工作区读图与 Windows UNC/SMB 泄漏）；用户消息与附件改单事务原子落盘（空会话 `seq = 0`，`TurnRequest.pre_persisted_user_seq`）消除取消/崩溃孤儿领养；跨压缩回注仅凭结构化 `referencedAttachmentIds` 并持久化为 `ImageRef(reattached: true)` 保预算与缓存前缀；补齐纯图发送、输出零 JSON `null`、`ModelOverride::is_empty`、文件名清洗与用户气泡芯片对比度。
- **2026-12-12（R2 审查收敛）**：原生拖放改用 `watch_image_drops`（`tauri::ipc::Channel<ImageDropEventDto>`，对齐 `terminal_watch_status`，避开被 ACL 禁用的 `core:event:*`/`onDragDropEvent` 且零路径跨 IPC）；`persist_user_message_with_attachments` 回调改 `'static`、明示返回 `(StoredMessage, Vec<SessionAttachmentRecord>)` 且与 `messages.rs` 对称不做额外脱敏；`init_turn_state` 处理 `pre_persisted_user_seq` 时照常发射 `AgentEvent::UserMessagePersisted`；受控读图沙箱校验下沉 `agent-runtime/src/runtime/image_intake.rs`，`src-tauri` 保持薄桥接。

## 进展

- **2026-12-12**：完成 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 `T-119`～`T-121` 两轮高风险审查及全部缺陷收敛，提请人类审阅合并。
