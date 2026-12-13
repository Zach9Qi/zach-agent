//! T-134 出站水化 LRU 缓存、同轮 `LocalFile` 快照、固定离散压小档位与五格式逐字节确定性回归测试。

use std::fs;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_core::{
    ApprovalMode, AttachmentCleanupReport, AttachmentContent, AttachmentMessageBuilder,
    AttachmentStatus, BoxFuture, CapturedLocalImage, CompactionRecord, ContentBlock, CoreError,
    FileSnapshotRecord, Hook, ImageFormat, ImageSource, LocalImageSnapshotRecorder, Message,
    ModelRequest, NewAttachment, Role, SessionAttachmentRecord, SessionRecord, Storage,
    StoredMessage, ToolImageRef, ToolResultContent, TraceEntry, TurnOutcomeRecord,
    inspect_image_bytes,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::gif::{GifEncoder, Repeat};
use image::codecs::jpeg::JpegEncoder;
use image::{Delay, DynamicImage, Frame, Rgb, RgbImage, Rgba, RgbaImage};

use super::super::image_cache::{
    EncodeProfileKey, OutboundImageCache, OutboundImageCacheKey, TurnLocalImageSnapshots,
};
use super::super::image_hydration::ImageHydrationHook;
use super::super::image_prepare::{
    PreparedOutboundImage, ProviderImageBudget, base64_encoded_len, prepare_outbound_image,
};
use super::super::memory_storage::InMemoryStorage;
use super::TempTestDir;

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
    // 标准 PNG 末尾固定为 12 字节 IEND 块。
    assert!(png.len() >= 12 && &png[png.len() - 8..png.len() - 4] == b"IEND");
    let split = png.len() - 12;
    let mut out = Vec::with_capacity(png.len() + 64);
    out.extend_from_slice(&png[..split]);
    // tIME: 2026-12-13 18:45:00
    out.extend_from_slice(&png_chunk(*b"tIME", &[0x07, 0xEA, 12, 13, 18, 45, 0]));
    // tEXt: Comment\0volatile-meta
    out.extend_from_slice(&png_chunk(*b"tEXt", b"Comment\0volatile-meta"));
    out.extend_from_slice(&png[split..]);
    out
}

fn encode_rgb_image(width: u32, height: u32, seed_start: u32, noisy: bool) -> RgbImage {
    let mut img = RgbImage::new(width, height);
    let mut seed = seed_start;
    for y in 0..height {
        for x in 0..width {
            let px = if noisy {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
            } else {
                Rgb([
                    ((x + seed_start) % 256) as u8,
                    (y % 256) as u8,
                    ((x + y) % 256) as u8,
                ])
            };
            img.put_pixel(x, y, px);
        }
    }
    img
}

fn encode_png_rgb(width: u32, height: u32, seed: u32, noisy: bool) -> Vec<u8> {
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(encode_rgb_image(width, height, seed, noisy))
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("编码 PNG 失败");
    out
}

fn encode_png_rgba_transparent(width: u32, height: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        let alpha = if y < height / 2 { 128 } else { 255 };
        for x in 0..width {
            img.put_pixel(
                x,
                y,
                Rgba([((x / 4) % 255) as u8, ((y / 4) % 255) as u8, 190, alpha]),
            );
        }
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("编码透明 PNG 失败");
    out
}

fn encode_jpeg_with_exif_orientation_6(width: u32, height: u32) -> Vec<u8> {
    let rgb = encode_rgb_image(width, height, 42, false);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&rgb)
        .expect("编码 JPEG 失败");
    assert_eq!(&jpeg[0..2], &[0xFF, 0xD8]);

    // 构造合法小端 TIFF EXIF APP1：Orientation(0x0112) = 6 (90° CW) + DateTime(0x0132)
    let dt_str = b"2026:12:13 18:45:00\0";
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset = 8
    tiff.extend_from_slice(&2u16.to_le_bytes()); // 2 entries
    // Entry 1: Orientation (0x0112), SHORT (3), count 1, value 6
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&6u16.to_le_bytes());
    tiff.extend_from_slice(&0u16.to_le_bytes());
    // Entry 2: DateTime (0x0132), ASCII (2), count 20, offset = 8 + 2 + 24 + 4 = 38
    let dt_offset = 38u32;
    tiff.extend_from_slice(&0x0132u16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&(dt_str.len() as u32).to_le_bytes());
    tiff.extend_from_slice(&dt_offset.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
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
    DynamicImage::ImageRgb8(encode_rgb_image(width, height, 99, false))
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::WebP)
        .expect("编码 WebP 失败");
    out
}

