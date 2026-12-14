//! 服务端出站图片预算、安全缩放、EXIF 方向校正与动图 GIF 首帧静态化（T-133 / ADR-0030）。
//!
//! 仅运行在 `agent-runtime`（严禁进入 `agent-core`），所有变换均在内存完成，绝不改写工作区文件或 SQLite 原件。

use std::io::Cursor;
use std::sync::Arc;

use agent_core::{
    ImageFormat, MAX_IMAGE_RAW_DIMENSION, MAX_OUTBOUND_IMAGE_BYTES, ProtocolKind,
    check_image_pixel_bounds, outbound_image_max_edge, scale_dimensions_to_max_edge,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::gif::GifDecoder;
use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageReader, Limits, Rgb, RgbImage};

use crate::dto::ProviderPresetIdDto;

const MIN_STEPDOWN_EDGE: u32 = 256;
const MAX_STEPDOWN_ROUNDS: usize = 4;
const MAX_DECODE_ALLOC_BYTES: u64 = 512 * 1024 * 1024;

/// 按连接（预设 + 协议 + 模型）解析的出站图片单图与整请求预算（ADR-0031）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProviderImageBudget {
    /// 单张图片 Base64 编码后允许的最大字节数。
    pub max_single_base64_bytes: usize,
    /// 单次模型请求允许携带的最大图片张数。
    pub max_images_per_request: usize,
    /// 单次模型请求所有图片 Base64 总字节上限。
    pub max_total_base64_bytes: usize,
    /// 按协议与模型解析的出站最大长边像素（未知模型保守回退 `2000`）。
    pub default_max_edge: u32,
}

impl Default for ProviderImageBudget {
    fn default() -> Self {
        Self::for_connection(
            ProviderPresetIdDto::Anthropic,
            ProtocolKind::AnthropicMessages,
            "",
        )
    }
}

impl ProviderImageBudget {
    /// 按连接预设、协议与当前模型解析图片预算与出站长边上限。
    #[must_use]
    pub(crate) fn for_connection(
        preset: ProviderPresetIdDto,
        protocol: ProtocolKind,
        model: &str,
    ) -> Self {
        let max_outbound_base64_cap = base64_encoded_len(MAX_OUTBOUND_IMAGE_BYTES);
        let (max_single_base64_bytes, max_images_per_request, max_total_base64_bytes) =
            match (preset, protocol) {
                (ProviderPresetIdDto::Anthropic, ProtocolKind::AnthropicMessages) => {
                    (10_000_000, 100, 64_000_000)
                }
                (ProviderPresetIdDto::Custom, ProtocolKind::AnthropicMessages)
                | (ProviderPresetIdDto::Zhipu, _) => (5_000_000, 20, 20_000_000),
                (ProviderPresetIdDto::Dashscope, _) => (10_000_000, 50, 32_000_000),
                _ => (20_000_000, 50, 32_000_000),
            };
        Self {
            max_single_base64_bytes: max_single_base64_bytes.min(max_outbound_base64_cap),
            max_images_per_request,
            max_total_base64_bytes,
            default_max_edge: outbound_image_max_edge(protocol, model),
        }
    }
}

/// 经出站准备后的单张图片载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreparedOutboundImage {
    pub media_type: String,
    pub base64_data: String,
    pub width: u32,
    pub height: u32,
    pub animated_gif_extracted: bool,
}

/// 计算原始字节经标准 Base64 编码后的字节数（纯整数）。
#[must_use]
pub(crate) const fn base64_encoded_len(raw_len: usize) -> usize {
    raw_len.div_ceil(3).saturating_mul(4)
}

pub(crate) fn image_decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_RAW_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_RAW_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    limits
}

pub(crate) fn to_image_crate_format(format: ImageFormat) -> image::ImageFormat {
    match format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Webp => image::ImageFormat::WebP,
        ImageFormat::Gif => image::ImageFormat::Gif,
    }
}

