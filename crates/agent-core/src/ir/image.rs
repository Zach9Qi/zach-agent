//! 纯 Rust 图片魔数与文件头尺寸校验、共享限制常量及文件名清洗原语（ADR-0030）。

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::ir::Role;
use crate::records::{AttachmentOrigin, NewAttachment, SessionAttachmentRecord, StoredMessage};
use crate::spi::AttachmentMessageBuilder;

/// 单张图片入库与工具读取最大字节数（5 MiB）。
pub const MAX_IMAGE_FILE_BYTES: usize = 5 * 1024 * 1024;
/// 单条消息最多附带图片数量。
pub const MAX_IMAGES_PER_MESSAGE: usize = 10;
/// 选图与拖放原生读取未缩放原图的最大字节数（20 MiB）。
pub const MAX_RAW_IMAGE_INTAKE_BYTES: usize = 20 * 1024 * 1024;
/// 清洗后附件文件名的最大字符数。
pub const MAX_ATTACHMENT_FILENAME_CHARS: usize = 128;
/// 全局活跃附件总存储默认配额上限（500 MiB）。
pub const MAX_TOTAL_ATTACHMENT_BYTES: u64 = 500 * 1024 * 1024;
/// 后端水化出站统一默认最大长边像素（兼容多图 >20 规则且避免 20<->21 阈值切换打穿 Prompt Cache）。
pub const DEFAULT_OUTBOUND_IMAGE_MAX_DIM: u32 = 2000;
/// 原始文件头允许的最大单边像素（防畸形头与解压缩炸弹）。
pub const MAX_IMAGE_RAW_DIMENSION: u32 = 32_768;
/// 原始文件头允许的最大总像素数（100 MP，防解压缩炸弹 OOM）。
pub const MAX_IMAGE_DECODE_PIXELS: u64 = 100_000_000;

/// 纯整数等比缩放至长边不超过 `max_edge`（四舍五入且最小保持 `1x1`）。
#[must_use]
pub fn scale_dimensions_to_max_edge(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    if width == 0 || height == 0 || max_edge == 0 {
        return (width, height);
    }
    let longest = width.max(height);
    if longest <= max_edge {
        return (width, height);
    }
    let num_w = u64::from(width) * u64::from(max_edge);
    let num_h = u64::from(height) * u64::from(max_edge);
    let denom = u64::from(longest);
    let scaled_w = ((num_w + denom / 2) / denom).max(1);
    let scaled_h = ((num_h + denom / 2) / denom).max(1);
    (
        u32::try_from(scaled_w).unwrap_or(max_edge),
        u32::try_from(scaled_h).unwrap_or(max_edge),
    )
}

/// 校验图片像素尺寸非零且未超过解压缩炸弹安全上限（单边 `<= 32_768`、总像素 `<= 100 MP`）。
pub fn check_image_pixel_bounds(width: u32, height: u32) -> Result<(), CoreError> {
    if width == 0 || height == 0 {
        return Err(invalid_image(format!(
            "图片尺寸必须大于 0（解析到 {width}x{height}）"
        )));
    }
    if width > MAX_IMAGE_RAW_DIMENSION || height > MAX_IMAGE_RAW_DIMENSION {
        return Err(invalid_image(format!(
            "图片单边像素超出安全上限 {MAX_IMAGE_RAW_DIMENSION}px（解析到 {width}x{height}）"
        )));
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > MAX_IMAGE_DECODE_PIXELS {
        return Err(invalid_image(format!(
            "图片总像素超出安全上限 {MAX_IMAGE_DECODE_PIXELS}（解析到 {width}x{height} = {pixels}）"
        )));
    }
    Ok(())
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// 受支持的光栅图片格式枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl ImageFormat {
    /// 规范 MIME 类型。
    #[must_use]
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }

    /// 规范磁盘文件扩展名（不含前导点）。
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
        }
    }

    /// 从 MIME 类型解析图片格式（仅允许四种受支持光栅图）。
    #[must_use]
    pub fn from_media_type(media_type: &str) -> Option<Self> {
        match media_type.trim().to_ascii_lowercase().as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" => Some(Self::Jpeg),
            "image/webp" => Some(Self::Webp),
            "image/gif" => Some(Self::Gif),
            _ => None,
        }
    }

    /// 从文件扩展名（不含前导点，大小写不敏感）解析图片格式。
    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.trim().to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            "gif" => Some(Self::Gif),
            _ => None,
        }
    }
}

/// 按内容寻址 `sha256` 加载的附件媒体类型与原始字节载荷（ADR-0031）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentBlob {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// 校验字符串是否为规范的 64 位小写十六进制 SHA-256 摘要。
#[must_use]
pub fn is_valid_sha256_hex(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 经二进制魔数与文件头校验提取的图片元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InspectedImage {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
}

/// 经入库校验并清洗文件名后的单条附件元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedAttachment {
    pub format: ImageFormat,
    pub filename: String,
    pub media_type: String,
    pub byte_size: u64,
    pub width: u32,
    pub height: u32,
}

