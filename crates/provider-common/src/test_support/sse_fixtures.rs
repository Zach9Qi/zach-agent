//! 三协议测试共用的 SSE 帧拼装夹具。

use serde_json::{Value, json};

/// 构造单帧标准 SSE 事件文本。
#[must_use]
pub fn sse_event(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

/// 构造一条最小 Anthropic 文本完成 SSE 流。
#[must_use]
pub fn anthropic_sse_text(text: &str) -> String {
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "text_delta", "text": text }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_a\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":5}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        delta = delta
    )
}

/// 构造一条单次 Anthropic `tool_use` SSE 流。
#[must_use]
pub fn anthropic_sse_tool_use(tool_use_id: &str, tool_name: &str, input: Value) -> String {
    let start = json!({
        "type": "content_block_start",
        "index": 0,
        "content_block": {
            "type": "tool_use",
            "id": tool_use_id,
            "name": tool_name,
            "input": {}
        }
    });
    let delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": {
            "type": "input_json_delta",
            "partial_json": input.to_string()
        }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_u\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":8,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {start}\n\n",
            "event: content_block_delta\n",
            "data: {delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":4}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        start = start,
        delta = delta
    )
}

/// 构造包含明文思考、加密密文思考与最终文本的 Anthropic SSE 流。
#[must_use]
pub fn anthropic_sse_thinking_and_text(
    thinking: &str,
    signature: &str,
    redacted_data: &str,
    text: &str,
) -> String {
    let thinking_delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "thinking_delta", "thinking": thinking }
    });
    let signature_delta = json!({
        "type": "content_block_delta",
        "index": 0,
        "delta": { "type": "signature_delta", "signature": signature }
    });
    let redacted_start = json!({
        "type": "content_block_start",
        "index": 1,
        "content_block": { "type": "redacted_thinking", "data": redacted_data }
    });
    let text_delta = json!({
        "type": "content_block_delta",
        "index": 2,
        "delta": { "type": "text_delta", "text": text }
    });
    format!(
        concat!(
            "event: message_start\n",
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_think\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":15,\"output_tokens\":0}}}}}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"thinking\",\"thinking\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {thinking_delta}\n\n",
            "event: content_block_delta\n",
            "data: {signature_delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n",
            "event: content_block_start\n",
            "data: {redacted_start}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":1}}\n\n",
            "event: content_block_start\n",
            "data: {{\"type\":\"content_block_start\",\"index\":2,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
            "event: content_block_delta\n",
            "data: {text_delta}\n\n",
            "event: content_block_stop\n",
            "data: {{\"type\":\"content_block_stop\",\"index\":2}}\n\n",
            "event: message_delta\n",
            "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":25}}}}\n\n",
            "event: message_stop\n",
            "data: {{\"type\":\"message_stop\"}}\n\n",
        ),
        thinking_delta = thinking_delta,
        signature_delta = signature_delta,
        redacted_start = redacted_start,
        text_delta = text_delta,
    )
}

/// 构造一条最小 OpenAI Chat Completions 文本完成 SSE 流。
#[must_use]
pub fn openai_chat_sse_text(model: &str, text: &str) -> String {
    let chunk1 = json!({
        "id": "chatcmpl-1",
        "model": model,
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }]
    });
    let chunk2 = json!({
        "id": "chatcmpl-1",
        "model": model,
        "object": "chat.completion.chunk",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12 }
    });
    format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n")
}

/// 构造一条最小 OpenAI Responses 文本完成 SSE 流。
#[must_use]
pub fn openai_responses_sse_text(model: &str, text: &str) -> String {
    let created = json!({
        "type": "response.created",
        "response": { "id": "resp_1", "model": model, "status": "in_progress" }
    });
    let added = json!({
        "type": "response.output_item.added",
        "output_index": 0,
        "item": { "id": "msg_1", "type": "message", "role": "assistant", "content": [] }
    });
    let part = json!({
        "type": "response.content_part.added",
        "output_index": 0,
        "content_index": 0,
        "part": { "type": "output_text", "text": "" }
    });
    let delta = json!({
        "type": "response.output_text.delta",
        "output_index": 0,
        "content_index": 0,
        "delta": text
    });
    let done = json!({
        "type": "response.content_part.done",
        "output_index": 0,
        "content_index": 0,
        "part": { "type": "output_text", "text": text }
    });
    let item_done = json!({
        "type": "response.output_item.done",
        "output_index": 0,
        "item": { "id": "msg_1", "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }
    });
    let completed = json!({
        "type": "response.completed",
        "response": {
            "id": "resp_1",
            "model": model,
            "status": "completed",
            "output": [{ "id": "msg_1", "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }],
            "usage": { "input_tokens": 10, "output_tokens": 5, "total_tokens": 15 }
        }
    });
    format!(
        "event: response.created\ndata: {created}\n\n\
         event: response.output_item.added\ndata: {added}\n\n\
         event: response.content_part.added\ndata: {part}\n\n\
         event: response.output_text.delta\ndata: {delta}\n\n\
         event: response.content_part.done\ndata: {done}\n\n\
         event: response.output_item.done\ndata: {item_done}\n\n\
         event: response.completed\ndata: {completed}\n\n"
    )
}
