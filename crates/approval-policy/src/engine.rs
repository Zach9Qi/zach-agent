//! 审批策略引擎 `ApprovalPolicyEngine` 与 `agent_core::Hook` 实现。

use std::collections::HashSet;

use agent_core::{
    BoxFuture, CoreError, Hook, RiskLevel, ToolCallContext, ToolHookDecision, ToolPolicyMetadata,
};
use command_guard::{CommandAnalysis, CommandAnalyzer};
use serde_json::Value;
use workspace_sandbox::{
    PathCheckOutcome, PathViolation, WorkspacePathValidator, apply_denied_path_patterns,
    find_denied_path_pattern,
};

use crate::model::{
    DEFAULT_COMMAND_ARG_KEYS, DEFAULT_PATH_ARG_KEYS, PathArgCheck, PolicyConfig, PolicyEffect,
    PolicyError, PolicyEvaluation, WorkspaceBoundary,
};
use crate::rule_eval::{
    are_allow_command_rules_disabled, command_pattern_matches, push_unique_id,
    resolve_final_decision, rule_matches_non_command,
};

#[derive(Default)]
struct EvalAccumulator {
    matched_rule_ids: Vec<String>,
    deny_reasons: Vec<String>,
    ask_candidates: Vec<(RiskLevel, String)>,
}

/// 基于 `allow / ask / deny` 的审批策略引擎。
///
/// 实现 `agent_core::Hook::before_tool` 接入 `AgentRuntime`，同时提供同步判定 API
/// 供 `T-021`（文件沙箱工具）与 `T-022`（受控终端工具）在执行期做纵深防御复核。
#[derive(Debug, Clone)]
pub struct ApprovalPolicyEngine {
    config: PolicyConfig,
    path_validator: WorkspacePathValidator,
    command_analyzer: CommandAnalyzer,
}

impl ApprovalPolicyEngine {
    /// 依据配置初始化策略引擎，并立即规范化工作区根目录与额外授权目录。
    pub fn new(config: PolicyConfig) -> Result<Self, PolicyError> {
        let path_validator = WorkspacePathValidator::new(
            &config.workspace_root,
            config.extra_allowed_roots.clone(),
        )?;
        let command_analyzer = CommandAnalyzer::new(config.enable_high_risk_command_baseline);
        Ok(Self {
            config,
            path_validator,
            command_analyzer,
        })
    }

    /// 返回生效配置引用。
    #[must_use]
    pub fn config(&self) -> &PolicyConfig {
        &self.config
    }

    /// 返回内部工作区路径边界校验器，供工具层纵深防御复用。
    #[must_use]
    pub fn path_validator(&self) -> &WorkspacePathValidator {
        &self.path_validator
    }

    /// 返回内部命令分析器，供终端工具纵深防御复用。
    #[must_use]
    pub fn command_analyzer(&self) -> &CommandAnalyzer {
        &self.command_analyzer
    }

    /// 返回指定工具的声明式策略元数据；未注册时 fail-closed 返回 `ToolPolicyMetadata::default()`。
    #[must_use]
    pub fn tool_metadata(&self, tool_name: &str) -> ToolPolicyMetadata {
        self.config
            .tool_metadata
            .get(tool_name)
            .cloned()
            .unwrap_or_default()
    }

