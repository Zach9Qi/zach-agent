use std::fs;
use std::path::Path;

use tempfile::TempDir;

use super::{create_dangling_link, create_dir_link, try_create_file_link, write_file};
use crate::{
    AssetSource, ImportSkillOptions, MAX_SKILL_IMPORT_FILES, MAX_SKILL_IMPORT_TOTAL_BYTES,
    PromptAssetError, SkillInvocationMode, discover_global_skills, import_skill_directory,
    read_skill_instructions,
};

fn assert_no_temp_entries_in_skills(cfg: &Path) {
    let skills_dir = cfg.join("skills");
    if !skills_dir.exists() {
        return;
    }
    for entry in fs::read_dir(&skills_dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".tmp"),
            "发现未清理的导入临时目录/文件: skills/{name}"
        );
    }
}

#[test]
fn skill_import_valid_package_copies_binary_and_integrates_with_discovery() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("cfg");
    let src = tmp.path().join("Downloads/downloaded skill v2");

    write_file(
        &src.join("SKILL.md"),
        "---\nname: doc-analyzer\ndescription: Analyze documents\ncompatibility: offline\n---\nANALYZER_BODY_V1",
    );
    write_file(
        &src.join("zach.yaml"),
        "displayName: 文档分析\ninvocation: manual_only\nrestrictedTools:\n  - read\n",
    );
    write_file(&src.join("references/guide.md"), "REFERENCE_GUIDE");
    fs::create_dir_all(src.join("assets")).unwrap();
    fs::write(
        src.join("assets/logo.bin"),
        [0x89, b'P', b'N', b'G', 0x00, 0xFE],
    )
    .unwrap();
    write_file(&src.join("scripts/run.sh"), "#!/bin/sh\necho hi\n");

    let imported = import_skill_directory(&cfg, &src, ImportSkillOptions::default())
        .expect("合法外部 Skill 目录应导入成功");
    assert_eq!(imported.skill.id, "doc-analyzer");
    assert_eq!(imported.skill.display_name, "文档分析");
    assert_eq!(imported.skill.invocation, SkillInvocationMode::ManualOnly);
    assert_eq!(imported.skill.source, AssetSource::UserGlobal);
    assert!(!imported.skill.readonly);
    assert_eq!(imported.file_count, 5);
    assert!(!imported.replaced_existing);
    assert_no_temp_entries_in_skills(&cfg);

    let report = discover_global_skills(Some(&cfg));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.skills.len(), 1);
    assert_eq!(report.skills[0].id, "doc-analyzer");
    let (body, capped) = read_skill_instructions(&report.skills[0]).unwrap();
    assert_eq!(body, "ANALYZER_BODY_V1");
    assert!(!capped);
    assert_eq!(
        fs::read(cfg.join("skills/doc-analyzer/assets/logo.bin")).unwrap(),
        vec![0x89, b'P', b'N', b'G', 0x00, 0xFE]
    );

    // 省略 SKILL.md `name` 时回退源目录名
    let fallback_src = tmp.path().join("fallback-skill");
    write_file(
        &fallback_src.join("SKILL.md"),
        "---\ndescription: Uses dir name\n---\nFALLBACK_BODY",
    );
    let fallback_res =
        import_skill_directory(&cfg, &fallback_src, ImportSkillOptions::default()).unwrap();
    assert_eq!(fallback_res.skill.id, "fallback-skill");
    assert_no_temp_entries_in_skills(&cfg);
}

