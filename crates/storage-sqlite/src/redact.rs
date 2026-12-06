//! Trace 工具调用入参与出参的脱敏薄适配（见 ADR-0008 第 5 节、ADR-0020 第 1 节）。
//!
//! 全部底层文本、JSON、URL 与 PEM 脱敏规则均委托给独立基础 crate `security-redact`，
//! 本模块只负责对 `agent_core::{TraceToolRecord, ToolOutput}` 做结构字段遍历映射。

use agent_core::{ImageSource, ToolOutput, ToolResultContent, TraceToolRecord};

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

/// 工具输出深拷贝脱敏：文本清洗内联凭据，URL 图片清洗 userinfo 与敏感查询参数，Base64 原样保留。
pub(crate) fn redact_tool_output(output: &ToolOutput) -> ToolOutput {
    let content = output
        .content
        .iter()
        .map(|item| match item {
            ToolResultContent::Text(text) => {
                ToolResultContent::Text(security_redact::redact_text(text))
            }
            ToolResultContent::Image(ImageSource::Url { url }) => {
                ToolResultContent::Image(ImageSource::Url {
                    url: security_redact::redact_url(url),
                })
            }
            ToolResultContent::Image(ImageSource::Base64 { media_type, data }) => {
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: media_type.clone(),
                    data: data.clone(),
                })
            }
        })
        .collect();

    ToolOutput {
        content,
        is_error: output.is_error,
    }
}

#[cfg(test)]
mod tests {
    use agent_core::{
        ImageSource, ToolOutput, ToolResultContent, TraceToolRecord, TraceToolStatus,
    };
    use security_redact::REDACTED_PLACEHOLDER;
    use serde_json::{Value, json};

    use super::redact_tool_record;

    #[test]
    fn redacts_tool_record_while_preserving_base64_image() {
        let b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABsk-ant-fakebase64";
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
                    ToolResultContent::Image(ImageSource::Base64 {
                        media_type: "image/png".into(),
                        data: b64.into(),
                    }),
                ],
                is_error: false,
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
        match &out.output.content[2] {
            ToolResultContent::Image(ImageSource::Base64 { data, .. }) => {
                assert_eq!(data, b64, "Base64 图片载荷绝不得被脱敏破坏");
            }
            other => panic!("预期 Base64，实际：{other:?}"),
        }
    }
}
