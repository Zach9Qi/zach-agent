//! 原始路径分类、跨平台纯词法 Windows 路径校验与规范化路径前缀键。

use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::error::SandboxError;

use super::display::strip_windows_verbatim_drive_prefix;
use super::{PathViolation, WindowsLexicalOutcome};

/// 原始字符串路径的跨平台前置分类结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RawPathKind<'a> {
    Invalid(PathViolation),
    WindowsAbsolute(&'a str),
    UnixAbsolute(&'a str),
    Relative(&'a str),
}

/// 判断路径是否为 `<ASCII字母>:\...` 或 `<ASCII字母>:/...` 形式的 Windows 盘符绝对路径。
pub(super) fn is_windows_drive_absolute(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// 判断路径是否为 `<ASCII字母>:` 或 `<ASCII字母>:<非分隔符>...` 形式的 Windows 驱动器相对路径。
fn is_windows_drive_relative(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || (bytes[2] != b'\\' && bytes[2] != b'/'))
}

fn starts_with_unc_keyword(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    bytes.len() >= 4
        && bytes[0..3].eq_ignore_ascii_case(b"UNC")
        && (bytes[3] == b'\\' || bytes[3] == b'/')
}

/// Windows 路径分量合法性检查：硬拒绝 NTFS 备用数据流冒号 `:` 与 Win32 隐式剥离的尾随 `.`/空格（`.` 与 `..` 除外）。
pub(super) fn validate_windows_segment(raw: &str, seg: &str) -> Result<(), PathViolation> {
    if seg.is_empty() || seg == "." || seg == ".." {
        return Ok(());
    }
    if seg.contains(':') {
        return Err(PathViolation::InvalidPathSegment {
            raw: raw.to_owned(),
            detail: format!("路径分量 `{seg}` 包含 NTFS 备用数据流冒号 `:`"),
        });
    }
    if seg.ends_with('.') || seg.ends_with(' ') {
        return Err(PathViolation::InvalidPathSegment {
            raw: raw.to_owned(),
            detail: format!("路径分量 `{seg}` 包含 Windows 尾随点或空格"),
        });
    }
    Ok(())
}

fn validate_windows_body_segments(raw: &str, body: &str) -> Result<(), PathViolation> {
    for part in body.split(['\\', '/']) {
        validate_windows_segment(raw, part)?;
    }
    Ok(())
}

/// 按 Windows NTFS 1-to-1 `$UpCase` 语义折叠单个字符：
/// 仅当 Unicode 大写映射仍为单字符时折叠（避免 `İ` 1-to-2 展开误把不同目录判为等价，同时归并 `σ`/`ς` -> `Σ`）。
#[inline]
pub(crate) fn fold_windows_case_char(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_uppercase();
    }
    let mut upper = ch.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(folded), None) => folded,
        _ => ch,
    }
}

/// Windows 路径分量/全文的 1-to-1 Unicode 大小写不敏感比较（ASCII 走零分配快路径）。
pub(super) fn eq_windows_case_insensitive(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.chars()
            .map(fold_windows_case_char)
            .eq(b.chars().map(fold_windows_case_char))
    }
}

/// 跨平台识别原始路径中的非法格式、设备命名空间、UNC 网络路径与驱动器相对路径。
pub(crate) fn classify_raw_path(raw: &str) -> RawPathKind<'_> {
    if raw.is_empty() {
        return RawPathKind::Invalid(PathViolation::EmptyPath);
    }
    if raw.contains('\0') {
        return RawPathKind::Invalid(PathViolation::NullByte);
    }
    if raw.chars().any(char::is_control) {
        return RawPathKind::Invalid(PathViolation::ControlChar);
    }
    if raw.trim().is_empty() {
        return RawPathKind::Invalid(PathViolation::EmptyPath);
    }

    // 1. 设备/内核对象命名空间（\\.\、//./、\??\）
    if raw.starts_with(r"\\.\") || raw.starts_with("//./") || raw.starts_with(r"\??\") {
        return RawPathKind::Invalid(PathViolation::DevicePath {
            raw: raw.to_owned(),
        });
    }

    // 2. 逐字长路径前缀 \\?\ 或 //?/
    if let Some(rest) = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
    {
        if starts_with_unc_keyword(rest) {
            return RawPathKind::Invalid(PathViolation::UncPath {
                raw: raw.to_owned(),
            });
        }
        if is_windows_drive_absolute(rest) {
            if let Err(v) = validate_windows_body_segments(raw, &rest[2..]) {
                return RawPathKind::Invalid(v);
            }
            return RawPathKind::WindowsAbsolute(rest);
        }
        if is_windows_drive_relative(rest) {
            return RawPathKind::Invalid(PathViolation::DriveRelativePath {
                raw: raw.to_owned(),
            });
        }
        return RawPathKind::Invalid(PathViolation::DevicePath {
            raw: raw.to_owned(),
        });
    }

    // 3. UNC 网络路径（\\server\share 或 //server/share）
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return RawPathKind::Invalid(PathViolation::UncPath {
            raw: raw.to_owned(),
        });
    }

    // 4. Windows 盘符路径（区分盘符绝对路径与驱动器相对路径）
    if is_windows_drive_absolute(raw) {
        if let Err(v) = validate_windows_body_segments(raw, &raw[2..]) {
            return RawPathKind::Invalid(v);
        }
        return RawPathKind::WindowsAbsolute(raw);
    }
    if is_windows_drive_relative(raw) {
        return RawPathKind::Invalid(PathViolation::DriveRelativePath {
            raw: raw.to_owned(),
        });
    }

    // 5. 单反斜杠根相对路径（\Windows\System32，在 Windows 上依赖进程当前盘符）
    if raw.starts_with('\\') {
        return RawPathKind::Invalid(PathViolation::DriveRelativePath {
            raw: raw.to_owned(),
        });
    }

    // 6. Unix 绝对路径
    if raw.starts_with('/') {
        return RawPathKind::UnixAbsolute(raw);
    }

    if cfg!(windows)
        && let Err(v) = validate_windows_body_segments(raw, raw)
    {
        return RawPathKind::Invalid(v);
    }

    RawPathKind::Relative(raw)
}

