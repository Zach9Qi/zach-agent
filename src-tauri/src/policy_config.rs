//! 持久化安全策略配置管理与防绕过校验（`policy.json`，契约见 ADR-0013 第 3 节）。
//!
//! 安全不变量：
//! - 高危命令内置拒绝基线恒强制为 `true`，不接受通过配置或 IPC 关闭；
//! - 自定义 `Allow` 规则强制绑定 5 个受控内置工具之一且禁 `outside_workspace`，堵住跨工具审批绕过；
//! - 含 `commandPattern` 的规则强制绑定 `terminal_exec`；
//! - 可选匹配条件在 `Some(s)` 时禁止纯空白、`\0` 与控制字符，其中 `toolName` 禁任何空白而 `pathPattern`/`commandPattern` 允许内部普通空格 `' '`。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tool_fs::{TOOL_FILE_EDIT, TOOL_FILE_LIST, TOOL_FILE_READ, TOOL_FILE_WRITE};
use tool_terminal::TERMINAL_TOOL_NAME as TOOL_TERMINAL_EXEC;

use crate::approval::DEFAULT_DENIED_PATH_PATTERNS;
use crate::config::write_json_atomic;
use crate::dto::{
    BuiltinToolDefaultsDto, CustomPolicyRuleDto, IpcError, PolicyEffectKindDto, SecurityPolicyDto,
    WorkspaceBoundaryDto,
};

/// 持久化安全策略文件名（存放于 `app_config_dir` 下，与 `connection.json` 同目录）。
pub const POLICY_CONFIG_FILENAME: &str = "policy.json";

/// 允许出现在自定义 `Allow` 规则中的受控内置工具清单。
pub const CONTROLLED_BUILTIN_TOOLS: [&str; 5] = [
    TOOL_FILE_READ,
    TOOL_FILE_LIST,
    TOOL_FILE_WRITE,
    TOOL_FILE_EDIT,
    TOOL_TERMINAL_EXEC,
];

const MAX_RULE_ID_BYTES: usize = 64;
const MAX_RULE_REASON_CHARS: usize = 200;

/// 落盘至 `policy.json` 的持久化安全策略配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersistentPolicyConfig {
    pub builtin_defaults: BuiltinToolDefaultsDto,
    #[serde(default)]
    pub custom_rules: Vec<CustomPolicyRuleDto>,
    #[serde(default)]
    pub denied_path_patterns: Vec<String>,
}

impl Default for PersistentPolicyConfig {
    fn default() -> Self {
        Self {
            builtin_defaults: BuiltinToolDefaultsDto::default(),
            custom_rules: Vec::new(),
            denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
        }
    }
}

impl PersistentPolicyConfig {
    /// 转换为下发前端的 `SecurityPolicyDto`（附带只读默认禁用路径基线与恒为 `true` 的高危基线状态）。
    #[must_use]
    pub fn to_dto(&self) -> SecurityPolicyDto {
        SecurityPolicyDto {
            builtin_defaults: self.builtin_defaults,
            custom_rules: self.custom_rules.clone(),
            denied_path_patterns: self.denied_path_patterns.clone(),
            default_denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
            enable_high_risk_command_baseline: true,
        }
    }
}

/// 根据 `connection.json` 路径推导同目录下的 `policy.json` 路径。
#[must_use]
pub fn derive_policy_path_from_config(config_path: &Path) -> PathBuf {
    let parent = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join(POLICY_CONFIG_FILENAME)
}

fn validate_rule_id(raw: &str) -> Result<String, IpcError> {
    if raw.is_empty() || raw.len() > MAX_RULE_ID_BYTES {
        return Err(IpcError::invalid_input(format!(
            "策略规则 ID 长度须在 1 到 {MAX_RULE_ID_BYTES} 字节之间"
        )));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-'))
    {
        return Err(IpcError::invalid_input(
            "策略规则 ID 仅允许使用 ASCII 字母、数字、下划线、冒号与连字符",
        ));
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("default-") || lower.starts_with("baseline-") {
        return Err(IpcError::invalid_input(
            "策略规则 ID 不能使用宿主保留前缀 `default-` 或 `baseline-`",
        ));
    }
    Ok(raw.to_owned())
}

fn validate_rule_reason(raw: &str) -> Result<String, IpcError> {
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("策略规则说明不能包含控制字符"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("策略规则说明不能为空"));
    }
    if trimmed.chars().count() > MAX_RULE_REASON_CHARS {
        return Err(IpcError::invalid_input(format!(
            "策略规则说明不能超过 {MAX_RULE_REASON_CHARS} 个字符"
        )));
    }
    Ok(trimmed.to_owned())
}

fn validate_optional_tool_name(raw: Option<&str>) -> Result<Option<String>, IpcError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    if value.contains('\0') || value.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("规则 toolName 不能包含控制字符"));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("规则 toolName 不能为空白"));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(IpcError::invalid_input("规则 toolName 不能包含空白字符"));
    }
    Ok(Some(trimmed.to_owned()))
}