fn encode_animated_gif(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut out);
        encoder.set_repeat(Repeat::Infinite).expect("设置重复失败");
        for idx in 0..2 {
            let mut buf = RgbaImage::new(width, height);
            for px in buf.pixels_mut() {
                *px = Rgba([(idx * 100) as u8, 130, 210, 255]);
            }
            let frame = Frame::from_parts(buf, 0, 0, Delay::from_numer_denom_ms(100, 1));
            encoder.encode_frame(frame).expect("编码 GIF 帧失败");
        }
    }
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

struct CountingAttachmentStorage {
    inner: Arc<InMemoryStorage>,
    inspect_calls: AtomicUsize,
    load_calls: AtomicUsize,
}

impl CountingAttachmentStorage {
    fn new(inner: Arc<InMemoryStorage>) -> Self {
        Self {
            inner,
            inspect_calls: AtomicUsize::new(0),
            load_calls: AtomicUsize::new(0),
        }
    }

    fn counts(&self) -> (usize, usize) {
        (
            self.inspect_calls.load(Ordering::SeqCst),
            self.load_calls.load(Ordering::SeqCst),
        )
    }
}

impl Storage for CountingAttachmentStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        self.inner.create_session(session)
    }
    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.get_session(session_id)
    }
    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        self.inner.list_sessions()
    }
    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_messages(session_id, messages)
    }
    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        self.inner.load_messages(session_id)
    }
    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_traces(session_id, entries)
    }
    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        self.inner.load_traces(session_id)
    }
    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.rename_session(session_id, title)
    }
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }
    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.update_session_approval_mode(session_id, mode)
    }
    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        self.inner.delete_session(session_id)
    }
    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.record_turn_outcome(record)
    }
    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        self.inner.load_turn_outcomes(session_id)
    }
    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_file_snapshots(session_id, snapshots)
    }
    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        self.inner
            .load_file_snapshots_from(session_id, from_turn_seq)
    }
    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_compaction(record)
    }
    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        self.inner.load_compactions(session_id)
    }
    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        self.inner
            .rewind_session_to(session_id, from_seq, from_turn_seq)
    }
    fn persist_user_message_with_attachments<'a>(
        &'a self,
        session_id: &'a str,
        attachments: Vec<NewAttachment>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> BoxFuture<'a, Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError>> {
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
    ) -> BoxFuture<'a, Result<SessionAttachmentRecord, CoreError>> {
        self.inner
            .persist_tool_attachment(session_id, message_seq, attachment, created_at_ms)
    }
    fn list_session_attachments<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SessionAttachmentRecord>, CoreError>> {
        self.inner.list_session_attachments(session_id)
    }
    fn inspect_attachment<'a>(
        &'a self,
        session_id: &'a str,
        attachment_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentStatus>, CoreError>> {
        self.inspect_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.inspect_attachment(session_id, attachment_id)
    }
    fn load_attachment<'a>(
        &'a self,
        session_id: &'a str,
        attachment_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentContent>, CoreError>> {
        self.load_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.load_attachment(session_id, attachment_id)
    }
    fn cleanup_attachments<'a>(
        &'a self,
        max_total_bytes: u64,
        running_session_ids: &'a [String],
    ) -> BoxFuture<'a, Result<AttachmentCleanupReport, CoreError>> {
        self.inner
            .cleanup_attachments(max_total_bytes, running_session_ids)
    }
}

fn image_ref_block(rec: &SessionAttachmentRecord) -> ContentBlock {
    ContentBlock::ImageRef {
        attachment_id: rec.id.clone(),
        seq_no: rec.seq_no.unwrap_or(0),
        filename: rec.filename.clone(),
        media_type: rec.media_type.clone(),
        byte_size: rec.byte_size,
        width: rec.width,
        height: rec.height,
        reattached: false,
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
    }
}

