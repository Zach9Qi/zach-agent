//! 极薄多 Agent 驱动层（会话拉起/轮询/取消 + 本地轨迹发现），原生支持 `AntigravityDriver` 与通用 `CliProcessDriver`。

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::plan::{
    CliDriverConfig, DriverKind, HarnessConfig, HarnessPaths, RunSnapshot, now_ms, read_json,
    write_json_atomic,
};
use crate::trace::{SessionTrace, discover_local_transcripts, parse_transcript_file};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 单次 Agent 会话启动规格。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchSpec {
    pub title: String,
    pub prompt: String,
    pub cwd: PathBuf,
    pub prompt_file: PathBuf,
    pub output_file: PathBuf,
    pub model: Option<String>,
    pub tags: Vec<String>,
}

/// 归一化会话运行态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Cancelling,
    Idle,
    Failed(String),
}

/// 极薄 Agent 驱动接口：3 个会话生命周期方法 + 1 个可选本地轨迹发现方法。
pub trait AgentDriver: Send + Sync + std::fmt::Debug {
    fn launch(&self, spec: LaunchSpec) -> BoxFuture<'_, Result<String, String>>;
    fn poll(&self, session_id: &str) -> BoxFuture<'_, Result<RunState, String>>;
    fn cancel(&self, session_id: &str) -> BoxFuture<'_, Result<(), String>>;

    /// 发现自 `since_ms` 以来当前项目的本地会话轨迹并归一化为统一 Step 摘要（默认返回空）。
    fn collect_recent_traces(
        &self,
        since_ms: i64,
    ) -> BoxFuture<'_, Result<Vec<SessionTrace>, String>> {
        let _ = since_ms;
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// 缓存在 `.harness/runtime/agy_endpoint.json` 的 Antigravity Language Server 端点信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgyEndpointCache {
    pub ls_address: String,
    pub csrf_token: String,
    pub project_id: Option<String>,
    pub app_data_dir: Option<String>,
    pub updated_at_ms: i64,
}

