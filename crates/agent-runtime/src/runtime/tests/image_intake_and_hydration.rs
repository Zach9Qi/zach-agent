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

    let secret_link_sub = dir.path().join("secret_link_sub");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret_dir, &secret_link_sub)
        .expect("Unix 创建指向 secrets 的目录软链");
    #[cfg(windows)]
    create_junction_for_test(&secret_link_sub, &secret_dir);
    let via_secret_symlink_dir = secret_link_sub.join("leak.png");

    // 叶子目录联接伪装成 `.png`（与 Unix/有权限 Windows 叶子文件软链）均必须被 leaf symlink/reparse_metadata 拦截
    let leaf_reparse_png = dir.path().join("leaf_reparse.png");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&valid_path, &leaf_reparse_png).expect("Unix 创建叶子文件软链");
    #[cfg(windows)]
    create_junction_for_test(&leaf_reparse_png, &real_sub);

    let protected = vec!["**/secrets/**".to_owned()];

    // 1. 合法本地图片（含经过普通中间目录联接/软链展开的路径）正常读取并清洗文件名、计算尺寸
    let ok = intake_image_pathbufs(
        &[valid_path.clone(), via_symlink_dir.clone()],
        &protected,
        10,
    );
    assert_eq!(ok.rejected_count, 0, "{ok:?}");
    assert_eq!(ok.files.len(), 2);
    assert_eq!(ok.files[0].filename, "screen 1 v2.png");
    assert_eq!(ok.files[0].media_type, "image/png");
    assert_eq!((ok.files[0].width, ok.files[0].height), (2, 3));
    assert_eq!(ok.files[1].filename, "linked.png");

    // 2. max_count 截断计入 rejected_count
    let second_path = dir.path().join("b.png");
    fs::write(&second_path, valid_1x1_png_bytes()).expect("写入第 2 张 PNG");
    let capped = intake_image_pathbufs(&[valid_path.clone(), second_path], &protected, 1);
    assert_eq!(capped.files.len(), 1);
    assert_eq!(capped.rejected_count, 1);

    // 3. 相对路径、..、CurDir (.)、前导尾随空白、控制字符、UNC、设备命名空间、叶子符号链接/重解析点、规范化命中 protected_paths、魔数、超 20 MiB 一律拒绝
    let valid_dot = format!("{}/./{}", dir.path().display(), "screen [1] v2.png");
    let symlink_dot_slash = format!("{}/./linked.png", linked_sub.display());
    let symlink_dot_backslash = format!("{}\\.\\linked.png", linked_sub.display());
    let padded_valid = format!(" {} ", valid_path.display());
    let mut bad_inputs = vec![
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
        via_secret_symlink_dir.to_string_lossy().into_owned(),
        leaf_reparse_png.to_string_lossy().into_owned(),
        secret_png.to_string_lossy().into_owned(),
        fake_png.to_string_lossy().into_owned(),
        huge_png.to_string_lossy().into_owned(),
    ];
    #[cfg(windows)]
    {
        let leaf_file_symlink = dir.path().join("leaf_file_sym.png");
        match std::os::windows::fs::symlink_file(&valid_path, &leaf_file_symlink) {
            Ok(()) => bad_inputs.push(leaf_file_symlink.to_string_lossy().into_owned()),
            Err(err) if err.raw_os_error() == Some(1314) => {} // 无开发者模式权限时跳过真实文件软链创建
            Err(err) => panic!("创建 Windows 测试文件软链意外失败: {err}"),
        }
    }
    let bad = intake_image_paths(&bad_inputs, &protected, 10);
    assert!(bad.files.is_empty(), "非法路径/魔数/越限不得放行: {bad:?}");
    assert_eq!(bad.rejected_count as usize, bad_inputs.len());
    assert_eq!(bad.errors.len(), bad_inputs.len());
    // 错误文本绝不泄露 base64Data 或全盘父目录
    for err in &bad.errors {
        assert!(!err.contains("iVBOR"), "{err}");
    }

    // 4. `//?/` 逐字长路径前缀下仍受受保护目录、叶子重解析点与正常中间目录联接一致处理（Windows）
    #[cfg(windows)]
    {
        let verbatim_forward_ok =
            format!("//?/{}", valid_path.to_string_lossy().replace('\\', "/"));
        let verbatim_via_link = format!(
            "//?/{}",
            via_symlink_dir.to_string_lossy().replace('\\', "/")
        );
        let res_ok = intake_image_paths(&[verbatim_forward_ok, verbatim_via_link], &protected, 10);
        assert_eq!(
            res_ok.files.len(),
            2,
            "//?/ 合法盘符路径及普通中间目录联接应一致放行：{res_ok:?}"
        );

        let verbatim_secret_link = format!(
            "//?/{}",
            via_secret_symlink_dir.to_string_lossy().replace('\\', "/")
        );
        let verbatim_leaf_reparse = format!(
            "//?/{}",
            leaf_reparse_png.to_string_lossy().replace('\\', "/")
        );
        let res_bad = intake_image_paths(
            &[verbatim_secret_link, verbatim_leaf_reparse],
            &protected,
            10,
        );
        assert!(
            res_bad.files.is_empty(),
            "//?/ 指向受保护目录的联接与叶子重解析点必须拒绝：{res_bad:?}"
        );
    }
}