async fn seed_attachments(
    storage: &InMemoryStorage,
    sid: &str,
    items: Vec<(&str, &str, Vec<u8>)>,
) -> Vec<SessionAttachmentRecord> {
    storage
        .create_session(SessionRecord {
            id: sid.into(),
            title: sid.into(),
            model: None,
            workspace_root: None,
            approval_mode: Default::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("创建会话失败");
    let mut out = Vec::new();
    for (idx, (name, media, bytes)) in items.into_iter().enumerate() {
        let (_, batch) = storage
            .persist_user_message_with_attachments(
                sid,
                vec![NewAttachment {
                    filename: name.to_owned(),
                    media_type: media.to_owned(),
                    bytes,
                }],
                100 + idx as i64,
                Box::new(|recs| Message {
                    role: Role::User,
                    content: vec![image_ref_block(&recs[0])],
                }),
            )
            .await
            .expect("落盘测试附件失败");
        out.push(batch.into_iter().next().unwrap());
    }
    out
}

#[test]
fn outbound_image_cache_lru_evicts_least_recently_used_and_respects_byte_budget() {
    let profile = EncodeProfileKey::new(2000, 10_000_000);
    let make_val = |payload_len: usize, fill: char| PreparedOutboundImage {
        media_type: "image/jpeg".into(),
        base64_data: std::iter::repeat_n(fill, payload_len).collect(),
        width: 100,
        height: 100,
        animated_gif_extracted: false,
    };
    let make_key = |sha: &str| OutboundImageCacheKey {
        blob_sha256: sha.into(),
        profile,
    };

    // 每条约 100 + 10 + 64 = 174B，上限 400B 最多容纳 2 条。
    let cache = OutboundImageCache::with_max_bytes(400);
    cache.insert(make_key("a"), make_val(100, 'A'));
    cache.insert(make_key("b"), make_val(100, 'B'));
    assert!(
        cache.get(&make_key("a")).is_some(),
        "访问 a 应刷新其 LRU 序"
    );
    cache.insert(make_key("c"), make_val(100, 'C'));

    assert!(cache.get(&make_key("a")).is_some(), "最近访问的 a 应保留");
    assert!(cache.get(&make_key("c")).is_some(), "新写入的 c 应保留");
    assert!(cache.get(&make_key("b")).is_none(), "最久未用的 b 应被淘汰");

    // 单条超上限写入直接跳过，不破坏已有条目也不突破 max_bytes。
    cache.insert(make_key("huge"), make_val(500, 'H'));
    assert!(cache.get(&make_key("huge")).is_none());
    let (len, total_bytes, _, _) = cache.stats();
    assert_eq!(len, 2);
    assert!(total_bytes <= 400);
}

#[tokio::test]
async fn hydration_cache_reuses_across_steps_and_turns_and_never_resurrects_deleted() {
    let mem = Arc::new(InMemoryStorage::new());
    let recs = seed_attachments(
        &mem,
        "s-cache",
        vec![(
            "wide.png",
            "image/png",
            encode_png_rgb(2200, 1100, 7, false),
        )],
    )
    .await;
    let counting = Arc::new(CountingAttachmentStorage::new(Arc::clone(&mem)));
    let shared_cache = Arc::new(OutboundImageCache::default());

    let hook_turn1 = ImageHydrationHook::with_caches(
        "s-cache".into(),
        Arc::clone(&counting) as Arc<dyn Storage>,
        Some(true),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
        Arc::clone(&shared_cache),
        Arc::new(TurnLocalImageSnapshots::new()),
    );

    let extract_b64 = |req: &ModelRequest| -> String {
        match &req.messages[0].content[1] {
            ContentBlock::Image {
                source: ImageSource::Base64 { data, .. },
            } => data.clone(),
            other => panic!("预期水化后的 Base64 图片，实际：{other:?}"),
        }
    };

    // Turn 1 Step 0：冷启动，inspect=1，load=1
    let mut req0 = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs[0])],
    }]);
    hook_turn1.before_model(0, &mut req0).await.unwrap();
    let b64_step0 = extract_b64(&req0);
    assert_eq!(counting.counts(), (1, 1));

    // Turn 1 Step 1：命中进程缓存，load_attachment 保持 1（零读盘、零重编）且逐字节一致
    let mut req1 = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs[0])],
    }]);
    hook_turn1.before_model(1, &mut req1).await.unwrap();
    assert_eq!(extract_b64(&req1), b64_step0);
    assert_eq!(counting.counts(), (2, 1));

    // Turn 2 Step 0：新建 Hook 但共享 ChatRuntime 的 OutboundImageCache，依然零读盘命中
    let hook_turn2 = ImageHydrationHook::with_caches(
        "s-cache".into(),
        Arc::clone(&counting) as Arc<dyn Storage>,
        Some(true),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
        Arc::clone(&shared_cache),
        Arc::new(TurnLocalImageSnapshots::new()),
    );
    let mut req2 = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs[0])],
    }]);
    hook_turn2.before_model(0, &mut req2).await.unwrap();
    assert_eq!(extract_b64(&req2), b64_step0);
    assert_eq!(counting.counts(), (3, 1));
    let (_, _, hits, misses) = shared_cache.stats();
    assert_eq!((hits, misses), (2, 1));

    // LRU 淘汰后即使热缓存仍在，也必须降级为 Unavailable，严禁复活
    let report = mem.cleanup_attachments(0, &[]).await.unwrap();
    assert_eq!(report.deleted_attachments, 1);
    let mut req_after_lru = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs[0])],
    }]);
    hook_turn2
        .before_model(1, &mut req_after_lru)
        .await
        .unwrap();
    assert_eq!(
        req_after_lru.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image #1 | filename: wide.png | local image cleaned up or missing]".into()
        }]
    );

    // 底层原件字节丢失（引用行仍在）也必须走 Missing 降级，不得从缓存复活
    let recs_missing = seed_attachments(
        &mem,
        "s-missing-blob",
        vec![(
            "wide2.png",
            "image/png",
            encode_png_rgb(2200, 1100, 7, false),
        )],
    )
    .await;
    mem.clear_attachment_blobs_for_test();
    let hook_missing = ImageHydrationHook::with_caches(
        "s-missing-blob".into(),
        Arc::clone(&counting) as Arc<dyn Storage>,
        Some(true),
        None,
        Vec::new(),
        ProviderImageBudget::default(),
        Arc::clone(&shared_cache),
        Arc::new(TurnLocalImageSnapshots::new()),
    );
    let mut req_missing = bare_request(vec![Message {
        role: Role::User,
        content: vec![image_ref_block(&recs_missing[0])],
    }]);
    hook_missing
        .before_model(0, &mut req_missing)
        .await
        .unwrap();
    assert_eq!(
        req_missing.messages[0].content,
        vec![ContentBlock::Text {
            text: "[Image #1 | filename: wide2.png | local image cleaned up or missing]".into()
        }]
    );
}

