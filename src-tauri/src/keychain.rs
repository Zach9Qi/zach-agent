//! 系统钥匙串凭据存储：实现 `agent_core::CredentialStore`，把模型 API 密钥交给操作系统保管
//! （Windows Credential Manager / macOS Keychain / Linux Secret Service）。
//!
//! 约束：明文只在写入驱动的瞬间经 `SecretString::expose()` 取出；不写任何本地文件；
//! 错误消息只用固定文案，不拼接底层错误文本，因为后端可能把密钥原样回显在错误里。

use std::fmt;
use std::sync::Arc;

use agent_core::{BoxFuture, CoreError, CredentialStore, SecretString};
use tauri::async_runtime::Mutex;

// keyring 在缺少平台后端特性时会静默退回非持久的 mock（写入成功却读不回），
// 因此只允许已在 Cargo.toml 配好原生后端的桌面目标编译。
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
compile_error!(
    "keychain 仅支持 Windows / macOS / Linux：新目标需先在 src-tauri/Cargo.toml 配置 keyring 原生后端特性"
);

/// 默认钥匙串服务名，与 `tauri.conf.json` 的 `identifier` 保持一致（由测试锁住）。
pub const DEFAULT_SERVICE_NAME: &str = "dev.zachagent.desktop";

/// 底层钥匙串驱动。方法均为同步阻塞调用，由 `KeychainCredentialStore` 卸载到阻塞线程池执行。
///
/// 生产使用 [`OsKeychainDriver`]；测试可注入内存或故障驱动，不依赖 D-Bus 等运行期服务。
pub trait KeychainDriver: Send + Sync + 'static {
    /// 读取条目；条目不存在时返回 `keyring::Error::NoEntry`。
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String>;
    /// 写入或覆盖条目。
    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()>;
    /// 删除条目；条目不存在时返回 `keyring::Error::NoEntry`。
    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()>;
}

/// 通过 `keyring::Entry` 访问当前平台默认凭据后端的驱动。
#[derive(Debug, Clone, Copy, Default)]
pub struct OsKeychainDriver;

impl KeychainDriver for OsKeychainDriver {
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String> {
        keyring::Entry::new(service, user)?.get_password()
    }

    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()> {
        keyring::Entry::new(service, user)?.set_password(password)
    }

    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()> {
        keyring::Entry::new(service, user)?.delete_credential()
    }
}

/// 基于系统钥匙串的 `CredentialStore`。`key`（如 `anthropic`）作为条目的用户名，
/// 服务名默认取应用标识 [`DEFAULT_SERVICE_NAME`]。
///
/// 取消语义：调用方丢弃 future 不会撤销已提交给后端的写入或删除。同一实例（及其克隆）上的
/// 后端调用严格串行，被取消的操作真正结束后下一个操作才会开始，避免乱序落地。
#[derive(Clone)]
pub struct KeychainCredentialStore {
    service: String,
    driver: Arc<dyn KeychainDriver>,
    serial: Arc<Mutex<()>>,
}

impl KeychainCredentialStore {
    /// 使用应用标识作为服务名、绑定当前平台系统钥匙串。
    #[must_use]
    pub fn new() -> Self {
        Self::with_driver(DEFAULT_SERVICE_NAME, Arc::new(OsKeychainDriver))
    }

    /// 指定服务名与底层驱动，供测试注入或多实例隔离。
    #[must_use]
    pub fn with_driver(service: impl Into<String>, driver: Arc<dyn KeychainDriver>) -> Self {
        Self {
            service: service.into(),
            driver,
            serial: Arc::new(Mutex::new(())),
        }
    }