    /// 同步评估单次工具调用，返回裁决结果及完整诊断信息。
    ///
    /// 裁决优先级严格遵循 `Deny > Ask > Allow`，多条 `Ask` 取最高 `RiskLevel`，
    /// 无规则命中时失败安全回退 `RequireApproval { risk_level: default_fallback_risk_level, .. }`。
    #[must_use]
    pub fn evaluate(&self, call: &ToolCallContext) -> PolicyEvaluation {
        let mut acc = EvalAccumulator::default();

        // 1. 路径参数提取与工作区边界校验
        let path_checks = self.inspect_path_arguments(call);
        let observed_boundary =
            summarize_path_checks(&path_checks, &mut acc.deny_reasons, &mut acc.ask_candidates);

        // 2. 命令参数提取、两级复合命令拆解与高危基线检测
        let command_analysis =
            self.inspect_command_argument(call, &mut acc.deny_reasons, &mut acc.ask_candidates);

        // 3. 策略规则匹配与合并
        let all_allowed = if let Some(analysis) = &command_analysis {
            self.evaluate_rules_for_command_call(
                call,
                &path_checks,
                observed_boundary,
                analysis,
                &mut acc,
            )
        } else {
            self.evaluate_rules_for_non_command_call(
                call,
                &path_checks,
                observed_boundary,
                &mut acc,
            )
        };

        // 4. 严格按 deny > ask > allow 收敛最终裁决
        let decision = resolve_final_decision(
            &call.tool_name,
            &acc.deny_reasons,
            &acc.ask_candidates,
            all_allowed,
            self.config.default_fallback_risk_level,
        );

        PolicyEvaluation {
            decision,
            matched_rule_ids: acc.matched_rule_ids,
            path_checks,
            command_analysis,
        }
    }

    /// 同步评估单次工具调用并仅返回 `ToolHookDecision`。
    #[must_use]
    pub fn evaluate_decision(&self, call: &ToolCallContext) -> ToolHookDecision {
        self.evaluate(call).decision
    }

    fn inspect_path_arguments(&self, call: &ToolCallContext) -> Vec<PathArgCheck> {
        let mut checks = Vec::new();
        let mut checked_keys: HashSet<String> = HashSet::new();
        let obj = call.arguments.as_object();
        let meta = self.config.tool_metadata.get(&call.tool_name);
        let is_declared = meta.is_some_and(|m| m.declared);

        // 1. 声明式元数据路径参数及命令工具附带的可选 cwd 参数
        if let Some(meta) = meta {
            for spec in &meta.path_args {
                if spec.required {
                    if checked_keys.insert(spec.key.clone()) {
                        checks.push(self.check_single_path_arg(obj, &spec.key, true));
                    }
                } else if has_present_non_null_arg(obj, &spec.key)
                    && checked_keys.insert(spec.key.clone())
                {
                    checks.push(self.check_single_path_arg(obj, &spec.key, false));
                } else if let Some(default_val) = &spec.default_value
                    && checked_keys.insert(spec.key.clone())
                {
                    let outcome = apply_denied_path_patterns(
                        self.path_validator.validate(default_val),
                        &self.config.denied_path_patterns,
                    );
                    checks.push(PathArgCheck {
                        arg_key: spec.key.clone(),
                        raw_value: None,
                        outcome,
                    });
                }
            }
            for cmd_spec in &meta.command_args {
                if let Some(cwd_key) = &cmd_spec.optional_cwd_key {
                    self.inspect_optional_cwd_arg(obj, cwd_key, &mut checked_keys, &mut checks);
                }
            }
        }

        // 2. 显式注册的路径受控工具（旧式规格接口）
        for spec in &self.config.path_tools {
            if spec.tool_name != call.tool_name {
                continue;
            }
            for req_key in &spec.required_path_keys {
                if checked_keys.insert(req_key.clone()) {
                    checks.push(self.check_single_path_arg(obj, req_key, true));
                }
            }
            for opt_key in &spec.optional_path_keys {
                if has_present_non_null_arg(obj, opt_key) && checked_keys.insert(opt_key.clone()) {
                    checks.push(self.check_single_path_arg(obj, opt_key, false));
                }
            }
        }

        // 3. 显式注册命令工具附带的可选 cwd 路径参数
        for spec in &self.config.command_tools {
            if spec.tool_name != call.tool_name {
                continue;
            }
            if let Some(cwd_key) = &spec.optional_cwd_key {
                self.inspect_optional_cwd_arg(obj, cwd_key, &mut checked_keys, &mut checks);
            }
        }

        // 4. 仅当工具未显式声明策略元数据（declared == false）时，回退默认常见路径键检查（fail-closed 兜底）。
        if !is_declared
            && self.config.inspect_default_path_keys
            && let Some(map) = obj
        {
            for &default_key in &DEFAULT_PATH_ARG_KEYS {
                if checked_keys.contains(default_key) {
                    continue;
                }
                if let Some(val) = map.get(default_key)
                    && !val.is_null()
                {
                    checked_keys.insert(default_key.to_owned());
                    checks.push(self.check_single_path_arg(obj, default_key, false));
                }
            }
        }

        checks
    }

