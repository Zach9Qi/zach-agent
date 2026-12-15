//! T-133 服务端图片分层预算、光栅缩放、动图 GIF 首帧静态化、超预算二次压小与淘汰测试。

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{
    ApprovalMode, AttachmentBlob, AttachmentCleanupReport, AttachmentMessageBuilder,
    CompactionRecord, ContentBlock, Context, ContextInput, CoreError, FileSnapshotRecord, Hook,
    ImageFormat, ImageSource, Message, ModelRequest, NewAttachment, ProtocolKind, Role,
    SessionAttachmentRecord, SessionRecord, Storage, StoredMessage, ToolImageRef,
    ToolResultContent, TraceEntry, TurnOutcomeRecord, inspect_image_bytes,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use context_manager::ContextManagerPlugin;
use image::codecs::gif::{GifEncoder, Repeat};
use image::codecs::jpeg::JpegEncoder;
use image::{Delay, DynamicImage, Frame, Rgb, RgbImage, Rgba, RgbaImage};

use crate::dto::ProviderPresetIdDto;

use super::super::image_hydration::ImageHydrationHook;
use super::super::image_prepare::{
    ProviderImageBudget, base64_encoded_len, needs_raster_preparation, prepare_outbound_image,
};
use super::super::memory_storage::InMemoryStorage;

fn build_test_rgb_image(width: u32, height: u32, noisy: bool) -> RgbImage {
    let mut img = RgbImage::new(width, height);
    let mut seed: u32 = 0x1234_5678;
    for y in 0..height {
        for x in 0..width {
            let px = if noisy {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let r = (seed >> 24) as u8;
                let g = (seed >> 16) as u8;
                let b = (seed >> 8) as u8;
                Rgb([r, g, b])
            } else {
                Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
            };
            img.put_pixel(x, y, px);
        }
    }
    img
}

fn encode_test_png_rgb(width: u32, height: u32, noisy: bool) -> Vec<u8> {
    let img = build_test_rgb_image(width, height, noisy);
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("编码测试 PNG 失败");
    out
}

fn encode_test_png_rgba_transparent(width: u32, height: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        let alpha = if y < height / 2 { 128 } else { 255 };
        for x in 0..width {
            img.put_pixel(
                x,
                y,
                Rgba([((x / 8) % 255) as u8, ((y / 8) % 255) as u8, 200, alpha]),
            );
        }
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("编码透明 PNG 失败");
    out
}

fn encode_test_gif(width: u32, height: u32, frame_count: usize) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut out);
        encoder.set_repeat(Repeat::Infinite).expect("设置 GIF 重复");
        for idx in 0..frame_count {
            let mut buf = RgbaImage::new(width, height);
            let c = ((idx * 80) % 255) as u8;
            for px in buf.pixels_mut() {
                *px = Rgba([c, 120, 220, 255]);
            }
            let frame = Frame::from_parts(buf, 0, 0, Delay::from_numer_denom_ms(100, 1));
            encoder.encode_frame(frame).expect("编码 GIF 帧失败");
        }
    }
    out
}

