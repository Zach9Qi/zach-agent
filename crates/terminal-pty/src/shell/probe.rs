//! Windows（pwsh / Windows PowerShell 5.1 / Git Bash）与 Unix（`/etc/shells` bash / zsh）探测规则（ADR-0022 第 2 节）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{RegistryHive, ShellProbe};

const GIT_FOR_WINDOWS_SUBKEY: &str = r"SOFTWARE\GitForWindows";
const GIT_INSTALL_PATH_VALUE: &str = "InstallPath";

/// 探测 PowerShell 7：依次 `%ProgramFiles%\PowerShell\7\pwsh.exe`、宿主 `PATH` 绝对条目中的 `pwsh.exe`。
#[must_use]
pub fn probe_pwsh(probe: &(impl ShellProbe + ?Sized)) -> Option<PathBuf> {
    if !probe.is_windows() {
        return None;
    }
    let program_files = probe.env_var("ProgramFiles");
    let standard = program_files
        .as_deref()
        .and_then(OsStr::to_str)
        .map(strip_wrapping_quotes)
        .filter(|dir| is_windows_absolute(dir))
        .map(|dir| windows_join(dir, r"PowerShell\7\pwsh.exe"));
    if let Some(candidate) = standard
        && probe.file_exists(&candidate)
    {
        return Some(candidate);
    }
    let path_var = probe.env_var("PATH")?;
    let path_str = path_var.to_str()?;
    path_str
        .split(';')
        .map(strip_wrapping_quotes)
        .filter(|entry| is_windows_absolute(entry))
        .map(|entry| windows_join(entry, "pwsh.exe"))
        .find(|candidate| probe.file_exists(candidate))
}

/// 探测 Windows PowerShell 5.1：固定 `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`。
#[must_use]
pub fn probe_windows_powershell(probe: &(impl ShellProbe + ?Sized)) -> Option<PathBuf> {
    if !probe.is_windows() {
        return None;
    }
    let root_os = probe.env_var("SystemRoot")?;
    let root = strip_wrapping_quotes(root_os.to_str()?);
    if !is_windows_absolute(root) {
        return None;
    }
    let candidate = windows_join(root, r"System32\WindowsPowerShell\v1.0\powershell.exe");
    probe.file_exists(&candidate).then_some(candidate)
}

/// 探测 Git Bash（Windows）：依次检查
/// 1. `HKLM\SOFTWARE\GitForWindows\InstallPath`
/// 2. `HKCU\SOFTWARE\GitForWindows\InstallPath`
/// 3. `PATH` 中 `git.exe` 反推（`<root>\cmd\git.exe`、`<root>\bin\git.exe`、`<root>\mingw64\bin\git.exe`）
/// 4. `%ProgramFiles%\Git`
/// 5. `%LOCALAPPDATA%\Programs\Git`
///
/// 候选根目录须同时存在 `bin\bash.exe` 与 `usr\bin\bash.exe`，且路径不在 `%SystemRoot%` 与 `WindowsApps` 下。
#[must_use]
pub fn probe_git_bash(probe: &(impl ShellProbe + ?Sized)) -> Option<PathBuf> {
    if !probe.is_windows() {
        return None;
    }
    let system_root_os = probe.env_var("SystemRoot");
    let system_root = system_root_os
        .as_deref()
        .and_then(OsStr::to_str)
        .map(strip_wrapping_quotes);

    // 1 & 2. HKLM / HKCU 注册表 InstallPath
    for hive in [RegistryHive::LocalMachine, RegistryHive::CurrentUser] {
        if let Some(install_path) =
            probe.read_registry_string(hive, GIT_FOR_WINDOWS_SUBKEY, GIT_INSTALL_PATH_VALUE)
            && let Some(exe) = validate_git_bash_root(&install_path, system_root, probe)
        {
            return Some(exe);
        }
    }

    // 3. PATH 中的 git.exe 反推
    if let Some(path_var) = probe.env_var("PATH")
        && let Some(path_str) = path_var.to_str()
    {
        for entry in path_str.split(';').map(strip_wrapping_quotes) {
            if !is_windows_absolute(entry) {
                continue;
            }
            let git_exe = windows_join(entry, "git.exe");
            if !probe.file_exists(&git_exe) {
                continue;
            }
            for candidate_root in infer_git_roots_from_dir(entry) {
                if let Some(exe) = validate_git_bash_root(&candidate_root, system_root, probe) {
                    return Some(exe);
                }
            }
        }
    }

    // 4 & 5. 两个默认安装目录：%ProgramFiles%\Git、%LOCALAPPDATA%\Programs\Git
    for (env_key, suffix) in [("ProgramFiles", "Git"), ("LOCALAPPDATA", r"Programs\Git")] {
        if let Some(base_os) = probe.env_var(env_key)
            && let Some(base) = base_os.to_str().map(strip_wrapping_quotes)
            && is_windows_absolute(base)
        {
            let candidate_root = windows_join(base, suffix);
            if let Some(root_str) = candidate_root.to_str()
                && let Some(exe) = validate_git_bash_root(root_str, system_root, probe)
            {
                return Some(exe);
            }
        }
    }

    None
}