async fn seed_hydration_session() -> (Arc<InMemoryStorage>, String, String) {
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
                    sha256: recs[0].sha256.clone(),
                    media_type: recs[0].media_type.clone(),
                    byte_size: recs[0].byte_size,
                    width: recs[0].width,
                    height: recs[0].height,
                }],
            }),
        )
        .await
        .unwrap();
    (storage, records[0].id.clone(), records[0].sha256.clone())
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
async fn image_hydration_hook_resets_1_based_index_per_user_message_and_degrades_missing() {
    let (storage, att_id, sha) = seed_hydration_session().await;
    let vision_hook = ImageHydrationHook::new(
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::default(),
    );
    let mut req = ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::ImageRef {
                        attachment_id: att_id.clone(),
                        seq_no: 4,
                        filename: "a.png".into(),
                        sha256: sha.clone(),
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
                        attachment_id: att_id.clone(),
                        seq_no: 5,
                        filename: "b.png".into(),
                        sha256: sha.clone(),
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
                        attachment_id: "missing-att".into(),
                        seq_no: 9,
                        filename: "gone.png".into(),
                        sha256: "e".repeat(64),
                        media_type: "image/png".into(),
                        byte_size: 12,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
                        attachment_id: "legacy-v12-empty-sha".into(),
                        seq_no: 10,
                        filename: "legacy.png".into(),
                        sha256: String::new(),
                        media_type: "image/png".into(),
                        byte_size: 12,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::Text {
                        text: "请分析".into(),
                    },
                ],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "收到".into(),
                }],
            },
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::ImageRef {
                        attachment_id: att_id,
                        seq_no: 12,
                        filename: "c.png".into(),
                        sha256: sha,
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::Text {
                        text: "追问".into(),
                    },
                ],
            },
        ],
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };
    vision_hook.before_model(0, &mut req).await.unwrap();
    assert_eq!(req.messages[0].content.len(), 7);
    assert_eq!(
        req.messages[0].content[0],
        ContentBlock::Text {
            text: "[Image 1]".into()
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
            text: "[Image 2]".into()
        }
    );
    assert!(matches!(
        req.messages[0].content[3],
        ContentBlock::Image { .. }
    ));
    assert_eq!(
        req.messages[0].content[4],
        ContentBlock::Text {
            text: "[Image 3: unavailable]".into()
        }
    );
    assert_eq!(
        req.messages[0].content[5],
        ContentBlock::Text {
            text: "[Image 4: unavailable]".into()
        }
    );
    assert_eq!(
        req.messages[0].content[6],
        ContentBlock::Text {
            text: "请分析".into()
        }
    );
    assert_eq!(req.messages[2].content.len(), 3);
    assert_eq!(
        req.messages[2].content[0],
        ContentBlock::Text {
            text: "[Image 1]".into()
        }
    );
    assert!(matches!(
        req.messages[2].content[1],
        ContentBlock::Image { .. }
    ));
    assert_eq!(
        req.messages[2].content[2],
        ContentBlock::Text {
            text: "追问".into()
        }
    );
}