/// 按既定内存与尺寸上限解码光栅图像，并修正 EXIF 方向（动图仅取首帧）。
pub(crate) fn decode_raster_image_with_orientation(
    bytes: &[u8],
    format: ImageFormat,
) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), to_image_crate_format(format));
    reader.limits(image_decode_limits());
    let mut decoder = reader
        .into_decoder()
        .map_err(|err| format!("failed to initialize image decoder: {err}"))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .map_err(|err| format!("failed to decode image pixels: {err}"))?;
    if orientation != Orientation::NoTransforms {
        img.apply_orientation(orientation);
    }
    Ok(img)
}

fn jpeg_has_non_identity_orientation(bytes: &[u8]) -> bool {
    JpegDecoder::new(Cursor::new(bytes))
        .and_then(|mut dec| dec.orientation())
        .is_ok_and(|orientation| orientation != Orientation::NoTransforms)
}

fn skip_gif_sub_blocks(bytes: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let sub_len = usize::from(*bytes.get(pos)?);
        pos += 1;
        if sub_len == 0 {
            return Some(pos);
        }
        pos = pos.checked_add(sub_len)?;
        if pos > bytes.len() {
            return None;
        }
    }
}

/// 零像素解码探测 GIF 是否包含多帧（返回 `Some(false)` 表示确认为单帧静态 GIF）。
fn gif_has_multiple_frames(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 13 || (&bytes[0..6] != b"GIF87a" && &bytes[0..6] != b"GIF89a") {
        return None;
    }
    let gct_packed = bytes[10];
    let mut pos = 13usize;
    if (gct_packed & 0x80) != 0 {
        let gct_len = 3usize << (usize::from(gct_packed & 0x07) + 1);
        pos = pos.checked_add(gct_len)?;
        if pos > bytes.len() {
            return None;
        }
    }
    let mut image_count = 0usize;
    while let Some(&marker) = bytes.get(pos) {
        match marker {
            0x3B => return Some(image_count > 1),
            0x21 => {
                // 扩展块：0x21 + label(1B) + sub-blocks
                pos = pos.checked_add(2)?;
                pos = skip_gif_sub_blocks(bytes, pos)?;
            }
            0x2C => {
                image_count += 1;
                if image_count > 1 {
                    return Some(true);
                }
                let lct_packed = *bytes.get(pos + 9)?;
                pos += 10;
                if (lct_packed & 0x80) != 0 {
                    let lct_len = 3usize << (usize::from(lct_packed & 0x07) + 1);
                    pos = pos.checked_add(lct_len)?;
                    if pos > bytes.len() {
                        return None;
                    }
                }
                // 跳过 LZW 最小码长字节及图像数据子块
                let _min_code_size = *bytes.get(pos)?;
                pos += 1;
                pos = skip_gif_sub_blocks(bytes, pos)?;
            }
            _ => return None,
        }
    }
    None
}

/// 估算原始字节长度是否同时满足默认 5 MiB 发送上限与当前协议 Base64 字节上限（消除 1 字节对齐余数漏洞）。
#[must_use]
const fn within_outbound_size_budget(raw_len: usize, max_base64_bytes: usize) -> bool {
    raw_len <= MAX_OUTBOUND_IMAGE_BYTES && base64_encoded_len(raw_len) <= max_base64_bytes
}

/// 判断是否需要脱离零解码直通路径进入光栅变换/GIF 帧提取。
#[must_use]
pub(crate) fn needs_raster_preparation(
    bytes: &[u8],
    format: ImageFormat,
    width: u32,
    height: u32,
    max_edge: u32,
    max_base64_bytes: usize,
) -> bool {
    if format == ImageFormat::Gif && gif_has_multiple_frames(bytes) != Some(false) {
        return true;
    }
    if width > max_edge || height > max_edge {
        return true;
    }
    if !within_outbound_size_budget(bytes.len(), max_base64_bytes) {
        return true;
    }
    format == ImageFormat::Jpeg && jpeg_has_non_identity_orientation(bytes)
}

