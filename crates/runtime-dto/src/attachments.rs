//! 图片附件及安全本地选图/拖放推送 DTO（契约见 ADR-0031）。

use std::fmt;

use agent_core::SessionAttachmentRecord;
use serde::{Deserialize, Serialize};

/// 单张随用户消息上传的图片附件入参；手写 `Debug` 脱敏 `Inline.base64_data`。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub enum ImageAttachmentInput {
    BlobRef {
        sha256: String,
    },
    Inline {
        media_type: String,
        base64_data: String,
    },
}

impl fmt::Debug for ImageAttachmentInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlobRef { sha256 } => f.debug_struct("BlobRef").field("sha256", sha256).finish(),
            Self::Inline { media_type, .. } => f
                .debug_struct("Inline")
                .field("media_type", media_type)
                .field("base64_data", &"[REDACTED]")
                .finish(),
        }
    }
}

/// 持久化会话图片附件元数据 DTO（不含原图字节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SessionAttachmentDto {
    pub sha256: String,
    pub media_type: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub byte_size: u64,
    pub width: u32,
    pub height: u32,
}

impl From<&SessionAttachmentRecord> for SessionAttachmentDto {
    fn from(record: &SessionAttachmentRecord) -> Self {
        Self {
            sha256: record.sha256.clone(),
            media_type: record.media_type.clone(),
            byte_size: record.byte_size,
            width: record.width,
            height: record.height,
        }
    }
}

impl From<SessionAttachmentRecord> for SessionAttachmentDto {
    fn from(record: SessionAttachmentRecord) -> Self {
        Self::from(&record)
    }
}

/// `pick_image_files` 入参；`maxCount` 缺省由运行期取 `MAX_IMAGES_PER_MESSAGE`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct PickImageFilesInput {
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub max_count: Option<u32>,
}

/// 经宿主安全校验并预暂存落盘的单张候选图片轻量元数据（无 Base64）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct PickedImageFileDto {
    pub sha256: String,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub byte_size: u64,
}

/// `pick_image_files` 返回结果；`errors` 为空时省略序列化。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct PickedImageFilesDto {
    pub files: Vec<PickedImageFileDto>,
    pub rejected_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(optional, as = "Option<Vec<String>>"))]
    pub errors: Vec<String>,
}

/// `read_image_files` 入参；按本地路径读取拖放或选中的候选图片并执行安全校验。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct ReadImageFilesInput {
    pub paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub max_count: Option<u32>,
}

/// `copy_image` 入参；复用受控 `ImageAttachmentInput`（`BlobRef` 或 `Inline`），`Debug` 自动脱敏。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct CopyImageInput {
    pub source: ImageAttachmentInput,
}

/// `save_image` 入参；支持 `BlobRef` / `Inline` 图片源与可选建议文件名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SaveImageInput {
    pub source: ImageAttachmentInput,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
    pub suggested_name: Option<String>,
}

/// `save_image` 确认回执（用户取消保存框返回 `{ saved: false }`，不泄露宿主机路径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "chat/")
)]
pub struct SaveImageAck {
    pub saved: bool,
}
