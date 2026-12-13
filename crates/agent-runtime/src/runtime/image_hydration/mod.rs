//! 步前确定性图片水化 Hook：按模型连接预算执行按需出站准备、第 0 步一次性移交复用与运行期超限拒收。

mod render;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use agent_core::{
    AttachmentContent, BoxFuture, ContentBlock, CoreError, Hook, ImageFormat, ImageSource,
    ModelRequest, Role, Storage, ToolImageRef, ToolResultContent, inspect_image_bytes,
    lock_unpoisoned,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::image_prepare::{
    PreparedOutboundImage, ProviderImageBudget, prepare_image_off_executor,
};

use render::{apply_slots, downgrade_non_vision_request};

/// 第 0 步预检产出的合规发送副本一次性移交槽位；首次 `before_model` 以 `.take()` 取出并立即清空。
pub(super) type PreloadedStep0Images = Arc<Mutex<Option<HashMap<String, PreparedOutboundImage>>>>;

#[derive(Clone)]
struct RawImageData {
    bytes: Arc<Vec<u8>>,
    format: ImageFormat,
    width: u32,
    height: u32,
}

enum CachedAttachment {
    Active(RawImageData),
    Unavailable,
    Invalid(String),
}

#[derive(Default)]
struct HydrationCaches {
    att: HashMap<String, CachedAttachment>,
    blob: HashMap<String, CachedAttachment>,
    prep: HashMap<String, PreparedOutboundImage>,
    blob_prep: HashMap<String, PreparedOutboundImage>,
}

pub(super) enum SlotSource {
    UserAttachment {
        attachment_id: String,
        seq_no: u32,
        filename: String,
        reattached: bool,
    },
    UserRawImage(ImageSource),
    ToolRef(ToolImageRef),
    ToolRawImage(ImageSource),
}

pub(super) enum SlotState {
    Pending,
    Ready(PreparedOutboundImage),
    Passthrough(ImageSource),
    Unavailable(Option<String>),
    Failed(String),
}

impl SlotState {
    fn base64_bytes(&self) -> usize {
        match self {
            Self::Ready(prepared) => prepared.base64_data.len(),
            Self::Passthrough(ImageSource::Base64 { data, .. }) => data.len(),
            _ => 0,
        }
    }

    fn is_live_image(&self) -> bool {
        matches!(self, Self::Ready(_) | Self::Passthrough(_))
    }
}

pub(super) struct ImageSlot {
    pub(super) source: SlotSource,
    pub(super) state: SlotState,
}

async fn prepare_raw_data(
    raw: &RawImageData,
    max_edge: u32,
    max_base64_bytes: usize,
) -> Result<PreparedOutboundImage, String> {
    prepare_image_off_executor(
        Arc::clone(&raw.bytes),
        raw.format,
        raw.width,
        raw.height,
        max_edge,
        max_base64_bytes,
    )
    .await
}

fn inspect_cached_bytes(bytes: Vec<u8>) -> CachedAttachment {
    match inspect_image_bytes(&bytes) {
        Ok(info) => CachedAttachment::Active(RawImageData {
            bytes: Arc::new(bytes),
            format: info.format,
            width: info.width,
            height: info.height,
        }),
        Err(reason) => CachedAttachment::Invalid(reason.to_string()),
    }
}

/// 在每次 `ModelProvider::stream` 前将用户与工具图片引用确定性水化为模型输入，并施加预算拒收与非视觉降级。
pub(super) struct ImageHydrationHook {
    session_id: String,
    storage: Arc<dyn Storage>,
    supports_vision: Option<bool>,
    budget: ProviderImageBudget,
    step0_preloaded: PreloadedStep0Images,
}

impl ImageHydrationHook {
    #[cfg(test)]
    pub(super) fn new(
        session_id: String,
        storage: Arc<dyn Storage>,
        supports_vision: Option<bool>,
        budget: ProviderImageBudget,
    ) -> Self {
        Self::with_preloaded(
            session_id,
            storage,
            supports_vision,
            budget,
            Arc::new(Mutex::new(None)),
        )
    }

