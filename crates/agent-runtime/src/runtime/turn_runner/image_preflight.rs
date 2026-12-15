//! 第 0 步发送前整请求图片预算同步预检与合规发送副本一次性装配（ADR-0031）。

use std::collections::HashMap;
use std::sync::Arc;

use agent_core::{
    ContentBlock, ImageSource, MAX_USER_IMAGE_BYTES, Role, Storage, StoredMessage, ToolImageRef,
    ToolResultContent, UserAttachmentInput, inspect_image_bytes,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::dto::{IpcError, to_ipc_error};

use super::super::image_hydration::check_request_image_budget;
use super::super::image_prepare::{
    PreparedOutboundImage, ProviderImageBudget, prepare_image_off_executor,
};

#[derive(Default)]
pub(in crate::runtime) struct PreflightPreparedImages {
    pub(super) by_sha256: HashMap<String, PreparedOutboundImage>,
    pub(super) new_attachments: Vec<PreparedOutboundImage>,
}

pub(in crate::runtime) struct PreflightTurnInput<'a> {
    pub(in crate::runtime) storage: &'a dyn Storage,
    pub(in crate::runtime) session_id: &'a str,
    pub(in crate::runtime) is_new_session: bool,
    pub(in crate::runtime) supports_vision: Option<bool>,
    pub(in crate::runtime) budget: ProviderImageBudget,
    pub(in crate::runtime) new_attachments: &'a [UserAttachmentInput],
}

/// 与 `context-manager::pipeline::micro_prune` 对齐的第 0 步活跃历史消息选择器：
/// 保留最新压缩点之后全部 `Role::User` 消息，以及位于最后一条 `Role::Assistant` 之后的未闭合 `Role::Tool` 消息。
pub(in crate::runtime) fn select_step0_active_history(
    history: &[StoredMessage],
    first_kept_seq: u64,
) -> Vec<&StoredMessage> {
    let active: Vec<&StoredMessage> = history
        .iter()
        .filter(|item| item.seq >= first_kept_seq)
        .collect();
    let last_assistant_idx = active
        .iter()
        .rposition(|item| item.message.role == Role::Assistant);
    active
        .into_iter()
        .enumerate()
        .filter_map(|(idx, item)| match item.message.role {
            Role::User => Some(item),
            Role::Tool if last_assistant_idx.is_some_and(|a_idx| idx > a_idx) => Some(item),
            _ => None,
        })
        .collect()
}

#[derive(Clone)]
enum ResolvedPreflightBlob {
    Ready(PreparedOutboundImage),
    Missing,
    Invalid(String),
}

struct PreflightAccumulator<'a> {
    storage: &'a dyn Storage,
    budget: ProviderImageBudget,
    resolved_by_sha256: HashMap<String, ResolvedPreflightBlob>,
    live_count: usize,
    total_base64_bytes: usize,
}

impl<'a> PreflightAccumulator<'a> {
    fn new(input: &PreflightTurnInput<'a>) -> Self {
        Self {
            storage: input.storage,
            budget: input.budget,
            resolved_by_sha256: HashMap::new(),
            live_count: 0,
            total_base64_bytes: 0,
        }
    }

    fn record_prepared(&mut self, prepared: &PreparedOutboundImage) {
        self.live_count += 1;
        self.total_base64_bytes = self
            .total_base64_bytes
            .saturating_add(prepared.base64_data.len());
    }

    async fn account_inline_source(&mut self, source: &ImageSource) {
        match source {
            ImageSource::Url { .. } => self.live_count += 1,
            ImageSource::Base64 { data, .. } => {
                if let Ok(bytes) = STANDARD.decode(data.trim())
                    && let Ok(info) = inspect_image_bytes(&bytes)
                    && let Ok(prepared) = prepare_image_off_executor(
                        Arc::new(bytes),
                        info.format,
                        info.width,
                        info.height,
                        self.budget.default_max_edge,
                        self.budget.max_single_base64_bytes,
                    )
                    .await
                {
                    self.record_prepared(&prepared);
                }
            }
        }
    }

