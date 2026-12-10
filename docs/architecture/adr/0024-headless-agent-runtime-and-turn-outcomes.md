---
status: accepted
updated: 2026-12-10
---

# ADR-0024 无头运行时抽离、显式回合终态记录与前端共享/开发隔离层契约

演进 [ADR-0003](0003-layering-enforcement.md)、[ADR-0006](0006-ui-design-system-and-harness.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md)、[ADR-0020](0020-architecture-boundaries-and-primitives-extraction.md)、[ADR-0021](0021-config-file-split-and-provider-presets.md) 与 [ADR-0023](0023-message-timestamps-and-session-rewind.md)。

## 背景

2026-12-10 全仓结构审计暴露出四类影响 M2（无头 CLI/Server、TS 插件宿主与 MCP）演进的结构债：

1. **桌面壳反向膨胀为业务宿主**：`src-tauri/src/` 累计约 9,000+ 行生产代码（占全后端约 26%），滞留了配置与预设子系统（2,862 行）、运行时审批会话记忆（`src-tauri/src/approval.rs`）、20 字段跨 9 文件的 `ChatRuntime` 上帝结构体、`InMemoryStorage`、三阶段回退编排与 `session_projection.rs`，`src-tauri/src/lib.rs` 为配合集成测试暴露了 120+ 内部符号。实测全量 `tauri::` 引用证实：除桌面壳 `lib.rs`/`commands.rs`/`navigation.rs`/`keychain.rs` 外，其余约 8,000 行业务代码仅耦合 3 个极薄符号——`tauri::Url::parse`（3 处）、`tauri::async_runtime::{spawn, spawn_blocking, JoinHandle}`（11 处）与 `tauri::ipc::Channel`（2 处）。
2. **`StepTrace::boundary` 伪步骤哨兵行**：`crates/agent-core/src/runtime/mod.rs:200` 在步间取消点向 `traces` 表写入 `model: None` 的空 `Cancelled` 行，`src-tauri/src/session_projection.rs:147-152` 依赖启发式 `is_step_boundary_marker` 将其过滤，既污染 Trace 语义又在实时与历史投影间引入脆弱约定。当前仍处于首个正式版本前（不做旧库迁移），具备直接演进 Schema v6 的窗口。
3. **前端分层“下沉污染”与样板页滞留**：为规避 `features` 间禁止互引，`src/lib/ui/` 混入了 `provider-icon.tsx`、`terminal-shell-icon.tsx`、`model-name.tsx`、`settings-group.tsx` 等强业务组件；`src/features/design-specimen/`（10 个文件）与生产 feature 并列存放；`src/types/app-info.ts` 脱离 `ipc-*.ts` 命名，绕过 `G-03` 约束。
4. **底层原语残留重复与体量棘轮债**：6 个 Rust 生产文件超 650 行（`security-redact/src/text.rs` 达 1,634 行），3 处 `#[allow(clippy::too_many_lines)]` 未清零，12 个生产文件尾部内联 524～987 行 `#[cfg(test)]`；三协议 Provider 仍在 `encode`/`sse`/`lib` 中重复公共代码；`tool-fs/src/helpers.rs` 越界承接路径等价辅助，`storage-sqlite/src/lib.rs` 仍保留 `security_redact` 兼容重导出。

## 决策

### 1. 抽离无头 `crates/agent-runtime` 与 `src-tauri` 薄壳回归（`T-075`）

