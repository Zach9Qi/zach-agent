//! 审批模式、可记住选项、审批决策与审批应答 DTO（ADR-0028 第 4、6 节）。

use serde::{Deserialize, Serialize};

pub use agent_core::{
    ApprovalMode, ApprovalPrompt, PathAccessKind, RememberOption, RememberPayload, RememberScope,
    ShellKind,
};

/// 前端提交的人工审批决策 DTO（契约见 ADR-0028 第 4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ApprovalDecisionDto {
    ApproveOnce,
    ApproveAndRemember {
        option_id: String,
        scope: RememberScope,
    },
    Deny {
        #[serde(default)]
        feedback: Option<String>,
    },
}

/// `resolve_approval` 入参（契约见 ADR-0028 第 4、6 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveApprovalInput {
    pub session_id: String,
    pub run_id: String,
    pub tool_use_id: String,
    pub decision: ApprovalDecisionDto,
}

/// `resolve_approval` 幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveApprovalAck {
    pub resolved: bool,
}
