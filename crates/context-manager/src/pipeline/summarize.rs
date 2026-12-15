//! 第 2 层滚动增量明文摘要生成：优先复用主对话前缀热缓存（Forked Compaction），
//! 超窗、含未水化图或异常输出时降级至禁用缓存写入的有界 `<transcript>` 兜底（ADR-0033 第 3 节）。

use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use std::time::Duration;

use agent_core::{
    ActiveSkillReinjection, CancelToken, CompactionDetails, CompactionRecord, CompactionRequest,
    CompactionTriggerKind, ContentBlock, ContextBudgetConfig, CoreError, Message, ModelProvider,
    ModelRequest, ModelResponse, ModelStreamEvent, PromptCachePolicy, ResponseAccumulator,
    RetryDecision, RetryPolicy, RetrySleeper, Role, StopReason, StoredMessage, SystemPrompt,
    ToolResultContent, compute_input_budget, effective_output_tokens, now_unix_ms,
};

use crate::config::{
    ContextManagerConfig, SUMMARY_OUTPUT_MAX_TOKENS, SUMMARY_OUTPUT_MAX_TOKENS_WITH_REASONING,
    effective_budget_config,
};
use crate::estimate::{
    ImageTokenContext, estimate_request_tokens_for, estimate_system_tokens, estimate_text_tokens,
    take_utf8_prefix_within_tokens, take_utf8_suffix_within_tokens,
};
use crate::prune::sanitize_sequenced_history;

use super::active_skills::select_and_format_active_skills;
use super::file_inventory::collect_file_inventory;
use super::micro_prune::apply_micro_prune;
use super::split::plan_compaction;
use super::waterline::{assemble_sequenced_messages, format_summary_anchor_message};

static COMPACTION_NONCE: AtomicU64 = AtomicU64::new(1);

const SUMMARY_SYSTEM_PROMPT: &str = "\
你是一个精准的会话上下文压缩器。\
请将历史对话与既有摘要整合成客观、紧凑、可跨模型恢复工作的明文结构化摘要。\
必须严格保留以下五个一级小节标题（即使某节暂无内容也简明写“无”）：\
\n## 当前目标与约束\n## 已完成进展与关键决策\n## 涉及文件与变更\n## 未解决问题与下一步\n## 用户指定保留重点\n\
禁止虚构未发生的结果或调用任何工具，直接输出明文 Markdown 摘要正文。";

const FORKED_SUMMARY_PROMPT_HEAD: &str = "\
[Context Compaction Request]\n\
请暂停工具调用，不要调用任何工具，直接将以上历史对话与既有摘要整合成一份客观、紧凑、可跨模型恢复工作的明文 Markdown 交接摘要。\n\
近期尾轮对话会原样保留在后续上下文中，请着重提炼较早阶段的目标、决策、改动与未决事项，并确保与当前进度衔接。\n\
必须严格包含以下五个二级小节标题（某节暂无内容也简明写“无”）：\n\
## 当前目标与约束\n\
## 已完成进展与关键决策\n\
## 涉及文件与变更\n\
## 未解决问题与下一步\n\
## 用户指定保留重点\n\
禁止虚构未发生的结果，直接输出摘要正文。";

/// 执行第 2 层安全切点摘要并产出新的 `CompactionRecord`。
pub(crate) async fn compact_context(
    config: &ContextManagerConfig,
    mut req: CompactionRequest,
    provider: &dyn ModelProvider,
    cancel: CancelToken,
    retry_sleeper: Option<&dyn RetrySleeper>,
) -> Result<Option<CompactionRecord>, CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let window = req
        .max_context_tokens
        .unwrap_or(config.budget.default_context_window);
    let base_budget_cfg = effective_budget_config(&config.budget, req.max_output_tokens);
    let main_input_budget = compute_input_budget(window, &base_budget_cfg)?;

    let mut sorted_history = std::mem::take(&mut req.history);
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

    let summary_cap = if req.reasoning.is_some() {
        SUMMARY_OUTPUT_MAX_TOKENS_WITH_REASONING
    } else {
        SUMMARY_OUTPUT_MAX_TOKENS
    };
    let (forked_input_budget, forked_max_tokens) =
        compute_summary_budget(window, &base_budget_cfg, &config.budget, summary_cap)?;
    let (fallback_input_budget, fallback_max_tokens) = compute_summary_budget(
        window,
        &base_budget_cfg,
        &config.budget,
        SUMMARY_OUTPUT_MAX_TOKENS,
    )?;

    let forked_result = if req.trigger_kind != CompactionTriggerKind::OverflowRecovery {
        try_forked_summary_call(
            config,
            &req,
            &sorted_history,
            main_input_budget,
            forked_input_budget,
            forked_max_tokens,
            &read_files,
            &modified_files,
            img_ctx,
            provider,
            &cancel,
            retry_sleeper,
        )
        .await?
    } else {
        None
    };

    let (response, summary_text) = match forked_result {
        Some(pair) => pair,
        None => {
            execute_fallback_summary_call(
                &req,
                plan.to_summarize,
                &read_files,
                &modified_files,
                fallback_input_budget,
                fallback_max_tokens,
                provider,
                &cancel,
                retry_sleeper,
            )
            .await?
        }
    };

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

