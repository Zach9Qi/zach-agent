//! 无正则依赖的线性时间通配符匹配模块（用于工具名、路径模式与命令模式）。

/// 比较两个字符是否相等，支持可选 ASCII 大小写不敏感折叠。
#[inline]
fn chars_eq(a: char, b: char, case_insensitive_ascii: bool) -> bool {
    if case_insensitive_ascii {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// 执行通用通配符匹配（支持 `*` 匹配任意长度字符、`?` 匹配单个字符），
/// 采用双指针线性算法避免指数级回溯风险。
#[must_use]
pub fn wildcard_match(pattern: &str, text: &str, case_insensitive_ascii: bool) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || chars_eq(p[pi], t[ti], case_insensitive_ascii)) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

/// 路径的根前缀分类，用于杜绝绝对路径与工作区相对路径在模式匹配时互相混淆。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathRoot {
    Relative,
    UnixRoot,
    WindowsDrive(char),
}

fn strip_verbatim_prefix_for_glob(raw: &str) -> &str {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            return rest;
        }
    }
    raw
}

fn parse_path_root_and_segments(raw: &str) -> (PathRoot, Vec<String>) {
    let cleaned = strip_verbatim_prefix_for_glob(raw);
    let replaced = cleaned.replace('\\', "/");
    let bytes = replaced.as_bytes();

    let (root, rest) = if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'/'
    {
        (
            PathRoot::WindowsDrive((bytes[0] as char).to_ascii_uppercase()),
            &replaced[3..],
        )
    } else if let Some(stripped) = replaced.strip_prefix('/') {
        (PathRoot::UnixRoot, stripped)
    } else {
        (PathRoot::Relative, replaced.as_str())
    };

    let segments = rest
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .map(ToOwned::to_owned)
        .collect();
    (root, segments)
}

/// 判断路径模式是否显式锚定在绝对根（`/`、`\` 或 Windows 盘符 `<alpha>:[\/]`）。
#[must_use]
pub fn is_absolute_path_pattern(pattern: &str) -> bool {
    let (root, _) = parse_path_root_and_segments(pattern);
    root != PathRoot::Relative
}

/// 判断路径模式是否以跨任意目录前缀 `**` 开头（例如 `**/.env*`、`**/*.pem`）。
#[must_use]
pub fn is_unanchored_glob_pattern(pattern: &str) -> bool {
    let (root, segs) = parse_path_root_and_segments(pattern);
    root == PathRoot::Relative && segs.first().is_some_and(|s| s == "**")
}

fn match_segment_slices(
    pat_segs: &[String],
    path_segs: &[String],
    case_insensitive_ascii: bool,
) -> bool {
    let m = pat_segs.len();
    let n = path_segs.len();
    // dp[i][j] 表示 pat_segs[..i] 是否匹配 path_segs[..j]
    let mut dp = vec![vec![false; n + 1]; m + 1];
    dp[0][0] = true;

    for i in 1..=m {
        if pat_segs[i - 1] == "**" {
            dp[i][0] = dp[i - 1][0];
        }
    }

    for i in 1..=m {
        for j in 1..=n {
            if pat_segs[i - 1] == "**" {
                // `**` 匹配 0 段（dp[i-1][j]）或匹配 1+ 段（dp[i][j-1]）
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if dp[i - 1][j - 1]
                && wildcard_match(&pat_segs[i - 1], &path_segs[j - 1], case_insensitive_ascii)
            {
                dp[i][j] = true;
            }
        }
    }

    dp[m][n]
}

/// 执行路径通配符匹配（统一将 `\` 规整为 `/`，支持 `**` 跨任意层级目录、单段 `*` 与 `?`）。
///
/// 严格区分绝对路径与相对路径根类型：相对模式（如 `tmp/**`）绝不会匹配绝对路径（如 `/tmp/project/Cargo.toml`）。
#[must_use]
pub fn path_glob_match(pattern: &str, path: &str, case_insensitive_ascii: bool) -> bool {
    let (pat_root, pat_segs) = parse_path_root_and_segments(pattern);
    let (path_root, path_segs) = parse_path_root_and_segments(path);
    if pat_root != path_root {
        return false;
    }
    match_segment_slices(&pat_segs, &path_segs, case_insensitive_ascii)
}

/// 使用以 `**` 开头的无锚点路径模式匹配任意绝对或相对路径（仅在 `is_unanchored_glob_pattern` 为真时使用）。
#[must_use]
pub fn path_glob_match_unanchored(pattern: &str, path: &str, case_insensitive_ascii: bool) -> bool {
    let (pat_root, pat_segs) = parse_path_root_and_segments(pattern);
    if pat_root != PathRoot::Relative || pat_segs.first().is_none_or(|s| s != "**") {
        return false;
    }
    let (_, path_segs) = parse_path_root_and_segments(path);
    match_segment_slices(&pat_segs, &path_segs, case_insensitive_ascii)
}

#[cfg(test)]
mod tests {
    use super::{
        is_absolute_path_pattern, is_unanchored_glob_pattern, path_glob_match,
        path_glob_match_unanchored, wildcard_match,
    };

    #[test]
    fn wildcard_match_supports_star_question_and_case_folding() {
        assert!(wildcard_match("echo *", "echo ok", false));
        assert!(wildcard_match("echo *", "echo ok 2>&1", false));
        assert!(!wildcard_match("echo *", "cat /etc/passwd", false));
        assert!(wildcard_match("read_????", "read_file", false));
        assert!(!wildcard_match("read_????", "read_files", false));
        assert!(wildcard_match("Read_*", "read_file", true));
        assert!(!wildcard_match("Read_*", "read_file", false));
    }

    #[test]
    fn path_glob_match_handles_single_double_stars_and_root_separation() {
        assert!(path_glob_match("src/*.rs", "src/main.rs", false));
        assert!(!path_glob_match("src/*.rs", "src/sub/main.rs", false));
        assert!(path_glob_match("src/**/*.rs", "src/main.rs", false));
        assert!(path_glob_match("src/**/*.rs", "src/a/b/main.rs", false));
        assert!(path_glob_match(
            "docs/**/*.md",
            r"docs\architecture\adr\0009.md",
            false
        ));
        assert!(path_glob_match("SRC/**/*.RS", "src/sub/lib.rs", true));
        assert!(!path_glob_match("SRC/**/*.RS", "src/sub/lib.rs", false));

        // 相对模式绝不能匹配带绝对根的路径
        assert!(!path_glob_match("tmp/**", "/tmp/project/Cargo.toml", false));
        assert!(!path_glob_match("/tmp/**", "tmp/project/Cargo.toml", false));
        assert!(path_glob_match("/tmp/**", "/tmp/project/Cargo.toml", false));
        assert!(path_glob_match(
            r"C:\allowed\**",
            r"c:/allowed/sub/file.txt",
            true
        ));
        assert!(!path_glob_match(
            r"C:\allowed\**",
            r"D:\allowed\sub\file.txt",
            true
        ));

        assert!(is_absolute_path_pattern("/etc/**"));
        assert!(is_absolute_path_pattern(r"C:\Secrets\**"));
        assert!(!is_absolute_path_pattern("tmp/**"));
        assert!(is_unanchored_glob_pattern("**/.env*"));
        assert!(!is_unanchored_glob_pattern("tmp/**"));
        assert!(path_glob_match_unanchored(
            "**/.env*",
            "/tmp/other/.env.local",
            false
        ));
    }
}
