//! 真窗 E2E Smoke 专用编译期隔离模块（仅在 Cargo feature `e2e-harness` 启用时编译，绝不进入生产构建）。
//!
//! 职责：
//! - 强制要求通过环境变量 `ZACH_AGENT_E2E_DATA_DIR` 提供独立绝对目录，拒绝回落访问宿主机真实配置或钥匙串；
//! - 将配置目录、SQLite 数据库、临时文件测试凭据驱动与 WebView2 用户数据目录全部收敛在该隔离根目录下；
//! - 提供 `no_proxy` HTTP 客户端直连本地测试桩（避免宿主机系统代理劫持 `127.0.0.1`）。

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{CredentialStore, ignore_cleanup_err};

use crate::{DATABASE_FILENAME, KeychainCredentialStore, KeychainDriver};

/// 真窗 E2E 隔离根目录环境变量名（必须指向绝对路径）。
pub(crate) const DATA_DIR_ENV: &str = "ZACH_AGENT_E2E_DATA_DIR";

/// 真窗 E2E 测试专用凭据服务名（与生产 `DEFAULT_SERVICE_NAME` 严格区分）。
const E2E_CREDENTIAL_SERVICE: &str = "dev.zachagent.desktop.e2e";

/// 隔离根目录下的全部持久化与 WebView 运行期子路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct E2ePaths {
    pub root: PathBuf,
    pub config_dir: PathBuf,
    pub db_path: PathBuf,
    pub credentials_path: PathBuf,
    pub webview_data_dir: PathBuf,
}

impl E2ePaths {
    /// 校验并拆分隔离根目录下的全部子路径。
    pub(crate) fn from_root(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(format!("{DATA_DIR_ENV} 不能为空"));
        }
        if trimmed.contains('\0') {
            return Err(format!("{DATA_DIR_ENV} 不能包含 NUL 字符"));
        }
        let root = PathBuf::from(trimmed);
        if !root.is_absolute() {
            return Err(format!(
                "{DATA_DIR_ENV} 必须是绝对路径，防止污染工作目录：{trimmed}"
            ));
        }
        Ok(Self {
            config_dir: root.join("config"),
            db_path: root.join("data").join(DATABASE_FILENAME),
            credentials_path: root.join("credentials.json"),
            webview_data_dir: root.join("webview"),
            root,
        })
    }

    /// 从环境变量读取隔离目录；未设置时直接报错，绝不静默回落系统目录。
    pub(crate) fn from_env() -> Result<Self, String> {
        let raw = std::env::var(DATA_DIR_ENV).map_err(|_| {
            format!("e2e-harness 构建必须显式设置环境变量 {DATA_DIR_ENV} 指向临时隔离目录")
        })?;
        Self::from_root(&raw)
    }

    /// 创建隔离运行期必需的子目录。
    pub(crate) fn ensure_dirs(&self) -> Result<(), String> {
        let db_dir = self
            .db_path
            .parent()
            .ok_or_else(|| "隔离数据库路径缺少父目录".to_owned())?;
        for dir in [&self.config_dir, db_dir, &self.webview_data_dir] {
            fs::create_dir_all(dir)
                .map_err(|err| format!("创建隔离目录 `{}` 失败：{err}", dir.display()))?;
        }
        Ok(())
    }
}

type CredentialStoreMap = BTreeMap<String, BTreeMap<String, String>>;

/// 仅用于真窗 E2E 的临时文件凭据驱动：支持跨应用重启持久化且零污染操作系统钥匙串。
#[derive(Debug)]
struct FileKeychainDriver {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileKeychainDriver {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read_map(&self) -> keyring::Result<CredentialStoreMap> {
        match fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| keyring::Error::PlatformFailure(Box::new(err))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(err) => Err(keyring::Error::PlatformFailure(Box::new(err))),
        }
    }

    fn write_map(&self, map: &CredentialStoreMap) -> keyring::Result<()> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|err| keyring::Error::PlatformFailure(Box::new(err)))?;
        let payload = serde_json::to_vec_pretty(map)
            .map_err(|err| keyring::Error::PlatformFailure(Box::new(err)))?;

        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!("credentials.{}.{seq}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|err| keyring::Error::PlatformFailure(Box::new(err)))?;
        let write_res = (|| -> std::io::Result<()> {
            file.write_all(&payload)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);

        if let Err(err) = write_res {
            ignore_cleanup_err(fs::remove_file(&tmp_path));
            return Err(keyring::Error::PlatformFailure(Box::new(err)));
        }
        if let Err(err) = fs::rename(&tmp_path, &self.path) {
            ignore_cleanup_err(fs::remove_file(&tmp_path));
            return Err(keyring::Error::PlatformFailure(Box::new(err)));
        }
        Ok(())
    }
}

