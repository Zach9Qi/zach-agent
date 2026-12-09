---
status: accepted
updated: 2026-12-09
---

# ADR-0023：对话消息时间戳、用户消息复制与会话回退契约

## 背景

当前桌面助手存在三项体验缺口：

1. 对话消息缺乏发送与回复完成时间展示，用户难以回溯各轮耗时与上下文时间点。
2. 用户气泡没有快捷复用原文与就地重发的入口，修改旧提问重跑需要手动全选复制并新建会话。
3. 内置文件工具 `file_write` / `file_edit` 已能直接修改工作区内外文件，但撤销多轮对话或误改文件时只能人工逐个还原。

同时，后端用户消息在落盘后才生成真实顺序号与 ID（`{session_id}:msg:{seq}`），而前端流式发出时先使用临时 ID（`msg-N`）；助手多步 ReAct 可能跨多次模型与工具调用，必须保证实时流式视图与冷启动从 SQLite 重新加载的 `id` 与毫秒时间戳严格一致。

## 决策

### 1. 权威消息时间戳与实时 ID 锚定契约

- **权威历史投影口径**：沿用 `StoredMessage.created_at_ms` 与 `TraceEntry.created_at_ms`，不在前端用到达时间估算持久时间戳。
  - `ChatMessageDto` 新增必填字段 `createdAtMs: number`（Rust `created_at_ms: i64`）。
  - 用户消息取 `StoredMessage.created_at_ms`。
  - 助手逻辑回合取本轮最后一个已落盘 `TraceEntry.created_at_ms`（含步间边界取消与失败轨迹）；仅当该回合无任何轨迹记录（纯文本兼容消息）时，回落至 `assistants.last().created_at_ms`。
- **流式锚定事件与精确同源**：
  - `agent-core::ir::AgentEvent` 新增：
    - `UserMessagePersisted { session_id: String, message_id: String, turn_seq: u64, created_at_ms: i64 }`：在 `init_turn_state` 调用 `append_messages` 成功持久化含 `Role::User` 的首批消息后立即发出（位于 `RunStarted` 之后、`StepStarted` 之前；空入参续跑不发出）。
    - `RunFinished` 新增必填字段 `finished_at_ms: i64`。
  - `TurnState` 拆分为两个独立时间戳字段：`last_trace_persisted_at_ms: Option<i64>` 与 `last_assistant_msg_persisted_at_ms: Option<i64>`：
    - 仅当助手消息批 `append_messages` 写库成功时刷新 `last_assistant_msg_persisted_at_ms`；
    - 仅当 `commit_step_trace` 或 `record_aborted_step` 调用 `append_traces` 写库成功时刷新 `last_trace_persisted_at_ms`（`abort_step_and_finish` 改为接收 `&mut TurnState`，`record_aborted_step` 返回 `Option<i64>`，步间取消与步内中止均在写库成功后回写）；
    - 所有终态分支统一按 `last_trace_persisted_at_ms.or(last_assistant_msg_persisted_at_ms).unwrap_or_else(now_unix_ms)` 计算 `RunFinished.finished_at_ms`，与历史投影数学上严格同源。
  - `src-tauri` 流事件投影：
    - `AgentEvent::UserMessagePersisted` 投影为 `ChatStreamEvent::UserMessageCommitted { messageId, turnSeq, createdAtMs }`（`type: "user_message_committed"`）；前端收到后同步更新当前转录用户消息与 `runState.userMessage`（将乐观临时 ID `msg-N` 替换为权威 `messageId` 并写入 `createdAtMs`）。
    - `ChatStreamEvent::RunFinished` 新增 `finishedAtMs: number`；正常及受控错误路径透传捕获自内核 `AgentEvent::RunFinished.finished_at_ms`，`RunTerminalGuard::drop` 异常中止兜底路径使用 `now_unix_ms()`。前端 `SessionTerminalSnapshot` 同步记录 `finishedAtMs`，`mergeDetailWithTerminal` 保留该时间戳与真实 `userMessage`，避免非 `completed` 终态切走再切回后丢失 ID 或时间。

### 2. 文件工具变更快照 SPI 与 SQLite Schema v5 契约