/// 若当前进程处于 Antigravity 终端环境，自动刷新 `.harness/runtime/agy_endpoint.json`；否则读取已有缓存。
pub fn refresh_or_load_agy_endpoint(paths: &HarnessPaths) -> Option<AgyEndpointCache> {
    let ls_addr = std::env::var("ANTIGRAVITY_LS_ADDRESS")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let csrf = std::env::var("ANTIGRAVITY_CSRF_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    if let (Some(ls_address), Some(csrf_token)) = (ls_addr, csrf) {
        let cache = AgyEndpointCache {
            ls_address,
            csrf_token,
            project_id: non_empty_env("ANTIGRAVITY_PROJECT_ID"),
            app_data_dir: non_empty_env("ANTIGRAVITY_APP_DATA_DIR"),
            updated_at_ms: now_ms(),
        };
        let _ = write_json_atomic(&paths.agy_endpoint_file(), &cache);
        return Some(cache);
    }

    let file = paths.agy_endpoint_file();
    if file.is_file() {
        read_json(&file).ok()
    } else {
        None
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub fn resolve_agy_app_data_dir(endpoint: Option<&AgyEndpointCache>) -> Option<PathBuf> {
    if let Some(dir) = non_empty_env("ANTIGRAVITY_APP_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = endpoint.and_then(|e| e.app_data_dir.as_deref()) {
        return Some(PathBuf::from(dir));
    }
    let home = non_empty_env("USERPROFILE").or_else(|| non_empty_env("HOME"))?;
    Some(PathBuf::from(home).join(".gemini").join("antigravity"))
}

/// 根据 `.harness/config.toml` 构建当前激活的驱动实例。
pub fn build_driver(
    paths: &HarnessPaths,
    config: &HarnessConfig,
) -> Result<Arc<dyn AgentDriver>, String> {
    match config.driver {
        DriverKind::Antigravity => Ok(Arc::new(AntigravityDriver::new(paths.clone())?)),
        DriverKind::Cli => Ok(Arc::new(CliProcessDriver::new(
            paths.clone(),
            config.cli.clone(),
        )?)),
    }
}

/// 原生适配 Antigravity `ConversationService` Connect HTTP+JSON 与本地 `transcript.jsonl` 采集。
#[derive(Debug, Clone)]
pub struct AntigravityDriver {
    paths: HarnessPaths,
    client: reqwest::Client,
    endpoint_override: Option<AgyEndpointCache>,
}

impl AntigravityDriver {
    pub fn new(paths: HarnessPaths) -> Result<Self, String> {
        let _ = refresh_or_load_agy_endpoint(&paths);
        // 禁用系统代理，防止本地回环 localhost Language Server 请求误走系统 HTTP 代理返回 502。
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| format!("初始化 Antigravity HTTP 客户端失败：{e}"))?;
        Ok(Self {
            paths,
            client,
            endpoint_override: None,
        })
    }

    #[must_use]
    pub fn with_endpoint_for_test(mut self, endpoint: AgyEndpointCache) -> Self {
        self.endpoint_override = Some(endpoint);
        self
    }

    fn resolve_endpoint(&self) -> Result<AgyEndpointCache, String> {
        if let Some(ep) = &self.endpoint_override {
            return Ok(ep.clone());
        }
        refresh_or_load_agy_endpoint(&self.paths).ok_or_else(|| {
            format!(
                "未找到 Antigravity Language Server 端点：请先在 Antigravity 终端内运行一次 `cargo xtask init` 以缓存 {}",
                self.paths.agy_endpoint_file().display()
            )
        })
    }

    async fn post_rpc<Req: Serialize, Resp: serde::de::DeserializeOwned>(
        &self,
        ep: &AgyEndpointCache,
        method: &str,
        body: &Req,
    ) -> Result<Resp, String> {
        let base = if ep.ls_address.starts_with("http://") || ep.ls_address.starts_with("https://")
        {
            ep.ls_address.trim_end_matches('/').to_owned()
        } else {
            format!("http://{}", ep.ls_address.trim_end_matches('/'))
        };
        let url = format!("{base}/product.v1.ConversationService/{method}");
        let resp = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Connect-Protocol-Version", "1")
            .header("x-antigravity-csrf-token", &ep.csrf_token)
            .json(body)
            .send()
            .await
            .map_err(|e| format!("调用 ConversationService/{method} 失败：{e}"))?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| format!("读取 ConversationService/{method} 响应失败：{e}"))?;
        if !status.is_success() {
            return Err(format!(
                "ConversationService/{method} 返回 HTTP {}：{}",
                status.as_u16(),
                text.trim()
            ));
        }
        serde_json::from_str(&text)
            .map_err(|e| format!("解析 ConversationService/{method} 响应 JSON 失败：{e}"))
    }

    async fn list_project_conversation_ids(
        &self,
        ep: &AgyEndpointCache,
        since_ms: i64,
    ) -> Result<BTreeSet<String>, String> {
        let mut ids = BTreeSet::new();
        let mut page_token: Option<String> = None;

        for _ in 0..20 {
            let req = ListConversationsReq {
                page_size: 100,
                page_token: page_token.clone(),
                project_id: ep.project_id.clone(),
                include_archived: true,
            };
            let resp: ListConversationsResp = self.post_rpc(ep, "ListConversations", &req).await?;
            let mut reached_older = false;
            for conv in resp.conversations {
                let updated_ms = conv
                    .state
                    .as_ref()
                    .and_then(|s| s.update_time.as_deref())
                    .and_then(parse_rfc3339_ms)
                    .unwrap_or(i64::MAX);
                if updated_ms >= since_ms {
                    ids.insert(conv.id);
                } else {
                    reached_older = true;
                }
            }
            match resp.next_page_token.filter(|t| !t.is_empty()) {
                Some(next) if !reached_older => page_token = Some(next),
                _ => break,
            }
        }
        Ok(ids)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateConversationReq {
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<String>,
    title: String,
    tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    prompt: Vec<PromptTextItem>,
}

#[derive(Serialize)]
struct PromptTextItem {
    text: String,
}

#[derive(Deserialize)]
struct CreateConversationResp {
    conversation: Option<AgyConversation>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdReq<'a> {
    conversation_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListConversationsReq {
    page_size: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    page_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<String>,
    include_archived: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListConversationsResp {
    #[serde(default)]
    conversations: Vec<AgyConversation>,
    #[serde(default)]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct AgyConversation {
    #[serde(default)]
    id: String,
    #[serde(default)]
    state: Option<AgyConversationState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgyConversationState {
    #[serde(default)]
    run_state: Option<String>,
    #[serde(default)]
    update_time: Option<String>,
}

fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

impl AgentDriver for AntigravityDriver {
    fn launch(&self, spec: LaunchSpec) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let ep = self.resolve_endpoint()?;
            let mut tags = vec!["xtask-harness".to_owned()];
            tags.extend(spec.tags);
            let req = CreateConversationReq {
                project_id: ep.project_id.clone(),
                title: spec.title,
                tags,
                model: spec.model.filter(|m| !m.trim().is_empty()),
                prompt: vec![PromptTextItem { text: spec.prompt }],
            };
            let resp: CreateConversationResp =
                self.post_rpc(&ep, "CreateConversation", &req).await?;
            let id = resp
                .conversation
                .map(|c| c.id)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| "CreateConversation 未返回有效的 conversation.id".to_owned())?;
            Ok(id)
        })
    }

    fn poll(&self, session_id: &str) -> BoxFuture<'_, Result<RunState, String>> {
        let sid = session_id.to_owned();
        Box::pin(async move {
            let ep = self.resolve_endpoint()?;
            let resp: AgyConversation = self
                .post_rpc(
                    &ep,
                    "GetConversation",
                    &ConversationIdReq {
                        conversation_id: &sid,
                    },
                )
                .await?;
            let state_str = resp
                .state
                .and_then(|s| s.run_state)
                .unwrap_or_else(|| "RUN_STATE_IDLE".to_owned());
            Ok(match state_str.as_str() {
                "RUN_STATE_RUNNING" => RunState::Running,
                "RUN_STATE_CANCELLING" => RunState::Cancelling,
                "RUN_STATE_IDLE" => RunState::Idle,
                other => RunState::Failed(format!("未知的 Antigravity runState `{other}`")),
            })
        })
    }

    fn cancel(&self, session_id: &str) -> BoxFuture<'_, Result<(), String>> {
        let sid = session_id.to_owned();
        Box::pin(async move {
            let Ok(ep) = self.resolve_endpoint() else {
                return Ok(());
            };
            let _: Result<serde_json::Value, String> = self
                .post_rpc(
                    &ep,
                    "CancelConversation",
                    &ConversationIdReq {
                        conversation_id: &sid,
                    },
                )
                .await;
            Ok(())
        })
    }

    fn collect_recent_traces(
        &self,
        since_ms: i64,
    ) -> BoxFuture<'_, Result<Vec<SessionTrace>, String>> {
        Box::pin(async move {
            let ep = self
                .endpoint_override
                .clone()
                .or_else(|| refresh_or_load_agy_endpoint(&self.paths));
            let Some(app_data_dir) = resolve_agy_app_data_dir(ep.as_ref()) else {
                return Ok(Vec::new());
            };
            let brain_dir = app_data_dir.join("brain");
            if !brain_dir.is_dir() {
                return Ok(Vec::new());
            }

            let mut known_ids = collect_harness_run_session_ids(&self.paths, since_ms);
            if let Some(ref endpoint) = ep
                && let Ok(listed) = self.list_project_conversation_ids(endpoint, since_ms).await
            {
                known_ids.extend(listed);
            }

            discover_local_transcripts(&brain_dir, &self.paths.repo_root, &known_ids, since_ms)
        })
    }
}

