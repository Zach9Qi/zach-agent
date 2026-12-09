//! 统一集成测试入口：合并 `crates/provider-openai-responses/tests/` 为单个测试二进制，减少链接开销。

mod http_stream;
mod list_models;
