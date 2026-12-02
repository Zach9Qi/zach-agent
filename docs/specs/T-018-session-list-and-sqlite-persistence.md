---
status: todo
updated: 2026-12-02
task: T-018
---

# T-018 左栏会话持久化、列表与切换

## 目标
将 `src-tauri` 接入单文件 `SqliteStorage` 持久化并实现会话列表、详情加载、重命名与级联删除 IPC，在左栏提供按时间分组的多会话列表、切换、行内重命名、安全删除、TOCTOU 竞态防护及重启恢复能力。

## 范围
- **做**：
  - **SPI 与 SQLite 会话管理（`crates/agent-core/`、`crates/storage-sqlite/`）**：
    - 按 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 3 节为 `agent_core::Storage` 新增 `rename_session`（仅改 `title`，不动 `updated_at_ms`；未命中返回 `Ok(None)`）与 `delete_session`（`ON DELETE CASCADE` 级联清理子表；返回 `bool`），并同步更新工作区全部 6 个实现（`NoopStorage`、`SqliteStorage`、`InMemoryStorage` 及 3 个测试桩）。
    - `SqliteStorage::open(path)` 在打开前自动 `create_dir_all` 缺失父目录；补齐重命名/级联删除单测与集成测试。
  - **运行时持久化、TOCTOU 互斥与 IPC 桥接（`src-tauri/`）**：
    - `src-tauri/Cargo.toml` 引入 `storage-sqlite`；`lib.rs` 的 `.setup` 打开 `app.path().app_data_dir().join("zach-agent.sqlite")` 并注入 `ChatRuntime::with_storage`；文件损坏或高版本拒绝启动且绝不覆盖既有文件。
    - 升级 `RunRegistry` 支持 `SessionSlot::Running | SessionSlot::Deleting` 与 RAII `DeleteSlotGuard`（`try_acquire_delete`）；`spawn_message_run` 在 `try_acquire` 拿到 `Running` 槽位**之后**对指定 `session_id` 二次校验 `storage.get_session` 存在（缺失即释放槽位报 `INVALID_INPUT`），消除删除与发消息的异步 TOCTOU 竞态。
    - 按 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 4–5 节在 `dto.rs`、`runtime.rs`、`commands.rs`、`lib.rs`、`build.rs`、`capabilities/default.json`、`tests/config_contract.rs` 同步新增 4 个最小授权命令：`list_sessions`、`get_session_detail`、`rename_session`（标题先 `trim()`：非空、`chars().count() <= 120`、禁控制字符）与 `delete_session`（运行/删除中报 `RUN_ALREADY_ACTIVE`；缺失会话幂等 `Ok({ deleted: false })`）。
    - 实现 `project_session_detail`：按 `Role::User` 划分回合，逻辑 `role: "assistant"` 消息的 `content` **仅提取回合内 `Role::Assistant` 的 `ContentBlock::Text` 块**（过滤空串按 `"\n\n"` 连接），**严禁将 `Role::Tool`（`ToolResult`）文本、`ToolUse`、`Thinking.opaque` 或 `RedactedThinking.opaque` 混入正文**，不输出独立 `role: "tool"` 消息；冻结 `T-018` 基础 `ChatMessageDto { id, role, content, status? }` 契约。
  - **左栏多会话列表与状态管理（`src/types/chat.ts`、`src/services/chat.ts`、`src/features/window-chrome/`、`src/app/App.tsx`）**：
    - 按 [patterns.md](../design/patterns.md) 第 2 节与 [tokens.md](../design/tokens.md) 语义类新增 `SessionList.tsx` 并接入 `Sidebar.tsx`：按本地日期分组（`今天` / `昨天` / `更早`，标题 `text-meta text-fg-secondary`）、单行 `34px` `rounded-sm` `truncate` `text-ui`、选中态 `bg-fill-selected text-fg font-medium`；悬停或焦点内淡入重命名与删除按钮，支持行内重命名与行内轻确认删除（运行中禁用删除）。
    - **左栏对比度红线**：左栏（`Sidebar.tsx` / `SessionList.tsx`）内联错误提示直接使用 `text-danger` 落在 `bg-surface-sidebar` 上（约 4.95:1 ≥ 4.5:1），**严禁在左栏使用 `bg-danger-soft`（亮色下仅 4.29:1）与 `bg-surface-subtle`**。
    - 升级 `App.tsx`：冷启动拉取 `listSessions` 并仅在尚未有用户动作且库非空时加载 `sessions[0]`；按 `sessionId` 维护后台流与 `loadSeq` 防乱序。**行为演进说明**：支持多会话独立运行态后，点击“新建会话”或切换会话不再强制中断后台活跃流，显式停止仍走“停止生成”/`Escape` 调用 `cancel_run`，单测与 E2E 同步加强多会话并发隔离断言。
