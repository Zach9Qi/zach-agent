---
status: todo
updated: 2026-12-13
task: T-135
---

# T-135：精简回退图片同轮快照、跨步水化缓存与两档离散压小

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)。

## 目标

干净回退 `#255`（原 T-134）引入的 `LocalFile` 同轮快照 `CapturedLocalImage`、`Storage::inspect_attachment`、64 MiB `OutboundImageCache`、两档离散压小与 `image_hydration/budget.rs`，消除额外状态机与测试包袱。

## 范围

- 做（按 `b747b34` 精确逆向清理）：
  - `crates/agent-core`：删除 `AttachmentStatus`、`CapturedLocalImage` 与 `LocalImageSnapshotRecorder` 同步 SPI（`src/{records.rs, spi.rs, ir/mod.rs, lib.rs}`）；移除 `Storage::inspect_attachment`（含 `NoopStorage`）；从 `crates/agent-core/tests/ir_capability.rs` 移除 `CapturedLocalImage` 脱敏断言。
  - `crates/tool-fs`：删除 `FsSandboxConfig::local_image_snapshot_recorder` 与 `FsSandbox::record_local_image`（`src/sandbox/{config.rs, mod.rs}`）；`src/read.rs` 移除 `execute_read_image` 中的快照捕获逻辑；`src/tests.rs` 删除 `read_tool_records_local_image_snapshot_under_tool_use_id_before_disk_mutation`。
  - `crates/storage-sqlite` & `crates/agent-runtime::InMemoryStorage`：删除 `inspect_attachment` 实现（`storage-sqlite/src/{attachments.rs, lib.rs}`、`memory_storage/{mod.rs, attachments.rs}`）及 `storage_sqlite.rs`、`memory_storage_parity.rs` 中对应 `inspect_attachment` 断言；`memory_storage/attachments.rs` 在模块内保留基于已有 `sha2` 的简洁 `sha256_hex` 辅助函数。
  - `crates/agent-runtime`：
    - 删除 `src/runtime/image_cache.rs`、`src/runtime/image_hydration/budget.rs` 与 `src/runtime/tests/image_cache_and_snapshot.rs`（同步更新 `src/runtime/mod.rs`、`src/runtime/tests.rs`）；
    - `src/runtime/image_prepare.rs`、`src/runtime/image_hydration/{mod.rs, render.rs}` 与 `src/runtime/tests/image_budget_and_scaling.rs` 移除 `OutboundImageCache`、`TurnLocalImageSnapshots`、`inspect_attachment` 与 `SecondaryTier1`/`SecondaryTier2`/`EncodeProfileKey` 离散档位逻辑，回退为单步无缓存直接水化（`DEFAULT_OUTBOUND_IMAGE_MAX_DIM` 等剩余 `#254` 缩放链路交由 `T-136` 整体拆除）；
    - `src/runtime/image_intake.rs` 删除 `verify_protected_image_path_only` 与 `SafeReadImageBytes.canonical_path`；
    - `src/runtime/state.rs`、`src/approval/assembly.rs`、`src/runtime/turn_runner.rs` 与 `src/runtime/turn_runner/prep.rs` 移除 `outbound_image_cache`、`TurnLocalImageSnapshots` 与 `local_image_snapshot_recorder` 装配；
    - `tests/chat_bridge/image_attachments.rs` 删除 `read_tool_same_step_mutation_keeps_snapshot_and_cross_step_reread_updates_pixels`。
- 不做：
  - 不在此波卸载 `image` 依赖、不改 `image_prepare.rs` 主体缩放与流前降级循环（交 `T-136`）；不改动 IPC DTO、`Cargo.lock`（`sha2` 暂留服务 `memory_storage`）或前端代码。

## 行为规格

1. **存储与沙箱接口精简**：
   - 给定 `Storage` SPI 与 `FsSandboxConfig`，不再暴露 `inspect_attachment`、`AttachmentStatus`、`CapturedLocalImage` 与 `LocalImageSnapshotRecorder`；`ReadTool` 读图不再向内存快照池拷贝原始字节。
2. **水化无进程级图片缓存与同轮快照**：
   - 给定 `ImageHydrationHook`，水化阶段不再查询或写入 `OutboundImageCache` / `TurnLocalImageSnapshots`，`RuntimeOrchestrator` 不再持有图片字节 LRU 缓存池。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`tool-fs`、`storage-sqlite` 与 `context-manager` 全量单测/集成测试通过 | `cargo test -p agent-core -p tool-fs -p storage-sqlite -p context-manager` |
| A2 | `agent-runtime` 剩余水化/预算、存储对拍与端到端桥接测试及全仓门禁通过 | `cargo test -p agent-runtime`; `python harness/bin/hx.py gate` |

## 设计要点

- 本波为 `#255`（`b747b34`）整块模块化净删除，虽因移除 `image_cache.rs`、`budget.rs`、`image_cache_and_snapshot.rs` 等整文件导致 `check_pr_size` 统计行数偏高，但改动内聚、不夹杂任何新功能。

## 待澄清

无。