- **内核 IR 与 SPI 冻结定义**（`crates/agent-core`，零 Tokio/SQLite/Tauri 依赖）：
  ```rust
  pub enum FileSnapshotPreState {
      Absent,
      Bytes(Vec<u8>),
      Oversized { byte_len: u64 },
  }

  pub struct CapturedFileChange {
      pub workspace_root: String,
      pub canonical_path: String,
      pub relative_path: Option<String>,
      pub inside_workspace: bool,
      pub path_key: String,
      pub pre_state: FileSnapshotPreState,
      pub created_parents: Vec<String>,
  }

  pub struct FileSnapshotRecord {
      pub id: String,
      pub session_id: String,
      pub turn_seq: u64,
      pub run_id: String,
      pub workspace_root: String,
      pub canonical_path: String,
      pub relative_path: Option<String>,
      pub inside_workspace: bool,
      pub path_key: String,
      pub pre_state: FileSnapshotPreState,
      pub created_parents: Vec<String>,
      pub created_at_ms: i64,
  }

  pub trait FileSnapshotRecorder: Send + Sync {
      /// 同步登记单次文件写前快照（供 `tool-fs` 在 `spawn_blocking` 写盘 `flush()` 后直接调用）。
      fn record_file_change(&self, change: CapturedFileChange) -> Result<(), CoreError>;
  }
  ```
  - `agent_core::Storage` 新增 3 个异步方法：
    ```rust
    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>>;

    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>>;

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>>;
    ```
- **写前捕获时机与上限保护**（`crates/tool-fs`）：
  - `FsSandboxConfig` 增加可选 `snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>`，`tool-fs` 零数据库依赖。
  - `file_write` 与 `file_edit` 在通过全部路径解析、禁用模式、符号链接/目录联接与写前核验之后、截断写盘之前捕获原状：`file_edit` 直接复用已受 `MAX_EDIT_FILE_BYTES`（2 MiB）约束的原始字节；`file_write` 对已存在文件做上限 `2 MiB` 的有界分块读取（含 `CancelToken` 检查），超限时立即停止读取并记为 `Oversized { byte_len }`；原文件不存在记为 `Absent`；原字节以二进制 `Vec<u8>` 保真存储（支持非 UTF-8 与任意换行符）。
  - `create_missing_parents_safely` 返回本次实际新建的父目录规范路径列表 `created_parents`（由浅到深）；仅在目标文件写入并 `flush()` 成功后调用 `FileSnapshotRecorder::record_file_change`，写盘失败、审批拒绝或写前取消不产生快照。
