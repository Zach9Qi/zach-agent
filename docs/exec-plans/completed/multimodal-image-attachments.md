---
status: done
updated: 2026-12-13
---

# 多张图片精确指代、统一外置存储与工具读图全链路执行计划

## 目标与完成标准

按修订版 [ADR-0030](../../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 完成多模态图片存储、工具读图安全校验、全链路水化、OpenAI 工具图片编码、第 1 层微裁剪与三级静默清理闭环，在保留用户上传图既有交互能力的同时，彻底消除 SQLite/IPC Base64 膨胀与保留期墓碑包袱。

完成标准：
1. 第一阶段（`T-122`～`T-125`）、第二阶段（`T-129`～`T-131`）与收尾波（`T-132` 及配套 UI PR）全部任务达到各自规格验收标准且合并回 `main`。
2. `python harness/bin/hx.py gate`、目标集成测试、`bun run ipc:check` 与 `design-guard` 全绿。
3. 单 PR 控制生产代码 `<= 800` 行、总 diff `<= 1,500` 行，且每一波 PR 独立过门禁、不打断既有读图链路、不遗留失效假开关。

## 第一阶段（已完成）

| 波次 | 任务 | 风险 | 依赖 | 状态 |
|---|---|---|---|---|
| Wave 1A | [T-122](../../specs/T-122-image-storage-and-lifecycle.md) | high | - | done |
| Wave 1B | [T-123](../../specs/T-123-vision-catalog-and-retention-config.md) | high | - | done |
| Wave 2 | [T-124](../../specs/T-124-image-anchoring-rehydration-and-ipc.md) | high | T-122, T-123 | done |
| Wave 3 | [T-125](../../specs/T-125-chat-image-composer-and-reference-ui.md) | medium | T-124 | done |

## 第二阶段（正交三波架构收敛）

| 波次 | 任务 | 风险 | 依赖 | PR 重点与边界 |
|---|---|---|---|---|
| Wave 4 | [T-129](../../specs/T-129-tool-read-magic-openai-and-micro-prune.md) | high | - | `tool-fs/src/read.rs` 魔数/宽高校验防坏图毒化、`provider-openai-responses` 与 `provider-openai-chat` 工具返回图片编码、`context-manager` 第 1 层 `micro_prune` 旧工具图片裁剪与 `waterline` 水位校准 |
| Wave 5 | [T-130](../../specs/T-130-remove-retention-ttl-and-schema-v12.md) | high | T-129 | 端到端同步移除 `attachmentRetentionDays`/`set_attachment_retention_days`/`expired_at_ms`/`Expired`（40 -> 39 命令、前端移除 `AttachmentRetentionGroup` 并适配缺失态）、SQLite 升 Schema v12（`origin`、`attachment_seq_counter`、`persist_tool_attachment`、先 `tool` 后 `user` 500 MiB LRU、Mark-and-Sweep）与 `InMemoryStorage` 对拍 |
| Wave 6 | [T-131](../../specs/T-131-tool-image-externalization-hydration-zero-base64.md) | high | T-130 | 切换 `tool-fs` 输出 `LocalFile`、`tool_dispatch` 全路径（含取消/异常）外置工具 Base64、SQLite 禁存 Base64、`ImageHydrationHook` 覆盖 User+Tool（含相对 `protected_paths` 复核）、三协议 fail-closed、`context-manager` `ImageRef` 估算一致与 `ToolOutputDto` 零 Base64 |
| Wave 7 | [T-132](../../specs/T-132-adr0030-closure-guards.md) | high | T-131 | ADR 逐条审计后的收尾：相对 `display_path` 追加复核 `protected_paths`、微裁剪占位补字节数、原子用户附件拒 Base64、恢复常量唯一来源守卫与内存 LRU 对拍 |
| Wave 7b | `fix/timeline-tool-image-lazy-load`（`low` UI PR） | low | T-132 | 时间轴 `Attachment` 工具图首次展开才调用 `get_attachment_data`，收折时不预拉取 |

## 决策日志

- **2026-12-13（第二阶段正交重构拆分）**：调整三波顺序使每波 PR 独立过门禁且零中间态回退：Wave 4 先落地无 Schema 耦合的 `read` 魔数防线、OpenAI 工具图编码与 `micro_prune`；Wave 5 一次性同步移除配置/IPC/墓碑/设置 UI 并完成 Schema v12 统一媒体表；Wave 6 一次性打通 `LocalFile`、`tool_dispatch` 全路径外置、全链路水化、禁存 Base64 与 `ToolOutputDto` 零 Base64。
- **2026-12-13（ADR-0030 收尾审计）**：对照 ADR 逐条核对发现 4 处行为或守卫缺口（工作区切换后相对受保护规则漏检、微裁剪占位缺字节数、常量唯一来源守卫随 PR #246 删除、内存 LRU 未对拍），归入 Wave 7；时间轴预拉取属纯 UI，按“后端与纯 UI 拆 PR”单列 Wave 7b。