fn collect_harness_run_session_ids(paths: &HarnessPaths, since_ms: i64) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let Ok(entries) = fs::read_dir(paths.runs_dir()) else {
        return ids;
    };
    for entry in entries.flatten() {
        let state_file = entry.path().join("state.json");
        if let Ok(snap) = RunSnapshot::load(&state_file)
            && snap.updated_at_ms >= since_ms
        {
            for task in snap.tasks {
                ids.extend(task.session_ids);
            }
        }
    }
    ids
}

/// 通用命令行 Agent 驱动：拉起外部 CLI 子进程并从 `<trace_dir>/*.jsonl` 采集同构轨迹。
#[derive(Debug)]
pub struct CliProcessDriver {
    paths: HarnessPaths,
    config: CliDriverConfig,
    children: Mutex<HashMap<String, ChildEntry>>,
}

#[derive(Debug)]
struct ChildEntry {
    child: Option<Child>,
    terminal_state: Option<RunState>,
}

impl CliProcessDriver {
    pub fn new(paths: HarnessPaths, config: CliDriverConfig) -> Result<Self, String> {
        if config.program.trim().is_empty() {
            return Err("CliProcessDriver 需要非空的 program 配置".to_owned());
        }
        Ok(Self {
            paths,
            config,
            children: Mutex::new(HashMap::new()),
        })
    }

    fn trace_dir(&self) -> PathBuf {
        self.config
            .trace_dir
            .as_deref()
            .map(|p| {
                let candidate = Path::new(p);
                if candidate.is_absolute() {
                    candidate.to_path_buf()
                } else {
                    self.paths.repo_root.join(candidate)
                }
            })
            .unwrap_or_else(|| self.paths.runtime_dir().join("cli-traces"))
    }
}

impl AgentDriver for CliProcessDriver {
    fn launch(&self, spec: LaunchSpec) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let trace_dir = self.trace_dir();
            fs::create_dir_all(&trace_dir)
                .map_err(|e| format!("创建 CLI 轨迹目录 {} 失败：{e}", trace_dir.display()))?;

            let session_id = format!("cli-{}-{}", now_ms(), std::process::id());
            let trace_file = trace_dir.join(format!("{session_id}.jsonl"));
            let stdout_file = fs::File::create(&trace_file)
                .map_err(|e| format!("创建轨迹输出文件 {} 失败：{e}", trace_file.display()))?;

