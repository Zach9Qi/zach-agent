//! 第 0 步发送前整请求图片预算同步预检与合规发送副本一次性装配（ADR-0031）。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    AttachmentContent, ContentBlock, ImageSource, MAX_IMAGE_FILE_BYTES, NewAttachment, Role,
    SessionAttachmentRecord, Storage, StoredMessage, ToolImageRef, ToolResultContent,
    inspect_image_bytes,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::dto::{IpcError, to_ipc_error};

use super::super::image_hydration::check_request_image_budget;
use super::super::image_intake::read_verified_image_bytes;
use super::super::image_prepare::{
    PreparedOutboundImage, ProviderImageBudget, prepare_image_off_executor,
};

#[derive(Default)]
pub(in crate::runtime) struct PreflightPreparedImages {
    pub(super) by_attachment_id: HashMap<String, PreparedOutboundImage>,
    pub(super) new_attachments: Vec<PreparedOutboundImage>,
}

pub(in crate::runtime) struct PreflightTurnInput<'a> {
    pub(in crate::runtime) storage: &'a dyn Storage,
    pub(in crate::runtime) session_id: &'a str,
    pub(in crate::runtime) is_new_session: bool,
    pub(in crate::runtime) supports_vision: Option<bool>,
    pub(in crate::runtime) workspace_root: Option<&'a Path>,
    pub(in crate::runtime) protected_paths: &'a [String],
    pub(in crate::runtime) budget: ProviderImageBudget,
    pub(in crate::runtime) reattached: &'a [SessionAttachmentRecord],
    pub(in crate::runtime) new_attachments: &'a [NewAttachment],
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

struct PreflightAccumulator<'a> {
    storage: &'a dyn Storage,
    session_id: &'a str,
    workspace_root: Option<&'a Path>,
    protected_paths: &'a [String],
    budget: ProviderImageBudget,
    resolved_by_id: HashMap<String, Option<PreparedOutboundImage>>,
    live_count: usize,
    total_base64_bytes: usize,
}

impl<'a> PreflightAccumulator<'a> {
    fn new(input: &PreflightTurnInput<'a>) -> Self {
        Self {
            storage: input.storage,
            session_id: input.session_id,
            workspace_root: input.workspace_root,
            protected_paths: input.protected_paths,
            budget: input.budget,
            resolved_by_id: HashMap::new(),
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

    async fn account_attachment_id(
        &mut self,
        attachment_id: &str,
        reject_invalid: bool,
    ) -> Result<(), IpcError> {
        if !self.resolved_by_id.contains_key(attachment_id) {
            let prepared = match prepare_stored_attachment_for_preflight(
                self.storage,
                self.session_id,
                attachment_id,
                self.budget,
            )
            .await?
            {
                Ok(prepared) => Some(prepared),
                Err(Some(reason)) if reject_invalid => return Err(IpcError::invalid_input(reason)),
                Err(_) => None,
            };
            self.resolved_by_id
                .insert(attachment_id.to_owned(), prepared);
        }
        if let Some(Some(prepared)) = self.resolved_by_id.get(attachment_id).cloned() {
            self.record_prepared(&prepared);
        }
        Ok(())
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

    async fn account_local_file(&mut self, path: &str, display_path: &str) {
        let Ok(safe) = read_verified_image_bytes(
            path,
            self.protected_paths,
            self.workspace_root,
            Some(display_path),
            MAX_IMAGE_FILE_BYTES,
        ) else {
            return;
        };
        if let Ok(prepared) = prepare_image_off_executor(
            Arc::new(safe.bytes),
            safe.format,
            safe.width,
            safe.height,
            self.budget.default_max_edge,
            self.budget.max_single_base64_bytes,
        )
        .await
        {
            self.record_prepared(&prepared);
        }
    }

    async fn account_history_message(&mut self, item: &StoredMessage) -> Result<(), IpcError> {
        match item.message.role {
            Role::User => {
                for block in &item.message.content {
                    match block {
                        ContentBlock::ImageRef { attachment_id, .. } => {
                            self.account_attachment_id(attachment_id, false).await?;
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
                            ToolResultContent::ImageRef(ToolImageRef::Attachment {
                                attachment_id,
                                ..
                            }) => {
                                self.account_attachment_id(attachment_id, false).await?;
                            }
                            ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                                path,
                                display_path,
                                ..
                            }) => {
                                self.account_local_file(path, display_path).await;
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

/// 在建会话、写消息与发 `StartRunAck` 前，同步核算第 0 步活跃历史图（用户图 + 尾部未闭合工具图）与本轮待发图的整请求预算。
pub(in crate::runtime) async fn preflight_turn_image_budget(
    input: PreflightTurnInput<'_>,
) -> Result<PreflightPreparedImages, IpcError> {
    if input.supports_vision == Some(false) {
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

    for rec in input.reattached {
        acc.account_attachment_id(&rec.id, true).await?;
    }

    let mut prepared_new = Vec::with_capacity(input.new_attachments.len());
    for att in input.new_attachments {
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
        prepared_new.push(prepared);
    }

    check_request_image_budget(acc.live_count, acc.total_base64_bytes, input.budget)
        .map_err(IpcError::invalid_input)?;

    let by_attachment_id = acc
        .resolved_by_id
        .into_iter()
        .filter_map(|(id, opt)| opt.map(|prepared| (id, prepared)))
        .collect();
    Ok(PreflightPreparedImages {
        by_attachment_id,
        new_attachments: prepared_new,
    })
}
