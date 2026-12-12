//! 仅限测试使用的多协议 HTTP/SSE 本地 Mock 公共夹具（由各下游 crate 与本包测试通过 `test-support` feature 启用）。
//!
//! 收口三协议、[`agent_runtime`] 与桌面壳集成测试重复编写的 `MemoryCredentials`、
//! `RecordedHttp` / `RecordedRequest`、`MockReply`、`spawn_http_server` / `spawn_sse_server`、
//! `no_proxy_client`、协议 SSE 夹具与 `next_event` / `expect_stream_err`。

pub mod http_mock;
pub mod sse_fixtures;

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_core::{
    BoxFuture, CoreError, CredentialStore, ModelStream, ModelStreamEvent, SecretString,
};
use tokio::sync::Mutex;

pub use http_mock::{
    MockReply, RecordedHttp, RecordedRequest, json_ok_http_response, no_proxy_client, read_http,
    read_http_request, spawn_http_server, spawn_sse_server, write_json_response,
};
pub use sse_fixtures::{
    anthropic_sse_text, anthropic_sse_thinking_and_text, anthropic_sse_tool_use,
    openai_chat_sse_text, openai_responses_sse_text, sse_event,
};

/// 内存凭据存储测试替身，记录 `get_secret` 读取次数用于验证短路与防越界读取。
#[derive(Debug)]
pub struct MemoryCredentials {
    entries: Mutex<HashMap<String, SecretString>>,
    reads: AtomicUsize,
}

impl MemoryCredentials {
    /// 构造预置单个键值对的凭据存储。
    #[must_use]
    pub fn with_key(key: &str, secret: &str) -> Arc<Self> {
        let mut map = HashMap::new();
        map.insert(key.to_owned(), SecretString::new(secret));
        Arc::new(Self {
            entries: Mutex::new(map),
            reads: AtomicUsize::new(0),
        })
    }

    /// 构造空凭据存储。
    #[must_use]
    pub fn empty() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            reads: AtomicUsize::new(0),
        })
    }

    /// 返回累计触发 `get_secret` 的次数。
    #[must_use]
    pub fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl CredentialStore for MemoryCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let guard = self.entries.lock().await;
            Ok(guard.get(key).cloned())
        })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let mut guard = self.entries.lock().await;
            guard.insert(key.to_owned(), secret);
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let mut guard = self.entries.lock().await;
            guard.remove(key);
            Ok(())
        })
    }
}

/// 驱动 `ModelStream` 拉取下一条流事件。
pub async fn next_event(stream: &mut ModelStream) -> Option<Result<ModelStreamEvent, CoreError>> {
    poll_fn(|cx| stream.as_mut().poll_next(cx)).await
}

/// 断言建流结果必须失败并返回内部 `CoreError`。
pub fn expect_stream_err(res: Result<ModelStream, CoreError>, msg: &str) -> CoreError {
    match res {
        Ok(_) => panic!("{msg}"),
        Err(err) => err,
    }
}