    async fn ensure_blob_loaded(&mut self, sha256: &str) -> Result<(), IpcError> {
        if self.resolved_by_sha256.contains_key(sha256) {
            return Ok(());
        }
        let loaded = self
            .storage
            .load_attachment_blob(sha256)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let state = match loaded {
            Some(blob) => {
                if blob.bytes.len() > MAX_USER_IMAGE_BYTES {
                    ResolvedPreflightBlob::Invalid(format!(
                        "引用的图片 `{sha256}` 大小 {} 字节超过 {MAX_USER_IMAGE_BYTES} 字节上限",
                        blob.bytes.len()
                    ))
                } else {
                    match prepare_blob_bytes_for_preflight(
                        blob.bytes,
                        &blob.media_type,
                        self.budget,
                    )
                    .await
                    {
                        Ok(prepared) => ResolvedPreflightBlob::Ready(prepared),
                        Err(reason) => ResolvedPreflightBlob::Invalid(reason),
                    }
                }
            }
            None => ResolvedPreflightBlob::Missing,
        };
        self.resolved_by_sha256.insert(sha256.to_owned(), state);
        Ok(())
    }

    async fn account_history_blob_sha256(&mut self, sha256: &str) -> Result<(), IpcError> {
        if sha256.trim().is_empty() {
            return Ok(());
        }
        self.ensure_blob_loaded(sha256).await?;
        if let Some(ResolvedPreflightBlob::Ready(prepared)) =
            self.resolved_by_sha256.get(sha256).cloned()
        {
            self.record_prepared(&prepared);
        }
        Ok(())
    }

    async fn require_new_blob_ref(
        &mut self,
        sha256: &str,
    ) -> Result<PreparedOutboundImage, IpcError> {
        self.ensure_blob_loaded(sha256).await?;
        let prepared = match self.resolved_by_sha256.get(sha256) {
            Some(ResolvedPreflightBlob::Ready(prepared)) => prepared.clone(),
            Some(ResolvedPreflightBlob::Missing) | None => {
                return Err(IpcError::invalid_input(format!(
                    "引用的预暂存图片 `{sha256}` 不存在或已过期，请重新选择图片"
                )));
            }
            Some(ResolvedPreflightBlob::Invalid(reason)) => {
                return Err(IpcError::invalid_input(reason.clone()));
            }
        };
        self.record_prepared(&prepared);
        Ok(prepared)
    }

    async fn account_history_message(&mut self, item: &StoredMessage) -> Result<(), IpcError> {
        match item.message.role {
            Role::User => {
                for block in &item.message.content {
                    match block {
                        ContentBlock::ImageRef { sha256, .. } => {
                            self.account_history_blob_sha256(sha256).await?;
                        }
                        ContentBlock::Image { source } => {
                            self.account_inline_source(source).await;
                        }
                        _ => {}
                    }
                }
            }
            Role::Tool => {
                for block in &item.message.content {
                    let ContentBlock::ToolResult { content, .. } = block else {
                        continue;
                    };
                    for entry in content {
                        match entry {
                            ToolResultContent::ImageRef(ToolImageRef { sha256, .. }) => {
                                self.account_history_blob_sha256(sha256).await?;
                            }
                            ToolResultContent::Image(source) => {
                                self.account_inline_source(source).await;
                            }
                            ToolResultContent::Text(_) => {}
                        }
                    }
                }
            }
            Role::Assistant => {}
        }
        Ok(())
    }
}

async fn prepare_blob_bytes_for_preflight(
    bytes: Vec<u8>,
    declared_media_type: &str,
    budget: ProviderImageBudget,
) -> Result<PreparedOutboundImage, String> {
    let info = inspect_image_bytes(&bytes).map_err(|err| err.to_string())?;
    if info.format.media_type() != declared_media_type {
        return Err(format!(
            "图片 MIME `{declared_media_type}` 与实际文件头 `{}` 不一致",
            info.format.media_type()
        ));
    }
    prepare_image_off_executor(
        Arc::new(bytes),
        info.format,
        info.width,
        info.height,
        budget.default_max_edge,
        budget.max_single_base64_bytes,
    )
    .await
}

