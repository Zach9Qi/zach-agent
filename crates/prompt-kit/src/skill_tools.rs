//! 内置受控只读技能工具（`load_skill` / `read_skill_resource`）与会话共享 `ActiveSkillsTracker`。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use agent_core::{
    BoxFuture, CancelToken, CoreError, ExtractedPathArg, Tool, ToolCallContext, ToolCapability,
    ToolDefinition, ToolOutput, ToolProgress, ToolResultContent, read_unpoisoned, write_unpoisoned,
};
use serde_json::{Map, Value, json};
use workspace_sandbox::{PathCheckOutcome, WorkspacePathValidator};

use crate::budget::truncate_utf8_to_bytes;
use crate::fs_guard::read_bounded_utf8;
use crate::skills::read_skill_instructions;
use crate::types::{
    MAX_ASSET_FILE_READ_BYTES, PromptDiagnosticKind, SkillInvocationMode, SkillSpec,
};

/// 加载已授权技能 `SKILL.md` 指令正文的内置只读工具名。
pub const TOOL_LOAD_SKILL: &str = "load_skill";
/// 读取已激活技能 `references/` 或 `assets/` 受控文本资源的内置只读工具名。
pub const TOOL_READ_SKILL_RESOURCE: &str = "read_skill_resource";

/// 会话级活跃技能追踪器（按最近使用 LRU 顺序：队头最久未用，队尾最近使用）。
#[derive(Debug, Default)]
pub struct ActiveSkillsTracker {
    lru_ids: RwLock<Vec<String>>,
}

impl ActiveSkillsTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn from_initial(initial_ids: impl IntoIterator<Item = String>) -> Self {
        let tracker = Self::new();
        for id in initial_ids {
            tracker.mark_active(&id);
        }
        tracker
    }

    /// 登记或刷新技能为最近活跃状态（置于 LRU 队尾）。
    pub fn mark_active(&self, skill_id: &str) {
        let trimmed = skill_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut guard = write_unpoisoned(&self.lru_ids);
        guard.retain(|id| id != trimmed);
        guard.push(trimmed.to_owned());
    }

    #[must_use]
    pub fn is_active(&self, skill_id: &str) -> bool {
        read_unpoisoned(&self.lru_ids)
            .iter()
            .any(|id| id == skill_id)
    }

    /// 按从旧到新（最久未用在前、最近使用在后）返回活跃技能 ID 列表。
    #[must_use]
    pub fn active_ids(&self) -> Vec<String> {
        read_unpoisoned(&self.lru_ids).clone()
    }

    /// 按从新到旧（最近使用在前）返回活跃技能 ID 列表。
    #[must_use]
    pub fn active_ids_most_recent_first(&self) -> Vec<String> {
        read_unpoisoned(&self.lru_ids)
            .iter()
            .rev()
            .cloned()
            .collect()
    }

    /// 仅保留仍落在当前授权集合内的活跃技能（用于信任撤销等状态收敛）。
    pub fn retain_authorized(&self, authorized_ids: &HashSet<String>) {
        write_unpoisoned(&self.lru_ids).retain(|id| authorized_ids.contains(id));
    }
}

fn index_skills(skills: Vec<SkillSpec>) -> Arc<BTreeMap<String, SkillSpec>> {
    Arc::new(skills.into_iter().map(|s| (s.id.clone(), s)).collect())
}

fn err_output(message: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(message.into())],
        is_error: true,
        display_text: None,
    }
}

fn parse_args_object<'a>(
    arguments: &'a Value,
    allowed: &[&str],
    tool_name: &str,
) -> Result<&'a Map<String, Value>, String> {
    let obj = arguments
        .as_object()
        .ok_or_else(|| "工具入参必须是 JSON 对象".to_owned())?;
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("`{tool_name}` 不支持未知参数 `{key}`"));
        }
    }
    Ok(obj)
}

fn required_non_empty_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    let raw = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("缺少或非法的字符串参数 `{key}`"))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("参数 `{key}` 不能为空白"));
    }
    Ok(trimmed)
}

fn finish_bounded_text(
    body: String,
    capped: bool,
    notice: &str,
    display_meta: Value,
) -> ToolOutput {
    let text = if capped {
        let cap = MAX_ASSET_FILE_READ_BYTES.saturating_sub(notice.len());
        format!("{}{notice}", truncate_utf8_to_bytes(&body, cap))
    } else {
        body
    };
    ToolOutput {
        content: vec![ToolResultContent::Text(text)],
        is_error: false,
        display_text: serde_json::to_string(&display_meta).ok(),
    }
}