/// 探测 Unix `/etc/shells` 中首个存在且文件名精确匹配 `target_name` 的绝对路径。
#[must_use]
pub fn probe_unix_shell(target_name: &str, probe: &(impl ShellProbe + ?Sized)) -> Option<PathBuf> {
    if probe.is_windows() || target_name.is_empty() {
        return None;
    }
    let content = probe.read_etc_shells()?;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || !line.starts_with('/') {
            continue;
        }
        if line.chars().any(char::is_whitespace) {
            continue;
        }
        if line.split('/').any(|seg| seg == "." || seg == "..") {
            continue;
        }
        let Some(file_name) = line.rsplit('/').next() else {
            continue;
        };
        if file_name != target_name {
            continue;
        }
        let path = Path::new(line);
        if probe.file_exists(path) {
            return Some(path.to_path_buf());
        }
    }
    None
}

/// 从 Git Bash 可执行文件路径 `<root>\bin\bash.exe` 词法提取 `<root>`。
#[must_use]
pub fn git_bash_root_from_exe(exe: &Path) -> Option<String> {
    let raw = exe.to_str()?;
    let (bin_dir, exe_name) = split_last_windows_segment(raw)?;
    if !exe_name.eq_ignore_ascii_case("bash.exe") {
        return None;
    }
    let (root, bin_name) = split_last_windows_segment(bin_dir)?;
    if !bin_name.eq_ignore_ascii_case("bin") || !is_windows_absolute(root) {
        return None;
    }
    Some(root.to_owned())
}

fn validate_git_bash_root(
    raw_root: &str,
    system_root: Option<&str>,
    probe: &(impl ShellProbe + ?Sized),
) -> Option<PathBuf> {
    let root = strip_wrapping_quotes(raw_root);
    if !is_windows_absolute(root) || is_excluded_windows_git_path(root, system_root) {
        return None;
    }
    let bin_bash = windows_join(root, r"bin\bash.exe");
    let usr_bin_bash = windows_join(root, r"usr\bin\bash.exe");
    if probe.file_exists(&bin_bash) && probe.file_exists(&usr_bin_bash) {
        Some(bin_bash)
    } else {
        None
    }
}

/// 按 `<root>\cmd`、`<root>\bin`、`<root>\mingw64\bin` 规则反推候选 Git 安装根目录。
fn infer_git_roots_from_dir(entry: &str) -> Vec<String> {
    let mut roots = Vec::new();
    let Some((parent, leaf)) = split_last_windows_segment(entry) else {
        return roots;
    };
    if leaf.eq_ignore_ascii_case("cmd") {
        if is_windows_absolute(parent) {
            roots.push(parent.to_owned());
        }
    } else if leaf.eq_ignore_ascii_case("bin") {
        if let Some((grandparent, parent_leaf)) = split_last_windows_segment(parent)
            && parent_leaf.eq_ignore_ascii_case("mingw64")
            && is_windows_absolute(grandparent)
        {
            roots.push(grandparent.to_owned());
        }
        if is_windows_absolute(parent) {
            roots.push(parent.to_owned());
        }
    }
    roots
}

fn is_excluded_windows_git_path(path: &str, system_root: Option<&str>) -> bool {
    let Some((is_unc, segments)) = normalize_windows_segments(path) else {
        return true;
    };
    if segments.iter().any(|seg| seg == "windowsapps") {
        return true;
    }
    if let Some(sr) = system_root
        && is_windows_absolute(sr)
        && let Some((sr_unc, sr_segments)) = normalize_windows_segments(sr)
        && is_unc == sr_unc
        && !sr_segments.is_empty()
        && segments.len() >= sr_segments.len()
        && segments[..sr_segments.len()] == sr_segments[..]
    {
        return true;
    }
    false
}

/// 将 Windows 绝对路径词法归一化为 `(是否 UNC, 小写非空段列表)`；若含 `.` / `..` 相对段则返回 `None`。
fn normalize_windows_segments(path: &str) -> Option<(bool, Vec<String>)> {
    let is_unc = path.starts_with(r"\\");
    let segments: Vec<String> = path
        .split(['\\', '/'])
        .filter(|seg| !seg.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if segments.is_empty() || segments.iter().any(|seg| seg == "." || seg == "..") {
        return None;
    }
    Some((is_unc, segments))
}

fn split_last_windows_segment(path: &str) -> Option<(&str, &str)> {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let idx = trimmed.rfind(['\\', '/'])?;
    let parent = trimmed[..idx].trim_end_matches(['\\', '/']);
    let leaf = &trimmed[idx + 1..];
    if parent.is_empty() || leaf.is_empty() {
        return None;
    }
    Some((parent, leaf))
}

fn strip_wrapping_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].trim()
    } else {
        trimmed
    }
}

/// 词法判断 Windows 绝对路径（`X:\`、`X:/` 或 UNC `\\`），与宿主平台无关，相对条目（如 `.`）一律不接受。
pub(crate) fn is_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || path.starts_with(r"\\")
}

/// 以 Windows 反斜杠拼接路径（用于词法级跨平台路径构造）。
#[must_use]
pub fn windows_join(dir: &str, tail: &str) -> PathBuf {
    PathBuf::from(format!("{}\\{tail}", dir.trim_end_matches(['\\', '/'])))
}
