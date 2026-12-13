//! T-133 上游图片输入拒收（`image_input_rejected` / `413`）输出前自动降级重试测试。

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use agent_core::{
    AgentRuntime, CancelSource, ContentBlock, Context as ContextPlugin, CoreError,
    IMAGE_INPUT_REJECTED_CODE, ImageSource, Message, ModelProvider, ModelRequest, ModelStreamEvent,
    PartialUsage, Role, RunOutcome, StopReason, StreamBlockDelta, StreamBlockKind, Tool,
    ToolImageRef, ToolOutput, ToolResultContent, TurnRequest,
};

use super::common::async_driver::block_on_with_timeout;
use super::common::mocks::{
    MockTool, ProviderStep, RecordingContext, ScriptedProvider, StreamAction, ToolBehavior,
    text_only_stream, tool_use_stream, user_text,
};

fn image_rejected_err(message: &str) -> CoreError {
    CoreError::Provider {
        code: Some(IMAGE_INPUT_REJECTED_CODE.to_owned()),
        message: message.to_owned(),
        retryable: false,
        status_code: Some(400),
    }
}

fn user_message_with_image_ref(text: &str, attachment_id: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![
            ContentBlock::Text {
                text: text.to_owned(),
            },
            ContentBlock::ImageRef {
                attachment_id: attachment_id.to_owned(),
                seq_no: 1,
                filename: "demo.png".to_owned(),
                media_type: "image/png".to_owned(),
                byte_size: 2048,
                width: 800,
                height: 600,
                reattached: false,
            },
        ],
    }
}

fn request_has_any_image_block(req: &ModelRequest) -> bool {
    req.messages.iter().any(|msg| {
        msg.content.iter().any(|block| match block {
            ContentBlock::Image { .. } | ContentBlock::ImageRef { .. } => true,
            ContentBlock::ToolResult { content, .. } => content.iter().any(|item| {
                matches!(
                    item,
                    ToolResultContent::Image(_) | ToolResultContent::ImageRef(_)
                )
            }),
            _ => false,
        })
    })
}

fn all_text_of_request(req: &ModelRequest) -> String {
    let mut buf = String::new();
    for msg in &req.messages {
        for block in &msg.content {
            match block {
                ContentBlock::Text { text } => {
                    buf.push_str(text);
                    buf.push('\n');
                }
                ContentBlock::ToolResult { content, .. } => {
                    for item in content {
                        if let ToolResultContent::Text(text) = item {
                            buf.push_str(text);
                            buf.push('\n');
                        }
                    }
                }
                _ => {}
            }
        }
    }
    buf
}

