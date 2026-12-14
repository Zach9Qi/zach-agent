//! 外部 Skill 目录安全导入器（ADR-0032 第 5 节）。
//!
//! 安全护栏：
//! - 校验源路径为真实非链接目录且根目录包含合法可解析 `SKILL.md`（及可选 `zach.yaml`）；
//! - 递归遍历使用 `workspace_sandbox::is_symlink_or_reparse_link` 拒绝任意符号链接/重解析点与特殊文件；
//! - 强制硬上限（常规文件数 `<= 100`、总字节 `<= 10 MiB`）；
//! - 先拷贝至 `<app_config_dir>/skills/.tmp-import-*` 并二次核验清单，再原子替换落位；
//! - `overwrite == false` 时目标冲突报错；`overwrite == true` 采用「移备份 + 新目录移正 + 清备份（失败回滚）」兼容 Windows，任意失败零残留 `.tmp-*`。

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agent_core::ignore_cleanup_err;
use workspace_sandbox::{is_symlink_or_reparse_link, paths_equivalent, strip_display_path};

use crate::asset_store::validate_asset_slug;
use crate::frontmatter::{clean_optional_text, parse_markdown_frontmatter, parse_yaml_with_budget};
use crate::fs_guard::{
    ensure_safe_asset_dir, probe_regular_non_link, read_bounded_utf8, read_checked_utf8,
};
use crate::skill_manifest::{SkillExtensionsYaml, SkillMdFrontmatter, parse_metadata_extensions};
use crate::types::{
    AssetSource, PromptAssetError, PromptDiagnostic, SkillContextMode, SkillInvocationMode,
    SkillSpec,
};

/// 单次导入允许的最大常规文件数量。
pub const MAX_SKILL_IMPORT_FILES: usize = 100;
/// 单次导入允许的最大总字节数（10 MiB）。
pub const MAX_SKILL_IMPORT_TOTAL_BYTES: u64 = 10 * 1024 * 1024;
const MAX_TEMP_DIR_ATTEMPTS: usize = 64;
static IMPORT_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 外部技能目录导入选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportSkillOptions {
    pub overwrite: bool,
}

/// 外部技能目录导入结果摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedSkillSummary {
    pub skill: SkillSpec,
    pub file_count: usize,
    pub total_bytes: u64,
    pub replaced_existing: bool,
}

struct ParsedSkillBundle {
    id: String,
    fallback_name: String,
    fm: SkillMdFrontmatter,
    ext: SkillExtensionsYaml,
}

struct CollectedTree {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
    total_bytes: u64,
}

struct TempDirGuard(Option<PathBuf>);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(ref dir) = self.0 {
            ignore_cleanup_err(fs::remove_dir_all(dir));
        }
    }
}