async fn create_session_with_attachments(
    sid: &str,
    items: Vec<(&str, &str, Vec<u8>)>,
) -> (
    Arc<InMemoryStorage>,
    Vec<agent_core::SessionAttachmentRecord>,
) {
    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(SessionRecord {
            id: sid.into(),
            title: sid.into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("建会话失败");

    let mut recs = Vec::new();
    for (idx, (_filename, media_type, bytes)) in items.into_iter().enumerate() {
        let (_, batch) = storage
            .persist_user_message_with_attachments(
                sid,
                vec![agent_core::UserAttachmentInput::Inline(NewAttachment {
                    media_type: media_type.to_owned(),
                    bytes,
                })],
                100 + idx as i64,
                Box::new(|r| Message {
                    role: Role::User,
                    content: vec![ContentBlock::ImageRef {
                        sha256: r[0].sha256.clone(),
                        media_type: r[0].media_type.clone(),
                        byte_size: r[0].byte_size,
                        width: r[0].width,
                        height: r[0].height,
                    }],
                }),
            )
            .await
            .expect("持久化测试附件失败");
        recs.push(batch.into_iter().next().unwrap());
    }
    (storage, recs)
}

fn image_ref_block(rec: &agent_core::SessionAttachmentRecord) -> ContentBlock {
    ContentBlock::ImageRef {
        sha256: rec.sha256.clone(),
        media_type: rec.media_type.clone(),
        byte_size: rec.byte_size,
        width: rec.width,
        height: rec.height,
    }
}

fn bare_request(messages: Vec<Message>) -> ModelRequest {
    ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: None,
        messages,
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    }
}

#[test]
fn provider_image_budget_matches_all_connection_tiers() {
    let expected_default_single =
        super::super::image_prepare::base64_encoded_len(agent_core::MAX_OUTBOUND_IMAGE_BYTES);
    let ant_opus47 = ProviderImageBudget::for_connection(
        ProviderPresetIdDto::Anthropic,
        ProtocolKind::AnthropicMessages,
        "claude-opus-4-7",
    );
    assert_eq!(ant_opus47.max_single_base64_bytes, expected_default_single);
    assert_eq!(ant_opus47.max_images_per_request, 100);
    assert_eq!(ant_opus47.max_total_base64_bytes, 64_000_000);
    assert_eq!(ant_opus47.default_max_edge, 2576);

    let ant_sonnet45 = ProviderImageBudget::for_connection(
        ProviderPresetIdDto::Anthropic,
        ProtocolKind::AnthropicMessages,
        "claude-sonnet-4-5",
    );
    assert_eq!(ant_sonnet45.default_max_edge, 1568);

    for (preset, proto, model) in [
        (
            ProviderPresetIdDto::Custom,
            ProtocolKind::AnthropicMessages,
            "custom-vision",
        ),
        (
            ProviderPresetIdDto::Zhipu,
            ProtocolKind::OpenAiChatCompletions,
            "glm-5.4",
        ),
    ] {
        let tight = ProviderImageBudget::for_connection(preset, proto, model);
        assert_eq!(tight.max_single_base64_bytes, 5_000_000);
        assert_eq!(tight.max_images_per_request, 20);
        assert_eq!(tight.max_total_base64_bytes, 20_000_000);
        assert_eq!(tight.default_max_edge, 2000);
    }

    let dash = ProviderImageBudget::for_connection(
        ProviderPresetIdDto::Dashscope,
        ProtocolKind::OpenAiChatCompletions,
        "qwen3-vl-plus",
    );
    assert_eq!(dash.max_single_base64_bytes, expected_default_single);
    assert_eq!(dash.max_images_per_request, 50);
    assert_eq!(dash.max_total_base64_bytes, 32_000_000);
    assert_eq!(dash.default_max_edge, 2000);

    let openai = ProviderImageBudget::for_connection(
        ProviderPresetIdDto::Openai,
        ProtocolKind::OpenAiResponses,
        "gpt-4o",
    );
    assert_eq!(openai.max_single_base64_bytes, expected_default_single);
    assert_eq!(openai.max_images_per_request, 50);
    assert_eq!(openai.max_total_base64_bytes, 32_000_000);
    assert_eq!(openai.default_max_edge, 2048);
}

#[tokio::test]
async fn tool_oversized_png_is_scaled_in_memory_without_mutating_stored_blob() {
    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(agent_core::SessionRecord {
            id: "s-scale".into(),
            title: "scale".into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            preset_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let png_bytes = encode_test_png_rgb(2600, 1300, false);
    let tool_att = storage
        .persist_tool_attachment(
            "s-scale",
            1,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: png_bytes.clone(),
            },
            10,
        )
        .await
        .expect("写入工具图附件失败");

    let hook = ImageHydrationHook::new(
        Arc::clone(&storage) as Arc<dyn Storage>,
        None, // supports_vision == None（目录外自定义模型）必须正常水化放行
        ProviderImageBudget::default(),
    );

    let mut req = bare_request(vec![Message {
        role: Role::Tool,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: "tu_scale".into(),
            content: vec![ToolResultContent::ImageRef(ToolImageRef {
                sha256: tool_att.sha256.clone(),
                media_type: "image/png".into(),
                width: 2600,
                height: 1300,
                byte_size: png_bytes.len() as u64,
            })],
            is_error: false,
        }],
    }]);

    hook.before_model(0, &mut req)
        .await
        .expect("水化缩放应成功");
    let ContentBlock::ToolResult { content, .. } = &req.messages[0].content[0] else {
        panic!("expected tool result");
    };
    let ToolResultContent::Image(ImageSource::Base64 { media_type, data }) = &content[0] else {
        panic!("expected hydrated image, got {:?}", content[0]);
    };
    assert_eq!(media_type, "image/jpeg", "无透明大图应重编码为 JPEG");
    let decoded = STANDARD.decode(data).expect("合法 Base64");
    let info = inspect_image_bytes(&decoded).expect("合法缩放后图片");
    assert_eq!((info.width, info.height), (2000, 1000));

    // 存储原始附件字节保持一字未动
    let stored_blob = storage
        .load_attachment_blob(&tool_att.sha256)
        .await
        .expect("复读存储原件")
        .expect("存储原件应存在");
    assert_eq!(stored_blob.bytes, png_bytes);
}

#[test]
fn single_image_over_base64_cap_and_transparent_png_compress_within_budget() {
    let noisy_png = encode_test_png_rgb(1024, 768, true);
    assert!(
        base64_encoded_len(noisy_png.len()) > 200_000,
        "噪声 PNG 应超过紧凑单图预算以触发压缩，实际 Base64={}B",
        base64_encoded_len(noisy_png.len())
    );
    let prepared = prepare_outbound_image(&noisy_png, ImageFormat::Png, 1024, 768, 2048, 120_000)
        .expect("噪声图应压缩至 120KB Base64 以内");
    assert!(
        prepared.base64_data.len() <= 120_000,
        "压缩后仍超限：{}B",
        prepared.base64_data.len()
    );
    assert_eq!(prepared.media_type, "image/jpeg");

    // 含真实透明通道的超大 PNG 缩放后优先保持 PNG 透明性
    let alpha_png = encode_test_png_rgba_transparent(2200, 1100);
    let prepared_alpha =
        prepare_outbound_image(&alpha_png, ImageFormat::Png, 2200, 1100, 2048, 5_000_000)
            .expect("透明大图应缩放成功");
    assert_eq!(prepared_alpha.media_type, "image/png");
    assert_eq!((prepared_alpha.width, prepared_alpha.height), (2048, 1024));
}