/// 在建会话、写消息与发 `StartRunAck` 前，同步核算 `BlobRef` 存在性/文件头、第 0 步活跃历史图与本轮待发图的整请求预算。
pub(in crate::runtime) async fn preflight_turn_image_budget(
    input: PreflightTurnInput<'_>,
) -> Result<PreflightPreparedImages, IpcError> {
    if input.supports_vision == Some(false) {
        for item in input.new_attachments {
            if let UserAttachmentInput::BlobRef { sha256 } = item {
                let blob = input
                    .storage
                    .load_attachment_blob(sha256)
                    .await
                    .map_err(|err| to_ipc_error(&err))?
                    .ok_or_else(|| {
                        IpcError::invalid_input(format!(
                            "引用的预暂存图片 `{sha256}` 不存在或已过期，请重新选择图片"
                        ))
                    })?;
                if blob.bytes.len() > MAX_USER_IMAGE_BYTES {
                    return Err(IpcError::invalid_input("图片大小超过 20 MiB 上限"));
                }
                let info = inspect_image_bytes(&blob.bytes).map_err(|err| to_ipc_error(&err))?;
                if info.format.media_type() != blob.media_type {
                    return Err(IpcError::invalid_input(
                        "图片元数据 MIME 与文件头格式不一致",
                    ));
                }
            }
        }
        return Ok(PreflightPreparedImages::default());
    }

    let mut acc = PreflightAccumulator::new(&input);

    if !input.is_new_session {
        let compactions = input
            .storage
            .load_compactions(input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let history = input
            .storage
            .load_messages(input.session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let first_kept_seq = compactions.last().map_or(0, |c| c.first_kept_seq);
        for item in select_step0_active_history(&history, first_kept_seq) {
            acc.account_history_message(item).await?;
        }
    }

    let mut prepared_new = Vec::with_capacity(input.new_attachments.len());
    for item in input.new_attachments {
        let prepared = match item {
            UserAttachmentInput::BlobRef { sha256 } => acc.require_new_blob_ref(sha256).await?,
            UserAttachmentInput::Inline(att) => {
                let info = inspect_image_bytes(&att.bytes).map_err(|err| to_ipc_error(&err))?;
                let prepared = prepare_image_off_executor(
                    Arc::new(att.bytes.clone()),
                    info.format,
                    info.width,
                    info.height,
                    input.budget.default_max_edge,
                    input.budget.max_single_base64_bytes,
                )
                .await
                .map_err(IpcError::invalid_input)?;
                acc.record_prepared(&prepared);
                prepared
            }
        };
        prepared_new.push(prepared);
    }

    check_request_image_budget(acc.live_count, acc.total_base64_bytes, input.budget)
        .map_err(IpcError::invalid_input)?;

    let by_sha256 = acc
        .resolved_by_sha256
        .into_iter()
        .filter_map(|(sha, state)| match state {
            ResolvedPreflightBlob::Ready(prepared) => Some((sha, prepared)),
            ResolvedPreflightBlob::Missing | ResolvedPreflightBlob::Invalid(_) => None,
        })
        .collect();
    Ok(PreflightPreparedImages {
        by_sha256,
        new_attachments: prepared_new,
    })
}

pub(super) fn populate_step0_preloaded(
    preloaded_step0: &super::super::image_hydration::PreloadedStep0Images,
    supports_vision: Option<bool>,
    preflight: PreflightPreparedImages,
    ack_attachments: &[crate::dto::SessionAttachmentDto],
) {
    if supports_vision == Some(false) {
        return;
    }
    let mut map = preflight.by_sha256;
    for (dto, prepared) in ack_attachments.iter().zip(preflight.new_attachments) {
        map.insert(dto.sha256.clone(), prepared);
    }
    if !map.is_empty() {
        *agent_core::lock_unpoisoned(preloaded_step0) = Some(map);
    }
}
