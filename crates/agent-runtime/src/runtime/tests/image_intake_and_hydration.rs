use std::fs;
#[cfg(windows)]
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    ContentBlock, Hook, ImageSource, MAX_RAW_IMAGE_INTAKE_BYTES, Message, ModelRequest,
    NewAttachment, Role, Storage, ToolImageRef, ToolResultContent,
};

use super::super::image_hydration::ImageHydrationHook;
use super::super::image_intake::{intake_image_pathbufs, intake_image_paths};
use super::super::image_prepare::ProviderImageBudget;
use super::super::memory_storage::InMemoryStorage;
use super::TempTestDir;

fn valid_1x1_png_bytes() -> Vec<u8> {
    let mut bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, // PNG sig
        0x00, 0x00, 0x00, 0x0D, // IHDR len
        b'I', b'H', b'D', b'R', // IHDR type
        0x00, 0x00, 0x00, 0x02, // width = 2
        0x00, 0x00, 0x00, 0x03, // height = 3
        8, 2, 0, 0, 0, // bit depth, color type, ...
        0, 0, 0, 0, // CRC placeholder (not validated by header inspector)
    ];
    bytes.extend_from_slice(&[0; 16]);
    bytes
}

#[cfg(windows)]
fn create_junction_for_test(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link.to_string_lossy(),
            &target.to_string_lossy(),
        ])
        .status()
        .expect("mklink /J 应可执行");
    assert!(status.success(), "创建测试目录联接失败");
}

