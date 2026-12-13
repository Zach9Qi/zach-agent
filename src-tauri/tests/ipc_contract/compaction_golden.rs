use agent_core::{
    AgentEvent, CompactionDetails, CompactionRecord, CompactionTriggerKind, ContextTelemetry,
    ContextTokenBreakdown, ContextUsageSource, SessionRecord, TokenUsage,
};
use agent_runtime::{
    ChatStreamEnvelope, CompactSessionInput, CompactSessionOutcomeDto, CompactSessionResultDto,
    CompactionTriggerKindDto, ContextStatusDto, ContextTokenBreakdownDto, ContextUsageSourceDto,
    SessionCompactionDto, SetCompactionSettingsInput, project_agent_event,
    project_session_detail_with_context,
};
use serde_json::json;

use super::support::{assert_no_json_null, golden_fixture};

fn make_golden_compaction_record() -> CompactionRecord {
    CompactionRecord {
        id: "cmp-golden-1".into(),
        session_id: "sess-golden-1".into(),
        anchor_turn_seq: 0,
        source_max_seq: 5,
        first_kept_seq: 6,
        summary_text: "<summary>已压缩前两轮工具探索摘要</summary>".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 128_000,
            tokens_after: 14_200,
            usage: Some(TokenUsage {
                input_tokens: 4_200,
                output_tokens: 650,
                cache_read_tokens: Some(1_200),
                cache_creation_tokens: None,
                reasoning_tokens: None,
                total_tokens: None,
            }),
            read_files: vec!["crates/agent-core/src/lib.rs".into()],
            modified_files: vec!["crates/agent-runtime/src/runtime/compact_ops.rs".into()],
            focus_prompt: Some("保留接口契约与未完成验证".into()),
            cost_micro_usd: None,
        },
        created_at_ms: 1_733_100_060_000,
    }
}

fn make_golden_telemetry() -> ContextTelemetry {
    ContextTelemetry {
        used_tokens: 64_000,
        breakdown: ContextTokenBreakdown {
            system_tokens: 1_800,
            tools_tokens: 3_200,
            summary_tokens: 6_400,
            conversation_tokens: 24_600,
            tool_io_tokens: 24_800,
            media_tokens: 3_200,
        },
        window_tokens: 200_000,
        window_tokens_known: true,
        input_budget_tokens: 168_000,
        auto_compact_threshold_tokens: 142_800,
        usage_source: ContextUsageSource::Exact,
        compaction_recommended: false,
        applied_micro_prune: true,
        applied_hard_truncate: false,
    }
}

#[test]
fn compaction_enums_and_inputs_align_with_golden_fixture() {
    let golden = golden_fixture();

    assert_eq!(
        serde_json::to_value(CompactionTriggerKindDto::Auto).unwrap(),
        "auto"
    );
    assert_eq!(
        serde_json::to_value(CompactionTriggerKindDto::Manual).unwrap(),
        "manual"
    );
    assert_eq!(
        serde_json::to_value(CompactionTriggerKindDto::OverflowRecovery).unwrap(),
        "overflow_recovery"
    );
    assert_eq!(
        serde_json::to_value(ContextUsageSourceDto::Exact).unwrap(),
        "exact"
    );
    assert_eq!(
        serde_json::to_value(ContextUsageSourceDto::ExactPlusDelta).unwrap(),
        "exact_plus_delta"
    );
    assert_eq!(
        serde_json::to_value(ContextUsageSourceDto::Estimated).unwrap(),
        "estimated"
    );
    assert_eq!(
        serde_json::to_value(CompactSessionOutcomeDto::Compacted).unwrap(),
        "compacted"
    );
    assert_eq!(
        serde_json::to_value(CompactSessionOutcomeDto::Skipped).unwrap(),
        "skipped"
    );
    assert_eq!(
        serde_json::to_value(CompactSessionOutcomeDto::Cancelled).unwrap(),
        "cancelled"
    );

    let compact_in: CompactSessionInput =
        serde_json::from_value(golden["compactSessionInput"].clone()).unwrap();
    assert_eq!(compact_in.session_id, "sess-golden-1");
    assert_eq!(
        compact_in.focus.as_deref(),
        Some("保留接口契约与未完成验证")
    );
    assert_eq!(
        serde_json::to_value(&compact_in).unwrap(),
        golden["compactSessionInput"]
    );

    let compact_min: CompactSessionInput =
        serde_json::from_value(golden["compactSessionInputMinimal"].clone()).unwrap();
    assert_eq!(compact_min.focus, None);
    let compact_min_val = serde_json::to_value(&compact_min).unwrap();
    assert_no_json_null(&compact_min_val, "compactSessionInputMinimal");
    assert_eq!(compact_min_val, golden["compactSessionInputMinimal"]);
    assert!(
        serde_json::from_value::<CompactSessionInput>(json!({
            "sessionId": "s1",
            "unknown": true
        }))
        .is_err(),
        "CompactSessionInput 必须拒绝未知字段"
    );

    let cfg_in: SetCompactionSettingsInput =
        serde_json::from_value(golden["setCompactionSettingsInput"].clone()).unwrap();
    assert!(cfg_in.auto_compact_enabled);
    assert_eq!(cfg_in.auto_compact_threshold_percent, 80);
    assert!(
        serde_json::from_value::<SetCompactionSettingsInput>(json!({
            "autoCompactEnabled": true,
            "autoCompactThresholdPercent": 80,
            "extra": 1
        }))
        .is_err(),
        "SetCompactionSettingsInput 必须拒绝未知字段"
    );
}

