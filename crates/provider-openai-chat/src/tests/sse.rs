#![cfg(test)]
#![allow(clippy::too_many_lines)]

use std::collections::VecDeque;

use agent_core::{
    ContentBlock, CoreError, ImageSource, Message, ModelRequest, ModelStreamEvent, PartialUsage,
    ProviderRecoveryAction, ResponseAccumulator, Role, SecretString, StopReason, StreamBlockDelta,
    StreamBlockKind, SystemPrompt, ToolResultContent,
};
use provider_common::{CONTEXT_LENGTH_EXCEEDED_CODE, SseEventDecoder};
use serde::Deserialize;
use serde_json::{Value, json};

use super::SseDecoder;
use crate::OpenAiChatConfig;
use crate::encode::encode_request;

fn decode_in_chunks_with_secret(
    raw: &[u8],
    chunk_size: usize,
    secret: Option<SecretString>,
) -> Vec<Result<ModelStreamEvent, CoreError>> {
    let mut decoder = SseDecoder::new();
    let mut queue = VecDeque::new();
    let mut items = Vec::new();
    for chunk in raw.chunks(chunk_size) {
        decoder.push_bytes(chunk, secret.as_ref(), &mut queue);
        while let Some(item) = queue.pop_front() {
            items.push(item);
        }
    }
    decoder.finish_eof(secret.as_ref(), &mut queue);
    while let Some(item) = queue.pop_front() {
        items.push(item);
    }
    items
}

fn decode_in_chunks(raw: &[u8], chunk_size: usize) -> Vec<Result<ModelStreamEvent, CoreError>> {
    decode_in_chunks_with_secret(raw, chunk_size, None)
}

