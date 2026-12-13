---
status: blocked
updated: 2026-12-13
task: T-134
---

# T-134：图片同轮快照、跨步水化缓存、IPC 零大图传输与 Prompt Cache 前缀稳定性

演进 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)；承接图片处理链路审查清单 PR-C（问题 #5、#6）及 [T-133](T-133-image-budget-scaling-and-fallback.md) 遗留的出站重编码前缀稳定性问题。

## 目标

保证同轮工具读图快照不被后续磁盘改动或重试篡改、跨步/跨轮复用已编码出站图片并消除大载荷 Base64 跨 IPC 传输，同时使同一历史图片在跨步、跨轮和预算触发时维持逐字节稳定的出站 Base64 与 Prompt Cache 前缀。

## 代码现状核实（基线 `origin/main` @ `51872a3`）

1. **问题 #5（`ToolImageRef::LocalFile` 同轮快照缺失）核实成立**：
   - `crates/tool-fs/src/read.rs` L174-221 读盘校验后只返 `ToolImageRef::LocalFile`，未保存字节快照；
   - `crates/agent-runtime/src/runtime/image_hydration/mod.rs` L334-360 每次 `before_model` 都重新调用 `read_verified_image_bytes` 读盘且无缓存；
   - 两类真实漂移场景：同一步多工具调用先 `read` 后 `write`/`exec` 改写或删除同一文件，首次 `before_model` 即读到已篡改内容；同一步压缩重试或 `PassThroughContext`/极小窗口多次进入 `before_model` 时文件变更会破坏快照语义与前缀缓存。同时跨步显式重新 `read`（新 `tool_use_id`）必须读入最新文件。
2. **问题 #6（单次缓存 + 大载荷 Base64 跨 IPC）核实成立**：
   - `image_hydration/mod.rs` L480-482 的 `att_cache` 与 `prep_cache` 仅在单次 `before_model` 调用栈内生存，且 `ImageHydrationHook` 在 `turn_runner/prep.rs` L303 每轮重建，导致同轮多步及跨轮每次重读并重编全部历史图片，也未使用 `AttachmentContent::Active.record.sha256`；
   - `crates/agent-runtime/src/runtime/image_intake.rs` L413-427（`pick_image_files`、`watch_image_drops`）将最大 `20 MiB` 原图整段 Base64 经 IPC/Channel 传给前端，`image-attachments.ts` Canvas 缩放后再在 `send_message` 回传；`AttachmentViews.tsx` L136、L431-438 的 `48x48` 历史缩略图通过 `get_attachment_data` 拉取整张最大 `5 MiB` 原图 Base64。
3. **T-133 出站重编码前缀稳定性隐患核实成立**：
   - `image_prepare.rs` L84-90 与 `image_hydration/mod.rs` L477-478 在 `20 <-> 21` 张图时 `effective_max_edge` 在 `2048` 与 `2000` 间切换；当某步新增工具图跨过 20 张、下一步又被 `micro_prune` 折叠回 20 张时，全部 `2001..=2048 px` 历史图会反复全量重编；
   - `image_hydration/mod.rs` L378-425 阶段 1 二次压小按 `limit / live_count` 与 `excess / remaining_old` 动态计算 `target_cap`，每到达一张新图都改变旧图的目标字节上限并生成不同 Base64；
   - 已核实 `image 0.25.10` 与 `png 0.18.1` 默认从像素重建输出时不写入 `tIME`/EXIF 易变头，但尚缺覆盖 PNG、带 EXIF JPEG、WebP、透明 PNG、动图 GIF 的逐字节确定性与无易变元数据回归测试。

## 范围

- **做（具体边界依“待澄清”拍板后锁定）**：
  - 问题 #5：`ToolImageRef::LocalFile` 同轮快照一致性（`read` 时刻捕获绑定 `tool_use_id` 的有界内存快照，`ImageHydrationHook` 复核 `protected_paths` 与相对 `display_path` 并在同轮复用，跨步重新 `read` 仍读最新文件）。
  - 问题 #6 后端缓存：按 `(blob_sha256, encode_profile_key)` 跨步/跨轮复用出站水化结果（保留存活性核验，严防 LRU 删除附件被复活），消除每步重复读盘与光栅编解码。
  - 出站前缀稳定性：消除 `20 <-> 21` 张图 `2048 <-> 2000` 震荡与阶段 1 动态 `target_cap` 抖动，补充五格式逐字节确定性及无 `tIME`/EXIF 等易变元数据回归测试。
  - 问题 #6 IPC 零大图传输与 ADR-0030 修订：视下方拆分方案决策，决定本 PR 还是后续 PR 收口选图/拖放/发送/缩略图大载荷 Base64。
