//! 步前确定性图片水化 Hook：按连接分层预算执行统一 2000px 缩放、GIF 首帧静态化、
//! 同轮 `LocalFile` 快照锁定、跨步/跨轮 LRU 缓存复用、固定两档离散压小与最旧历史图降级。

mod budget;
mod render;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{
    AttachmentContent, AttachmentStatus, BoxFuture, ContentBlock, CoreError, Hook, ImageFormat,
    ImageSource, MAX_IMAGE_FILE_BYTES, ModelRequest, Role, Storage, ToolImageRef,
    ToolResultContent, inspect_image_bytes,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::image_cache::{
    EncodeProfileKey, LocalSnapshotKey, OutboundImageCache, OutboundImageCacheKey,
    TurnLocalImageSnapshots, sha256_hex,
};
use super::image_intake::{read_verified_image_bytes, verify_protected_image_path_only};
use super::image_prepare::{
    PreparedOutboundImage, ProviderImageBudget, needs_raster_preparation, prepare_outbound_image,
};

use render::{apply_slots, downgrade_non_vision_request};

#[derive(Clone)]
pub(super) struct RawImageData {
    bytes: Arc<Vec<u8>>,
    format: ImageFormat,
    width: u32,
    height: u32,
}

enum AttachmentProbe {
    Active { sha256: String },
    Unavailable,
}

pub(super) enum CachedAttachment {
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
    ToolRef {
        tool_use_id: String,
        img_ref: ToolImageRef,
    },
    ToolRawImage(ImageSource),
}

pub(super) enum SlotState {
    Pending,
    Ready {
        prepared: PreparedOutboundImage,
        sha256: Option<String>,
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

pub(super) async fn prepare_image_off_executor(
    raw: &RawImageData,
    profile: EncodeProfileKey,
) -> Result<PreparedOutboundImage, String> {
    if !needs_raster_preparation(
        &raw.bytes,
        raw.format,
        raw.width,
        raw.height,
        profile.max_edge,
        profile.max_base64_bytes,
    ) {
        return prepare_outbound_image(
            &raw.bytes,
            raw.format,
            raw.width,
            raw.height,
            profile.max_edge,
            profile.max_base64_bytes,
        );
    }
    let bytes = Arc::clone(&raw.bytes);
    let (format, width, height) = (raw.format, raw.width, raw.height);
    tokio::task::spawn_blocking(move || {
        prepare_outbound_image(
            &bytes,
            format,
            width,
            height,
            profile.max_edge,
            profile.max_base64_bytes,
        )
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
    outbound_cache: Arc<OutboundImageCache>,
    local_snapshots: Arc<TurnLocalImageSnapshots>,
}

impl ImageHydrationHook {
    #[cfg(test)]
    pub(super) fn new(
        session_id: String,
        storage: Arc<dyn Storage>,
        supports_vision: Option<bool>,
        workspace_root: Option<PathBuf>,
        protected_paths: Vec<String>,
        budget: ProviderImageBudget,
    ) -> Self {
        Self::with_caches(
            session_id,
            storage,
            supports_vision,
            workspace_root,
            protected_paths,
            budget,
            Arc::new(OutboundImageCache::default()),
            Arc::new(TurnLocalImageSnapshots::new()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn with_caches(
        session_id: String,
        storage: Arc<dyn Storage>,
        supports_vision: Option<bool>,
        workspace_root: Option<PathBuf>,
        protected_paths: Vec<String>,
        budget: ProviderImageBudget,
        outbound_cache: Arc<OutboundImageCache>,
        local_snapshots: Arc<TurnLocalImageSnapshots>,
    ) -> Self {
        Self {
            session_id,
            storage,
            supports_vision,
            workspace_root,
            protected_paths,
            budget,
            outbound_cache,
            local_snapshots,
        }
    }

    async fn probe_attachment<'c>(
        &self,
        attachment_id: &str,
        memo: &'c mut HashMap<String, AttachmentProbe>,
    ) -> Result<&'c AttachmentProbe, CoreError> {
        if !memo.contains_key(attachment_id) {
            let status = self
                .storage
                .inspect_attachment(&self.session_id, attachment_id)
                .await?;
            let probe = match status {
                Some(AttachmentStatus::Active { record }) => AttachmentProbe::Active {
                    sha256: record.sha256,
                },
                Some(AttachmentStatus::Missing { .. }) | None => AttachmentProbe::Unavailable,
            };
            memo.insert(attachment_id.to_owned(), probe);
        }
        Ok(memo
            .get(attachment_id)
            .expect("attachment probe just inserted into local memo"))
    }

    async fn resolve_attachment_raw<'c>(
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
                        let ContentBlock::ToolResult {
                            tool_use_id,
                            content,
                            ..
                        } = block
                        else {
                            continue;
                        };
                        for item in content {
                            match item {
                                ToolResultContent::ImageRef(img_ref) => slots.push(ImageSlot {
                                    order: slots.len(),
                                    priority,
                                    source: SlotSource::ToolRef {
                                        tool_use_id: tool_use_id.clone(),
                                        img_ref: img_ref.clone(),
                                    },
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

    async fn encode_and_cache(&self, key: OutboundImageCacheKey, raw: &RawImageData) -> SlotState {
        match prepare_image_off_executor(raw, key.profile).await {
            Ok(prepared) => {
                let sha256 = key.blob_sha256.clone();
                self.outbound_cache.insert(key, prepared.clone());
                SlotState::Ready {
                    prepared,
                    sha256: Some(sha256),
                    raw: Some(raw.clone()),
                }
            }
            Err(reason) => SlotState::Failed(reason),
        }
    }

    async fn prepare_with_cache(
        &self,
        sha256: String,
        raw: &RawImageData,
        profile: EncodeProfileKey,
    ) -> SlotState {
        let key = OutboundImageCacheKey {
            blob_sha256: sha256.clone(),
            profile,
        };
        if let Some(hit) = self.outbound_cache.get(&key) {
            return SlotState::Ready {
                prepared: (*hit).clone(),
                sha256: Some(sha256),
                raw: Some(raw.clone()),
            };
        }
        self.encode_and_cache(key, raw).await
    }

    async fn prepare_raw_source(
        &self,
        source: &ImageSource,
        profile: EncodeProfileKey,
    ) -> SlotState {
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
                let sha256 = sha256_hex(&bytes);
                let raw = RawImageData {
                    bytes: Arc::new(bytes),
                    format: info.format,
                    width: info.width,
                    height: info.height,
                };
                self.prepare_with_cache(sha256, &raw, profile).await
            }
        }
    }

    async fn prepare_attachment_slot(
        &self,
        attachment_id: &str,
        profile: EncodeProfileKey,
        status_memo: &mut HashMap<String, AttachmentProbe>,
        raw_memo: &mut HashMap<String, CachedAttachment>,
    ) -> Result<SlotState, CoreError> {
        let sha256 = match self.probe_attachment(attachment_id, status_memo).await? {
            AttachmentProbe::Active { sha256 } => sha256.clone(),
            AttachmentProbe::Unavailable => return Ok(SlotState::Unavailable(None)),
        };
        let key = OutboundImageCacheKey {
            blob_sha256: sha256.clone(),
            profile,
        };
        if let Some(hit) = self.outbound_cache.get(&key) {
            return Ok(SlotState::Ready {
                prepared: (*hit).clone(),
                sha256: Some(sha256),
                raw: None,
            });
        }
        let raw = match self.resolve_attachment_raw(attachment_id, raw_memo).await? {
            CachedAttachment::Active(raw) => raw.clone(),
            CachedAttachment::Unavailable => return Ok(SlotState::Unavailable(None)),
            CachedAttachment::Invalid(reason) => return Ok(SlotState::Failed(reason.clone())),
        };
        Ok(self.encode_and_cache(key, &raw).await)
    }

    async fn prepare_local_file_slot(
        &self,
        tool_use_id: &str,
        path: &str,
        display_path: &str,
        profile: EncodeProfileKey,
    ) -> SlotState {
        let snap = if let Some(captured) = self.local_snapshots.get(tool_use_id, path) {
            if let Err(reason) = verify_protected_image_path_only(
                path,
                Path::new(&captured.canonical_path),
                &self.protected_paths,
                self.workspace_root.as_deref(),
                Some(display_path),
            ) {
                return SlotState::Unavailable(Some(reason));
            }
            captured
        } else {
            let safe = match read_verified_image_bytes(
                path,
                &self.protected_paths,
                self.workspace_root.as_deref(),
                Some(display_path),
                MAX_IMAGE_FILE_BYTES,
            ) {
                Ok(safe) => safe,
                Err(reason) => return SlotState::Unavailable(Some(reason)),
            };
            self.local_snapshots.insert_verified(
                LocalSnapshotKey::new(tool_use_id, path),
                safe.canonical_path.to_string_lossy().into_owned(),
                safe.format,
                (safe.width, safe.height),
                safe.bytes,
            )
        };
        let raw = RawImageData {
            bytes: snap.bytes,
            format: snap.format,
            width: snap.width,
            height: snap.height,
        };
        self.prepare_with_cache(snap.sha256, &raw, profile).await
    }

    async fn prepare_slot(
        &self,
        slot: &SlotSource,
        profile: EncodeProfileKey,
        status_memo: &mut HashMap<String, AttachmentProbe>,
        raw_memo: &mut HashMap<String, CachedAttachment>,
    ) -> Result<SlotState, CoreError> {
        match slot {
            SlotSource::UserAttachment { attachment_id, .. }
            | SlotSource::ToolRef {
                img_ref: ToolImageRef::Attachment { attachment_id, .. },
                ..
            } => {
                self.prepare_attachment_slot(attachment_id, profile, status_memo, raw_memo)
                    .await
            }
            SlotSource::ToolRef {
                tool_use_id,
                img_ref:
                    ToolImageRef::LocalFile {
                        path, display_path, ..
                    },
            } => Ok(self
                .prepare_local_file_slot(tool_use_id, path, display_path, profile)
                .await),
            SlotSource::UserRawImage(source) | SlotSource::ToolRawImage(source) => {
                Ok(self.prepare_raw_source(source, profile).await)
            }
        }
    }

    pub(super) async fn lazy_load_slot_raw(
        &self,
        source: &SlotSource,
        raw_memo: &mut HashMap<String, CachedAttachment>,
    ) -> Result<CachedAttachment, CoreError> {
        match source {
            SlotSource::UserAttachment { attachment_id, .. }
            | SlotSource::ToolRef {
                img_ref: ToolImageRef::Attachment { attachment_id, .. },
                ..
            } => Ok(
                match self.resolve_attachment_raw(attachment_id, raw_memo).await? {
                    CachedAttachment::Active(raw) => CachedAttachment::Active(raw.clone()),
                    CachedAttachment::Unavailable => CachedAttachment::Unavailable,
                    CachedAttachment::Invalid(reason) => CachedAttachment::Invalid(reason.clone()),
                },
            ),
            _ => Ok(CachedAttachment::Unavailable),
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

            let primary_profile = self.budget.primary_profile();
            let mut status_memo: HashMap<String, AttachmentProbe> = HashMap::new();
            let mut raw_memo: HashMap<String, CachedAttachment> = HashMap::new();
            for slot in &mut slots {
                if matches!(slot.state, SlotState::OmitBudgetExceeded) {
                    continue;
                }
                slot.state = self
                    .prepare_slot(
                        &slot.source,
                        primary_profile,
                        &mut status_memo,
                        &mut raw_memo,
                    )
                    .await?;
            }

            self.enforce_total_byte_budget(&mut slots, &mut raw_memo)
                .await?;
            apply_slots(request, slots);
            Ok(())
        })
    }
}