#[tokio::test]
async fn image_hydration_hook_handles_non_vision_downgrade_and_expired_cleanup() {
    let (storage, att_id, sha) = seed_hydration_session().await;
    let non_vision_hook = ImageHydrationHook::new(
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(false),
        ProviderImageBudget::default(),
    );
    let mut downgraded = ModelRequest {
        model: "text-only".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::User,
                content: vec![
                    ContentBlock::ImageRef {
                        attachment_id: att_id.clone(),
                        seq_no: 3,
                        filename: "a.png".into(),
                        sha256: sha.clone(),
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
                        attachment_id: att_id.clone(),
                        seq_no: 4,
                        filename: "b.png".into(),
                        sha256: sha.clone(),
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::Text {
                        text: "文字总结".into(),
                    },
                ],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "收到".into(),
                }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::ImageRef {
                    attachment_id: att_id.clone(),
                    seq_no: 5,
                    filename: "c.png".into(),
                    sha256: sha.clone(),
                    media_type: "image/png".into(),
                    byte_size: 67,
                    width: 1,
                    height: 1,
                }],
            },
        ],
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };
    non_vision_hook
        .before_model(0, &mut downgraded)
        .await
        .unwrap();
    assert_eq!(
        downgraded.messages[0].content[0],
        ContentBlock::Text {
            text: "[Image 1 omitted: active model does not support vision]".into()
        }
    );
    assert_eq!(
        downgraded.messages[0].content[1],
        ContentBlock::Text {
            text: "[Image 2 omitted: active model does not support vision]".into()
        }
    );
    assert_eq!(
        downgraded.messages[2].content[0],
        ContentBlock::Text {
            text: "[Image 1 omitted: active model does not support vision]".into()
        }
    );

    let report = storage.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!(report.deleted_attachments, 1);

    let vision_hook = ImageHydrationHook::new(
        storage as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::default(),
    );
    let mut expired_req = single_user_request(vec![ContentBlock::ImageRef {
        attachment_id: att_id,
        seq_no: 7,
        filename: "a.png".into(),
        sha256: sha,
        media_type: "image/png".into(),
        byte_size: 67,
        width: 1,
        height: 1,
    }]);
    vision_hook.before_model(0, &mut expired_req).await.unwrap();
    assert_eq!(
        expired_req.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image 1: unavailable]".into()
        }]
    );
}

#[tokio::test]
async fn image_hydration_hook_degrades_missing_blob_for_vision_and_non_vision() {
    let (storage, att_id, sha) = seed_hydration_session().await;
    storage.clear_attachment_blobs_for_test();

    let make_ref = || ContentBlock::ImageRef {
        attachment_id: att_id.clone(),
        seq_no: 8,
        filename: "missing-blob.png".into(),
        sha256: sha.clone(),
        media_type: "image/png".into(),
        byte_size: 67,
        width: 1,
        height: 1,
    };

    let non_vision_hook = ImageHydrationHook::new(
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(false),
        ProviderImageBudget::default(),
    );
    let mut non_vision_req = single_user_request(vec![make_ref()]);
    non_vision_hook
        .before_model(0, &mut non_vision_req)
        .await
        .unwrap();
    assert_eq!(
        non_vision_req.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image 1 omitted: active model does not support vision]".into()
        }]
    );

    let vision_hook = ImageHydrationHook::new(
        storage as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::default(),
    );
    let mut vision_req = single_user_request(vec![make_ref()]);
    vision_hook.before_model(0, &mut vision_req).await.unwrap();
    assert_eq!(
        vision_req.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image 1: unavailable]".into()
        }]
    );
}