/// 校验并安全导入外部技能目录至 `<app_config_dir>/skills/<id>/`。
pub fn import_skill_directory(
    app_config_dir: &Path,
    source_dir: &Path,
    options: ImportSkillOptions,
) -> Result<ImportedSkillSummary, PromptAssetError> {
    let canon_source = validate_source_root(source_dir)?;
    let fallback_dir_name = source_dir
        .file_name()
        .or_else(|| canon_source.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let bundle = validate_manifest_in_dir(&canon_source, fallback_dir_name)?;
    let tree = collect_validated_tree(&canon_source)?;

    let skills_root = ensure_safe_asset_dir(&app_config_dir.join("skills"))?;
    let dest_dir = skills_root.join(&bundle.id);
    check_dest_preconditions(
        &canon_source,
        &skills_root,
        &dest_dir,
        &bundle.id,
        options.overwrite,
    )?;

    let staging_dir = allocate_temp_dir(&skills_root, ".tmp-import", true)?;
    let mut staging_guard = TempDirGuard(Some(staging_dir.clone()));
    copy_validated_tree(&canon_source, &staging_dir, &tree)?;
    let _rechecked = validate_manifest_in_dir(&staging_dir, &bundle.id)?;

    let (replaced_existing, backup_to_clean) =
        place_staging_atomically(&skills_root, &staging_dir, &dest_dir, &bundle.id, options)?;
    staging_guard.0 = None;
    if let Some(backup_dir) = backup_to_clean {
        fs::remove_dir_all(&backup_dir).map_err(|err| {
            PromptAssetError::Io(format!("清理备份目录失败（新技能已落位）：{err}"))
        })?;
    }

    let canon_dest = fs::canonicalize(&dest_dir)
        .map_err(|err| PromptAssetError::Io(format!("规范化已落位技能目录失败：{err}")))?;
    Ok(ImportedSkillSummary {
        skill: build_imported_skill_spec(bundle, strip_display_path(&canon_dest)),
        file_count: tree.files.len(),
        total_bytes: tree.total_bytes,
        replaced_existing,
    })
}

fn validate_source_root(source_dir: &Path) -> Result<PathBuf, PromptAssetError> {
    let disp = strip_display_path(source_dir);
    let meta = match fs::symlink_metadata(source_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(PromptAssetError::NotFound(format!(
                "源技能目录 `{}` 不存在",
                disp.display()
            )));
        }
        Err(err) => {
            return Err(PromptAssetError::Io(format!(
                "读取源目录 `{}` 元数据失败：{err}",
                disp.display()
            )));
        }
    };
    if is_symlink_or_reparse_link(source_dir, &meta) {
        return Err(PromptAssetError::SecurityViolation(format!(
            "源技能目录 `{}` 不能是符号链接或重解析点",
            disp.display()
        )));
    }
    if !meta.is_dir() {
        return Err(PromptAssetError::InvalidInput(format!(
            "源路径 `{}` 必须是目录",
            disp.display()
        )));
    }
    fs::canonicalize(source_dir).map_err(|err| {
        PromptAssetError::Io(format!("规范化源目录 `{}` 失败：{err}", disp.display()))
    })
}

fn validate_manifest_in_dir(
    dir: &Path,
    fallback_dir_name: &str,
) -> Result<ParsedSkillBundle, PromptAssetError> {
    let md_path = dir.join("SKILL.md");
    if !probe_regular_non_link(&md_path, "SKILL.md")? {
        return Err(PromptAssetError::InvalidInput(
            "源技能目录根目录缺少 `SKILL.md`".to_owned(),
        ));
    }
    let mut diags = Vec::new();
    let raw_md = read_bounded_utf8(&md_path, "SKILL.md", &mut diags).ok_or_else(|| {
        PromptAssetError::InvalidInput(diagnostic_msg(&diags, "读取 `SKILL.md` 失败"))
    })?;
    if raw_md.as_bytes().contains(&0) {
        return Err(PromptAssetError::InvalidInput(
            "`SKILL.md` 包含二进制空字节".to_owned(),
        ));
    }
    let parsed = parse_markdown_frontmatter::<SkillMdFrontmatter>(&raw_md).map_err(|err| {
        PromptAssetError::InvalidInput(format!("解析 `SKILL.md` frontmatter 失败：{err}"))
    })?;
    if !parsed.has_frontmatter {
        return Err(PromptAssetError::InvalidInput(
            "`SKILL.md` 缺少 YAML frontmatter 头部".to_owned(),
        ));
    }
    let id = match parsed.frontmatter.name.as_deref() {
        Some(raw_name) => validate_asset_slug(raw_name)?,
        None => validate_asset_slug(fallback_dir_name)?,
    };
    let mut ext_diags = Vec::new();
    let meta_ext = parse_metadata_extensions(
        parsed.frontmatter.metadata.clone(),
        "SKILL.md",
        &mut ext_diags,
    )
    .ok_or_else(|| {
        PromptAssetError::InvalidInput(diagnostic_msg(&ext_diags, "解析 `SKILL.md` metadata 失败"))
    })?;
    let zach_ext = validate_optional_zach_yaml(dir)?;
    let fm_ext = SkillExtensionsYaml {
        disable_model_invocation: parsed.frontmatter.disable_model_invocation,
        ..SkillExtensionsYaml::default()
    };
    Ok(ParsedSkillBundle {
        fallback_name: id.clone(),
        id,
        fm: parsed.frontmatter,
        ext: fm_ext.merge(meta_ext).merge(zach_ext),
    })
}

