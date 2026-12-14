//! 第 2 层滚动增量明文摘要生成：复用会话激活模型、禁工具、关推理、防摘要超窗且支持取消。

use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;

use agent_core::{
    ActiveSkillReinjection, CancelToken, CompactionDetails, CompactionRecord, CompactionRequest,
    ContentBlock, CoreError, Message, ModelProvider, ModelRequest, ModelStreamEvent,
    ResponseAccumulator, Role, StoredMessage, SystemPrompt, ToolResultContent,
    compute_input_budget, effective_output_tokens, now_unix_ms,
};

use crate::config::{ContextManagerConfig, SUMMARY_OUTPUT_MAX_TOKENS, effective_budget_config};
use crate::estimate::{
    ImageTokenContext, estimate_request_tokens_for, estimate_system_tokens, estimate_text_tokens,
    take_utf8_prefix_within_tokens, take_utf8_suffix_within_tokens,
};

use super::active_skills::select_and_format_active_skills;
use super::file_inventory::collect_file_inventory;
use super::split::plan_compaction;
use super::waterline::{assemble_sequenced_messages, format_summary_anchor_message};

static COMPACTION_NONCE: AtomicU64 = AtomicU64::new(1);

const SUMMARY_SYSTEM_PROMPT: &str = "\
你是一个精准的会话上下文压缩器。\
请将历史对话与既有摘要整合成客观、紧凑、可跨模型恢复工作的明文结构化摘要。\
必须严格保留以下五个一级小节标题（即使某节暂无内容也简明写“无”）：\
\n## 当前目标与约束\n## 已完成进展与关键决策\n## 涉及文件与变更\n## 未解决问题与下一步\n## 用户指定保留重点\n\
禁止虚构未发生的结果或调用任何工具，直接输出明文 Markdown 摘要正文。";

/// 执行第 2 层安全切点摘要并产出新的 `CompactionRecord`。
pub(crate) async fn compact_context(
    config: &ContextManagerConfig,
    req: CompactionRequest,
    provider: &dyn ModelProvider,
    cancel: CancelToken,
) -> Result<Option<CompactionRecord>, CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let window = req
        .max_context_tokens
        .unwrap_or(config.budget.default_context_window);
    let base_budget_cfg = effective_budget_config(&config.budget, req.max_output_tokens);
    let _ = compute_input_budget(window, &base_budget_cfg)?;

    let mut sorted_history = req.history;
    sorted_history.sort_by_key(|m| m.seq);

    let img_ctx = Some(ImageTokenContext {
        protocol: req.protocol,
        model: &req.model,
    });
    let Some(plan) = plan_compaction(
        &sorted_history,
        req.latest_compaction.as_ref(),
        window,
        req.trigger_kind,
        config.keep_recent_tokens,
        img_ctx,
    ) else {
        return Ok(None);
    };

    let (read_files, modified_files) =
        collect_file_inventory(plan.to_summarize, req.latest_compaction.as_ref());

    let tokens_before = estimate_tokens_before(
        req.system.as_ref(),
        &req.tools,
        &sorted_history,
        req.latest_compaction.as_ref(),
        &req.authorized_skill_contents,
        img_ctx,
    );
    let (retained_skill_ids, _) =
        select_and_format_active_skills(&req.active_skill_ids, &req.authorized_skill_contents);

    let summary_reserve = effective_output_tokens(window, &base_budget_cfg)
        .min(u64::from(SUMMARY_OUTPUT_MAX_TOKENS))
        .max(1);
    let summary_budget_cfg = effective_budget_config(&config.budget, Some(summary_reserve));
    let summary_input_budget = compute_input_budget(window, &summary_budget_cfg)?;
    let summary_max_tokens = u32::try_from(summary_reserve).unwrap_or(SUMMARY_OUTPUT_MAX_TOKENS);

    let prompt_text = build_bounded_summary_prompt(
        req.latest_compaction
            .as_ref()
            .map(|c| c.summary_text.as_str()),
        plan.to_summarize,
        &read_files,
        &modified_files,
        req.focus_prompt.as_deref(),
        req.extra_instructions.as_deref(),
        summary_input_budget,
    );

    let summary_request = ModelRequest {
        model: req.model.clone(),
        system: Some(SystemPrompt::from_plain(SUMMARY_SYSTEM_PROMPT)),
        messages: vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: prompt_text }],
        }],
        tools: Vec::new(),
        max_tokens: Some(summary_max_tokens),
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };

    let response = execute_cancellable_summary_call(provider, summary_request, &cancel).await?;
    let summary_text = extract_summary_text(&response.content);
    if summary_text.trim().is_empty() {
        return Err(CoreError::Context {
            message: "上下文摘要生成失败：模型返回空白正文".into(),
        });
    }

    let created_at_ms = now_unix_ms();
    let nonce = COMPACTION_NONCE.fetch_add(1, Ordering::Relaxed);
    let mut record = CompactionRecord {
        id: format!("cmp-{created_at_ms}-{nonce}"),
        session_id: req.session_id,
        anchor_turn_seq: plan.anchor_turn_seq,
        source_max_seq: plan.source_max_seq,
        first_kept_seq: plan.first_kept_seq,
        summary_text,
        details: CompactionDetails {
            trigger_kind: req.trigger_kind,
            model: response.model.or(Some(req.model)),
            tokens_before,
            tokens_after: 0,
            usage: Some(response.usage),
            cost_micro_usd: None,
            read_files,
            modified_files,
            focus_prompt: req.focus_prompt,
            active_skill_ids: retained_skill_ids,
        },
        created_at_ms,
    };

    let post_img_ctx = Some(ImageTokenContext {
        protocol: req.protocol,
        model: record.details.model.as_deref().unwrap_or(""),
    });
    let anchor_msg = format_summary_anchor_message(&record, &req.authorized_skill_contents);
    let mut post_messages = Vec::with_capacity(1 + plan.kept.len());
    post_messages.push(anchor_msg);
    post_messages.extend(plan.kept.iter().map(|m| m.message.clone()));
    record.details.tokens_after = estimate_request_tokens_for(
        req.system.as_ref(),
        &req.tools,
        &post_messages,
        post_img_ctx,
    );

    record.validate()?;
    Ok(Some(record))
}

