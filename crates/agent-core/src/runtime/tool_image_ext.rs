//! 工具返回内联 Base64 图片的安全校验、外置存储与降级占位辅助。

use crate::ir::{
    ImageFormat, ImageSource, MAX_IMAGE_FILE_BYTES, NewAttachment, ToolImageRef, ToolOutput,
    ToolResultContent, decode_base64_strict, inspect_image_bytes,
};
use crate::runtime::now_unix_ms;
use crate::spi::Storage;

async fn externalize_tool_image_item(
    storage: &dyn Storage,
    session_id: &str,
    tool_name: &str,
    tool_message_seq: u64,
    media_type: String,
    data: String,
) -> ToolResultContent {
    let max_b64_chars = MAX_IMAGE_FILE_BYTES.div_ceil(3) * 4 + 4;
    if data.len() > max_b64_chars {
        return ToolResultContent::Text(format!(
            "[image from tool {tool_name} | omitted: image exceeds {MAX_IMAGE_FILE_BYTES}B limit]"
        ));
    }
    let Ok(bytes) = decode_base64_strict(&data) else {
        return ToolResultContent::Text(format!(
            "[image from tool {tool_name} | omitted: invalid base64 payload]"
        ));
    };
    if bytes.len() > MAX_IMAGE_FILE_BYTES {
        return ToolResultContent::Text(format!(
            "[image from tool {tool_name} | omitted: image exceeds {MAX_IMAGE_FILE_BYTES}B limit]"
        ));
    }
    let Some(declared) = ImageFormat::from_media_type(&media_type) else {
        return ToolResultContent::Text(format!(
            "[image from tool {tool_name} | omitted: unsupported media type {media_type}]"
        ));
    };
    let Ok(inspected) = inspect_image_bytes(&bytes) else {
        return ToolResultContent::Text(format!(
            "[image from tool {tool_name} | omitted: invalid image bytes]"
        ));
    };
    if inspected.format != declared || inspected.width == 0 || inspected.height == 0 {
        return ToolResultContent::Text(format!(
            "[image from tool {tool_name} | omitted: image header mismatch or zero dimensions]"
        ));
    }

    let safe_tool: String = tool_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let filename_stem = if safe_tool.is_empty() {
        "tool"
    } else {
        &safe_tool
    };
    let new_att = NewAttachment {
        filename: format!("{filename_stem}.{}", inspected.format.extension()),
        media_type: inspected.format.media_type().to_owned(),
        bytes,
    };
    match storage
        .persist_tool_attachment(session_id, tool_message_seq, new_att, now_unix_ms())
        .await
    {
        Ok(rec) => ToolResultContent::ImageRef(ToolImageRef::Attachment {
            attachment_id: rec.id,
            media_type: rec.media_type,
            width: rec.width,
            height: rec.height,
            byte_size: rec.byte_size,
            source_label: Some(tool_name.to_owned()),
        }),
        Err(_) => ToolResultContent::Text(format!(
            "[image from tool {tool_name} | omitted: failed to externalize tool image]"
        )),
    }
}

/// 将 `ToolOutput` 中的内联 `Base64` 图片外置进统一存储或安全降级，确保绝不穿透至存储与 IPC。
pub(super) async fn externalize_tool_output(
    storage: &dyn Storage,
    session_id: &str,
    tool_name: &str,
    tool_message_seq: u64,
    mut output: ToolOutput,
) -> ToolOutput {
    if !output
        .content
        .iter()
        .any(|item| matches!(item, ToolResultContent::Image(ImageSource::Base64 { .. })))
    {
        return output;
    }
    let original = std::mem::take(&mut output.content);
    let mut next = Vec::with_capacity(original.len());
    for item in original {
        match item {
            ToolResultContent::Image(ImageSource::Base64 { media_type, data }) => {
                next.push(
                    externalize_tool_image_item(
                        storage,
                        session_id,
                        tool_name,
                        tool_message_seq,
                        media_type,
                        data,
                    )
                    .await,
                );
            }
            other => next.push(other),
        }
    }
    output.content = next;
    output
}