#[test]
fn outbound_image_rejects_one_byte_over_max_outbound_raw_fast_path() {
    use super::super::image_prepare::base64_encoded_len;

    let budget = ProviderImageBudget::for_connection(
        ProviderPresetIdDto::Anthropic,
        ProtocolKind::AnthropicMessages,
        "claude-sonnet-4-5",
    );
    assert_eq!(
        base64_encoded_len(agent_core::MAX_OUTBOUND_IMAGE_BYTES),
        base64_encoded_len(agent_core::MAX_OUTBOUND_IMAGE_BYTES + 1)
    );

    // 构造尺寸合规、但原始字节恰好 MAX_OUTBOUND_IMAGE_BYTES + 1（5,242,881 B）的有效 PNG（前插 tEXt 辅助块）
    let base_png = encode_test_png_rgb(400, 400, false);
    let iend_offset = base_png.len() - 12;
    let payload_len = (agent_core::MAX_OUTBOUND_IMAGE_BYTES + 1) - (base_png.len() + 12);
    let mut padded_png = Vec::with_capacity(agent_core::MAX_OUTBOUND_IMAGE_BYTES + 1);
    padded_png.extend_from_slice(&base_png[..iend_offset]);
    padded_png.extend_from_slice(&u32::try_from(payload_len).unwrap().to_be_bytes());
    padded_png.extend_from_slice(b"tEXt");
    padded_png.resize(padded_png.len() + payload_len, b'x');
    let chunk_crc_start = iend_offset + 4;
    let mut crc = 0xFFFF_FFFFu32;
    for &b in &padded_png[chunk_crc_start..] {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    padded_png.extend_from_slice(&(!crc).to_be_bytes());
    padded_png.extend_from_slice(&base_png[iend_offset..]);
    assert_eq!(padded_png.len(), agent_core::MAX_OUTBOUND_IMAGE_BYTES + 1);

    assert!(
        needs_raster_preparation(
            &padded_png,
            ImageFormat::Png,
            400,
            400,
            budget.default_max_edge,
            budget.max_single_base64_bytes
        ),
        "5 MiB + 1 B 原图即使 Base64 对齐长度相同也绝不得走 fast-path 直通"
    );
    let compressed = prepare_outbound_image(
        &padded_png,
        ImageFormat::Png,
        400,
        400,
        budget.default_max_edge,
        budget.max_single_base64_bytes,
    )
    .expect("5 MiB + 1 B 有效 PNG 应触发重编码压缩回预算内");
    let raw_out = STANDARD.decode(&compressed.base64_data).unwrap();
    assert!(raw_out.len() <= agent_core::MAX_OUTBOUND_IMAGE_BYTES);
    assert_eq!(compressed.media_type, "image/jpeg");
}

#[tokio::test]
async fn animated_gif_extracts_first_frame_with_notice_while_static_gif_passes_through() {
    let anim_gif = encode_test_gif(32, 24, 2);
    let static_gif = encode_test_gif(32, 24, 1);

    assert!(needs_raster_preparation(
        &anim_gif,
        ImageFormat::Gif,
        32,
        24,
        2000,
        10_000_000
    ));
    assert!(!needs_raster_preparation(
        &static_gif,
        ImageFormat::Gif,
        32,
        24,
        2000,
        10_000_000
    ));

    let (storage, recs) = create_session_with_attachments(
        "s-gif",
        vec![
            ("anim.gif", "image/gif", anim_gif),
            ("still.gif", "image/gif", static_gif),
        ],
    )
    .await;

    let hook = ImageHydrationHook::new(
        storage as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::for_connection(
            ProviderPresetIdDto::Openai,
            ProtocolKind::OpenAiResponses,
            "gpt-4o",
        ),
    );

    let mut req = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs[0]), image_ref_block(&recs[1])],
    }]);
    hook.before_model(0, &mut req)
        .await
        .expect("GIF 水化应成功");

    let blocks = &req.messages[0].content;
    // 动图：[Image 1] + [animated GIF: first frame extracted] + static Image (jpeg/png)
    // 静图：[Image 2] + passthrough image/gif
    assert_eq!(blocks.len(), 5, "实际块：{blocks:?}");
    assert_eq!(
        blocks[0],
        ContentBlock::Text {
            text: "[Image 1]".into()
        }
    );
    assert_eq!(
        blocks[1],
        ContentBlock::Text {
            text: "[animated GIF: first frame extracted]".into()
        }
    );
    assert!(matches!(
        &blocks[2],
        ContentBlock::Image {
            source: ImageSource::Base64 { media_type, .. }
        } if media_type == "image/jpeg" || media_type == "image/png"
    ));
    assert_eq!(
        blocks[3],
        ContentBlock::Text {
            text: "[Image 2]".into()
        }
    );
    assert!(matches!(
        &blocks[4],
        ContentBlock::Image {
            source: ImageSource::Base64 { media_type, .. }
        } if media_type == "image/gif"
    ));
}