fn estimate_tokens_before(
    system: Option<&SystemPrompt>,
    tools: &[agent_core::ToolDefinition],
    sorted_history: &[StoredMessage],
    latest_compaction: Option<&CompactionRecord>,
    authorized_skill_contents: &BTreeMap<String, ActiveSkillReinjection>,
    img_ctx: Option<ImageTokenContext<'_>>,
) -> u64 {
    let assembled = assemble_sequenced_messages(
        sorted_history.to_vec(),
        latest_compaction,
        authorized_skill_contents,
    );
    let messages: Vec<Message> = assembled.into_iter().map(|m| m.message).collect();
    estimate_request_tokens_for(system, tools, &messages, img_ctx)
}

fn format_message_for_transcript(item: &StoredMessage) -> String {
    let role_tag = match item.message.role {
        Role::User => "User",
        Role::Assistant => "Assistant",
        Role::Tool => "Tool",
    };
    let mut parts = Vec::new();
    let mut image_index = 0usize;
    for block in &item.message.content {
        match block {
            ContentBlock::Text { text } if !text.is_empty() => parts.push(text.clone()),
            ContentBlock::Image { .. } => parts.push("[image]".into()),
            ContentBlock::ImageRef { .. } => {
                image_index += 1;
                parts.push(format!("[Image {image_index}]"));
            }
            ContentBlock::ToolUse { name, input, .. } => {
                let raw = serde_json::to_string(input).unwrap_or_else(|_| "{}".into());
                let clipped = take_utf8_prefix_within_tokens(&raw, 128);
                parts.push(format!("[ToolUse {name}: {clipped}]"));
            }
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let mut text_parts = Vec::new();
                for entry in content {
                    match entry {
                        ToolResultContent::Text(text) => {
                            let clipped = take_utf8_prefix_within_tokens(text, 256);
                            text_parts.push(clipped.to_owned());
                        }
                        ToolResultContent::Image(_) => text_parts.push("[image]".into()),
                        ToolResultContent::ImageRef(img_ref) => {
                            text_parts.push(format!(
                                "[image: {} {}x{}]",
                                img_ref.media_type, img_ref.width, img_ref.height
                            ));
                        }
                    }
                }
                let status = if *is_error { "error" } else { "ok" };
                parts.push(format!(
                    "[ToolResult {tool_use_id} ({status}): {}]",
                    text_parts.join(" ")
                ));
            }
            ContentBlock::Thinking { text, .. } if !text.is_empty() => {
                let clipped = take_utf8_prefix_within_tokens(text, 128);
                parts.push(format!("[Thinking: {clipped}]"));
            }
            ContentBlock::Thinking { .. }
            | ContentBlock::RedactedThinking { .. }
            | ContentBlock::Text { .. } => {}
        }
    }
    format!("[seq:{} {role_tag}] {}", item.seq, parts.join("\n"))
}

