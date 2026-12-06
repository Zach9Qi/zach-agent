//! 统一的禁用路径通配模式匹配原语（供 `approval-policy`、`tool-fs` 与 `tool-terminal` 共享）。

use crate::matcher::{
    is_absolute_path_pattern, is_unanchored_glob_pattern, path_glob_match,
    path_glob_match_unanchored,
};
use crate::path::{PathCheckOutcome, PathViolation};

/// 判断位于工作区内的路径是否命中单条路径模式：
/// 绝对模式匹配规范化绝对路径，相对模式匹配 `/` 分隔的工作区相对路径。
#[must_use]
pub fn matches_inside_path_pattern(
    pattern: &str,
    relative_path: &str,
    resolved_path: &str,
) -> bool {
    let ci = cfg!(windows);
    if is_absolute_path_pattern(pattern) {
        path_glob_match(pattern, resolved_path, ci)
    } else {
        path_glob_match(pattern, relative_path, ci)
    }
}

/// 判断位于工作区外的路径是否命中单条路径模式：
/// 仅匹配绝对模式或以 `**` 开头的无锚点模式，避免相对模式误伤区外路径。
#[must_use]
pub fn matches_outside_path_pattern(pattern: &str, resolved_path: &str) -> bool {
    let ci = cfg!(windows);
    if is_absolute_path_pattern(pattern) {
        path_glob_match(pattern, resolved_path, ci)
    } else if is_unanchored_glob_pattern(pattern) {
        path_glob_match_unanchored(pattern, resolved_path, ci)
    } else {
        false
    }
}

/// 在 `patterns` 中查找首条命中的禁用路径模式；未命中返回 `None`。
#[must_use]
pub fn find_denied_path_pattern<'a>(
    patterns: &'a [String],
    inside_workspace: bool,
    relative_path: Option<&str>,
    resolved_path: &str,
) -> Option<&'a str> {
    if patterns.is_empty() {
        return None;
    }
    for pat in patterns {
        let matched = if inside_workspace {
            if let Some(rel) = relative_path {
                matches_inside_path_pattern(pat, rel, resolved_path)
            } else {
                matches_outside_path_pattern(pat, resolved_path)
            }
        } else {
            matches_outside_path_pattern(pat, resolved_path)
        };
        if matched {
            return Some(pat.as_str());
        }
    }
    None
}

/// 将 `denied_path_patterns` 施加到 [`PathCheckOutcome`] 上：
/// 若工作区内或工作区外路径命中任一禁用模式，统一转换为 [`PathViolation::DeniedByPattern`]。
#[must_use]
pub fn apply_denied_path_patterns(
    outcome: PathCheckOutcome,
    patterns: &[String],
) -> PathCheckOutcome {
    if patterns.is_empty() {
        return outcome;
    }
    match outcome {
        PathCheckOutcome::InsideWorkspace {
            resolved_path,
            relative_path,
            exists,
        } => {
            let resolved_str = resolved_path.to_string_lossy().into_owned();
            if let Some(pattern) =
                find_denied_path_pattern(patterns, true, Some(&relative_path), &resolved_str)
            {
                return PathCheckOutcome::Violation(PathViolation::DeniedByPattern {
                    pattern: pattern.to_owned(),
                    resolved: resolved_str,
                });
            }
            PathCheckOutcome::InsideWorkspace {
                resolved_path,
                relative_path,
                exists,
            }
        }
        PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { resolved }) => {
            if let Some(pattern) = find_denied_path_pattern(patterns, false, None, &resolved) {
                return PathCheckOutcome::Violation(PathViolation::DeniedByPattern {
                    pattern: pattern.to_owned(),
                    resolved,
                });
            }
            PathCheckOutcome::Violation(PathViolation::OutsideWorkspace { resolved })
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{apply_denied_path_patterns, find_denied_path_pattern};
    use crate::path::{PathCheckOutcome, PathViolation};

    #[test]
    fn applies_denied_patterns_consistently_for_inside_and_outside_outcomes() {
        let patterns = vec!["**/.env*".to_owned(), "secrets/**".to_owned()];

        let inside_hit = apply_denied_path_patterns(
            PathCheckOutcome::InsideWorkspace {
                resolved_path: PathBuf::from("/repo/secrets/key.txt"),
                relative_path: "secrets/key.txt".to_owned(),
                exists: true,
            },
            &patterns,
        );
        assert!(matches!(
            inside_hit,
            PathCheckOutcome::Violation(PathViolation::DeniedByPattern { ref pattern, .. })
                if pattern == "secrets/**"
        ));

        let outside_env = apply_denied_path_patterns(
            PathCheckOutcome::Violation(PathViolation::OutsideWorkspace {
                resolved: "/other/.env.local".to_owned(),
            }),
            &patterns,
        );
        assert!(matches!(
            outside_env,
            PathCheckOutcome::Violation(PathViolation::DeniedByPattern { ref pattern, .. })
                if pattern == "**/.env*"
        ));

        // 相对禁用模式不误伤工作区外路径。
        let outside_rel = find_denied_path_pattern(&patterns, false, None, "/other/secrets/a.txt");
        assert_eq!(outside_rel, None);
    }
}
