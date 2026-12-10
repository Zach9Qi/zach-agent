//! 工作区级分层、依赖方向与反复制统一结构守卫（ADR-0003、ADR-0020 `G-01` / `G-07` / `G-08` / `G-11` / `G-12`）。
//!
//! 统一替代原分散在 `crates/{approval-policy,command-guard,provider-common,security-redact,workspace-sandbox}/tests/layering.rs`
//! 的 5 份重复清单解析与去注释词法器，共享单份 `common::rust_lexer` 实现并随 `src-tauri` 的 `integration` 二进制执行。

mod anti_copy_and_guards;
mod dep_closures;
mod support;