#[test]
fn decodes_real_shape_fixture_byte_by_byte_with_crlf_and_roundtrips_followup_request() {
    let fixture = include_str!("../../tests/fixtures/reasoning_multi_tool_stream.sse");
    let crlf_bytes = fixture.replace('\n', "\r\n").into_bytes();

    // 按 1 字节 1 片喂入，确保多字节中文 UTF-8 与 \r\n 跨任意分片无损。
    let items = decode_in_chunks(&crlf_bytes, 1);
    let events: Vec<ModelStreamEvent> = items
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("合法真实形状 fixture 不应报错");

    match &events[0] {
        ModelStreamEvent::MessageStart {
            response_id,
            model,
            usage,
        } => {
            assert_eq!(response_id.as_deref(), Some("chatcmpl-0199realshape"));
            assert_eq!(model.as_deref(), Some("gpt-4o-2024-11-20"));
            assert_eq!(*usage, None);
        }
        other => panic!("预期首事件为 MessageStart，实际：{other:?}"),
    }

    // 验证合成的 IR 块 index 严格递增且互不冲突：Thinking(0), Text(1), Tool0(2), Tool1(3)
    let starts: Vec<(u32, &StreamBlockKind)> = events
        .iter()
        .filter_map(|ev| match ev {
            ModelStreamEvent::BlockStart { index, kind } => Some((*index, kind)),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 4);
    assert_eq!(starts[0], (0, &StreamBlockKind::Thinking));
    assert_eq!(starts[1], (1, &StreamBlockKind::Text));
    assert_eq!(
        starts[2],
        (
            2,
            &StreamBlockKind::ToolUse {
                id: "call_01read".into(),
                name: "read_file".into(),
            }
        )
    );
    assert_eq!(
        starts[3],
        (
            3,
            &StreamBlockKind::ToolUse {
                id: "call_02noop".into(),
                name: "get_status".into(),
            }
        )
    );

    // Chat Completions 兼容网关的 reasoning_content 严禁产出 ThinkingOpaque
    assert!(
        !events.iter().any(|ev| matches!(
            ev,
            ModelStreamEvent::BlockDelta {
                delta: StreamBlockDelta::ThinkingOpaque(_),
                ..
            }
        )),
        "reasoning_content 不得发出 ThinkingOpaque"
    );

    // 验证倒数第二块 finish_reason 与末块 usage 稀疏分离，互不冲刷
    let message_deltas: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            ModelStreamEvent::MessageDelta { stop_reason, usage } => {
                Some((stop_reason.clone(), *usage))
            }
            _ => None,
        })
        .collect();
    assert_eq!(message_deltas.len(), 2);
    assert_eq!(message_deltas[0], (Some(StopReason::ToolUse), None));
    assert_eq!(
        message_deltas[1],
        (
            None,
            Some(PartialUsage {
                input_tokens: Some(1500),
                output_tokens: Some(96),
                cache_read_tokens: Some(1000),
                cache_creation_tokens: None,
                reasoning_tokens: Some(42),
                total_tokens: Some(1596),
            })
        )
    );

    // 验证 [DONE] 触发时按序闭合全部未闭合块，再发出 MessageStop
    let tail = &events[events.len() - 5..];
    assert_eq!(
        tail,
        &[
            ModelStreamEvent::BlockStop { index: 0 },
            ModelStreamEvent::BlockStop { index: 1 },
            ModelStreamEvent::BlockStop { index: 2 },
            ModelStreamEvent::BlockStop { index: 3 },
            ModelStreamEvent::MessageStop,
        ]
    );

    // 经由 agent-core ResponseAccumulator 收敛
    let mut acc = ResponseAccumulator::new();
    for ev in &events {
        acc.push(ev).expect("ResponseAccumulator 推入事件失败");
    }
    let response = acc.finish().expect("ResponseAccumulator 收敛失败");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 1500);
    assert_eq!(response.usage.output_tokens, 96);
    assert_eq!(response.usage.cache_read_tokens, Some(1000));
    assert_eq!(response.usage.cache_creation_tokens, None);
    assert_eq!(response.usage.reasoning_tokens, Some(42));
    assert_eq!(response.usage.total_tokens, Some(1596));
    assert_eq!(
        response.content,
        vec![
            ContentBlock::Thinking {
                text: "先分析目录结构，再读取配置文件并列出状态。".into(),
                opaque: None,
            },
            ContentBlock::Text {
                text: "我来检查工作区配置。".into(),
            },
            ContentBlock::ToolUse {
                id: "call_01read".into(),
                name: "read_file".into(),
                input: json!({ "path": "配置/设置.json" }),
            },
            ContentBlock::ToolUse {
                id: "call_02noop".into(),
                name: "get_status".into(),
                input: json!({}),
            },
        ]
    );

    let serialized_resp = serde_json::to_string(&response).expect("序列化响应失败");
    assert!(
        !serialized_resp.contains('\u{FFFD}'),
        "多字节中文解码出现替换字符 U+FFFD：{serialized_resp}"
    );

    // 将收敛结果作为 Assistant 消息拼装多模态 ToolResult 重编码往返，并与预期 fixture 对比
    let followup = ModelRequest {
        model: "gpt-4o-2024-11-20".into(),
        system: Some(SystemPrompt::from_plain("你是桌面开发助手")),
        messages: vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "请检查配置与截图".into(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: response.content,
            },
            Message {
                role: Role::Tool,
                content: vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "call_01read".into(),
                        content: vec![
                            ToolResultContent::Text("读取成功：主题=dark".into()),
                            ToolResultContent::Image(ImageSource::Base64 {
                                media_type: "image/png".into(),
                                data: "iVBORw0KGgo=".into(),
                            }),
                            ToolResultContent::Image(ImageSource::Url {
                                url: "https://example.invalid/s.png".into(),
                            }),
                        ],
                        is_error: false,
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "call_02noop".into(),
                        content: vec![ToolResultContent::Text("文件无读取权限".into())],
                        is_error: true,
                    },
                ],
            },
        ],
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
        cache_policy: agent_core::PromptCachePolicy::default(),
    };

    let encoded = encode_request(&followup, &OpenAiChatConfig::default()).expect("往返重编码失败");
    let expected: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/followup_request_expected.json"
    ))
    .expect("解析 expected fixture 失败");
    assert_eq!(encoded, expected);
}