#[tokio::test]
async fn image_hydration_hook_degrades_failed_user_attachment_with_local_1_based_index() {
    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(agent_core::SessionRecord {
            id: "s-fail".into(),
            title: "fail".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let mut bad_bytes = valid_1x1_png_bytes();
    bad_bytes.push(0); // 确保与正常 1x1 PNG 产生不同的 SHA-256
    let (_, records) = storage
        .persist_user_message_with_attachments(
            "s-fail",
            vec![
                NewAttachment {
                    filename: "ok.png".into(),
                    media_type: "image/png".into(),
                    bytes: valid_1x1_png_bytes(),
                },
                NewAttachment {
                    filename: "bad.png".into(),
                    media_type: "image/png".into(),
                    bytes: bad_bytes,
                },
            ],
            100,
            Box::new(|recs| Message {
                role: Role::User,
                content: recs
                    .iter()
                    .map(|rec| ContentBlock::ImageRef {
                        attachment_id: rec.id.clone(),
                        seq_no: rec.seq_no.unwrap(),
                        filename: rec.filename.clone(),
                        sha256: rec.sha256.clone(),
                        media_type: rec.media_type.clone(),
                        byte_size: rec.byte_size,
                        width: rec.width,
                        height: rec.height,
                    })
                    .collect(),
            }),
        )
        .await
        .unwrap();
    storage.corrupt_attachment_blob_for_test(&records[1].sha256, b"not-a-valid-png".to_vec());

    let hook = ImageHydrationHook::new(
        storage as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::default(),
    );
    let make_ref = |rec: &agent_core::SessionAttachmentRecord| ContentBlock::ImageRef {
        attachment_id: rec.id.clone(),
        seq_no: rec.seq_no.unwrap(),
        filename: rec.filename.clone(),
        sha256: rec.sha256.clone(),
        media_type: rec.media_type.clone(),
        byte_size: rec.byte_size,
        width: rec.width,
        height: rec.height,
    };
    let mut req = ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: None,
        messages: vec![
            Message {
                role: Role::User,
                content: vec![make_ref(&records[0]), make_ref(&records[1])],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text { text: "ok".into() }],
            },
            Message {
                role: Role::User,
                content: vec![make_ref(&records[0])],
            },
        ],
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };
    hook.before_model(0, &mut req).await.unwrap();

    assert_eq!(req.messages[0].content.len(), 3);
    assert_eq!(
        req.messages[0].content[0],
        ContentBlock::Text {
            text: "[Image 1]".into()
        }
    );
    assert!(matches!(
        req.messages[0].content[1],
        ContentBlock::Image { .. }
    ));
    assert!(
        matches!(
            &req.messages[0].content[2],
            ContentBlock::Text { text }
                if text.starts_with("[Image 2 omitted: image preparation failed (") && text.ends_with(")]")
        ),
        "损坏用户附件应降级为局部 1-based failed 占位，实际: {:?}",
        req.messages[0].content[2]
    );
    assert_eq!(
        req.messages[2].content[0],
        ContentBlock::Text {
            text: "[Image 1]".into()
        }
    );
}

#[tokio::test]
async fn image_hydration_hook_handles_tool_image_refs_missing_corrupt_and_non_vision_downgrade() {
    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(agent_core::SessionRecord {
            id: "s-tool-hyd".into(),
            title: "tool-hyd".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let valid_att = storage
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
    let mut corrupt_png = valid_1x1_png_bytes();
    // 宽 3000 > default_max_edge (2000) 会触发完整解码，无有效 IDAT 时必须降级而非透传
    corrupt_png[16..20].copy_from_slice(&3000u32.to_be_bytes());
    let corrupt_att = storage
        .persist_tool_attachment(
            "s-tool-hyd",
            2,
            NewAttachment {
                filename: "corrupt.png".into(),
                media_type: "image/png".into(),
                bytes: corrupt_png,
            },
            20,
        )
        .await
        .unwrap();

    let hook = ImageHydrationHook::new(
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::default(),
    );

    let missing_sha = "f".repeat(64);
    let make_ref = |sha: &str| {
        ToolResultContent::ImageRef(ToolImageRef {
            sha256: sha.to_owned(),
            media_type: "image/png".into(),
            width: 2,
            height: 3,
            byte_size: 45,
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
                    make_ref(&valid_att.sha256),
                    make_ref(&missing_sha),
                    make_ref(&corrupt_att.sha256),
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
    assert_eq!(content.len(), 3);
    assert!(matches!(
        &content[0],
        ToolResultContent::Image(ImageSource::Base64 { media_type, data })
            if media_type == "image/png" && !data.is_empty()
    ));
    assert_eq!(
        content[1],
        ToolResultContent::Text(format!(
            "[image {missing_sha} | local image cleaned up or missing]"
        ))
    );
    assert!(
        matches!(
            &content[2],
            ToolResultContent::Text(txt)
                if txt.contains(&corrupt_att.sha256)
                    && txt.contains("omitted: image preparation failed")
        ),
        "损坏字节工具图应安全降级，实际: {:?}",
        content[2]
    );

    // 切换纯文本模型：用户图 + 工具图 + 已有裸 Base64 图片全部确定性降级
    let non_vision = ImageHydrationHook::new(
        storage as Arc<dyn Storage>,
        Some(false),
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
                        make_ref(&valid_att.sha256),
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
                ToolResultContent::Text(format!(
                    "[image {} | omitted: active model does not support vision]",
                    valid_att.sha256
                )),
                ToolResultContent::Text(
                    "[image | omitted: active model does not support vision]".into()
                ),
            ],
            is_error: false,
        }]
    );
}