fn run_sync_cancellable(
    cancel: CancelToken,
    work: impl FnOnce() -> ToolOutput + Send + 'static,
) -> BoxFuture<'static, Result<ToolOutput, CoreError>> {
    Box::pin(async move {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let out = work();
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        Ok(out)
    })
}

/// 按索引 ID 加载已授权技能 `SKILL.md` 正文的只读工具（`extract_paths()` 恒为空）。
#[derive(Debug, Clone)]
pub struct LoadSkillTool {
    authorized_skills: Arc<BTreeMap<String, SkillSpec>>,
    tracker: Arc<ActiveSkillsTracker>,
    explicit_skills: Arc<HashSet<String>>,
}

impl LoadSkillTool {
    #[must_use]
    pub fn new(
        authorized_skills: Vec<SkillSpec>,
        tracker: Arc<ActiveSkillsTracker>,
        explicit_skills: impl IntoIterator<Item = String>,
    ) -> Self {
        let explicit = explicit_skills
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        Self {
            authorized_skills: index_skills(authorized_skills),
            tracker,
            explicit_skills: Arc::new(explicit),
        }
    }

    fn execute_sync(&self, arguments: &Value) -> ToolOutput {
        let obj = match parse_args_object(arguments, &["name"], TOOL_LOAD_SKILL) {
            Ok(o) => o,
            Err(msg) => return err_output(msg),
        };
        let skill_name = match required_non_empty_str(obj, "name") {
            Ok(name) => name,
            Err(msg) => return err_output(msg),
        };
        let Some(skill) = self.authorized_skills.get(skill_name) else {
            return err_output(format!(
                "技能 `{skill_name}` 不存在、未获当前工作区/预设授权，或缺少必需工具依赖"
            ));
        };
        if skill.invocation == SkillInvocationMode::ManualOnly
            && !self.explicit_skills.contains(&skill.id)
        {
            return err_output(format!(
                "技能 `{}` (`{}`) 设为仅手动触发（manual_only），须由用户通过 `/skill:{}` 显式点名后才可加载",
                skill.display_name, skill.id, skill.id
            ));
        }
        let (body, capped) = match read_skill_instructions(skill) {
            Ok(res) => res,
            Err(msg) => return err_output(msg),
        };
        self.tracker.mark_active(&skill.id);
        finish_bounded_text(
            body,
            capped,
            "\n\n[truncated: SKILL.md exceeded 256 KiB read limit]",
            json!({
                "skillId": skill.id,
                "displayName": skill.display_name,
                "source": skill.source.scope_label(),
                "sourcePath": skill.source_path,
                "truncated": capped,
            }),
        )
    }
}

impl Tool for LoadSkillTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_LOAD_SKILL.to_owned(),
            description: "Load the full instructions (SKILL.md) of an authorized skill by its ID from the Available Skills index.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": { "name": { "type": "string", "description": "Skill ID from the Available Skills index." } },
                "required": ["name"],
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn capability(&self) -> ToolCapability {
        ToolCapability::ReadOnly
    }

    fn extract_paths(&self, _arguments: &Value) -> Vec<ExtractedPathArg> {
        Vec::new()
    }

    fn execute(
        &self,
        call: ToolCallContext,
        cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let this = self.clone();
        run_sync_cancellable(cancel, move || this.execute_sync(&call.arguments))
    }
}

/// 仅允许读取已激活且当前仍获授权技能目录下 `references/` 或 `assets/` 相对路径 UTF-8 文本的工具。
#[derive(Debug, Clone)]
pub struct ReadSkillResourceTool {
    authorized_skills: Arc<BTreeMap<String, SkillSpec>>,
    tracker: Arc<ActiveSkillsTracker>,
}

impl ReadSkillResourceTool {
    #[must_use]
    pub fn new(authorized_skills: Vec<SkillSpec>, tracker: Arc<ActiveSkillsTracker>) -> Self {
        Self {
            authorized_skills: index_skills(authorized_skills),
            tracker,
        }
    }

    fn execute_sync(&self, arguments: &Value) -> ToolOutput {
        let obj = match parse_args_object(arguments, &["skill", "path"], TOOL_READ_SKILL_RESOURCE) {
            Ok(o) => o,
            Err(msg) => return err_output(msg),
        };
        let skill_id = match required_non_empty_str(obj, "skill") {
            Ok(id) => id,
            Err(msg) => return err_output(msg),
        };
        let Some(raw_path) = obj
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.trim().is_empty())
        else {
            return err_output("参数 `path` 必须是非空相对路径字符串");
        };
        let Some(skill) = self.authorized_skills.get(skill_id) else {
            return err_output(format!(
                "技能 `{skill_id}` 不存在、未获当前工作区/预设授权，或缺少必需工具依赖"
            ));
        };
        if !self.tracker.is_active(&skill.id) {
            return err_output(format!(
                "技能 `{}` 尚未激活，请先调用 `load_skill` 加载后再读取其资源文件",
                skill.id
            ));
        }
        read_validated_skill_resource(skill, raw_path)
    }
}