#[test]
fn maps_all_finish_reasons_and_unknown_other_from_fixture() {
    #[derive(Deserialize)]
    struct Case {
        wire_reason: String,
        sse: String,
    }

    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../tests/fixtures/finish_reasons_matrix.json"
    ))
    .expect("解析 finish_reasons_matrix.json 失败");
    assert_eq!(cases.len(), 6);

    for case in cases {
        let events: Vec<ModelStreamEvent> = decode_in_chunks(case.sse.as_bytes(), 7)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法 finish_reason 夹具解码失败");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入事件失败");
        }
        let response = acc.finish().expect("收敛失败");
        let expected = match case.wire_reason.as_str() {
            "stop" => StopReason::EndTurn,
            "tool_calls" | "function_call" => StopReason::ToolUse,
            "length" => StopReason::MaxTokens,
            "content_filter" => StopReason::ContentFilter,
            other => StopReason::Other(other.to_owned()),
        };
        assert_eq!(response.stop_reason, expected, "wire={}", case.wire_reason);
    }
}

#[test]
fn handles_sse_embedded_error_multiline_data_null_error_and_truncated_eof() {
    // 1. SSE 内嵌 error 映射且脱敏密钥
    let err_fixture = include_str!("../../tests/fixtures/stream_error.sse");
    let items = decode_in_chunks(err_fixture.as_bytes(), 11);
    let err = items
        .into_iter()
        .find_map(Result::err)
        .expect("SSE 内嵌 error 必须映射为 Err");
    match &err {
        CoreError::Provider {
            code,
            message,
            recovery,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("rate_limit_exceeded"));
            assert_eq!(*recovery, ProviderRecoveryAction::RateLimitedOrOverloaded);
            assert_eq!(*status_code, None);
            assert!(
                !message.contains("sk-proj-leak-probe-777888"),
                "SSE 错误消息未脱敏：{message}"
            );
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("预期 CoreError::Provider，实际：{other:?}"),
    }

    // 2. 多行 data: 拼接 JSON + `"error": null` 不误判为错误
    let multiline_sse = concat!(
        ": comment heartbeat\n",
        "data: {\n",
        "data:   \"id\": \"chatcmpl-ml\",\n",
        "data:   \"model\": \"gpt-4o\",\n",
        "data:   \"error\": null,\n",
        "data:   \"choices\": [{\"index\": 0, \"delta\": {\"content\": \"多行正常\"}, \"finish_reason\": \"stop\"}]\n",
        "data: }\n",
        "\n",
        "data: [DONE]\n\n",
    );
    let events: Vec<ModelStreamEvent> = decode_in_chunks(multiline_sse.as_bytes(), 5)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("多行合法 JSON 与 error: null 不应报错");
    let mut acc = ResponseAccumulator::new();
    for ev in &events {
        acc.push(ev).expect("推入失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(
        resp.content,
        vec![ContentBlock::Text {
            text: "多行正常".into()
        }]
    );

    // 3. 缺失 [DONE] 提前 EOF 返回可重试断流错误
    let truncated_sse = "data: {\"id\":\"chatcmpl-trunc\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"半截\"},\"finish_reason\":null}]}\n\n";
    let trunc_err = decode_in_chunks(truncated_sse.as_bytes(), 13)
        .into_iter()
        .find_map(Result::err)
        .expect("缺失 [DONE] 必须返回错误");
    assert!(matches!(
        trunc_err,
        CoreError::Provider {
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        }
    ));

    // 4. 非法 UTF-8 与非法 JSON 返回不可重试错误
    let invalid_utf8 = b"data: \xFF\xFE\n\n";
    let utf8_err = decode_in_chunks(invalid_utf8, 3)
        .into_iter()
        .find_map(Result::err)
        .expect("非法 UTF-8 必须报错");
    assert!(matches!(
        utf8_err,
        CoreError::Provider {
            recovery: ProviderRecoveryAction::Fatal,
            ..
        }
    ));

    let invalid_json = b"data: {not-valid-json}\n\n";
    let json_err = decode_in_chunks(invalid_json, 4)
        .into_iter()
        .find_map(Result::err)
        .expect("非法 JSON 必须报错");
    assert!(matches!(
        json_err,
        CoreError::Provider {
            recovery: ProviderRecoveryAction::Fatal,
            ..
        }
    ));
}

#[test]
fn handles_incomplete_tool_calls_duplicate_id_echo_and_reused_upstream_index() {
    // 1. 残缺 tool_calls（缺 id 或 function.name）在 [DONE] 时报错，不静默产出残缺工具调用
    let incomplete_tool = concat!(
        "data: {\"id\":\"chatcmpl-badtc\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: [DONE]",
    );
    let err = decode_in_chunks(incomplete_tool.as_bytes(), 17)
        .into_iter()
        .find_map(Result::err)
        .expect("缺少 id 与 name 的工具分片必须报错");
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            ..
        } if c == "invalid_sse_event"
    ));

    // 2. 同 index 重复回显相同 id 继续追加参数；同 index 换新 id 时另开新 IR 块；支持无尾随空行的 [DONE]
    let reused_index = concat!(
        "data: {\"id\":\"chatcmpl-reuse\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"tool_a\",\"arguments\":\"{\\\"k\\\":\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-reuse\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"tool_a\",\"arguments\":\"1}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-reuse\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_2\",\"type\":\"function\",\"function\":{\"name\":\"tool_b\",\"arguments\":\"{\\\"m\\\":2}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]",
    );
    let events: Vec<ModelStreamEvent> = decode_in_chunks(reused_index.as_bytes(), 9)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("合法复用 index 夹具应正常解码");
    let mut acc = ResponseAccumulator::new();
    for ev in &events {
        acc.push(ev).expect("推入事件失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(
        resp.content,
        vec![
            ContentBlock::ToolUse {
                id: "call_1".into(),
                name: "tool_a".into(),
                input: json!({ "k": 1 }),
            },
            ContentBlock::ToolUse {
                id: "call_2".into(),
                name: "tool_b".into(),
                input: json!({ "m": 2 }),
            },
        ]
    );
}

