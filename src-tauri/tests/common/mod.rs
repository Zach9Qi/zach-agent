//! `src-tauri` 集成测试公共夹具：内存/故障钥匙串驱动、自动清理临时目录、无代理 HTTP 客户端与 shell 快照。

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use tool_terminal::{ResolvedShell, ShellKind};
use zach_agent_lib::{DATABASE_FILENAME, KeychainDriver};

/// 共享 shell 夹具：Windows 取 Windows PowerShell 5.1 固定路径，Unix 取 `/bin/sh`。
pub fn test_shell() -> ResolvedShell {
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
        ResolvedShell::new(
            ShellKind::WindowsPowerShell,
            format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"),
        )
    } else {
        ResolvedShell::new(ShellKind::Sh, "/bin/sh")
    }
}

#[derive(Default)]
pub struct MemoryDriver {
    pub entries: Mutex<HashMap<(String, String), String>>,
    pub calls: AtomicUsize,
    pub get_calls: AtomicU64,
    pub set_calls: AtomicU64,
    pub delete_calls: AtomicU64,
}

impl KeychainDriver for MemoryDriver {
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.get_calls.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .get(&(service.to_owned(), user.to_owned()))
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.set_calls.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .insert((service.to_owned(), user.to_owned()), password.to_owned());
        Ok(())
    }

    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.delete_calls.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .remove(&(service.to_owned(), user.to_owned()))
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
}

/// 每次调用都返回由工厂构造的错误，模拟钥匙串后端故障。
pub struct FaultDriver {
    make: fn() -> keyring::Error,
    pub calls: AtomicUsize,
}

impl FaultDriver {
    pub fn new(make: fn() -> keyring::Error) -> Self {
        Self {
            make,
            calls: AtomicUsize::new(0),
        }
    }

    pub fn locked() -> Self {
        Self::new(|| keyring::Error::NoStorageAccess("locked keychain".into()))
    }

    pub fn platform_failure() -> Self {
        Self::new(|| keyring::Error::PlatformFailure("simulated fault".into()))
    }
}

impl KeychainDriver for FaultDriver {
    fn get_password(&self, _: &str, _: &str) -> keyring::Result<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err((self.make)())
    }

    fn set_password(&self, _: &str, _: &str, _: &str) -> keyring::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err((self.make)())
    }

    fn delete_credential(&self, _: &str, _: &str) -> keyring::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err((self.make)())
    }
}

pub struct TempDir {
    pub path: PathBuf,
    config_subdir: Option<&'static str>,
}

impl TempDir {
    fn alloc(
        prefix: &str,
        tag: &str,
        create_root: bool,
        config_subdir: Option<&'static str>,
    ) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zach-agent-{prefix}-{tag}-{}-{id}",
            std::process::id()
        ));
        if create_root {
            fs::create_dir_all(&path).expect("创建临时目录失败");
        }
        Self {
            path,
            config_subdir,
        }
    }

    pub fn created(prefix: &str, tag: &str, config_subdir: Option<&'static str>) -> Self {
        Self::alloc(prefix, tag, true, config_subdir)
    }

    pub fn uncreated(prefix: &str, tag: &str, config_subdir: Option<&'static str>) -> Self {
        Self::alloc(prefix, tag, false, config_subdir)
    }

    pub fn config_dir(&self) -> PathBuf {
        match self.config_subdir {
            Some(sub) => self.path.join(sub),
            None => self.path.clone(),
        }
    }

    pub fn providers_path(&self) -> PathBuf {
        self.config_dir().join("providers.json")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.config_dir().join("settings.json")
    }

    pub fn policy_path(&self) -> PathBuf {
        self.config_dir().join("policy.json")
    }

    pub fn legacy_connection_path(&self) -> PathBuf {
        self.config_dir().join("connection.json")
    }

    pub fn db_path(&self) -> PathBuf {
        self.path.join("data").join(DATABASE_FILENAME)
    }

    pub fn subdir(&self, name: &str) -> PathBuf {
        let p = self.path.join(name);
        fs::create_dir_all(&p).expect("创建测试子目录失败");
        p
    }

    pub fn workspace(&self, name: &str) -> PathBuf {
        self.subdir(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 reqwest::Client 失败")
}
