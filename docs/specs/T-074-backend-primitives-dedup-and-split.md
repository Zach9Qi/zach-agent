---
status: todo
updated: 2026-12-10
task: T-074
---

# T-074：后端底层原语与三协议 Provider 去重、超大生产文件拆解与内联测试迁出

## 目标

在不改变任何外部行为、错误码、IPC 契约与安全边界的前提下，将后端 6 个超 650 行存量生产文件拆至 ≤ 650 行、清零全部 3 处生产 `#[allow(clippy::too_many_lines)]`、收敛三协议 Provider 残留重复与底层原语越界，并将 12 个生产源文件中的超长内联 `#[cfg(test)]` 迁出至独立测试模块，为 `T-075` 抽离无头运行时扫清热点耦合。完整边界约定见 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 4 节。

## 范围

- **含**：
  - **拆解 6 个超 650 行 Rust 生产文件并清零 Rust 侧 `arch-baseline.json` 与 `allow_too_many_lines`**：
    - `crates/security-redact/src/text.rs`（1,634 行）拆分为 `text/{mod,json,url,pem,inline_kv,tokens}.rs`。
    - `crates/storage-sqlite/src/lib.rs`（943 行）拆分为 `lib.rs`（连接装配与 trait 委派）+ `sessions.rs` + `messages.rs` + `traces.rs`；删除 `lib.rs:30-33` 历史 `security_redact` 兼容重导出。
    - `crates/workspace-sandbox/src/path.rs`（883 行）拆分为 `path/{mod,normalize,validator,display}.rs`，并接收从 `crates/tool-fs/src/helpers.rs` 下沉的跨平台路径键与等价判定 `snapshot_path_key` / `workspace_roots_equivalent`。
    - `crates/command-guard/src/baseline.rs`（941 行）按命令风险族拆分子模块；拆解 `crates/command-guard/src/lexer.rs`（769 行，移除第 109 行 `#[allow(clippy::too_many_lines)]`）与 `crates/command-guard/src/unwrap.rs`（移除第 233 行 `#[allow(clippy::too_many_lines)]`）。
    - `crates/provider-openai-responses/src/sse/state.rs`（848 行）拆分为事件归并与终态结算子模块；拆短 `crates/provider-openai-responses/src/sse/mod.rs`（移除第 94 行 `#[allow(clippy::too_many_lines)]`）。
  - **收敛三协议 Provider 残留重复进 `crates/provider-common/`**：
    - 抽离公共请求基础校验（`model`/`max_tokens`/`temperature`）、`encode_image_url`、`ToolUse` 参数校验序列化、`ToolResult` 文本/图片占位拼接，供 `provider-anthropic`/`provider-openai-chat`/`provider-openai-responses` 复用。
    - 抽离 OpenAI 协议共享 Wire 辅助（`OpenAiModelsResponse`、`deserialize_null_default`、`is_retryable_error_code`）与 `open_stream`/`list_models` 共享样板，消除三协议间重复实现。
  - **清理单实现套壳**：移除 `crates/tool-terminal/src/process.rs:26-35` 仅单一生产实现的内部 `TreeKiller` trait（直接保留按平台条件编译函数）。
  - **迁出 `crates/` 内超 250 行内联 `#[cfg(test)]`**：将 `tool-fs/src/lib.rs`（987 行）、`approval-policy/src/engine.rs`（895 行）、`provider-openai-responses/src/sse/mod.rs`（742 行）、`provider-anthropic/src/encode.rs`（720 行）、`provider-openai-responses/src/encode.rs`（649 行）、`command-guard/src/lib.rs`（575 行）、`provider-openai-chat/src/{encode,sse}.rs`（各 543 行）、`security-redact/src/text.rs`（537 行）、`provider-anthropic/src/sse.rs`（524 行）、`context-budget/src/{lib,window,estimate}.rs`（379/266/257 行）、`tool-terminal/src/{process,output}.rs`（340/273 行）、`storage-sqlite/src/{lib,schema}.rs`（338/280 行）等生产文件尾部的内联测试迁至同级 `tests.rs` 或对应 `tests/`，经 `#[cfg(test)] mod tests;` 挂载，保持断言零删减（`src-tauri/src/` 内的超长内联测试随 [T-075](T-075-extract-headless-agent-runtime.md) 一并迁出）。
  - 同步收紧 `harness/arch-baseline.json`（清零全部 Rust `max_prod_lines` 与 `allow_too_many_lines` 条目）。