#[test]
fn image_intake_rejects_traversal_unc_device_symlinks_protected_and_oversized_files() {
    let dir = TempTestDir::new("img_intake");
    let valid_path = dir.path().join("screen [1] v2.png");
    fs::write(&valid_path, valid_1x1_png_bytes()).expect("写入有效测试 PNG");

    let secret_dir = dir.path().join("secrets");
    fs::create_dir_all(&secret_dir).expect("创建秘密目录");
    let secret_png = secret_dir.join("leak.png");
    fs::write(&secret_png, valid_1x1_png_bytes()).expect("写入受保护 PNG");

    let fake_png = dir.path().join("fake.png");
    fs::write(&fake_png, b"not a real png file").expect("写入伪造 PNG");

    let huge_png = dir.path().join("huge.png");
    let mut huge_bytes = valid_1x1_png_bytes();
    huge_bytes.resize(MAX_RAW_IMAGE_INTAKE_BYTES + 1, 0);
    fs::write(&huge_png, huge_bytes).expect("写入超限 PNG");

    let real_sub = dir.path().join("real_sub");
    fs::create_dir_all(&real_sub).expect("创建子目录");
    fs::write(real_sub.join("linked.png"), valid_1x1_png_bytes()).expect("写入目标 PNG");
    let linked_sub = dir.path().join("link_sub");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real_sub, &linked_sub).expect("Unix 创建目录软链");
    #[cfg(windows)]
    create_junction_for_test(&linked_sub, &real_sub);
    let via_symlink_dir = linked_sub.join("linked.png");

    let protected = vec!["**/secrets/**".to_owned()];

    // 1. 合法本地图片正常读取并清洗文件名、计算尺寸
    let ok = intake_image_pathbufs(std::slice::from_ref(&valid_path), &protected, 10);
    assert_eq!(ok.rejected_count, 0, "{ok:?}");
    assert_eq!(ok.files.len(), 1);
    assert_eq!(ok.files[0].filename, "screen 1 v2.png");
    assert_eq!(ok.files[0].media_type, "image/png");
    assert_eq!((ok.files[0].width, ok.files[0].height), (2, 3));

    // 2. max_count 截断计入 rejected_count
    let second_path = dir.path().join("b.png");
    fs::write(&second_path, valid_1x1_png_bytes()).expect("写入第 2 张 PNG");
    let capped = intake_image_pathbufs(&[valid_path.clone(), second_path], &protected, 1);
    assert_eq!(capped.files.len(), 1);
    assert_eq!(capped.rejected_count, 1);

    // 3. 相对路径、..、CurDir (.)、前导尾随空白、控制字符、UNC、设备命名空间、符号链接/重解析点、protected_paths、魔数、超 20 MiB 一律拒绝
    let valid_dot = format!("{}/./{}", dir.path().display(), "screen [1] v2.png");
    let symlink_dot_slash = format!("{}/./linked.png", linked_sub.display());
    let symlink_dot_backslash = format!("{}\\.\\linked.png", linked_sub.display());
    let padded_valid = format!(" {} ", valid_path.display());
    let bad_inputs = [
        "relative/pic.png".to_owned(),
        format!("{}/../link_sub/linked.png", real_sub.display()),
        valid_dot,
        symlink_dot_slash,
        symlink_dot_backslash,
        padded_valid,
        "/tmp/bad\0null.png".to_owned(),
        "/tmp/bad\nline.png".to_owned(),
        r"\\server\share\pic.png".to_owned(),
        "//server/share/pic.png".to_owned(),
        r"\\?\UNC\server\share\pic.png".to_owned(),
        r"\\.\PhysicalDrive0".to_owned(),
        r"\??\C:\Windows\pic.png".to_owned(),
        via_symlink_dir.to_string_lossy().into_owned(),
        secret_png.to_string_lossy().into_owned(),
        fake_png.to_string_lossy().into_owned(),
        huge_png.to_string_lossy().into_owned(),
    ];
    let bad = intake_image_paths(&bad_inputs, &protected, 10);
    assert!(bad.files.is_empty(), "非法路径/魔数/越限不得放行: {bad:?}");
    assert_eq!(bad.rejected_count as usize, bad_inputs.len());
    assert_eq!(bad.errors.len(), bad_inputs.len());
    // 错误文本绝不泄露 base64Data 或全盘父目录
    for err in &bad.errors {
        assert!(!err.contains("iVBOR"), "{err}");
    }

    // 4. `//?/` 逐字长路径前缀下仍受符号链接、`.` 分量与受保护路径同等约束（Windows）
    #[cfg(windows)]
    {
        let verbatim_forward_ok =
            format!("//?/{}", valid_path.to_string_lossy().replace('\\', "/"));
        let res_ok = intake_image_paths(&[verbatim_forward_ok], &protected, 10);
        assert_eq!(
            res_ok.files.len(),
            1,
            "//?/ 合法盘符路径应一致放行：{res_ok:?}"
        );

        let verbatim_forward_link = format!(
            "//?/{}",
            via_symlink_dir.to_string_lossy().replace('\\', "/")
        );
        let res_bad = intake_image_paths(&[verbatim_forward_link], &protected, 10);
        assert!(
            res_bad.files.is_empty(),
            "//?/ 经目录联接必须拒绝：{res_bad:?}"
        );
    }
}

