//! `src-tauri` 集成测试公共夹具：内存/故障钥匙串驱动、自动清理临时目录、无代理 HTTP 客户端、shell 快照与共享 Rust 词法器。

pub mod rust_lexer;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};

use tool_terminal::{RegistryHive, ResolvedShell, ShellKind, ShellProbe};
use zach_agent_lib::{DATABASE_FILENAME, KeychainDriver};

pub const MOCK_WIN_PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
pub const MOCK_WIN_PS51: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
pub const MOCK_WIN_GIT_BIN_BASH: &str = r"C:\Program Files\Git\bin\bash.exe";
pub const MOCK_WIN_GIT_USR_BASH: &str = r"C:\Program Files\Git\usr\bin\bash.exe";

struct MockShellProbeState {
    windows: bool,
    env: HashMap<String, OsString>,
    files: HashSet<PathBuf>,
    registry: HashMap<(RegistryHive, String, String), String>,
    etc_shells: Option<String>,
}

/// 可在测试中途动态变更（模拟安装/卸载）的受控终端 shell 探测替身。
pub struct MockShellProbe {
    state: RwLock<MockShellProbeState>,
}

impl MockShellProbe {
    pub fn windows_with_files(files: &[&str]) -> Self {
        let mut env = HashMap::new();
        env.insert("ProgramFiles".into(), OsString::from(r"C:\Program Files"));
        env.insert("SystemRoot".into(), OsString::from(r"C:\Windows"));
        env.insert(
            "LOCALAPPDATA".into(),
            OsString::from(r"C:\Users\dev\AppData\Local"),
        );
        env.insert("PATH".into(), OsString::from(r"C:\Windows\System32"));
        Self {
            state: RwLock::new(MockShellProbeState {
                windows: true,
                env,
                files: files.iter().map(PathBuf::from).collect(),
                registry: HashMap::new(),
                etc_shells: None,
            }),
        }
    }

    pub fn windows_all() -> Self {
        Self::windows_with_files(&[
            MOCK_WIN_PWSH,
            MOCK_WIN_PS51,
            MOCK_WIN_GIT_BIN_BASH,
            MOCK_WIN_GIT_USR_BASH,
        ])
    }

    pub fn unix_with_etc_shells(etc_shells: &str, files: &[&str]) -> Self {
        Self {
            state: RwLock::new(MockShellProbeState {
                windows: false,
                env: HashMap::new(),
                files: files.iter().map(PathBuf::from).collect(),
                registry: HashMap::new(),
                etc_shells: Some(etc_shells.to_owned()),
            }),
        }
    }

    pub fn set_files(&self, files: &[&str]) {
        let mut guard = self.state.write().expect("MockShellProbe 锁中毒");
        guard.files = files.iter().map(PathBuf::from).collect();
    }
}

impl ShellProbe for MockShellProbe {
    fn is_windows(&self) -> bool {
        self.state.read().expect("MockShellProbe 锁中毒").windows
    }

    fn env_var(&self, key: &str) -> Option<OsString> {
        self.state
            .read()
            .expect("MockShellProbe 锁中毒")
            .env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.clone())
    }

    fn file_exists(&self, path: &Path) -> bool {
        self.state
            .read()
            .expect("MockShellProbe 锁中毒")
            .files
            .contains(path)
    }

    fn read_registry_string(
        &self,
        hive: RegistryHive,
        subkey: &str,
        value_name: &str,
    ) -> Option<String> {
        self.state
            .read()
            .expect("MockShellProbe 锁中毒")
            .registry
            .get(&(hive, subkey.to_owned(), value_name.to_owned()))
            .cloned()
    }

    fn read_etc_shells(&self) -> Option<String> {
        self.state
            .read()
            .expect("MockShellProbe 锁中毒")
            .etc_shells
            .clone()
    }
}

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