- **新增独立无头 crate `crates/agent-runtime/`**：
  - 承接原 `src-tauri/src/` 中全部非桌面领域子系统：配置与预设（`config_store`、`provider_config`、`provider_presets`、`policy_config`、`settings_config`、`model_refs`）、全套 IPC `dto/`（含从 `commands.rs` 迁入的 `AppInfo`）、`session_projection`、`workspace`、统一模块化的运行期审批子域 `approval/{mod,session,assembly}.rs`（整合并收口原 `src-tauri/src/approval.rs` 中的 `SessionApprovalStore`、`SessionApprovalHook`、`SessionAlwaysGrant`、`validate_always_upgrade`、`is_eligible_for_session_always` 及原 `src-tauri/src/approval/assembly.rs` 中的 `DEFAULT_DENIED_PATH_PATTERNS` 与工作区工具/策略装配，消除 `approval.rs` + `approval/assembly.rs` 风格混用，同时保持 `crates/approval-policy` 仅承载无状态策略评估引擎且零 `tool-terminal`/`dto` 依赖），以及 `runtime/*`（`InMemoryStorage`、`TurnFileSnapshotHook`、`rewind_ops`、`turn_runner`、`profile_ops`、`model_sync`、`model_probe`、`terminal_ops`、`session_ops`、`approval_flow`、`registry`、`progress`）。
  - **依赖边界冻结**：`crates/agent-runtime` 生产依赖闭包**严禁**包含 `zach-agent`、`tauri*`、`wry`、`tao`、`keyring`、`storage-sqlite`、`rusqlite`、`libsqlite3-sys`；`Storage` 与 `CredentialStore` 通过构造/builder 参数注入。
  - **唯一流通道抽象**：在 `crates/agent-runtime` 定义 `pub trait StreamSink: Send + Sync { fn send(&self, envelope: ChatStreamEnvelope) -> Result<(), String>; }`，替代 `tauri::ipc::Channel<ChatStreamEnvelope>`；用 `url::Url` 替代 `tauri::Url`，用 `tokio::task::{spawn, spawn_blocking, JoinHandle}` 替代 `tauri::async_runtime`。
  - **拆解 `ChatRuntime` 上帝结构体**：沿用类型名 `ChatRuntime`（避免与 `agent_core::AgentRuntime` 撞名），将原 20 个扁平字段重组为 4 个组合式内部子状态/服务（配置与写锁域、会话与执行槽位域、审批域、运行编排与外部客户端域），对外保留全部命令方法签名不变。
  - **消除重复小工具与套壳**：统一 `now_unix_ms`、`duration_to_ms`、`is_first_token_*` 判定、`ToolOutput` 脱敏遍历与 `validate_model`（复用 `provider_common::normalize_model_id`）；删除 `src-tauri/src/stream_redact.rs`，在 `crates/agent-runtime` 内直接以薄类型别名/构造辅助复用 `security_redact::LineRedactor<(String, ToolOutputChannel)>`（保持 `security-redact` 零 `agent-core` 依赖，严守 `G-01`）。
- **`src-tauri/` 回归约 800 行纯桌面薄壳**：
  - 仅保留 `main.rs`、`lib.rs`（窗口装配、Tauri plugin 初始化、在 `.setup` 中构造 `SqliteStorage` 与 `KeychainCredentialStore` 并注入 `agent_runtime::ChatRuntime`）、`commands.rs`（25 个薄 `#[tauri::command]` + 约 10 行 `TauriChannelSink` 适配 `StreamSink`）、`navigation.rs`、`keychain.rs`。
  - 大幅收窄 `src-tauri/src/lib.rs` 的 `pub use` 暴露面；无头运行时集成测试与 `stream_redact` 测试迁入 `crates/agent-runtime/tests/`，`G-11` 运行期硬编码守卫扫描目标衔接至 `crates/agent-runtime/src/approval/`，桌面壳权限/窗口/ACL 与 Tauri command 接线测试留在 `src-tauri/tests/`。

### 2. SQLite Schema v6 显式回合终态记录，移除 `StepTrace::boundary` 哨兵（`T-076`）

- **协议无关 IR 与 `Storage` SPI 演进（`crates/agent-core`）**：
  - `ir.rs` 新增 `TurnOutcomeRecord { pub session_id: String, pub turn_seq: u64, pub run_id: String, pub outcome: RunOutcome, pub finished_at_ms: i64 }`（直接复用既有 `RunOutcome::{Completed, Cancelled, MaxStepsExceeded, Failed { error }}`）。
  - `spi.rs` 在 `Storage` 新增 2 个异步方法：
    - `record_turn_outcome<'a>(&'a self, record: &'a TurnOutcomeRecord) -> BoxFuture<'a, Result<(), CoreError>>`
    - `load_turn_outcomes<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>>`（按 `turn_seq ASC` 返回）。
  - `Storage::rewind_session_to` 契约扩展为单事务同时删除 `turn_outcomes` 中 `turn_seq >= from_turn_seq` 的记录。