async fn seed_hydration_session() -> (Arc<InMemoryStorage>, String) {
    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(agent_core::SessionRecord {
            id: "s-hyd".into(),
            title: "hyd".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let (_stored, records) = storage
        .persist_user_message_with_attachments(
            "s-hyd",
            vec![NewAttachment {
                filename: "a.png".into(),
                media_type: "image/png".into(),
                bytes: valid_1x1_png_bytes(),
            }],
            100,
            Box::new(|recs| Message {
                role: Role::User,
                content: vec![ContentBlock::ImageRef {
                    attachment_id: recs[0].id.clone(),
                    seq_no: recs[0].seq_no.unwrap(),
                    filename: recs[0].filename.clone(),
                    media_type: recs[0].media_type.clone(),
                    byte_size: recs[0].byte_size,
                    width: recs[0].width,
                    height: recs[0].height,
                    reattached: false,
                }],
            }),
        )
        .await
        .unwrap();
    (storage, records[0].id.clone())
}

fn single_user_request(blocks: Vec<ContentBlock>) -> ModelRequest {
    ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: None,
        messages: vec![Message {
            role: Role::User,
            content: blocks,
        }],
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    }
}

#[tokio::test]
async fn image_hydration_hook_handles_active_reattached_and_missing() {
    let (storage, att_id) = seed_hydration_session().await;
    let vision_hook = ImageHydrationHook::new(
        "s-hyd".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(true),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
    );
    let mut req = single_user_request(vec![
        ContentBlock::ImageRef {
            attachment_id: att_id.clone(),
            seq_no: 1,
            filename: "a.png".into(),
            media_type: "image/png".into(),
            byte_size: 67,
            width: 1,
            height: 1,
            reattached: false,
        },
        ContentBlock::ImageRef {
            attachment_id: att_id,
            seq_no: 1,
            filename: "a.png".into(),
            media_type: "image/png".into(),
            byte_size: 67,
            width: 1,
            height: 1,
            reattached: true,
        },
        ContentBlock::ImageRef {
            attachment_id: "missing-att".into(),
            seq_no: 9,
            filename: "gone.png".into(),
            media_type: "image/png".into(),
            byte_size: 12,
            width: 1,
            height: 1,
            reattached: false,
        },
        ContentBlock::Text {
            text: "请分析".into(),
        },
    ]);
    vision_hook.before_model(0, &mut req).await.unwrap();
    assert_eq!(req.messages[0].content.len(), 6);
    assert_eq!(
        req.messages[0].content[0],
        ContentBlock::Text {
            text: "[Image #1 | filename: a.png]".into()
        }
    );
    assert!(matches!(
        &req.messages[0].content[1],
        ContentBlock::Image {
            source: ImageSource::Base64 { media_type, data }
        } if media_type == "image/png" && !data.is_empty()
    ));
    assert_eq!(
        req.messages[0].content[2],
        ContentBlock::Text {
            text: "[Re-attached Image #1 | filename: a.png]".into()
        }
    );
    assert!(matches!(
        req.messages[0].content[3],
        ContentBlock::Image { .. }
    ));
    assert_eq!(
        req.messages[0].content[4],
        ContentBlock::Text {
            text: "[Image #9 | filename: gone.png | local image cleaned up or missing]".into()
        }
    );
    assert_eq!(
        req.messages[0].content[5],
        ContentBlock::Text {
            text: "请分析".into()
        }
    );
}

#[tokio::test]
async fn image_hydration_hook_handles_non_vision_downgrade_and_expired_cleanup() {
    let (storage, att_id) = seed_hydration_session().await;
    let non_vision_hook = ImageHydrationHook::new(
        "s-hyd".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(false),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
    );
    let mut downgraded = single_user_request(vec![
        ContentBlock::ImageRef {
            attachment_id: att_id.clone(),
            seq_no: 1,
            filename: "a.png".into(),
            media_type: "image/png".into(),
            byte_size: 67,
            width: 1,
            height: 1,
            reattached: false,
        },
        ContentBlock::Text {
            text: "文字总结".into(),
        },
    ]);
    non_vision_hook
        .before_model(0, &mut downgraded)
        .await
        .unwrap();
    assert_eq!(
        downgraded.messages[0].content[0],
        ContentBlock::Text {
            text: "[Image #1 | filename: a.png | omitted: active model does not support vision]"
                .into()
        }
    );

    let report = storage.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!(report.deleted_attachments, 1);

    let vision_hook = ImageHydrationHook::new(
        "s-hyd".into(),
        storage as Arc<dyn Storage>,
        Some(true),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
    );
    let mut expired_req = single_user_request(vec![ContentBlock::ImageRef {
        attachment_id: att_id,
        seq_no: 1,
        filename: "a.png".into(),
        media_type: "image/png".into(),
        byte_size: 67,
        width: 1,
        height: 1,
        reattached: false,
    }]);
    vision_hook.before_model(0, &mut expired_req).await.unwrap();
    assert_eq!(
        expired_req.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image #1 | filename: a.png | local image cleaned up or missing]".into()
        }]
    );
}

