//! 步前确定性图片锚点水化 Hook：按槽位序将 `ImageRef` 展开为交错文本锚点与图片块，或降级占位文本。

use std::collections::HashMap;
use std::sync::Arc;

use agent_core::{
    AttachmentContent, BoxFuture, ContentBlock, CoreError, Hook, ImageSource, ModelRequest, Role,
    Storage,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

enum CachedAttachment {
    Active {
        media_type: String,
        base64_data: String,
    },
    Unavailable,
}

/// 在每次 `ModelProvider::stream` 前将活跃窗口内用户消息中的 `ContentBlock::ImageRef` 确定性水化为模型输入。
pub(super) struct ImageHydrationHook {
    session_id: String,
    storage: Arc<dyn Storage>,
    supports_vision: Option<bool>,
}

impl ImageHydrationHook {
    pub(super) fn new(
        session_id: String,
        storage: Arc<dyn Storage>,
        supports_vision: Option<bool>,
    ) -> Self {
        Self {
            session_id,
            storage,
            supports_vision,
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
                if msg.role != Role::User
                    || !msg
                        .content
                        .iter()
                        .any(|b| matches!(b, ContentBlock::ImageRef { .. }))
                {
                    continue;
                }
                let original = std::mem::take(&mut msg.content);
                let mut hydrated = Vec::with_capacity(original.len().saturating_mul(2));
                for block in original {
                    let ContentBlock::ImageRef {
                        attachment_id,
                        seq_no,
                        filename,
                        media_type: _,
                        byte_size: _,
                        width: _,
                        height: _,
                        reattached,
                    } = block
                    else {
                        hydrated.push(block);
                        continue;
                    };
                    if self.supports_vision == Some(false) {
                        hydrated.push(ContentBlock::Text {
                            text: format!(
                                "[Image #{seq_no} | filename: {filename} | omitted: active model does not support vision]"
                            ),
                        });
                        continue;
                    }
                    match self.resolve_attachment(&attachment_id, &mut cache).await? {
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
                msg.content = hydrated;
            }
            Ok(())
        })
    }
}
