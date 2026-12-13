//! 步前确定性图片水化 Hook：覆盖用户上传图与工具返回图，展开原图或降级占位文本。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    AttachmentContent, BoxFuture, ContentBlock, CoreError, Hook, ImageSource, MAX_IMAGE_FILE_BYTES,
    Message, ModelRequest, Role, Storage, ToolImageRef, ToolResultContent,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::image_intake::read_verified_image_bytes;

enum CachedAttachment {
    Active {
        media_type: String,
        base64_data: String,
    },
    Unavailable,
}

fn tool_image_label(img_ref: &ToolImageRef) -> &str {
    match img_ref {
        ToolImageRef::LocalFile { display_path, .. } => display_path.as_str(),
        ToolImageRef::Attachment { source_label, .. } => {
            source_label.as_deref().unwrap_or("attachment")
        }
    }
}

/// 在每次 `ModelProvider::stream` 前将用户与工具图片引用确定性水化为模型输入，或按能力与可用性降级。
pub(super) struct ImageHydrationHook {
    session_id: String,
    storage: Arc<dyn Storage>,
    supports_vision: Option<bool>,
    workspace_root: Option<PathBuf>,
    protected_paths: Vec<String>,
}

impl ImageHydrationHook {
    pub(super) fn new(
        session_id: String,
        storage: Arc<dyn Storage>,
        supports_vision: Option<bool>,
        workspace_root: Option<PathBuf>,
        protected_paths: Vec<String>,
    ) -> Self {
        Self {
            session_id,
            storage,
            supports_vision,
            workspace_root,
            protected_paths,
        }
    }

