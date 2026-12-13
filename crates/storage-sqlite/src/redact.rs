//! Trace 工具调用入参与出参的脱敏薄适配（见 ADR-0008 第 5 节、ADR-0020 第 1 节）。
//!
//! 全部底层文本、JSON、URL 与 PEM 脱敏规则均委托给独立基础 crate `security-redact`，
//! 本模块只负责对 `agent_core::{TraceToolRecord, ToolOutput}` 做结构字段遍历映射。

use agent_core::{ToolOutput, TraceToolRecord};

/// 对整批 `TraceToolRecord` 执行深拷贝脱敏，返回可直接落盘的新副本。
pub(crate) fn redact_tool_records(records: &[TraceToolRecord]) -> Vec<TraceToolRecord> {
    records.iter().map(redact_tool_record).collect()
}

pub(crate) fn redact_tool_record(record: &TraceToolRecord) -> TraceToolRecord {
    TraceToolRecord {
        tool_use_id: record.tool_use_id.clone(),
        tool_name: record.tool_name.clone(),
        arguments: security_redact::redact_json_value(&record.arguments),
        output: redact_tool_output(&record.output),
        duration_ms: record.duration_ms,
        status: record.status,
    }
}

/// 工具输出深拷贝脱敏：正文、`display_text` 与 `ToolImageRef` 字符串清洗内联凭据，
/// URL 图片清洗 userinfo 与敏感查询参数，残余 Base64 统一剥离为文本占位（禁止落盘/出站）。
pub(crate) fn redact_tool_output(output: &ToolOutput) -> ToolOutput {
    output.sanitize_for_persistence(
        security_redact::redact_text,
        security_redact::redact_url,
        security_redact::redact_display_text,
    )
}

#[cfg(test)]
mod tests {
    use agent_core::{
        ImageSource, ToolImageRef, ToolOutput, ToolResultContent, TraceToolRecord, TraceToolStatus,
    };
    use security_redact::REDACTED_PLACEHOLDER;
    use serde_json::{Value, json};

    use super::redact_tool_record;

    #[test]
    fn redacts_tool_record_preserving_image_ref_and_stripping_base64() {
        let record = TraceToolRecord {
            tool_use_id: "tu_1".into(),
            tool_name: "fetch".into(),
            arguments: json!({"url": "https://u:p@host/p?token=t1", "password": "pwd"}),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::Text(r#"{"api_key":"k1","ok":true}"#.into()),
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://u:p@cdn.host/a.png?api_key=k2&w=100".into(),
                    }),
                    ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                        path: "/repo/keys/sk-ant-api03-SECRETUNIT54/pic.png".into(),
                        display_path: "keys/sk-proj-SECRETUNIT55/pic.png".into(),
                        media_type: "image/png".into(),
                        width: 10,
                        height: 10,
                        byte_size: 80,
                    }),
                    ToolResultContent::ImageRef(ToolImageRef::Attachment {
                        attachment_id: "tool-att-unit".into(),
                        media_type: "image/png".into(),
                        width: 20,
                        height: 20,
                        byte_size: 90,
                        source_label: Some("token=secret_unit_lbl_56".into()),
                    }),
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: "AAAA".into(),
                    }),
                ],
                is_error: false,
                display_text: Some(
                    "\x1b[32mok\x1b[0m\nBearer \x1b[31msk-ant-\x1b[0mapi03-SPLITSECRET123456"
                        .into(),
                ),
            },
            duration_ms: 12,
            status: TraceToolStatus::Cancelled,
        };

        let out = redact_tool_record(&record);
        // 脱敏只改入出参，工具状态与耗时原样保留。
        assert_eq!(out.status, TraceToolStatus::Cancelled);
        assert_eq!(out.duration_ms, 12);
        assert_eq!(out.arguments["password"], REDACTED_PLACEHOLDER);
        assert_eq!(
            out.arguments["url"],
            "https://[REDACTED]@host/p?token=[REDACTED]"
        );
        match &out.output.content[0] {
            ToolResultContent::Text(s) => {
                let parsed: Value = serde_json::from_str(s).expect("应保持合法 JSON");
                assert_eq!(parsed["api_key"], REDACTED_PLACEHOLDER);
                assert_eq!(parsed["ok"], true);
            }
            other => panic!("预期 Text，实际：{other:?}"),
        }
        match &out.output.content[1] {
            ToolResultContent::Image(ImageSource::Url { url }) => {
                assert_eq!(
                    url,
                    "https://[REDACTED]@cdn.host/a.png?api_key=[REDACTED]&w=100"
                );
            }
            other => panic!("预期 Url，实际：{other:?}"),
        }
        assert!(matches!(
            &out.output.content[2],
            ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                path,
                display_path,
                ..
            }) if path == "/repo/keys/[REDACTED]/pic.png" && display_path == "keys/[REDACTED]/pic.png"
        ));
        assert!(matches!(
            &out.output.content[3],
            ToolResultContent::ImageRef(ToolImageRef::Attachment {
                source_label: Some(label),
                ..
            }) if label == "token=[REDACTED]"
        ));
        assert_eq!(
            out.output.content[4],
            ToolResultContent::Text("[image omitted: image/png]".into())
        );
        let display = out
            .output
            .display_text
            .as_deref()
            .expect("display_text 应保留");
        assert!(
            display.starts_with("\x1b[32mok\x1b[0m\n"),
            "安全行应保留 SGR 色彩：{display:?}"
        );
        assert!(
            !display.contains("SPLITSECRET") && display.contains(REDACTED_PLACEHOLDER),
            "被 SGR 拆分的敏感凭据行必须脱敏并退回纯文本：{display:?}"
        );
    }
}
