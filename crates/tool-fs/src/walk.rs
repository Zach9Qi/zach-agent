//! `grep` 与 `find` 共用的安全目录遍历器与 Glob 过滤器：
//! 自动遵守 `.gitignore`、硬拦截 `.git/` 与 `denied_path_patterns`、严禁跟随软链与 Windows 目录联接。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use globset::{Glob, GlobMatcher};
use ignore::{Walk, WalkBuilder};

use crate::sandbox::{FsSandbox, ResolvedTarget, is_symlink_or_reparse_link, strip_display_path};

pub(crate) enum GlobFilter {
    FileName(GlobMatcher),
    RelPath(GlobMatcher),
}

impl GlobFilter {
    pub(crate) fn compile(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("glob pattern cannot be empty".to_owned());
        }
        let normalized = trimmed.replace('\\', "/");
        if normalized.contains('/') {
            let matcher = Glob::new(&normalized)
                .map_err(|err| format!("invalid glob `{raw}`: {err}"))?
                .compile_matcher();
            Ok(Self::RelPath(matcher))
        } else {
            let matcher = Glob::new(&normalized)
                .map_err(|err| format!("invalid glob `{raw}`: {err}"))?
                .compile_matcher();
            Ok(Self::FileName(matcher))
        }
    }

    pub(crate) fn matches(&self, rel_path: &str, file_name: &str) -> bool {
        match self {
            Self::FileName(m) => m.is_match(file_name),
            Self::RelPath(m) => m.is_match(rel_path),
        }
    }
}

pub(crate) fn slash_relative(base: &Path, entry: &Path) -> Option<String> {
    let rel = entry.strip_prefix(base).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    Some(parts.join("/"))
}

pub(crate) fn workspace_rel_for_entry(
    target: &ResolvedTarget,
    canon_root: &Path,
    entry_path: &Path,
) -> Option<String> {
    if !target.inside_workspace {
        return None;
    }
    let sub = slash_relative(canon_root, entry_path)?;
    let base = target.relative_path.as_deref().unwrap_or("");
    if base.is_empty() {
        Some(sub)
    } else if sub.is_empty() {
        Some(base.to_owned())
    } else {
        Some(format!("{base}/{sub}"))
    }
}

pub(crate) fn output_path_for_entry(
    target: &ResolvedTarget,
    canon_root: &Path,
    entry_path: &Path,
) -> String {
    if let Some(ws_rel) = workspace_rel_for_entry(target, canon_root, entry_path)
        && !ws_rel.is_empty()
    {
        return ws_rel;
    }
    if let Some(sub) = slash_relative(canon_root, entry_path)
        && !sub.is_empty()
    {
        return format!(
            "{}/{}",
            strip_display_path(&target.path)
                .to_string_lossy()
                .trim_end_matches(['/', '\\']),
            sub
        );
    }
    strip_display_path(entry_path)
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn build_safe_walker(
    sandbox: Arc<FsSandbox>,
    target: &ResolvedTarget,
    canon_root: PathBuf,
    max_depth: Option<usize>,
) -> Walk {
    let inside_workspace = target.inside_workspace;
    let base_rel = target.relative_path.clone().unwrap_or_default();
    let root_for_filter = canon_root.clone();

    let mut builder = WalkBuilder::new(&canon_root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(true)
        .parents(true)
        .require_git(false)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b));

    if let Some(d) = max_depth {
        builder.max_depth(Some(d));
    }

    builder.filter_entry(move |entry| {
        if entry.depth() == 0 {
            return true;
        }
        if entry.file_name() == ".git" {
            return false;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        if is_symlink_or_reparse_link(path, &meta) {
            return false;
        }
        let ws_rel = if inside_workspace {
            slash_relative(&root_for_filter, path).map(|sub| {
                if base_rel.is_empty() {
                    sub
                } else if sub.is_empty() {
                    base_rel.clone()
                } else {
                    format!("{base_rel}/{sub}")
                }
            })
        } else {
            None
        };
        let resolved_str = strip_display_path(path).to_string_lossy().into_owned();
        !sandbox.is_denied_path(inside_workspace, ws_rel.as_deref(), &resolved_str)
    });

    builder.build()
}
