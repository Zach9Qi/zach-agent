---
status: done
updated: 2026-12-13
task: T-134
---

# T-134：图片同轮快照、跨步水化缓存与 Prompt Cache 前缀稳定性

演进 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)；承接图片处理链路审查清单 PR-C1（问题 #5、问题 #6 后端水化缓存）及 [T-133](T-133-image-budget-scaling-and-fallback.md) 遗留的出站重编码前缀稳定性问题。

## 目标

保证同轮工具读图快照不被同一步后续工具改盘或重试篡改、跨步与跨轮按 `(blob_sha256, encode_profile_key)` 复用已编码出站图片并跳过重复读盘/重编，同时统一默认出站长边与固定离散压缩档位，确保历史图片跨步/跨轮出站 Base64 逐字节稳定以命中云端 Prompt Cache。

## 范围

- **做（PR-C1 纯后端）**：
  - `crates/agent-core`（严守零重依赖）：
    - 将 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM` 统一为 `2000` 并移除 `MANY_IMAGES_THRESHOLD` / `MANY_IMAGES_MAX_DIM` 切换常量；
    - 新增 `AttachmentStatus` 与 `Storage::inspect_attachment`（默认委托 `load_attachment`，供存储插件提供免读大文件字节的存活性与 `sha256` 查询）；
    - 新增 `CapturedLocalImage`（手写 `Debug` 脱敏原始字节）与 `LocalImageSnapshotRecorder` 同步 SPI。
  - `crates/storage-sqlite` 与 `crates/agent-runtime::InMemoryStorage`：
    - 实现免读大文件的 `inspect_attachment`（校验引用行、`attachment_blobs` 与磁盘文件/内存 blob 真实存在），守住 LRU 删除/回退不复活底线。
  - `crates/tool-fs`：
    - `FsSandboxConfig` / `FsSandbox` 支持可选 `LocalImageSnapshotRecorder`；`ReadTool::execute` 读图校验通过后按 `call.tool_use_id` 零拷贝上报已校验原字节（不入 `attachment_blobs`）。
  - `crates/agent-runtime`：
    - 新增 `image_cache.rs`：`EncodeProfileKey`、进程级有界内存 LRU `OutboundImageCache`（默认 `64 MiB`，跨会话挂在 `RuntimeOrchestrator`）、同轮有界内存快照 `TurnLocalImageSnapshots`（默认 `64 MiB`，实现 `LocalImageSnapshotRecorder`）与共享 `sha256_hex`；
    - `image_prepare.rs`：移除 `20 <-> 21` 长边切换，提供 `primary_profile()` 与两档固定离散二次压小档位（`SecondaryTier1`: `<= 1024 px` / `<= 512 KiB` Base64；`SecondaryTier2`: `<= 512 px` / `<= 160 KiB` Base64）；
    - `image_intake.rs`：提供纯路径受保护规则复核 `verify_protected_image_path_only` 与 `SafeReadImageBytes.canonical_path`；
    - `image_hydration/mod.rs` 与 `image_hydration/budget.rs`：接入 `inspect_attachment` + `OutboundImageCache`、接入 `TurnLocalImageSnapshots` 按 `(tool_use_id, path)` 命中并复核 `protected_paths` 与相对 `display_path`、将阶段 1 改为两档固定离散压小并支持按需懒加载原字节与缓存命中；
    - `turn_runner` / `approval::WorkspaceRuntimeServices`：将每轮 `TurnLocalImageSnapshots` 同时注入 `ReadTool` 与 `ImageHydrationHook`，将共享 `OutboundImageCache` 注入 `ImageHydrationHook`。
  - `crates/context-manager`：`estimate.rs` 自动复用统一的 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM = 2000`，同步估算单测基准。
  - 修订 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 并补充逐字节确定性（无 `tIME`/EXIF 易变元数据）及端到端缓存/快照回归测试。
- **不做（拆入后续 PR-C2）**：
  - 不改动 IPC DTO、`src-tauri` 选图/拖放/缩略图命令或前端代码（`pick_image_files` / `watch_image_drops` 服务端缩放暂存、`send_message` 零大图回传、`get_attachment_data` 缩略图/二进制传输与前端 `MAX_IMAGE_DIMENSION = 2000` 对齐由 PR-C2 独立交付）；
  - 不变更 SQLite Schema（仍为 v12），不落盘衍生水化缓存文件。

## 行为规格