fn validate_optional_zach_yaml(dir: &Path) -> Result<SkillExtensionsYaml, PromptAssetError> {
    let zach_path = dir.join("zach.yaml");
    if !probe_regular_non_link(&zach_path, "zach.yaml")? {
        return Ok(SkillExtensionsYaml::default());
    }
    let raw = match read_checked_utf8(&zach_path, "zach.yaml") {
        Ok(text) => text,
        Err(err @ PromptAssetError::LimitExceeded(_)) => return Err(err),
        Err(err) => return Err(PromptAssetError::InvalidInput(err.message().to_owned())),
    };
    if raw.trim().is_empty() {
        return Ok(SkillExtensionsYaml::default());
    }
    parse_yaml_with_budget::<Option<SkillExtensionsYaml>>(&raw)
        .map(|opt| opt.unwrap_or_default())
        .map_err(|err| PromptAssetError::InvalidInput(format!("解析 `zach.yaml` 失败：{err}")))
}

fn collect_validated_tree(root: &Path) -> Result<CollectedTree, PromptAssetError> {
    let mut tree = CollectedTree {
        dirs: Vec::new(),
        files: Vec::new(),
        total_bytes: 0,
    };
    let mut stack = vec![PathBuf::new()];
    while let Some(rel_dir) = stack.pop() {
        let abs_dir = if rel_dir.as_os_str().is_empty() {
            root.to_path_buf()
        } else {
            root.join(&rel_dir)
        };
        let mut children = fs::read_dir(&abs_dir)
            .map_err(|err| PromptAssetError::Io(format!("读取源目录内容失败：{err}")))?
            .map(|res| res.map(|e| e.file_name()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| PromptAssetError::Io(format!("读取目录条目失败：{err}")))?;
        children.sort();
        for name in children {
            let rel = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };
            let abs = root.join(&rel);
            let meta = fs::symlink_metadata(&abs).map_err(|err| {
                PromptAssetError::Io(format!("检查 `{}` 元数据失败：{err}", rel.display()))
            })?;
            if is_symlink_or_reparse_link(&abs, &meta) {
                return Err(PromptAssetError::SecurityViolation(format!(
                    "源技能目录内禁止符号链接或重解析点：`{}`",
                    rel.display()
                )));
            }
            if meta.is_dir() {
                tree.dirs.push(rel.clone());
                stack.push(rel);
            } else if meta.is_file() {
                if tree.files.len() >= MAX_SKILL_IMPORT_FILES {
                    return Err(PromptAssetError::LimitExceeded(format!(
                        "技能包文件数超出上限（最多 {MAX_SKILL_IMPORT_FILES} 个）"
                    )));
                }
                let next_total = tree.total_bytes.saturating_add(meta.len());
                if next_total > MAX_SKILL_IMPORT_TOTAL_BYTES {
                    return Err(PromptAssetError::LimitExceeded(format!(
                        "技能包总大小超出上限（最多 {MAX_SKILL_IMPORT_TOTAL_BYTES} 字节）"
                    )));
                }
                tree.total_bytes = next_total;
                tree.files.push(rel);
            } else {
                return Err(PromptAssetError::SecurityViolation(format!(
                    "源技能目录包含不受支持的特殊文件类型：`{}`",
                    rel.display()
                )));
            }
        }
    }
    Ok(tree)
}

