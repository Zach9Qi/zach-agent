use std::fs;
use std::io::Cursor;
#[cfg(windows)]
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    ContentBlock, Hook, ImageFormat, ImageSource, MAX_USER_IMAGE_BYTES, Message, ModelRequest,
    NewAttachment, Role, Storage, ToolImageRef, ToolResultContent, UserAttachmentInput,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::gif::{GifEncoder, Repeat};
use image::codecs::jpeg::JpegEncoder;
use image::{Delay, DynamicImage, Frame, Rgb, RgbImage, Rgba, RgbaImage};
use runtime_dto::{ImageAttachmentInput, IpcErrorCode};

use super::super::image_export::{build_suggested_image_filename, sanitize_suggested_image_stem};
use super::super::image_hydration::ImageHydrationHook;
use super::super::image_intake::{intake_image_pathbufs, intake_image_paths};
use super::super::image_prepare::ProviderImageBudget;
use super::super::memory_storage::InMemoryStorage;
use super::{MapCredentials, TempTestDir, build_test_runtime};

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
    huge_bytes.resize(MAX_USER_IMAGE_BYTES + 1, 0);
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

    // 1. 合法本地图片（含经过普通中间目录联接/软链展开的路径）正常读取并计算尺寸
    let ok = intake_image_pathbufs(
        &[valid_path.clone(), via_symlink_dir.clone()],
        &protected,
        10,
    );
    assert_eq!(ok.rejected_count, 0, "{ok:?}");
    assert_eq!(ok.files.len(), 2);
    assert_eq!(ok.files[0].media_type, "image/png");
    assert_eq!((ok.files[0].width, ok.files[0].height), (2, 3));
    assert_eq!(ok.files[1].media_type, "image/png");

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