#[tokio::test]
async fn request_image_budget_uses_model_max_edge_and_rejects_excess_without_silent_eviction() {
    // 1) 20 <-> 21 张图切换不改变历史 2048x2048 图片的出站字节（未知模型稳定 2000px；Claude 4.7+ 直接使用 2576px）
    let big_square = encode_test_png_rgb(2048, 2048, false);
    let tiny = encode_test_png_rgb(16, 16, false);
    let (storage_many, recs_many) = create_session_with_attachments(
        "s-many",
        vec![
            ("sq.png", "image/png", big_square),
            ("t.png", "image/png", tiny),
        ],
    )
    .await;
    let mut content_20 = vec![image_ref_block(&recs_many[0])];
    for _ in 0..19 {
        content_20.push(image_ref_block(&recs_many[1]));
    }
    let mut content_21 = content_20.clone();
    content_21.push(image_ref_block(&recs_many[1]));
    let hook_many = ImageHydrationHook::new(
        storage_many as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::for_connection(
            ProviderPresetIdDto::Anthropic,
            ProtocolKind::AnthropicMessages,
            "custom-unknown",
        ),
    );
    let mut req_20 = bare_request(vec![Message {
        role: Role::User,
        content: content_20,
    }]);
    hook_many
        .before_model(0, &mut req_20)
        .await
        .expect("20 张图水化应成功");
    let mut req_21 = bare_request(vec![Message {
        role: Role::User,
        content: content_21,
    }]);
    hook_many
        .before_model(1, &mut req_21)
        .await
        .expect("21 张图水化应成功");
    let ContentBlock::Image {
        source: ImageSource::Base64 { data: data_20, .. },
    } = &req_20.messages[0].content[1]
    else {
        panic!("20 张图时第 1 张图应水化成功");
    };
    let ContentBlock::Image {
        source: ImageSource::Base64 { data: data_21, .. },
    } = &req_21.messages[0].content[1]
    else {
        panic!("21 张图时第 1 张图应水化成功");
    };
    assert_eq!(
        data_20, data_21,
        "20 <-> 21 张图跨越时，历史大图 Base64 必须逐字节完全一致"
    );
    let info = inspect_image_bytes(&STANDARD.decode(data_21).unwrap()).unwrap();
    assert_eq!(
        (info.width, info.height),
        (2000, 2000),
        "未知模型默认出站长边必须保守取 2000px"
    );

    // 2) 张数超预算：显式报错拒绝，严禁静默淘汰历史用户图
    let small_png = encode_test_png_rgb(32, 32, false);
    let (storage_cnt, recs_cnt) = create_session_with_attachments(
        "s-cnt",
        vec![
            ("old1.png", "image/png", small_png.clone()),
            ("old2.png", "image/png", small_png.clone()),
            ("latest.png", "image/png", small_png.clone()),
        ],
    )
    .await;
    let tool_att = storage_cnt
        .persist_tool_attachment(
            "s-cnt",
            5,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: small_png,
            },
            200,
        )
        .await
        .unwrap();

    let tight_count_budget = ProviderImageBudget {
        max_images_per_request: 2,
        ..ProviderImageBudget::default()
    };
    let hook_cnt = ImageHydrationHook::new(
        storage_cnt as Arc<dyn Storage>,
        Some(true),
        tight_count_budget,
    );
    let mut req_cnt = bare_request(vec![
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs_cnt[0])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "ok1".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs_cnt[1])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "ok2".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs_cnt[2])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: "tu_1".into(),
                name: "snap".into(),
                input: serde_json::json!({}),
            }],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "tu_1".into(),
                content: vec![ToolResultContent::ImageRef(ToolImageRef {
                    sha256: tool_att.sha256,
                    media_type: "image/png".into(),
                    width: 32,
                    height: 32,
                    byte_size: 100,
                })],
                is_error: false,
            }],
        },
    ]);
    let cnt_err = hook_cnt
        .before_model(1, &mut req_cnt)
        .await
        .expect_err("张数超预算必须显式返回错误而非静默淘汰历史图");
    assert!(matches!(cnt_err, CoreError::InvalidInput { .. }));
    assert!(
        !req_cnt.messages[0]
            .content
            .iter()
            .any(|b| matches!(b, ContentBlock::Text { text } if text.contains("omitted: request image budget exceeded"))),
        "拒绝请求时不得把历史图改写为静默淘汰占位"
    );
}

#[tokio::test]
async fn total_byte_budget_overflow_rejects_without_secondary_downscale_or_eviction() {
    let old_noisy = encode_test_png_rgb(1400, 1050, true);
    let latest_noisy = encode_test_png_rgb(1400, 1050, true);
    let raw_b64_each = base64_encoded_len(old_noisy.len());

    let (storage, recs) = create_session_with_attachments(
        "s-total-bytes",
        vec![
            ("hist.png", "image/png", old_noisy),
            ("curr.png", "image/png", latest_noisy),
        ],
    )
    .await;

    let tight_budget = ProviderImageBudget {
        max_single_base64_bytes: raw_b64_each + 64_000,
        max_total_base64_bytes: raw_b64_each + 250_000,
        ..ProviderImageBudget::default()
    };
    let hook = ImageHydrationHook::new(
        Arc::clone(&storage) as Arc<dyn Storage>,
        Some(true),
        tight_budget,
    );
    let mut req = bare_request(vec![
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[0])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text {
                text: "seen".into(),
            }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[1])],
        },
    ]);
    let err = hook
        .before_model(0, &mut req)
        .await
        .expect_err("总编码字节超限必须显式报错，禁止二次降采样或静默淘汰");
    assert!(matches!(err, CoreError::InvalidInput { .. }));
}

struct CountingLoadStorage {
    inner: Arc<InMemoryStorage>,
    load_blob_calls: AtomicUsize,
}

