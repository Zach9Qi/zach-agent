//! 薄透传至 `provider_common::test_support` 本地 HTTP/SSE Mock 夹具（不整文件删除以保持稳定）。

pub use provider_common::test_support::{
    anthropic_sse_text, openai_chat_sse_text, spawn_sse_server, sse_event,
};
