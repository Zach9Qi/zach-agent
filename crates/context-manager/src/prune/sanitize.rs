//! 协议不变量预处理与用户轮次 / 原子工具组切分。

use std::collections::HashSet;

use agent_core::{ContentBlock, Message, Role};

/// 在协议清洗与微裁剪管线中随消息流转的序号跟踪包装器（合成摘要锚点为 `None`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SequencedMessage {
    pub seq: Option<u64>,
    pub message: Message,
}

fn is_non_empty_user_content(block: &ContentBlock) -> bool {
    match block {
        ContentBlock::Text { text } | ContentBlock::RuntimeContext { text } => !text.is_empty(),
        ContentBlock::Image { .. } | ContentBlock::ImageRef { .. } => true,
        ContentBlock::ToolUse { .. }
        | ContentBlock::ToolResult { .. }
        | ContentBlock::Thinking { .. }
        | ContentBlock::RedactedThinking { .. } => false,
    }
}

pub(crate) fn has_tool_result(msg: &Message) -> bool {
    msg.content
        .iter()
        .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
}

pub(crate) fn has_tool_use(msg: &Message) -> bool {
    msg.content
        .iter()
        .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
}

pub(crate) fn is_valid_user_anchor(msg: &Message) -> bool {
    msg.role == Role::User
        && !has_tool_result(msg)
        && msg.content.iter().any(is_non_empty_user_content)
}

pub(crate) fn is_tool_result_carrier(msg: &Message) -> bool {
    msg.role == Role::Tool || (msg.role == Role::User && has_tool_result(msg))
}