impl Storage for CountingLoadStorage {
    fn create_session<'a>(
        &'a self,
        session: SessionRecord,
    ) -> agent_core::BoxFuture<'a, Result<(), CoreError>> {
        self.inner.create_session(session)
    }
    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.get_session(session_id)
    }
    fn list_sessions(&self) -> agent_core::BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        self.inner.list_sessions()
    }
    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.rename_session(session_id, title)
    }
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }
    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        approval_mode: ApprovalMode,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner
            .update_session_approval_mode(session_id, approval_mode)
    }
    fn update_session_preset<'a>(
        &'a self,
        session_id: &'a str,
        preset_id: Option<&'a str>,
    ) -> agent_core::BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.update_session_preset(session_id, preset_id)
    }
    fn delete_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<bool, CoreError>> {
        self.inner.delete_session(session_id)
    }
    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> agent_core::BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_messages(session_id, messages)
    }
    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        self.inner.load_messages(session_id)
    }
    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> agent_core::BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_traces(session_id, entries)
    }
    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        self.inner.load_traces(session_id)
    }
    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> agent_core::BoxFuture<'a, Result<(), CoreError>> {
        self.inner.record_turn_outcome(record)
    }
    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        self.inner.load_turn_outcomes(session_id)
    }
    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> agent_core::BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_file_snapshots(session_id, snapshots)
    }
    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> agent_core::BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        self.inner
            .load_file_snapshots_from(session_id, from_turn_seq)
    }
    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> agent_core::BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_compaction(record)
    }
    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        self.inner.load_compactions(session_id)
    }
    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> agent_core::BoxFuture<'a, Result<SessionRecord, CoreError>> {
        self.inner
            .rewind_session_to(session_id, from_seq, from_turn_seq)
    }
    fn stage_attachment_blob<'a>(
        &'a self,
        attachment: NewAttachment,
        staged_at_ms: i64,
    ) -> agent_core::BoxFuture<'a, Result<SessionAttachmentRecord, CoreError>> {
        self.inner.stage_attachment_blob(attachment, staged_at_ms)
    }
    fn persist_user_message_with_attachments<'a>(
        &'a self,
        session_id: &'a str,
        attachments: Vec<agent_core::UserAttachmentInput>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> agent_core::BoxFuture<'a, Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError>>
    {
        self.inner.persist_user_message_with_attachments(
            session_id,
            attachments,
            created_at_ms,
            build_message,
        )
    }
    fn persist_tool_attachment<'a>(
        &'a self,
        session_id: &'a str,
        message_seq: u64,
        attachment: NewAttachment,
        created_at_ms: i64,
    ) -> agent_core::BoxFuture<'a, Result<SessionAttachmentRecord, CoreError>> {
        self.inner
            .persist_tool_attachment(session_id, message_seq, attachment, created_at_ms)
    }
    fn load_attachment_blob<'a>(
        &'a self,
        sha256: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Option<AttachmentBlob>, CoreError>> {
        self.load_blob_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.load_attachment_blob(sha256)
    }
    fn cleanup_attachments<'a>(
        &'a self,
        max_total_bytes: u64,
        running_session_ids: &'a [String],
    ) -> agent_core::BoxFuture<'a, Result<AttachmentCleanupReport, CoreError>> {
        self.inner
            .cleanup_attachments(max_total_bytes, running_session_ids)
    }
}

#[tokio::test]
async fn step0_preloaded_handover_takes_once_without_rereading_and_leaves_step1_empty() {
    let small_png = encode_test_png_rgb(24, 24, false);
    let (inner_storage, recs) = create_session_with_attachments(
        "s-take",
        vec![("pic.png", "image/png", small_png.clone())],
    )
    .await;
    let counting = Arc::new(CountingLoadStorage {
        inner: inner_storage,
        load_blob_calls: AtomicUsize::new(0),
    });

    let prepared = prepare_outbound_image(&small_png, ImageFormat::Png, 24, 24, 2000, 10_000_000)
        .expect("预检准备应成功");
    let preloaded_map = HashMap::from([(recs[0].sha256.clone(), prepared.clone())]);
    let slot = Arc::new(Mutex::new(Some(preloaded_map)));

    let hook = ImageHydrationHook::with_preloaded(
        Arc::clone(&counting) as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::default(),
        Arc::clone(&slot),
    );

    // 1) step 0：通过 .take() 直接复用预检副本，不读库且立即清空槽位
    let mut req0 = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs[0])],
    }]);
    hook.before_model(0, &mut req0).await.unwrap();
    assert!(
        slot.lock().unwrap().is_none(),
        "首次 before_model 必须以 .take() 清空一次性槽位"
    );
    assert_eq!(
        counting.load_blob_calls.load(Ordering::SeqCst),
        0,
        "第 0 步命中一次性移交后不得重复读取存储或重编"
    );
    assert!(matches!(
        &req0.messages[0].content[1],
        ContentBlock::Image {
            source: ImageSource::Base64 { data, .. }
        } if data == &prepared.base64_data
    ));

    // 2) step >= 1：槽位已空，不形成跨步缓存，必须重新从 Storage 读取
    let mut req1 = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs[0])],
    }]);
    hook.before_model(1, &mut req1).await.unwrap();
    assert_eq!(
        counting.load_blob_calls.load(Ordering::SeqCst),
        1,
        "step >= 1 槽位已空，必须重新读取存储水化，禁止跨步缓存"
    );
}

