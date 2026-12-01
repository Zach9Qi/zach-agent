//! Trace 落盘前强制脱敏：经 `load_traces` 与原生 SQL / 数据库文件字节双重核验零明文残留。
#![allow(clippy::unwrap_used)]

mod common;

use agent_core::{
    ImageSource, Storage, ToolOutput, ToolResultContent, TraceEntry, TraceToolRecord,
};
use common::{raw_conn, rich_messages, session, temp_db, trace};
use serde_json::{Value, json};
use storage_sqlite::SqliteStorage;

const SECRETS: [&str; 15] = [
    "sk-ant-api03-SECRETanthropic0001",
    "sk-proj-SECRETopenai0002",
    "ghp_SECRETgithub000000000003",
    "AIzaSyD-SECRETgoogle00000004",
    "AKIAIOSFODNN7SECRET5",
    "eyJhbGciOiJSECRETbearer0006",
    "SECRETxapikey0007",
    "hunter2-SECRET0008",
    "SECRETnested0009",
    "SECRETjsonintext0010",
    "SECRETurlpass0011",
    "SECRETquerytoken0012",
    "SECRETescapedjson0013",
    "SECRETcliflag0014",
    "SECRETharheader0015",
];

fn sensitive_trace(session_id: &str) -> TraceEntry {
    let mut entry = trace(session_id, "tr_secret", 0, 5_000);
    entry.tool_calls = vec![TraceToolRecord {
        tool_use_id: "tu_secret".to_owned(),
        tool_name: "shell".to_owned(),
        arguments: json!({
            "api_key": SECRETS[0],
            "headers": {
                "x-api-key": SECRETS[6],
                "Authorization": format!("Bearer {}", SECRETS[5]),
            },
            "auth": [{ "Password": SECRETS[7] }, { "client-secret": { "inner": SECRETS[8] } }],
            "command": format!(
                "curl -H 'Authorization: Bearer {}' https://api.example.com --key {} && export GH={} G={} A={}",
                SECRETS[5], SECRETS[1], SECRETS[2], SECRETS[3], SECRETS[4]
            ),
            "log": format!(r#"POST body={{\"password\":\"{}\"}}"#, SECRETS[12]),
            "argv": format!("mysql --password {} -h db", SECRETS[13]),
            "har": [{ "name": "Authorization", "value": SECRETS[14] }],
            "timeout_ms": 3000,
            "token_budget": null,
        }),
        output: ToolOutput {
            content: vec![
                ToolResultContent::Text(format!(
                    "{{\"status\":\"ok\",\"config\":{{\"access_token\":\"{}\",\"note\":\"use {} later\"}}}}",
                    SECRETS[9], SECRETS[0]
                )),
                ToolResultContent::Text(format!(
                    "cloning https://deploy:{}@git.example.com/repo.git?token={}&branch=main done",
                    SECRETS[10], SECRETS[11]
                )),
                ToolResultContent::Image(ImageSource::Url {
                    url: format!(
                        "https://bot:{}@img.example.com/x.png?api_key={}&w=10",
                        SECRETS[10], SECRETS[11]
                    ),
                }),
                ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".to_owned(),
                    data: "iVBORw0KGgoAKIAsk-AIzaghp_Bearer+/==".to_owned(),
                }),
            ],
            is_error: false,
        },
        duration_ms: 77,
    }];
    entry
}

fn assert_no_secret(haystack: &str, where_: &str) {
    for secret in SECRETS {
        assert!(
            !haystack.contains(secret),
            "{where_} 残留明文 `{secret}`：{haystack}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn traces_are_redacted_before_hitting_disk_while_messages_stay_lossless() {
    let db = temp_db();
    let messages = rich_messages("s", 0, 4_000);
    {
        let storage = SqliteStorage::open(&db.path).unwrap();
        storage.create_session(session("s", 1, 1)).await.unwrap();
        storage.append_messages("s", &messages).await.unwrap();
        storage
            .append_traces("s", &[sensitive_trace("s")])
            .await
            .unwrap();

        let loaded = storage.load_traces("s").await.unwrap();
        assert_eq!(loaded.len(), 1);
        let record = &loaded[0].tool_calls[0];
        assert_no_secret(&serde_json::to_string(&loaded).unwrap(), "load_traces");

        // 敏感键整值替换（大小写与分隔符不敏感），非敏感键与 null 原样保留。
        let args = &record.arguments;
        assert_eq!(args["api_key"], "[REDACTED]");
        assert_eq!(args["headers"]["x-api-key"], "[REDACTED]");
        assert_eq!(args["headers"]["Authorization"], "[REDACTED]");
        assert_eq!(args["auth"][0]["Password"], "[REDACTED]");
        assert_eq!(
            args["auth"][1]["client-secret"], "[REDACTED]",
            "对象值整体替换"
        );
        assert_eq!(args["timeout_ms"], 3000);
        assert_eq!(args["token_budget"], Value::Null);
        let command = args["command"].as_str().unwrap();
        assert!(command.starts_with("curl -H 'Authorization: "), "{command}");
        assert!(command.contains("https://api.example.com"), "{command}");
        assert!(command.contains("[REDACTED]"), "{command}");

        // 文本内嵌 JSON：键脱敏后仍是合法 JSON，结构保留。
        let ToolResultContent::Text(json_text) = &record.output.content[0] else {
            panic!("第 1 项应为文本");
        };
        let parsed: Value = serde_json::from_str(json_text).unwrap();
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["config"]["access_token"], "[REDACTED]");
        assert_eq!(parsed["config"]["note"], "use [REDACTED] later");

        let ToolResultContent::Text(url_text) = &record.output.content[1] else {
            panic!("第 2 项应为文本");
        };
        assert_eq!(
            url_text,
            "cloning https://[REDACTED]@git.example.com/repo.git?token=[REDACTED]&branch=main done"
        );
        assert_eq!(
            record.output.content[2],
            ToolResultContent::Image(ImageSource::Url {
                url: "https://[REDACTED]@img.example.com/x.png?api_key=[REDACTED]&w=10".to_owned()
            })
        );
        assert_eq!(
            record.output.content[3],
            ToolResultContent::Image(ImageSource::Base64 {
                media_type: "image/png".to_owned(),
                data: "iVBORw0KGgoAKIAsk-AIzaghp_Bearer+/==".to_owned(),
            }),
            "Base64 图片数据不得被改写"
        );
        assert_eq!(record.duration_ms, 77);

        // 消息表 IR 不参与脱敏，ReasoningOpaque.payload 与 Base64 无损。
        assert_eq!(storage.load_messages("s").await.unwrap(), messages);
    }

    let conn = raw_conn(&db.path);
    let raw: String = conn
        .query_row(
            "SELECT tool_calls_json FROM traces WHERE id = 'tr_secret'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_no_secret(&raw, "traces.tool_calls_json");
    drop(conn);

    // 整个数据库目录（主文件 + WAL/SHM）字节级扫描。
    let dir = db.path.parent().unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_no_secret(&text, "数据库文件");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn redaction_does_not_mutate_caller_input() {
    let storage = SqliteStorage::open_in_memory().unwrap();
    storage.create_session(session("s", 1, 1)).await.unwrap();
    let entry = sensitive_trace("s");
    let before = entry.clone();
    storage
        .append_traces("s", std::slice::from_ref(&entry))
        .await
        .unwrap();
    assert_eq!(entry, before);
}
