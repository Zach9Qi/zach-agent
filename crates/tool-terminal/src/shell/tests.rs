use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use command_guard::ShellSyntax;

use super::{
    HostShellProbe, RegistryHive, ResolvedShell, ShellKind, ShellOption, ShellPreference,
    ShellProbe, ShellResolution, list_shell_options, probe_git_bash, probe_unix_shell,
    probe_windows_powershell, resolve_auto_shell, resolve_auto_shell_with, resolve_shell,
    resolve_shell_from_options,
};

struct FakeProbe {
    windows: bool,
    env: HashMap<String, OsString>,
    files: HashSet<PathBuf>,
    registry: HashMap<(RegistryHive, String, String), String>,
    etc_shells: Option<String>,
}

impl FakeProbe {
    fn windows() -> Self {
        let mut env = HashMap::new();
        env.insert("ProgramFiles".into(), OsString::from(r"C:\Program Files"));
        env.insert("SystemRoot".into(), OsString::from(r"C:\Windows"));
        env.insert(
            "LOCALAPPDATA".into(),
            OsString::from(r"C:\Users\dev\AppData\Local"),
        );
        env.insert("PATH".into(), OsString::from(r"C:\Windows\System32"));
        Self {
            windows: true,
            env,
            files: HashSet::new(),
            registry: HashMap::new(),
            etc_shells: None,
        }
    }

    fn unix(etc_shells: Option<&str>) -> Self {
        Self {
            windows: false,
            env: HashMap::new(),
            files: HashSet::new(),
            registry: HashMap::new(),
            etc_shells: etc_shells.map(str::to_owned),
        }
    }

    fn with_path(mut self, path_var: &str) -> Self {
        self.env.insert("PATH".into(), OsString::from(path_var));
        self
    }

    fn with_files(mut self, files: &[&str]) -> Self {
        self.files = files.iter().map(PathBuf::from).collect();
        self
    }

    fn with_reg(mut self, hive: RegistryHive, subkey: &str, name: &str, value: &str) -> Self {
        self.registry
            .insert((hive, subkey.to_owned(), name.to_owned()), value.to_owned());
        self
    }
}

impl ShellProbe for FakeProbe {
    fn is_windows(&self) -> bool {
        self.windows
    }

    fn env_var(&self, key: &str) -> Option<OsString> {
        self.env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.clone())
    }

    fn file_exists(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    fn read_registry_string(
        &self,
        hive: RegistryHive,
        subkey: &str,
        value_name: &str,
    ) -> Option<String> {
        self.registry
            .get(&(hive, subkey.to_owned(), value_name.to_owned()))
            .cloned()
    }

    fn read_etc_shells(&self) -> Option<String> {
        self.etc_shells.clone()
    }
}

const STANDARD_PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
const WINDOWS_POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
const DEFAULT_GIT_BIN_BASH: &str = r"C:\Program Files\Git\bin\bash.exe";
const DEFAULT_GIT_USR_BASH: &str = r"C:\Program Files\Git\usr\bin\bash.exe";

