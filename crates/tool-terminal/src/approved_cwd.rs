//! `terminal_exec` 省略 `cwd` 复用持久 `Agent` PTY 时的跨层工作目录审批凭证存储。
//!
//! 封堵 `before_tool` / `resolve_approval` 与 `TerminalTool::execute` 之间的 TOCTOU 窗口：
//! - `before_tool` 在返回 `RequireApproval` 时记录当时投影到的 `(terminal_id, canonical_cwd)`（或 `None`）；
//! - `before_tool` 返回 `Allow` 或 `resolve_approval(Once)` 核准通过时，写入按 `(session_id, tool_use_id)` 绑定的一次性凭证；
//! - `TerminalTool::execute` 在复用 `cwd_trust == Verified` 且位于工作区外的持久 PTY 前，强制消费并核对凭证与真实规范目录完全一致。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use agent_core::lock_unpoisoned;
use workspace_sandbox::{paths_equivalent, strip_display_path};

const MAX_TRACKED_ENTRIES: usize = 256;

/// 单次省略 `cwd` 调用所投影并核准的 `(terminal_id, canonical_cwd)` 目标快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedOmittedCwd {
    pub terminal_id: String,
    pub cwd: PathBuf,
}

impl ApprovedOmittedCwd {
    /// 规范化目录路径（展开符号链接并剥离 Windows `\\?\` 逐字前缀）构造不可变目标快照。
    #[must_use]
    pub fn new(terminal_id: impl Into<String>, cwd: PathBuf) -> Self {
        let canonical = std::fs::canonicalize(&cwd)
            .map(|p| strip_display_path(&p))
            .unwrap_or_else(|_| strip_display_path(&cwd));
        Self {
            terminal_id: terminal_id.into(),
            cwd: canonical,
        }
    }

    /// 核对目标 `terminal_id` 与规范化目录是否与本快照等价。
    #[must_use]
    pub fn matches(&self, terminal_id: &str, canonical_cwd: &Path) -> bool {
        self.terminal_id == terminal_id && paths_equivalent(&self.cwd, canonical_cwd)
    }
}

#[derive(Debug, Default)]
struct StoreState {
    evaluated: HashMap<(String, String), Option<ApprovedOmittedCwd>>,
    approved: HashMap<(String, String), ApprovedOmittedCwd>,
}

/// 单次运行内共享的内存审批凭证表（由宿主 `SessionApprovalHook` / `resolve_approval` 写入，`TerminalTool` 执行期一次性消费）。
#[derive(Debug, Default)]
pub struct ApprovedOmittedCwdStore {
    state: Mutex<StoreState>,
}

impl ApprovedOmittedCwdStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录 `before_tool` 返回 `RequireApproval` 时的持久 PTY 投影快照（`None` 表示当时无空闲可信 PTY）。
    pub fn record_evaluated(
        &self,
        session_id: &str,
        tool_use_id: &str,
        target: Option<ApprovedOmittedCwd>,
    ) {
        let mut guard = lock_unpoisoned(&self.state);
        if guard.evaluated.len() >= MAX_TRACKED_ENTRIES {
            guard.evaluated.clear();
        }
        guard
            .evaluated
            .insert((session_id.to_owned(), tool_use_id.to_owned()), target);
    }

    /// 读取 `before_tool` 记录的投影快照（若该调用未经 `before_tool` 记录则返回 `None`）。
    #[must_use]
    pub fn evaluated_for(
        &self,
        session_id: &str,
        tool_use_id: &str,
    ) -> Option<Option<ApprovedOmittedCwd>> {
        let guard = lock_unpoisoned(&self.state);
        guard
            .evaluated
            .get(&(session_id.to_owned(), tool_use_id.to_owned()))
            .cloned()
    }

    /// 清除指定调用的 `before_tool` 投影快照。
    pub fn clear_evaluated(&self, session_id: &str, tool_use_id: &str) {
        let mut guard = lock_unpoisoned(&self.state);
        guard
            .evaluated
            .remove(&(session_id.to_owned(), tool_use_id.to_owned()));
    }

    /// 写入已核准的一次性执行期持久 `cwd` 凭证。
    pub fn record_approved(&self, session_id: &str, tool_use_id: &str, target: ApprovedOmittedCwd) {
        let mut guard = lock_unpoisoned(&self.state);
        if guard.approved.len() >= MAX_TRACKED_ENTRIES {
            guard.approved.clear();
        }
        guard
            .approved
            .insert((session_id.to_owned(), tool_use_id.to_owned()), target);
    }

    /// 一次性消费指定调用的执行期持久 `cwd` 凭证。
    #[must_use]
    pub fn take_approved(&self, session_id: &str, tool_use_id: &str) -> Option<ApprovedOmittedCwd> {
        let mut guard = lock_unpoisoned(&self.state);
        guard
            .approved
            .remove(&(session_id.to_owned(), tool_use_id.to_owned()))
    }

    /// 清除指定会话的全部挂起与已核准记录。
    pub fn clear_session(&self, session_id: &str) {
        let mut guard = lock_unpoisoned(&self.state);
        guard.evaluated.retain(|(sid, _), _| sid != session_id);
        guard.approved.retain(|(sid, _), _| sid != session_id);
    }
}