- **Schema v5 冻结 DDL 与存储规则**（`crates/storage-sqlite`）：
  - 按首版前政策不做旧库迁移，`CURRENT_SCHEMA_VERSION` 升至 `5`，新增 `file_snapshots` 表：
    ```sql
    CREATE TABLE file_snapshots (
        id TEXT PRIMARY KEY NOT NULL,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        turn_seq INTEGER NOT NULL,
        run_id TEXT NOT NULL,
        workspace_root TEXT NOT NULL,
        canonical_path TEXT NOT NULL,
        relative_path TEXT NULL,
        inside_workspace INTEGER NOT NULL,
        path_key TEXT NOT NULL,
        pre_state_kind TEXT NOT NULL,
        pre_content_blob BLOB NULL,
        oversized_byte_len INTEGER NULL,
        created_parents_json TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL,
        UNIQUE (session_id, turn_seq, path_key)
    );
    CREATE INDEX idx_file_snapshots_session_turn
        ON file_snapshots (session_id, turn_seq ASC, created_at_ms ASC, id ASC);
    ```
  - `path_key` 与 `workspace_root` 等价规范化均复用 `workspace-sandbox` 剥离 Windows `\\?\` 逐字前缀，并在 Windows 上做大小写折叠，避免大小写变体绕过去重。
  - 同轮内多次修改同一路径通过内存去重与 SQLite `INSERT OR IGNORE` 只保留首次变更前原状；`load_file_snapshots_from` 返回 `turn_seq >= from_turn_seq` 并按 `turn_seq ASC, created_at_ms ASC, id ASC` 排序，上层按 `path_key` 只取区间内最早一条快照的 `pre_state`，同时合并区间内对应 `Absent` 路径的全部 `created_parents`（按 `path_key` 去重并按路径组件深度由深到浅排序）。
  - `rewind_session_to` 在单个 `BEGIN IMMEDIATE` 事务内验证会话存在（缺失返回 `CoreError::InvalidInput`），删除 `messages(seq >= from_seq)`、`traces(turn_seq >= from_turn_seq)`、`file_snapshots(turn_seq >= from_turn_seq)`，并用 `COALESCE` 安全重算 `sessions.updated_at_ms`（防空表返回 `NULL` 违反 `NOT NULL`）：
    ```sql
    UPDATE sessions
    SET updated_at_ms = MAX(
        created_at_ms,
        COALESCE((SELECT MAX(created_at_ms) FROM messages WHERE session_id = ?1), created_at_ms),
        COALESCE((SELECT MAX(created_at_ms) FROM traces WHERE session_id = ?1), created_at_ms)
    )
    WHERE id = ?1
    ```

### 3. 运行时快照刷盘、并发互斥与三阶段安全还原

- **运行期快照钩子（`TurnFileSnapshotHook`）**：
  - 内部持同步锁管理 `turn_seq: Option<u64>`、同轮已见 `path_key` 集合与待落盘队列。
  - `Hook::on_event` **仅**在收到 `AgentEvent::UserMessagePersisted { turn_seq, .. }` 时锚定 `turn_seq = Some(turn_seq)`，绝不在只返回 `()` 的 `on_event(RunFinished)` 里执行数据库写入，杜绝静默吞错。
  - `FileSnapshotRecorder::record_file_change` 在 `turn_seq == None` 时必须返回 `Err(CoreError::Internal { .. })` 拒绝记录，严禁兜底归入 `turn_seq = 0`。
  - 持久化刷盘统一在可返回 `Result` 的两处执行：`Hook::after_tool` 与 `spawn_background_turn` 在 `agent_runtime` 返回后、释放 `RunRegistry::Running` 槽位前调用的强制 `flush().await`；任一刷盘失败须向上传播错误并保留未落盘缓冲，绝不静默丢失快照。
- **并发互斥与跨工作区语义**：
  - `RunRegistry::SessionSlot` 新增 `Rewinding` 变体与 `RewindSlotGuard`。`preview_rewind` 在会话存在任意活跃槽位（`Running` / `Deleting` / `UpdatingWorkspace` / `Rewinding`）时立即拒绝并返回 `RUN_ALREADY_ACTIVE`；`rewind_session` 独占持有 `Rewinding` 槽位。
  - **按快照自身 `workspace_root` 分组校验（无跨工作区死锁）**：回退区间跨越会话切换工作区（如第 1 轮在 `W1`、第 2 轮在 `W2`）或当前会话已解绑工作区时，不要求强制等于会话当前绑定的 `workspace_root`，而是按每条可还原快照记录的 `workspace_root`（Windows 去 `\\?\` 前缀并大小写折叠去重）分别核验对应根目录仍在磁盘作为真实目录存在，并结合当前持久化安全策略 `denied_path_patterns` 执行还原预检。
  - 若任一涉及的 `workspace_root` 目录已失效/不存在，或 Phase 1 路径安全预检发现冲突（命中禁用路径、符号链接/目录联接、目标变为目录等），`preview_rewind` 仍在响应 DTO 的 `blockedReason` 字段返回可读阻断原因（供弹窗展示受影响文件清单并禁用确认按钮），`rewind_session` 执行期同样重跑全量预检并在不通过时直接报错拒绝（绝不信任预览结果）。
- **三阶段原子顺序（严禁先删库再改盘）**：
  1. **Phase 1（`tool-fs::restore` 全量预检）**：
     - 对每条待还原项检查是否命中当前 `denied_path_patterns` 与硬拒绝路径；
     - `inside_workspace = true` 时校验目标落在快照 `workspace_root`（或额外允许根目录）内，并从命中的允许根目录向下逐级到最高现存祖先（含目标本身，如存在）执行 `symlink_metadata` 与 `is_symlink_or_reparse_link` 检测；
     - `inside_workspace = false` 时不走 `OutsidePolicy::Deny`，而是从文件系统根向下逐级到最高现存祖先（含目标本身，如存在）执行 `symlink_metadata` 与 `is_symlink_or_reparse_link` 检测；
     - 对最高现存祖先 `canonicalize` 后拼接剩余相对尾部，验证最终规范路径与快照 `path_key` 完全一致；
     - **允许父目录缺失**：`Absent` 目标或其父目录已被用户手删且现存祖先链安全时视为幂等通过；`Bytes` 目标父目录缺失时只要最高现存祖先安全且非重解析点即通过预检；若目标存在且为目录或符号链接/目录联接则整体中止；`Oversized` 条目不改盘，不阻断其他条目还原。
  2. **Phase 2（内存备份 + 磁盘还原 + 安全空目录清理）**：
     - 预读待写回/删除且已存在的目标文件内容作内存紧急回滚缓冲；
     - 对 `Bytes` 条目若父目录缺失则经 `create_missing_parents_safely` 安全逐级重建并二次核验后写回原字节并 `flush()`；对 `Absent` 条目若文件存在则二次核验非重解析点后删除（已不存在则幂等跳过）；`Oversized` 条目跳过；
     - 对去重后按路径组件深度**由深到浅**排列的 `created_parents`，逐个先经 `symlink_metadata` 与 `is_symlink_or_reparse_link` 确认是真实普通目录（排除符号链接与 Windows 目录联接），再仅调用 `fs::remove_dir`（严禁 `remove_dir_all`），遇到 `NotFound`、`DirectoryNotEmpty` 或非目录/重解析点即静默跳过；
     - 若中途任一写/删失败，先尽力用内存缓冲恢复本批已改文件并直接返回错误，绝不进入 Phase 3。
  3. **Phase 3（SQLite 单事务截断与会话状态重置）**：
     - 磁盘全部还原成功后调用 `storage.rewind_session_to` 原子截断三表并重算 `updated_at_ms`；
     - 清空 `SessionApprovalStore` 中该会话的会话级授权（fail-closed）；
     - 回退第 1 条用户消息时保留 `sessions` 行与 `workspace_root` 绑定，返回最新 `SessionDetailDto` 与 `restoredPrompt`。

### 4. 双端 IPC 命令与 DTO 冻结契约

新增 2 个 Tauri 命令 `preview_rewind` 与 `rewind_session`（`src-tauri` 命令总数由 23 增至 25），全部 `serde(rename_all = "camelCase")`，输入结构体均标 `deny_unknown_fields`：

- **入参 `RewindSessionInput`**（`preview_rewind` 与 `rewind_session` 共用）：
  - `{ sessionId: string, messageId: string }`
  - 边界校验：`sessionId`/`messageId` 为空、会话不存在、目标消息不在该会话中、或目标消息非 `Role::User` → 返回 `IpcErrorCode::InvalidInput`；会话处于活跃槽位 → 返回 `IpcErrorCode::RunAlreadyActive`。
- **`preview_rewind` 出参 `RewindPreviewDto`**：
  - `sessionId: string`
  - `messageId: string`
  - `targetContent: string`（目标用户消息待回填原文）
  - `removedUserTurns: number`（本次将被清除的用户轮次总数，含目标本轮，≥ 1）
  - `subsequentUserTurns: number`（目标之后的额外轮数，等于 `removedUserTurns - 1`）
  - `affectedFiles: RewindAffectedFileDto[]`，每项含 `{ displayPath: string, canonicalPath: string, workspaceRoot: string, insideWorkspace: boolean, action: "restore" | "delete" | "unrestorable", unrestorableByteLen?: number }`
  - `hasTerminalExec: boolean`（扫描 `traces(turn_seq >= target_turn_seq)` 及兜底 `messages(seq >= target_seq)` 中的 `ToolUse` 块是否含 `terminal_exec`）
  - `blockedReason?: string`（任一涉及工作区目录缺失或 Phase 1 预检发现冲突时返回明确原因）
- **`rewind_session` 出参 `RewindSessionResultDto`**：
  - `{ detail: SessionDetailDto, restoredPrompt: string, restoredFileCount: number, deletedFileCount: number, skippedUnrestorableCount: number }`

### 5. 前端时间戳与辅助操作规范

- **时间戳格式与位置**：统一使用本地时区 24 小时制 `yyyy-MM-dd HH:mm:ss`（`text-meta text-fg-secondary tabular-nums`）。用户气泡下方右对齐与操作按钮同行常显；助手最终回复最下方左对齐仅在非 `streaming` 终态后常显，多步 ReAct 仅在整轮最底显示一次。
- **用户消息操作按钮**：同行左侧放置「复制」与「回退」图标按钮，常驻固定布局占位且默认 `opacity-0 pointer-events-none`，仅在悬停或键盘聚焦（`group-hover` / `group-focus-within`）时切为 `opacity-100 pointer-events-auto`，避免未悬停误点与时间文字水平跳动。
  - 「复制」：复制原始 `message.content`，切换勾选图标 1.5s，剪贴板不可用静默不打断，生成中始终可用。
  - 「回退」：单一图标按钮（不设二级选择菜单），生成中、非桌面预览态或消息尚未锚定落盘 ID/时间时禁用。
- **确认弹窗与重填聚焦**：点击回退先调用 `previewRewind`，打开复用 `src/lib/ui/dialog.tsx` 的确认弹窗（默认焦点落在「取消」）：按预览数据展示后续清除轮数、受影响文件清单（含工作区外/跨工作区提示与超限不可还原说明）、无文件变更提醒、`terminal_exec` 不可回退警示；存在 `blockedReason` 时内联标明原因并禁用确认按钮。确认成功后先提交新消息列表并关闭弹窗（卸载已失效的原触发按钮），再将 `restoredPrompt` 回填输入框并在提交后聚焦输入框（避免 `Dialog` 卸载时的 `previousFocusRef` 回焦抢占输入框焦点）；同时清理本会话 `lastTerminal`、递增 `loadSeq`、裁剪失效审批。

## 备选方案与放弃原因

1. **用 Git worktree / `git stash` 自动追踪与回滚改动**：普通非 Git 工作区无法生效，且容易覆盖用户手动编辑的文件。采用 `file_write` / `file_edit` 写前二进制快照零外部依赖且不误伤手动改动。
2. **仅在 `Hook::before_tool` 外部读取文件快照**：绕不开相对路径/区外路径/符号链接 TOCTOU 竞争，也无法精准获知 `file_write` 实际新建的父目录。放在 `tool-fs` 沙箱核验后写盘前采集、`flush()` 后触发更安全。
3. **强制所有快照必须等于会话当前绑定的 `workspace_root`**：若会话跨轮切换过工作区（`W1 → W2`），回退第 1 轮会同时命中 `W1` 与 `W2` 形成不可解死锁。改为按快照各自记录的 `workspace_root` 独立验证目录存在与安全边界，彻底消除死锁。
4. **先截断 SQLite 再还原磁盘，或提供「仅回退对话 / 连同文件」二选一菜单**：先删库再改盘若遇文件锁/权限错误会丢失快照导致不可重试；单一默认回退语义已由人类确认，交互更克制直接。

## 后果（好的和坏的）

- **好的**：实时与历史时间戳完全同源精确；回退具备清晰预览、并发互斥、工作区内外全祖先重解析点防护、跨工作区无死锁、缺失父目录兼容及先盘后库原子性保障；首版前无历史迁移负担。
- **坏的**：SQLite 版本升至 v5 会重置本地历史库；单文件超过 2 MiB 的覆盖写入只保留告警不可自动回退以避免无界内存膨胀；需同步更新全仓 `Storage` 实现、`AgentEvent` 穷举匹配（含 `approval-policy`）与双端 IPC 黄金夹具。

## 如何机械地守住这个决策

- `crates/agent-core/tests/layering.rs` 与 `manifest.rs`：确保新增事件与快照 SPI 不引入 Tokio、SQLite 或 Tauri 依赖。
- `crates/tool-fs/src/lib.rs` 依赖白名单与 `#![forbid(unsafe_code)]`：快照捕获通过 `agent-core` 同步 trait 注入，禁引 `storage-sqlite`，路径前缀剥离与禁用模式复用 `workspace-sandbox`（守住 `workspace_layering.rs` G-07）。
- `src-tauri/tests/layering.rs`、`config_contract.rs`、`ipc_contract.rs`：非 `lib.rs` 模块仅通过 `Arc<dyn Storage>` 操作快照与截断；命令数锁定为 25 个并核对 `capabilities/default.json`；黄金夹具锁定双端 DTO 字段与流事件。
- `eslint.config.js` 与 `harness/eslint/design-guard.js`：前端时间使用 `text-meta text-fg-secondary tabular-nums`，禁 `text-fg-tertiary`；新增前端模块遵守 `<= 650` 行、`useState <= 8`、`Props <= 15`（G-06）。