    pub(super) fn with_preloaded(
        session_id: String,
        storage: Arc<dyn Storage>,
        supports_vision: Option<bool>,
        budget: ProviderImageBudget,
        step0_preloaded: PreloadedStep0Images,
    ) -> Self {
        Self {
            session_id,
            storage,
            supports_vision,
            budget,
            step0_preloaded,
        }
    }

    fn take_preloaded_for_step(&self, step: u32) -> Option<HashMap<String, PreparedOutboundImage>> {
        let taken = lock_unpoisoned(&self.step0_preloaded).take();
        if step == 0 { taken } else { None }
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
            let entry = match loaded {
                Some(AttachmentContent::Active { bytes, .. }) => inspect_cached_bytes(bytes),
                Some(AttachmentContent::Missing { .. }) | None => CachedAttachment::Unavailable,
            };
            cache.insert(attachment_id.to_owned(), entry);
        }
        Ok(cache
            .get(attachment_id)
            .expect("attachment entry just inserted into local cache"))
    }

    async fn resolve_blob<'c>(
        &self,
        sha256: &str,
        cache: &'c mut HashMap<String, CachedAttachment>,
    ) -> Result<&'c CachedAttachment, CoreError> {
        if !cache.contains_key(sha256) {
            let loaded = self.storage.load_attachment_blob(sha256).await?;
            let entry = match loaded {
                Some(blob) => inspect_cached_bytes(blob.bytes),
                None => CachedAttachment::Unavailable,
            };
            cache.insert(sha256.to_owned(), entry);
        }
        Ok(cache
            .get(sha256)
            .expect("blob entry just inserted into local cache"))
    }

    pub(super) fn collect_slots(request: &ModelRequest) -> Vec<ImageSlot> {
        let mut slots = Vec::new();
        for msg in &request.messages {
            match msg.role {
                Role::User => {
                    for block in &msg.content {
                        match block {
                            ContentBlock::ImageRef {
                                attachment_id,
                                seq_no,
                                filename,
                                reattached,
                                ..
                            } => slots.push(ImageSlot {
                                source: SlotSource::UserAttachment {
                                    attachment_id: attachment_id.clone(),
                                    seq_no: *seq_no,
                                    filename: filename.clone(),
                                    reattached: *reattached,
                                },
                                state: SlotState::Pending,
                            }),
                            ContentBlock::Image { source } => slots.push(ImageSlot {
                                source: SlotSource::UserRawImage(source.clone()),
                                state: SlotState::Pending,
                            }),
                            _ => {}
                        }
                    }
                }
                Role::Tool => {
                    for block in &msg.content {
                        let ContentBlock::ToolResult { content, .. } = block else {
                            continue;
                        };
                        for item in content {
                            match item {
                                ToolResultContent::ImageRef(img_ref) => slots.push(ImageSlot {
                                    source: SlotSource::ToolRef(img_ref.clone()),
                                    state: SlotState::Pending,
                                }),
                                ToolResultContent::Image(source) => slots.push(ImageSlot {
                                    source: SlotSource::ToolRawImage(source.clone()),
                                    state: SlotState::Pending,
                                }),
                                ToolResultContent::Text(_) => {}
                            }
                        }
                    }
                }
                Role::Assistant => {}
            }
        }
        slots
    }

    async fn prepare_raw_source(&self, source: &ImageSource, max_edge: u32) -> SlotState {
        match source {
            ImageSource::Url { .. } => SlotState::Passthrough(source.clone()),
            ImageSource::Base64 { data, .. } => {
                let bytes = match STANDARD.decode(data.trim()) {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        return SlotState::Failed("invalid inline base64 encoding".to_owned());
                    }
                };
                let info = match inspect_image_bytes(&bytes) {
                    Ok(info) => info,
                    Err(err) => return SlotState::Failed(err.to_string()),
                };
                let raw = RawImageData {
                    bytes: Arc::new(bytes),
                    format: info.format,
                    width: info.width,
                    height: info.height,
                };
                match prepare_raw_data(&raw, max_edge, self.budget.max_single_base64_bytes).await {
                    Ok(prepared) => SlotState::Ready(prepared),
                    Err(reason) => SlotState::Failed(reason),
                }
            }
        }
    }

    async fn prepare_slot(
        &self,
        slot: &SlotSource,
        max_edge: u32,
        preloaded: Option<&HashMap<String, PreparedOutboundImage>>,
        caches: &mut HydrationCaches,
    ) -> Result<SlotState, CoreError> {
        let max_b64 = self.budget.max_single_base64_bytes;
        match slot {
            SlotSource::UserAttachment { attachment_id, .. } => {
                if let Some(prepared) = preloaded.and_then(|map| map.get(attachment_id)) {
                    return Ok(SlotState::Ready(prepared.clone()));
                }
                if let Some(cached) = caches.prep.get(attachment_id) {
                    return Ok(SlotState::Ready(cached.clone()));
                }
                let raw = match self
                    .resolve_attachment(attachment_id, &mut caches.att)
                    .await?
                {
                    CachedAttachment::Active(raw) => raw.clone(),
                    CachedAttachment::Unavailable => return Ok(SlotState::Unavailable(None)),
                    CachedAttachment::Invalid(reason) => {
                        return Ok(SlotState::Failed(reason.clone()));
                    }
                };
                match prepare_raw_data(&raw, max_edge, max_b64).await {
                    Ok(prepared) => {
                        caches.prep.insert(attachment_id.clone(), prepared.clone());
                        Ok(SlotState::Ready(prepared))
                    }
                    Err(reason) => Ok(SlotState::Failed(reason)),
                }
            }
            SlotSource::ToolRef(ToolImageRef { sha256, .. }) => {
                if let Some(cached) = caches.blob_prep.get(sha256) {
                    return Ok(SlotState::Ready(cached.clone()));
                }
                let raw = match self.resolve_blob(sha256, &mut caches.blob).await? {
                    CachedAttachment::Active(raw) => raw.clone(),
                    CachedAttachment::Unavailable => return Ok(SlotState::Unavailable(None)),
                    CachedAttachment::Invalid(reason) => {
                        return Ok(SlotState::Failed(reason.clone()));
                    }
                };
                match prepare_raw_data(&raw, max_edge, max_b64).await {
                    Ok(prepared) => {
                        caches.blob_prep.insert(sha256.clone(), prepared.clone());
                        Ok(SlotState::Ready(prepared))
                    }
                    Err(reason) => Ok(SlotState::Failed(reason)),
                }
            }
            SlotSource::UserRawImage(source) | SlotSource::ToolRawImage(source) => {
                Ok(self.prepare_raw_source(source, max_edge).await)
            }
        }
    }
}

