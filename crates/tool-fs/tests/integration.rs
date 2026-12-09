//! 统一集成测试入口：合并 `crates/tool-fs/tests/` 为单个测试二进制，减少链接开销。

mod fs_sandbox;
mod runtime_integration;
mod snapshot_restore;