async fn seed_hydration_session() -> (Arc<InMemoryStorage>, String) {
    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(agent_core::SessionRecord {
            id: "s-hyd".into(),
            title: "hyd".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let (_stored, records) = storage
        .persist_user_message_with_attachments(
            "s-hyd",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: valid_1x1_png_bytes(),
            })],
            100,
            Box::new(|recs| Message {
                role: Role::User,
                content: vec![ContentBlock::ImageRef {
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
    (storage, records[0].sha256.clone())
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
        cache_policy: agent_core::PromptCachePolicy::default(),
    }
}

#[tokio::test]
async fn image_hydration_hook_resets_1_based_index_per_user_message_and_degrades_missing() {
    let (storage, sha) = seed_hydration_session().await;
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
                        sha256: sha.clone(),
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
                        sha256: sha.clone(),
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
                        sha256: "e".repeat(64),
                        media_type: "image/png".into(),
                        byte_size: 12,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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
    let (storage, sha) = seed_hydration_session().await;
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
                        sha256: sha.clone(),
                        media_type: "image/png".into(),
                        byte_size: 67,
                        width: 1,
                        height: 1,
                    },
                    ContentBlock::ImageRef {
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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
    let (storage, sha) = seed_hydration_session().await;
    storage.clear_attachment_blobs_for_test();

    let make_ref = || ContentBlock::ImageRef {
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
            preset_id: None,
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
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: valid_1x1_png_bytes(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: bad_bytes,
                }),
            ],
            100,
            Box::new(|recs| Message {
                role: Role::User,
                content: recs
                    .iter()
                    .map(|rec| ContentBlock::ImageRef {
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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
            preset_id: None,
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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
        cache_policy: agent_core::PromptCachePolicy::default(),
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

fn encode_real_png(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut img = RgbaImage::new(width, height);
    for px in img.pixels_mut() {
        *px = Rgba(pixel);
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("编码测试 PNG 失败");
    out
}

fn encode_real_webp(width: u32, height: u32) -> Vec<u8> {
    let mut img = RgbImage::new(width, height);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = Rgb([((x * 40) % 255) as u8, ((y * 50) % 255) as u8, 180]);
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::WebP)
        .expect("编码测试 WebP 失败");
    out
}

fn encode_real_gif_two_frames(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut out);
        encoder.set_repeat(Repeat::Infinite).expect("设置 GIF 重复");
        for pixel in [Rgba([220, 10, 20, 255]), Rgba([10, 20, 220, 255])] {
            let mut buf = RgbaImage::new(width, height);
            for px in buf.pixels_mut() {
                *px = pixel;
            }
            encoder
                .encode_frame(Frame::from_parts(
                    buf,
                    0,
                    0,
                    Delay::from_numer_denom_ms(100, 1),
                ))
                .expect("编码 GIF 测试帧失败");
        }
    }
    out
}

fn encode_exif_rotated_jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut rgb = RgbImage::new(width, height);
    for (x, y, px) in rgb.enumerate_pixels_mut() {
        *px = Rgb([10 + x as u8 * 20, 40 + y as u8 * 30, 160]);
    }
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&rgb)
        .expect("编码 JPEG 失败");

    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&6u16.to_le_bytes());
    tiff.extend_from_slice(&0u16.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    let mut app1 = Vec::with_capacity(6 + tiff.len());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    let seg_len = (app1.len() + 2) as u16;

    let mut out = Vec::with_capacity(jpeg.len() + app1.len() + 4);
    out.extend_from_slice(&jpeg[0..2]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&seg_len.to_be_bytes());
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg[2..]);
    out
}

#[tokio::test]
async fn load_verified_attachment_validates_blob_ref_and_inline_sources() {
    let dir = TempTestDir::new("img_export_load");
    let mem_storage = Arc::new(InMemoryStorage::new());
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()))
        .with_storage(Arc::clone(&mem_storage) as Arc<dyn Storage>);
    runtime
        .storage()
        .create_session(agent_core::SessionRecord {
            id: "s-exp".into(),
            title: "export".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let good_png = encode_real_png(3, 2, [12, 34, 56, 255]);
    let corrupt_png = encode_real_png(2, 2, [99, 88, 77, 255]);
    let oversized_png = encode_real_png(4, 4, [1, 2, 3, 255]);
    let (_, recs) = runtime
        .storage()
        .persist_user_message_with_attachments(
            "s-exp",
            vec![
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: good_png.clone(),
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: corrupt_png,
                }),
                UserAttachmentInput::Inline(NewAttachment {
                    media_type: "image/png".into(),
                    bytes: oversized_png,
                }),
            ],
            10,
            Box::new(|recs| Message {
                role: Role::User,
                content: recs
                    .iter()
                    .map(|rec| ContentBlock::ImageRef {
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

    let good_sha = recs[0].sha256.clone();
    let corrupt_sha = recs[1].sha256.clone();
    let oversized_sha = recs[2].sha256.clone();

    let loaded = runtime
        .load_verified_attachment(&ImageAttachmentInput::BlobRef {
            sha256: good_sha.clone(),
        })
        .await
        .expect("有效 BlobRef 应加载并校验成功");
    assert_eq!(loaded.format, ImageFormat::Png);
    assert_eq!(loaded.media_type, "image/png");
    assert_eq!(loaded.bytes, good_png);

    mem_storage.corrupt_attachment_blob_for_test(&corrupt_sha, encode_real_webp(2, 2));
    let err = runtime
        .load_verified_attachment(&ImageAttachmentInput::BlobRef {
            sha256: corrupt_sha,
        })
        .await
        .expect_err("魔数与记录 MIME 不一致必须拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    let mut too_large = encode_real_png(2, 2, [1, 2, 3, 255]);
    too_large.resize(MAX_USER_IMAGE_BYTES + 1, 0);
    mem_storage.corrupt_attachment_blob_for_test(&oversized_sha, too_large);
    let too_large_err = runtime
        .load_verified_attachment(&ImageAttachmentInput::BlobRef {
            sha256: oversized_sha,
        })
        .await
        .expect_err("超过 20 MiB 的 BlobRef 必须拒绝");
    assert_eq!(too_large_err.code, IpcErrorCode::InvalidInput);

    let bad_hash = runtime
        .load_verified_attachment(&ImageAttachmentInput::BlobRef {
            sha256: "ABC".into(),
        })
        .await
        .expect_err("非法 sha256 必须拒绝");
    assert_eq!(bad_hash.code, IpcErrorCode::InvalidInput);

    let missing = runtime
        .load_verified_attachment(&ImageAttachmentInput::BlobRef {
            sha256: "f".repeat(64),
        })
        .await
        .expect_err("缺失 BlobRef 必须拒绝");
    assert_eq!(missing.code, IpcErrorCode::InvalidInput);

    let webp_bytes = encode_real_webp(4, 3);
    let inline_ok = runtime
        .load_verified_attachment(&ImageAttachmentInput::Inline {
            media_type: "image/webp".into(),
            base64_data: STANDARD.encode(&webp_bytes),
        })
        .await
        .expect("有效 Inline WebP 应校验通过");
    assert_eq!(inline_ok.format, ImageFormat::Webp);
    assert_eq!(inline_ok.bytes, webp_bytes);

    let bad_b64 = runtime
        .load_verified_attachment(&ImageAttachmentInput::Inline {
            media_type: "image/png".into(),
            base64_data: "!!!not_base64!!!".into(),
        })
        .await
        .expect_err("非法 Base64 必须拒绝");
    assert_eq!(bad_b64.code, IpcErrorCode::InvalidInput);

    let mime_spoof = runtime
        .load_verified_attachment(&ImageAttachmentInput::Inline {
            media_type: "image/png".into(),
            base64_data: STANDARD.encode(&webp_bytes),
        })
        .await
        .expect_err("MIME 伪造必须拒绝");
    assert_eq!(mime_spoof.code, IpcErrorCode::InvalidInput);
}

#[tokio::test]
async fn decode_attachment_for_clipboard_handles_png_exif_jpeg_webp_and_gif_first_frame() {
    let dir = TempTestDir::new("img_export_decode");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    runtime
        .storage()
        .create_session(agent_core::SessionRecord {
            id: "s-dec".into(),
            title: "decode".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();

    let png_bytes = encode_real_png(3, 2, [44, 155, 222, 255]);
    let (_, recs) = runtime
        .storage()
        .persist_user_message_with_attachments(
            "s-dec",
            vec![UserAttachmentInput::Inline(NewAttachment {
                media_type: "image/png".into(),
                bytes: png_bytes,
            })],
            20,
            Box::new(|recs| Message {
                role: Role::User,
                content: vec![ContentBlock::ImageRef {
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

    let decoded_png = runtime
        .decode_attachment_for_clipboard(&ImageAttachmentInput::BlobRef {
            sha256: recs[0].sha256.clone(),
        })
        .await
        .expect("PNG 剪贴板解码应成功");
    assert_eq!((decoded_png.width, decoded_png.height), (3, 2));
    assert_eq!(&decoded_png.rgba_bytes[0..4], &[44, 155, 222, 255]);

    let exif_jpeg = encode_exif_rotated_jpeg(6, 3);
    let decoded_jpeg = runtime
        .decode_attachment_for_clipboard(&ImageAttachmentInput::Inline {
            media_type: "image/jpeg".into(),
            base64_data: STANDARD.encode(&exif_jpeg),
        })
        .await
        .expect("带 EXIF 旋转 JPEG 解码应成功");
    assert_eq!(
        (decoded_jpeg.width, decoded_jpeg.height),
        (3, 6),
        "EXIF Orientation 6 必须交换宽高"
    );
    assert_eq!(decoded_jpeg.rgba_bytes.len(), 3 * 6 * 4);

    let webp = encode_real_webp(5, 4);
    let decoded_webp = runtime
        .decode_attachment_for_clipboard(&ImageAttachmentInput::Inline {
            media_type: "image/webp".into(),
            base64_data: STANDARD.encode(&webp),
        })
        .await
        .expect("WebP 剪贴板解码应成功");
    assert_eq!((decoded_webp.width, decoded_webp.height), (5, 4));

    let gif = encode_real_gif_two_frames(2, 2);
    let decoded_gif = runtime
        .decode_attachment_for_clipboard(&ImageAttachmentInput::Inline {
            media_type: "image/gif".into(),
            base64_data: STANDARD.encode(&gif),
        })
        .await
        .expect("动图 GIF 首帧解码应成功");
    assert_eq!((decoded_gif.width, decoded_gif.height), (2, 2));
    assert!(
        decoded_gif.rgba_bytes[0] > 180 && decoded_gif.rgba_bytes[2] < 40,
        "动图 GIF 必须抽取第一帧红像素而非后帧蓝像素: {:?}",
        &decoded_gif.rgba_bytes[0..4]
    );

    let corrupt_stream_err = runtime
        .decode_attachment_for_clipboard(&ImageAttachmentInput::Inline {
            media_type: "image/png".into(),
            base64_data: STANDARD.encode(valid_1x1_png_bytes()),
        })
        .await
        .expect_err("合法 PNG 头但缺失/损坏像素流时解码必须返回 InvalidInput");
    assert_eq!(corrupt_stream_err.code, IpcErrorCode::InvalidInput);
}

#[test]
fn sanitize_suggested_image_stem_and_filename_cover_edge_cases() {
    assert_eq!(sanitize_suggested_image_stem(None), "image");
    assert_eq!(sanitize_suggested_image_stem(Some("")), "image");
    assert_eq!(sanitize_suggested_image_stem(Some("   ")), "image");
    assert_eq!(sanitize_suggested_image_stem(Some("...")), "image");
    assert_eq!(sanitize_suggested_image_stem(Some("dir/")), "image");
    assert_eq!(
        sanitize_suggested_image_stem(Some(r"C:\Users\a\clip_1.JPEG")),
        "clip_1"
    );
    assert_eq!(
        sanitize_suggested_image_stem(Some("../../etc/photo.webp")),
        "photo"
    );
    assert_eq!(
        sanitize_suggested_image_stem(Some("a<b>c:d\"e|f?g*.png")),
        "abcdefg"
    );
    assert_eq!(sanitize_suggested_image_stem(Some("CON.png")), "_CON");
    assert_eq!(sanitize_suggested_image_stem(Some("lpt1")), "_lpt1");
    assert_eq!(
        sanitize_suggested_image_stem(Some("NUL.backup.gif")),
        "_NUL.backup"
    );
    assert_eq!(sanitize_suggested_image_stem(Some("conin$.png")), "_conin$");

    assert_eq!(
        build_suggested_image_filename(Some("shot.webp"), ImageFormat::Jpeg),
        "shot.jpg"
    );
    assert_eq!(
        build_suggested_image_filename(None, ImageFormat::Png),
        "image.png"
    );
    let long = "图".repeat(60);
    let built = build_suggested_image_filename(Some(&long), ImageFormat::Webp);
    assert!(built.ends_with(".webp"));
    assert!(built.len() <= 125);
}
