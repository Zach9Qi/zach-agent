//! T-023 集成测试：按会话工作区绑定、TOCTOU 独占槽位、内置工具与审批策略闭环、
//! 多会话/过期 `runId` 防碰撞、并发 `"always"`/`"deny"` 互斥及安全前缀词法复检。

mod file_and_extra_tools;
mod support;
mod terminal_policy;
mod terminal_shell;
mod workspace_slots;
