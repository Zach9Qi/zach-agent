use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll, Waker};

use agent_core::{
    ActiveSkillReinjection, BoxFuture, CancelSource, CancelToken, CompactionRequest,
    CompactionTriggerKind, ContentBlock, ContextInput, CoreError, Message, ModelProvider,
    ModelRequest, ModelStream, ModelStreamEvent, PartialUsage, ProtocolKind, Role, StopReason,
    StoredMessage, StreamBlockDelta, StreamBlockKind, SystemPrompt, ToolResultContent,
};
use serde_json::json;

use crate::{
    ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS, ACTIVE_SKILL_REINJECT_TOTAL_MAX_TOKENS,
    ContextManagerConfig, ContextManagerPlugin, MICRO_PRUNE_NOTICE_MARKER, estimate_text_tokens,
};

fn block_on<F: Future>(fut: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = TaskContext::from_waker(waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        if let Poll::Ready(val) = Pin::as_mut(&mut fut).poll(&mut cx) {
            return val;
        }
        std::thread::yield_now();
    }
}

struct StubSummaryProvider;
impl ModelProvider for StubSummaryProvider {
    fn id(&self) -> &'static str {
        "stub-summary"
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        _req: ModelRequest,
        _cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        let events: Vec<Result<ModelStreamEvent, CoreError>> = vec![
            Ok(ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            }),
            Ok(ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("## 当前目标与约束\n保留测试摘要".into()),
            }),
            Ok(ModelStreamEvent::BlockStop { index: 0 }),
            Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: Some(PartialUsage {
                    input_tokens: Some(200),
                    output_tokens: Some(40),
                    ..Default::default()
                }),
            }),
            Ok(ModelStreamEvent::MessageStop),
        ];
        Box::pin(async move {
            struct VecStream(std::collections::VecDeque<Result<ModelStreamEvent, CoreError>>);
            impl futures_core::Stream for VecStream {
                type Item = Result<ModelStreamEvent, CoreError>;
                fn poll_next(
                    mut self: Pin<&mut Self>,
                    _cx: &mut TaskContext<'_>,
                ) -> Poll<Option<Self::Item>> {
                    Poll::Ready(self.0.pop_front())
                }
            }
            Ok(Box::pin(VecStream(events.into())) as ModelStream)
        })
    }
}

fn stored(seq: u64, message: Message) -> StoredMessage {
    StoredMessage {
        id: format!("m-{seq}"),
        session_id: "s-skill".into(),
        seq,
        message,
        created_at_ms: 1_700_000_000_000 + i64::try_from(seq).unwrap_or(0),
    }
}

fn msg_text(role: Role, text: &str) -> Message {
    Message {
        role,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    }
}

fn msg_tool_use(id: &str, name: &str, input: serde_json::Value) -> Message {
    Message {
        role: Role::Assistant,
        content: vec![ContentBlock::ToolUse {
            id: id.to_owned(),
            name: name.to_owned(),
            input,
        }],
    }
}

fn msg_tool_result(tool_use_id: &str, is_error: bool, text: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![ContentBlock::ToolResult {
            tool_use_id: tool_use_id.to_owned(),
            is_error,
            content: vec![ToolResultContent::Text(text.to_owned())],
        }],
    }
}

