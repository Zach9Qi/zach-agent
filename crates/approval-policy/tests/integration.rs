//! 统一集成测试入口：合并 `crates/approval-policy/tests/` 为单个测试二进制，减少链接开销。

mod runtime_integration;
mod workspace_filesystem;