fn validate_optional_pattern(
    field_name: &str,
    raw: Option<&str>,
) -> Result<Option<String>, IpcError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    if value.contains('\0') || value.chars().any(char::is_control) {
        return Err(IpcError::invalid_input(format!(
            "规则 {field_name} 不能包含控制字符或空字节"
        )));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input(format!(
            "规则 {field_name} 不能为空白"
        )));
    }
    if trimmed.chars().any(|ch| ch.is_whitespace() && ch != ' ') {
        return Err(IpcError::invalid_input(format!(
            "规则 {field_name} 仅允许包含普通空格字符"
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

/// 校验并归一化单条自定义规则（ADR-0013 第 3 节全部 5 条安全边界）。
pub fn validate_custom_policy_rule(
    rule: &CustomPolicyRuleDto,
) -> Result<CustomPolicyRuleDto, IpcError> {
    let id = validate_rule_id(&rule.id)?;
    let reason = validate_rule_reason(&rule.reason)?;

    match (rule.effect, rule.risk_level) {
        (PolicyEffectKindDto::Ask, None) => {
            return Err(IpcError::invalid_input(
                "Ask 策略规则必须指定 riskLevel（low / medium / high）",
            ));
        }
        (PolicyEffectKindDto::Allow | PolicyEffectKindDto::Deny, Some(_)) => {
            return Err(IpcError::invalid_input(
                "Allow 与 Deny 策略规则不能传入 riskLevel",
            ));
        }
        _ => {}
    }

    let tool_name = validate_optional_tool_name(rule.tool_name.as_deref())?;
    let path_pattern = validate_optional_pattern("pathPattern", rule.path_pattern.as_deref())?;
    let command_pattern =
        validate_optional_pattern("commandPattern", rule.command_pattern.as_deref())?;

    if tool_name.is_none() && path_pattern.is_none() && command_pattern.is_none() {
        return Err(IpcError::invalid_input(
            "自定义规则至少须填写 toolName、pathPattern 或 commandPattern 中的一项",
        ));
    }

    if command_pattern.is_some() && tool_name.as_deref() != Some(TOOL_TERMINAL_EXEC) {
        return Err(IpcError::invalid_input(
            "包含 commandPattern 的规则必须将 toolName 精确指定为 terminal_exec",
        ));
    }

    if rule.effect == PolicyEffectKindDto::Allow {
        let Some(ref tool) = tool_name else {
            return Err(IpcError::invalid_input(
                "Allow 规则必须精确指定单个受控内置工具名，禁止省略或通配",
            ));
        };
        if !CONTROLLED_BUILTIN_TOOLS.contains(&tool.as_str()) {
            return Err(IpcError::invalid_input(format!(
                "Allow 规则仅允许指定受控内置工具之一（{}），收到 `{tool}`",
                CONTROLLED_BUILTIN_TOOLS.join(", ")
            )));
        }
        if rule.workspace_boundary == WorkspaceBoundaryDto::OutsideWorkspace {
            return Err(IpcError::invalid_input(
                "Allow 规则禁止将 workspaceBoundary 设为 outside_workspace",
            ));
        }
    }

    Ok(CustomPolicyRuleDto {
        id,
        effect: rule.effect,
        risk_level: rule.risk_level,
        tool_name,
        workspace_boundary: rule.workspace_boundary,
        path_pattern,
        command_pattern,
        reason,
    })
}

/// 校验并归一化禁用路径模式列表（禁空串/控制字符/`\0`，保序去重）。
pub fn validate_denied_path_patterns(raw: &[String]) -> Result<Vec<String>, IpcError> {
    let mut out = Vec::with_capacity(raw.len());
    let mut seen = HashSet::with_capacity(raw.len());
    for item in raw {
        if item.contains('\0') || item.chars().any(char::is_control) {
            return Err(IpcError::invalid_input(
                "禁用路径模式不能包含控制字符或空字节",
            ));
        }
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return Err(IpcError::invalid_input("禁用路径模式不能为空白"));
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

/// 校验并归一化完整 `PersistentPolicyConfig`。
pub fn validate_persistent_policy_config(
    config: &PersistentPolicyConfig,
) -> Result<PersistentPolicyConfig, IpcError> {
    let mut custom_rules = Vec::with_capacity(config.custom_rules.len());
    let mut seen_ids = HashSet::with_capacity(config.custom_rules.len());
    for raw_rule in &config.custom_rules {
        let validated = validate_custom_policy_rule(raw_rule)?;
        if !seen_ids.insert(validated.id.clone()) {
            return Err(IpcError::invalid_input(format!(
                "策略规则 ID `{}` 重复",
                validated.id
            )));
        }
        custom_rules.push(validated);
    }
    let denied_path_patterns = validate_denied_path_patterns(&config.denied_path_patterns)?;
    Ok(PersistentPolicyConfig {
        builtin_defaults: config.builtin_defaults,
        custom_rules,
        denied_path_patterns,
    })
}

/// 从磁盘加载 `policy.json`；缺失、损坏或校验失败时回退默认安全策略。
#[must_use]
pub fn load_policy_config_or_default(path: &Path) -> PersistentPolicyConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return PersistentPolicyConfig::default();
    };
    let Ok(parsed) = serde_json::from_str::<PersistentPolicyConfig>(&text) else {
        return PersistentPolicyConfig::default();
    };
    validate_persistent_policy_config(&parsed).unwrap_or_default()
}

/// 原子持久化 `policy.json`。
pub fn save_policy_config_atomic(
    path: &Path,
    config: &PersistentPolicyConfig,
) -> Result<(), IpcError> {
    let validated = validate_persistent_policy_config(config)?;
    let payload = serde_json::to_vec_pretty(&validated)
        .map_err(|err| IpcError::internal_error(format!("序列化安全策略配置失败：{err}")))?;
    write_json_atomic(path, POLICY_CONFIG_FILENAME, &payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{ApprovalRiskLevelDto, BuiltinToolPolicyActionDto, IpcErrorCode};

    fn sample_rule() -> CustomPolicyRuleDto {
        CustomPolicyRuleDto {
            id: "rule-git-status".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("terminal_exec".into()),
            workspace_boundary: WorkspaceBoundaryDto::Any,
            path_pattern: None,
            command_pattern: Some("git status*".into()),
            reason: "允许执行只读 git status".into(),
        }
    }

    #[test]
    fn allows_internal_spaces_in_command_and_path_patterns_and_rejects_control_chars() {
        let valid_cmd = validate_custom_policy_rule(&sample_rule()).unwrap();
        assert_eq!(valid_cmd.command_pattern.as_deref(), Some("git status*"));

        let valid_path = validate_custom_policy_rule(&CustomPolicyRuleDto {
            id: "rule-docs-read".into(),
            effect: PolicyEffectKindDto::Ask,
            risk_level: Some(ApprovalRiskLevelDto::Medium),
            tool_name: None,
            workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
            path_pattern: Some("My Docs/**".into()),
            command_pattern: None,
            reason: "访问文档目录前确认".into(),
        })
        .unwrap();
        assert_eq!(valid_path.path_pattern.as_deref(), Some("My Docs/**"));

        // 拒绝空白串、换行、空字节以及 toolName 含空格。
        for mut bad in [
            {
                let mut r = sample_rule();
                r.command_pattern = Some("   ".into());
                r
            },
            {
                let mut r = sample_rule();
                r.command_pattern = Some("git\nstatus".into());
                r
            },
            {
                let mut r = sample_rule();
                r.tool_name = Some("terminal exec".into());
                r
            },
            {
                let mut r = sample_rule();
                r.path_pattern = Some("a\0b".into());
                r
            },
        ] {
            if bad.command_pattern.as_deref() == Some("   ") {
                bad.tool_name = Some("terminal_exec".into());
            }
            assert_eq!(
                validate_custom_policy_rule(&bad).unwrap_err().code,
                IpcErrorCode::InvalidInput
            );
        }
    }

    #[test]
    fn blocks_cross_tool_allow_bypass_outside_allow_and_reserved_prefixes() {
        // 1. Allow 省略 toolName 或用通配符均必须拒绝。
        for bad_tool in [None, Some("*"), Some("file_*"), Some("unknown_tool")] {
            let err = validate_custom_policy_rule(&CustomPolicyRuleDto {
                id: "bad-allow".into(),
                effect: PolicyEffectKindDto::Allow,
                risk_level: None,
                tool_name: bad_tool.map(str::to_owned),
                workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
                path_pattern: Some("docs/**".into()),
                command_pattern: None,
                reason: "试图跨工具放行".into(),
            })
            .unwrap_err();
            assert_eq!(err.code, IpcErrorCode::InvalidInput);
        }

        // 2. Allow + outside_workspace 必须拒绝。
        assert_eq!(
            validate_custom_policy_rule(&CustomPolicyRuleDto {
                id: "bad-outside".into(),
                effect: PolicyEffectKindDto::Allow,
                risk_level: None,
                tool_name: Some("file_read".into()),
                workspace_boundary: WorkspaceBoundaryDto::OutsideWorkspace,
                path_pattern: Some("/tmp/**".into()),
                command_pattern: None,
                reason: "越界放行".into(),
            })
            .unwrap_err()
            .code,
            IpcErrorCode::InvalidInput
        );

        // 3. commandPattern 绑定非 terminal_exec 必须拒绝。
        for bad_tool in [None, Some("*"), Some("file_write")] {
            assert_eq!(
                validate_custom_policy_rule(&CustomPolicyRuleDto {
                    id: "bad-cmd-tool".into(),
                    effect: PolicyEffectKindDto::Deny,
                    risk_level: None,
                    tool_name: bad_tool.map(str::to_owned),
                    workspace_boundary: WorkspaceBoundaryDto::Any,
                    path_pattern: None,
                    command_pattern: Some("rm *".into()),
                    reason: "非终端工具配命令".into(),
                })
                .unwrap_err()
                .code,
                IpcErrorCode::InvalidInput
            );
        }

        // 4. 保留前缀、全空 matcher、Ask 缺 riskLevel、Allow 带 riskLevel 必须拒绝。
        for bad_id in ["default-foo", "baseline-bar", "DEFAULT-upper"] {
            let mut r = sample_rule();
            r.id = bad_id.into();
            assert_eq!(
                validate_custom_policy_rule(&r).unwrap_err().code,
                IpcErrorCode::InvalidInput
            );
        }
        assert_eq!(
            validate_custom_policy_rule(&CustomPolicyRuleDto {
                id: "empty-matcher".into(),
                effect: PolicyEffectKindDto::Deny,
                risk_level: None,
                tool_name: None,
                workspace_boundary: WorkspaceBoundaryDto::Any,
                path_pattern: None,
                command_pattern: None,
                reason: "空 matcher".into(),
            })
            .unwrap_err()
            .code,
            IpcErrorCode::InvalidInput
        );
        assert_eq!(
            validate_custom_policy_rule(&CustomPolicyRuleDto {
                id: "ask-no-risk".into(),
                effect: PolicyEffectKindDto::Ask,
                risk_level: None,
                tool_name: Some("file_write".into()),
                workspace_boundary: WorkspaceBoundaryDto::Any,
                path_pattern: None,
                command_pattern: None,
                reason: "缺少风险级别".into(),
            })
            .unwrap_err()
            .code,
            IpcErrorCode::InvalidInput
        );
        let mut allow_with_risk = sample_rule();
        allow_with_risk.risk_level = Some(ApprovalRiskLevelDto::Low);
        assert_eq!(
            validate_custom_policy_rule(&allow_with_risk)
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }

    #[test]
    fn atomic_save_and_reload_roundtrips_policy_json() {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-policy-unit-{}", std::process::id()));
        let path = dir.join("policy.json");
        let _ = fs::remove_dir_all(&dir);

        let policy = PersistentPolicyConfig {
            builtin_defaults: BuiltinToolDefaultsDto {
                file_read: BuiltinToolPolicyActionDto::Allow,
                file_list: BuiltinToolPolicyActionDto::Allow,
                file_write: BuiltinToolPolicyActionDto::Allow,
                file_edit: BuiltinToolPolicyActionDto::Deny,
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
            },
            custom_rules: vec![sample_rule()],
            denied_path_patterns: vec!["**/.env".into(), "**/*.secret".into()],
        };
        save_policy_config_atomic(&path, &policy).unwrap();
        assert_eq!(load_policy_config_or_default(&path), policy);
        let _ = fs::remove_dir_all(&dir);
    }
}