async fn seed_compacted_reattach_session(
    storage: &Arc<InMemoryStorage>,
    sid: &str,
) -> (String, u64, u32, u32) {
    use agent_core::{
        ApprovalMode, CompactionDetails, CompactionRecord, CompactionTriggerKind, SessionRecord,
    };

    storage
        .create_session(SessionRecord {
            id: sid.into(),
            title: sid.into(),
            model: None,
            workspace_root: None,
            approval_mode: ApprovalMode::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("创建测试会话失败");

    let (_, recs) = storage
        .persist_user_message_with_attachments(
            sid,
            vec![NewAttachment {
                filename: "a.png".into(),
                media_type: "image/png".into(),
                bytes: valid_1x1_png_bytes(),
            }],
            10,
            Box::new(|recs| Message {
                role: Role::User,
                content: vec![ContentBlock::ImageRef {
                    attachment_id: recs[0].id.clone(),
                    seq_no: recs[0].seq_no.expect("seq_no"),
                    filename: recs[0].filename.clone(),
                    media_type: recs[0].media_type.clone(),
                    byte_size: recs[0].byte_size,
                    width: recs[0].width,
                    height: recs[0].height,
                    reattached: false,
                }],
            }),
        )
        .await
        .expect("写入用户图失败");
    storage
        .append_compaction(&CompactionRecord {
            id: format!("cmp-{sid}"),
            session_id: sid.into(),
            anchor_turn_seq: 0,
            source_max_seq: 0,
            first_kept_seq: 1,
            summary_text: "摘要".into(),
            details: CompactionDetails {
                trigger_kind: CompactionTriggerKind::Manual,
                model: None,
                tokens_before: 100,
                tokens_after: 50,
                usage: None,
                cost_micro_usd: None,
                read_files: Vec::new(),
                modified_files: Vec::new(),
                focus_prompt: None,
            },
            created_at_ms: 20,
        })
        .await
        .expect("写入压缩检查点失败");
    (
        recs[0].id.clone(),
        recs[0].byte_size,
        recs[0].width,
        recs[0].height,
    )
}

#[tokio::test]
async fn resolve_reattached_under_non_vision_rejects_active_and_allows_missing() {
    use super::super::turn_runner::prep::resolve_reattached_attachments;

    let storage = Arc::new(InMemoryStorage::new());
    let (att_id, byte_size, width, height) =
        seed_compacted_reattach_session(&storage, "s-re").await;

    // 1. 活跃附件：supports_vision == Some(false) 必须拒绝
    let active_err = resolve_reattached_attachments(
        storage.as_ref(),
        "s-re",
        std::slice::from_ref(&att_id),
        0,
        Some(false),
        "text-only",
    )
    .await
    .expect_err("活跃附件在非视觉模型下回注应被拒绝");
    assert_eq!(active_err.code, crate::dto::IpcErrorCode::InvalidInput);

    // 2. 物理文件丢失但 session_attachments 行仍在（AttachmentContent::Missing）：放行并由水化钩子降级
    storage.clear_attachment_blobs_for_test();
    let missing_reattached = resolve_reattached_attachments(
        storage.as_ref(),
        "s-re",
        std::slice::from_ref(&att_id),
        0,
        Some(false),
        "text-only",
    )
    .await
    .expect("Missing 状态的历史引用应允许非视觉模型回注并降级");
    assert_eq!(missing_reattached.len(), 1);

    let reattached_block = || ContentBlock::ImageRef {
        attachment_id: att_id.clone(),
        seq_no: 1,
        filename: "a.png".into(),
        media_type: "image/png".into(),
        byte_size,
        width,
        height,
        reattached: true,
    };
    let hook = ImageHydrationHook::new(
        "s-re".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(false),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
    );
    let mut degraded_req = single_user_request(vec![reattached_block()]);
    hook.before_model(0, &mut degraded_req)
        .await
        .expect("非视觉水化钩子应对缺失图片完成降级");
    assert_eq!(
        degraded_req.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image #1 | filename: a.png | omitted: active model does not support vision]"
                .into()
        }]
    );

    let vision_hook = ImageHydrationHook::new(
        "s-re".into(),
        storage,
        Some(true),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
    );
    let mut missing_req = single_user_request(vec![reattached_block()]);
    vision_hook
        .before_model(0, &mut missing_req)
        .await
        .expect("视觉水化钩子应对 Missing 图片降级为缺失文本");
    assert_eq!(
        missing_req.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image #1 | filename: a.png | local image cleaned up or missing]".into()
        }]
    );
}