/// 按魔数与文件头解析受支持图片格式及非零像素尺寸，不检查 5 MiB 落盘上限。
pub fn inspect_image_bytes(bytes: &[u8]) -> Result<InspectedImage, CoreError> {
    if bytes.is_empty() {
        return Err(invalid_image("图片内容不能为空"));
    }
    if bytes.starts_with(&PNG_SIGNATURE) {
        return parse_png(bytes);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        return parse_jpeg(bytes);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return parse_webp(bytes);
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return parse_gif(bytes);
    }
    Err(invalid_image(
        "不支持的图片格式或文件头魔数无效（仅支持 PNG/JPEG/WebP/GIF）",
    ))
}

/// 剥离路径前缀，移除控制字符与锚点保留字符 `[` `]` `|`，按 UTF-8 边界截断至 128 字符，空白回退 `image.<ext>`。
#[must_use]
pub fn sanitize_attachment_filename(raw: &str, fallback_ext: &str) -> String {
    let cleaned = clean_basename(raw);
    let truncated: String = cleaned
        .chars()
        .take(MAX_ATTACHMENT_FILENAME_CHARS)
        .collect();
    let final_name = truncated.trim();
    if final_name.is_empty() || final_name == "." || final_name == ".." {
        let ext = fallback_ext.trim().trim_start_matches('.');
        if ext.is_empty() {
            "image".to_owned()
        } else {
            format!("image.{ext}")
        }
    } else {
        final_name.to_owned()
    }
}

/// 校验单张待落盘附件的大小、魔数、非零尺寸、MIME 与扩展名一致性，并清洗文件名。
pub fn validate_new_attachment(
    attachment: &NewAttachment,
) -> Result<ValidatedAttachment, CoreError> {
    if attachment.bytes.len() > MAX_IMAGE_FILE_BYTES {
        return Err(invalid_image(format!(
            "单张图片不能超过 {MAX_IMAGE_FILE_BYTES} 字节（当前 {} 字节）",
            attachment.bytes.len()
        )));
    }
    let inspected = inspect_image_bytes(&attachment.bytes)?;
    let declared = ImageFormat::from_media_type(&attachment.media_type).ok_or_else(|| {
        invalid_image(format!("不支持的图片 MIME 类型: {}", attachment.media_type))
    })?;
    if declared != inspected.format {
        return Err(invalid_image(format!(
            "声明的 MIME 类型 `{}` 与实际图片格式 `{}` 不一致",
            attachment.media_type,
            inspected.format.media_type()
        )));
    }

    // 在 128 字符截断前核对清洗后基名扩展名，防止超长文件名丢失后缀或伪造扩展名绕过校验。
    let cleaned = clean_basename(&attachment.filename);
    if !cleaned.is_empty()
        && cleaned != "."
        && cleaned != ".."
        && let Some((_, ext)) = cleaned.rsplit_once('.')
        && ImageFormat::from_extension(ext) != Some(inspected.format)
    {
        return Err(invalid_image(format!(
            "附件扩展名 `.{ext}` 与实际图片格式 `{}` 不匹配",
            inspected.format.media_type()
        )));
    }

    let filename = sanitize_attachment_filename(&attachment.filename, inspected.format.extension());
    let byte_size =
        u64::try_from(attachment.bytes.len()).map_err(|_| invalid_image("图片字节长度超出范围"))?;
    Ok(ValidatedAttachment {
        format: inspected.format,
        filename,
        media_type: inspected.format.media_type().to_owned(),
        byte_size,
        width: inspected.width,
        height: inspected.height,
    })
}

/// 校验整批待落盘附件（含单消息最多 10 张上限）。
pub fn validate_new_attachments(
    attachments: &[NewAttachment],
) -> Result<Vec<ValidatedAttachment>, CoreError> {
    if attachments.len() > MAX_IMAGES_PER_MESSAGE {
        return Err(invalid_image(format!(
            "单条消息最多附带 {MAX_IMAGES_PER_MESSAGE} 张图片（当前 {} 张）",
            attachments.len()
        )));
    }
    attachments.iter().map(validate_new_attachment).collect()
}