fn compute_summary_budget(
    window: u64,
    base_budget_cfg: &ContextBudgetConfig,
    budget_cfg: &ContextBudgetConfig,
    cap: u32,
) -> Result<(u64, u32), CoreError> {
    let reserve = effective_output_tokens(window, base_budget_cfg)
        .min(u64::from(cap))
        .max(1);
    let summary_cfg = effective_budget_config(budget_cfg, Some(reserve));
    let input_budget = compute_input_budget(window, &summary_cfg)?;
    let max_tokens = u32::try_from(reserve).unwrap_or(cap);
    Ok((input_budget, max_tokens))
}

#[allow(clippy::too_many_arguments)]
async fn execute_fallback_summary_call(
    req: &CompactionRequest,
    to_summarize: &[StoredMessage],
    read_files: &[String],
    modified_files: &[String],
    fallback_input_budget: u64,
    fallback_max_tokens: u32,
    provider: &dyn ModelProvider,
    cancel: &CancelToken,
    retry_sleeper: Option<&dyn RetrySleeper>,
) -> Result<(ModelResponse, String), CoreError> {
    let prompt_text = build_bounded_summary_prompt(
        req.latest_compaction
            .as_ref()
            .map(|c| c.summary_text.as_str()),
        to_summarize,
        read_files,
        modified_files,
        req.focus_prompt.as_deref(),
        req.extra_instructions.as_deref(),
        fallback_input_budget,
    );
    let fallback_request = ModelRequest {
        model: req.model.clone(),
        system: Some(SystemPrompt::from_plain(SUMMARY_SYSTEM_PROMPT)),
        messages: vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: prompt_text }],
        }],
        tools: Vec::new(),
        max_tokens: Some(fallback_max_tokens),
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
        // 一次性冷启动转录本绝不会被二次复用，禁用缓存避免 Anthropic 1.25x 写溢价。
        cache_policy: PromptCachePolicy::Disabled,
    };
    let resp =
        execute_cancellable_summary_call(provider, fallback_request, cancel, retry_sleeper).await?;
    let text = extract_summary_text(&resp.content);
    if text.trim().is_empty() {
        return Err(CoreError::Context {
            message: "上下文摘要生成失败：模型返回空白正文".into(),
        });
    }
    Ok((resp, text))
}

fn contains_unhydrated_image_ref(messages: &[Message]) -> bool {
    messages.iter().any(|msg| {
        msg.content.iter().any(|block| match block {
            ContentBlock::ImageRef { .. } => true,
            ContentBlock::ToolResult { content, .. } => content
                .iter()
                .any(|item| matches!(item, ToolResultContent::ImageRef(_))),
            _ => false,
        })
    })
}