#[tokio::test]
async fn local_file_turn_snapshot_locks_read_bytes_respects_policy_and_allows_cross_step_reread() {
    let dir = TempTestDir::new("local_snap");
    let shot_path = dir.path().join("shot.png");
    let v1_bytes = encode_png_rgb(40, 20, 1, false);
    let v2_bytes = encode_png_rgb(80, 60, 2, false);
    fs::write(&shot_path, &v1_bytes).unwrap();
    let canon_str = fs::canonicalize(&shot_path)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let snapshots = Arc::new(TurnLocalImageSnapshots::new());
    let shared_cache = Arc::new(OutboundImageCache::default());
    // 模拟 ReadTool 在 tu_1 读图瞬间同步记录 v1 快照
    snapshots.record_local_image(CapturedLocalImage {
        tool_use_id: "tu_1".into(),
        canonical_path: canon_str.clone(),
        display_path: "shot.png".into(),
        format: ImageFormat::Png,
        width: 40,
        height: 20,
        bytes: v1_bytes.clone(),
    });

    // 同一步后续工具立即覆写并删除磁盘原件
    fs::write(&shot_path, &v2_bytes).unwrap();
    fs::remove_file(&shot_path).unwrap();

    let hook = ImageHydrationHook::with_caches(
        "s-local-snap".into(),
        Arc::new(InMemoryStorage::new()) as Arc<dyn Storage>,
        Some(true),
        Some(dir.path().to_path_buf()),
        vec!["secrets/**".into()],
        ProviderImageBudget::default(),
        Arc::clone(&shared_cache),
        Arc::clone(&snapshots),
    );

    let make_tool_req = |tool_use_id: &str, path: &str, display_path: &str| {
        bare_request(vec![Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: tool_use_id.into(),
                content: vec![ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                    path: path.into(),
                    display_path: display_path.into(),
                    media_type: "image/png".into(),
                    width: 40,
                    height: 20,
                    byte_size: v1_bytes.len() as u64,
                })],
                is_error: false,
            }],
        }])
    };

    // 1) tu_1 即使磁盘文件已被改写/删除，仍水化为 v1 (40x20)
    let mut req_s1 = make_tool_req("tu_1", &canon_str, "shot.png");
    hook.before_model(1, &mut req_s1).await.unwrap();
    let ContentBlock::ToolResult { content, .. } = &req_s1.messages[0].content[0] else {
        panic!("expected tool result");
    };
    let ToolResultContent::Image(ImageSource::Base64 { data: b64_s1, .. }) = &content[0] else {
        panic!("tu_1 应命中读时快照，实际：{content:?}");
    };
    let info_s1 = inspect_image_bytes(&STANDARD.decode(b64_s1).unwrap()).unwrap();
    assert_eq!((info_s1.width, info_s1.height), (40, 20));

    // 2) 即使命中内存快照，相对受保护路径仍必须 fail-closed 拦截
    let mut req_secret = make_tool_req("tu_1", &canon_str, "secrets/shot.png");
    hook.before_model(1, &mut req_secret).await.unwrap();
    let ContentBlock::ToolResult { content, .. } = &req_secret.messages[0].content[0] else {
        panic!("expected tool result");
    };
    assert!(matches!(
        &content[0],
        ToolResultContent::Text(t) if t.contains("图片路径命中受保护路径规则")
    ));

    // 3) 跨步重新调用 read（新 tool_use_id = tu_2）时读取当前磁盘最新 v2 (80x60)
    fs::write(&shot_path, &v2_bytes).unwrap();
    let mut req_s2 = make_tool_req("tu_2", &canon_str, "shot.png");
    hook.before_model(2, &mut req_s2).await.unwrap();
    let ContentBlock::ToolResult { content, .. } = &req_s2.messages[0].content[0] else {
        panic!("expected tool result");
    };
    let ToolResultContent::Image(ImageSource::Base64 { data: b64_s2, .. }) = &content[0] else {
        panic!("tu_2 应读到新盘面，实际：{content:?}");
    };
    let info_s2 = inspect_image_bytes(&STANDARD.decode(b64_s2).unwrap()).unwrap();
    assert_eq!((info_s2.width, info_s2.height), (80, 60));

    // 4) tu_2 经首次懒读锁定后，后续同轮重试即使磁盘文件再被删除仍保持逐字节一致
    fs::remove_file(&shot_path).unwrap();
    let mut req_s2_retry = make_tool_req("tu_2", &canon_str, "shot.png");
    hook.before_model(2, &mut req_s2_retry).await.unwrap();
    let ContentBlock::ToolResult { content, .. } = &req_s2_retry.messages[0].content[0] else {
        panic!("expected tool result");
    };
    let ToolResultContent::Image(ImageSource::Base64 {
        data: b64_s2_retry, ..
    }) = &content[0]
    else {
        panic!("tu_2 同轮重试应命中已锁定快照");
    };
    assert_eq!(b64_s2_retry, b64_s2);
}