1. **同轮 `ToolImageRef::LocalFile` 快照一致性**：
   - 给定模型在同一步内先调用 `read("a.png")`（`tool_use_id = "tu_1"`），随后另一工具改写或删除了 `a.png`；当本步结束后 `ImageHydrationHook::before_model` 执行水化时；那么仍复核 `protected_paths`（含工作区相对 `display_path`）并使用 `read` 时刻捕获的原始字节与 `sha256` 完成水化，模型看到的是 `read` 当时内容；
   - 给定同轮内同一 `tool_use_id` 多次进入 `before_model`（如流前压缩重试或未折叠路径）且期间磁盘文件被改写；那么始终复用同轮快照产出逐字节一致的 Base64；
   - 给定后续步骤模型再次显式调用 `read("a.png")`（产生新 `tool_use_id = "tu_2"`）；那么 `ReadTool` 读取当前磁盘最新内容并在 `tu_2` 下登记新快照，不被 `tu_1` 旧快照遮蔽；
   - 给定未经过 `ReadTool` 登记的 `LocalFile` 引用（如直接构造请求或旧轮遗留）；那么首次 `before_model` 经 `read_verified_image_bytes` 校验读盘并按 `(tool_use_id, path)` 锁入本轮快照，同轮后续不再因盘面改写而漂移。
2. **跨步/跨轮出站水化缓存与存活性底线**：
   - 给定附件在首步或首轮已按某 `EncodeProfileKey` 水化并写入 `OutboundImageCache`；当同轮后续步骤或后续轮次再次水化该附件时；那么仅调用 `Storage::inspect_attachment` 核验仍为 `Active` 并获取 `sha256`，直接命中 `(sha256, encode_profile_key)` 复用已编码 Base64，**不调用 `Storage::load_attachment` 读盘，也不重复编解码**；
   - 给定附件已被 LRU 清理、`rewind_session_to` 截断或磁盘原件丢失；当水化执行时；那么 `inspect_attachment` 返回 `None` 或 `Missing`，水化立即降级为 `Unavailable` 占位文本，绝不从缓存复活已清理图片；
   - 给定缓存总估算字节超过上限（默认 `64 MiB`）；当写入新条目时；那么按最近最少使用顺序淘汰最旧条目，维持 `total_bytes <= max_bytes`（单条超上限时跳过缓存而不破坏配额）。
3. **统一 `2000px`、固定两档离散压小与逐字节确定性**：
   - 给定任意请求张数（`<= 20` 或 `> 20`）；当 `ImageHydrationHook` 计算常规出站长边时；那么始终固定为 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM = 2000`，不再在 `20 <-> 21` 之间切换重编；
   - 给定多轮历史用户图导致总 Base64 字节超过 `max_total_base64_bytes`；当 `enforce_total_byte_budget` 执行阶段 1 时；那么按最旧优先仅对 `priority == 0` 历史图依次尝试固定离散档位 `SecondaryTier1`（`<= 1024 px` / `<= 512 KiB`）-> 若全部落档仍超限再依次尝试 `SecondaryTier2`（`<= 512 px` / `<= 160 KiB`）-> 仍超限再进入阶段 2 最旧淘汰；每个档位均优先查/写 `OutboundImageCache`，新图到达时已落档的更旧历史图维持逐字节不变；
   - 给定不透明 PNG、带 EXIF 旋转的 JPEG、WebP、含透明通道 PNG 与多帧动图 GIF；当多次独立调用 `prepare_outbound_image` 或跨步/跨轮水化时；那么每次产出逐字节完全一致的 Base64，且重编码输出不包含 `tIME`、PNG `eXIf`/`tEXt`/`iTXt`/`zTXt` 或 JPEG `APP1`(EXIF) 易变元数据块。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 零重依赖、常量唯一来源与 `inspect_attachment`/`CapturedLocalImage` 契约全绿 | `cargo test -p agent-core --test integration` |
| A2 | `storage-sqlite` 与 `InMemoryStorage` 的 `inspect_attachment` 对拍与 `tool-fs` 读图快照捕获测试全绿 | `cargo test -p storage-sqlite -p tool-fs` |
| A3 | `agent-runtime` 同轮 `LocalFile` 快照（含同一步改盘/删盘与跨步重读）、LRU 缓存零重读/不复活、离散二档稳定前缀、统一 `2000px` 与五格式逐字节确定性/无易变元数据测试及 `context-manager` 估算测试全绿 | `cargo test -p agent-runtime -p context-manager` |
| A4 | ADR-0030 同步修订且全仓门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- **零新外部重依赖**：`agent-core` 保持零重依赖；`agent-runtime` 复用工作区 `Cargo.lock` 既有 `sha2 = "0.11.2"` 替换手写 SHA-256 并服务 `image_cache` 与 `memory_storage`。
- **模块拆分控体量**：将缓存与同轮快照独立置于 `crates/agent-runtime/src/runtime/image_cache.rs`，将总字节预算控制拆入 `crates/agent-runtime/src/runtime/image_hydration/budget.rs`，保持 `image_hydration/mod.rs`、`read.rs` 与 `attachments.rs` 均低于单文件 `650` 行门禁上限。
- **不改 SQLite Schema 与 IPC**：零跨端破坏性变更，IPC 零大图传输与前端 `2000px` 对齐留待 PR-C2 独立推进。

## 待澄清

无（5 项取舍已按推荐方案全部确认：统一 `2000px`、固定两档离散压小、进程级 `64 MiB` 内存 LRU + `inspect_attachment` 活性校验、`read` 时刻捕获 `tool_use_id` 内存快照、PR-C1 纯后端与 PR-C2 IPC/前端拆分交付）。