fn check_dest_preconditions(
    canon_source: &Path,
    skills_root: &Path,
    dest_dir: &Path,
    skill_id: &str,
    overwrite: bool,
) -> Result<(), PromptAssetError> {
    if paths_equivalent(canon_source, skills_root) {
        return Err(PromptAssetError::InvalidInput(
            "禁止从全局技能根目录自我导入".to_owned(),
        ));
    }
    match fs::symlink_metadata(dest_dir) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(PromptAssetError::Io(format!(
            "检查目标目录 `skills/{skill_id}` 失败：{err}"
        ))),
        Ok(meta) if is_symlink_or_reparse_link(dest_dir, &meta) || !meta.is_dir() => {
            Err(PromptAssetError::SecurityViolation(format!(
                "目标路径 `skills/{skill_id}` 为符号链接或非目录，已拒绝覆盖"
            )))
        }
        Ok(_) => {
            let canon_dest = fs::canonicalize(dest_dir).map_err(|err| {
                PromptAssetError::Io(format!("规范化目标目录 `skills/{skill_id}` 失败：{err}"))
            })?;
            if paths_equivalent(canon_source, &canon_dest)
                || canon_source.starts_with(&canon_dest)
                || canon_dest.starts_with(canon_source)
            {
                return Err(PromptAssetError::InvalidInput(
                    "源目录与目标技能目录重叠，禁止原地自我导入".to_owned(),
                ));
            }
            if !overwrite {
                return Err(PromptAssetError::Conflict(format!(
                    "技能 `{skill_id}` 已存在，如需替换请开启 overwrite"
                )));
            }
            Ok(())
        }
    }
}

fn allocate_temp_dir(
    parent: &Path,
    prefix: &str,
    create_dir: bool,
) -> Result<PathBuf, PromptAssetError> {
    let pid = std::process::id();
    for _ in 0..MAX_TEMP_DIR_ATTEMPTS {
        let seq = IMPORT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!("{prefix}-{pid}-{seq}"));
        if create_dir {
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(candidate),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(PromptAssetError::Io(format!("创建临时目录失败：{err}"))),
            }
        } else if matches!(fs::symlink_metadata(&candidate), Err(e) if e.kind() == ErrorKind::NotFound)
        {
            return Ok(candidate);
        }
    }
    Err(PromptAssetError::Io(
        "分配临时目录槽位重试次数超限".to_owned(),
    ))
}

fn copy_validated_tree(
    canon_source: &Path,
    staging_dir: &Path,
    tree: &CollectedTree,
) -> Result<(), PromptAssetError> {
    for rel_dir in &tree.dirs {
        fs::create_dir_all(staging_dir.join(rel_dir))
            .map_err(|err| PromptAssetError::Io(format!("创建暂存子目录失败：{err}")))?;
    }
    let mut copied_total: u64 = 0;
    let mut buf = [0u8; 8192];
    for rel_file in &tree.files {
        let src_path = canon_source.join(rel_file);
        let meta = fs::symlink_metadata(&src_path).map_err(|err| {
            PromptAssetError::Io(format!("复核源文件 `{}` 失败：{err}", rel_file.display()))
        })?;
        if is_symlink_or_reparse_link(&src_path, &meta) || !meta.is_file() {
            return Err(PromptAssetError::SecurityViolation(format!(
                "源文件 `{}` 在导入期间变更为符号链接或非常规文件",
                rel_file.display()
            )));
        }
        let mut src = File::open(&src_path).map_err(|err| {
            PromptAssetError::Io(format!("打开源文件 `{}` 失败：{err}", rel_file.display()))
        })?;
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(staging_dir.join(rel_file))
            .map_err(|err| {
                PromptAssetError::Io(format!("创建暂存文件 `{}` 失败：{err}", rel_file.display()))
            })?;
        loop {
            let n = src
                .read(&mut buf)
                .map_err(|err| PromptAssetError::Io(format!("读取源文件失败：{err}")))?;
            if n == 0 {
                break;
            }
            copied_total = copied_total.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
            if copied_total > MAX_SKILL_IMPORT_TOTAL_BYTES {
                return Err(PromptAssetError::LimitExceeded(format!(
                    "技能包拷贝字节数超出上限（最多 {MAX_SKILL_IMPORT_TOTAL_BYTES} 字节）"
                )));
            }
            dst.write_all(&buf[..n])
                .map_err(|err| PromptAssetError::Io(format!("写入暂存文件失败：{err}")))?;
        }
        dst.sync_all()
            .map_err(|err| PromptAssetError::Io(format!("刷盘暂存文件失败：{err}")))?;
    }
    Ok(())
}