#[test]
fn micro_prune_exempts_active_load_skill_but_prunes_normal_reads_and_revoked_skills() {
    let plugin = ContextManagerPlugin::new(ContextManagerConfig {
        micro_prune_soft_cap_tokens: 1_200,
        micro_prune_soft_cap_bytes: 4_096,
        ..ContextManagerConfig::default()
    });
    let big_skill = "ACTIVE_SKILL_LINE_".repeat(500);
    let big_revoked = "REVOKED_SKILL_LINE_".repeat(500);
    let big_err = "ERROR_SKILL_LINE_".repeat(500);
    let big_read = "READ_FILE_LINE_".repeat(500);

    let history = vec![
        stored(0, msg_text(Role::User, "turn 0")),
        stored(
            1,
            msg_tool_use("tu-s1", "load_skill", json!({ "name": "alpha" })),
        ),
        stored(2, msg_tool_result("tu-s1", false, &big_skill)),
        stored(
            3,
            msg_tool_use("tu-s2", "load_skill", json!({ "name": "revoked" })),
        ),
        stored(4, msg_tool_result("tu-s2", false, &big_revoked)),
        stored(
            5,
            msg_tool_use("tu-s3", "load_skill", json!({ "name": "alpha" })),
        ),
        stored(6, msg_tool_result("tu-s3", true, &big_err)),
        stored(
            7,
            msg_tool_use("tu-r1", "read", json!({ "path": "src/main.rs" })),
        ),
        stored(8, msg_tool_result("tu-r1", false, &big_read)),
        stored(9, msg_text(Role::Assistant, "ack")),
        stored(10, msg_text(Role::User, "turn 1 latest")),
    ];

    let mut authorized = BTreeMap::new();
    authorized.insert(
        "alpha".into(),
        ActiveSkillReinjection {
            skill_id: "alpha".into(),
            display_name: "Alpha".into(),
            content: "# Alpha".into(),
        },
    );

    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "s-mp".into(),
            protocol: ProtocolKind::AnthropicMessages,
            model: "claude-sonnet-4-5".into(),
            system: Some(SystemPrompt::from_plain("sys")),
            history,
            tools: Vec::new(),
            latest_compaction: None,
            last_usage: None,
            max_context_tokens: Some(200_000),
            window_tokens_known: Some(true),
            max_output_tokens: None,
            auto_compact_enabled: None,
            auto_compact_threshold_percent: None,
            active_skill_ids: vec!["alpha".into()],
            authorized_skill_contents: authorized,
        })
        .expect("微裁剪豁免测试准备成功");

    let text_at = |idx: usize| -> &str {
        match &prepared.messages[idx].content[0] {
            ContentBlock::ToolResult { content, .. } => match content.first() {
                Some(ToolResultContent::Text(s)) => s.as_str(),
                other => panic!("expected tool result text at {idx}: {other:?}"),
            },
            other => panic!("expected tool result block at {idx}: {other:?}"),
        }
    };

    assert_eq!(text_at(2), big_skill, "活跃期 load_skill 必须完整豁免");
    assert!(
        text_at(4).contains(MICRO_PRUNE_NOTICE_MARKER),
        "已撤权/非活跃技能的 load_skill 结果应按常规工具结果裁剪"
    );
    assert!(
        text_at(6).contains(MICRO_PRUNE_NOTICE_MARKER),
        "is_error=true 的 load_skill 结果不得豁免"
    );
    assert!(
        text_at(8).contains(MICRO_PRUNE_NOTICE_MARKER),
        "常规大文件 read 输出必须照常软裁剪"
    );
}