    /// 在阻塞线程池上执行一次驱动调用，并把调度失败与后端错误统一映射。
    async fn run_blocking<T, F>(&self, op: Op, key: &str, call: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: FnOnce(&dyn KeychainDriver, &str, &str) -> keyring::Result<T> + Send + 'static,
    {
        let driver = Arc::clone(&self.driver);
        let service = self.service.clone();
        let user = key.to_owned();
        // 守卫随闭包进入阻塞线程，调用方取消时也要等这次后端调用结束才释放。
        let guard = Arc::clone(&self.serial).lock_owned().await;
        let joined = tauri::async_runtime::spawn_blocking(move || {
            let _guard = guard;
            call(driver.as_ref(), &service, &user)
        })
        .await;
        match joined {
            Ok(result) => result.map_err(|err| map_backend_error(op, key, err)),
            Err(_) => Err(CoreError::Credential {
                message: format!("{}凭据 `{key}` 失败：钥匙串后台任务异常终止", op.verb()),
            }),
        }
    }
}

impl Default for KeychainCredentialStore {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for KeychainCredentialStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeychainCredentialStore")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl CredentialStore for KeychainCredentialStore {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        Box::pin(async move {
            validate_key(key)?;
            let found = self
                .run_blocking(Op::Get, key, |driver, service, user| {
                    match driver.get_password(service, user) {
                        Ok(password) => Ok(Some(SecretString::new(password))),
                        Err(keyring::Error::NoEntry) => Ok(None),
                        Err(err) => Err(err),
                    }
                })
                .await?;
            Ok(found)
        })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_key(key)?;
            if secret.expose().trim().is_empty() {
                return Err(CoreError::InvalidInput {
                    message: format!("凭据 `{key}` 的密钥不能为空或纯空白"),
                });
            }
            self.run_blocking(Op::Set, key, move |driver, service, user| {
                driver.set_password(service, user, secret.expose())
            })
            .await
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_key(key)?;
            self.run_blocking(Op::Delete, key, |driver, service, user| {
                match driver.delete_credential(service, user) {
                    Err(keyring::Error::NoEntry) => Ok(()),
                    other => other,
                }
            })
            .await
        })
    }
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Get,
    Set,
    Delete,
}

impl Op {
    fn verb(self) -> &'static str {
        match self {
            Self::Get => "读取",
            Self::Set => "写入",
            Self::Delete => "删除",
        }
    }
}

fn validate_key(key: &str) -> Result<(), CoreError> {
    if key.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: "凭据键不能为空或纯空白".to_owned(),
        });
    }
    if key.contains('\0') {
        return Err(CoreError::InvalidInput {
            message: "凭据键不能包含 NUL 字符".to_owned(),
        });
    }
    Ok(())
}

/// 把后端错误映射为 `CoreError::Credential`。
///
/// 只输出按变体选定的固定文案：`PlatformFailure`/`NoStorageAccess` 的内层错误、`Invalid` 的原因
/// 以及 `TooLong` 的属性名都可能回显密钥，`BadEncoding` 本身就携带密钥原始字节，一律不拼接。
fn map_backend_error(op: Op, key: &str, err: keyring::Error) -> CoreError {
    let reason = match err {
        keyring::Error::PlatformFailure(_) => "系统钥匙串平台故障".to_owned(),
        keyring::Error::NoStorageAccess(_) => {
            "无法访问系统钥匙串（可能被锁定或拒绝授权）".to_owned()
        }
        keyring::Error::Ambiguous(found) => {
            format!(
                "钥匙串中存在 {} 个匹配条目，无法确定使用哪一个",
                found.len()
            )
        }
        keyring::Error::TooLong(_, limit) => format!("凭据属性超过平台长度上限 {limit}"),
        keyring::Error::Invalid(_, _) => "凭据属性不符合平台要求".to_owned(),
        keyring::Error::BadEncoding(mut bytes) => {
            // 这些字节就是存储中的密钥，丢弃前先清零。
            bytes.fill(0);
            std::hint::black_box(bytes.as_mut_slice());
            "钥匙串中的密钥不是合法的 UTF-8".to_owned()
        }
        keyring::Error::NoEntry => "钥匙串中没有该条目".to_owned(),
        _ => "未知的钥匙串错误".to_owned(),
    };
    CoreError::Credential {
        message: format!("{}凭据 `{key}` 失败：{reason}", op.verb()),
    }
}
