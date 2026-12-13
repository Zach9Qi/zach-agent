//! 统一集成测试入口：合并 `crates/agent-core/tests/` 为单个测试二进制，减少链接开销。

mod common;

mod compaction_loop;
mod context_budget;
mod image_fallback_loop;
mod ir_capability;
mod layering;
mod manifest;
mod react_loop;