#[tokio::test]
async fn inline_base64_invalid_magic_and_pixel_bomb_are_degraded_not_passed_through() {
    let mut bomb_png = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, b'I', b'H', b'D', b'R',
    ];
    bomb_png.extend_from_slice(&(agent_core::MAX_IMAGE_RAW_DIMENSION + 1).to_be_bytes());
    bomb_png.extend_from_slice(&16u32.to_be_bytes());
    bomb_png.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);

    let hook = ImageHydrationHook::new(
        Arc::new(InMemoryStorage::new()) as Arc<dyn Storage>,
        Some(true),
        ProviderImageBudget::default(),
    );
    let mut req = bare_request(vec![Message {
        role: Role::User,
        content: vec![
            ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: STANDARD.encode(b"not-a-real-image"),
                },
            },
            ContentBlock::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: STANDARD.encode(&bomb_png),
                },
            },
            ContentBlock::Image {
                source: ImageSource::Url {
                    url: "https://example.invalid/pic.png".into(),
                },
            },
        ],
    }]);

    hook.before_model(0, &mut req).await.unwrap();
    let blocks = &req.messages[0].content;
    assert_eq!(blocks.len(), 3);
    assert!(matches!(
        &blocks[0],
        ContentBlock::Text { text } if text.contains("image preparation failed")
    ));
    assert!(matches!(
        &blocks[1],
        ContentBlock::Text { text } if text.contains("image preparation failed")
    ));
    assert!(matches!(
        &blocks[2],
        ContentBlock::Image {
            source: ImageSource::Url { url }
        } if url == "https://example.invalid/pic.png"
    ));
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn png_chunk(chunk_type: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(payload);
    let mut crc_input = Vec::with_capacity(4 + payload.len());
    crc_input.extend_from_slice(&chunk_type);
    crc_input.extend_from_slice(payload);
    out.extend_from_slice(&crc32_ieee(&crc_input).to_be_bytes());
    out
}

fn inject_png_volatile_chunks(png: &[u8]) -> Vec<u8> {
    assert!(png.len() >= 12 && &png[png.len() - 8..png.len() - 4] == b"IEND");
    let split = png.len() - 12;
    let mut out = Vec::with_capacity(png.len() + 64);
    out.extend_from_slice(&png[..split]);
    out.extend_from_slice(&png_chunk(*b"tIME", &[0x07, 0xEA, 12, 13, 18, 45, 0]));
    out.extend_from_slice(&png_chunk(*b"tEXt", b"Comment\0volatile-meta"));
    out.extend_from_slice(&png[split..]);
    out
}

fn encode_jpeg_with_exif_orientation_6(width: u32, height: u32) -> Vec<u8> {
    let rgb = build_test_rgb_image(width, height, false);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&rgb)
        .expect("编码 JPEG 失败");
    assert_eq!(&jpeg[0..2], &[0xFF, 0xD8]);

    let dt_str = b"2026:12:13 18:45:00\0";
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&6u16.to_le_bytes());
    tiff.extend_from_slice(&0u16.to_le_bytes());
    let dt_offset = 38u32;
    tiff.extend_from_slice(&0x0132u16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&(dt_str.len() as u32).to_le_bytes());
    tiff.extend_from_slice(&dt_offset.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), dt_offset as usize);
    tiff.extend_from_slice(dt_str);

    let mut app1_payload = Vec::with_capacity(6 + tiff.len());
    app1_payload.extend_from_slice(b"Exif\0\0");
    app1_payload.extend_from_slice(&tiff);
    let seg_len = (app1_payload.len() + 2) as u16;

    let mut out = Vec::with_capacity(jpeg.len() + app1_payload.len() + 4);
    out.extend_from_slice(&jpeg[0..2]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&seg_len.to_be_bytes());
    out.extend_from_slice(&app1_payload);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn encode_webp_rgb(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(build_test_rgb_image(width, height, false))
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::WebP)
        .expect("编码 WebP 失败");
    out
}

fn assert_no_volatile_png_chunks(bytes: &[u8]) {
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let kind = &bytes[pos + 4..pos + 8];
        assert!(
            !matches!(kind, b"tIME" | b"eXIf" | b"tEXt" | b"iTXt" | b"zTXt"),
            "重编码 PNG 禁止包含易变元数据块 {:?}",
            std::str::from_utf8(kind)
        );
        pos += 12 + len;
    }
}

fn assert_no_volatile_jpeg_segments(bytes: &[u8]) {
    assert!(bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8);
    let mut i = 2usize;
    while i < bytes.len() {
        assert_eq!(bytes[i], 0xFF, "JPEG 标记流非法");
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if matches!(marker, 0xD9 | 0xDA) {
            break;
        }
        if matches!(marker, 0x01 | 0xD0..=0xD8) {
            continue;
        }
        assert!(
            marker != 0xE1 && marker != 0xFE,
            "重编码 JPEG 禁止残留 APP1(EXIF/XMP) 或 COM 注释段，实际 marker=0x{marker:02X}"
        );
        let seg_len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
        i += seg_len;
    }
}