    fn inspect_optional_cwd_arg(
        &self,
        obj: Option<&serde_json::Map<String, Value>>,
        cwd_key: &str,
        checked_keys: &mut HashSet<String>,
        checks: &mut Vec<PathArgCheck>,
    ) {
        if has_present_non_null_arg(obj, cwd_key) {
            if checked_keys.insert(cwd_key.to_owned()) {
                checks.push(self.check_single_path_arg(obj, cwd_key, false));
            }
            return;
        }
        if !self.config.denied_path_patterns.is_empty() {
            let root_str = self
                .path_validator
                .workspace_root()
                .to_string_lossy()
                .into_owned();
            if let Some(pattern) = find_denied_path_pattern(
                &self.config.denied_path_patterns,
                true,
                Some(""),
                &root_str,
            ) && checked_keys.insert(cwd_key.to_owned())
            {
                checks.push(PathArgCheck {
                    arg_key: cwd_key.to_owned(),
                    raw_value: None,
                    outcome: PathCheckOutcome::Violation(PathViolation::DeniedByPattern {
                        pattern: pattern.to_owned(),
                        resolved: root_str,
                    }),
                });
            }
        }
    }

    fn check_single_path_arg(
        &self,
        obj: Option<&serde_json::Map<String, Value>>,
        key: &str,
        required: bool,
    ) -> PathArgCheck {
        let Some(map) = obj else {
            return PathArgCheck {
                arg_key: key.to_owned(),
                raw_value: None,
                outcome: PathCheckOutcome::Violation(PathViolation::MissingOrInvalidType {
                    detail: format!("工具入参不是 JSON 对象，缺少路径字段 `{key}`"),
                }),
            };
        };

        let Some(val) = map.get(key) else {
            return PathArgCheck {
                arg_key: key.to_owned(),
                raw_value: None,
                outcome: PathCheckOutcome::Violation(PathViolation::MissingOrInvalidType {
                    detail: if required {
                        format!("缺少必需路径字段 `{key}`")
                    } else {
                        format!("路径字段 `{key}` 缺失")
                    },
                }),
            };
        };

        let Some(raw) = val.as_str() else {
            return PathArgCheck {
                arg_key: key.to_owned(),
                raw_value: None,
                outcome: PathCheckOutcome::Violation(PathViolation::MissingOrInvalidType {
                    detail: format!("路径字段 `{key}` 必须为字符串"),
                }),
            };
        };

        let outcome = apply_denied_path_patterns(
            self.path_validator.validate(raw),
            &self.config.denied_path_patterns,
        );

        PathArgCheck {
            arg_key: key.to_owned(),
            raw_value: Some(raw.to_owned()),
            outcome,
        }
    }