/// 供 `Storage` 实现共用的附件记录与用户消息构造器，保证 SQLite 与内存实现编号、ID 与角色校验完全一致。
pub fn build_user_message_with_attachment_records(
    session_id: &str,
    next_seq: u64,
    base_seq_no: u32,
    created_at_ms: i64,
    validated: &[ValidatedAttachment],
    hashes: &[String],
    build_message: AttachmentMessageBuilder,
) -> Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError> {
    if validated.len() != hashes.len() {
        return Err(CoreError::Internal {
            message: "附件元数据与哈希数量不一致".into(),
        });
    }
    let mut records = Vec::with_capacity(validated.len());
    for (idx, (meta, sha256)) in validated.iter().zip(hashes.iter()).enumerate() {
        let offset = u32::try_from(idx + 1).map_err(|_| invalid_image("附件序号超出 u32 范围"))?;
        let seq_no = base_seq_no
            .checked_add(offset)
            .ok_or_else(|| invalid_image("会话附件序号溢出 u32"))?;
        records.push(SessionAttachmentRecord {
            id: format!("{session_id}:att:{seq_no}"),
            session_id: session_id.to_owned(),
            origin: AttachmentOrigin::User,
            seq_no: Some(seq_no),
            message_seq: next_seq,
            sha256: sha256.clone(),
            filename: meta.filename.clone(),
            media_type: meta.media_type.clone(),
            byte_size: meta.byte_size,
            width: meta.width,
            height: meta.height,
            created_at_ms,
        });
    }

    let message = build_message(&records);
    if message.role != Role::User {
        return Err(invalid_image(
            "persist_user_message_with_attachments 仅允许写入用户角色消息",
        ));
    }
    if super::message_contains_inline_base64(&message) {
        return Err(invalid_image(
            "persist_user_message_with_attachments 禁止持久化内联 Base64 图片载荷",
        ));
    }
    Ok((
        StoredMessage {
            id: format!("{session_id}:msg:{next_seq}"),
            session_id: session_id.to_owned(),
            seq: next_seq,
            message,
            created_at_ms,
        },
        records,
    ))
}

fn clean_basename(raw: &str) -> String {
    let basename = raw.rsplit(['/', '\\']).next().unwrap_or("");
    basename
        .chars()
        .filter(|&ch| !ch.is_control() && ch != '[' && ch != ']' && ch != '|')
        .collect::<String>()
        .trim()
        .to_owned()
}

fn invalid_image(message: impl Into<String>) -> CoreError {
    CoreError::InvalidInput {
        message: message.into(),
    }
}

fn nonzero_dimensions(
    format: ImageFormat,
    width: u32,
    height: u32,
) -> Result<InspectedImage, CoreError> {
    check_image_pixel_bounds(width, height).map_err(|err| match err {
        CoreError::InvalidInput { message } => {
            invalid_image(format!("{} {message}", format.media_type()))
        }
        other => other,
    })?;
    Ok(InspectedImage {
        format,
        width,
        height,
    })
}

fn parse_png(bytes: &[u8]) -> Result<InspectedImage, CoreError> {
    if bytes.len() < 29 {
        return Err(invalid_image("PNG 文件头长度不足"));
    }
    if u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) != 13
        || &bytes[12..16] != b"IHDR"
    {
        return Err(invalid_image("PNG 缺少合法 IHDR 区块"));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    nonzero_dimensions(ImageFormat::Png, width, height)
}

fn parse_gif(bytes: &[u8]) -> Result<InspectedImage, CoreError> {
    if bytes.len() < 13 {
        return Err(invalid_image("GIF 文件头长度不足"));
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    nonzero_dimensions(ImageFormat::Gif, width, height)
}

fn parse_jpeg(bytes: &[u8]) -> Result<InspectedImage, CoreError> {
    if bytes.len() < 4 || bytes[2] != 0xFF {
        return Err(invalid_image("JPEG 文件头格式无效"));
    }
    let mut i = 2usize;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            return Err(invalid_image("JPEG 标记流格式无效"));
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0x00 {
            return Err(invalid_image("JPEG 存在非法填充标记"));
        }
        if matches!(marker, 0xD9 | 0xDA) {
            break;
        }
        if matches!(marker, 0x01 | 0xD0..=0xD8) {
            continue;
        }
        if i + 2 > bytes.len() {
            return Err(invalid_image("JPEG 区块长度字段截断"));
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
        if seg_len < 2 || i.checked_add(seg_len).is_none_or(|end| end > bytes.len()) {
            return Err(invalid_image("JPEG 区块越界或截断"));
        }
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            if seg_len < 7 {
                return Err(invalid_image("JPEG SOF 帧头长度不足"));
            }
            let height = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            return nonzero_dimensions(ImageFormat::Jpeg, width, height);
        }
        i += seg_len;
    }
    Err(invalid_image("JPEG 缺少帧头 (SOF) 尺寸信息"))
}