#[test]
fn tolerates_null_choices_and_indices_and_classifies_mid_line_eof_as_disconnected() {
    // 1. 兼容网关发出 `"choices": null` 带 usage，以及 choice/tool_call `index: null`
    let null_fields_sse = concat!(
        "data: {\"id\":\"chatcmpl-null\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":null,\"delta\":{\"content\":\"正常文本\",\"tool_calls\":[{\"index\":null,\"id\":\"call_null\",\"type\":\"function\",\"function\":{\"name\":\"ping\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"id\":\"chatcmpl-null\",\"model\":\"gpt-4o\",\"choices\":null,\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":20,\"total_tokens\":120}}\n\n",
        "data: [DONE]\n\n",
    );
    let events: Vec<ModelStreamEvent> = decode_in_chunks(null_fields_sse.as_bytes(), 13)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("choices: null 与 index: null 不应导致解码失败");
    let mut acc = ResponseAccumulator::new();
    for ev in &events {
        acc.push(ev).expect("推入事件失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(resp.stop_reason, StopReason::ToolUse);
    assert_eq!(resp.usage.input_tokens, 100);
    assert_eq!(resp.usage.output_tokens, 20);
    assert_eq!(resp.usage.total_tokens, Some(120));
    assert_eq!(
        resp.content,
        vec![
            ContentBlock::Text {
                text: "正常文本".into(),
            },
            ContentBlock::ToolUse {
                id: "call_null".into(),
                name: "ping".into(),
                input: json!({}),
            },
        ]
    );

    // 2. 半截 JSON 无换行处断流（EOF）必须归类为可重试 stream_disconnected
    let cut_mid_json =
        b"data: {\"id\":\"chatcmpl-cut\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello";
    let cut_json_err = decode_in_chunks(cut_mid_json, 19)
        .into_iter()
        .find_map(Result::err)
        .expect("半截 JSON EOF 必须报错");
    assert!(matches!(
        cut_json_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "stream_disconnected"
    ));

    // 3. 半个多字节 UTF-8 中文字符处断流（EOF）必须归类为可重试 stream_disconnected
    let mut cut_mid_utf8 =
        b"data: {\"id\":\"chatcmpl-utf8\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\""
            .to_vec();
    // '中' 的 UTF-8 为 [0xE4, 0xB8, 0xAD]，仅写入前 2 字节模拟 TCP 行中切断
    cut_mid_utf8.extend_from_slice(&[0xE4, 0xB8]);
    let cut_utf8_err = decode_in_chunks(&cut_mid_utf8, 11)
        .into_iter()
        .find_map(Result::err)
        .expect("半个 UTF-8 字符 EOF 必须报错");
    assert!(matches!(
        cut_utf8_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "stream_disconnected"
    ));
}

#[test]
fn redacts_unprefixed_active_secret_in_sse_embedded_and_plain_errors() {
    let secret = "gw-chat-custom-opaque-7744";
    let embedded = format!(
        "data: {{\"error\":{{\"code\":5001,\"type\":\"authentication_error\",\"message\":\"invalid key {secret} and Bearer tok_88失败原因\"}}}}\n\n"
    );
    let err =
        decode_in_chunks_with_secret(embedded.as_bytes(), 11, Some(SecretString::new(secret)))
            .into_iter()
            .find_map(Result::err)
            .expect("内嵌 error 必须返回 Err");
    match err {
        CoreError::Provider {
            code,
            message,
            recovery,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("5001"));
            assert_eq!(recovery, ProviderRecoveryAction::Fatal);
            assert!(!message.contains(secret), "残留自定义密钥：{message}");
            assert!(!message.contains("tok_88"));
            assert!(message.contains("失败原因"));
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("预期 Provider 错误，实际：{other:?}"),
    }

    let plain_eof = format!("event: error\ndata: denied custom secret {secret}");
    let plain_err =
        decode_in_chunks_with_secret(plain_eof.as_bytes(), 7, Some(SecretString::new(secret)))
            .into_iter()
            .find_map(Result::err)
            .expect("EOF 纯文本 error 必须返回 Err");
    assert!(!format!("{plain_err}").contains(secret));
    assert!(format!("{plain_err}").contains("[REDACTED]"));
}

#[test]
fn maps_context_overflow_finish_reasons_and_error_chunks_without_breaking_length() {
    // 1. 终态映射：普通 length（含 vLLM token id / max_tokens 详情）严格保留 MaxTokens，显式超窗才映射 ContextWindowExceeded
    let terminal_cases = [
        (
            "data: {\"id\":\"c1\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"截断\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
            StopReason::MaxTokens,
        ),
        (
            "data: {\"id\":\"c2\",\"model\":\"llama-3\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"截断\"},\"finish_reason\":\"length\",\"stop_reason\":128009,\"finish_details\":{\"type\":\"max_tokens\"}}]}\n\ndata: [DONE]\n\n",
            StopReason::MaxTokens,
        ),
        (
            "data: {\"id\":\"c3\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"context_length_exceeded\"}]}\n\ndata: [DONE]\n\n",
            StopReason::ContextWindowExceeded,
        ),
        (
            "data: {\"id\":\"c4\",\"model\":\"claude-proxy\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"model_context_window_exceeded\"}]}\n\ndata: [DONE]\n\n",
            StopReason::ContextWindowExceeded,
        ),
        (
            "data: {\"id\":\"c5\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"length\",\"finish_details\":{\"type\":\"context_length_exceeded\"}}]}\n\ndata: [DONE]\n\n",
            StopReason::ContextWindowExceeded,
        ),
        (
            "data: {\"id\":\"c6\",\"model\":\"vllm\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"length\",\"stop_reason\":\"context_window_exceeded\"}]}\n\ndata: [DONE]\n\n",
            StopReason::ContextWindowExceeded,
        ),
        (
            "data: {\"id\":\"c7\",\"model\":\"gw\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"length\",\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"overflow\"}}]}\n\ndata: [DONE]\n\n",
            StopReason::ContextWindowExceeded,
        ),
    ];

    for (sse, expected) in terminal_cases {
        let events: Vec<ModelStreamEvent> = decode_in_chunks(sse.as_bytes(), 11)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法终止流不应失败");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(resp.stop_reason, expected, "sse={sse}");
    }

    // 2. 顶层 error chunk、choices[0].error（OpenRouter 形态）与纯文本 event: error 超窗归一化与脱敏
    let secret = SecretString::new("gw-chat-overflow-secret-55");
    let error_chunks = [
        "data: {\"error\":{\"message\":\"This model's maximum context length is 128000 tokens. gw-chat-overflow-secret-55\",\"type\":\"invalid_request_error\",\"code\":\"context_length_exceeded\"}}\n\n",
        "data: {\"error\":{\"message\":\"prompt is too long: 150000 > 128000\",\"type\":\"server_error\"}}\n\n",
        "data: {\"id\":\"or1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"error\",\"error\":{\"code\":400,\"message\":\"Your input exceeds the context window of this model. gw-chat-overflow-secret-55\"}}]}\n\n",
        "event: error\ndata: {\"type\":\"invalid_request_error\",\"message\":\"prompt is too long: 213462 tokens > 200000 maximum\"}\n\n",
        "event: error\ndata: {\"type\":\"server_error\",\"message\":\"This model's maximum context length is 128000 tokens.\"}\n\n",
        "event: error\ndata: {\"type\":\"\",\"code\":\"context_length_exceeded\",\"message\":\"overflow\"}\n\n",
        "event: error\ndata: prompt is too long: 210000 tokens > 200000 maximum\n\n",
    ];

    for raw in error_chunks {
        let items = decode_in_chunks_with_secret(raw.as_bytes(), 9, Some(secret.clone()));
        assert!(
            !items.iter().any(|item| matches!(
                item,
                Ok(ModelStreamEvent::BlockStart { .. } | ModelStreamEvent::MessageStart { .. })
            )),
            "纯错误 chunk 不得在报错前发出 MessageStart/BlockStart：raw={raw}"
        );
        let err = items
            .into_iter()
            .find_map(Result::err)
            .expect("超窗错误帧必须返回 Err");
        match err {
            CoreError::Provider {
                code,
                message,
                recovery,
                ..
            } => {
                assert_eq!(
                    code.as_deref(),
                    Some(CONTEXT_LENGTH_EXCEEDED_CODE),
                    "raw={raw}"
                );
                assert_eq!(recovery, ProviderRecoveryAction::ContextOverflow);
                assert!(!message.contains("gw-chat-overflow-secret-55"));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }
    }

    // 2b. finish_reason=length 携带超窗 choices[0].error 但未发 [DONE] 即断流时，保留超窗错误而非误报为 stream_disconnected
    let missing_done_overflow = "data: {\"id\":\"gw1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"length\",\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"overflow\"}}]}\n\n";
    let missing_done_err = decode_in_chunks(missing_done_overflow.as_bytes(), 11)
        .into_iter()
        .find_map(Result::err)
        .expect("无 [DONE] 断流时必须吐出暂存的超窗错误");
    assert!(matches!(
        missing_done_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::ContextOverflow,
            ..
        } if c == CONTEXT_LENGTH_EXCEEDED_CODE
    ));

    // 3. 负样本：choices[0].error 为 TPM 限流时保留原错误语义且不误判为超窗
    let rate_limit_choice = "data: {\"id\":\"or2\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"error\",\"error\":{\"status\":429,\"code\":\"rate_limit_exceeded\",\"message\":\"Request too large on tokens per minute (TPM)\"}}]}\n\n";
    let err = decode_in_chunks(rate_limit_choice.as_bytes(), 13)
        .into_iter()
        .find_map(Result::err)
        .expect("限流帧必须报错");
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
            status_code: Some(429),
            ..
        } if c == "rate_limit_exceeded"
    ));
}

#[test]
fn falls_back_to_prompt_cache_hit_tokens_for_compat_gateways() {
    let sse = concat!(
        "data: {\"id\":\"ds-1\",\"model\":\"deepseek-chat\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":20,\"total_tokens\":1020,\"prompt_cache_hit_tokens\":768}}\n\n",
        "data: [DONE]\n\n"
    );
    let usage = decode_in_chunks(sse.as_bytes(), 17)
        .into_iter()
        .find_map(|item| match item.ok()? {
            ModelStreamEvent::MessageDelta { usage, .. } => usage,
            _ => None,
        })
        .expect("应解析出 DeepSeek 风格 usage");
    assert_eq!(usage.input_tokens, Some(1000));
    assert_eq!(usage.cache_read_tokens, Some(768));
}