fn build_forked_summary_instruction(
    read_files: &[String],
    modified_files: &[String],
    focus_prompt: Option<&str>,
    extra_instructions: Option<&str>,
) -> String {
    let mut out = String::from(FORKED_SUMMARY_PROMPT_HEAD);
    if let Some(focus) = focus_prompt.filter(|s| !s.trim().is_empty()) {
        out.push_str("\n\n<focus_prompt>\n");
        out.push_str(take_utf8_prefix_within_tokens(focus, 512));
        out.push_str("\n</focus_prompt>");
    }
    if let Some(extra) = extra_instructions.filter(|s| !s.trim().is_empty()) {
        out.push_str("\n\n<extra_instructions>\n");
        out.push_str(take_utf8_prefix_within_tokens(extra, 512));
        out.push_str("\n</extra_instructions>");
    }
    if !read_files.is_empty() || !modified_files.is_empty() {
        out.push_str("\n\n<file_inventory>\n");
        if !modified_files.is_empty() {
            out.push_str("modified: ");
            out.push_str(&modified_files.join(", "));
            out.push('\n');
        }
        if !read_files.is_empty() {
            out.push_str("read_only: ");
            out.push_str(&read_files.join(", "));
            out.push('\n');
        }
        out.push_str("</file_inventory>");
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn try_forked_summary_call(
    config: &ContextManagerConfig,
    req: &CompactionRequest,
    sorted_history: &[StoredMessage],
    main_input_budget: u64,
    forked_input_budget: u64,
    forked_max_tokens: u32,
    read_files: &[String],
    modified_files: &[String],
    img_ctx: Option<ImageTokenContext<'_>>,
    provider: &dyn ModelProvider,
    cancel: &CancelToken,
    retry_sleeper: Option<&dyn RetrySleeper>,
) -> Result<Option<(ModelResponse, String)>, CoreError> {
    let assembled = assemble_sequenced_messages(
        sorted_history.to_vec(),
        req.latest_compaction.as_ref(),
        &req.authorized_skill_contents,
    );
    let mut cleaned = sanitize_sequenced_history(assembled);
    if cleaned.is_empty() {
        return Ok(None);
    }
    if config.micro_prune_enabled {
        let _ = apply_micro_prune(
            config,
            &mut cleaned,
            main_input_budget,
            &req.active_skill_ids,
        );
    }
    let mut messages: Vec<Message> = cleaned.into_iter().map(|item| item.message).collect();
    if contains_unhydrated_image_ref(&messages) {
        return Ok(None);
    }
    let instruction = build_forked_summary_instruction(
        read_files,
        modified_files,
        req.focus_prompt.as_deref(),
        req.extra_instructions.as_deref(),
    );
    messages.push(Message {
        role: Role::User,
        content: vec![ContentBlock::Text { text: instruction }],
    });

    if estimate_request_tokens_for(req.system.as_ref(), &req.tools, &messages, img_ctx)
        > forked_input_budget
    {
        return Ok(None);
    }

    let forked_request = ModelRequest {
        model: req.model.clone(),
        system: req.system.clone(),
        messages,
        tools: req.tools.clone(),
        max_tokens: Some(forked_max_tokens),
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: req.reasoning.clone(),
        cache_policy: req.cache_policy,
    };

    match execute_cancellable_summary_call(provider, forked_request, cancel, retry_sleeper).await {
        Ok(resp) => {
            let text = extract_summary_text(&resp.content);
            let has_tool_use = resp
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolUse { .. }));
            if !text.trim().is_empty()
                && !has_tool_use
                && resp.stop_reason != StopReason::ContextWindowExceeded
            {
                Ok(Some((resp, text)))
            } else {
                Ok(None)
            }
        }
        Err(CoreError::Cancelled) => Err(CoreError::Cancelled),
        Err(err) if err.is_context_window_exceeded() => Ok(None),
        Err(err) => Err(err),
    }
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
            | ContentBlock::RuntimeContext { .. }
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
    retry_sleeper: Option<&dyn RetrySleeper>,
) -> Result<ModelResponse, CoreError> {
    let policy = RetryPolicy::summary_default();
    let mut retries_used: u32 = 0;
    loop {
        match execute_single_summary_attempt(provider, request.clone(), cancel).await {
            Ok(resp) => return Ok(resp),
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(_) if cancel.is_cancelled() => return Err(CoreError::Cancelled),
            Err(err) => match policy.decide(&err, retries_used) {
                RetryDecision::Retry { delay_ms, .. } => {
                    if let Some(sleeper) = retry_sleeper {
                        race_cancel(cancel, sleeper.sleep(Duration::from_millis(delay_ms))).await?;
                    } else if cancel.is_cancelled() {
                        return Err(CoreError::Cancelled);
                    }
                    provider.reset_transport();
                    retries_used = retries_used.saturating_add(1);
                }
                RetryDecision::Abort(final_err) => return Err(final_err),
            },
        }
    }
}

async fn execute_single_summary_attempt(
    provider: &dyn ModelProvider,
    request: ModelRequest,
    cancel: &CancelToken,
) -> Result<ModelResponse, CoreError> {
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