fn parse_webp(bytes: &[u8]) -> Result<InspectedImage, CoreError> {
    if u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) < 4 {
        return Err(invalid_image("WebP RIFF 区块长度无效"));
    }
    let mut offset = 12usize;
    while offset.checked_add(8).is_some_and(|hdr| hdr <= bytes.len()) {
        let fourcc = &bytes[offset..offset + 4];
        let chunk_len = usize::try_from(u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]))
        .map_err(|_| invalid_image("WebP 区块过长"))?;
        let payload_start = offset + 8;
        let payload_end = payload_start
            .checked_add(chunk_len)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| invalid_image("WebP 区块数据越界或截断"))?;
        let payload = &bytes[payload_start..payload_end];

        match fourcc {
            b"VP8 " => {
                if payload.len() < 10 || payload[3..6] != [0x9D, 0x01, 0x2A] {
                    return Err(invalid_image("WebP VP8 帧头无效"));
                }
                let width = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
                let height = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
                return nonzero_dimensions(ImageFormat::Webp, width, height);
            }
            b"VP8L" => {
                if payload.len() < 5 || payload[0] != 0x2F {
                    return Err(invalid_image("WebP VP8L 帧头无效"));
                }
                let bits = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
                return nonzero_dimensions(
                    ImageFormat::Webp,
                    (bits & 0x3FFF) + 1,
                    ((bits >> 14) & 0x3FFF) + 1,
                );
            }
            b"VP8X" => {
                if payload.len() < 10 {
                    return Err(invalid_image("WebP VP8X 帧头长度不足"));
                }
                let width = (u32::from(payload[4])
                    | (u32::from(payload[5]) << 8)
                    | (u32::from(payload[6]) << 16))
                    + 1;
                let height = (u32::from(payload[7])
                    | (u32::from(payload[8]) << 8)
                    | (u32::from(payload[9]) << 16))
                    + 1;
                return nonzero_dimensions(ImageFormat::Webp, width, height);
            }
            _ => match payload_end.checked_add(chunk_len % 2) {
                Some(next) => offset = next,
                None => break,
            },
        }
    }
    Err(invalid_image("WebP 缺少图像头区块 (VP8/VP8L/VP8X)"))
}

const fn decode_base64_sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// 零依赖标准 Base64 严格解码器（RFC 4648 标准字母表、强制 4 字节对齐与规范零尾位填充）。
pub fn decode_base64_strict(input: &str) -> Result<Vec<u8>, CoreError> {
    let raw = input.as_bytes();
    if raw.is_empty() || !raw.len().is_multiple_of(4) {
        return Err(invalid_image("Base64 长度无效（为空或未按 4 字节对齐）"));
    }
    let (chunks, _) = raw.as_chunks::<4>();
    let chunk_count = chunks.len();
    let mut out = Vec::with_capacity(chunk_count * 3);
    for (idx, &[b0, b1, b2, b3]) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunk_count;
        if b0 == b'=' || b1 == b'=' || (b2 == b'=' && b3 != b'=') {
            return Err(invalid_image("Base64 填充符位置非法"));
        }
        if !is_last && (b2 == b'=' || b3 == b'=') {
            return Err(invalid_image("Base64 中间分组不得出现填充符"));
        }
        let v0 = decode_base64_sextet(b0).ok_or_else(|| invalid_image("Base64 包含非法字符"))?;
        let v1 = decode_base64_sextet(b1).ok_or_else(|| invalid_image("Base64 包含非法字符"))?;
        match (b2, b3) {
            (b'=', b'=') => {
                if (v1 & 0x0F) != 0 {
                    return Err(invalid_image("Base64 填充尾位非零"));
                }
                out.push((v0 << 2) | (v1 >> 4));
            }
            (c2, b'=') => {
                let v2 =
                    decode_base64_sextet(c2).ok_or_else(|| invalid_image("Base64 包含非法字符"))?;
                if (v2 & 0x03) != 0 {
                    return Err(invalid_image("Base64 填充尾位非零"));
                }
                out.push((v0 << 2) | (v1 >> 4));
                out.push((v1 << 4) | (v2 >> 2));
            }
            (c2, c3) => {
                let v2 =
                    decode_base64_sextet(c2).ok_or_else(|| invalid_image("Base64 包含非法字符"))?;
                let v3 =
                    decode_base64_sextet(c3).ok_or_else(|| invalid_image("Base64 包含非法字符"))?;
                out.push((v0 << 2) | (v1 >> 4));
                out.push((v1 << 4) | (v2 >> 2));
                out.push((v2 << 6) | v3);
            }
        }
    }
    Ok(out)
}

/// 零依赖标准 Base64 编码器（RFC 4648 标准字母表与规范 `=` 填充）。
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(char::from(TABLE[((triple >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((triple >> 12) & 0x3F) as usize]));
        out.push(if chunk.len() > 1 {
            char::from(TABLE[((triple >> 6) & 0x3F) as usize])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(TABLE[(triple & 0x3F) as usize])
        } else {
            '='
        });
    }
    out
}
