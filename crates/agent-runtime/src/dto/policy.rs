//! 持久化安全策略与自定义规则 DTO（ADR-0013 第 3 节）。

use agent_core::RiskLevel;
use approval_policy::{PolicyEffect, PolicyRule, RuleMatcher, WorkspaceBoundary};
use serde::{Deserialize, Serialize};

use super::approval::ApprovalRiskLevelDto;

/// 内置 9 项受控工具的默认策略动作 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinToolPolicyActionDto {
    Allow,
    Ask,
    Deny,
}

/// 内置 9 项受控工具默认动作配置（文件工具、Agent 终端工具默认 `allow`；`terminal_read_user` 默认 `ask` 且禁止升级始终允许）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuiltinToolDefaultsDto {
    pub file_read: BuiltinToolPolicyActionDto,
    pub file_list: BuiltinToolPolicyActionDto,
    pub file_write: BuiltinToolPolicyActionDto,
    pub file_edit: BuiltinToolPolicyActionDto,
    pub terminal_exec: BuiltinToolPolicyActionDto,
    pub terminal_list: BuiltinToolPolicyActionDto,
    pub terminal_read: BuiltinToolPolicyActionDto,
    pub terminal_read_user: BuiltinToolPolicyActionDto,
    pub terminal_interrupt: BuiltinToolPolicyActionDto,
}

impl Default for BuiltinToolDefaultsDto {
    fn default() -> Self {
        Self {
            file_read: BuiltinToolPolicyActionDto::Allow,
            file_list: BuiltinToolPolicyActionDto::Allow,
            file_write: BuiltinToolPolicyActionDto::Allow,
            file_edit: BuiltinToolPolicyActionDto::Allow,
            terminal_exec: BuiltinToolPolicyActionDto::Allow,
            terminal_list: BuiltinToolPolicyActionDto::Allow,
            terminal_read: BuiltinToolPolicyActionDto::Allow,
            terminal_read_user: BuiltinToolPolicyActionDto::Ask,
            terminal_interrupt: BuiltinToolPolicyActionDto::Allow,
        }
    }
}

/// 自定义安全策略规则的效果类别 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyEffectKindDto {
    Allow,
    Ask,
    Deny,
}

/// 自定义安全策略规则的工作区边界匹配条件 DTO（与 `approval_policy::WorkspaceBoundary` 互转）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBoundaryDto {
    InsideWorkspace,
    OutsideWorkspace,
    #[default]
    Any,
}

impl From<WorkspaceBoundaryDto> for WorkspaceBoundary {
    fn from(value: WorkspaceBoundaryDto) -> Self {
        match value {
            WorkspaceBoundaryDto::InsideWorkspace => Self::InsideWorkspace,
            WorkspaceBoundaryDto::OutsideWorkspace => Self::OutsideWorkspace,
            WorkspaceBoundaryDto::Any => Self::Any,
        }
    }
}

impl From<WorkspaceBoundary> for WorkspaceBoundaryDto {
    fn from(value: WorkspaceBoundary) -> Self {
        match value {
            WorkspaceBoundary::InsideWorkspace => Self::InsideWorkspace,
            WorkspaceBoundary::OutsideWorkspace => Self::OutsideWorkspace,
            WorkspaceBoundary::Any => Self::Any,
        }
    }
}

/// 持久化自定义安全策略规则 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomPolicyRuleDto {
    pub id: String,
    pub effect: PolicyEffectKindDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_level: Option<ApprovalRiskLevelDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub workspace_boundary: WorkspaceBoundaryDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_pattern: Option<String>,
    pub reason: String,
}

impl CustomPolicyRuleDto {
    /// 将已通过宿主校验的自定义规则转换为 `approval_policy::PolicyRule`。
    #[must_use]
    pub fn to_policy_rule(&self) -> PolicyRule {
        let effect = match self.effect {
            PolicyEffectKindDto::Allow => PolicyEffect::Allow,
            PolicyEffectKindDto::Ask => PolicyEffect::Ask {
                risk_level: self
                    .risk_level
                    .map(RiskLevel::from)
                    .unwrap_or(RiskLevel::Medium),
            },
            PolicyEffectKindDto::Deny => PolicyEffect::Deny,
        };
        PolicyRule {
            id: self.id.clone(),
            effect,
            matcher: RuleMatcher {
                tool_name: self.tool_name.clone(),
                workspace_boundary: self.workspace_boundary.into(),
                path_pattern: self.path_pattern.clone(),
                command_pattern: self.command_pattern.clone(),
            },
            reason: self.reason.clone(),
        }
    }
}

/// 面向前端展示的持久化安全策略配置 DTO（`enableHighRiskCommandBaseline` 恒为 `true`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityPolicyDto {
    pub builtin_defaults: BuiltinToolDefaultsDto,
    pub custom_rules: Vec<CustomPolicyRuleDto>,
    pub denied_path_patterns: Vec<String>,
    pub default_denied_path_patterns: Vec<String>,
    pub enable_high_risk_command_baseline: bool,
}

/// 保存安全策略配置的入参；刻意不含 `enableHighRiskCommandBaseline` 并启用 `deny_unknown_fields`，
/// 在反序列化期直接拒绝任何试图关闭高危命令内置拒绝基线的请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveSecurityPolicyInput {
    pub builtin_defaults: BuiltinToolDefaultsDto,
    pub custom_rules: Vec<CustomPolicyRuleDto>,
    pub denied_path_patterns: Vec<String>,
}