fn place_staging_atomically(
    skills_root: &Path,
    staging_dir: &Path,
    dest_dir: &Path,
    skill_id: &str,
    options: ImportSkillOptions,
) -> Result<(bool, Option<PathBuf>), PromptAssetError> {
    match fs::symlink_metadata(dest_dir) {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::rename(staging_dir, dest_dir).map_err(|err| {
                PromptAssetError::Io(format!("原子落位技能目录 `skills/{skill_id}` 失败：{err}"))
            })?;
            Ok((false, None))
        }
        Err(err) => Err(PromptAssetError::Io(format!(
            "复核目标目录 `skills/{skill_id}` 失败：{err}"
        ))),
        Ok(meta) if is_symlink_or_reparse_link(dest_dir, &meta) || !meta.is_dir() => {
            Err(PromptAssetError::SecurityViolation(format!(
                "目标路径 `skills/{skill_id}` 为符号链接或非目录，已拒绝替换"
            )))
        }
        Ok(_) if !options.overwrite => Err(PromptAssetError::Conflict(format!(
            "技能 `{skill_id}` 已存在，如需替换请开启 overwrite"
        ))),
        Ok(_) => {
            let backup_dir = allocate_temp_dir(skills_root, ".tmp-backup", false)?;
            fs::rename(dest_dir, &backup_dir).map_err(|err| {
                PromptAssetError::Io(format!("备份既有技能目录 `skills/{skill_id}` 失败：{err}"))
            })?;
            if let Err(err) = fs::rename(staging_dir, dest_dir) {
                ignore_cleanup_err(fs::rename(&backup_dir, dest_dir));
                return Err(PromptAssetError::Io(format!(
                    "替换技能目录 `skills/{skill_id}` 失败（已回滚旧目录）：{err}"
                )));
            }
            Ok((true, Some(backup_dir)))
        }
    }
}

fn build_imported_skill_spec(bundle: ParsedSkillBundle, canonical_dir: PathBuf) -> SkillSpec {
    SkillSpec {
        display_name: bundle
            .ext
            .display_name
            .unwrap_or_else(|| bundle.fallback_name.clone()),
        source_path: format!("skills/{}/SKILL.md", bundle.id),
        id: bundle.id,
        name: bundle.fallback_name,
        description: clean_optional_text(bundle.fm.description).unwrap_or_default(),
        compatibility: clean_optional_text(bundle.fm.compatibility),
        icon: bundle.ext.icon,
        domains: bundle.ext.domains.unwrap_or_default(),
        invocation: bundle.ext.invocation.unwrap_or(SkillInvocationMode::Auto),
        required_tools: bundle.ext.required_tools.unwrap_or_default(),
        restricted_tools: bundle.ext.restricted_tools,
        context_mode: bundle.ext.context_mode.unwrap_or(SkillContextMode::Inline),
        source: AssetSource::UserGlobal,
        readonly: false,
        canonical_dir,
    }
}

fn diagnostic_msg(diags: &[PromptDiagnostic], fallback: &str) -> String {
    diags
        .first()
        .map_or_else(|| fallback.to_owned(), |d| d.message.clone())
}
