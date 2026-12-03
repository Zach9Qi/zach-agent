---
status: done
updated: 2026-12-03
task: T-021
---

# T-021 SQLite Schema 单版本直建，删除 v1→v2 迁移

## 目标
按 AGENTS.md“发布前不做兼容”红线，`storage-sqlite` 只认当前 Schema：空库直接建当前表结构，其余版本一律拒绝并提示删除本地库重建，不再保留 v1 建表 DDL 与 v1→v2 增量迁移。

## 范围
- 做：
  - `crates/storage-sqlite/src/schema.rs`：合并 `SCHEMA_V1_SQL` 与 `MIGRATE_V1_TO_V2_SQL` 为单份当前 Schema DDL（`traces` 直接含 `turn_seq`、`run_id`、`status`、`error` 与 `idx_traces_session_turn_step`）；`configure_and_migrate` 改名 `configure_and_init_schema`，只处理 `user_version == 0`（建表并写版本）与 `== CURRENT_SCHEMA_VERSION`（不动）。
  - `CURRENT_SCHEMA_VERSION` 保持 `2`，使开发者现有 v2 本地库无需重建。
  - 删除 v1→v2 无损迁移单测，改为“v1 库被零侵入拒绝”与“新库 `traces` 列逐列等于当前形状”。
  - 同步 ADR-0008 第 2 节、ADR-0011 第 2 节与“如何机械地守住”中关于迁移的描述。
- 不做：改 Schema 形状；自动删除旧库文件（删除用户数据须用户手动完成）；改动已完成 spec T-016/T-019 的历史描述。

## 行为规格
- 给定 `user_version == 0` 的空库，当打开，那么在 `BEGIN IMMEDIATE` 中一次建好当前全部表与索引并写入 `user_version = 2`；再次打开幂等。
- 给定 `user_version == 1` 的 v1 存量库（含数据），当打开，那么返回 `CoreError::Storage`，错误信息提示删除本地数据库重建；`user_version`、既有数据与表结构不变，文件库 `journal_mode` 不被改成 WAL。
- 给定 `user_version` 为负数或大于 `2`，行为同上（拒绝且零侵入）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 单版本建表、版本拒绝（1/3/99/-1）、新库列形状与 PRAGMA 单测通过 | `cargo test -p storage-sqlite --lib` |
| A2 | 文件库 v1/未来/负版本零侵入拒绝与重开幂等集成测试通过 | `cargo test -p storage-sqlite --test storage_sqlite` |
| A3 | 工作区格式、Clippy 与全量测试通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` |

## 设计要点
- 断言变化说明（供 reviewer 确认）：`schema.rs` 中 `migrates_v1_traces_losslessly_to_v2_and_matches_fresh_schema` 验证的“v1 数据回填”行为按红线被删除，属行为变更而非测试削弱；替代测试改为断言 v1 库被拒绝且零改写。
- `user_version` 在发布前只作 Schema 指纹：改 Schema 时直接改 DDL 并递增版本号，旧库被拒绝后由用户删除重建。

## 待澄清
无。