    async fn resolve_attachment<'c>(
        &self,
        attachment_id: &str,
        cache: &'c mut HashMap<String, CachedAttachment>,
    ) -> Result<&'c CachedAttachment, CoreError> {
        if !cache.contains_key(attachment_id) {
            let loaded = self
                .storage
                .load_attachment(&self.session_id, attachment_id)
                .await?;
            let cached = match loaded {
                Some(AttachmentContent::Active { record, bytes }) => CachedAttachment::Active {
                    media_type: record.media_type,
                    base64_data: STANDARD.encode(&bytes),
                },
                Some(AttachmentContent::Missing { .. }) | None => CachedAttachment::Unavailable,
            };
            cache.insert(attachment_id.to_owned(), cached);
        }
        Ok(cache
            .get(attachment_id)
            .expect("attachment entry just inserted into local cache"))
    }

    async fn hydrate_user_message(
        &self,
        msg: &mut Message,
        cache: &mut HashMap<String, CachedAttachment>,
    ) -> Result<(), CoreError> {
        let non_vision = self.supports_vision == Some(false);
        let needs_rewrite = msg.content.iter().any(|block| {
            matches!(block, ContentBlock::ImageRef { .. })
                || (non_vision && matches!(block, ContentBlock::Image { .. }))
        });
        if !needs_rewrite {
            return Ok(());
        }

        let original = std::mem::take(&mut msg.content);
        let mut hydrated = Vec::with_capacity(original.len().saturating_mul(2));
        for block in original {
            match block {
                ContentBlock::Image { .. } if non_vision => {
                    hydrated.push(ContentBlock::Text {
                        text: "[image | omitted: active model does not support vision]".to_owned(),
                    });
                }
                ContentBlock::ImageRef {
                    attachment_id,
                    seq_no,
                    filename,
                    reattached,
                    ..
                } => {
                    if non_vision {
                        hydrated.push(ContentBlock::Text {
                            text: format!(
                                "[Image #{seq_no} | filename: {filename} | omitted: active model does not support vision]"
                            ),
                        });
                        continue;
                    }
                    match self.resolve_attachment(&attachment_id, cache).await? {
                        CachedAttachment::Active {
                            media_type,
                            base64_data,
                        } => {
                            let anchor = if reattached {
                                format!("[Re-attached Image #{seq_no} | filename: {filename}]")
                            } else {
                                format!("[Image #{seq_no} | filename: {filename}]")
                            };
                            hydrated.push(ContentBlock::Text { text: anchor });
                            hydrated.push(ContentBlock::Image {
                                source: ImageSource::Base64 {
                                    media_type: media_type.clone(),
                                    data: base64_data.clone(),
                                },
                            });
                        }
                        CachedAttachment::Unavailable => {
                            hydrated.push(ContentBlock::Text {
                                text: format!(
                                    "[Image #{seq_no} | filename: {filename} | local image cleaned up or missing]"
                                ),
                            });
                        }
                    }
                }
                other => hydrated.push(other),
            }
        }
        msg.content = hydrated;
        Ok(())
    }

    async fn hydrate_tool_image_ref(
        &self,
        img_ref: ToolImageRef,
        cache: &mut HashMap<String, CachedAttachment>,
    ) -> Result<ToolResultContent, CoreError> {
        if self.supports_vision == Some(false) {
            return Ok(ToolResultContent::Text(format!(
                "[image {} | omitted: active model does not support vision]",
                tool_image_label(&img_ref)
            )));
        }
        match img_ref {
            ToolImageRef::LocalFile {
                path, display_path, ..
            } => Ok(
                match read_verified_image_bytes(
                    &path,
                    &self.protected_paths,
                    self.workspace_root.as_deref(),
                    Some(&display_path),
                    MAX_IMAGE_FILE_BYTES,
                ) {
                    Ok(safe) => ToolResultContent::Image(ImageSource::Base64 {
                        media_type: safe.format.media_type().to_owned(),
                        data: STANDARD.encode(&safe.bytes),
                    }),
                    Err(reason) => ToolResultContent::Text(format!(
                        "[image {display_path} | local image cleaned up or missing ({reason})]"
                    )),
                },
            ),
            ToolImageRef::Attachment {
                attachment_id,
                source_label,
                ..
            } => match self.resolve_attachment(&attachment_id, cache).await? {
                CachedAttachment::Active {
                    media_type,
                    base64_data,
                } => Ok(ToolResultContent::Image(ImageSource::Base64 {
                    media_type: media_type.clone(),
                    data: base64_data.clone(),
                })),
                CachedAttachment::Unavailable => Ok(ToolResultContent::Text(format!(
                    "[image {} | local image cleaned up or missing]",
                    source_label.as_deref().unwrap_or("attachment")
                ))),
            },
        }
    }

    async fn hydrate_tool_message(
        &self,
        msg: &mut Message,
        cache: &mut HashMap<String, CachedAttachment>,
    ) -> Result<(), CoreError> {
        let non_vision = self.supports_vision == Some(false);
        let needs_rewrite = msg.content.iter().any(|block| {
            matches!(
                block,
                ContentBlock::ToolResult { content, .. }
                    if content.iter().any(|item| {
                        matches!(item, ToolResultContent::ImageRef(_))
                            || (non_vision && matches!(item, ToolResultContent::Image(_)))
                    })
            )
        });
        if !needs_rewrite {
            return Ok(());
        }

        for block in &mut msg.content {
            let ContentBlock::ToolResult { content, .. } = block else {
                continue;
            };
            let original = std::mem::take(content);
            let mut hydrated = Vec::with_capacity(original.len());
            for item in original {
                match item {
                    ToolResultContent::ImageRef(img_ref) => {
                        hydrated.push(self.hydrate_tool_image_ref(img_ref, cache).await?);
                    }
                    ToolResultContent::Image(_) if non_vision => {
                        hydrated.push(ToolResultContent::Text(
                            "[image | omitted: active model does not support vision]".to_owned(),
                        ));
                    }
                    other => hydrated.push(other),
                }
            }
            *content = hydrated;
        }
        Ok(())
    }
}

impl Hook for ImageHydrationHook {
    fn before_model<'a>(
        &'a self,
        _step: u32,
        request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let mut cache: HashMap<String, CachedAttachment> = HashMap::new();
            for msg in &mut request.messages {
                match msg.role {
                    Role::User => self.hydrate_user_message(msg, &mut cache).await?,
                    Role::Tool => self.hydrate_tool_message(msg, &mut cache).await?,
                    Role::Assistant => {}
                }
            }
            Ok(())
        })
    }
}