#[tokio::test]
async fn resolve_reattached_under_non_vision_allows_lru_evicted_attachment() {
    use super::super::turn_runner::prep::resolve_reattached_attachments;

    let storage = Arc::new(InMemoryStorage::new());
    let (att_id, ..) = seed_compacted_reattach_session(&storage, "s-lru").await;

    storage
        .cleanup_attachments(0, &[])
        .await
        .expect("LRU 清理失败");
    let evicted = resolve_reattached_attachments(
        storage.as_ref(),
        "s-lru",
        std::slice::from_ref(&att_id),
        0,
        Some(false),
        "text-only",
    )
    .await
    .expect("LRU 淘汰后的引用 ID 在非视觉模型下应正常放行");
    assert!(evicted.is_empty());
}

#[tokio::test]
async fn image_hydration_hook_handles_tool_image_refs_security_and_non_vision_downgrade() {
    let dir = TempTestDir::new("tool_hyd");
    let valid_png = dir.path().join("screen.png");
    fs::write(&valid_png, valid_1x1_png_bytes()).expect("写入合法工作区 PNG");

    let spoofed_png = dir.path().join("spoofed.png");
    fs::write(&spoofed_png, b"not-a-png").expect("写入伪造 PNG");

    let secret_dir = dir.path().join("secrets");
    fs::create_dir_all(&secret_dir).expect("创建秘密目录");
    let secret_png = secret_dir.join("leak.png");
    fs::write(&secret_png, valid_1x1_png_bytes()).expect("写入受保护 PNG");

    let oversized_png = dir.path().join("oversized.png");
    let mut oversized_bytes = valid_1x1_png_bytes();
    oversized_bytes.resize(agent_core::MAX_IMAGE_FILE_BYTES + 1, 0);
    fs::write(&oversized_png, oversized_bytes).expect("写入超限 PNG");

    let real_sub = dir.path().join("real_sub");
    fs::create_dir_all(&real_sub).expect("创建子目录");
    fs::write(real_sub.join("linked.png"), valid_1x1_png_bytes()).expect("写入目标 PNG");
    let linked_sub = dir.path().join("link_sub");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real_sub, &linked_sub).expect("Unix 创建目录软链");
    #[cfg(windows)]
    create_junction_for_test(&linked_sub, &real_sub);
    let via_symlink = linked_sub.join("linked.png");

    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(agent_core::SessionRecord {
            id: "s-tool-hyd".into(),
            title: "tool-hyd".into(),
            model: None,
            workspace_root: Some(dir.path().to_string_lossy().into_owned()),
            approval_mode: Default::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let tool_att = storage
        .persist_tool_attachment(
            "s-tool-hyd",
            1,
            NewAttachment {
                filename: "shot.png".into(),
                media_type: "image/png".into(),
                bytes: valid_1x1_png_bytes(),
            },
            10,
        )
        .await
        .unwrap();

    // 使用 workspace 相对保护规则 `secrets/**`，验证 `inside_workspace = true` 相对路径校验生效
    let hook = ImageHydrationHook::new(
        "s-tool-hyd".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(true),
        Some(dir.path().to_path_buf()),
        vec!["secrets/**".to_owned()],
        ProviderImageBudget::default(),
    );

    let missing_png = dir.path().join("missing.png");
    let make_local = |p: &std::path::Path, display: &str| {
        ToolResultContent::ImageRef(ToolImageRef::LocalFile {
            path: p.to_string_lossy().into_owned(),
            display_path: display.to_owned(),
            media_type: "image/png".into(),
            width: 2,
            height: 3,
            byte_size: 45,
        })
    };
    let make_att = |id: &str| {
        ToolResultContent::ImageRef(ToolImageRef::Attachment {
            attachment_id: id.to_owned(),
            media_type: "image/png".into(),
            width: 2,
            height: 3,
            byte_size: 45,
            source_label: Some("browser:shot".into()),
        })
    };

    let mut req = ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: None,
        messages: vec![Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".into(),
                content: vec![
                    make_local(&valid_png, "screen.png"),
                    make_local(&missing_png, "missing.png"),
                    make_local(&spoofed_png, "spoofed.png"),
                    make_local(&secret_png, "secrets/leak.png"),
                    make_local(&oversized_png, "oversized.png"),
                    make_local(&via_symlink, "link_sub/linked.png"),
                    make_att(&tool_att.id),
                    make_att("gone-tool-att"),
                ],
                is_error: false,
            }],
        }],
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };

    hook.before_model(0, &mut req).await.unwrap();
    let ContentBlock::ToolResult { content, .. } = &req.messages[0].content[0] else {
        panic!("expected tool_result");
    };
    assert_eq!(content.len(), 8);
    assert!(matches!(
        &content[0],
        ToolResultContent::Image(ImageSource::Base64 { media_type, data })
            if media_type == "image/png" && !data.is_empty()
    ));
    for (idx, expected_label) in [
        (1usize, "missing.png"),
        (2, "spoofed.png"),
        (3, "secrets/leak.png"),
        (4, "oversized.png"),
        (5, "link_sub/linked.png"),
    ] {
        assert!(
            matches!(&content[idx], ToolResultContent::Text(txt) if txt.contains(expected_label) && txt.contains("local image cleaned up or missing")),
            "item {idx} 应降级为缺失/拒绝文本，实际: {:?}",
            content[idx]
        );
    }
    assert!(matches!(
        &content[6],
        ToolResultContent::Image(ImageSource::Base64 { media_type, data })
            if media_type == "image/png" && !data.is_empty()
    ));
    assert_eq!(
        content[7],
        ToolResultContent::Text("[image browser:shot | local image cleaned up or missing]".into())
    );

    // 切换纯文本模型：用户图 + 工具图 + 已有裸 Base64 图片全部确定性降级
    let non_vision = ImageHydrationHook::new(
        "s-tool-hyd".into(),
        storage as Arc<dyn Storage>,
        Some(false),
        Some(dir.path().to_path_buf()),
        vec!["secrets/**".to_owned()],
        ProviderImageBudget::default(),
    );
    let mut nv_req = ModelRequest {
        model: "deepseek-chat".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Image {
                    source: ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "AAAA".into(),
                    },
                }],
            },
            Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "tu_2".into(),
                    content: vec![
                        make_local(&valid_png, "screen.png"),
                        make_att(&tool_att.id),
                        ToolResultContent::Image(ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "AAAA".into(),
                        }),
                    ],
                    is_error: false,
                }],
            },
        ],
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };
    non_vision.before_model(0, &mut nv_req).await.unwrap();
    assert_eq!(
        nv_req.messages[0].content,
        vec![ContentBlock::Text {
            text: "[image | omitted: active model does not support vision]".into()
        }]
    );
    assert_eq!(
        nv_req.messages[1].content,
        vec![ContentBlock::ToolResult {
            tool_use_id: "tu_2".into(),
            content: vec![
                ToolResultContent::Text(
                    "[image screen.png | omitted: active model does not support vision]".into()
                ),
                ToolResultContent::Text(
                    "[image browser:shot | omitted: active model does not support vision]".into()
                ),
                ToolResultContent::Text(
                    "[image | omitted: active model does not support vision]".into()
                ),
            ],
            is_error: false,
        }]
    );
}

