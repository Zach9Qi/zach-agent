---
status: done
updated: 2026-12-12
task: T-105
---

# T-105 后端过度测试收敛、公共测试基建合并与安全存储补盲

## 目标
按 [测试策略](../quality/testing-strategy.md) 单一归属层原则收敛三协议 Provider、`stream_redact`、审批策略与共享词法/`http_mock` 重复测试，同时补齐 `acl`（`H-058`）、`keychain` 与 `storage-sqlite` 高风险覆盖盲区。

## 范围
- 做：
  1. **三协议公共 HTTP/`list_models` 下沉与统一 `http_mock`**：
     - 将通用本地 HTTP/SSE Mock 服务器（`RecordedHttp`、`read_http`、`MockReply`、`spawn_http_server`、`spawn_sse_server`、`json_ok_http_response`、`no_proxy_client` 及三协议 SSE 夹具）收口至 `crates/provider-common/src/test_support/`（`test-support` feature）；`crates/agent-runtime/tests/common/http_mock.rs` 仅保留运行时专有 `CapturedStream`/`capture_channel`/`collect_text` 并透传公共类型；`src-tauri/tests/common/http_mock.rs` 改为薄透传（不整文件删除、不新增 `test-waivers.json`）；去除两处 `common/mod.rs` 重复的 `no_proxy_client`。
     - 在 `crates/provider-common/tests/` 建立 `integration.rs`（含 `http_stream.rs`、`list_models.rs` 与既有 `context_overflow.rs`），集中测清 `open_json_sse_stream`、`send_post_stream_with_retry`、`fetch_openai_models`、`fetch_get_bounded_with_retry` 的重试、退避、`Retry-After`、取消、超时、有界体与脱敏行为；三协议 `tests/{http_stream,list_models}.rs` 与 `src/lib.rs` 内联单测仅保留各协议独有契约，消除公共 HTTP/重试/脱敏重复用例。
  2. **`stream_redact` 与审批策略去重**：
     - 核查并把 `crates/agent-runtime/tests/stream_redact.rs` 中缺失的底层边缘（如独立 `\r` 换行）补入 `crates/security-redact/src/stream.rs`，随后将 `stream_redact.rs` 收敛为 `ToolOutputLineRedactor` 多通道交错/残行清理薄接线与敏感键表防复制静态守卫（不整文件删除、不新增豁免）。
     - 清理 `crates/agent-runtime/src/approval/tests.rs` 与 `crates/command-guard/src/whitelist/tests.rs`、`crates/approval-policy/src/tests/engine.rs` 重复的安全前缀/PowerShell 绕过矩阵及文件内重复 `ToolPolicyMetadata` 测试；将 `crates/agent-runtime/tests/approval_workspace/terminal_policy.rs` 的 3 组重复 SSE 端到端测试合并为 1 条紧凑接线用例，保留显式 `Ask` 禁止升级 `Always` 用例。
  3. **词法器合并与元测试去重**：
     - 新增纯 `std` 零外部依赖的内部测试辅助 crate `crates/test-rust-lexer`（继承 `[lints] workspace = true`），集中承载唯一的 `tokenize`/`prod_tokens`/`code_tokens`/`matching_close`/`rust_files` 与词法器自检单测。
     - `src-tauri/tests/common/rust_lexer.rs` 改为薄透传 `pub use test_rust_lexer::*;`（不整文件删除）；`crates/agent-core/tests/layering.rs` 与 `src-tauri/tests/layering.rs` 删除各自重复词法器实现与重复元测试；`src-tauri/tests/workspace_layering/anti_copy_and_guards.rs` 将禁止复制词法器守卫扩展至 `crates/*/tests/`。
  4. **`acl`（`H-058`）、`keychain` 与 `storage-sqlite` 补盲**：
     - `src-tauri/tests/ipc_contract/acl.rs`（联动 `config_contract.rs` 清单校验）：表驱动覆盖全部 8 项窗口/WebView 指令与 2 项插件指令（`dialog:allow-open`、`opener:allow-open-url`）的 `main`/本地源、辅助窗口、远端 Origin 及 `opener` 越权协议（`file://`、`javascript:`）运行期 ACL 校验，替换零散手写断言并关闭 `H-058`。
     - `src-tauri/tests/keychain.rs` 与 `crates/agent-runtime/src/runtime/tests/`：补齐 `spawn_blocking` 驱动 panic 的 `JoinError` 映射与 `serial` 锁恢复（不死锁后续操作）、`set_password` 返回 `NoEntry` 分支、克隆句柄并发混合读写删与 `set`/`delete` 非阻塞验证；补齐 `SingleSecretCredentialStore` 单测、`build_runtime_status_dto` 钥匙串错误/空白降级、`save_provider_profile` 新密钥写入失败不落盘与 `clearApiKey` 成功/失败回滚，以及 `load_verified_profile_credentials` 读故障报错。
     - `crates/storage-sqlite/src/tests.rs` 与 `crates/storage-sqlite/tests/storage_sqlite.rs`：补齐 `snapshots`/`messages`/`traces`/`compactions`/`costs` 行解码损坏矩阵与溢出入参校验；补齐冷启动并发 `open`（并修复 `schema.rs` 并发切 WAL 触发 `SQLITE_BUSY` 竞态）、截断损坏库、v8 缺表异常、FS 打开失败、`busy_timeout` 等待成功与超时返回 `CoreError::Storage`，以及同会话多连接并发写一致性。
