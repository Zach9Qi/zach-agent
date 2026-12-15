#![cfg(test)]

use std::collections::VecDeque;

use agent_core::{
    ContentBlock, CoreError, ImageSource, Message, ModelRequest, ModelStreamEvent, PartialUsage,
    ProtocolKind, ProviderRecoveryAction, ReasoningOpaque, ResponseAccumulator, Role, SecretString,
    StopReason, StreamBlockDelta, SystemPrompt, ToolResultContent,
};
use provider_common::{CONTEXT_LENGTH_EXCEEDED_CODE, SseEventDecoder};
use serde::Deserialize;
use serde_json::{Value, json};

use super::SseDecoder;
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
    let fixture = include_str!("../../tests/fixtures/thinking_tool_use_stream.sse");
    let crlf_bytes = fixture.replace('\n', "\r\n").into_bytes();

    // 按 1 字节 1 片喂入，确保多字节中文 UTF-8 与 \r\n 跨任意分片无损且不产生 U+FFFD。
    let items = decode_in_chunks(&crlf_bytes, 1);
    let events: Vec<ModelStreamEvent> = items
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("合法真实形状 fixture 不应报错");

    // 校验 message_start 归一化总输入 = 320 + 180 + 1000 = 1500
    match &events[0] {
        ModelStreamEvent::MessageStart {
            response_id,
            model,
            usage: Some(u),
        } => {
            assert_eq!(response_id.as_deref(), Some("msg_0199realshape"));
            assert_eq!(model.as_deref(), Some("claude-sonnet-4-5-20250929"));
            assert_eq!(
                *u,
                PartialUsage {
                    input_tokens: Some(1500),
                    output_tokens: Some(2),
                    cache_read_tokens: Some(1000),
                    cache_creation_tokens: Some(180),
                    reasoning_tokens: None,
                    total_tokens: None,
                }
            );
        }
        other => panic!("预期首事件为 MessageStart，实际：{other:?}"),
    }

    // 校验两段 signature_delta 在 BlockStop(0) 前合并成单个 ThinkingOpaque
    let stop_zero_pos = events
        .iter()
        .position(|e| matches!(e, ModelStreamEvent::BlockStop { index: 0 }))
        .expect("必须存在 BlockStop(0)");
    assert_eq!(
        events[stop_zero_pos - 1],
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                protocol: ProtocolKind::AnthropicMessages,
                payload: "EqQBCgIYAhIM9876543210abcdef==".into(),
                item_id: None,
            }),
        }
    );

    // 校验 message_delta 中未重发的输入与缓存字段恒为 None，避免冲刷 message_start 用量
    let message_delta = events
        .iter()
        .find(|e| matches!(e, ModelStreamEvent::MessageDelta { .. }))
        .expect("必须存在 MessageDelta");
    match message_delta {
        ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::ToolUse),
            usage: Some(u),
        } => {
            assert_eq!(u.input_tokens, None);
            assert_eq!(u.cache_read_tokens, None);
            assert_eq!(u.cache_creation_tokens, None);
            assert_eq!(u.output_tokens, Some(96));
        }
        other => panic!("预期仅含 output_tokens 的 MessageDelta，实际：{other:?}"),
    }

    // 通过 agent-core ResponseAccumulator 收敛并断言中文无损（无 U+FFFD）
    let mut acc = ResponseAccumulator::new();
    for ev in &events {
        acc.push(ev).expect("ResponseAccumulator 推入事件失败");
    }
    let response = acc.finish().expect("ResponseAccumulator 收敛失败");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 1500);
    assert_eq!(response.usage.output_tokens, 96);
    assert_eq!(response.usage.cache_read_tokens, Some(1000));
    assert_eq!(response.usage.cache_creation_tokens, Some(180));

    let serialized_resp = serde_json::to_string(&response).expect("序列化响应失败");
    assert!(
        !serialized_resp.contains('\u{FFFD}'),
        "多字节中文解码出现替换字符 U+FFFD：{serialized_resp}"
    );

    // 拼装为 Assistant Message + 多模态 ToolResult 重新编码，与预期 fixture 精确对比往返
    let followup = ModelRequest {
        model: "claude-sonnet-4-5-20250929".into(),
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
                        tool_use_id: "toolu_01A09q90qw90lq917835lq9".into(),
                        content: vec![
                            ToolResultContent::Text("读取成功：主题=dark".into()),
                            ToolResultContent::Image(ImageSource::Base64 {
                                media_type: "image/png".into(),
                                data: "iVBORw0KGgo=".into(),
                            }),
                        ],
                        is_error: false,
                    },
                    ContentBlock::ToolResult {
                        tool_use_id: "toolu_02_err".into(),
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

    let encoded = encode_request(&followup).expect("往返重编码失败");
    let expected: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/multimodal_followup_expected.json"
    ))
    .expect("解析 expected fixture 失败");
    assert_eq!(encoded, expected);
}

