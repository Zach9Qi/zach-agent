//! 步前确定性图片水化 Hook：按连接分层预算执行缩放、GIF 首帧静态化、总字节二次压小与最旧历史图降级。

mod render;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    AttachmentContent, BoxFuture, ContentBlock, CoreError, Hook, ImageFormat, ImageSource,
    MAX_IMAGE_FILE_BYTES, ModelRequest, Role, Storage, ToolImageRef, ToolResultContent,
    inspect_image_bytes,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::image_intake::read_verified_image_bytes;
use super::image_prepare::{
    PreparedOutboundImage, ProviderImageBudget, needs_raster_preparation, prepare_outbound_image,
};

use render::{apply_slots, downgrade_non_vision_request};

const MIN_SECONDARY_TARGET_BYTES: usize = 16 * 1024;

#[derive(Clone)]
pub(super) struct RawImageData {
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
    Ready {
        prepared: PreparedOutboundImage,
        raw: Option<RawImageData>,
    },
    Passthrough(ImageSource),
    OmitBudgetExceeded,
    Unavailable(Option<String>),
    Failed(String),
}

impl SlotState {
    fn base64_bytes(&self) -> usize {
        match self {
            Self::Ready { prepared, .. } => prepared.base64_data.len(),
            Self::Passthrough(ImageSource::Base64 { data, .. }) => data.len(),
            _ => 0,
        }
    }

    fn is_live_image(&self) -> bool {
        matches!(self, Self::Ready { .. } | Self::Passthrough(_))
    }
}

pub(super) struct ImageSlot {
    pub(super) order: usize,
    /// 驱逐优先级：0=较早历史用户图，1=较早工具图，2=最新用户轮图，3=当前步工具图（数值越小越先淘汰）。
    pub(super) priority: u8,
    pub(super) source: SlotSource,
    pub(super) state: SlotState,
}

async fn prepare_image_off_executor(
    raw: &RawImageData,
    max_edge: u32,
    max_base64_bytes: usize,
) -> Result<PreparedOutboundImage, String> {
    if !needs_raster_preparation(
        &raw.bytes,
        raw.format,
        raw.width,
        raw.height,
        max_edge,
        max_base64_bytes,
    ) {
        return prepare_outbound_image(
            &raw.bytes,
            raw.format,
            raw.width,
            raw.height,
            max_edge,
            max_base64_bytes,
        );
    }
    let bytes = Arc::clone(&raw.bytes);
    let (format, width, height) = (raw.format, raw.width, raw.height);
    tokio::task::spawn_blocking(move || {
        prepare_outbound_image(&bytes, format, width, height, max_edge, max_base64_bytes)
    })
    .await
    .map_err(|err| format!("image preparation task failed: {err}"))?
}

/// 在每次 `ModelProvider::stream` 前将用户与工具图片引用确定性水化为模型输入，并施加预算与安全降级。
pub(super) struct ImageHydrationHook {
    session_id: String,
    storage: Arc<dyn Storage>,
    supports_vision: Option<bool>,
    workspace_root: Option<PathBuf>,
    protected_paths: Vec<String>,
    budget: ProviderImageBudget,
}