/// 剥离 Windows 盘符绝对路径字符串为 `(大写盘符, 路径分段列表)`，折叠 `.` 并在遇到越根 `..` 时报错。
fn parse_windows_absolute_segments(abs: &str) -> Result<(char, Vec<String>), PathViolation> {
    let mut chars = abs.chars();
    let Some(drive) = chars.next().filter(char::is_ascii_alphabetic) else {
        return Err(PathViolation::DriveRelativePath {
            raw: abs.to_owned(),
        });
    };
    let drive_upper = drive.to_ascii_uppercase();
    let rest = &abs[2..];
    let mut segments: Vec<String> = Vec::new();
    for part in rest.split(['\\', '/']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if segments.pop().is_none() {
                return Err(PathViolation::OutsideWorkspace {
                    resolved: abs.to_owned(),
                });
            }
            continue;
        }
        validate_windows_segment(abs, part)?;
        segments.push(part.to_owned());
    }
    Ok((drive_upper, segments))
}

fn format_windows_segments(drive: char, segments: &[String]) -> String {
    if segments.is_empty() {
        format!("{drive}:\\")
    } else {
        format!("{drive}:\\{}", segments.join("\\"))
    }
}

/// 跨平台纯词法校验 Windows 风格路径与工作区前缀边界（剥离 `\\?\`、盘符与分量 ASCII 大小写不敏感、
/// 拦截驱动器相对路径、UNC 与设备路径）。
#[must_use]
pub fn validate_windows_path_lexical(root: &str, candidate: &str) -> WindowsLexicalOutcome {
    let root_abs = match classify_raw_path(root) {
        RawPathKind::WindowsAbsolute(abs) => abs,
        RawPathKind::Invalid(v) => return WindowsLexicalOutcome::Violation(v),
        _ => {
            return WindowsLexicalOutcome::Violation(PathViolation::Unresolvable {
                raw: root.to_owned(),
                detail: "工作区根不是有效的 Windows 盘符绝对路径".to_owned(),
            });
        }
    };

    let (root_drive, root_segments) = match parse_windows_absolute_segments(root_abs) {
        Ok(parsed) => parsed,
        Err(v) => return WindowsLexicalOutcome::Violation(v),
    };

    let (cand_drive, cand_segments) = match classify_raw_path(candidate) {
        RawPathKind::Invalid(v) => return WindowsLexicalOutcome::Violation(v),
        RawPathKind::UnixAbsolute(_) => {
            return WindowsLexicalOutcome::Violation(PathViolation::DriveRelativePath {
                raw: candidate.to_owned(),
            });
        }
        RawPathKind::WindowsAbsolute(abs) => match parse_windows_absolute_segments(abs) {
            Ok(parsed) => parsed,
            Err(v) => return WindowsLexicalOutcome::Violation(v),
        },
        RawPathKind::Relative(rel) => {
            let mut segs = root_segments.clone();
            for part in rel.split(['\\', '/']) {
                if part.is_empty() || part == "." {
                    continue;
                }
                if part == ".." {
                    if segs.pop().is_none() {
                        return WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace {
                            resolved: format_windows_segments(root_drive, &segs),
                        });
                    }
                    continue;
                }
                if let Err(v) = validate_windows_segment(candidate, part) {
                    return WindowsLexicalOutcome::Violation(v);
                }
                segs.push(part.to_owned());
            }
            (root_drive, segs)
        }
    };

    let normalized_path = format_windows_segments(cand_drive, &cand_segments);
    let inside = cand_drive == root_drive
        && cand_segments.len() >= root_segments.len()
        && root_segments
            .iter()
            .zip(cand_segments.iter())
            .all(|(r, c)| eq_windows_case_insensitive(r, c));

    if inside {
        let relative_path = cand_segments[root_segments.len()..].join("/");
        WindowsLexicalOutcome::InsideWorkspace {
            normalized_path,
            relative_path,
        }
    } else {
        WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace {
            resolved: normalized_path,
        })
    }
}