#[test]
fn compaction_reinjects_active_skills_with_lru_4k_and_16k_caps_across_all_triggers() {
    let plugin = ContextManagerPlugin::default();
    let base_system = SystemPrompt {
        static_blocks: vec!["L0".into()],
        session_blocks: vec!["L1".into()],
        cache_key: Some("cache-key-fixed".into()),
    };

    // 构造 5 个超 4k tokens 的多字节汉字技能，验证单技能 4k 汉字边界截断与总 16k LRU 淘汰最久 s1
    let mut authorized = BTreeMap::new();
    for i in 1..=5 {
        let id = format!("s{i}");
        let cjk_chunk = format!("技能{i}关键规约与诊断步骤。");
        let content = format!(
            "HEAD_MARKER_{id}\n{}\nTAIL_MARKER_{id}",
            cjk_chunk.repeat(600)
        );
        authorized.insert(
            id.clone(),
            ActiveSkillReinjection {
                skill_id: id.clone(),
                display_name: format!("Skill {i} & \"Quote\""),
                content,
            },
        );
    }
    let big_body = "x ".repeat(4_000);
    let history = vec![
        stored(0, msg_text(Role::User, "turn 0")),
        stored(1, msg_text(Role::Assistant, &big_body)),
        stored(2, msg_text(Role::User, "turn 1")),
        stored(3, msg_text(Role::Assistant, "latest answer")),
    ];

    // 测试三种 TriggerKind（Auto / Manual / OverflowRecovery）全量支持，以及 SystemPrompt 零变更
    for trigger in [
        CompactionTriggerKind::Auto,
        CompactionTriggerKind::Manual,
        CompactionTriggerKind::OverflowRecovery,
    ] {
        let record = block_on(crate::Context::compact(
            &plugin,
            CompactionRequest {
                session_id: "s-reinject".into(),
                protocol: ProtocolKind::AnthropicMessages,
                model: "claude-sonnet-4-5".into(),
                system: Some(base_system.clone()),
                history: history.clone(),
                tools: Vec::new(),
                latest_compaction: None,
                max_context_tokens: Some(12_000),
                max_output_tokens: None,
                trigger_kind: trigger,
                focus_prompt: None,
                extra_instructions: None,
                active_skill_ids: vec![
                    "s1".into(),
                    "s2".into(),
                    "s3".into(),
                    "s4".into(),
                    "s5".into(),
                ],
                authorized_skill_contents: authorized.clone(),
                reasoning: None,
                cache_policy: agent_core::PromptCachePolicy::default(),
            },
            &StubSummaryProvider,
            CancelSource::new().token(),
        ))
        .expect("compact ok")
        .expect("record ok");

        assert_eq!(
            record.details.active_skill_ids,
            vec!["s2", "s3", "s4", "s5"],
            "{trigger:?} 下 5 个超限技能应按 LRU 淘汰最久 s1 并保留 s2..=s5"
        );

        let prepared = plugin
            .prepare_sync(ContextInput {
                session_id: "s-reinject".into(),
                protocol: ProtocolKind::AnthropicMessages,
                model: "claude-sonnet-4-5".into(),
                system: Some(base_system.clone()),
                history: history.clone(),
                tools: Vec::new(),
                latest_compaction: Some(record.clone()),
                last_usage: None,
                max_context_tokens: Some(40_000),
                window_tokens_known: Some(true),
                max_output_tokens: None,
                auto_compact_enabled: None,
                auto_compact_threshold_percent: None,
                active_skill_ids: record.details.active_skill_ids.clone(),
                authorized_skill_contents: authorized.clone(),
            })
            .expect("prepare with active skills");

        assert_eq!(
            prepared.system.as_ref(),
            Some(&base_system),
            "重注活跃技能绝不得修改 SystemPrompt 前缀"
        );
        let anchor_text = match &prepared.messages[0].content[0] {
            ContentBlock::Text { text } => text.as_str(),
            other => panic!("expected anchor text: {other:?}"),
        };
        assert!(anchor_text.contains("<conversation_summary "));
        assert!(anchor_text.contains("<active_skills>"));
        assert!(!anchor_text.contains("id=\"s1\""));
        for kept in ["s2", "s3", "s4", "s5"] {
            assert!(anchor_text.contains(&format!("id=\"{kept}\"")));
            assert!(anchor_text.contains(&format!("HEAD_MARKER_{kept}")));
            assert!(!anchor_text.contains(&format!("TAIL_MARKER_{kept}")));
        }
        assert!(anchor_text.contains("exceeded 4,000 token reinjection cap"));

        let active_start = anchor_text.find("<active_skills>").expect("tag");
        let active_xml = &anchor_text[active_start..];
        let active_tokens = estimate_text_tokens(active_xml);
        assert!(
            active_tokens <= ACTIVE_SKILL_REINJECT_TOTAL_MAX_TOKENS,
            "重注块 token={active_tokens} 不得超 16k 上限"
        );

        // 验证单技能 XML 段也控制在 4,000 tokens 内且未包含未授权技能
        let s2_start = active_xml.find("<skill id=\"s2\"").expect("s2");
        let s2_end =
            s2_start + active_xml[s2_start..].find("</skill>").expect("end") + "</skill>".len();
        assert!(
            estimate_text_tokens(&active_xml[s2_start..s2_end])
                <= ACTIVE_SKILL_REINJECT_SINGLE_MAX_TOKENS
        );

        // 若工作区撤权把 s3 移除出 authorized_skill_contents，重注锚点立即可剔除 s3
        let mut revoked_map = authorized.clone();
        revoked_map.remove("s3");
        let after_revoke = plugin
            .prepare_sync(ContextInput {
                session_id: "s-reinject".into(),
                protocol: ProtocolKind::AnthropicMessages,
                model: "claude-sonnet-4-5".into(),
                system: Some(base_system.clone()),
                history: history.clone(),
                tools: Vec::new(),
                latest_compaction: Some(record),
                last_usage: None,
                max_context_tokens: Some(40_000),
                window_tokens_known: Some(true),
                max_output_tokens: None,
                auto_compact_enabled: None,
                auto_compact_threshold_percent: None,
                active_skill_ids: vec!["s2".into(), "s4".into(), "s5".into()],
                authorized_skill_contents: revoked_map,
            })
            .expect("revoked prepare ok");
        let revoked_anchor = match &after_revoke.messages[0].content[0] {
            ContentBlock::Text { text } => text.as_str(),
            other => panic!("expected anchor text: {other:?}"),
        };
        assert!(!revoked_anchor.contains("id=\"s3\""));
        assert!(revoked_anchor.contains("id=\"s2\""));
    }
}