#[tokio::test]
async fn local_file_hydration_rechecks_relative_display_path_after_workspace_switch() {
    let dir = TempTestDir::new("tool_hyd_ws_switch");
    let secret_dir = dir.path().join("secrets");
    fs::create_dir_all(&secret_dir).expect("创建秘密目录");
    let secret_png = secret_dir.join("leak.png");
    fs::write(&secret_png, valid_1x1_png_bytes()).expect("写入受保护 PNG");
    let plain_png = dir.path().join("screen.png");
    fs::write(&plain_png, valid_1x1_png_bytes()).expect("写入普通 PNG");
    let other_ws = TempTestDir::new("tool_hyd_other_ws");

    // (真实路径, 读图时记录的 display_path)
    let mut blocked: Vec<(std::path::PathBuf, String)> =
        vec![(secret_png.clone(), "secrets/leak.png".into())];
    #[cfg(windows)]
    blocked.push((secret_png.clone(), "secrets\\leak.png".into()));
    #[cfg(not(windows))]
    {
        // Unix 上 `:` 是合法文件名字符，含冒号的受保护相对路径同样必须复核
        let colon_png = secret_dir.join("token:1.png");
        fs::write(&colon_png, valid_1x1_png_bytes()).expect("写入含冒号 PNG");
        blocked.push((colon_png, "secrets/token:1.png".into()));
    }
    let mut allowed: Vec<(std::path::PathBuf, String)> = vec![
        (plain_png.clone(), "screen.png".into()),
        // 绝对展示路径不按工作区内相对语义解释，即使含 secrets 段也不误伤
        (plain_png.clone(), plain_png.to_string_lossy().into_owned()),
    ];
    #[cfg(windows)]
    allowed.push((plain_png.clone(), "C:/secrets/ok.png".into()));
    #[cfg(not(windows))]
    allowed.push((plain_png.clone(), "/outside/secrets/ok.png".into()));

    let make_local = |p: &std::path::Path, display: &str| {
        ToolResultContent::ImageRef(ToolImageRef::LocalFile {
            path: p.to_string_lossy().into_owned(),
            display_path: display.to_owned(),
            media_type: "image/png".into(),
            width: 1,
            height: 1,
            byte_size: 67,
        })
    };
    // 会话工作区已切走（另一个目录或未设置）时，规范路径无法回推相对路径，
    // 必须仍按读图时刻记录的相对 display_path 复核相对规则。
    for workspace_root in [Some(other_ws.path().to_path_buf()), None] {
        let hook = ImageHydrationHook::new(
            "s-ws-switch".into(),
            Arc::new(InMemoryStorage::new()) as Arc<dyn Storage>,
            Some(true),
            workspace_root.clone(),
            vec!["secrets/**".to_owned(), "*/secrets/**".to_owned()],
            ProviderImageBudget::default(),
        );
        let content = blocked
            .iter()
            .chain(allowed.iter())
            .map(|(p, display)| make_local(p, display))
            .collect();
        let mut req = ModelRequest {
            model: "claude-sonnet-4-5".into(),
            system: None,
            messages: vec![Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "tu_ws".into(),
                    content,
                    is_error: false,
                }],
            }],
            tools: Vec::new(),
            max_tokens: None,
            temperature: None,
            stop_sequences: Vec::new(),
            reasoning: None,
        };
        hook.before_model(0, &mut req).await.unwrap();
        let ContentBlock::ToolResult { content, .. } = &req.messages[0].content[0] else {
            panic!("expected tool_result");
        };
        let (blocked_out, allowed_out) = content.split_at(blocked.len());
        for (item, (_, display)) in blocked_out.iter().zip(&blocked) {
            assert!(
                matches!(item, ToolResultContent::Text(txt)
                    if txt.contains("local image cleaned up or missing")),
                "workspace_root={workspace_root:?} 时受保护图 {display} 应降级，实际: {item:?}"
            );
        }
        for (item, (_, display)) in allowed_out.iter().zip(&allowed) {
            assert!(
                matches!(item, ToolResultContent::Image(ImageSource::Base64 { .. })),
                "workspace_root={workspace_root:?} 时普通图 {display} 应正常水化，实际: {item:?}"
            );
        }
    }
}