impl KeychainDriver for FileKeychainDriver {
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String> {
        let _guard = self.lock.lock().map_err(|_| {
            keyring::Error::PlatformFailure(Box::new(std::io::Error::other(
                "e2e credential lock poisoned",
            )))
        })?;
        let map = self.read_map()?;
        map.get(service)
            .and_then(|users| users.get(user))
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()> {
        let _guard = self.lock.lock().map_err(|_| {
            keyring::Error::PlatformFailure(Box::new(std::io::Error::other(
                "e2e credential lock poisoned",
            )))
        })?;
        let mut map = self.read_map()?;
        map.entry(service.to_owned())
            .or_default()
            .insert(user.to_owned(), password.to_owned());
        self.write_map(&map)
    }

    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()> {
        let _guard = self.lock.lock().map_err(|_| {
            keyring::Error::PlatformFailure(Box::new(std::io::Error::other(
                "e2e credential lock poisoned",
            )))
        })?;
        let mut map = self.read_map()?;
        let removed = map
            .get_mut(service)
            .and_then(|users| users.remove(user))
            .is_some();
        if !removed {
            return Err(keyring::Error::NoEntry);
        }
        if map.get(service).is_some_and(BTreeMap::is_empty) {
            map.remove(service);
        }
        self.write_map(&map)
    }
}

/// 构造指向隔离临时目录的测试凭据存储。
pub(crate) fn build_credential_store(paths: &E2ePaths) -> Arc<dyn CredentialStore> {
    let driver = Arc::new(FileKeychainDriver::new(paths.credentials_path.clone()));
    Arc::new(KeychainCredentialStore::with_driver(
        E2E_CREDENTIAL_SERVICE,
        driver,
    ))
}

/// 构造无代理 HTTP 客户端，确保请求 `127.0.0.1` 本地测试桩不被宿主机系统代理劫持。
pub(crate) fn build_no_proxy_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(|err| format!("构造 e2e 无代理 HTTP 客户端失败：{err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "zach-agent-e2e-harness-{tag}-{}-{id}",
            std::process::id()
        ))
    }

    #[test]
    fn from_root_rejects_empty_relative_and_nul_paths_and_splits_subpaths() {
        for bad in ["", "   ", "relative/dir", "./e2e-tmp", "bad\0path"] {
            assert!(
                E2ePaths::from_root(bad).is_err(),
                "非法隔离目录应被拒绝：{bad:?}"
            );
        }

        let root = unique_temp_dir("paths");
        let parsed = E2ePaths::from_root(&root.to_string_lossy()).expect("绝对路径应解析成功");
        assert_eq!(parsed.root, root);
        assert_eq!(parsed.config_dir, root.join("config"));
        assert_eq!(parsed.db_path, root.join("data").join(DATABASE_FILENAME));
        assert_eq!(parsed.credentials_path, root.join("credentials.json"));
        assert_eq!(parsed.webview_data_dir, root.join("webview"));

        parsed.ensure_dirs().expect("创建隔离目录应成功");
        assert!(parsed.config_dir.is_dir());
        assert!(parsed.db_path.parent().is_some_and(Path::is_dir));
        assert!(parsed.webview_data_dir.is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn file_keychain_driver_persists_across_instances_and_handles_missing_delete() {
        let root = unique_temp_dir("creds");
        let cred_path = root.join("credentials.json");

        let driver1 = FileKeychainDriver::new(cred_path.clone());
        assert!(matches!(
            driver1.get_password("svc", "u1"),
            Err(keyring::Error::NoEntry)
        ));
        assert!(matches!(
            driver1.delete_credential("svc", "u1"),
            Err(keyring::Error::NoEntry)
        ));

        driver1
            .set_password("svc", "u1", "sk-secret-1")
            .expect("写入凭据应成功");
        driver1
            .set_password("svc", "u2", "sk-secret-2")
            .expect("写入第二条凭据应成功");

        // 新建驱动实例模拟应用进程重启后的持久化恢复。
        let driver2 = FileKeychainDriver::new(cred_path.clone());
        assert_eq!(
            driver2.get_password("svc", "u1").expect("重启后应读回 u1"),
            "sk-secret-1"
        );
        assert_eq!(
            driver2.get_password("svc", "u2").expect("重启后应读回 u2"),
            "sk-secret-2"
        );

        driver2
            .delete_credential("svc", "u1")
            .expect("删除 u1 应成功");
        assert!(matches!(
            driver2.get_password("svc", "u1"),
            Err(keyring::Error::NoEntry)
        ));
        assert_eq!(
            driver2.get_password("svc", "u2").expect("u2 不应受影响"),
            "sk-secret-2"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
