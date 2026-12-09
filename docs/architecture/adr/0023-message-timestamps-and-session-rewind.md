---
status: proposed
updated: 2026-12-09
---

# ADR-0023：对话消息时间戳、用户消息复制与会话回退契约

## 背景

当前桌面助手存在三项体验缺口：

1. 对话消息缺乏发送与回复完成时间展示，用户难以回溯各轮耗时与上下文时间点。
2. 用户气泡没有快捷复用原文与就地重发的入口，修改旧提问重跑需要手动全选复制并新建会话。
3. 内置文件工具 `file_write` / `file_edit` 已能直接修改工作区内外文件，但撤销多轮对话或误改文件时只能人工逐个还原。

同时，后端用户消息在落盘后才生成真实顺序号与ID（`{session_id}:msg:{seq}`），而前端流式发出时先使用临时 ID（`msg-N`）；助手多步 ReAct 可能跨多次模型与工具调用，必须保证实时流式视图与冷启动从 SQLite 重新加载的 `id` 与毫秒时间戳严格一致。

## 决策

### 1. 权威消息时间戳与实时 ID 锚定契约

- **权威字段**：沿用 `StoredMessage.created_at_ms` 与 `TraceEntry.created_at_ms`，不在前端用到达时间估算持久时间戳。
  - `ChatMessageDto` 新增必填字段 `createdAtMs: number`（Rust `created_at_ms: i64`）。
  - 用户消息取 `StoredMessage.created_at_ms`；助手逻辑回合取本轮最后一个已落盘 `TraceEntry.created_at_ms`（若存在边界取消/失败轨迹则取末条轨迹，无轨迹的纯文本兼容消息回落至 `assistants.last().created_at_ms`）。
- **流式锚定事件**：
  - `agent-core` 在 `init_turn_state` 调用 `append_messages` 持久化用户消息成功后，立即发出 `AgentEvent::UserMessagePersisted { session_id, message_id, turn_seq, created_at_ms }`，投影为 `ChatStreamEvent::UserMessageCommitted { messageId, turnSeq, createdAtMs }`。前端收到后将乐观消息的临时 ID（`msg-N`）就地替换为权威 `messageId` 并写入 `createdAtMs`，确保本轮刚发送完未切换会话即可点击回退。
  - `AgentRuntime` 在 `TurnState` 中记录本轮助手/轨迹末次成功写库时间 `last_assistant_persisted_at_ms`；`AgentEvent::RunFinished` 与 `ChatStreamEvent::RunFinished` 均新增 `finished_at_ms: i64`（优先取 `last_assistant_persisted_at_ms`，仅当尚未落盘任何步轨迹时兜底 `now_unix_ms()`）。实时终态时间与重启重投影时间精确对齐到同一毫秒，涵盖 `completed` / `cancelled` / `max_steps_exceeded` / `failed` 四个终态；`streaming` 运行中不渲染回复时间。

### 2. 用户消息辅助操作与前端回退状态契约

- **时间戳格式与样式**：前端统一用本地时区 24 小时制 `yyyy-MM-dd HH:mm:ss`（`text-meta text-fg-secondary tabular-nums`）。用户气泡下方右对齐与操作按钮同行常显；助手最终回复最下方左对齐仅在非 `streaming` 终态后常显，多步 ReAct 只在整轮末尾显示一次。
- **用户消息操作按钮**：同行左侧放置「复制」与「回退」图标按钮，常驻固定宽度布局并通过透明度/悬停/键盘聚焦显隐（`opacity-0` 配合 `group-hover` / `group-focus-within`），避免触发显隐时导致右侧时间文字水平跳动。
  - 「复制」：复制原始 `message.content`，反馈沿用代码块策略（切换勾选图标 1.5s，剪贴板不可用静默不打断），生成中始终可用。
  - 「回退」：单一按钮不设二级选择菜单；生成中或非桌面预览态禁用。
- **确认与重填流程**：点击回退先调用 `preview_rewind`，再打开复用 `src/lib/ui/dialog.tsx` 的确认弹窗（默认焦点落在「取消」）：列出后续清除轮次数（若非末轮）、每条受影响文件的路径与动作（`恢复原内容` / `删除新建文件` / 超限保护提示）、无文件变更明确提示、以及 `terminal_exec` 不可自动回退警示。确认成功后调用 `rewind_session`，前端清理本会话 `lastTerminal` 终态缓存、递增列表加载序号防止旧请求回写、裁剪过期审批卡片、将目标消息原文回填至当前会话输入框并聚焦。回退第 1 条消息时保留会话与已绑定工作区，消息列表回到空态。

