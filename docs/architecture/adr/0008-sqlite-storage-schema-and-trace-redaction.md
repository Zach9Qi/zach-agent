---
status: accepted
updated: 2026-12-06
---

# ADR-0008 单文件 SQLite 存储 Schema、迁移与 Trace 脱敏契约

## 背景

[M1 执行计划](../../exec-plans/active/M1-desktop-assistant.md) 要求通过单文件 SQLite 持久化会话元数据、协议无关 IR 消息与结构化执行轨迹 Trace（[T-016](../../specs/T-016-storage-sqlite.md)），并供后续左栏会话列表（`T-018`）、步骤时间轴（`T-019`）、应用组装（`T-024`）及 M3 混合知识检索（FTS5 + 向量表）共用同一数据库文件。Schema、版本迁移、原子事务与 Trace 密钥脱敏规则跨多个任务生效，必须在 `T-016` 编码前冻结。

## 决策

### 1. 对齐 `agent_core::Storage` 现有契约

- `crates/storage-sqlite/` 直接实现 `crates/agent-core/src/spi.rs` 已冻结的 `Storage` trait（7 个异步方法：`create_session`、`get_session`、`list_sessions`、`append_messages`、`load_messages`、`append_traces`、`load_traces`），不修改 `agent-core`。
- 底层采用 `rusqlite`（启用 `bundled` 特性锁定内嵌 SQLite 版本，避免宿主系统库差异），异步方法通过阻塞线程池（`tokio::task::spawn_blocking`）执行 SQLite I/O，不阻塞异步运行时工作线程。

### 2. 连接 PRAGMA 与 `PRAGMA user_version` 版本号

- 每个数据库连接初始化时必须执行：
  - `PRAGMA foreign_keys = ON;`
  - `PRAGMA busy_timeout = 5000;`
  - 文件型数据库启用 `PRAGMA journal_mode = WAL;` 与 `PRAGMA synchronous = NORMAL;`（`:memory:` 保留内存模式）。
