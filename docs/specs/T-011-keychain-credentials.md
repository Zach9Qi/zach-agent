---
status: todo
updated: 2026-12-01
task: T-011
---

# T-011 系统钥匙串凭据存取

## 目标
在桌面宿主 `src-tauri/` 内实现 `agent_core::CredentialStore`，把模型 API 密钥安全存入操作系统钥匙串（Windows Credential Manager / macOS Keychain / Linux Secret Service），保证密钥明文永不落入本地明文文件、日志或错误消息。

## 范围
- **做**：
  - 在 `src-tauri/Cargo.toml` 引入 `keyring` v3（覆盖 Windows Credential Manager、macOS Keychain 与 Linux Secret Service 后端；Linux 建议优先纯 Rust Secret Service/加密特性以兼容无头 CI 编译）。
  - 在 `src-tauri/src/keychain.rs` 实现 `KeychainCredentialStore` 并通过 `src-tauri/src/lib.rs` 显式导出，实现 `agent_core::CredentialStore` 全部三个异步方法（`get_secret`、`set_secret`、`delete_secret`），将阻塞钥匙串系统调用卸载至异步阻塞线程池（`tauri::async_runtime::spawn_blocking` 或等价机制），不阻塞主异步执行器。
  - 抽象可注入的底层钥匙串驱动接口（如内部 `KeychainDriver` trait）：生产默认绑定真实系统 `keyring::Entry`（使用固定应用服务标识或可配置 `service_name`），测试支持注入内存与故障模拟驱动，确保在无 D-Bus/keyring daemon 的无头 Linux CI、Windows 与 macOS runner 上均可稳定重复测试，**严禁使用 `#[ignore]`**。
  - 严格入参校验与错误映射：
    - `key` 为空、纯空白或包含 `\0` 字符时，三方法均返回 `Err(CoreError::InvalidInput { .. })`；`set_secret` 传入空或纯空白 `SecretString` 时同样返回 `Err(CoreError::InvalidInput { .. })`；
    - `get_secret` 未命中条目（`keyring::Error::NoEntry`）时严格返回 `Ok(None)`；
    - `delete_secret` 保持幂等：条目不存在时返回 `Ok(())`；
    - 后端拒绝访问、平台故障、多条目歧义、长度越界或非 UTF-8 编码等错误统一映射为 `Err(CoreError::Credential { .. })`。
  - 全链路脱敏与零明文落盘：`KeychainCredentialStore` 手写 `Debug` 不含明文；仅在写入底层钥匙串瞬间调用 `SecretString::expose()`；所有错误映射主动过滤潜在被底层回显的密钥片段；不写任何本地密钥文件或回退明文文件。
  - 完善单测与集成测试（`src-tauri/tests/` 或模块测试）：覆盖 CRUD 往返、未命中 `Ok(None)`、幂等删除、非法入参拒绝、全部 `keyring::Error` 变体映射（含真实 `OsKeychainDriver` 编译与错误映射验证）、并发非阻塞卸载验证、错误消息/Debug 脱敏断言与零磁盘密钥文件断言。
- **不做**：
  - 不修改 `crates/agent-core/`（`CredentialStore`、`SecretString` 与 `CoreError` 契约已冻结）；
  - 不新增面向前端暴露密钥或发起对话的 `#[tauri::command]` 与 capability（留给 `T-012` 与 `T-024`）；
  - 不自建本地明文或软加密文件作为 Linux 无 Secret Service 时的回退存储。

## 行为规格
- 给定已初始化但尚未写入 `key = "anthropic"` 的 `KeychainCredentialStore`，当调用 `get_secret("anthropic")`，那么返回 `Ok(None)`；当调用 `set_secret("anthropic", SecretString::new("sk-ant-test-123"))` 后再次调用 `get_secret("anthropic")`，那么返回 `Ok(Some(secret))` 且 `secret.expose() == "sk-ant-test-123"`。
- 给定已存在的密钥条目，当调用 `delete_secret("anthropic")`，那么后续 `get_secret("anthropic")` 返回 `Ok(None)`；当对不存在的 `key` 再次调用 `delete_secret("anthropic")`，那么幂等返回 `Ok(())`。
- 给定空串、纯空格或含 `\0` 的 `key`，或向 `set_secret` 传入空白 `SecretString`，当执行对应操作，那么立即返回 `Err(CoreError::InvalidInput { .. })` 且不触发底层钥匙串读写。
- 给定底层钥匙串驱动返回 `PlatformFailure`、`NoStorageAccess`、`Ambiguous`、`TooLong`、`Invalid` 或 `BadEncoding`（即使模拟底层错误信息故意回显密钥明文），当执行读取/写入/删除，那么返回 `Err(CoreError::Credential { message })`，且 `message` 与存储实例的 `Debug`/`Display` 均不含密钥明文或其前后片段；临时工作目录下不产生任何包含密钥的文件。
- 给定模拟底层驱动在 `get_secret` 同步阻塞 100ms，当与另一个异步就绪任务并发调度执行，那么另一任务不被阻塞、立即完成，且 `Arc<dyn CredentialStore>` 满足对象安全并正常完成读写。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `src-tauri` 钥匙串凭据存储单测与集成测试（含 CRUD、幂等删除、入参校验、全 `keyring::Error` 变体映射、阻塞卸载、脱敏及无头 CI 可注入后端测试）全部通过且无 `#[ignore]` | `cargo test -p zach-agent` |
| A2 | 桌面壳分层测试与全工作区格式化、clippy、全量单测、slop、测试完整性与文档门禁通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 对齐 [T-008](T-008-ir-and-spi.md) 与 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 第 3 节 `CredentialStore` 签名；本任务文件改动严格限定在 `src-tauri/` 内，不触碰 `crates/`，可与 `T-014`/`T-015`/`T-016`/`T-020` 并行推进。
- 注意 `src-tauri/tests/layering.rs` 约束：新模块在 `src-tauri/src/lib.rs` 私有声明并以 `pub use` 显式导出，不向非 `commands` 模块添加 `#[tauri::command]`。
- 无头测试通过可注入的底层 `KeychainDriver` trait 实现确定性覆盖；真实 `OsKeychainDriver` 在 Windows / macOS / Linux 目标均编译并经单测校验 `keyring::Error` 映射，不依赖运行期 D-Bus 守护进程也不污染宿主机钥匙串。

## 待澄清
（无）