- **不做**：
  - 不改变现有 `supports_vision == None` 放行与流前图片拒收降级策略；
  - 不破坏工作区原件与 `attachment_blobs` 原始归档字节；
  - 不在 `crates/agent-core` 引入图片编解码重依赖（守卫见 `crates/agent-core/tests/manifest.rs` 与 `layering.rs`）。

## 行为规格（待澄清确认后定稿）

1. **同轮 `LocalFile` 快照**：给定模型在同轮内先调用 `read` 读取工作区图片；当同一步后续工具或同轮后续重试前该磁盘文件被改写或删除；那么同轮 `ImageHydrationHook` 仍使用 `read` 当时捕获的已校验字节与 `sha256` 水化送模；若后续步骤再次显式调用 `read`（新 `tool_use_id`），则读取当前磁盘最新内容。
2. **跨步/跨轮出站水化缓存**：给定活跃附件或本地图已按某固定 `EncodeProfileKey` 完成出站准备；当同轮后续步骤或后续轮次再次以同一 `(blob_sha256, encode_profile_key)` 水化且存储校验仍为 `Active` 时；那么直接复用缓存的 `PreparedOutboundImage`（Base64 逐字节一致），不重复解码或重编码；若附件已被 LRU 删除或 `rewind_session_to` 回收，立即返回 `Unavailable`。
3. **固定参数与逐字节确定性**：给定静态历史图片（含 PNG、带 EXIF 旋转 JPEG、WebP、透明 PNG、动图 GIF）；当跨步新增工具结果或历史用户图触发常规水化与阶段 1 二次压小时；那么先前未被再次降档/淘汰的历史图片产出逐字节完全一致的 Base64，输出载荷不包含 `tIME`、EXIF 等非确定性元数据块。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `LocalFile` 同轮先 `read` 后改盘/删盘及跨步重读隔离测试全绿 | `cargo test -p agent-core -p tool-fs -p agent-runtime` |
| A2 | `(blob_sha256, encode_profile_key)` 缓存复用、LRU 删除不复活与五格式逐字节确定性/无易变元数据测试全绿 | `cargo test -p agent-runtime` |
| A3 | 若本 PR 包含 IPC 契约变更，校验 `ts-rs` 同步与桌面壳 ACL/DTO 测试 | `bun run ipc:check; cargo test -p zach-agent` |
| A4 | ADR-0030 修订与全仓门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 拟演进 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 第 1、3、4 节，补充 `LocalFile` 同轮内存快照、`OutboundImageCache` 的 `(blob_sha256, encode_profile_key)` 键控与离散出站编码档位。
- 纯 Rust SHA-256 复用 `sha2`（或 `agent-core` 零重依赖纯 Rust 原语），不触碰 `agent-core` 重依赖红线。

## 待澄清

以下 5 项涉及协议契约、缓存介质与 PR 边界，需人类拍板后将 `status` 改为 `todo` 再动工：