fn build_bounded_summary_prompt(
    previous_summary: Option<&str>,
    to_summarize: &[StoredMessage],
    read_files: &[String],
    modified_files: &[String],
    focus_prompt: Option<&str>,
    extra_instructions: Option<&str>,
    input_budget: u64,
) -> String {
    let mut header = String::new();
    if let Some(prev) = previous_summary.filter(|s| !s.trim().is_empty()) {
        header.push_str("<previous_summary>\n");
        header.push_str(take_utf8_prefix_within_tokens(
            prev,
            (input_budget / 3).max(64),
        ));
        header.push_str("\n</previous_summary>\n\n");
    }
    if let Some(focus) = focus_prompt.filter(|s| !s.trim().is_empty()) {
        header.push_str("<focus_prompt>\n");
        header.push_str(take_utf8_prefix_within_tokens(focus, 512));
        header.push_str("\n</focus_prompt>\n\n");
    }
    if let Some(extra) = extra_instructions.filter(|s| !s.trim().is_empty()) {
        header.push_str("<extra_instructions>\n");
        header.push_str(take_utf8_prefix_within_tokens(extra, 512));
        header.push_str("\n</extra_instructions>\n\n");
    }
    if !read_files.is_empty() || !modified_files.is_empty() {
        header.push_str("<file_inventory>\n");
        if !modified_files.is_empty() {
            header.push_str("modified: ");
            header.push_str(&modified_files.join(", "));
            header.push('\n');
        }
        if !read_files.is_empty() {
            header.push_str("read_only: ");
            header.push_str(&read_files.join(", "));
            header.push('\n');
        }
        header.push_str("</file_inventory>\n\n");
    }

    let transcript: String = to_summarize
        .iter()
        .map(format_message_for_transcript)
        .collect::<Vec<_>>()
        .join("\n---\n");

    let summary_system = SystemPrompt::from_plain(SUMMARY_SYSTEM_PROMPT);
    let wrapper_overhead = estimate_system_tokens(Some(&summary_system))
        .saturating_add(estimate_text_tokens(&header))
        .saturating_add(64);
    let transcript_budget = input_budget.saturating_sub(wrapper_overhead);
    let bounded_transcript = if estimate_text_tokens(&transcript) <= transcript_budget {
        transcript
    } else if transcript_budget <= 16 {
        take_utf8_suffix_within_tokens(&transcript, transcript_budget).to_owned()
    } else {
        let marker = "\n...[更早待摘要对话已按预算预截断]...\n";
        let kept_budget = transcript_budget.saturating_sub(estimate_text_tokens(marker));
        let suffix = take_utf8_suffix_within_tokens(&transcript, kept_budget);
        format!("{marker}{suffix}")
    };

    format!("{header}<transcript>\n{bounded_transcript}\n</transcript>")
}

async fn race_cancel<F: Future>(cancel: &CancelToken, fut: F) -> Result<F::Output, CoreError> {
    let mut fut = Box::pin(fut);
    let mut cancel_fut = Box::pin(cancel.cancelled());
    poll_fn(|cx| {
        if cancel.is_cancelled() || cancel_fut.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(CoreError::Cancelled));
        }
        match fut.as_mut().poll(cx) {
            Poll::Ready(val) => Poll::Ready(Ok(val)),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

async fn execute_cancellable_summary_call(
    provider: &dyn ModelProvider,
    request: ModelRequest,
    cancel: &CancelToken,
) -> Result<agent_core::ModelResponse, CoreError> {
    let mut stream = race_cancel(cancel, provider.stream(request, cancel.clone())).await??;
    let mut acc = ResponseAccumulator::new();
    let mut cancel_fut = Box::pin(cancel.cancelled());

    loop {
        let next: Result<Option<ModelStreamEvent>, CoreError> = poll_fn(|cx| {
            if cancel.is_cancelled() || cancel_fut.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(CoreError::Cancelled));
            }
            match stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(res)) => Poll::Ready(res.map(Some)),
                Poll::Ready(None) => Poll::Ready(Ok(None)),
                Poll::Pending => Poll::Pending,
            }
        })
        .await;

        match next? {
            Some(ev) => acc.push(&ev)?,
            None => break,
        }
    }

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    acc.finish()
}

fn extract_summary_text(blocks: &[ContentBlock]) -> String {
    let parts: Vec<&str> = blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect();
    parts.join("\n")
}
