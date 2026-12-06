//! 跨平台工作区路径边界校验器。
//!
//! 覆盖 [ADR-0009](../../docs/architecture/adr/0009-approval-policy-and-workspace-boundary.md) 第 3 节：
//! - 相对路径基于规范化 `workspace_root` 解析，禁止依赖进程 CWD；
//! - 已存在目标经 `fs::canonicalize` 展开全部符号链接与 `..`；
//! - 悬空符号链接（`symlink_metadata` 存在但 `canonicalize` 失败）拦截且绝不放行；
//! - 不存在目标通过逐组件规范推进 / 最深已存在祖先规范化 + 尾部非存在片段禁止 `..`/根/盘符校验，
//!   封堵经由越界软链接创建新文件的逃逸路径；
//! - 跨平台拒绝空串、`\0`、Windows 驱动器相对路径（`C:foo` / `\foo`）、UNC（`\\server\share` / `\\?\UNC\...`）
//!   与设备路径（`\\.\...` / `\??\...`），统一剥离盘符逐字长路径前缀 `\\?\` 并按盘符与分量 ASCII 大小写不敏感比较。

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::error::SandboxError;

/// 原始路径或边界校验的违规原因分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathViolation {
    /// 缺失必需路径参数或参数类型不是字符串。
    MissingOrInvalidType { detail: String },
    /// 路径为空字符串或纯空白字符串。
    EmptyPath,
    /// 路径包含 NUL (`\0`) 字节。
    NullByte,
    /// 路径包含非法控制字符（如 `\n`、`\r`、`\x1b` 等）。
    ControlChar,
    /// Windows 驱动器相对路径（如 `C:foo`、`C:`）或当前盘符根相对路径（如 `\Windows`）。
    DriveRelativePath { raw: String },
    /// UNC 网络路径（如 `\\server\share\x`、`\\?\UNC\server\share\x`）。
    UncPath { raw: String },
    /// 设备或内核命名空间路径（如 `\\.\PhysicalDrive0`、`\??\...`、非盘符 `\\?\...`）。
    DevicePath { raw: String },
    /// 目标或祖先表现为悬空符号链接，无法安全解析真实位置。
    DanglingSymlink { raw: String },
    /// 目标不存在且未存在尾部包含 `..` 或非法前缀，存在穿越风险。
    TraversalInNonExistentTail { raw: String },
    /// 路径越出已授权工作区目录范围。
    OutsideWorkspace { resolved: String },
    /// 文件系统元数据不可读或无法安全解析。
    Unresolvable { raw: String, detail: String },
    /// 命中明确配置的禁用路径模式。
    DeniedByPattern { pattern: String, resolved: String },
}

impl PathViolation {
    /// 该路径违规是否属于必须直接 `Deny` 的非法/禁用类别。
    #[must_use]
    pub const fn is_hard_deny(&self) -> bool {
        matches!(
            self,
            Self::MissingOrInvalidType { .. }
                | Self::EmptyPath
                | Self::NullByte
                | Self::ControlChar
                | Self::DriveRelativePath { .. }
                | Self::UncPath { .. }
                | Self::DevicePath { .. }
                | Self::DeniedByPattern { .. }
        )
    }

    /// 生成面向用户与模型的中文说明文案。
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            Self::MissingOrInvalidType { detail } => format!("路径参数缺失或类型无效: {detail}"),
            Self::EmptyPath => "路径参数为空字符串".to_owned(),
            Self::NullByte => "路径参数包含非法空字符 (\\0)".to_owned(),
            Self::ControlChar => "路径参数包含非法控制字符".to_owned(),
            Self::DriveRelativePath { raw } => {
                format!("拒绝驱动器相对路径 `{raw}`（禁止依赖进程盘符当前目录）")
            }
            Self::UncPath { raw } => format!("拦截 UNC 网络路径 `{raw}`"),
            Self::DevicePath { raw } => format!("拒绝设备命名空间路径 `{raw}`"),
            Self::DanglingSymlink { raw } => format!("路径 `{raw}` 涉及悬空符号链接，拒绝自动放行"),
            Self::TraversalInNonExistentTail { raw } => {
                format!("不存在目标路径 `{raw}` 包含非法父目录穿越分量")
            }
            Self::OutsideWorkspace { resolved } => {
                format!("目标路径 `{resolved}` 越出工作区边界")
            }
            Self::Unresolvable { raw, detail } => {
                format!("路径 `{raw}` 无法安全解析: {detail}")
            }
            Self::DeniedByPattern { pattern, resolved } => {
                format!("路径 `{resolved}` 命中禁用路径模式 `{pattern}`")
            }
        }
    }
}