pub(super) fn check_request_image_budget(
    live_count: usize,
    total_base64_bytes: usize,
    budget: ProviderImageBudget,
) -> Result<(), String> {
    if live_count > budget.max_images_per_request {
        return Err(format!(
            "当前请求共包含 {live_count} 张活跃图片，超过当前模型连接上限 {} 张；请开启新会话或压缩上下文后重试",
            budget.max_images_per_request
        ));
    }
    if total_base64_bytes > budget.max_total_base64_bytes {
        return Err(format!(
            "当前请求缩放后图片总编码体积为 {total_base64_bytes} 字节，超过当前模型连接上限 {} 字节；请减少图片或开启新会话后重试",
            budget.max_total_base64_bytes
        ));
    }
    Ok(())
}

impl Hook for ImageHydrationHook {
    fn before_model<'a>(
        &'a self,
        step: u32,
        request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let preloaded = self.take_preloaded_for_step(step);
            if self.supports_vision == Some(false) {
                downgrade_non_vision_request(request);
                return Ok(());
            }

            let mut slots = Self::collect_slots(request);
            if slots.is_empty() {
                return Ok(());
            }

            let mut caches = HydrationCaches::default();
            let mut live_count = 0usize;
            let mut total_base64_bytes = 0usize;
            for slot in &mut slots {
                slot.state = self
                    .prepare_slot(
                        &slot.source,
                        self.budget.default_max_edge,
                        preloaded.as_ref(),
                        &mut caches,
                    )
                    .await?;
                if slot.state.is_live_image() {
                    live_count += 1;
                    total_base64_bytes =
                        total_base64_bytes.saturating_add(slot.state.base64_bytes());
                }
            }

            check_request_image_budget(live_count, total_base64_bytes, self.budget)
                .map_err(|message| CoreError::InvalidInput { message })?;
            apply_slots(request, slots);
            Ok(())
        })
    }
}