impl ImageHydrationHook {
    pub(super) fn new(
        session_id: String,
        storage: Arc<dyn Storage>,
        supports_vision: Option<bool>,
        workspace_root: Option<PathBuf>,
        protected_paths: Vec<String>,
        budget: ProviderImageBudget,
    ) -> Self {
        Self {
            session_id,
            storage,
            supports_vision,
            workspace_root,
            protected_paths,
            budget,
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
            let entry = match loaded {
                Some(AttachmentContent::Active { bytes, .. }) => {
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
                Some(AttachmentContent::Missing { .. }) | None => CachedAttachment::Unavailable,
            };
            cache.insert(attachment_id.to_owned(), entry);
        }
        Ok(cache
            .get(attachment_id)
            .expect("attachment entry just inserted into local cache"))
    }

    fn collect_slots(request: &ModelRequest) -> Vec<ImageSlot> {
        let latest_user_idx = request
            .messages
            .iter()
            .rposition(|msg| msg.role == Role::User);
        let latest_tool_step_start = request
            .messages
            .iter()
            .rposition(|msg| msg.role == Role::Assistant)
            .map_or(0, |idx| idx + 1);

        let mut slots = Vec::new();
        for (msg_idx, msg) in request.messages.iter().enumerate() {
            match msg.role {
                Role::User => {
                    let priority = if Some(msg_idx) == latest_user_idx {
                        2
                    } else {
                        0
                    };
                    for block in &msg.content {
                        match block {
                            ContentBlock::ImageRef {
                                attachment_id,
                                seq_no,
                                filename,
                                reattached,
                                ..
                            } => slots.push(ImageSlot {
                                order: slots.len(),
                                priority,
                                source: SlotSource::UserAttachment {
                                    attachment_id: attachment_id.clone(),
                                    seq_no: *seq_no,
                                    filename: filename.clone(),
                                    reattached: *reattached,
                                },
                                state: SlotState::Pending,
                            }),
                            ContentBlock::Image { source } => slots.push(ImageSlot {
                                order: slots.len(),
                                priority,
                                source: SlotSource::UserRawImage(source.clone()),
                                state: SlotState::Pending,
                            }),
                            _ => {}
                        }
                    }
                }
                Role::Tool => {
                    let priority = if msg_idx >= latest_tool_step_start {
                        3
                    } else {
                        1
                    };
                    for block in &msg.content {
                        let ContentBlock::ToolResult { content, .. } = block else {
                            continue;
                        };
                        for item in content {
                            match item {
                                ToolResultContent::ImageRef(img_ref) => slots.push(ImageSlot {
                                    order: slots.len(),
                                    priority,
                                    source: SlotSource::ToolRef(img_ref.clone()),
                                    state: SlotState::Pending,
                                }),
                                ToolResultContent::Image(source) => slots.push(ImageSlot {
                                    order: slots.len(),
                                    priority,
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
                let parsed = STANDARD.decode(data.trim()).ok().and_then(|bytes| {
                    inspect_image_bytes(&bytes).ok().map(|info| RawImageData {
                        bytes: Arc::new(bytes),
                        format: info.format,
                        width: info.width,
                        height: info.height,
                    })
                });
                let Some(raw) = parsed else {
                    return if data.len() <= self.budget.max_single_base64_bytes {
                        SlotState::Passthrough(source.clone())
                    } else {
                        SlotState::Failed(format!(
                            "image exceeds provider Base64 size limit ({}B)",
                            self.budget.max_single_base64_bytes
                        ))
                    };
                };
                match prepare_image_off_executor(
                    &raw,
                    max_edge,
                    self.budget.max_single_base64_bytes,
                )
                .await
                {
                    Ok(prepared) => SlotState::Ready {
                        prepared,
                        raw: Some(raw),
                    },
                    Err(reason) => SlotState::Failed(reason),
                }
            }
        }
    }

    async fn prepare_slot(
        &self,
        slot: &SlotSource,
        max_edge: u32,
        att_cache: &mut HashMap<String, CachedAttachment>,
        prep_cache: &mut HashMap<(String, u32, usize), PreparedOutboundImage>,
    ) -> Result<SlotState, CoreError> {
        let max_b64 = self.budget.max_single_base64_bytes;
        match slot {
            SlotSource::UserAttachment { attachment_id, .. }
            | SlotSource::ToolRef(ToolImageRef::Attachment { attachment_id, .. }) => {
                let raw = match self.resolve_attachment(attachment_id, att_cache).await? {
                    CachedAttachment::Active(raw) => raw.clone(),
                    CachedAttachment::Unavailable => return Ok(SlotState::Unavailable(None)),
                    CachedAttachment::Invalid(reason) => {
                        return Ok(SlotState::Failed(reason.clone()));
                    }
                };
                let key = (attachment_id.clone(), max_edge, max_b64);
                if let Some(cached) = prep_cache.get(&key) {
                    return Ok(SlotState::Ready {
                        prepared: cached.clone(),
                        raw: Some(raw),
                    });
                }
                match prepare_image_off_executor(&raw, max_edge, max_b64).await {
                    Ok(prepared) => {
                        prep_cache.insert(key, prepared.clone());
                        Ok(SlotState::Ready {
                            prepared,
                            raw: Some(raw),
                        })
                    }
                    Err(reason) => Ok(SlotState::Failed(reason)),
                }
            }
            SlotSource::ToolRef(ToolImageRef::LocalFile {
                path, display_path, ..
            }) => {
                let safe = match read_verified_image_bytes(
                    path,
                    &self.protected_paths,
                    self.workspace_root.as_deref(),
                    Some(display_path),
                    MAX_IMAGE_FILE_BYTES,
                ) {
                    Ok(safe) => safe,
                    Err(reason) => return Ok(SlotState::Unavailable(Some(reason))),
                };
                let raw = RawImageData {
                    bytes: Arc::new(safe.bytes),
                    format: safe.format,
                    width: safe.width,
                    height: safe.height,
                };
                match prepare_image_off_executor(&raw, max_edge, max_b64).await {
                    Ok(prepared) => Ok(SlotState::Ready {
                        prepared,
                        raw: Some(raw),
                    }),
                    Err(reason) => Ok(SlotState::Failed(reason)),
                }
            }
            SlotSource::UserRawImage(source) | SlotSource::ToolRawImage(source) => {
                Ok(self.prepare_raw_source(source, max_edge).await)
            }
        }
    }

    async fn enforce_total_byte_budget(&self, slots: &mut [ImageSlot]) {
        let limit = self.budget.max_total_base64_bytes;
        let mut total_b64: usize = slots
            .iter()
            .map(|s| s.state.base64_bytes())
            .fold(0usize, usize::saturating_add);
        if total_b64 <= limit {
            return;
        }

        // 阶段 1：优先对较早历史用户图（priority == 0）执行二次降采样压小，按待压槽位均摊需削减字节。
        let live_count = slots
            .iter()
            .filter(|s| s.state.is_live_image())
            .count()
            .max(1);
        let fair_share = (limit / live_count).max(MIN_SECONDARY_TARGET_BYTES);
        let mut remaining_old = slots
            .iter()
            .filter(|s| s.priority == 0 && matches!(s.state, SlotState::Ready { raw: Some(_), .. }))
            .count();
        for slot in slots.iter_mut() {
            if total_b64 <= limit {
                break;
            }
            if slot.priority != 0 {
                continue;
            }
            let SlotState::Ready { prepared, raw } = &slot.state else {
                continue;
            };
            let Some(raw_data) = raw.clone() else {
                continue;
            };
            let old_len = prepared.base64_data.len();
            let excess = total_b64.saturating_sub(limit);
            let per_slot_reduction = excess.div_ceil(remaining_old.max(1));
            remaining_old = remaining_old.saturating_sub(1);
            let needed_cap = old_len.saturating_sub(per_slot_reduction);
            let target_cap = needed_cap
                .min(fair_share)
                .min(old_len.saturating_sub(1))
                .max(MIN_SECONDARY_TARGET_BYTES);
            if let Ok(smaller) = prepare_image_off_executor(
                &raw_data,
                self.budget.secondary_downscale_edge,
                target_cap,
            )
            .await
                && smaller.base64_data.len() < old_len
            {
                let saved = old_len - smaller.base64_data.len();
                total_b64 = total_b64.saturating_sub(saved);
                slot.state = SlotState::Ready {
                    prepared: smaller,
                    raw: Some(raw_data),
                };
            }
        }

        if total_b64 <= limit {
            return;
        }

        // 阶段 2：仍超限时按 (priority ASC, order ASC) 淘汰最旧图片。
        let mut eviction_order: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state.is_live_image())
            .map(|(idx, _)| idx)
            .collect();
        eviction_order.sort_by_key(|&idx| (slots[idx].priority, slots[idx].order));

        for idx in eviction_order {
            if total_b64 <= limit {
                break;
            }
            let removed = slots[idx].state.base64_bytes();
            slots[idx].state = SlotState::OmitBudgetExceeded;
            total_b64 = total_b64.saturating_sub(removed);
        }
    }
}

impl Hook for ImageHydrationHook {
    fn before_model<'a>(
        &'a self,
        _step: u32,
        request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            if self.supports_vision == Some(false) {
                downgrade_non_vision_request(request);
                return Ok(());
            }

            let mut slots = Self::collect_slots(request);
            if slots.is_empty() {
                return Ok(());
            }

            if slots.len() > self.budget.max_images_per_request {
                let excess = slots.len() - self.budget.max_images_per_request;
                let mut order: Vec<usize> = (0..slots.len()).collect();
                order.sort_by_key(|&idx| (slots[idx].priority, slots[idx].order));
                for idx in order.into_iter().take(excess) {
                    slots[idx].state = SlotState::OmitBudgetExceeded;
                }
            }

            let kept_count = slots.len().min(self.budget.max_images_per_request);
            let effective_max_edge = self.budget.effective_max_edge(kept_count);

            let mut att_cache: HashMap<String, CachedAttachment> = HashMap::new();
            let mut prep_cache: HashMap<(String, u32, usize), PreparedOutboundImage> =
                HashMap::new();
            for slot in &mut slots {
                if matches!(slot.state, SlotState::OmitBudgetExceeded) {
                    continue;
                }
                slot.state = self
                    .prepare_slot(
                        &slot.source,
                        effective_max_edge,
                        &mut att_cache,
                        &mut prep_cache,
                    )
                    .await?;
            }

            self.enforce_total_byte_budget(&mut slots).await;
            apply_slots(request, slots);
            Ok(())
        })
    }
}