1. **默认出站长边：`2000px` 统一 vs 单调锁存（解决 `20 <-> 21` 张图震荡）**
   - **选项 A（推荐）**：将 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM` 统一收紧为 `2000`（后端出站与 `context-manager` 估算共用，取消 `> 20` 切换分支；前端 `MAX_IMAGE_DIMENSION` 若同步或经 IPC 后端缩放对齐 `2000` 可保新图零解码直通）。彻底杜绝 `20 <-> 21` 来回重编震荡且无需持久化锁存状态，代价仅长边缩小 `2.3%`。
   - **选项 B**：保留默认 `2048px`，在会话级持久化并锁存 `effective_max_edge` 一旦降到 `2000` 不再回弹。缺点：跨过 20 图当步仍全量重编一次打穿历史缓存，且需在 SQLite `sessions` 表新增锁存列（Schema 升至 v13）。
2. **`enforce_total_byte_budget` 阶段 1 二次压小的固定离散压缩档位**
   - **选项 A（推荐，两档离散阶梯）**：废除按 `excess / remaining_old` 动态计算 `target_cap`，按最旧优先逐张降入固定档位：`SecondaryTier1`（长边 `<= 1024px`，单图 Base64 上限 `512 KB`）-> 全员降档仍超总预算时再逐张降入 `SecondaryTier2`（长边 `<= 512px`，上限 `160 KB`）-> 仍超则阶段 2 按最旧淘汰。旧图一旦落入某档即命中 `(sha256, SecondaryTier*)` 缓存且后续新图到达时不再反复重压。
   - **选项 B（单档离散）**：仅保留 `SecondaryTier1`（`<= 1024px` / `<= 512 KB`），不满足总预算即直接淘汰最旧图；实现更简但极端长会话可保留旧图张数略少。
3. **出站水化缓存介质与淘汰策略**
   - **选项 A（进程级内存 LRU，推荐）**：在 `ChatRuntime` 持跨会话共享的有界内存 LRU（上限 `64 MiB`，按实际编码字节估算淘汰）；每次水化先做轻量存储活性校验确认未遭 LRU 删除并取得 `sha256`，再查 `(sha256, encode_profile_key)`。因编码逐字节确定性，进程重启后首步冷重编 1 次仍产出完全相同 Base64（不打穿云端 Prompt Cache），且零 SQLite Schema 变更、零额外磁盘膨胀。
   - **选项 B（内存 LRU + 磁盘衍生物缓存）**：在 `<db_dir>/hydration_cache/` 落盘缓存编码产物并配独立配额（如 `128 MiB` LRU）及启动期孤儿清理（或在 SQLite v13 建表并纳入 500 MiB 总配额）。可免除重启后首步 CPU 重编开销，代价是增加磁盘管理与清理复杂度。
4. **`ToolImageRef::LocalFile` 同轮快照时机（问题 #5）**
   - **选项 A（推荐，`read` 时刻捕获 + `tool_use_id` 绑定）**：在 `agent-core` 增加轻量轮次内存快照接口（类似 `FileSnapshotRecorder`，仅存内存、不写 `attachment_blobs`），`tool-fs::ReadTool` 读图校验后按 `tool_use_id` 登记原始字节（同轮内存上限如 `64 MiB`）；`ImageHydrationHook` 按 `tool_use_id` 取快照（仍复核 `protected_paths` 与相对 `display_path`），未命中再读盘并按 `tool_use_id` 锁定本轮，跨步重新 `read` 使用新 `tool_use_id` 读取最新盘面。可同时防住“同一步内先 `read` 后 `write`/`exec` 修改原图”。
   - **选项 B（仅 `ImageHydrationHook` 懒缓存）**：不改 `tool-fs` 与 `agent-core` SPI，仅在首次 `before_model` 读盘后缓存；无法防护同一步内后续工具改写同一图片。
5. **问题 #6 中“IPC 零大图传输”的范围与 PR 拆分方式**
   - **选项 A（推荐，拆为两个顺次 PR：PR-C1 纯后端 + PR-C2 IPC/前端）**：
     - **PR-C1（本 `T-134` 分支）**：交付 #5 同轮快照、#6 跨步/持久化出站水化缓存、默认 `2000px`/离散二档与逐字节确定性回归测试 + ADR-0030 修订；不改 IPC 契约，生产体量可控（≤ 800 行）。
     - **PR-C2（后续独立任务）**：把 `pick_image_files` / `watch_image_drops` 改为 Rust 侧用 `image_prepare` 缩放并暂存（返回 `stagedAttachmentId` + 小缩略图，不再经 IPC 传 20 MiB 原图与 5 MiB 回传），`send_message` 传 `stagedAttachmentId`；`get_attachment_data` 同步改造以消除时间轴 `48x48` 缩略图拉取 5 MiB 原图 Base64。
   - **选项 B（单 PR 合并交付）**：在本 `T-134` PR 内同步改造 `runtime-dto`、`src-tauri`、前端 `use-composer-attachments.ts`/`use-chat-stream-runner.ts`/`AttachmentViews.tsx` 与 `tauri-mock`。风险：跨 Rust/TS/Mock 改动体量容易突破单 PR `800 行` 预算。
   - 如需实施 IPC 零大图传输，请同时确认缩略图与原图跨 IPC 传输形态倾向：**（1）`tauri::ipc::Response` 二进制字节 + 前端 `Blob URL`**，还是 **（2）缩略图直接传 `160px` 小图（约 3–10 KB）、灯箱原图走二进制/自定义 `asset:` 协议**？