            let mut cmd = Command::new(&self.config.program);
            cmd.args(&self.config.args)
                .current_dir(&spec.cwd)
                .env("HARNESS_SESSION_ID", &session_id)
                .env("HARNESS_PROMPT_FILE", &spec.prompt_file)
                .env("HARNESS_OUTPUT_FILE", &spec.output_file)
                .env("HARNESS_CWD", &spec.cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::from(stdout_file))
                .stderr(Stdio::inherit());
            if let Some(model) = &spec.model {
                cmd.env("HARNESS_MODEL", model);
            }

            let child = cmd
                .spawn()
                .map_err(|e| format!("启动 CLI Agent `{}` 失败：{e}", self.config.program))?;
            let mut guard = self.children.lock().await;
            guard.insert(
                session_id.clone(),
                ChildEntry {
                    child: Some(child),
                    terminal_state: None,
                },
            );
            Ok(session_id)
        })
    }

    fn poll(&self, session_id: &str) -> BoxFuture<'_, Result<RunState, String>> {
        let sid = session_id.to_owned();
        Box::pin(async move {
            let mut guard = self.children.lock().await;
            let Some(entry) = guard.get_mut(&sid) else {
                return Err(format!("未知的 CLI 会话 ID `{sid}`"));
            };
            if let Some(done) = &entry.terminal_state {
                return Ok(done.clone());
            }
            let Some(child) = entry.child.as_mut() else {
                return Ok(RunState::Idle);
            };
            match child.try_wait() {
                Ok(None) => Ok(RunState::Running),
                Ok(Some(status)) if status.success() => {
                    entry.child = None;
                    entry.terminal_state = Some(RunState::Idle);
                    Ok(RunState::Idle)
                }
                Ok(Some(status)) => {
                    let st = RunState::Failed(format!("CLI 子进程非零退出：{status}"));
                    entry.child = None;
                    entry.terminal_state = Some(st.clone());
                    Ok(st)
                }
                Err(e) => Err(format!("轮询 CLI 子进程 `{sid}` 失败：{e}")),
            }
        })
    }

    fn cancel(&self, session_id: &str) -> BoxFuture<'_, Result<(), String>> {
        let sid = session_id.to_owned();
        Box::pin(async move {
            let mut guard = self.children.lock().await;
            if let Some(entry) = guard.get_mut(&sid)
                && let Some(mut child) = entry.child.take()
            {
                let _ = child.kill().await;
                entry.terminal_state = Some(RunState::Failed("cancelled".to_owned()));
            }
            Ok(())
        })
    }

    fn collect_recent_traces(
        &self,
        since_ms: i64,
    ) -> BoxFuture<'_, Result<Vec<SessionTrace>, String>> {
        Box::pin(async move {
            let dir = self.trace_dir();
            if !dir.is_dir() {
                return Ok(Vec::new());
            }
            let mut out = Vec::new();
            let entries = fs::read_dir(&dir)
                .map_err(|e| format!("读取 CLI 轨迹目录 {} 失败：{e}", dir.display()))?;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
                    continue;
                }
                let modified_ms = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| i64::try_from(d.as_millis()).ok())
                    .unwrap_or(0);
                if modified_ms < since_ms {
                    continue;
                }
                let sid = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("cli-session")
                    .to_owned();
                if let Ok(trace) = parse_transcript_file(&sid, &path, true)
                    && !trace.steps.is_empty()
                {
                    out.push(trace);
                }
            }
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn antigravity_driver_launches_and_polls_over_connect_json() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for expected in ["CreateConversation", "GetConversation"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);
                assert!(req_str.contains(expected), "req: {req_str}");
                assert!(
                    req_str
                        .to_ascii_lowercase()
                        .contains("x-antigravity-csrf-token: test-csrf")
                );

                let body = if expected == "CreateConversation" {
                    r#"{"conversation":{"id":"conv-123"}}"#
                } else {
                    r#"{"id":"conv-123","state":{"runState":"RUN_STATE_IDLE"}}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let paths = HarnessPaths::new(tmp.path());
        let driver = AntigravityDriver::new(paths)
            .unwrap()
            .with_endpoint_for_test(AgyEndpointCache {
                ls_address: addr.to_string(),
                csrf_token: "test-csrf".to_owned(),
                project_id: Some("proj-1".to_owned()),
                app_data_dir: None,
                updated_at_ms: 1,
            });

        let sid = driver
            .launch(LaunchSpec {
                title: "T-01 Implement".to_owned(),
                prompt: "Implement feature".to_owned(),
                cwd: tmp.path().to_path_buf(),
                prompt_file: tmp.path().join("prompt.md"),
                output_file: tmp.path().join("output.json"),
                model: Some("pro".to_owned()),
                tags: vec!["task:t1".to_owned()],
            })
            .await
            .unwrap();
        assert_eq!(sid, "conv-123");
        assert_eq!(driver.poll(&sid).await.unwrap(), RunState::Idle);
        server.await.unwrap();
    }
}