#[test]
fn maps_all_seven_stop_reasons_and_unknown_other_from_fixture() {
    #[derive(Deserialize)]
    struct Case {
        wire_reason: String,
        sse: String,
    }

    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../tests/fixtures/stop_reasons_matrix.json"
    ))
    .expect("解析 stop_reasons_matrix.json 失败");
    assert_eq!(cases.len(), 8);

    for case in cases {
        let events: Vec<ModelStreamEvent> = decode_in_chunks(case.sse.as_bytes(), 7)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法 stop_reason 夹具解码失败");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入事件失败");
        }
        let response = acc.finish().expect("收敛失败");
        let expected = match case.wire_reason.as_str() {
            "end_turn" => StopReason::EndTurn,
            "tool_use" => StopReason::ToolUse,
            "max_tokens" => StopReason::MaxTokens,
            "stop_sequence" => StopReason::StopSequence,
            "refusal" => StopReason::ContentFilter,
            "pause_turn" => StopReason::PauseTurn,
            "model_context_window_exceeded" => StopReason::ContextWindowExceeded,
            other => StopReason::Other(other.to_owned()),
        };
        assert_eq!(response.stop_reason, expected, "wire={}", case.wire_reason);
    }
}

#[test]
fn maps_sse_error_event_and_supports_multiline_data_and_truncated_eof() {
    let err_fixture = include_str!("../../tests/fixtures/stream_error.sse");
    let items = decode_in_chunks(err_fixture.as_bytes(), 11);
    let err = items
        .into_iter()
        .find_map(Result::err)
        .expect("SSE event: error 必须映射为 Err");
    match err {
        CoreError::Provider {
            code,
            message,
            recovery,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("overloaded_error"));
            assert!(message.contains("Overloaded"));
            assert_eq!(recovery, ProviderRecoveryAction::RateLimitedOrOverloaded);
            assert_eq!(status_code, None);
        }
        other => panic!("预期 CoreError::Provider，实际：{other:?}"),
    }

    // 多行 data: 拼接合法 JSON
    let multiline_sse = concat!(
        ": keep-alive comment\n",
        "event: message_start\n",
        "data: {\n",
        "data:   \"type\": \"message_start\",\n",
        "data:   \"message\": {\"id\": \"msg_ml\", \"model\": \"claude-sonnet-4-5\", \"usage\": {\"input_tokens\": 12, \"output_tokens\": 1}}\n",
        "data: }\n",
        "\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}\n",
        "\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n",
        "\n",
    );
    let ml_events: Vec<ModelStreamEvent> = decode_in_chunks(multiline_sse.as_bytes(), 5)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("多行 data: 必须解析成功");
    assert_eq!(ml_events.len(), 3);

    // 半路断流（未收到 message_stop）在 EOF 必须报错
    let truncated = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_cut\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n",
        "\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n",
        "\n",
    );
    let cut_err = decode_in_chunks(truncated.as_bytes(), 9)
        .into_iter()
        .find_map(Result::err)
        .expect("缺少 message_stop 的截断流必须在 EOF 报错");
    assert!(matches!(
        cut_err,
        CoreError::Provider {
            recovery: ProviderRecoveryAction::TransientTransport,
            status_code: None,
            ..
        }
    ));

    // 测试空工具入参（无 input_json_delta）经 ResponseAccumulator 归一为 {}
    let zero_arg_tool_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_z\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_z\",\"name\":\"pwd\",\"input\":{}}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":4}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let mut acc = ResponseAccumulator::new();
    for ev in decode_in_chunks(zero_arg_tool_sse.as_bytes(), 13) {
        acc.push(&ev.expect("解码失败")).expect("推入失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(
        resp.content,
        vec![ContentBlock::ToolUse {
            id: "toolu_z".into(),
            name: "pwd".into(),
            input: json!({}),
        }]
    );
}