fn has_real_transparency(img: &DynamicImage) -> bool {
    if !img.color().has_alpha() {
        return false;
    }
    match img {
        DynamicImage::ImageRgba8(buf) => buf.pixels().any(|p| p.0[3] < 255),
        DynamicImage::ImageLumaA8(buf) => buf.pixels().any(|p| p.0[1] < 255),
        _ => img.to_rgba8().pixels().any(|p| p.0[3] < 255),
    }
}

fn flatten_alpha_onto_white(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = u16::from(px.0[3]);
        let inv = 255u16 - a;
        let r = ((u16::from(px.0[0]) * a + 255 * inv + 127) / 255) as u8;
        let g = ((u16::from(px.0[1]) * a + 255 * inv + 127) / 255) as u8;
        let b = ((u16::from(px.0[2]) * a + 255 * inv + 127) / 255) as u8;
        rgb.put_pixel(x, y, Rgb([r, g, b]));
    }
    rgb
}

fn encode_jpeg(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode_image(rgb)
        .map_err(|err| format!("failed to encode JPEG: {err}"))?;
    Ok(buf)
}

fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
        .map_err(|err| format!("failed to encode PNG: {err}"))?;
    Ok(buf)
}

fn resize_if_needed(img: DynamicImage, max_edge: u32) -> DynamicImage {
    let (w, h) = (img.width(), img.height());
    let (tw, th) = scale_dimensions_to_max_edge(w, h, max_edge);
    if tw == w && th == h {
        img
    } else {
        img.resize_exact(tw, th, FilterType::Triangle)
    }
}

fn step_down_edge(current_max_edge: u32) -> Option<u32> {
    if current_max_edge <= MIN_STEPDOWN_EDGE {
        return None;
    }
    let next = ((u64::from(current_max_edge) * 3) / 4) as u32;
    let clamped = next.max(MIN_STEPDOWN_EDGE);
    (clamped < current_max_edge).then_some(clamped)
}

fn encode_within_budget(
    mut img: DynamicImage,
    max_edge: u32,
    max_base64_bytes: usize,
    animated_gif_extracted: bool,
) -> Result<PreparedOutboundImage, String> {
    img = resize_if_needed(img, max_edge);
    let transparent = has_real_transparency(&img);

    if !transparent {
        let mut current = img;
        for round in 0..=MAX_STEPDOWN_ROUNDS {
            let rgb = current.to_rgb8();
            let qualities: &[u8] = if round == 0 {
                &[88, 78, 65]
            } else {
                &[78, 65, 55]
            };
            for &q in qualities {
                let encoded = encode_jpeg(&rgb, q)?;
                if within_outbound_size_budget(encoded.len(), max_base64_bytes) {
                    return Ok(PreparedOutboundImage {
                        media_type: ImageFormat::Jpeg.media_type().to_owned(),
                        base64_data: STANDARD.encode(&encoded),
                        width: current.width(),
                        height: current.height(),
                        animated_gif_extracted,
                    });
                }
            }
            let Some(next_edge) = step_down_edge(current.width().max(current.height())) else {
                break;
            };
            current = resize_if_needed(current, next_edge);
        }
        return Err(format!(
            "image exceeds provider Base64 size limit ({max_base64_bytes}B) after JPEG compression"
        ));
    }

    // 含真实透明通道：优先 PNG + 分辨率阶梯；若仍超限，铺白底转 JPEG 兜底。
    let mut current = img;
    for _ in 0..=MAX_STEPDOWN_ROUNDS {
        let encoded = encode_png(&current)?;
        if within_outbound_size_budget(encoded.len(), max_base64_bytes) {
            return Ok(PreparedOutboundImage {
                media_type: ImageFormat::Png.media_type().to_owned(),
                base64_data: STANDARD.encode(&encoded),
                width: current.width(),
                height: current.height(),
                animated_gif_extracted,
            });
        }
        let Some(next_edge) = step_down_edge(current.width().max(current.height())) else {
            break;
        };
        current = resize_if_needed(current, next_edge);
    }

    let flattened = flatten_alpha_onto_white(&current);
    for q in [78u8, 65, 55] {
        let encoded = encode_jpeg(&flattened, q)?;
        if within_outbound_size_budget(encoded.len(), max_base64_bytes) {
            return Ok(PreparedOutboundImage {
                media_type: ImageFormat::Jpeg.media_type().to_owned(),
                base64_data: STANDARD.encode(&encoded),
                width: current.width(),
                height: current.height(),
                animated_gif_extracted,
            });
        }
    }
    Err(format!(
        "transparent image exceeds provider Base64 size limit ({max_base64_bytes}B) after compression"
    ))
}