- 不做：
  - 不变更生产 IPC Schema、SQLite Schema 或前端代码（归后续会话）。
  - 不整文件删除任何现存测试文件，不新增 `harness/test-waivers.json` 条目。
  - 不在本批次拆分 `react_loop.rs` 或改写前端/`harness` 门禁脚本。

## 行为规格
1. **单一归属层收敛不丢覆盖**：
   - 给定 `provider-common` 下沉后的公共 HTTP/SSE/`list_models` 测试集与三协议精简集成测试，当运行全部后端测试时，那么所有公共重试、取消、超时、有界体、脱敏与各协议端点/请求体/SSE 事件/翻页/前缀契约均保持全量受测。
   - 给定 `stream_redact.rs`、审批策略与 `test-rust-lexer` 收敛结果，那么不触发整文件删除门禁、`agent-core` 保持零运行时/网络/DB/钥匙串传递闭包，且禁止在 `src-tauri/tests/` 与 `crates/*/tests/` 出现第二套 Rust 词法器。
2. **高风险补盲边界**：
   - 给定 `src-tauri` `MockRuntime` 与 `capabilities/default.json` 权限清单，当遍历窗口/WebView 与插件指令集时，那么 `main` 本地源以外窗口/Origin 或未授权 `opener` URL 均被 ACL 拒绝，且新增权限若未在清单映射覆盖即失败。
   - 给定钥匙串驱动 panic、返回 `NoEntry` 或多克隆句柄并发调用，那么单次失败返回 `CoreError::Credential` 且不阻塞后续操作；给定 `save_provider_profile` 写/删密钥失败或 `build_runtime_status_dto` 读密钥异常，那么不落盘或降级为 `apiKeyConfigured=false`。
   - 给定冷启动并发 `open`、截断/损坏库、同版本缺表、目录路径、`busy_timeout` 等待/超时及损坏行字段，那么 `SqliteStorage` 确定性返回 `CoreError::Storage`（超时或错误）或保持数据完整，不发生 panic。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `provider-common` 与三协议、脱敏及策略去重测试全绿，三协议测试代码实现显著净减 | `cargo test -p provider-common -p provider-anthropic -p provider-openai-chat -p provider-openai-responses -p security-redact -p approval-policy -p command-guard` |
| A2 | `test-rust-lexer`、`agent-core`、`agent-runtime`、桌面壳分层与 `http_mock` 收敛后全部单测与集成测试全绿 | `cargo test -p test-rust-lexer -p agent-core -p agent-runtime` |
| A3 | `acl`（`H-058`）、`keychain` 与 `storage-sqlite` 补盲用例全绿 | `cargo test -p storage-sqlite` 与 `cargo test -p zach-agent --test integration` |
| A4 | 完整本地门禁全绿（含 `rustfmt`、`clippy`、`rs-clippy-prod`、`hx check` 与工作区全部 Rust 测试且热构建总耗时可控） | `python harness/bin/hx.py gate` |

## 设计要点
- 新增 `crates/test-rust-lexer/`（纯 `std`，`[lints] workspace = true`），经 `[dev-dependencies]` 服务 `agent-core` 与 `src-tauri`，不污染 `agent-core` 的 `Cargo.lock` 禁用闭包。
- 复用 `crates/provider-common/Cargo.toml` 的 `test-support` feature 承载共享 `http_mock` 与 SSE 夹具，并拆分 `test_support/{mod,http_mock,sse_fixtures}.rs` 遵守单文件生产行数限制与 `rs-clippy-prod` 规则。
- `acl.rs` 与 `config_contract.rs` 共享或核对同一套窗口/插件指令集合，避免测试清单静默漂移。

## 待澄清
无。