#[test]
fn skips_unknown_content_blocks_without_breaking_accumulator() {
    // 含未知扩展块（分别夹带已知 input_json_delta 与未知 delta）及后续正常 text 块，
    // 必须屏蔽未知块的 delta 与 stop，使 ResponseAccumulator 完整收敛。
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_unk\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":20,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srv_1\",\"name\":\"web_search\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"q\\\":\\\"rust\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"web_search_tool_result\",\"content\":[]}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"citations_delta\",\"citation\":{}}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"text_delta\",\"text\":\"正常回复\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":8}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    let events: Vec<ModelStreamEvent> = decode_in_chunks(sse.as_bytes(), 17)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("含未知扩展块的 SSE 流应正常解码");
    let mut acc = ResponseAccumulator::new();
    for ev in &events {
        acc.push(ev).expect("ResponseAccumulator 不应因未知块报错");
    }
    let resp = acc.finish().expect("收敛应成功");
    assert_eq!(
        resp.content,
        vec![ContentBlock::Text {
            text: "正常回复".into()
        }]
    );
}

#[test]
fn covers_non_retryable_sse_error_invalid_utf8_malformed_json_and_prefilled_tool_input() {
    // 1. 非可重试 SSE error + 脱敏
    let non_retryable_err = concat!(
        "event: error\n",
        "data: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"bad Bearer secret_sse_token_99\"}}\n\n",
    );
    let err = decode_in_chunks(non_retryable_err.as_bytes(), 19)
        .into_iter()
        .find_map(Result::err)
        .expect("invalid_request_error 必须返回 Err");
    match err {
        CoreError::Provider {
            code,
            message,
            recovery,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("invalid_request_error"));
            assert_eq!(recovery, ProviderRecoveryAction::Fatal);
            assert_eq!(status_code, None);
            assert!(!message.contains("secret_sse_token_99"));
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("预期非可重试 CoreError::Provider，实际：{other:?}"),
    }

    // 2. 非法 UTF-8 字节流
    let invalid_utf8: &[u8] = b"event: message_start\ndata: \xFF\xFE\n\n";
    let utf8_err = decode_in_chunks(invalid_utf8, 7)
        .into_iter()
        .find_map(Result::err)
        .expect("非法 UTF-8 必须返回 Err");
    assert!(matches!(
        utf8_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            status_code: None,
            ..
        } if c == "invalid_utf8"
    ));

    // 3. 畸形 JSON data 帧
    let malformed_json = b"event: message_start\ndata: {not valid json\n\n";
    let json_err = decode_in_chunks(malformed_json, 9)
        .into_iter()
        .find_map(Result::err)
        .expect("畸形 JSON 必须返回 Err");
    assert!(matches!(
        json_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            status_code: None,
            ..
        } if c == "invalid_sse_json"
    ));

    // 4. 代理网关在 content_block_start 预填非空 tool_use.input 且不发 input_json_delta
    let prefilled_tool_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_pre\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_pre\",\"name\":\"read_file\",\"input\":{\"path\":\"README.md\"}}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":6}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let mut acc = ResponseAccumulator::new();
    for ev in decode_in_chunks(prefilled_tool_sse.as_bytes(), 11) {
        acc.push(&ev.expect("解码失败")).expect("推入失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(
        resp.content,
        vec![ContentBlock::ToolUse {
            id: "toolu_pre".into(),
            name: "read_file".into(),
            input: json!({ "path": "README.md" }),
        }]
    );
}

#[test]
fn classifies_mid_utf8_and_mid_json_eof_as_stream_disconnected_and_redacts_active_secret() {
    // 1. 半截多字节 UTF-8 中文字符处 EOF 断流 -> 统一归类为可重试 stream_disconnected（而非 invalid_utf8）
    let mut cut_utf8 =
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\""
            .to_vec();
    // '中' 的 UTF-8 为 [0xE4, 0xB8, 0xAD]，仅写入前 2 字节模拟 TCP 行中切断
    cut_utf8.extend_from_slice(&[0xE4, 0xB8]);
    let utf8_eof_err = decode_in_chunks(&cut_utf8, 7)
        .into_iter()
        .find_map(Result::err)
        .expect("半截 UTF-8 EOF 必须报错");
    assert!(matches!(
        utf8_eof_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "stream_disconnected"
    ));

    // 2. 半截 JSON 帧处 EOF 断流 -> 统一归类为可重试 stream_disconnected（而非 invalid_sse_json）
    let cut_json =
        b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"text\":\"hello";
    let json_eof_err = decode_in_chunks(cut_json, 9)
        .into_iter()
        .find_map(Result::err)
        .expect("半截 JSON EOF 必须报错");
    assert!(matches!(
        json_eof_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "stream_disconnected"
    ));

    // 3. SSE event: error 回显无前缀自定义网关密钥与紧邻中文 Bearer/点号 sk- 密钥时完全擦除且保留中文
    let gw_secret = "gw-anthropic-xapikey-9911";
    let err_sse = format!(
        "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"rejected {gw_secret} and Bearer tok_88失败原因 and sk-proj.secret123\"}}}}\n\n"
    );
    let sse_err =
        decode_in_chunks_with_secret(err_sse.as_bytes(), 13, Some(SecretString::new(gw_secret)))
            .into_iter()
            .find_map(Result::err)
            .expect("event: error 必须返回 Err");
    match sse_err {
        CoreError::Provider {
            code,
            message,
            recovery,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("authentication_error"));
            assert_eq!(recovery, ProviderRecoveryAction::Fatal);
            assert!(!message.contains(gw_secret), "残留自定义密钥：{message}");
            assert!(!message.contains("tok_88"), "残留 Bearer 令牌：{message}");
            assert!(
                !message.contains("sk-proj.secret123"),
                "残留点号 sk- 令牌：{message}"
            );
            assert!(
                message.contains("失败原因"),
                "紧邻中文提示被吞掉：{message}"
            );
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("预期 CoreError::Provider，实际：{other:?}"),
    }
}