#[test]
fn outbound_reencoding_is_byte_deterministic_and_strips_volatile_metadata_across_five_formats() {
    let small_exif_jpeg = encode_jpeg_with_exif_orientation_6(160, 80);
    assert!(
        needs_raster_preparation(
            &small_exif_jpeg,
            ImageFormat::Jpeg,
            160,
            80,
            2000,
            10_000_000,
        ),
        "含非恒等 EXIF 方向的 JPEG 即使未超长边也必须走光栅校正"
    );

    let cases: Vec<(&str, ImageFormat, Vec<u8>, bool, (u32, u32))> = vec![
        (
            "opaque-png-with-tIME",
            ImageFormat::Png,
            inject_png_volatile_chunks(&encode_test_png_rgb(2400, 1200, false)),
            false,
            (2000, 1000),
        ),
        (
            "small-exif-rotated-jpeg",
            ImageFormat::Jpeg,
            small_exif_jpeg,
            false,
            (80, 160),
        ),
        (
            "oversized-exif-rotated-jpeg",
            ImageFormat::Jpeg,
            encode_jpeg_with_exif_orientation_6(2200, 1100),
            false,
            (1000, 2000),
        ),
        (
            "oversized-webp",
            ImageFormat::Webp,
            encode_webp_rgb(2400, 1200),
            false,
            (2000, 1000),
        ),
        (
            "transparent-png-with-tIME",
            ImageFormat::Png,
            inject_png_volatile_chunks(&encode_test_png_rgba_transparent(2400, 1200)),
            false,
            (2000, 1000),
        ),
        (
            "animated-gif",
            ImageFormat::Gif,
            encode_test_gif(64, 48, 2),
            true,
            (64, 48),
        ),
    ];

    for (label, format, bytes, expect_gif_extracted, expect_dims) in cases {
        let info = inspect_image_bytes(&bytes).expect("夹具必须通过魔数校验");
        assert_eq!(info.format, format, "{label} 格式不匹配");

        let out1 =
            prepare_outbound_image(&bytes, format, info.width, info.height, 2000, 10_000_000)
                .unwrap_or_else(|err| panic!("{label} 首次重编码失败: {err}"));
        let out2 =
            prepare_outbound_image(&bytes, format, info.width, info.height, 2000, 10_000_000)
                .unwrap_or_else(|err| panic!("{label} 二次重编码失败: {err}"));

        assert_eq!(out1, out2, "{label} 重复重编码必须逐字节完全一致");
        assert_eq!(
            (out1.width, out1.height),
            expect_dims,
            "{label} 输出尺寸不符"
        );
        assert_eq!(
            out1.animated_gif_extracted, expect_gif_extracted,
            "{label} 动图标记不符"
        );

        let decoded = STANDARD.decode(&out1.base64_data).expect("合法 Base64");
        match out1.media_type.as_str() {
            "image/png" => assert_no_volatile_png_chunks(&decoded),
            "image/jpeg" => assert_no_volatile_jpeg_segments(&decoded),
            other => panic!("{label} 意外的重编码输出格式：{other}"),
        }
    }
}

#[tokio::test]
async fn preflight_active_history_aligns_with_context_manager_micro_prune_for_completed_and_unclosed_tool_turns()
 {
    use super::super::turn_runner::{
        PreflightTurnInput, preflight_turn_image_budget, select_step0_active_history,
    };

    let tiny = encode_test_png_rgb(16, 16, false);
    let specs: Vec<(String, &'static str, Vec<u8>)> = (0..19)
        .map(|i| (format!("u-{i}.png"), "image/png", tiny.clone()))
        .collect();
    let spec_refs: Vec<(&str, &str, Vec<u8>)> = specs
        .iter()
        .map(|(n, m, b)| (n.as_str(), *m, b.clone()))
        .collect();
    let (storage, _recs) = create_session_with_attachments("s-preflight-align", spec_refs).await;
    let base_seq = storage
        .load_messages("s-preflight-align")
        .await
        .unwrap()
        .len() as u64;
    let tool_att = storage
        .persist_tool_attachment(
            "s-preflight-align",
            base_seq + 1,
            NewAttachment {
                media_type: "image/png".into(),
                bytes: tiny.clone(),
            },
            1000,
        )
        .await
        .unwrap();

    let ctx_plugin = ContextManagerPlugin::default();
    let budget = ProviderImageBudget::for_connection(
        ProviderPresetIdDto::Custom,
        ProtocolKind::AnthropicMessages,
        "claude-sonnet-4-5",
    );

    // 1) 未闭合尾部工具回合：已有 19 张历史 User 图，再追加 Assistant(ToolUse) 与尾部未闭合 Role::Tool 图 = 20 张活跃图
    let tail_tool_turn = vec![
        StoredMessage {
            id: "m-asst-tu".into(),
            session_id: "s-preflight-align".into(),
            seq: base_seq,
            created_at_ms: 1001,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "tu_1".into(),
                    name: "snap".into(),
                    input: serde_json::json!({}),
                }],
            },
        },
        StoredMessage {
            id: "m-tool".into(),
            session_id: "s-preflight-align".into(),
            seq: base_seq + 1,
            created_at_ms: 1002,
            message: Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "tu_1".into(),
                    content: vec![ToolResultContent::ImageRef(ToolImageRef {
                        sha256: tool_att.sha256.clone(),
                        media_type: "image/png".into(),
                        width: 16,
                        height: 16,
                        byte_size: tiny.len() as u64,
                    })],
                    is_error: false,
                }],
            },
        },
    ];
    storage
        .append_messages("s-preflight-align", &tail_tool_turn)
        .await
        .unwrap();
    let history_unclosed = storage.load_messages("s-preflight-align").await.unwrap();

    // 追加 1 张新图时 preflight 必须计入尾部未闭合工具图（19 + 1 + 1 = 21 > 20）直接拒收
    let new_att = agent_core::UserAttachmentInput::Inline(NewAttachment {
        media_type: "image/png".into(),
        bytes: tiny.clone(),
    });
    let reject_err = match preflight_turn_image_budget(PreflightTurnInput {
        storage: storage.as_ref(),
        session_id: "s-preflight-align",
        is_new_session: false,
        supports_vision: Some(true),
        budget,
        new_attachments: std::slice::from_ref(&new_att),
    })
    .await
    {
        Ok(_) => panic!("未闭合尾部工具图占位后继续发图超 20 张必须由 preflight 同步拒收"),
        Err(err) => err,
    };
    assert!(
        reject_err.message.contains("21"),
        "应报告 21 张活跃图超限，实际：{}",
        reject_err.message
    );

    // 验证当未超限（0 新图 = 20）放行时，ContextManagerPlugin::prepare 产出的活跃图片张数 <= preflight 口径
    assert_eq!(
        select_step0_active_history(&history_unclosed, 0).len(),
        history_unclosed
            .iter()
            .filter(|m| m.message.role == Role::User)
            .count()
            + 1
    );
    let mut sim_history = history_unclosed.clone();
    sim_history.push(StoredMessage {
        id: "m-next-user".into(),
        session_id: "s-preflight-align".into(),
        seq: base_seq + 2,
        created_at_ms: 1003,
        message: Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "继续".into(),
            }],
        },
    });
    let prepared_unclosed = ctx_plugin
        .prepare(ContextInput {
            session_id: "s-preflight-align".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: None,
            history: sim_history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: Vec::new(),
            authorized_skill_contents: Default::default(),
        })
        .await
        .unwrap();
    let hook_slots_unclosed =
        ImageHydrationHook::collect_slots(&bare_request(prepared_unclosed.messages));
    assert_eq!(
        hook_slots_unclosed.len(),
        20,
        "未闭合工具图在 step 0 仍处于活跃态，collect_slots 须恰好看到 20 张"
    );

    // 2) 若工具轮正常以 Role::Assistant 收尾，则旧工具图被 micro_prune 折叠；preflight 与 step 0 均只计 19 张 User 图
    storage
        .append_messages(
            "s-preflight-align",
            &[StoredMessage {
                id: "m-asst-done".into(),
                session_id: "s-preflight-align".into(),
                seq: base_seq + 2,
                created_at_ms: 1003,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "工具读取完毕".into(),
                    }],
                },
            }],
        )
        .await
        .unwrap();
    let ok_after_close = preflight_turn_image_budget(PreflightTurnInput {
        storage: storage.as_ref(),
        session_id: "s-preflight-align",
        is_new_session: false,
        supports_vision: Some(true),
        budget,
        new_attachments: &[new_att],
    })
    .await;
    assert!(
        ok_after_close.is_ok(),
        "工具轮已由 Assistant 收尾时旧工具图会被 micro_prune 折叠，19+1=20 应放行"
    );
}