#[test]
fn pre_output_image_rejected_downgrades_once_and_persists_across_turn_steps() {
    let tool = Arc::new(MockTool {
        name: "capture".into(),
        behavior: ToolBehavior::Ok(ToolOutput {
            content: vec![ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                path: "/tmp/shot.png".into(),
                display_path: "shot.png".into(),
                media_type: "image/png".into(),
                width: 640,
                height: 480,
                byte_size: 1024,
            })],
            is_error: false,
            display_text: None,
        }),
        call_count: AtomicUsize::new(0),
        order_log: None,
    });
    let provider = ScriptedProvider::from_steps(vec![
        // step 0 首次调用：上游拒收图片
        ProviderStep::Error(image_rejected_err("model does not support image inputs")),
        // step 0 降级后重试：返回 tool_use，进入 step 1
        ProviderStep::Stream(
            tool_use_stream(&[("tu_1", "capture", "{}")], PartialUsage::default())
                .into_iter()
                .map(StreamAction::Emit)
                .collect(),
        ),
        // step 1 携带工具图片引用，但同轮已标记降级，须在发请求前直接降级为占位文本
        ProviderStep::Stream(
            text_only_stream(
                "已了解图片无法查看",
                PartialUsage::default(),
                StopReason::EndTurn,
            )
            .into_iter()
            .map(StreamAction::Emit)
            .collect(),
        ),
    ]);

    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_tools(vec![tool as Arc<dyn Tool>]);
    let res = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new(
                "sess_img_fallback",
                "custom-text-model",
                vec![user_message_with_image_ref("看图", "att_1")],
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("降级重试后应成功完成轮次");

    assert_eq!(res.outcome, RunOutcome::Completed);
    assert_eq!(res.steps_completed, 2);

    let reqs = provider.recorded_requests();
    assert_eq!(reqs.len(), 3, "step 0 两次（失败+降级重试）+ step 1 一次");
    assert!(request_has_any_image_block(&reqs[0]), "首次请求包含图片");
    assert!(
        !request_has_any_image_block(&reqs[1]),
        "step 0 降级重试请求不得含任何图片块"
    );
    assert!(
        all_text_of_request(&reqs[1]).contains("omitted: upstream rejected image"),
        "降级后应包含明确占位提示，实际：{}",
        all_text_of_request(&reqs[1])
    );
    assert!(
        !request_has_any_image_block(&reqs[2]),
        "同轮后续 step 1 必须复用已记录的降级原因，不再把工具图片发给模型"
    );
    assert!(
        all_text_of_request(&reqs[2]).contains("shot.png"),
        "工具本地图片降级占位应保留文件名以便模型知情，实际：{}",
        all_text_of_request(&reqs[2])
    );
}