#[test]
fn normalizes_sse_context_overflow_errors_and_preserves_stop_reason_distinction() {
    // 1. Anthropic SSE event: error 各类超窗写法均归一化为 context_length_exceeded + retryable=false
    let overflow_cases = [
        concat!(
            "event: error\n",
            "data: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"prompt is too long: 213462 tokens > 200000 maximum\"}}\n\n"
        ),
        concat!(
            "event: error\n",
            "data: {\"type\":\"error\",\"error\":{\"type\":\"model_context_window_exceeded\",\"message\":\"context window exceeded\"}}\n\n"
        ),
        concat!(
            "event: error\n",
            "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"code\":\"context_length_exceeded\",\"message\":\"gw-ant-secret-42 exceeded\"}}\n\n"
        ),
        concat!(
            "event: error\n",
            "data: {\"type\":\"error\",\"message\":\"prompt is too long: 205000 tokens > 200000 maximum\"}\n\n"
        ),
        concat!(
            "event: error\n",
            "data: {\"type\":\"invalid_request_error\",\"message\":\"prompt is too long: 213462 tokens > 200000 maximum\"}\n\n"
        ),
        concat!(
            "event: error\n",
            "data: {\"type\":\"server_error\",\"message\":\"Your input exceeds the context window of this model.\"}\n\n"
        ),
        concat!(
            "event: error\n",
            "data: {\"type\":\"\",\"code\":\"context_length_exceeded\",\"message\":\"overflow\"}\n\n"
        ),
        "data: {\"error\":{\"type\":\"invalid_request_error\",\"message\":\"prompt is too long: 205000 tokens > 200000 maximum\"}}\n\n",
        "event: error\ndata: prompt is too long: 210000 > 200000\n\n",
    ];
    for raw in overflow_cases {
        let err = decode_in_chunks_with_secret(
            raw.as_bytes(),
            9,
            Some(SecretString::new("gw-ant-secret-42")),
        )
        .into_iter()
        .find_map(Result::err)
        .expect("超窗 event: error 必须产出 Err");
        match err {
            CoreError::Provider {
                code,
                message,
                recovery,
                status_code,
                ..
            } => {
                assert_eq!(
                    code.as_deref(),
                    Some(CONTEXT_LENGTH_EXCEEDED_CODE),
                    "raw={raw}"
                );
                assert_eq!(recovery, ProviderRecoveryAction::ContextOverflow);
                assert_eq!(status_code, None);
                assert!(!message.contains("gw-ant-secret-42"));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }
    }

    // 1b. event: error 缺少 type/code 时回退为 stream_error 且不误报为 stream_disconnected
    let bare_err = decode_in_chunks(
        b"event: error\ndata: {\"message\":\"bare gateway failure\"}\n\n",
        11,
    )
    .into_iter()
    .find_map(Result::err)
    .expect("无 type 错误帧必须报错");
    assert!(matches!(
        bare_err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            ..
        } if c == "stream_error"
    ));

    // 2. 负样本：普通 invalid_request_error 与限流/过载事件不得误报为超窗
    let negative_cases = [
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"tokens per minute exceeded\"}}\n\n",
            "rate_limit_error",
            ProviderRecoveryAction::RateLimitedOrOverloaded,
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"max_tokens must be <= 4096\"}}\n\n",
            "invalid_request_error",
            ProviderRecoveryAction::Fatal,
        ),
    ];
    for (raw, expected_code, expected_recovery) in negative_cases {
        let err = decode_in_chunks(raw.as_bytes(), 7)
            .into_iter()
            .find_map(Result::err)
            .expect("错误帧必须产出 Err");
        assert!(matches!(
            err,
            CoreError::Provider {
                code: Some(ref c),
                recovery,
                ..
            } if c == expected_code && recovery == expected_recovery
        ));
    }

    // 3. 兼容代理别名 stop_reason 与既有 max_tokens 语义保持严格区分
    for (wire_reason, expected_stop) in [
        ("max_tokens", StopReason::MaxTokens),
        (
            "model_context_window_exceeded",
            StopReason::ContextWindowExceeded,
        ),
        ("context_window_exceeded", StopReason::ContextWindowExceeded),
        ("context_length_exceeded", StopReason::ContextWindowExceeded),
    ] {
        let sse = format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_sr\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":1}}}}}}\n\n\
             event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{wire_reason}\"}},\"usage\":{{\"output_tokens\":2}}}}\n\n\
             event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
        );
        let events: Vec<ModelStreamEvent> = decode_in_chunks(sse.as_bytes(), 11)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .expect("合法终止流不应出错");
        let mut acc = ResponseAccumulator::new();
        for ev in &events {
            acc.push(ev).expect("推入事件失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(resp.stop_reason, expected_stop, "wire={wire_reason}");
    }
}