#[tokio::test]
async fn preflight_skips_legacy_empty_sha256_image_ref_without_calling_storage_or_counting_quota() {
    use super::super::turn_runner::{PreflightTurnInput, preflight_turn_image_budget};

    // 回归锁（image_preflight.rs::account_blob_sha256）：
    // T-141 窗口期内历史 Schema v12 ImageRef 缺少 sha256（serde 默认为空串）时，
    // 预检必须直接跳过：不得传空串调用 Storage::load_attachment_blob，也不得计入活跃配额。
    let active_png = encode_test_png_rgb(24, 24, false);
    let (inner_storage, recs) = create_session_with_attachments(
        "s-legacy-preflight",
        vec![("active.png", "image/png", active_png)],
    )
    .await;
    let counting = Arc::new(CountingLoadStorage {
        inner: inner_storage,
        load_blob_calls: AtomicUsize::new(0),
    });

    let mut content = vec![
        ContentBlock::ImageRef {
            media_type: "image/png".into(),
            byte_size: 512,
            width: 320,
            height: 240,
            sha256: String::new(),
        },
        ContentBlock::ImageRef {
            media_type: "image/png".into(),
            byte_size: 512,
            width: 320,
            height: 240,
            sha256: "   ".into(),
        },
    ];
    content.extend(std::iter::repeat_with(|| image_ref_block(&recs[0])).take(18));

    counting
        .append_messages(
            "s-legacy-preflight",
            &[StoredMessage {
                id: "m-legacy-user".into(),
                session_id: "s-legacy-preflight".into(),
                seq: 1,
                created_at_ms: 1000,
                message: Message {
                    role: Role::User,
                    content,
                },
            }],
        )
        .await
        .unwrap();

    let new_att = agent_core::UserAttachmentInput::Inline(NewAttachment {
        media_type: "image/png".into(),
        bytes: encode_test_png_rgb(16, 16, false),
    });
    let budget = ProviderImageBudget::for_connection(
        ProviderPresetIdDto::Custom,
        ProtocolKind::AnthropicMessages,
        "claude-sonnet-4-5",
    );
    let res = preflight_turn_image_budget(PreflightTurnInput {
        storage: counting.as_ref(),
        session_id: "s-legacy-preflight",
        is_new_session: false,
        supports_vision: Some(true),
        budget,
        new_attachments: &[new_att],
    })
    .await;

    assert!(
        res.is_ok(),
        "空 sha256 历史 ImageRef 不得触发 Storage InvalidInput 或占用 20 张活跃名额：{:?}",
        res.err()
    );
    assert_eq!(
        counting.load_blob_calls.load(Ordering::SeqCst),
        1,
        "仅应按 sha256 加载 1 次有效原件，不得对空串调用 load_attachment_blob"
    );
}
