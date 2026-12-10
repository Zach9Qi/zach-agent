//! 人工审批风险等级、决策枚举与审批应答 DTO（ADR-0012 第 5 节）。

use agent_core::RiskLevel;
use serde::{Deserialize, Serialize};

/// 审批请求风险等级 DTO（与 `agent_core::RiskLevel` 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalRiskLevelDto {
    Low,
    Medium,
    High,
}

impl From<RiskLevel> for ApprovalRiskLevelDto {
    fn from(value: RiskLevel) -> Self {
        match value {
            RiskLevel::Low => Self::Low,
            RiskLevel::Medium => Self::Medium,
            RiskLevel::High => Self::High,
        }
    }
}

impl From<ApprovalRiskLevelDto> for RiskLevel {
    fn from(value: ApprovalRiskLevelDto) -> Self {
        match value {
            ApprovalRiskLevelDto::Low => Self::Low,
            ApprovalRiskLevelDto::Medium => Self::Medium,
            ApprovalRiskLevelDto::High => Self::High,
        }
    }
}

/// 前端提交的人工审批决策 DTO（契约见 ADR-0012 第 5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecisionDto {
    Once,
    Always,
    Deny,
}

/// `resolve_approval` 入参（契约见 ADR-0012 第 5 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveApprovalInput {
    pub session_id: String,
    pub run_id: String,
    pub tool_use_id: String,
    pub decision: ApprovalDecisionDto,
    #[serde(default)]
    pub reason: Option<String>,
}

/// `resolve_approval` 幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveApprovalAck {
    pub resolved: bool,
}