#[test]
fn compaction_result_dtos_align_with_golden_fixture() {
    let golden = golden_fixture();
    let cmp_record = make_golden_compaction_record();
    let cmp_dto = SessionCompactionDto::from_record(&cmp_record);
    assert_eq!(
        serde_json::to_value(&cmp_dto).unwrap(),
        golden["sessionCompaction"]
    );

    let telemetry = make_golden_telemetry();
    let ctx_dto = ContextStatusDto::from(telemetry);
    assert_eq!(
        serde_json::to_value(ctx_dto).unwrap(),
        golden["contextStatus"]
    );
    assert!(
        serde_json::from_value::<ContextTokenBreakdownDto>(json!({
            "systemTokens": 0,
            "toolsTokens": 0,
            "summaryTokens": 0,
            "conversationTokens": 0,
            "toolIoTokens": 0,
            "mediaTokens": 0,
            "extra": 1
        }))
        .is_err(),
        "ContextTokenBreakdownDto 必须拒绝未知字段"
    );

    let session_rec = SessionRecord {
        id: "sess-golden-1".into(),
        title: "重构存储层契约".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1_733_100_000_000,
        updated_at_ms: 1_733_100_060_000,
        approval_mode: Default::default(),
    };
    let compacted_result = CompactSessionResultDto {
        status: CompactSessionOutcomeDto::Compacted,
        detail: project_session_detail_with_context(
            session_rec,
            &[],
            &[],
            &[],
            std::slice::from_ref(&cmp_record),
            Some(ctx_dto),
            false,
        ),
        compaction: Some(cmp_dto),
    };
    let compacted_val = serde_json::to_value(&compacted_result).unwrap();
    assert_no_json_null(&compacted_val, "compactSessionResult");
    assert_eq!(compacted_val, golden["compactSessionResult"]);

    let skipped_res: CompactSessionResultDto =
        serde_json::from_value(golden["compactSessionSkippedResult"].clone()).unwrap();
    assert_eq!(skipped_res.status, CompactSessionOutcomeDto::Skipped);
    assert!(skipped_res.compaction.is_none());

    let cancelled_res: CompactSessionResultDto =
        serde_json::from_value(golden["compactSessionCancelledResult"].clone()).unwrap();
    assert_eq!(cancelled_res.status, CompactSessionOutcomeDto::Cancelled);
    assert!(cancelled_res.compaction.is_none());
}

#[test]
fn compaction_stream_events_align_with_golden_and_redact_secrets() {
    let golden = golden_fixture();
    let cmp_record = make_golden_compaction_record();
    let telemetry = make_golden_telemetry();

    let events = [
        AgentEvent::ContextStatusUpdated {
            session_id: "s1".into(),
            step_index: 0,
            telemetry,
        },
        AgentEvent::ContextCompactionStarted {
            session_id: "s1".into(),
            trigger_kind: CompactionTriggerKind::Auto,
        },
        AgentEvent::ContextCompacted {
            session_id: "s1".into(),
            record: cmp_record,
        },
        AgentEvent::ContextCompactionFailed {
            session_id: "s1".into(),
            trigger_kind: CompactionTriggerKind::OverflowRecovery,
            error: "上下文压缩失败：sk-ant-api03-COMPACTION_SECRET_999".into(),
        },
    ];
    let projected: Vec<ChatStreamEnvelope> = events
        .iter()
        .enumerate()
        .map(|(idx, ev)| ChatStreamEnvelope {
            session_id: "s1".into(),
            run_id: "r1".into(),
            seq: 12 + idx as u64,
            event: project_agent_event(ev).expect("压缩与上下文事件必须投影"),
        })
        .collect();
    let projected_val = serde_json::to_value(&projected).unwrap();
    assert_no_json_null(&projected_val, "compactionStreamEvents");
    assert_eq!(projected_val, golden["compactionStreamEvents"]);

    let raw_events = serde_json::to_string(&projected_val).unwrap();
    assert!(!raw_events.contains("sk-ant-api03-COMPACTION_SECRET_999"));

    let secret_record = CompactionRecord {
        id: "cmp-secret".into(),
        session_id: "sess-1".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "包含 sk-ant-secret-summary-111 与 Authorization: Bearer tok_222".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("  ".into()),
            tokens_before: 100,
            tokens_after: 20,
            usage: None,
            cost_micro_usd: None,
            read_files: vec![],
            modified_files: vec![],
            focus_prompt: Some("focus Bearer tok_focus_333".into()),
        },
        created_at_ms: 1_733_100_060_000,
    };
    let secret_proj = SessionCompactionDto::from_record(&secret_record);
    assert!(secret_proj.model.is_none());
    assert!(
        !secret_proj
            .summary_text
            .contains("sk-ant-secret-summary-111")
    );
    assert!(!secret_proj.summary_text.contains("tok_222"));
    assert!(
        !secret_proj
            .focus_prompt
            .as_deref()
            .unwrap()
            .contains("tok_focus_333")
    );
}