#[test]
fn classifies_compatible_gateway_sse_transient_errors_and_http_statuses() {
    let retryable_cases = [
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_exceeded\",\"message\":\"rpm limit\"}}\n\n",
            "rate_limit_exceeded",
            None,
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"server_error\",\"message\":\"upstream 500\"}}\n\n",
            "server_error",
            None,
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded\",\"message\":\"gateway busy\"}}\n\n",
            "overloaded",
            None,
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"gateway_throttle\",\"status\":429,\"message\":\"too many requests\"}}\n\n",
            "gateway_throttle",
            Some(429),
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"status\":529,\"error\":{\"type\":\"upstream_busy\",\"message\":\"overloaded\"}}\n\n",
            "upstream_busy",
            Some(529),
        ),
        (
            "event: error\ndata: {\"type\":\"error\",\"code\":\"custom_busy\",\"status\":529,\"message\":\"flat overload\"}\n\n",
            "custom_busy",
            Some(529),
        ),
    ];

    for (raw, expected_code, expected_status) in retryable_cases {
        let err = decode_in_chunks(raw.as_bytes(), 11)
            .into_iter()
            .find_map(Result::err)
            .expect("瞬态错误事件必须返回 Err");
        match err {
            CoreError::Provider {
                code,
                recovery,
                status_code,
                ..
            } => {
                assert_eq!(code.as_deref(), Some(expected_code), "raw={raw}");
                assert!(recovery.is_retryable(), "应判定为可重试瞬态错误：raw={raw}");
                assert_eq!(status_code, expected_status, "raw={raw}");
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }
    }

    // 非瞬态状态码（如 401）与不可重试业务码仍保持 Fatal，且透传 status_code
    let non_retryable = decode_in_chunks(
        b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"invalid_api_key\",\"status\":401,\"message\":\"bad key\"}}\n\n",
        13,
    )
    .into_iter()
    .find_map(Result::err)
    .expect("鉴权错误事件必须返回 Err");
    assert!(matches!(
        non_retryable,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::Fatal,
            status_code: Some(401),
            ..
        } if c == "invalid_api_key"
    ));
}

#[test]
fn falls_back_to_nested_cache_creation_ttl_breakdown_when_flat_field_absent() {
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"claude-sonnet-4-6\",\"usage\":{\"input_tokens\":100,\"cache_read_input_tokens\":400,\"cache_creation\":{\"ephemeral_5m_input_tokens\":50,\"ephemeral_1h_input_tokens\":250}}}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":20}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let events = decode_in_chunks(sse.as_bytes(), 19);
    let start_usage = events
        .into_iter()
        .find_map(|item| match item.ok()? {
            ModelStreamEvent::MessageStart { usage, .. } => usage,
            _ => None,
        })
        .expect("应解析出 message_start 用量");
    assert_eq!(start_usage.cache_creation_tokens, Some(300));
    assert_eq!(start_usage.cache_read_tokens, Some(400));
    assert_eq!(start_usage.input_tokens, Some(800));
}