#[test]
fn http_413_triggers_fallback_only_when_request_contains_images() {
    let payload_too_large = || CoreError::Provider {
        code: Some("payload_too_large".into()),
        message: "request entity too large".into(),
        retryable: false,
        status_code: Some(413),
    };

    // 1) 含图片请求遇到 413：触发一次降级重试并成功
    let img_provider = ScriptedProvider::from_steps(vec![
        ProviderStep::Error(payload_too_large()),
        ProviderStep::Stream(
            text_only_stream(
                "ok without image",
                PartialUsage::default(),
                StopReason::EndTurn,
            )
            .into_iter()
            .map(StreamAction::Emit)
            .collect(),
        ),
    ]);
    let img_runtime = AgentRuntime::new(Arc::clone(&img_provider) as Arc<dyn ModelProvider>);
    let img_res = block_on_with_timeout(
        img_runtime.run_turn(
            TurnRequest::new(
                "sess_413_img",
                "claude-sonnet-4-5",
                vec![Message {
                    role: Role::User,
                    content: vec![ContentBlock::Image {
                        source: ImageSource::Base64 {
                            media_type: "image/png".into(),
                            data: "AAAA".into(),
                        },
                    }],
                }],
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect("含图片 413 应降级成功");
    assert_eq!(img_res.outcome, RunOutcome::Completed);
    assert_eq!(img_provider.recorded_requests().len(), 2);
    assert!(!request_has_any_image_block(
        &img_provider.recorded_requests()[1]
    ));

    // 2) 纯文本请求遇到 413：不触发图片降级重试，直接失败
    let text_provider =
        ScriptedProvider::from_steps(vec![ProviderStep::Error(payload_too_large())]);
    let text_runtime = AgentRuntime::new(Arc::clone(&text_provider) as Arc<dyn ModelProvider>);
    let text_err = block_on_with_timeout(
        text_runtime.run_turn(
            TurnRequest::new(
                "sess_413_text",
                "claude-sonnet-4-5",
                vec![user_text("pure text")],
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("纯文本 413 应直接返回 Provider 错误");
    assert!(matches!(
        text_err,
        CoreError::Provider {
            status_code: Some(413),
            ..
        }
    ));
    assert_eq!(text_provider.recorded_requests().len(), 1);

    // 3) 含图片请求遇到 413 TPM 限流（无论是否带 rate_limit_exceeded 码）：不得误判为图片载荷过大
    for (sid, err_code) in [
        ("sess_413_tpm_coded", Some("rate_limit_exceeded".to_owned())),
        ("sess_413_tpm_uncoded", None),
    ] {
        let tpm_413_provider =
            ScriptedProvider::from_steps(vec![ProviderStep::Error(CoreError::Provider {
                code: err_code,
                message: "Request too large on tokens per min (TPM): limit 6000".into(),
                retryable: false,
                status_code: Some(413),
            })]);
        let tpm_runtime =
            AgentRuntime::new(Arc::clone(&tpm_413_provider) as Arc<dyn ModelProvider>);
        let tpm_err = block_on_with_timeout(
            tpm_runtime.run_turn(
                TurnRequest::new(
                    sid,
                    "claude-sonnet-4-5",
                    vec![user_message_with_image_ref("看图", "att_tpm")],
                ),
                CancelSource::new().token(),
            ),
            Duration::from_secs(2),
        )
        .expect_err("413 TPM 限流不应触发图片降级");
        assert!(!tpm_err.is_payload_too_large());
        assert_eq!(tpm_413_provider.recorded_requests().len(), 1);
    }
}

#[test]
fn post_output_image_error_and_repeated_same_step_error_do_not_loop() {
    // 1) 输出内容块之后流中抛出图片错误：不可重试，直接失败
    let post_output_provider = ScriptedProvider::from_steps(vec![ProviderStep::Stream(vec![
        StreamAction::Emit(Ok(ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        })),
        StreamAction::Emit(Ok(ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("partial".into()),
        })),
        StreamAction::Emit(Err(image_rejected_err("late image error"))),
    ])]);
    let runtime = AgentRuntime::new(Arc::clone(&post_output_provider) as Arc<dyn ModelProvider>);
    let err = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new(
                "sess_post_out",
                "mock",
                vec![user_message_with_image_ref("看图", "att_2")],
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("输出后抛图片错应直接失败");
    assert!(err.is_image_input_rejected());
    assert_eq!(post_output_provider.recorded_requests().len(), 1);

    // 2) 同一步连续两次图片错误：仅重试一次，避免死循环
    let double_err_provider = ScriptedProvider::from_steps(vec![
        ProviderStep::Error(image_rejected_err("first reject")),
        ProviderStep::Error(image_rejected_err("second reject")),
    ]);
    let runtime2 = AgentRuntime::new(Arc::clone(&double_err_provider) as Arc<dyn ModelProvider>);
    let err2 = block_on_with_timeout(
        runtime2.run_turn(
            TurnRequest::new(
                "sess_double_err",
                "mock",
                vec![user_message_with_image_ref("看图", "att_3")],
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("二次报错应失败返回");
    assert!(err2.is_image_input_rejected());
    assert_eq!(double_err_provider.recorded_requests().len(), 2);
}

#[test]
fn context_window_overflow_keeps_priority_over_image_fallback_on_413() {
    let context = RecordingContext::new(None, None);
    let provider = ScriptedProvider::from_steps(vec![ProviderStep::Error(CoreError::Provider {
        code: Some("context_length_exceeded".into()),
        message: "prompt is too long".into(),
        retryable: false,
        status_code: Some(413),
    })]);
    let runtime = AgentRuntime::new(Arc::clone(&provider) as Arc<dyn ModelProvider>)
        .with_context(Arc::clone(&context) as Arc<dyn ContextPlugin>);
    let err = block_on_with_timeout(
        runtime.run_turn(
            TurnRequest::new(
                "sess_overflow_prio",
                "mock",
                vec![user_message_with_image_ref("看图", "att_4")],
            ),
            CancelSource::new().token(),
        ),
        Duration::from_secs(2),
    )
    .expect_err("溢出应路由到上下文压缩而非图片降级");
    assert!(
        matches!(err, CoreError::Context { .. }),
        "预期命中 context.compact 路径返回 CoreError::Context，实际：{err:?}"
    );
    assert_eq!(provider.recorded_requests().len(), 1);
}