#[derive(Debug, Clone)]
pub(super) enum NormalizedPathKey {
    Windows { drive: char, segments: Vec<String> },
    Unix { segments: Vec<OsString> },
}

impl NormalizedPathKey {
    pub(super) fn from_canonical_path(path: &Path) -> Result<Self, String> {
        let raw = path.to_string_lossy();
        let stripped = strip_windows_verbatim_drive_prefix(&raw);

        if is_windows_drive_absolute(stripped) {
            let (drive, segments) =
                parse_windows_absolute_segments(stripped).map_err(|v| v.reason())?;
            return Ok(Self::Windows { drive, segments });
        }

        if cfg!(windows) {
            return Err(format!("无法从 Windows 规范路径解析盘符前缀: `{raw}`"));
        }

        let mut segments = Vec::new();
        for comp in path.components() {
            match comp {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(seg) => segments.push(seg.to_os_string()),
                Component::ParentDir | Component::Prefix(_) => {
                    return Err(format!("规范化后的路径包含意外分量: `{raw}`"));
                }
            }
        }
        Ok(Self::Unix { segments })
    }

    /// 判定 `candidate` 是否位于 `self`（根目录）之内，若在内部则返回 `/` 分隔的相对路径。
    pub(super) fn relative_subpath(&self, candidate: &Self) -> Option<String> {
        match (self, candidate) {
            (
                Self::Windows {
                    drive: root_drive,
                    segments: root_segs,
                },
                Self::Windows {
                    drive: cand_drive,
                    segments: cand_segs,
                },
            ) => {
                if root_drive != cand_drive || cand_segs.len() < root_segs.len() {
                    return None;
                }
                let prefix_matches = root_segs
                    .iter()
                    .zip(cand_segs.iter())
                    .all(|(r, c)| eq_windows_case_insensitive(r, c));
                if prefix_matches {
                    Some(cand_segs[root_segs.len()..].join("/"))
                } else {
                    None
                }
            }
            (
                Self::Unix {
                    segments: root_segs,
                },
                Self::Unix {
                    segments: cand_segs,
                },
            ) => {
                if cand_segs.len() < root_segs.len() {
                    return None;
                }
                let prefix_matches = root_segs.iter().zip(cand_segs.iter()).all(|(r, c)| r == c);
                if prefix_matches {
                    let rel = cand_segs[root_segs.len()..]
                        .iter()
                        .map(|s| s.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    Some(rel)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

/// 校验并规范化会话/运行时绑定的本地工作区根目录。
///
/// 统一复用 [`classify_raw_path`]：拒绝空串、纯空白、`\0`、控制字符、相对路径、驱动器相对路径、
/// UNC 与设备命名空间路径，经 `fs::canonicalize` 核验有效目录并剥离 Windows `\\?\` 前缀，
/// 并在规范化后二次核验防止经由符号链接逃逸到网络共享或设备命名空间。
pub fn canonicalize_workspace_root(raw: &str) -> Result<String, SandboxError> {
    let invalid = |reason: String| SandboxError::InvalidWorkspaceRoot {
        path: PathBuf::from(raw),
        reason,
    };

    let candidate = match classify_raw_path(raw) {
        RawPathKind::Invalid(violation) => return Err(invalid(violation.reason())),
        RawPathKind::WindowsAbsolute(abs) => {
            if cfg!(windows) {
                abs
            } else {
                return Err(invalid("工作区路径必须是当前操作系统的绝对路径".to_owned()));
            }
        }
        RawPathKind::UnixAbsolute(abs) => {
            if cfg!(windows) {
                return Err(invalid(
                    "Windows 下工作区路径必须包含盘符绝对路径".to_owned(),
                ));
            }
            abs
        }
        RawPathKind::Relative(_) => {
            return Err(invalid(
                "工作区路径必须是绝对路径，不支持相对路径".to_owned(),
            ));
        }
    };

    let canonical = fs::canonicalize(Path::new(candidate))
        .map_err(|err| invalid(format!("工作区目录不存在或无法访问: {err}")))?;
    if !canonical.is_dir() {
        return Err(invalid("所选工作区路径不是有效目录".to_owned()));
    }
    let canon_str = canonical
        .to_str()
        .ok_or_else(|| invalid("工作区路径包含无效 UTF-8 字符".to_owned()))?;
    let stripped = strip_windows_verbatim_drive_prefix(canon_str);
    let post_ok = match classify_raw_path(stripped) {
        RawPathKind::WindowsAbsolute(_) => cfg!(windows),
        RawPathKind::UnixAbsolute(_) => !cfg!(windows),
        RawPathKind::Invalid(_) | RawPathKind::Relative(_) => false,
    };
    if !post_ok {
        return Err(invalid(
            "规范化后的工作区路径落在不受支持的网络或设备命名空间内".to_owned(),
        ));
    }
    Ok(stripped.to_owned())
}