- **不做**：
  - 不修改 `AgentRuntime` Trace 写盘、Schema v2、`ChatStreamEvent` 工具扩展与步骤时间轴 UI（均归 [T-019](T-019-trace-timeline-and-persistence.md)，按 `T-018 → T-019` 顺序实施）。

## 行为规格
- 给定首次冷启动且 `app_data_dir()` 尚不存在，当初始化 `SqliteStorage` 并开启多轮对话后重启，那么自动建库恢复会话列表、`updatedAtMs` 与上下文；若数据库损坏或为不受支持高版本，拒绝启动且原文件不被篡改。
- 给定数据库注入携带 `Thinking.opaque`、`RedactedThinking.opaque` 以及 `Role::Tool(ToolResult)` 中含 `ghp_...`、`AKIA...`、`api_key=...`、`password=...`、`https://user:pass@host` 的历史记录，当调用 `get_session_detail`，那么 `SessionDetailDto` 仅含 `Role::Assistant` 的 `Text` 正文且序列化 JSON 对上述敏感串与 `opaque` 字段保持零残留。
- 给定左栏悬停/聚焦会话执行重命名与删除：合法标题保留原时间分组顺序（`updatedAtMs` 不变）；空白、控制字符或超 120 Unicode 标量值被拒报 `INVALID_INPUT` 且左栏仅以 `text-danger` 展示错误；删除中或运行中并发发起 `send_message` / `delete_session` 同步拒登 `RUN_ALREADY_ACTIVE`，且 `send_message` 在拿锁后若二次确认会话已删则立即释放锁返回 `INVALID_INPUT`。
- 给定会话 A 正在流式输出，当切换至会话 B 或新建会话，那么会话 A 继续在后台落盘且左栏显示 `6px` `animate-breathe` 点；快速连续点击多个会话时，以末次 `loadSeq` 为准无旧回包覆盖。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 与 `storage-sqlite` 契约、父目录创建、重命名不改时间、级联删除与并发测试通过，无 `#[ignore]` | `cargo test -p agent-core && cargo test -p storage-sqlite` |
| A2 | `src-tauri` 测试通过：9 命令 `mock_builder` 真实 ACL 正负向、双端黄金 DTO 契约对齐、`SessionDetailDto` 对 `Role::Tool` / `opaque` / `ghp_`/`AKIA`/`api_key=`/`password=`/`user:pass@` 零残留负向校验、TOCTOU 并发删除/发消息竞态与重启恢复 | `cargo test -p zach-agent` |
| A3 | 全工作区 Rust 门禁与前端单测（含时间分组、行内重命名/删除、防左栏使用 `bg-danger-soft`/`bg-surface-subtle` 防退化测试、后台多会话流隔离与黄金 DTO 解析）、lint、类型检查、无样板构建、Playwright E2E 与文档/测试完整性检查通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run test && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A4 | 内置浏览器亮/暗双模式截图核验左栏分组、选中态、悬停/焦点淡入按钮、行内重命名与删除确认态，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 1. 浏览器无运行时预览：起 `bun run dev` 访问 `http://127.0.0.1:1420/`；2. 亮/暗双模式列表与交互态：使用 `bun run tauri dev` 或挂载 `e2e/tauri-mock.ts` 的 Playwright 脚本采集截图核验 |

## 设计要点
- 完整契约见 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 3–6 节，遵守 [ADR-0006](../architecture/adr/0006-ui-design-system-and-harness.md) 与 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)。
- 注意 `src-tauri/tests/layering.rs` 与 `config_contract.rs` 约束，确保在合并本任务后再实施 [T-019](T-019-trace-timeline-and-persistence.md)。

## 待澄清
（无）