    fn inspect_command_argument(
        &self,
        call: &ToolCallContext,
        deny_reasons: &mut Vec<String>,
        ask_candidates: &mut Vec<(RiskLevel, String)>,
    ) -> Option<CommandAnalysis> {
        let obj = call.arguments.as_object();
        let meta = self.config.tool_metadata.get(&call.tool_name);
        let is_declared = meta.is_some_and(|m| m.declared);
        let mut checked_keys: HashSet<String> = HashSet::new();
        let mut merged: Option<CommandAnalysis> = None;

        // 1. 声明式元数据命令参数
        if let Some(meta) = meta {
            for spec in &meta.command_args {
                if !checked_keys.insert(spec.key.clone()) {
                    continue;
                }
                let maybe_val = obj.and_then(|m| m.get(&spec.key));
                if !spec.required && maybe_val.is_none_or(Value::is_null) {
                    continue;
                }
                if let Some(analysis) = self.analyze_single_command_arg(
                    &spec.key,
                    maybe_val,
                    deny_reasons,
                    ask_candidates,
                ) {
                    merge_command_analysis(&mut merged, analysis);
                }
            }
        }

        // 2. 兼容显式注册的旧式 CommandToolSpec
        for spec in &self.config.command_tools {
            if spec.tool_name != call.tool_name || !checked_keys.insert(spec.command_key.clone()) {
                continue;
            }
            let maybe_val = obj.and_then(|m| m.get(&spec.command_key));
            if let Some(analysis) = self.analyze_single_command_arg(
                &spec.command_key,
                maybe_val,
                deny_reasons,
                ask_candidates,
            ) {
                merge_command_analysis(&mut merged, analysis);
            }
        }

        // 3. 仅当工具未显式声明策略元数据（declared == false）时，继续对未检查的默认命令键执行 fail-closed 兜底。
        if !is_declared
            && self.config.inspect_default_command_keys
            && let Some(map) = obj
        {
            for &key_name in &DEFAULT_COMMAND_ARG_KEYS {
                if checked_keys.contains(key_name) {
                    continue;
                }
                let Some(val) = map.get(key_name).filter(|v| !v.is_null()) else {
                    continue;
                };
                checked_keys.insert(key_name.to_owned());
                if let Some(analysis) = self.analyze_single_command_arg(
                    key_name,
                    Some(val),
                    deny_reasons,
                    ask_candidates,
                ) {
                    merge_command_analysis(&mut merged, analysis);
                }
            }
        }

        merged
    }

    fn analyze_single_command_arg(
        &self,
        key_name: &str,
        maybe_val: Option<&Value>,
        deny_reasons: &mut Vec<String>,
        ask_candidates: &mut Vec<(RiskLevel, String)>,
    ) -> Option<CommandAnalysis> {
        let Some(val) = maybe_val else {
            deny_reasons.push(format!("缺少必需命令参数 `{key_name}`"));
            return None;
        };

        let Some(raw_cmd) = val.as_str() else {
            deny_reasons.push(format!("命令参数 `{key_name}` 必须为字符串"));
            return None;
        };

        if raw_cmd.trim().is_empty() {
            deny_reasons.push(format!("命令参数 `{key_name}` 不能为空"));
            return None;
        }

        if raw_cmd.contains('\0') {
            deny_reasons.push(format!("命令参数 `{key_name}` 包含非法空字符 (\\0)"));
            return None;
        }

        let analysis = self.command_analyzer.analyze(raw_cmd);

        for hit in &analysis.high_risk_matches {
            deny_reasons.push(format!("{}（片段：`{}`）", hit.reason, hit.snippet));
        }

        for issue in &analysis.parse_issues {
            ask_candidates.push((RiskLevel::High, issue.reason().to_owned()));
        }

        if analysis.simple_commands.is_empty() && !analysis.has_high_risk() {
            deny_reasons.push("命令解析后不包含有效可执行语句".to_owned());
        }

        Some(analysis)
    }

    fn evaluate_rules_for_command_call(
        &self,
        call: &ToolCallContext,
        path_checks: &[PathArgCheck],
        observed_boundary: Option<WorkspaceBoundary>,
        analysis: &CommandAnalysis,
        acc: &mut EvalAccumulator,
    ) -> bool {
        if analysis.simple_commands.is_empty() {
            return false;
        }

        let mut all_commands_allowed = true;
        let allow_command_rules_disabled =
            are_allow_command_rules_disabled(self.config.command_syntax, &analysis.raw_command);

        for cmd in &analysis.simple_commands {
            let mut cmd_allowed = false;
            let mut cmd_matched_any = false;

            for rule in &self.config.rules {
                if !rule_matches_non_command(rule, call, path_checks, observed_boundary) {
                    continue;
                }
                if let Some(cmd_pat) = &rule.matcher.command_pattern
                    && !command_pattern_matches(
                        cmd_pat,
                        rule.effect,
                        cmd,
                        allow_command_rules_disabled,
                    )
                {
                    continue;
                }

                cmd_matched_any = true;
                push_unique_id(&mut acc.matched_rule_ids, &rule.id);

                match rule.effect {
                    PolicyEffect::Deny => acc.deny_reasons.push(rule.reason.clone()),
                    PolicyEffect::Ask { risk_level } => {
                        acc.ask_candidates.push((risk_level, rule.reason.clone()));
                    }
                    PolicyEffect::Allow => cmd_allowed = true,
                }
            }

            if !cmd_matched_any {
                // 复合命令中任意一段未命中规则时，该段失败安全回退 Ask，严禁随其他 Allow 段偷渡。
                acc.ask_candidates.push((
                    self.config.default_fallback_risk_level,
                    format!("子命令 `{}` 未命中任何放行策略，需人工确认", cmd.raw),
                ));
            }
            if !cmd_allowed {
                all_commands_allowed = false;
            }
        }

        all_commands_allowed
    }