- **SQLite Schema v6（`crates/storage-sqlite`，首个正式版本前不做旧库迁移）**：
  - `CURRENT_SCHEMA_VERSION` 由 `5` 升至 `6`；非 0 且非 6 版本一律拒绝打开。
  - 新增 `turn_outcomes` 表与索引：
    ```sql
    CREATE TABLE turn_outcomes (
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        turn_seq INTEGER NOT NULL,
        run_id TEXT NOT NULL,
        outcome_kind TEXT NOT NULL,
        error TEXT NULL,
        finished_at_ms INTEGER NOT NULL,
        PRIMARY KEY (session_id, turn_seq)
    );
    CREATE INDEX idx_turn_outcomes_session_turn
        ON turn_outcomes (session_id, turn_seq ASC);
    ```
  - `outcome_kind` 冻结为 `"completed"` | `"cancelled"` | `"max_steps_exceeded"` | `"failed"`；`Failed { error }` 写入前强制经 `security_redact::redact_text` 脱敏；同 `(session_id, turn_seq)` 以 `ON CONFLICT DO UPDATE` 覆盖为最新终态并同步推进 `sessions.updated_at_ms = MAX(updated_at_ms, finished_at_ms)`；`rewind_session_to` 的 `COALESCE` 重算 `sessions.updated_at_ms` 同步纳入 `turn_outcomes.finished_at_ms`。
- **运行时与历史投影语义**：
  - `agent-core/src/runtime/` 彻底删除 `StepTrace::boundary`；在 `TurnState` 建立后的**全部**终态收口路径（含 `TurnState` 消费/借用方法及 `step.rs:430`、`tool_dispatch.rs:426,466,496` 步内直调取消分支，统一收口到 `&mut self` 或公共终态辅助）先计算 `finished_at_ms`（优先 `last_trace_persisted_at_ms`，其次 `last_assistant_msg_persisted_at_ms`，无则 `now_unix_ms()`），单次尽力调用 `storage.record_turn_outcome`（落盘失败不覆盖原始取消/错误），再发出携带同一 `finished_at_ms` 的 `AgentEvent::RunFinished`。自由函数 `state::finish_cancelled` / `state::finish_failed` 仅由 `init_turn_state`（用户消息尚未落盘、未建立 `TurnState`）调用且绝不写 `turn_outcomes`，避免误覆上一轮终态。
  - `session_projection.rs` 彻底删除 `is_step_boundary_marker`，读取 `turn_outcomes` 映射各 `turn_seq` 的权威 `status` 与 `created_at_ms`（缺失终态记录时回退末条 `TraceEntry.status`）；`get_session_detail` 与 `rewind_ops.rs` 均须加载并传入 `turn_outcomes`；严格保留 `parts.is_empty() && steps.is_empty()` 返回 `None` 的既有空轮不捏造气泡契约。

### 3. 前端分层扩展：`shared` 业务共享层与 `dev-only` 开发隔离层（Wave 2）

- 前端单向分层调整为：`types → lib（纯通用原语）→ shared / services → features → app`：
  - `src/shared/` 承接跨 feature 业务共享组件与纯元数据（`provider-icon.tsx`、`terminal-shell-icon.tsx`、`model-name.tsx`、`settings-group.tsx`、内置工具元数据与公共筛选），允许依赖 `types`/`lib`/`shared`，禁止依赖 `services`/`features`/`app` 与 `@tauri-apps/*`。
  - `src/lib/ui/` 回归纯无头基础 UI 原语与通用交互 Hook，不依赖业务 IPC DTO。
  - `src/types/app-info.ts` 重命名为 `src/types/ipc-app-info.ts`，统一纳入 `types-ipc` 与黄金契约；`src/types/ipc-chat.ts` 中仅前端产生的 `"running"` 态迁入 `src/types/ui-chat.ts`。
- 新增 `src/dev/`（ESLint `boundaries` 记为 `dev-only` 层）：
  - 将 `src/features/design-specimen/` 迁至 `src/dev/design-specimen/`；仅 `app` 允许经 `import.meta.env.DEV ? lazy(...) : null` 动态导入，禁止任何业务层引用；删除其高耦合自测 `DesignSpecimen.test.tsx`（对齐 `testing-strategy.md` 第 1 节），保留 `ci.yml` 中 `dist` 产物不含 `data-design-specimen` 的构建检查。

### 4. 底层原语归位与去重（`T-074`）