- 使用 SQLite 内置 `PRAGMA user_version` 记录 Schema 版本（当前值见 `CURRENT_SCHEMA_VERSION`：v2 见 [ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 第 2 节，v3 见 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 3 节，v4 见 [ADR-0018](0018-step-model-timing-and-directional-tokens.md) 第 2 节）：
  - 在 `BEGIN IMMEDIATE` 事务中读取 `PRAGMA user_version`；若为 `0`，执行当前版本建表 DDL 并写入当前版本号；
  - 等于当前版本时不做任何 Schema 操作；其余取值（旧版本、未来版本、负数）在修改 `journal_mode` 前直接返回 `Err(CoreError::Storage { .. })`，零改写文件；
  - 2026-12-03 修订（[T-021](../../specs/T-021-sqlite-schema-single-version.md)）：首个正式版本前不写增量迁移（AGENTS.md“发布前不做兼容”），改 Schema 时直接改 DDL 并递增版本号，旧本地库由用户删除重建。发布后的迁移策略由人类另写 ADR。

### 3. 单文件 Schema v1（后续演进见 ADR-0011 v2、ADR-0012 v3 与 ADR-0018 v4）

（注：v2 在 `traces` 新增 `turn_seq`/`run_id`/`status`/`error`，v3 在 `sessions` 新增 `workspace_root TEXT NULL`，v4 在 `traces` 新增 `first_token_ms`/`model_duration_ms`；首个正式版本前均按单版本直建，不留旧版建表 DDL。）

```sql
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    model TEXT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_updated
    ON sessions (updated_at_ms DESC, created_at_ms DESC, id ASC);

CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    message_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (session_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_messages_session_seq
    ON messages (session_id, seq ASC);

CREATE TABLE IF NOT EXISTS traces (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    step_index INTEGER NOT NULL,
    model TEXT NULL,
    duration_ms INTEGER NOT NULL,
    stop_reason_json TEXT NULL,
    input_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NULL,
    cache_creation_tokens INTEGER NULL,
    reasoning_tokens INTEGER NULL,
    total_tokens INTEGER NULL,
    tool_calls_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_traces_session_step
    ON traces (session_id, step_index ASC, created_at_ms ASC, id ASC);
```

- `messages.message_json` 存储完整 `serde_json` 序列化的 `agent_core::Message`，无损保留 `Thinking`、`RedactedThinking` 与 `ReasoningOpaque`；`role` 列为冗余只读索引列。
- `traces` 将 `TokenUsage`、`duration_ms`、`model`、`step_index` 拆为标量列以便 M3 用量聚合查询；`tool_calls_json` 存储经脱敏后的 `Vec<TraceToolRecord>`。

### 4. 入参校验、事务边界与 `updated_at_ms` 同步

- 调用前校验：`session_id` 去空白非空；批量中每一项 `item.session_id == session_id`；`u64` 整数（`seq`、`duration_ms` 与 Token 计数）不超过 `i64::MAX`。违者直接返回 `Err(CoreError::InvalidInput { .. })`。
- `append_messages` 与 `append_traces` 在单一 `BEGIN IMMEDIATE ... COMMIT` 事务内写入全批记录，并在同事务更新 `sessions.updated_at_ms = MAX(updated_at_ms, batch_max_created_at_ms)`。若 `session_id` 不存在（外键错误）或触发唯一/主键冲突，整批回滚并返回 `Err(CoreError::Storage { .. })`。
- `get_session` 未命中返回 `Ok(None)`；`load_messages` 按 `seq ASC` 返回，`load_traces` 按 `step_index ASC, created_at_ms ASC, id ASC` 返回，无记录或不存在的 `session_id` 返回 `Ok(Vec::new())`。

### 5. Trace 密钥与敏感字段强制脱敏契约

- `append_traces` 写入前必须对每个 `TraceToolRecord` 的 `arguments`（`serde_json::Value`）与 `output`（`ToolOutput`）执行脱敏，替换为 `"[REDACTED]"`：
  1. **JSON 敏感键递归替换**：忽略大小写与 `-`/`_` 分隔符匹配键名 `api_key`、`apikey`、`x-api-key`、`authorization`、`auth_token`、`access_token`、`refresh_token`、`id_token`、`secret`、`client_secret`、`password`、`passwd`、`private_key`、`credential`、`session_token`、`bearer_token`，将其非 `null` 值替换为 `"[REDACTED]"`；若 `ToolResultContent::Text` 自身可解析为 JSON，同样递归执行键脱敏后再做文本内联脱敏。
  2. **内联凭据模式清洗**：扫描所有字符串（含 `arguments` 任意字段值与 `ToolResultContent::Text`），擦除 `sk-` / `sk-ant-`、GitHub Token（`ghp_`/`gho_`）、`AIza...`、`AKIA...`、`Bearer <token>`、`x-api-key[:=]<token>`、`authorization[:=]<token>`、`api_key=/token=/secret=/password=` 参数串及 URL 内嵌 `user:pass@` 凭据段。
  3. **裸 PEM 私钥块清洗**（2026-12-04 加强，随 [ADR-0015](0015-streaming-tool-output-channel.md) 第 5 节与 [T-034](../../specs/T-034-streaming-tool-output-ui.md) 落地）：不跟在敏感键之后的裸 PEM / PGP 私钥块（含行号 `N| `、缩进 YAML、diff `-`/`+` 前缀与同行字面量 `\n` 转义形态，只要行内任意位置出现 `-----BEGIN ` 且头含 `PRIVATE KEY`）整块替换为 `"[REDACTED]"`；跨行块结束于“含 `-----END ` 的行”与“BEGIN 后满 400 行或累计 32 KiB”中先到者，不预读上限之外的 END，与宿主实时行缓冲抑制态边界严格一致；并导出唯一判断函数 `unclosed_secret_quote` 供宿主复用。
  4. **多模态保留边界**：`ToolResultContent::Image(ImageSource::Url { url })` 仅清洗 URL 内嵌凭据与敏感查询参数；`ImageSource::Base64.data` 与 `messages.message_json` 中的 `ReasoningOpaque.payload` 保持原样，避免破坏图片数据或模型签名鉴权。

## 备选方案与放弃原因

- **单行 JSON 存完整会话消息列表**：追加与部分写入必须重写整行，且无法做步级 Trace SQL 聚合。
- **引入异步 ORM（SQLx / SeaORM）**：引入过程宏与复杂迁移框架，而当前 `Storage` trait 仅 7 个固定方法；直接用 `rusqlite`（`bundled`）+ `PRAGMA user_version` 编译期更快、SQL 透明可控。
- **把 `TraceToolRecord` 拆成独立从表**：M1 仅按 `session_id` 读写完整 `TraceEntry`，单表批量事务减少联表组装并保持与 `TokenUsage` 标量列的原子写入。

## 后果（好的和坏的）

- **好**：`T-016`、`T-018`、`T-019` 与 M3 共享同一 Schema 与脱敏口径；重启恢复、外键与跨线程并发有明确机械约束。
- **坏**：`agent_core::Storage` 暂未定义删除/重命名方法，后续 `T-018` 如需删除或改名会话需再评估在具体类型还是 SPI 扩展。

## 如何机械地守住这个决策

- `T-016` 集成测试覆盖文件库重开恢复、非当前 Schema 版本拒绝、外键/重复 `seq` 整批事务回滚、WAL 并发读写，以及直接查询 SQLite `traces` 表验证敏感键/内联密钥/URL 凭据零明文残留。
- [T-016](../../specs/T-016-storage-sqlite.md) 验收通过后将本 ADR 状态改为 `accepted`。
