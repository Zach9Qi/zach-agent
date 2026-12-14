use std::path::Path;

use agent_core::{
    ImageFormat, MAX_USER_IMAGE_BYTES, NewAttachment, ValidatedAttachment, is_valid_sha256_hex,
    validate_new_user_attachment,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::dto::{ImageAttachmentInput, IpcError, to_ipc_error};

use super::ChatRuntime;
use super::image_prepare::decode_raster_image_with_orientation;

const MAX_SUGGESTED_STEM_BYTES: usize = 120;
const FALLBACK_IMAGE_STEM: &str = "image";

/// 经过大小、魔数、尺寸与 MIME 一致性校验的原始图片字节及元信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedImageBytes {
    pub format: ImageFormat,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// 经方向校正与安全解码后的 RGBA8 像素数据（供桌面剪贴板写入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedRgbaImage {
    pub width: usize,
    pub height: usize,
    pub rgba_bytes: Vec<u8>,
}

/// 解码并校验内联 Base64 图片入参，统一供发送消息与图片导出链路复用。
pub(crate) fn decode_and_validate_inline_attachment(
    media_type: &str,
    base64_data: &str,
) -> Result<(NewAttachment, ValidatedAttachment), IpcError> {
    let trimmed = base64_data.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_USER_IMAGE_BYTES.saturating_mul(2) {
        return Err(IpcError::invalid_input(
            "图片 Base64 数据为空或超出大小限制",
        ));
    }
    let bytes = STANDARD
        .decode(trimmed)
        .map_err(|_| IpcError::invalid_input("图片 Base64 编码格式无效"))?;
    let mut attachment = NewAttachment {
        media_type: media_type.to_owned(),
        bytes,
    };
    let validated = validate_new_user_attachment(&attachment).map_err(|err| to_ipc_error(&err))?;
    attachment.media_type = validated.media_type.clone();
    Ok((attachment, validated))
}

impl ChatRuntime {
    /// 按受控图片源读取并校验未重编码的图片原字节与实际格式。
    pub async fn load_verified_attachment(
        &self,
        source: &ImageAttachmentInput,
    ) -> Result<ValidatedImageBytes, IpcError> {
        match source {
            ImageAttachmentInput::BlobRef { sha256 } => {
                if !is_valid_sha256_hex(sha256) {
                    return Err(IpcError::invalid_input("图片附件引用 SHA-256 格式无效"));
                }
                let blob = self
                    .storage()
                    .load_attachment_blob(sha256)
                    .await
                    .map_err(|err| to_ipc_error(&err))?
                    .ok_or_else(|| IpcError::invalid_input("图片附件不存在或已被清理"))?;
                let attachment = NewAttachment {
                    media_type: blob.media_type,
                    bytes: blob.bytes,
                };
                let validated =
                    validate_new_user_attachment(&attachment).map_err(|err| to_ipc_error(&err))?;
                Ok(ValidatedImageBytes {
                    format: validated.format,
                    media_type: validated.media_type,
                    bytes: attachment.bytes,
                })
            }
            ImageAttachmentInput::Inline {
                media_type,
                base64_data,
            } => {
                let (attachment, validated) =
                    decode_and_validate_inline_attachment(media_type, base64_data)?;
                Ok(ValidatedImageBytes {
                    format: validated.format,
                    media_type: validated.media_type,
                    bytes: attachment.bytes,
                })
            }
        }
    }

    /// 加载校验图片原件并在阻塞线程池中完成 RGBA8 解码、EXIF 方向校正与动图首帧抽取。
    pub async fn decode_attachment_for_clipboard(
        &self,
        source: &ImageAttachmentInput,
    ) -> Result<DecodedRgbaImage, IpcError> {
        let verified = self.load_verified_attachment(source).await?;
        tokio::task::spawn_blocking(move || {
            let img = decode_raster_image_with_orientation(&verified.bytes, verified.format)
                .map_err(|err| IpcError::invalid_input(format!("图片像素解码失败：{err}")))?;
            let rgba = img.into_rgba8();
            let width = usize::try_from(rgba.width())
                .map_err(|_| IpcError::invalid_input("图片宽度超出平台表示范围"))?;
            let height = usize::try_from(rgba.height())
                .map_err(|_| IpcError::invalid_input("图片高度超出平台表示范围"))?;
            Ok(DecodedRgbaImage {
                width,
                height,
                rgba_bytes: rgba.into_raw(),
            })
        })
        .await
        .map_err(|err| IpcError::internal_error(format!("图片解码后台任务失败：{err}")))?
    }
}

fn is_forbidden_filename_char(ch: char) -> bool {
    ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

fn is_windows_reserved_device_name(stem: &str) -> bool {
    let head = stem.split('.').next().unwrap_or(stem);
    let upper = head.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = 0;
    for (idx, ch) in input.char_indices() {
        let next = idx + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    &input[..end]
}

/// 清洗保存对话框建议文件名主干：剥离目录与旧扩展名、过滤非法字符与 Windows 保留名，空回退 `image`。
#[must_use]
pub fn sanitize_suggested_image_stem(suggested_name: Option<&str>) -> String {
    let Some(raw) = suggested_name else {
        return FALLBACK_IMAGE_STEM.to_owned();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return FALLBACK_IMAGE_STEM.to_owned();
    }
    let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    let stem_raw = Path::new(leaf)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(leaf);
    let filtered: String = stem_raw
        .chars()
        .filter(|ch| !is_forbidden_filename_char(*ch))
        .collect();
    let trimmed_stem = filtered.trim_matches(|ch: char| ch.is_whitespace() || ch == '.');
    let bounded = truncate_utf8_bytes(trimmed_stem, MAX_SUGGESTED_STEM_BYTES)
        .trim_matches(|ch: char| ch.is_whitespace() || ch == '.');
    if bounded.is_empty() {
        return FALLBACK_IMAGE_STEM.to_owned();
    }
    if is_windows_reserved_device_name(bounded) {
        return format!("_{bounded}");
    }
    bounded.to_owned()
}

/// 按安全主干与真实魔数识别的图片格式拼装默认保存文件名。
#[must_use]
pub fn build_suggested_image_filename(suggested_name: Option<&str>, format: ImageFormat) -> String {
    let stem = sanitize_suggested_image_stem(suggested_name);
    format!("{stem}.{}", format.extension())
}