#[test]
fn auto_resolution_prefers_standard_pwsh_then_absolute_path_entries_then_windows_powershell() {
    let all = FakeProbe::windows().with_path(r"D:\tools").with_files(&[
        STANDARD_PWSH,
        r"D:\tools\pwsh.exe",
        WINDOWS_POWERSHELL,
    ]);
    assert_eq!(
        resolve_auto_shell_with(&all),
        Some(ResolvedShell::new(ShellKind::Pwsh, STANDARD_PWSH))
    );

    let path_only = FakeProbe::windows()
        .with_path(r"C:\Windows;D:\tools\")
        .with_files(&[r"D:\tools\pwsh.exe", WINDOWS_POWERSHELL]);
    assert_eq!(
        resolve_auto_shell_with(&path_only),
        Some(ResolvedShell::new(ShellKind::Pwsh, r"D:\tools\pwsh.exe"))
    );

    // `PATH` 中的相对条目（如 `.`、`tools`）一律跳过，即使其下存在 pwsh.exe。
    let relative = FakeProbe::windows().with_path(".;tools").with_files(&[
        r".\pwsh.exe",
        r"tools\pwsh.exe",
        WINDOWS_POWERSHELL,
    ]);
    assert_eq!(
        resolve_auto_shell_with(&relative),
        Some(ResolvedShell::new(
            ShellKind::WindowsPowerShell,
            WINDOWS_POWERSHELL
        ))
    );

    let nothing = FakeProbe::windows().with_path(r"C:\Windows");
    assert_eq!(resolve_auto_shell_with(&nothing), None);

    let unix = FakeProbe::unix(None);
    assert_eq!(
        resolve_auto_shell_with(&unix),
        Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh"))
    );
}

#[test]
fn shell_kinds_map_to_syntax_families() {
    assert_eq!(ShellKind::Pwsh.syntax(), ShellSyntax::PowerShell);
    assert_eq!(
        ShellKind::WindowsPowerShell.syntax(),
        ShellSyntax::PowerShell
    );
    assert_eq!(ShellKind::GitBash.syntax(), ShellSyntax::Posix);
    assert_eq!(ShellKind::Sh.syntax(), ShellSyntax::Posix);
    assert_eq!(ShellKind::Bash.syntax(), ShellSyntax::Posix);
    assert_eq!(ShellKind::Zsh.syntax(), ShellSyntax::Posix);
}

/// T-068 A1：`resolve_shell` 偏好与回退矩阵及 `list_shell_options` 平台隔离。
#[test]
fn resolve_shell_preference_and_fallback_matrix() {
    let win_all = FakeProbe::windows().with_files(&[
        STANDARD_PWSH,
        WINDOWS_POWERSHELL,
        DEFAULT_GIT_BIN_BASH,
        DEFAULT_GIT_USR_BASH,
    ]);

    // Windows 候选顺序固定：pwsh、windowsPowerShell、gitBash。
    let win_opts = list_shell_options(&win_all);
    assert_eq!(
        win_opts,
        vec![
            ShellOption {
                kind: ShellKind::Pwsh,
                available: true,
                path: Some(PathBuf::from(STANDARD_PWSH)),
            },
            ShellOption {
                kind: ShellKind::WindowsPowerShell,
                available: true,
                path: Some(PathBuf::from(WINDOWS_POWERSHELL)),
            },
            ShellOption {
                kind: ShellKind::GitBash,
                available: true,
                path: Some(PathBuf::from(DEFAULT_GIT_BIN_BASH)),
            },
        ]
    );

    // 可用即选中，selected_unavailable 为 false。
    for (pref, expected_kind, expected_path) in [
        (ShellPreference::Auto, ShellKind::Pwsh, STANDARD_PWSH),
        (ShellPreference::Pwsh, ShellKind::Pwsh, STANDARD_PWSH),
        (
            ShellPreference::WindowsPowerShell,
            ShellKind::WindowsPowerShell,
            WINDOWS_POWERSHELL,
        ),
        (
            ShellPreference::GitBash,
            ShellKind::GitBash,
            DEFAULT_GIT_BIN_BASH,
        ),
    ] {
        let res = resolve_shell(pref, &win_all);
        assert_eq!(
            res,
            ShellResolution {
                resolved: Some(ResolvedShell::new(expected_kind, expected_path)),
                selected_unavailable: false,
            }
        );
        assert_eq!(res, resolve_shell_from_options(pref, true, &win_opts));
    }

    // 不可用回退自动并置 selected_unavailable = true。
    let win_no_git = FakeProbe::windows().with_files(&[STANDARD_PWSH, WINDOWS_POWERSHELL]);
    assert_eq!(
        resolve_shell(ShellPreference::GitBash, &win_no_git),
        ShellResolution {
            resolved: Some(ResolvedShell::new(ShellKind::Pwsh, STANDARD_PWSH)),
            selected_unavailable: true,
        }
    );

    // 跨平台 id（Windows 上选 bash/zsh）视为不可用并回退自动。
    for cross in [ShellPreference::Bash, ShellPreference::Zsh] {
        assert_eq!(
            resolve_shell(cross, &win_all),
            ShellResolution {
                resolved: Some(ResolvedShell::new(ShellKind::Pwsh, STANDARD_PWSH)),
                selected_unavailable: true,
            }
        );
    }

    // 自动也无结果时返回 resolved: None。
    let win_empty = FakeProbe::windows();
    assert_eq!(
        resolve_shell(ShellPreference::Auto, &win_empty),
        ShellResolution {
            resolved: None,
            selected_unavailable: false,
        }
    );
    assert_eq!(
        resolve_shell(ShellPreference::GitBash, &win_empty),
        ShellResolution {
            resolved: None,
            selected_unavailable: true,
        }
    );

    // Unix 候选仅 bash、zsh；自动为 /bin/sh；跨平台 pwsh/windowsPowerShell/gitBash 视为不可用并回退 /bin/sh。
    let unix_probe = FakeProbe::unix(Some("/bin/sh\n/bin/bash\n/usr/bin/zsh\n/usr/bin/fish\n"))
        .with_files(&["/bin/bash", "/usr/bin/zsh", "/usr/bin/fish"]);
    let unix_opts = list_shell_options(&unix_probe);
    assert_eq!(
        unix_opts,
        vec![
            ShellOption {
                kind: ShellKind::Bash,
                available: true,
                path: Some(PathBuf::from("/bin/bash")),
            },
            ShellOption {
                kind: ShellKind::Zsh,
                available: true,
                path: Some(PathBuf::from("/usr/bin/zsh")),
            },
        ]
    );
    assert_eq!(
        resolve_shell(ShellPreference::Auto, &unix_probe),
        ShellResolution {
            resolved: Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh")),
            selected_unavailable: false,
        }
    );
    assert_eq!(
        resolve_shell(ShellPreference::Bash, &unix_probe),
        ShellResolution {
            resolved: Some(ResolvedShell::new(ShellKind::Bash, "/bin/bash")),
            selected_unavailable: false,
        }
    );
    assert_eq!(
        resolve_shell(ShellPreference::Zsh, &unix_probe),
        ShellResolution {
            resolved: Some(ResolvedShell::new(ShellKind::Zsh, "/usr/bin/zsh")),
            selected_unavailable: false,
        }
    );
    for cross in [
        ShellPreference::Pwsh,
        ShellPreference::WindowsPowerShell,
        ShellPreference::GitBash,
    ] {
        let res = resolve_shell(cross, &unix_probe);
        assert_eq!(
            res,
            ShellResolution {
                resolved: Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh")),
                selected_unavailable: true,
            }
        );
        assert_eq!(res, resolve_shell_from_options(cross, false, &unix_opts));
    }

    // Unix 已选 zsh 但未检测到时回退 /bin/sh 并置 selected_unavailable = true。
    let unix_no_zsh = FakeProbe::unix(Some("/bin/bash\n")).with_files(&["/bin/bash"]);
    assert_eq!(
        resolve_shell(ShellPreference::Zsh, &unix_no_zsh),
        ShellResolution {
            resolved: Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh")),
            selected_unavailable: true,
        }
    );
}

/// T-068 A2：Git Bash 探测顺序、双文件校验、`System32`/`WindowsApps` 排除与 `git.exe` 三种位置反推。
#[test]
fn git_bash_probe_respects_source_priority_dual_file_check_exclusions_and_git_exe_inference() {
    // 1. 来源顺序：HKLM > HKCU > PATH git.exe > %ProgramFiles%\Git > %LOCALAPPDATA%\Programs\Git。
    let all_sources = FakeProbe::windows()
        .with_reg(
            RegistryHive::LocalMachine,
            r"SOFTWARE\GitForWindows",
            "InstallPath",
            r"E:\HKLM\Git",
        )
        .with_reg(
            RegistryHive::CurrentUser,
            r"SOFTWARE\GitForWindows",
            "InstallPath",
            r"E:\HKCU\Git",
        )
        .with_path(r"D:\PathGit\cmd")
        .with_files(&[
            r"E:\HKLM\Git\bin\bash.exe",
            r"E:\HKLM\Git\usr\bin\bash.exe",
            r"E:\HKCU\Git\bin\bash.exe",
            r"E:\HKCU\Git\usr\bin\bash.exe",
            r"D:\PathGit\cmd\git.exe",
            r"D:\PathGit\bin\bash.exe",
            r"D:\PathGit\usr\bin\bash.exe",
            DEFAULT_GIT_BIN_BASH,
            DEFAULT_GIT_USR_BASH,
            r"C:\Users\dev\AppData\Local\Programs\Git\bin\bash.exe",
            r"C:\Users\dev\AppData\Local\Programs\Git\usr\bin\bash.exe",
        ]);
    assert_eq!(
        probe_git_bash(&all_sources),
        Some(PathBuf::from(r"E:\HKLM\Git\bin\bash.exe"))
    );

    // 2. HKLM 指向缺少 usr\bin\bash.exe 的目录时跳过它并继续后续来源（HKCU）。
    let broken_hklm = FakeProbe::windows()
        .with_reg(
            RegistryHive::LocalMachine,
            r"SOFTWARE\GitForWindows",
            "InstallPath",
            r"E:\BrokenGit",
        )
        .with_reg(
            RegistryHive::CurrentUser,
            r"SOFTWARE\GitForWindows",
            "InstallPath",
            r"E:\HKCU\Git\",
        )
        .with_files(&[
            r"E:\BrokenGit\bin\bash.exe",
            r"E:\HKCU\Git\bin\bash.exe",
            r"E:\HKCU\Git\usr\bin\bash.exe",
        ]);
    assert_eq!(
        probe_git_bash(&broken_hklm),
        Some(PathBuf::from(r"E:\HKCU\Git\bin\bash.exe"))
    );

    // 3. PATH 仅含 System32\bash.exe（WSL 启动器）且无 git.exe、无注册表键、默认目录不存在 -> 不可用。
    let wsl_only = FakeProbe::windows()
        .with_path(r"C:\Windows\System32")
        .with_files(&[r"C:\Windows\System32\bash.exe"]);
    assert_eq!(probe_git_bash(&wsl_only), None);

    // 4. 注册表或 PATH 落在 %SystemRoot% 或 WindowsApps 下时必须排除，即使两个 bash.exe 都在。
    let excluded_roots = FakeProbe::windows()
        .with_reg(
            RegistryHive::LocalMachine,
            r"SOFTWARE\GitForWindows",
            "InstallPath",
            r"C:\Windows\FakeGit",
        )
        .with_reg(
            RegistryHive::CurrentUser,
            r"SOFTWARE\GitForWindows",
            "InstallPath",
            r"C:\Users\dev\AppData\Local\Microsoft\WindowsApps\Git",
        )
        .with_files(&[
            r"C:\Windows\FakeGit\bin\bash.exe",
            r"C:\Windows\FakeGit\usr\bin\bash.exe",
            r"C:\Users\dev\AppData\Local\Microsoft\WindowsApps\Git\bin\bash.exe",
            r"C:\Users\dev\AppData\Local\Microsoft\WindowsApps\Git\usr\bin\bash.exe",
        ]);
    assert_eq!(probe_git_bash(&excluded_roots), None);

    // 5. PATH 中 git.exe 三种位置反推：<root>\cmd\git.exe、<root>\bin\git.exe、<root>\mingw64\bin\git.exe。
    for (path_entry, git_exe) in [
        (r"D:\Tools\Git\cmd", r"D:\Tools\Git\cmd\git.exe"),
        (r"D:\Tools\Git\bin", r"D:\Tools\Git\bin\git.exe"),
        (
            r"D:\Tools\Git\mingw64\bin",
            r"D:\Tools\Git\mingw64\bin\git.exe",
        ),
    ] {
        let probe = FakeProbe::windows().with_path(path_entry).with_files(&[
            git_exe,
            r"D:\Tools\Git\bin\bash.exe",
            r"D:\Tools\Git\usr\bin\bash.exe",
        ]);
        assert_eq!(
            probe_git_bash(&probe),
            Some(PathBuf::from(r"D:\Tools\Git\bin\bash.exe")),
            "PATH 条目 `{path_entry}` 反推 Git Bash 失败"
        );
    }

    // 6. PATH 相对条目与 Scoop shim 不被反推。
    let relative_and_shim = FakeProbe::windows()
        .with_path(r".\cmd;C:\Users\dev\scoop\shims")
        .with_files(&[
            r".\cmd\git.exe",
            r".\bin\bash.exe",
            r".\usr\bin\bash.exe",
            r"C:\Users\dev\scoop\shims\git.exe",
        ]);
    assert_eq!(probe_git_bash(&relative_and_shim), None);

    // 7. 兜底两个默认目录：%ProgramFiles%\Git 优先于 %LOCALAPPDATA%\Programs\Git。
    let local_app_only = FakeProbe::windows().with_files(&[
        r"C:\Users\dev\AppData\Local\Programs\Git\bin\bash.exe",
        r"C:\Users\dev\AppData\Local\Programs\Git\usr\bin\bash.exe",
    ]);
    assert_eq!(
        probe_git_bash(&local_app_only),
        Some(PathBuf::from(
            r"C:\Users\dev\AppData\Local\Programs\Git\bin\bash.exe"
        ))
    );

    let both_defaults = FakeProbe::windows().with_files(&[
        DEFAULT_GIT_BIN_BASH,
        DEFAULT_GIT_USR_BASH,
        r"C:\Users\dev\AppData\Local\Programs\Git\bin\bash.exe",
        r"C:\Users\dev\AppData\Local\Programs\Git\usr\bin\bash.exe",
    ]);
    assert_eq!(
        probe_git_bash(&both_defaults),
        Some(PathBuf::from(DEFAULT_GIT_BIN_BASH))
    );
}

/// T-068 A2：Unix `/etc/shells` 解析排除注释行、空行、相对路径、非 bash/zsh（如 fish/rbash）与不存在条目，并按文件顺序取首个。
#[test]
fn unix_etc_shells_parser_filters_comments_fish_and_missing_paths() {
    let etc_shells = "\
# /etc/shells: valid login shells
   # /bin/bash
/bin/sh
relative/bash
/nonexistent/bash
/bin/rbash
/usr/bin/fish
/opt/homebrew/bin/bash
/bin/bash
/usr/local/bin/zsh
/bin/zsh
";
    let probe = FakeProbe::unix(Some(etc_shells)).with_files(&[
        "/bin/sh",
        "/bin/rbash",
        "/usr/bin/fish",
        "/opt/homebrew/bin/bash",
        "/bin/bash",
        "/bin/zsh",
    ]);

    assert_eq!(
        probe_unix_shell("bash", &probe),
        Some(PathBuf::from("/opt/homebrew/bin/bash"))
    );
    assert_eq!(
        probe_unix_shell("zsh", &probe),
        Some(PathBuf::from("/bin/zsh"))
    );
    assert_eq!(
        probe_unix_shell("fish", &probe),
        Some(PathBuf::from("/usr/bin/fish"))
    );

    // list_shell_options 只包含 bash 与 zsh，不包含 fish 或 sh。
    let opts = list_shell_options(&probe);
    assert_eq!(
        opts.iter().map(|o| o.kind).collect::<Vec<_>>(),
        vec![ShellKind::Bash, ShellKind::Zsh]
    );
}

/// Unix 悬空符号链接不得被 `HostShellProbe::file_exists` 误判为可用 shell。
#[cfg(unix)]
#[test]
fn host_probe_rejects_dangling_symlink_on_unix() {
    let dir = tempfile::TempDir::new().expect("创建临时目录失败");
    let link = dir.path().join("zsh");
    std::os::unix::fs::symlink(dir.path().join("missing-target"), &link)
        .expect("创建悬空符号链接失败");
    assert!(!HostShellProbe.file_exists(&link));
}

/// Windows CI 上必须同时探测到 pwsh、powershell.exe 与 Git Bash，防止集成用例在 CI 上静默缺席。
#[test]
fn windows_ci_detects_pwsh_windows_powershell_and_git_bash() {
    if !cfg!(windows) || std::env::var_os("CI").is_none() {
        return;
    }
    let resolved = resolve_auto_shell().expect("Windows CI 上必须解析到可用 shell");
    assert_eq!(resolved.kind, ShellKind::Pwsh, "Windows CI 上应探测到 pwsh");
    assert!(
        probe_windows_powershell(&HostShellProbe).is_some(),
        "Windows CI 上应探测到 Windows PowerShell 5.1"
    );
    assert!(
        probe_git_bash(&HostShellProbe).is_some(),
        "Windows CI 上应探测到 Git Bash"
    );
}