/// 工作区路径校验的最终结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathCheckOutcome {
    /// 路径位于工作区或额外授权根目录内。
    InsideWorkspace {
        /// 规范化后的绝对路径（Windows 盘符路径已去除 `\\?\` 逐字前缀）。
        resolved_path: PathBuf,
        /// 相对于匹配根目录的规范化相对路径（统一以 `/` 分隔，用于 `path_pattern` 匹配）。
        relative_path: String,
        /// 目标在校验时刻是否已真实存在。
        exists: bool,
    },
    /// 路径存在越界、软链接逃逸或非法格式违规。
    Violation(PathViolation),
}

/// 跨平台纯词法 Windows 路径边界校验结果（便于在任意宿主平台执行 Windows 专项测试与复核）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsLexicalOutcome {
    InsideWorkspace {
        normalized_path: String,
        relative_path: String,
    },
    Violation(PathViolation),
}

/// 原始字符串路径的跨平台前置分类结果。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RawPathKind<'a> {
    Invalid(PathViolation),
    WindowsAbsolute(&'a str),
    UnixAbsolute(&'a str),
    Relative(&'a str),
}

/// 判断路径是否为 `<ASCII字母>:\...` 或 `<ASCII字母>:/...` 形式的 Windows 盘符绝对路径。
fn is_windows_drive_absolute(s: &str) -> bool {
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

/// 剥离 Windows 盘符逐字长路径前缀 `\\?\`（保留 `\\?\UNC\` 与设备前缀不剥离以便后续拦截）。
#[must_use]
pub fn strip_windows_verbatim_drive_prefix(raw: &str) -> &str {
    if let Some(rest) = raw.strip_prefix(r"\\?\")
        && is_windows_drive_absolute(rest)
    {
        return rest;
    }
    raw
}

/// 跨平台识别原始路径中的非法格式、设备命名空间、UNC 网络路径与驱动器相对路径。
fn classify_raw_path(raw: &str) -> RawPathKind<'_> {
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
            .all(|(r, c)| r.eq_ignore_ascii_case(c));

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

/// 规范化后的允许根目录（用于精确按路径分量执行边界前缀比较）。
#[derive(Debug, Clone)]
struct CanonicalRoot {
    /// 供 `fs::canonicalize` / `join` 使用的真实规范路径。
    canonical: PathBuf,
    /// 展示用路径（Windows 上已剥离 `\\?\` 逐字前缀）。
    display: PathBuf,
    /// 按平台提取的可比较前缀表示。
    match_key: NormalizedPathKey,
}

#[derive(Debug, Clone)]
enum NormalizedPathKey {
    Windows { drive: char, segments: Vec<String> },
    Unix { segments: Vec<OsString> },
}

impl NormalizedPathKey {
    fn from_canonical_path(path: &Path) -> Result<Self, String> {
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
    fn relative_subpath(&self, candidate: &Self) -> Option<String> {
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
                    .all(|(r, c)| r.eq_ignore_ascii_case(c));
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

/// 剥离展示路径上的 Windows 盘符逐字长路径前缀 `\\?\`。
#[must_use]
pub fn strip_display_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = strip_windows_verbatim_drive_prefix(&raw);
    PathBuf::from(stripped)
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

fn build_canonical_root(path: &Path) -> Result<CanonicalRoot, SandboxError> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(SandboxError::InvalidWorkspaceRoot {
            path: path.to_path_buf(),
            reason: "工作区路径为空、包含空字符或控制字符".to_owned(),
        });
    }
    let canonical = fs::canonicalize(path).map_err(|err| SandboxError::InvalidWorkspaceRoot {
        path: path.to_path_buf(),
        reason: format!("无法规范化目录: {err}"),
    })?;
    if !canonical.is_dir() {
        return Err(SandboxError::InvalidWorkspaceRoot {
            path: path.to_path_buf(),
            reason: "目标路径不是目录".to_owned(),
        });
    }
    let display = strip_display_path(&canonical);
    let match_key = NormalizedPathKey::from_canonical_path(&canonical).map_err(|reason| {
        SandboxError::InvalidWorkspaceRoot {
            path: path.to_path_buf(),
            reason,
        }
    })?;
    Ok(CanonicalRoot {
        canonical,
        display,
        match_key,
    })
}

/// 绑定规范化工作区根目录与额外授权目录的路径边界校验器。
#[derive(Debug, Clone)]
pub struct WorkspacePathValidator {
    workspace_root: CanonicalRoot,
    extra_allowed_roots: Vec<CanonicalRoot>,
    extra_display_roots: Vec<PathBuf>,
}

impl WorkspacePathValidator {
    /// 初始化路径边界校验器，并在初始化期规范化工作区根目录与额外授权目录。
    pub fn new(
        workspace_root: impl AsRef<Path>,
        extra_allowed_roots: impl IntoIterator<Item = PathBuf>,
    ) -> Result<Self, SandboxError> {
        let workspace_root = build_canonical_root(workspace_root.as_ref())?;
        let mut extras = Vec::new();
        let mut extra_displays = Vec::new();
        for root in extra_allowed_roots {
            let built = build_canonical_root(&root)?;
            extra_displays.push(built.display.clone());
            extras.push(built);
        }
        Ok(Self {
            workspace_root,
            extra_allowed_roots: extras,
            extra_display_roots: extra_displays,
        })
    }

    /// 返回规范化后的主工作区根目录（Windows 已去除 `\\?\` 前缀）。
    #[must_use]
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root.display
    }

    /// 返回规范化后的额外授权根目录列表。
    #[must_use]
    pub fn extra_allowed_roots(&self) -> &[PathBuf] {
        &self.extra_display_roots
    }

    /// 校验单个原始路径字符串是否安全落于工作区边界内。
    #[must_use]
    pub fn validate(&self, raw_path: &str) -> PathCheckOutcome {
        match classify_raw_path(raw_path) {
            RawPathKind::Invalid(violation) => PathCheckOutcome::Violation(violation),
            RawPathKind::WindowsAbsolute(abs) => {
                if cfg!(windows) {
                    self.validate_absolute_path(raw_path, Path::new(abs))
                } else {
                    // 非 Windows 宿主禁止将 Windows 盘符绝对路径当作相对路径拼入工作区
                    PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
                        resolved: abs.to_owned(),
                    })
                }
            }
            RawPathKind::UnixAbsolute(abs) => {
                if cfg!(windows) {
                    // Windows 上单 `/` 开头表示当前盘符根相对路径，依赖进程盘符上下文
                    PathCheckOutcome::Violation(PathViolation::DriveRelativePath {
                        raw: raw_path.to_owned(),
                    })
                } else {
                    self.validate_absolute_path(raw_path, Path::new(abs))
                }
            }
            RawPathKind::Relative(rel) => self.validate_from_base(
                raw_path,
                self.workspace_root.canonical.clone(),
                Path::new(rel),
            ),
        }
    }

    /// 校验绝对路径：已存在时直接 `canonicalize`；不存在时若含 `..` 走逐组件规范推进，
    /// 否则回溯至最深已存在祖先节点做 `canonicalize` 并验证尾部片段无穿越分量。
    fn validate_absolute_path(&self, raw_path: &str, target: &Path) -> PathCheckOutcome {
        match fs::symlink_metadata(target) {
            Ok(_) => match fs::canonicalize(target) {
                Ok(canon) => self.finish_with_ancestor(&canon, &[], true, raw_path),
                Err(_) => PathCheckOutcome::Violation(PathViolation::DanglingSymlink {
                    raw: raw_path.to_owned(),
                }),
            },
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let has_parent_dir = target
                    .components()
                    .any(|c| matches!(c, Component::ParentDir));
                if has_parent_dir {
                    self.validate_absolute_with_parent_dirs(raw_path, target)
                } else {
                    self.validate_nonexistent_by_ancestor_walk(raw_path, target)
                }
            }
            Err(err) => PathCheckOutcome::Violation(PathViolation::Unresolvable {
                raw: raw_path.to_owned(),
                detail: err.to_string(),
            }),
        }
    }

    /// 对不含 `..` 的不存在绝对路径回溯查找最深已存在祖先（每步使用 `symlink_metadata` 以捕获悬空链接）。
    fn validate_nonexistent_by_ancestor_walk(
        &self,
        raw_path: &str,
        target: &Path,
    ) -> PathCheckOutcome {
        let mut components: Vec<Component<'_>> = target.components().collect();
        let mut tail_rev: Vec<OsString> = Vec::new();

        while let Some(last) = components.pop() {
            match last {
                Component::Normal(seg) => tail_rev.push(seg.to_os_string()),
                Component::CurDir => continue,
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return PathCheckOutcome::Violation(
                        PathViolation::TraversalInNonExistentTail {
                            raw: raw_path.to_owned(),
                        },
                    );
                }
            }

            let ancestor: PathBuf = components.iter().collect();
            if ancestor.as_os_str().is_empty() {
                break;
            }
            match fs::symlink_metadata(&ancestor) {
                Ok(_) => match fs::canonicalize(&ancestor) {
                    Ok(canon_ancestor) => {
                        if !canon_ancestor.is_dir() {
                            return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                                raw: raw_path.to_owned(),
                                detail: format!(
                                    "最深已存在祖先 `{}` 不是目录",
                                    strip_display_path(&canon_ancestor).display()
                                ),
                            });
                        }
                        tail_rev.reverse();
                        return self.finish_with_ancestor(
                            &canon_ancestor,
                            &tail_rev,
                            false,
                            raw_path,
                        );
                    }
                    Err(_) => {
                        return PathCheckOutcome::Violation(PathViolation::DanglingSymlink {
                            raw: raw_path.to_owned(),
                        });
                    }
                },
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => {
                    return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                        raw: raw_path.to_owned(),
                        detail: err.to_string(),
                    });
                }
            }
        }

        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
            resolved: raw_path.to_owned(),
        })
    }

    /// 对含 `..` 的不存在绝对路径从根前缀开始逐组件规范推进，防止软链接与 `..` 折叠顺序歧义。
    fn validate_absolute_with_parent_dirs(
        &self,
        raw_path: &str,
        target: &Path,
    ) -> PathCheckOutcome {
        let mut root_base = PathBuf::new();
        let mut remaining = PathBuf::new();
        let mut in_prefix = true;

        for comp in target.components() {
            match comp {
                Component::Prefix(_) | Component::RootDir if in_prefix => {
                    root_base.push(comp.as_os_str());
                }
                other => {
                    in_prefix = false;
                    remaining.push(other.as_os_str());
                }
            }
        }

        let canon_root = match fs::canonicalize(&root_base) {
            Ok(p) => p,
            Err(err) => {
                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                    raw: raw_path.to_owned(),
                    detail: format!("无法规范化根路径 `{}`: {err}", root_base.display()),
                });
            }
        };

        self.validate_from_base(raw_path, canon_root, &remaining)
    }

    /// 从已规范化的真实基目录出发逐组件推进：
    /// - 已存在分量每步 `symlink_metadata` + `canonicalize`（立刻展开软链接并捕获悬空链接）；
    /// - 进入未存在尾部后仅允许纯 `Normal` 分量，严禁 `..`、根路径或盘符前缀。
    fn validate_from_base(
        &self,
        raw_path: &str,
        mut cur: PathBuf,
        rel_path: &Path,
    ) -> PathCheckOutcome {
        let mut tail: Vec<OsString> = Vec::new();
        let mut entered_nonexistent = false;

        for comp in rel_path.components() {
            match comp {
                Component::CurDir => {}
                Component::Prefix(_) | Component::RootDir => {
                    return PathCheckOutcome::Violation(
                        PathViolation::TraversalInNonExistentTail {
                            raw: raw_path.to_owned(),
                        },
                    );
                }
                Component::ParentDir => {
                    if entered_nonexistent {
                        return PathCheckOutcome::Violation(
                            PathViolation::TraversalInNonExistentTail {
                                raw: raw_path.to_owned(),
                            },
                        );
                    }
                    // `cur` 已是经 `fs::canonicalize` 展开软链接后的规范绝对路径；
                    // 直接取 `cur.parent()` 避免在 Windows 逐字路径 `\\?\...` 末尾拼接 `..` 导致 API 失败。
                    if let Some(parent) = cur.parent() {
                        match fs::canonicalize(parent) {
                            Ok(canon) => cur = canon,
                            Err(err) => {
                                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                                    raw: raw_path.to_owned(),
                                    detail: err.to_string(),
                                });
                            }
                        }
                    }
                }
                Component::Normal(seg) => {
                    if entered_nonexistent {
                        tail.push(seg.to_os_string());
                        continue;
                    }
                    let next = cur.join(seg);
                    match fs::symlink_metadata(&next) {
                        Ok(_) => match fs::canonicalize(&next) {
                            Ok(canon) => cur = canon,
                            Err(_) => {
                                return PathCheckOutcome::Violation(
                                    PathViolation::DanglingSymlink {
                                        raw: raw_path.to_owned(),
                                    },
                                );
                            }
                        },
                        Err(err) if err.kind() == ErrorKind::NotFound => {
                            if !cur.is_dir() {
                                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                                    raw: raw_path.to_owned(),
                                    detail: format!(
                                        "已存在祖先 `{}` 不是目录",
                                        strip_display_path(&cur).display()
                                    ),
                                });
                            }
                            entered_nonexistent = true;
                            tail.push(seg.to_os_string());
                        }
                        Err(err) => {
                            return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                                raw: raw_path.to_owned(),
                                detail: err.to_string(),
                            });
                        }
                    }
                }
            }
        }

        self.finish_with_ancestor(&cur, &tail, !entered_nonexistent, raw_path)
    }

    fn finish_with_ancestor(
        &self,
        canonical_ancestor: &Path,
        tail: &[OsString],
        exists: bool,
        raw_path: &str,
    ) -> PathCheckOutcome {
        let ancestor_key = match NormalizedPathKey::from_canonical_path(canonical_ancestor) {
            Ok(key) => key,
            Err(detail) => {
                return PathCheckOutcome::Violation(PathViolation::Unresolvable {
                    raw: raw_path.to_owned(),
                    detail,
                });
            }
        };

        let mut resolved_display = strip_display_path(canonical_ancestor);
        for seg in tail {
            resolved_display.push(seg);
        }

        let roots = std::iter::once(&self.workspace_root).chain(self.extra_allowed_roots.iter());
        for root in roots {
            if let Some(mut rel_prefix) = root.match_key.relative_subpath(&ancestor_key) {
                for seg in tail {
                    let seg_str = seg.to_string_lossy();
                    if !rel_prefix.is_empty() {
                        rel_prefix.push('/');
                    }
                    rel_prefix.push_str(&seg_str);
                }
                return PathCheckOutcome::InsideWorkspace {
                    resolved_path: resolved_display,
                    relative_path: rel_prefix,
                    exists,
                };
            }
        }

        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
            resolved: resolved_display.to_string_lossy().into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::{
        PathCheckOutcome, PathViolation, WindowsLexicalOutcome, WorkspacePathValidator,
        canonicalize_workspace_root, strip_windows_verbatim_drive_prefix,
        validate_windows_path_lexical,
    };

    #[test]
    fn strip_verbatim_preserves_unc_and_strips_drive_prefix() {
        assert_eq!(
            strip_windows_verbatim_drive_prefix(r"\\?\C:\workspace\a"),
            r"C:\workspace\a"
        );
        assert_eq!(
            strip_windows_verbatim_drive_prefix(r"\\?\c:/workspace/a"),
            r"c:/workspace/a"
        );
        assert_eq!(
            strip_windows_verbatim_drive_prefix(r"\\?\UNC\server\share\x"),
            r"\\?\UNC\server\share\x"
        );
        assert_eq!(
            strip_windows_verbatim_drive_prefix(r"\\.\PhysicalDrive0"),
            r"\\.\PhysicalDrive0"
        );
    }

    #[test]
    fn windows_lexical_boundary_handles_case_verbatim_unc_device_and_drive_relative() {
        let root = r"\\?\C:\workspace";

        match validate_windows_path_lexical(root, r"\\?\C:\workspace\a") {
            WindowsLexicalOutcome::InsideWorkspace { relative_path, .. } => {
                assert_eq!(relative_path, "a");
            }
            other => panic!("带 \\\\?\\ 前缀的工作区内路径应通过: {other:?}"),
        }

        match validate_windows_path_lexical(root, r"c:\WORKSPACE\a") {
            WindowsLexicalOutcome::InsideWorkspace { relative_path, .. } => {
                assert_eq!(relative_path, "a");
            }
            other => panic!("盘符与分量大小写差异应通过: {other:?}"),
        }

        match validate_windows_path_lexical(r"C:\workspace", r"src/main.rs") {
            WindowsLexicalOutcome::InsideWorkspace { relative_path, .. } => {
                assert_eq!(relative_path, "src/main.rs");
            }
            other => panic!("相对路径应基于工作区解析: {other:?}"),
        }

        // 防字符串前缀子串绕过（C:\workspace_evil 不是 C:\workspace 子目录）
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", r"c:\WORKSPACE_evil\a"),
            WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace { .. })
        ));

        // 跨盘符
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", r"D:\workspace\a"),
            WindowsLexicalOutcome::Violation(PathViolation::OutsideWorkspace { .. })
        ));

        // 驱动器相对路径、当前盘符根相对路径
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", "C:rel.txt"),
            WindowsLexicalOutcome::Violation(PathViolation::DriveRelativePath { .. })
        ));
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", "C:"),
            WindowsLexicalOutcome::Violation(PathViolation::DriveRelativePath { .. })
        ));
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", r"\Windows\System32"),
            WindowsLexicalOutcome::Violation(PathViolation::DriveRelativePath { .. })
        ));

        // UNC 网络路径
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", r"\\server\share\x"),
            WindowsLexicalOutcome::Violation(PathViolation::UncPath { .. })
        ));
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", r"\\?\UNC\server\share\x"),
            WindowsLexicalOutcome::Violation(PathViolation::UncPath { .. })
        ));

        // 设备路径
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", r"\\.\PhysicalDrive0"),
            WindowsLexicalOutcome::Violation(PathViolation::DevicePath { .. })
        ));
        assert!(matches!(
            validate_windows_path_lexical(r"C:\workspace", r"\\?\GLOBALROOT\Device\Harddisk0"),
            WindowsLexicalOutcome::Violation(PathViolation::DevicePath { .. })
        ));
    }

    #[test]
    fn validator_rejects_empty_null_and_windows_special_namespaces_on_all_platforms() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let validator = WorkspacePathValidator::new(temp.path(), Vec::new()).expect("初始化失败");

        assert!(matches!(
            validator.validate(""),
            PathCheckOutcome::Violation(PathViolation::EmptyPath)
        ));
        assert!(matches!(
            validator.validate("   \t  "),
            PathCheckOutcome::Violation(PathViolation::ControlChar)
        ));
        assert!(matches!(
            validator.validate("   "),
            PathCheckOutcome::Violation(PathViolation::EmptyPath)
        ));
        assert!(matches!(
            validator.validate("src/a\0b.rs"),
            PathCheckOutcome::Violation(PathViolation::NullByte)
        ));
        assert!(matches!(
            validator.validate("src/a\nb.rs"),
            PathCheckOutcome::Violation(PathViolation::ControlChar)
        ));
        assert!(matches!(
            validator.validate("src/a\x1bb.rs"),
            PathCheckOutcome::Violation(PathViolation::ControlChar)
        ));
        assert!(PathViolation::EmptyPath.is_hard_deny());
        assert!(PathViolation::ControlChar.is_hard_deny());
        assert!(matches!(
            validator.validate("C:rel.txt"),
            PathCheckOutcome::Violation(PathViolation::DriveRelativePath { .. })
        ));
        assert!(matches!(
            validator.validate(r"\\server\share\x"),
            PathCheckOutcome::Violation(PathViolation::UncPath { .. })
        ));
        assert!(matches!(
            validator.validate(r"\\?\UNC\server\share\x"),
            PathCheckOutcome::Violation(PathViolation::UncPath { .. })
        ));
        assert!(matches!(
            validator.validate(r"\\.\PhysicalDrive0"),
            PathCheckOutcome::Violation(PathViolation::DevicePath { .. })
        ));
    }

    #[test]
    fn canonicalize_workspace_root_rejects_blank_control_relative_and_accepts_dir() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let file = temp.path().join("file.txt");
        fs::write(&file, "x").expect("写入文件失败");
        for bad in [
            "",
            "   ",
            "relative/dir",
            "/tmp/has\0nul",
            "/tmp/has\nnewline",
            "C:rel",
            r"\\server\share\repo",
            r"\\.\PhysicalDrive0",
            file.to_str().expect("UTF-8 路径"),
        ] {
            assert!(
                canonicalize_workspace_root(bad).is_err(),
                "非法工作区根 `{bad}` 必须被拒绝"
            );
        }

        let ok = canonicalize_workspace_root(temp.path().to_str().expect("UTF-8 路径"))
            .expect("合法临时目录应通过规范化");
        assert!(!ok.starts_with(r"\\?\"));
    }

    #[test]
    fn validator_rejects_nonexistent_or_file_workspace_root() {
        let temp = TempDir::new().expect("创建临时目录失败");
        let file = temp.path().join("not_a_dir.txt");
        fs::write(&file, "x").expect("写入文件失败");
        assert!(WorkspacePathValidator::new(&file, Vec::new()).is_err());
        assert!(WorkspacePathValidator::new(temp.path().join("missing"), Vec::new()).is_err());
    }
}