#[tokio::test]
async fn secondary_discrete_tiers_keep_earlier_history_byte_stable_as_new_images_arrive() {
    let mem = Arc::new(InMemoryStorage::new());
    let h1 = encode_png_rgb(1400, 1050, 11, true);
    let h2 = encode_png_rgb(1400, 1050, 22, true);
    let c1 = encode_png_rgb(1400, 1050, 33, true);
    let c2 = encode_png_rgb(1400, 1050, 44, true);
    let raw_b64 = base64_encoded_len(h1.len());
    let recs = seed_attachments(
        &mem,
        "s-tiers",
        vec![
            ("h1.png", "image/png", h1),
            ("h2.png", "image/png", h2),
            ("c1.png", "image/png", c1),
            ("c2.png", "image/png", c2),
        ],
    )
    .await;

    // 总预算允许 1 张全尺寸最新图 + 3 张 Tier1 二次压小图（每张 <= 512 KiB），但容不下 2 张全尺寸图。
    let budget = ProviderImageBudget {
        max_single_base64_bytes: raw_b64 + 64_000,
        max_total_base64_bytes: raw_b64 + 3 * (512 * 1024),
        ..ProviderImageBudget::default()
    };
    let shared_cache = Arc::new(OutboundImageCache::default());
    let make_hook = || {
        ImageHydrationHook::with_caches(
            "s-tiers".into(),
            Arc::clone(&mem) as Arc<dyn Storage>,
            Some(true),
            None,
            Vec::new(),
            budget,
            Arc::clone(&shared_cache),
            Arc::new(TurnLocalImageSnapshots::new()),
        )
    };

    // 轮次 A：[h1(p=0), h2(p=0), c1(p=2)] -> h1、h2 落入固定 Tier1
    let mut req_a = bare_request(vec![
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[0])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "a1".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[1])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "a2".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[2])],
        },
    ]);
    make_hook().before_model(0, &mut req_a).await.unwrap();
    let ContentBlock::Image {
        source: ImageSource::Base64 { data: h1_a, .. },
    } = &req_a.messages[0].content[1]
    else {
        panic!("轮次 A 的 h1 应保留在 Tier1");
    };
    let h1_info = inspect_image_bytes(&STANDARD.decode(h1_a).unwrap()).unwrap();
    assert!(h1_info.width <= 1024 && h1_info.height <= 1024);
    assert!(h1_a.len() <= 512 * 1024);

    // 轮次 B：追加新图 c2 -> 即使总超额与在场图数变化，h1 依然逐字节不变（命中 Tier1 缓存）
    let mut req_b = bare_request(vec![
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[0])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "a1".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[1])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "a2".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[2])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "a3".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[3])],
        },
    ]);
    make_hook().before_model(0, &mut req_b).await.unwrap();
    let ContentBlock::Image {
        source: ImageSource::Base64 { data: h1_b, .. },
    } = &req_b.messages[0].content[1]
    else {
        panic!("轮次 B 的 h1 应仍保留在 Tier1");
    };
    assert_eq!(
        h1_b, h1_a,
        "新图到达触发二次压小时，先前已落入 Tier1 的旧图 Base64 必须逐字节稳定"
    );

    // 极紧预算仅够容纳最新图 + 1 张 Tier2（<= 512px / <= 160 KiB）：验证第 2 离散档位生效
    let tier2_budget = ProviderImageBudget {
        max_single_base64_bytes: raw_b64 + 64_000,
        max_total_base64_bytes: raw_b64 + 170 * 1024,
        ..ProviderImageBudget::default()
    };
    let hook_t2 = ImageHydrationHook::with_caches(
        "s-tiers".into(),
        Arc::clone(&mem) as Arc<dyn Storage>,
        Some(true),
        None,
        Vec::new(),
        tier2_budget,
        Arc::clone(&shared_cache),
        Arc::new(TurnLocalImageSnapshots::new()),
    );
    let mut req_t2 = bare_request(vec![
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[0])],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: "ok".into() }],
        },
        Message {
            role: Role::User,
            content: vec![image_ref_block(&recs[2])],
        },
    ]);
    hook_t2.before_model(0, &mut req_t2).await.unwrap();
    let ContentBlock::Image {
        source: ImageSource::Base64 { data: h1_t2, .. },
    } = &req_t2.messages[0].content[1]
    else {
        panic!("Tier2 应保留旧图而非提前淘汰");
    };
    let t2_info = inspect_image_bytes(&STANDARD.decode(h1_t2).unwrap()).unwrap();
    assert!(t2_info.width <= 512 && t2_info.height <= 512);
    assert!(h1_t2.len() <= 160 * 1024);
}

#[test]
fn outbound_reencoding_is_byte_deterministic_and_strips_volatile_metadata_across_five_formats() {
    let cases: Vec<(&str, ImageFormat, Vec<u8>, bool, (u32, u32))> = vec![
        (
            "opaque-png-with-tIME",
            ImageFormat::Png,
            inject_png_volatile_chunks(&encode_png_rgb(2400, 1200, 5, false)),
            false,
            (2000, 1000),
        ),
        (
            "exif-rotated-jpeg",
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
            inject_png_volatile_chunks(&encode_png_rgba_transparent(2400, 1200)),
            false,
            (2000, 1000),
        ),
        (
            "animated-gif",
            ImageFormat::Gif,
            encode_animated_gif(64, 48),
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