#[test]
fn skill_import_rejects_missing_or_invalid_skill_md_and_zach_yaml() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("cfg");

    // 1. 源路径不存在 / 为常规文件
    assert!(matches!(
        import_skill_directory(
            &cfg,
            &tmp.path().join("missing"),
            ImportSkillOptions::default()
        ),
        Err(PromptAssetError::NotFound(_))
    ));
    let file_src = tmp.path().join("not-a-dir.txt");
    write_file(&file_src, "hello");
    assert!(matches!(
        import_skill_directory(&cfg, &file_src, ImportSkillOptions::default()),
        Err(PromptAssetError::InvalidInput(_))
    ));

    // 2. 缺少根目录 SKILL.md（即便子目录存在）
    let no_md = tmp.path().join("no-md");
    write_file(&no_md.join("sub/SKILL.md"), "---\nname: sub\n---\nSUB");
    assert!(matches!(
        import_skill_directory(&cfg, &no_md, ImportSkillOptions::default()),
        Err(PromptAssetError::InvalidInput(_))
    ));

    // 3. 无 frontmatter / 损坏 YAML / 非法 slug / 坏 zach.yaml
    for (idx, (md, zach)) in [
        ("plain text without frontmatter", None),
        ("---\nname: [unclosed\n---\nBODY", None),
        ("---\nname: CON\n---\nBODY", None),
        ("---\nname: ../escape\n---\nBODY", None),
        ("---\nname: Invalid Name\n---\nBODY", None),
        (
            "---\nname: ok-skill\nmetadata: not-an-object\n---\nBODY",
            None,
        ),
        (
            "---\nname: bad-zach\n---\nBODY",
            Some("restrictedTools: [unclosed"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = tmp.path().join(format!("bad-{idx}"));
        write_file(&dir.join("SKILL.md"), md);
        if let Some(z) = zach {
            write_file(&dir.join("zach.yaml"), z);
        }
        assert!(
            matches!(
                import_skill_directory(&cfg, &dir, ImportSkillOptions::default()),
                Err(PromptAssetError::InvalidInput(_))
            ),
            "非法技能样例 #{idx} 必须拒绝导入"
        );
    }

    assert!(!cfg.join("skills").exists());
}

#[test]
fn skill_import_blocks_symlinks_reparse_links_and_enforces_hard_limits() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("cfg");
    let outside = tmp.path().join("outside");
    let scratch = tmp.path().join("scratch");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&scratch).unwrap();
    write_file(&outside.join("secret.txt"), "OUTSIDE_SECRET");

    // 1. 源目录自身是符号链接/联接
    let real_src = tmp.path().join("real-src");
    write_file(
        &real_src.join("SKILL.md"),
        "---\nname: link-test\n---\nBODY",
    );
    let linked_src = tmp.path().join("linked-src");
    create_dir_link(&linked_src, &real_src);
    assert!(matches!(
        import_skill_directory(&cfg, &linked_src, ImportSkillOptions::default()),
        Err(PromptAssetError::SecurityViolation(_))
    ));

    // 2. 子目录存在目录联接或悬空联接
    let sub_link_src = tmp.path().join("sub-link-src");
    write_file(
        &sub_link_src.join("SKILL.md"),
        "---\nname: sub-link\n---\nBODY",
    );
    create_dir_link(&sub_link_src.join("references/escape"), &outside);
    assert!(matches!(
        import_skill_directory(&cfg, &sub_link_src, ImportSkillOptions::default()),
        Err(PromptAssetError::SecurityViolation(_))
    ));

    let dangling_src = tmp.path().join("dangling-src");
    write_file(
        &dangling_src.join("SKILL.md"),
        "---\nname: dangling-link\n---\nBODY",
    );
    create_dangling_link(&dangling_src.join(".hidden-dangling"), &scratch);
    assert!(matches!(
        import_skill_directory(&cfg, &dangling_src, ImportSkillOptions::default()),
        Err(PromptAssetError::SecurityViolation(_))
    ));

    // 若当前平台允许文件软链，也验证文件级软链拦截
    let file_link_src = tmp.path().join("file-link-src");
    write_file(
        &file_link_src.join("SKILL.md"),
        "---\nname: file-link\n---\nBODY",
    );
    if try_create_file_link(
        &file_link_src.join("assets/secret-link.txt"),
        &outside.join("secret.txt"),
    ) {
        assert!(matches!(
            import_skill_directory(&cfg, &file_link_src, ImportSkillOptions::default()),
            Err(PromptAssetError::SecurityViolation(_))
        ));
    }

    // 3. 文件数边界：恰好 100 个文件放行，101 个文件拒绝
    let exact_100 = tmp.path().join("exact-100");
    write_file(
        &exact_100.join("SKILL.md"),
        "---\nname: exact-100\n---\nBODY_100",
    );
    for i in 1..MAX_SKILL_IMPORT_FILES {
        write_file(&exact_100.join(format!("assets/f-{i:03}.txt")), "x");
    }
    let ok_100 = import_skill_directory(&cfg, &exact_100, ImportSkillOptions::default()).unwrap();
    assert_eq!(ok_100.file_count, MAX_SKILL_IMPORT_FILES);

    let over_100 = tmp.path().join("over-100");
    write_file(
        &over_100.join("SKILL.md"),
        "---\nname: over-100\n---\nBODY_101",
    );
    for i in 1..=MAX_SKILL_IMPORT_FILES {
        write_file(&over_100.join(format!("assets/f-{i:03}.txt")), "x");
    }
    assert!(matches!(
        import_skill_directory(&cfg, &over_100, ImportSkillOptions::default()),
        Err(PromptAssetError::LimitExceeded(_))
    ));
    assert!(!cfg.join("skills/over-100").exists());

    // 4. 字节上限：超过 10 MiB 拒绝
    let over_bytes = tmp.path().join("over-bytes");
    let skill_md = "---\nname: over-bytes\n---\nBODY";
    write_file(&over_bytes.join("SKILL.md"), skill_md);
    let oversized_len = usize::try_from(MAX_SKILL_IMPORT_TOTAL_BYTES).unwrap() - skill_md.len() + 1;
    fs::create_dir_all(over_bytes.join("assets")).unwrap();
    fs::write(
        over_bytes.join("assets/blob.bin"),
        vec![b'A'; oversized_len],
    )
    .unwrap();
    assert!(matches!(
        import_skill_directory(&cfg, &over_bytes, ImportSkillOptions::default()),
        Err(PromptAssetError::LimitExceeded(_))
    ));
    assert!(!cfg.join("skills/over-bytes").exists());
    assert_no_temp_entries_in_skills(&cfg);
}