- 将 `crates/tool-fs/src/helpers.rs` 的跨平台路径键与等价判定（`snapshot_path_key`、`workspace_roots_equivalent`）下沉至 `crates/workspace-sandbox/`。
- 将三协议 Provider 残留的公共请求校验、图片/工具编码辅助与 OpenAI Wire/重试辅助下沉至 `crates/provider-common/`。
- 删除 `crates/storage-sqlite/src/lib.rs:30-33` 历史 `security_redact` 兼容重导出与 `crates/tool-terminal/src/process.rs` 单实现 `TreeKiller` trait；将超 650 行 Rust 生产文件拆至 ≤ 650 行并消除全部 3 处生产 `#[allow(clippy::too_many_lines)]`，超 250 行内联 `#[cfg(test)]` 迁至独立 `tests.rs` 或 `tests/`。

## 备选方案与放弃原因

- **备选 A：保留业务在 `src-tauri`，只拆内部模块**。虽改动面更小，但无法解除非桌面业务对 `tauri` 与 `keyring` 的编译耦合，违背 `overview.md` 独立编译无头服务或 CLI 的长期定位；实测仅 16 处极浅耦合，抽离 `crates/agent-runtime` 性价比高。
- **备选 B：彻底退役删除 `design-specimen`**。会丧失 `ADR-0006` 零误报视觉 token 标尺能力；迁至独立 `src/dev/` 并通过 ESLint `dev-only` 层与构建产物检查隔离，既清净了 `src/features/` 又保留了样板页价值。
- **备选 C：暂留 `StepTrace::boundary` 哨兵行到首个正式版之后**。正式版发布后将受向后兼容迁移成本束缚；当前处于发布前删库重建阶段，一次性升级 Schema v6 消除哨兵成本最低。

## 后果（好的和坏的）

- **好的**：`src-tauri/` 缩减约 90% 回归薄壳，后端无头运行时可直接被 CLI/Server/测试复用；Trace 表不再夹带伪步骤哨兵，实时与历史终态天然同源；前端通用原语、业务共享组件与开发样板彻底解耦；全仓后端体量基线与 `too_many_lines` 豁免清零。
- **坏的**：Workspace 新增 `crates/agent-runtime`；SQLite Schema 升级至 v6 需删除旧本地 `.sqlite` 库重建（发布前可接受）；`T-075` 迁出运行时时需同步调整原 `src-tauri/tests/` 与 `src/test/ipc-golden-contract.test.ts` 的路径引用。

## 如何机械地守住这个决策

- **Rust 依赖与无头边界（`src-tauri/tests/workspace_layering.rs` 与 `layering.rs`）**：新增 `agent-runtime` 生产依赖闭包断言（严禁 `tauri*`/`wry`/`tao`/`keyring`/`storage-sqlite`/`rusqlite`），维持 `approval-policy` 无 `tool-fs`/`tool-terminal` 依赖、`security-redact` 无 `agent-core` 依赖；将 `G-11` 运行期硬编码守卫衔接至 `crates/agent-runtime/src/approval/`，锁定 `src-tauri` 仅通过 `commands.rs` 暴露 IPC 且全仓不包含 `StepTrace::boundary` / `is_step_boundary_marker`。
- **Schema v6 与全仓 `Storage` 契约**：`crates/storage-sqlite/tests/storage_sqlite.rs` 锁死 `CURRENT_SCHEMA_VERSION == 6`、拒绝 v5 库、校验 `turn_outcomes` 脱敏与 `rewind_session_to` 四表原子截断；Rust 编译器强制全仓 12 个 `impl Storage` 同步实现新 trait 方法。
- **前端分层与开发隔离（`eslint.config.js` + `harness/eslint/design-guard.js` + `src/test/` + `.github/workflows/ci.yml`）**：`boundaries/elements` 新增 `shared` 与 `dev-only` 元素及违规样例单测；Wave 2 迁移图标与 `design-specimen` 时同步更新 `design-guard.js`（`BRAND_ICON_FILE` 指向 `src/shared/`）与 `src/test/{design-guard,design-tokens}.test.ts`、`src/app/App.test.tsx` 路径断言；`ci.yml` 继续锁死 `dist` 不含 `data-design-specimen`。
- **体量与豁免清零（`hx check arch` + `harness/arch-baseline.json`）**：每批完成后收紧并最终清零 `max_prod_lines` 与 `allow_too_many_lines`。