fn prepare_gif(
    bytes: &[u8],
    width: u32,
    height: u32,
    max_edge: u32,
    max_base64_bytes: usize,
) -> Result<PreparedOutboundImage, String> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes))
        .map_err(|err| format!("failed to decode GIF: {err}"))?;
    decoder
        .set_limits(image_decode_limits())
        .map_err(|err| format!("GIF exceeds decode limits: {err}"))?;
    let mut frames = decoder.into_frames();
    let first_frame = match frames.next() {
        Some(Ok(frame)) => frame,
        Some(Err(err)) => return Err(format!("failed to decode first GIF frame: {err}")),
        None => return Err("GIF contains no frames".to_owned()),
    };
    let is_animated = frames.next().is_some();

    if !is_animated
        && width <= max_edge
        && height <= max_edge
        && within_outbound_size_budget(bytes.len(), max_base64_bytes)
    {
        return Ok(PreparedOutboundImage {
            media_type: ImageFormat::Gif.media_type().to_owned(),
            base64_data: STANDARD.encode(bytes),
            width,
            height,
            animated_gif_extracted: false,
        });
    }

    let img = DynamicImage::ImageRgba8(first_frame.into_buffer());
    encode_within_budget(img, max_edge, max_base64_bytes, is_animated)
}

/// 同步准备单张出站图片：先防解压缩炸弹，再走零解码直通或内存缩放/EXIF 校正/GIF 首帧静态化。
pub(crate) fn prepare_outbound_image(
    bytes: &[u8],
    format: ImageFormat,
    width: u32,
    height: u32,
    max_edge: u32,
    max_base64_bytes: usize,
) -> Result<PreparedOutboundImage, String> {
    check_image_pixel_bounds(width, height).map_err(|err| err.to_string())?;
    if !needs_raster_preparation(bytes, format, width, height, max_edge, max_base64_bytes) {
        return Ok(PreparedOutboundImage {
            media_type: format.media_type().to_owned(),
            base64_data: STANDARD.encode(bytes),
            width,
            height,
            animated_gif_extracted: false,
        });
    }
    if format == ImageFormat::Gif {
        return prepare_gif(bytes, width, height, max_edge, max_base64_bytes);
    }

    let img = decode_raster_image_with_orientation(bytes, format)?;
    encode_within_budget(img, max_edge, max_base64_bytes, false)
}

/// 在合规直通路径同步完成，仅需光栅重编时卸载到阻塞线程池，避免阻塞 Tokio 异步调度器。
pub(crate) async fn prepare_image_off_executor(
    bytes: Arc<Vec<u8>>,
    format: ImageFormat,
    width: u32,
    height: u32,
    max_edge: u32,
    max_base64_bytes: usize,
) -> Result<PreparedOutboundImage, String> {
    if !needs_raster_preparation(&bytes, format, width, height, max_edge, max_base64_bytes) {
        return prepare_outbound_image(&bytes, format, width, height, max_edge, max_base64_bytes);
    }
    tokio::task::spawn_blocking(move || {
        prepare_outbound_image(&bytes, format, width, height, max_edge, max_base64_bytes)
    })
    .await
    .map_err(|err| format!("image preparation task failed: {err}"))?
}