fn sanitize_assistant_non_tool_blocks(content: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content
        .into_iter()
        .filter(|block| match block {
            ContentBlock::Text { text } => !text.is_empty(),
            ContentBlock::Thinking { text, opaque } => !text.is_empty() || opaque.is_some(),
            ContentBlock::RedactedThinking { .. } => true,
            // 助手消息中的孤立 ToolUse（无配对）与错位 Image/ImageRef/ToolResult/RuntimeContext 一律剔除。
            ContentBlock::ToolUse { .. }
            | ContentBlock::Image { .. }
            | ContentBlock::ImageRef { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::RuntimeContext { .. } => false,
        })
        .collect()
}

fn sanitize_standalone_user_blocks(content: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content
        .into_iter()
        .filter(is_non_empty_user_content)
        .collect()
}

/// 协议不变量预处理（保留 `seq` 映射供上层计算增量锚点）：
/// 1. 仅允许 `Assistant[ToolUse]` 与紧随其后的连续工具结果消息群按 ID 严格 1:1 配对；
/// 2. 剥离孤立 `ToolResult`、缺失配对的残缺 `ToolUse`、角色错位块与空文本块，变空的消息整条移除；
/// 3. 丢弃首条有效 `User` 锚点前的全部前导碎片，保证输出要么为空要么以有效 `User` 开头。
pub(crate) fn sanitize_sequenced_history(history: Vec<SequencedMessage>) -> Vec<SequencedMessage> {
    let mut cleaned: Vec<SequencedMessage> = Vec::with_capacity(history.len());
    let mut idx = 0usize;

    while idx < history.len() {
        let item = &history[idx];
        match item.message.role {
            Role::Assistant if has_tool_use(&item.message) => {
                idx = sanitize_tool_pair_cluster(&history, idx, &mut cleaned);
            }
            Role::Assistant => {
                let filtered = sanitize_assistant_non_tool_blocks(item.message.content.clone());
                if !filtered.is_empty() {
                    cleaned.push(SequencedMessage {
                        seq: item.seq,
                        message: Message {
                            role: Role::Assistant,
                            content: filtered,
                        },
                    });
                }
                idx += 1;
            }
            Role::User => {
                let filtered = sanitize_standalone_user_blocks(item.message.content.clone());
                if !filtered.is_empty() {
                    cleaned.push(SequencedMessage {
                        seq: item.seq,
                        message: Message {
                            role: Role::User,
                            content: filtered,
                        },
                    });
                }
                idx += 1;
            }
            Role::Tool => {
                // 不紧随 Assistant[ToolUse] 的 Role::Tool 一律视为孤立结果，整条丢弃。
                idx += 1;
            }
        }
    }

    let Some(first_anchor) = cleaned
        .iter()
        .position(|item| is_valid_user_anchor(&item.message))
    else {
        return Vec::new();
    };
    if first_anchor > 0 {
        cleaned.drain(..first_anchor);
    }
    cleaned
}

fn sanitize_tool_pair_cluster(
    history: &[SequencedMessage],
    idx: usize,
    cleaned: &mut Vec<SequencedMessage>,
) -> usize {
    let item = &history[idx];
    // 收集本条 Assistant 合法且非空的 ToolUse ID（去重）。
    let mut expected_ids: HashSet<String> = HashSet::new();
    for block in &item.message.content {
        if let ContentBlock::ToolUse { id, .. } = block
            && !id.is_empty()
        {
            expected_ids.insert(id.clone());
        }
    }

    // 向前扫描紧随其后的连续工具结果承载消息群。
    let mut cluster_end = idx + 1;
    while cluster_end < history.len() && is_tool_result_carrier(&history[cluster_end].message) {
        cluster_end += 1;
    }

    // 计算该结果群中实际出现的已匹配 ID 集合。
    let mut matched_ids: HashSet<String> = HashSet::new();
    for follower in &history[idx + 1..cluster_end] {
        for block in &follower.message.content {
            if let ContentBlock::ToolResult { tool_use_id, .. } = block
                && expected_ids.contains(tool_use_id)
            {
                matched_ids.insert(tool_use_id.clone());
            }
        }
    }

    // 过滤 Assistant 块：保留非空文本/推理与已配对的 ToolUse（每个 ID 仅留首次出现）。
    let mut seen_use_ids: HashSet<String> = HashSet::new();
    let filtered_asst: Vec<ContentBlock> = item
        .message
        .content
        .iter()
        .filter(|block| match block {
            ContentBlock::Text { text } => !text.is_empty(),
            ContentBlock::Thinking { text, opaque } => !text.is_empty() || opaque.is_some(),
            ContentBlock::RedactedThinking { .. } => true,
            ContentBlock::ToolUse { id, .. } => {
                matched_ids.contains(id) && seen_use_ids.insert(id.clone())
            }
            ContentBlock::Image { .. }
            | ContentBlock::ImageRef { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::RuntimeContext { .. } => false,
        })
        .cloned()
        .collect();

    if !filtered_asst.is_empty() {
        cleaned.push(SequencedMessage {
            seq: item.seq,
            message: Message {
                role: Role::Assistant,
                content: filtered_asst,
            },
        });
    }

    // 过滤紧随的工具结果消息群：保留已配对 ToolResult（去重），若 User 混有合法文本/图片则保留。
    let mut seen_result_ids: HashSet<String> = HashSet::new();
    for follower in &history[idx + 1..cluster_end] {
        let filtered_content: Vec<ContentBlock> = match follower.message.role {
            Role::Tool => follower
                .message
                .content
                .iter()
                .filter(|block| match block {
                    ContentBlock::ToolResult { tool_use_id, .. } => {
                        matched_ids.contains(tool_use_id)
                            && seen_result_ids.insert(tool_use_id.clone())
                    }
                    _ => false,
                })
                .cloned()
                .collect(),
            Role::User => follower
                .message
                .content
                .iter()
                .filter(|block| match block {
                    ContentBlock::ToolResult { tool_use_id, .. } => {
                        matched_ids.contains(tool_use_id)
                            && seen_result_ids.insert(tool_use_id.clone())
                    }
                    other => is_non_empty_user_content(other),
                })
                .cloned()
                .collect(),
            Role::Assistant => Vec::new(),
        };

        if !filtered_content.is_empty() {
            cleaned.push(SequencedMessage {
                seq: follower.seq,
                message: Message {
                    role: follower.message.role,
                    content: filtered_content,
                },
            });
        }
    }

    cluster_end
}

pub(super) fn split_into_user_turns(messages: Vec<Message>) -> Vec<Vec<Message>> {
    let mut turns: Vec<Vec<Message>> = Vec::new();
    for msg in messages {
        if is_valid_user_anchor(&msg) || turns.is_empty() {
            turns.push(vec![msg]);
        } else if let Some(current) = turns.last_mut() {
            current.push(msg);
        }
    }
    turns
}

pub(super) fn partition_tail_groups(tail: Vec<Message>) -> Vec<Vec<Message>> {
    let mut groups: Vec<Vec<Message>> = Vec::new();
    let mut iter = tail.into_iter().peekable();
    while let Some(msg) = iter.next() {
        if msg.role == Role::Assistant && has_tool_use(&msg) {
            let mut group = vec![msg];
            while let Some(next) = iter.peek() {
                if is_tool_result_carrier(next) {
                    if let Some(res_msg) = iter.next() {
                        group.push(res_msg);
                    }
                } else {
                    break;
                }
            }
            groups.push(group);
        } else {
            groups.push(vec![msg]);
        }
    }
    groups
}