#[test]
fn skill_import_conflict_and_atomic_overwrite_leaves_zero_temp_dirs() {
    let tmp = TempDir::new().expect("创建临时目录失败");
    let cfg = tmp.path().join("cfg");
    let src_v1 = tmp.path().join("src-v1");
    let src_v2 = tmp.path().join("src-v2");
    let src_bad = tmp.path().join("src-bad");

    write_file(
        &src_v1.join("SKILL.md"),
        "---\nname: my-skill\ndescription: v1\n---\nBODY_V1",
    );
    write_file(&src_v1.join("references/old-only.md"), "OLD_REF");

    write_file(
        &src_v2.join("SKILL.md"),
        "---\nname: my-skill\ndescription: v2\n---\nBODY_V2",
    );
    write_file(&src_v2.join("references/new-only.md"), "NEW_REF");

    // 首次导入
    let first = import_skill_directory(&cfg, &src_v1, ImportSkillOptions::default()).unwrap();
    assert!(!first.replaced_existing);

    // 自我原地导入必须拒绝
    assert!(matches!(
        import_skill_directory(
            &cfg,
            &cfg.join("skills/my-skill"),
            ImportSkillOptions { overwrite: true }
        ),
        Err(PromptAssetError::InvalidInput(_))
    ));

    // 默认 overwrite == false 冲突报错，保留 v1 不动
    assert!(matches!(
        import_skill_directory(&cfg, &src_v2, ImportSkillOptions { overwrite: false }),
        Err(PromptAssetError::Conflict(_))
    ));
    assert!(cfg.join("skills/my-skill/references/old-only.md").exists());
    assert!(!cfg.join("skills/my-skill/references/new-only.md").exists());
    assert_no_temp_entries_in_skills(&cfg);

    // overwrite == true 但新包校验失败（如超文件数）：不得破坏 v1 且零残留临时目录
    write_file(
        &src_bad.join("SKILL.md"),
        "---\nname: my-skill\ndescription: bad\n---\nBAD",
    );
    for i in 1..=MAX_SKILL_IMPORT_FILES {
        write_file(&src_bad.join(format!("assets/extra-{i:03}.txt")), "x");
    }
    assert!(matches!(
        import_skill_directory(&cfg, &src_bad, ImportSkillOptions { overwrite: true }),
        Err(PromptAssetError::LimitExceeded(_))
    ));
    assert!(cfg.join("skills/my-skill/references/old-only.md").exists());
    assert_no_temp_entries_in_skills(&cfg);

    // overwrite == true 合法包：跨平台原子替换成功，旧文件消失，零 .tmp-* 残留
    let replaced =
        import_skill_directory(&cfg, &src_v2, ImportSkillOptions { overwrite: true }).unwrap();
    assert!(replaced.replaced_existing);
    assert_eq!(replaced.skill.description, "v2");
    assert!(!cfg.join("skills/my-skill/references/old-only.md").exists());
    assert!(cfg.join("skills/my-skill/references/new-only.md").exists());
    let (body, _) = read_skill_instructions(&replaced.skill).unwrap();
    assert_eq!(body, "BODY_V2");
    assert_no_temp_entries_in_skills(&cfg);
}
