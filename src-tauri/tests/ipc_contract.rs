//! T-012 / T-018（ADR-0010 / ADR-0011）桌面壳真窗口/Mock 应用与 `RuntimeAuthority` ACL 最小授权契约测试。
//!
//! 非桌面壳依赖的纯 DTO 脱敏、事件投影与 Trace 步对齐测试已下沉至 `crates/runtime-dto` 与 `crates/agent-runtime`。

mod acl;
mod support;
