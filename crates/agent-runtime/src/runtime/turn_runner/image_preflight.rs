//! 第 0 步发送前整请求图片预算同步预检与合规发送副本一次性装配（ADR-0031）。

use std::collections::HashMap;
use std::sync::Arc;

use agent_core::{
    AttachmentContent, ContentBlock, ImageSource, NewAttachment, Role, SessionAttachmentRecord,
    Storage, inspect_image_bytes,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::dto::{IpcError, to_ipc_error};

use super::super::image_hydration::check_request_image_budget;
use super::super::image_prepare::{
    PreparedOutboundImage, ProviderImageBudget, prepare_image_off_executor,
};

#[derive(Default)]
pub(super) struct PreflightPreparedImages {
    pub(super) by_attachment_id: HashMap<String, PreparedOutboundImage>,
    pub(super) new_attachments: Vec<PreparedOutboundImage>,
}

async fn prepare_stored_attachment_for_preflight(
    storage: &dyn Storage,
    session_id: &str,
    attachment_id: &str,
    budget: ProviderImageBudget,
) -> Result<Result<PreparedOutboundImage, Option<String>>, IpcError> {
    let loaded = storage
        .load_attachment(session_id, attachment_id)
        .await
        .map_err(|err| to_ipc_error(&err))?;
    match loaded {
        Some(AttachmentContent::Active { bytes, .. }) => match inspect_image_bytes(&bytes) {
            Ok(info) => match prepare_image_off_executor(
                Arc::new(bytes),
                info.format,
                info.width,
                info.height,
                budget.default_max_edge,
                budget.max_single_base64_bytes,
            )
            .await
            {
                Ok(prepared) => Ok(Ok(prepared)),
                Err(reason) => Ok(Err(Some(reason))),
            },
            Err(err) => Ok(Err(Some(err.to_string()))),
        },
        Some(AttachmentContent::Missing { .. }) | None => Ok(Err(None)),
    }
}

/// 在建会话、写消息与发 `StartRunAck` 前，同步核算最新压缩检查点后活跃用户图与本轮待发图的整请求预算。
pub(super) async fn preflight_turn_image_budget(
    storage: &dyn Storage,
    session_id: &str,
    is_new_session: bool,
    supports_vision: Option<bool>,
    budget: ProviderImageBudget,
    reattached: &[SessionAttachmentRecord],
    new_attachments: &[NewAttachment],
) -> Result<PreflightPreparedImages, IpcError> {
    if supports_vision == Some(false) {
        return Ok(PreflightPreparedImages::default());
    }

    let mut resolved_by_id: HashMap<String, Option<PreparedOutboundImage>> = HashMap::new();
    let mut live_count = 0usize;
    let mut total_base64_bytes = 0usize;

    if !is_new_session {
        let compactions = storage
            .load_compactions(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let history = storage
            .load_messages(session_id)
            .await
            .map_err(|err| to_ipc_error(&err))?;
        let first_kept_seq = compactions.last().map_or(0, |c| c.first_kept_seq);

        for item in history
            .iter()
            .filter(|item| item.seq >= first_kept_seq && item.message.role == Role::User)
        {
            for block in &item.message.content {
                match block {
                    ContentBlock::ImageRef { attachment_id, .. } => {
                        if !resolved_by_id.contains_key(attachment_id) {
                            let prepared = prepare_stored_attachment_for_preflight(
                                storage,
                                session_id,
                                attachment_id,
                                budget,
                            )
                            .await?
                            .ok();
                            resolved_by_id.insert(attachment_id.clone(), prepared);
                        }
                        if let Some(Some(prepared)) = resolved_by_id.get(attachment_id) {
                            live_count += 1;
                            total_base64_bytes =
                                total_base64_bytes.saturating_add(prepared.base64_data.len());
                        }
                    }
                    ContentBlock::Image { source } => match source {
                        ImageSource::Url { .. } => live_count += 1,
                        ImageSource::Base64 { data, .. } => {
                            if let Ok(bytes) = STANDARD.decode(data.trim())
                                && let Ok(info) = inspect_image_bytes(&bytes)
                                && let Ok(prepared) = prepare_image_off_executor(
                                    Arc::new(bytes),
                                    info.format,
                                    info.width,
                                    info.height,
                                    budget.default_max_edge,
                                    budget.max_single_base64_bytes,
                                )
                                .await
                            {
                                live_count += 1;
                                total_base64_bytes =
                                    total_base64_bytes.saturating_add(prepared.base64_data.len());
                            }
                        }
                    },
                    _ => {}
                }
            }
        }
    }

    for rec in reattached {
        if !resolved_by_id.contains_key(&rec.id) {
            let prepared =
                match prepare_stored_attachment_for_preflight(storage, session_id, &rec.id, budget)
                    .await?
                {
                    Ok(prepared) => Some(prepared),
                    Err(Some(reason)) => return Err(IpcError::invalid_input(reason)),
                    Err(None) => None,
                };
            resolved_by_id.insert(rec.id.clone(), prepared);
        }
        if let Some(Some(prepared)) = resolved_by_id.get(&rec.id) {
            live_count += 1;
            total_base64_bytes = total_base64_bytes.saturating_add(prepared.base64_data.len());
        }
    }

    let mut prepared_new = Vec::with_capacity(new_attachments.len());
    for att in new_attachments {
        let info = inspect_image_bytes(&att.bytes).map_err(|err| to_ipc_error(&err))?;
        let prepared = prepare_image_off_executor(
            Arc::new(att.bytes.clone()),
            info.format,
            info.width,
            info.height,
            budget.default_max_edge,
            budget.max_single_base64_bytes,
        )
        .await
        .map_err(IpcError::invalid_input)?;
        live_count += 1;
        total_base64_bytes = total_base64_bytes.saturating_add(prepared.base64_data.len());
        prepared_new.push(prepared);
    }

    check_request_image_budget(live_count, total_base64_bytes, budget)
        .map_err(IpcError::invalid_input)?;

    let by_attachment_id = resolved_by_id
        .into_iter()
        .filter_map(|(id, opt)| opt.map(|prepared| (id, prepared)))
        .collect();
    Ok(PreflightPreparedImages {
        by_attachment_id,
        new_attachments: prepared_new,
    })
}