### 3. 文件工具变更快照捕获与 SQLite Schema v5 存储

- **SPI 与解耦**：`agent-core::spi` 新增 `FileSnapshotRecorder` trait 与 `Storage` 三个方法（`append_file_snapshots`、`load_file_snapshots_from`、`rewind_session_to`），`ir` 新增 `FileSnapshotRecord`、`FileSnapshotPreState`（`Absent` / `Bytes(Vec<u8>)` / `Oversized { byte_len: u64 }`）与 `created_parents: Vec<String>`。`tool-fs` 仅通过可选 `Arc<dyn FileSnapshotRecorder>` 注入回调，不引入数据库依赖；`src-tauri` 除 `lib.rs` 外严格只通过 `Arc<dyn Storage>` 读写快照与截断。
- **捕获时机与上限保护**：`tool-fs` 在 `file_write` / `file_edit` 通过全部路径解析、禁用模式、符号链接/目录联接与 TOCTOU 检查后，于截断/覆盖写盘前读取原状态：`file_edit` 复用受 `MAX_EDIT_FILE_BYTES`（2 MiB）约束的原始字节；`file_write` 对已存在文件做上限 `2 MiB` 的分块读取（含 `CancelToken` 检查），超过上限记录 `Oversized` 标记而不读爆内存；写盘并 `flush()` 成功后方才触发记录并同步登记 `create_missing_parents_safely` 实际新建的父目录列表 `created_parents`。所有原字节以二进制 `BLOB` 保存，无损覆盖非 UTF-8 与二进制文件。
- **Schema v5 与归并规则**：按发布前政策不做旧库迁移，`storage-sqlite` 的 `CURRENT_SCHEMA_VERSION` 升至 `5`，新增 `file_snapshots` 表及 `(session_id, turn_seq, path_key)` 唯一约束（`path_key` 已剥离 Windows `\\?\` 前缀并在 Windows 上做大小写折叠）。同轮内多次修改同一路径通过内存去重与 SQLite `INSERT OR IGNORE` 只保留首次写入前原状；跨轮预览/回退时对 `turn_seq >= target_turn_seq` 的快照按 `turn_seq ASC, created_at_ms ASC, id ASC` 遍历，按 `path_key` 仅保留区间内最早快照；回退时合并涉及新建文件创建的全部 `created_parents` 供空目录清理。`turn_runner` 在 `AgentRuntime` 结束返回后、释放 `RunRegistry` 槽位前强制刷盘挂起快照，避免工具写盘瞬间取消导致快照漏写。

### 4. 回退并发互斥、安全不变量与原子执行顺序

- **并发互斥**：`RunRegistry::SessionSlot` 新增 `Rewinding` 变体与 `RewindSlotGuard`。`preview_rewind` 与 `rewind_session` 在会话存在任意活跃槽位（`Running` / `Deleting` / `UpdatingWorkspace` / `Rewinding`）时立即返回 `RUN_ALREADY_ACTIVE`；持有 `Rewinding` 期间拒绝并发发消息、删会话、切工作区或重入回退。
- **工作区失效或变更保护**：若受影响轮次存在可还原快照，逐条核对每条可还原快照记录的 `workspace_root` 均与会话当前绑定的规范化 `workspace_root` 一致，且该根目录仍作为真实目录存在于磁盘；若工作区已解绑、切换、跨轮次更换过工作区或目录失效，在预检阶段即拒绝执行并提示重新绑定原工作区，不盲目写盘或删除历史。曾通过审批修改的工作区外路径标记 `inside_workspace = false`，预览中显式提示位于工作区外，经用户确认后按同样安全规则还原。
- **三阶段原子顺序（严禁先删库再改盘）**：
  1. **Phase 1（`tool-fs` 全量预检）**：逐条检验目标路径及从工作区根向下的所有现存祖先，命中当前禁用路径模式、发现符号链接或目录联接（重解析点）、或目标路径已变为目录时整体中止；`Oversized` 条目保留当前文件并在预览明示不可自动还原；`Absent` 条目若文件已被用户提前删除视为幂等完成。
  2. **Phase 2（内存备份 + 磁盘还原）**：预读待改写/删除目标的当前内容作紧急回滚缓冲，依次执行原字节写回或删除新建文件，随后仅对 `created_parents` 按由深到浅顺序尝试 `remove_dir`（绝不使用 `remove_dir_all`，遇到非空、已不存在或目录联接即静默跳过，绝不误删用户原有空目录或手动文件）。若中途任一写/删失败，先尽力用缓冲恢复本批已改文件并直接返回错误，绝不进入 Phase 3。
  3. **Phase 3（SQLite 单事务截断与会话状态重置）**：磁盘全部还原成功后，在单次 `BEGIN IMMEDIATE` 事务中删除 `messages(seq >= target_seq)`、`traces(turn_seq >= target_turn_seq)`、`file_snapshots(turn_seq >= target_turn_seq)`，并重算 `sessions.updated_at_ms = MAX(created_at_ms, 剩余消息与轨迹最大 created_at_ms)`；随后清空 `SessionApprovalStore` 中该会话的会话级授权（fail-closed），返回最新 `SessionDetailDto`。

### 5. `terminal_exec` 感知与首轮回退边界

- **终端命令提示**：`preview_rewind` 扫描 `turn_seq >= target_turn_seq` 的 `traces` 及兜底 `messages` 中的 `ToolUse` 块；若出现 `terminal_exec`，返回 `hasTerminalExec: true` 由前端提示终端命令改动不会自动回退。
- **第 1 条用户消息边界**：回退第 1 条用户消息仅清空三张子表与审批，不删除 `sessions` 行与 `workspace_root` 绑定。

## 备选方案与放弃原因

1. **用 Git worktree / `git stash` 自动追踪与回滚改动**：普通非 Git 工作区无法生效，且用户手动修改与 AI 工具修改混在同一工作树时难以精准剥离。采用按 `file_write` / `file_edit` 写前快照追踪无需 Git 依赖且绝不误伤未通过内置文件工具改动的手动文件。
2. **仅在后端 `Hook::before_tool` 里外部读取文件快照**：绕不开相对路径/工作区外路径/符号链接 TOCTOU 竞争，也无法精准获知 `file_write` 实际新建了哪些父目录；放在 `tool-fs` 通过沙箱验证后截断前采集、`flush()` 后触发记录更安全。
3. **先截断 SQLite 再还原磁盘，或提供「仅回退对话 / 连同文件」二选一菜单**：先删库再改盘若遇文件锁/权限错误会导致快照丢失无法重试；二选一菜单已由产品确认为单一默认语义，精简交互降低误触成本。
4. **仅前端记录时间戳并忽略实时用户 ID 映射**：网络/渲染调度会导致实时时间与数据库跨秒偏差，且临时 `msg-N` 无法直接支撑发送完当轮立即点击回退。

## 后果（好的和坏的）

- **好的**：实时与历史时间戳完全同源精确；回退具备清晰预览、并发互斥、工作区外与符号链接防护及先盘后库原子性保障，避免部分失败造成状态撕裂；首版前无历史迁移负担。
- **坏的**：SQLite 版本升级会重置本地历史库；单文件超过 2 MiB 的覆盖写入只保留告警不可自动回退，以避免无界内存膨胀；需同步更新 10 处测试与生产 `Storage` 实现与双端 IPC 黄金夹具。

## 如何机械地守住这个决策

- `crates/agent-core/tests/layering.rs` 与 `manifest.rs`：确保 `agent-core` 新增事件与快照 SPI 不引入 Tokio、SQLite 或 Tauri 依赖。
- `crates/tool-fs/src/lib.rs` 依赖白名单与 `#![forbid(unsafe_code)]`：快照捕获通过 `agent-core` trait 注入，禁止引入 `storage-sqlite` 或不安全路径原语，路径脱敏与禁用模式必须复用 `workspace-sandbox`。
- `src-tauri/tests/layering.rs` 与 `workspace_layering.rs`：强制非 `lib.rs` 模块仅通过 `agent_core::Storage` 操作快照与截断（禁直引 `storage_sqlite`）；`approval.rs` 保持工具名零感知；新增 `preview_rewind` / `rewind_session` 命令纳入 `config_contract.rs`（共 25 个命令）与 `capabilities/default.json` 校验。
- `src/test/ipc-golden-contract.test.ts` 与 `src-tauri/tests/ipc_contract.rs`：锁定 `createdAtMs`、`user_message_committed`、`finishedAtMs` 与回退 DTO 黄金契约。
- `eslint.config.js` 与 `harness/eslint/design-guard.js`：前端时间戳遵循 `text-meta text-fg-secondary tabular-nums`，禁止将 `text-fg-tertiary` 用于可读时间文本，保持组件与 Hook 单文件生产代码 `<= 650` 行。