fn is_explicit_absolute_or_drive_path(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    let b = trimmed.as_bytes();
    trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

fn is_allowed_resource_rel_path(rel: &str) -> bool {
    (rel.starts_with("references/") && rel.len() > "references/".len())
        || (rel.starts_with("assets/") && rel.len() > "assets/".len())
}

fn read_validated_skill_resource(skill: &SkillSpec, raw_path: &str) -> ToolOutput {
    if is_explicit_absolute_or_drive_path(raw_path) {
        return err_output(format!(
            "已拒绝绝对或驱动器路径 `{raw_path}`：仅允许使用 `references/` 或 `assets/` 的相对路径"
        ));
    }
    let validator =
        match WorkspacePathValidator::new(&skill.canonical_dir, std::iter::empty::<PathBuf>()) {
            Ok(v) => v,
            Err(err) => return err_output(format!("校验技能 `{}` 根目录失败：{err}", skill.id)),
        };
    let (resolved_path, relative_path) = match validator.validate(raw_path) {
        PathCheckOutcome::InsideWorkspace {
            resolved_path,
            relative_path,
            exists: true,
        } => (resolved_path, relative_path),
        PathCheckOutcome::InsideWorkspace {
            relative_path,
            exists: false,
            ..
        } => {
            if !is_allowed_resource_rel_path(&relative_path) {
                return err_output(format!(
                    "已拒绝越界技能资源路径 `{raw_path}`：仅允许读取 `references/` 或 `assets/` 子目录下的文件"
                ));
            }
            return err_output(format!(
                "技能 `{}` 的资源文件 `{relative_path}` 不存在",
                skill.id
            ));
        }
        PathCheckOutcome::Violation(v) => {
            return err_output(format!(
                "已拦截非法或越界技能资源路径 `{raw_path}`：{}",
                v.reason()
            ));
        }
    };
    if !is_allowed_resource_rel_path(&relative_path) {
        return err_output(format!(
            "已拒绝越界技能资源路径 `{raw_path}`（解析为 `{relative_path}`）：仅允许读取 `references/` 或 `assets/`"
        ));
    }
    if !fs::metadata(&resolved_path).is_ok_and(|m| m.is_file()) {
        return err_output(format!(
            "技能 `{}` 的资源路径 `{relative_path}` 不是常规文件",
            skill.id
        ));
    }

    let display_rel = format!("{}/{relative_path}", skill.id);
    let mut diags = Vec::new();
    let Some(raw_text) = read_bounded_utf8(&resolved_path, &display_rel, &mut diags) else {
        return err_output(diags.first().map_or_else(
            || "文件不是有效的 UTF-8 文本".to_owned(),
            |d| d.message.clone(),
        ));
    };
    if raw_text.as_bytes().contains(&0) {
        return err_output(format!(
            "技能资源 `{display_rel}` 包含二进制空字节，禁止作为文本读取"
        ));
    }
    let capped = diags
        .iter()
        .any(|d| d.kind == PromptDiagnosticKind::FileReadCapped);
    finish_bounded_text(
        raw_text,
        capped,
        "\n\n[truncated: skill resource exceeded 256 KiB read limit]",
        json!({ "skillId": skill.id, "displayName": skill.display_name, "relativePath": relative_path, "truncated": capped }),
    )
}

impl Tool for ReadSkillResourceTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_READ_SKILL_RESOURCE.to_owned(),
            description: "Read a UTF-8 text resource inside an active skill's `references/` or `assets/` directory (max 256 KiB).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "skill": { "type": "string", "description": "Active skill ID." },
                    "path": { "type": "string", "description": "Relative path under `references/` or `assets/`." }
                },
                "required": ["skill", "path"],
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn capability(&self) -> ToolCapability {
        ToolCapability::ReadOnly
    }

    fn extract_paths(&self, _arguments: &Value) -> Vec<ExtractedPathArg> {
        Vec::new()
    }

    fn execute(
        &self,
        call: ToolCallContext,
        cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let this = self.clone();
        run_sync_cancellable(cancel, move || this.execute_sync(&call.arguments))
    }
}