    fn evaluate_rules_for_non_command_call(
        &self,
        call: &ToolCallContext,
        path_checks: &[PathArgCheck],
        observed_boundary: Option<WorkspaceBoundary>,
        acc: &mut EvalAccumulator,
    ) -> bool {
        let mut any_allow = false;

        for rule in &self.config.rules {
            if rule.matcher.command_pattern.is_some() {
                continue;
            }
            if !rule_matches_non_command(rule, call, path_checks, observed_boundary) {
                continue;
            }

            push_unique_id(&mut acc.matched_rule_ids, &rule.id);
            match rule.effect {
                PolicyEffect::Deny => acc.deny_reasons.push(rule.reason.clone()),
                PolicyEffect::Ask { risk_level } => {
                    acc.ask_candidates.push((risk_level, rule.reason.clone()));
                }
                PolicyEffect::Allow => any_allow = true,
            }
        }

        any_allow
    }
}

impl Hook for ApprovalPolicyEngine {
    fn before_tool<'a>(
        &'a self,
        call: &'a ToolCallContext,
    ) -> BoxFuture<'a, Result<ToolHookDecision, CoreError>> {
        let decision = self.evaluate_decision(call);
        Box::pin(std::future::ready(Ok(decision)))
    }
}

fn has_present_non_null_arg(obj: Option<&serde_json::Map<String, Value>>, key: &str) -> bool {
    obj.and_then(|m| m.get(key)).is_some_and(|v| !v.is_null())
}

fn merge_command_analysis(slot: &mut Option<CommandAnalysis>, next: CommandAnalysis) {
    match slot {
        None => *slot = Some(next),
        Some(existing) => {
            if !existing.raw_command.is_empty() && !next.raw_command.is_empty() {
                existing.raw_command.push('\n');
            }
            existing.raw_command.push_str(&next.raw_command);
            existing.statements.extend(next.statements);
            existing.simple_commands.extend(next.simple_commands);
            existing.high_risk_matches.extend(next.high_risk_matches);
            for issue in next.parse_issues {
                if !existing.parse_issues.contains(&issue) {
                    existing.parse_issues.push(issue);
                }
            }
        }
    }
}

fn summarize_path_checks(
    path_checks: &[PathArgCheck],
    deny_reasons: &mut Vec<String>,
    ask_candidates: &mut Vec<(RiskLevel, String)>,
) -> Option<WorkspaceBoundary> {
    if path_checks.is_empty() {
        return None;
    }

    let mut any_outside = false;
    for check in path_checks {
        if let PathCheckOutcome::Violation(violation) = &check.outcome {
            any_outside = true;
            if violation.is_hard_deny() {
                deny_reasons.push(format!("参数 `{}` {}", check.arg_key, violation.reason()));
            } else {
                // 越界、软链接逃逸、悬空软链接等最低升格为 High 风险审批，击穿工具级 Allow
                ask_candidates.push((
                    RiskLevel::High,
                    format!("参数 `{}` {}", check.arg_key, violation.reason()),
                ));
            }
        }
    }

    if any_outside {
        Some(WorkspaceBoundary::OutsideWorkspace)
    } else {
        Some(WorkspaceBoundary::InsideWorkspace)
    }
}

#[cfg(test)]
#[path = "tests/engine.rs"]
mod tests;