- **不含**：
  - 不抽离 `crates/agent-runtime` 或移动 `src-tauri/src/` 模块（归 [T-075](T-075-extract-headless-agent-runtime.md)）。
  - 不修改 SQLite Schema v5、`Storage` SPI 或 `StepTrace::boundary`（归 [T-076](T-076-schema-v6-turn-outcomes-and-remove-boundary-sentinel.md)）。
  - 不修改任何前端文件、IPC 黄金夹具或 E2E 测试。

## 行为规格

1. **安全与协议语义零回归**：
   - 给定全部既有脱敏边界（JSON 深层敏感键、URL `userinfo@` 与敏感参数、PEM 块上限、内联 KV、`sk-` 令牌与流式跨行切分），拆分后的 `security-redact` 产出与既有结果逐字节一致。
   - 给定 Windows `\\?\` 路径、大小写折叠、符号链接/目录联接与禁用模式矩阵，下沉至 `workspace-sandbox` 的 `snapshot_path_key` / `workspace_roots_equivalent` 与 `tool-fs` 还原预检行为完全等价。
   - 给定三协议请求编码、流式 SSE 解码与 `/v1/models` 同步样例，收敛进 `provider-common` 后各协议的错误码、重试条件、密钥擦除与事件顺序零变化。
2. **依赖矩阵与体量守卫**：
   - `security-redact`、`workspace-sandbox`、`command-guard` 生产依赖闭包仍为零上层/零异步/零 DB/零桌面壳依赖；`tool-fs` 与 `tool-terminal` 生产依赖仍不含 `approval-policy`。
   - 全仓全部 `crates/` Rust 生产文件满足 `prod_lines <= 650` 且生产代码 0 处 `#[allow(clippy::too_many_lines)]`；`crates/` 内任何生产源文件内联 `#[cfg(test)]` 不超过 250 行。
   - `crates/storage-sqlite` 不再重新导出 `security_redact` 符号；同步更新 `crates/storage-sqlite/tests/storage_sqlite.rs:2142,2145` 至 `security_redact::{REDACTED_PLACEHOLDER, redact_text}`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | Rust 侧 `arch-baseline.json` 的 `max_prod_lines` 与 `allow_too_many_lines` 全部清零，全仓 Rust 生产文件 ≤ 650 行且 0 处生产 `too_many_lines` 豁免 | `python harness/bin/hx.py check arch` |
| A2 | 安全原语、存储、工具与三协议全部单测与集成测试零断言删减且全绿，无 `clippy` 警告 | `cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace` |
| A3 | `workspace_layering`（G-01/G-07/G-08/G-11）与 `agent-core` 分层守卫全绿，确认无依赖倒置与重复原语定义 | `cargo test -p agent-core --test layering; cargo test -p zach-agent --test integration workspace_layering` |
| A4 | 目标生产源文件超 250 行内联 `#[cfg(test)]` 全部迁至独立 `tests.rs` 或 `tests/`，且 `storage-sqlite` 不再重导出 `security_redact`、`tool-terminal` 不再含单实现 `TreeKiller` | 静态核查 diff + `cargo test --workspace` |
| A5 | 全量本地门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 契约依据：[ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 4 节与 [ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md)。
- **PR 体量控制**：本任务涉及 10+ 处拆文件与测试搬迁，若单 PR diff 超出 2,000 行审阅舒适区，实施阶段可在同一任务下保持清晰提交或按“原语拆解与测试迁出”/“Provider 去重”逻辑分节，确保每个子模块高内聚且零行为变更。
- **G-07/G-08 守卫同步**：将 `snapshot_path_key` / `workspace_roots_equivalent` 下沉至 `workspace-sandbox` 及新增 `provider-common` 公共辅助后，在 `workspace_layering.rs` 补充对应反复制防线，防止其他 crate 再次拷贝。

## 待澄清

- 无。
