---
status: todo
updated: 2026-12-14
task: T-151
---

# T-151：新建纯 Rust `crates/prompt-kit`（L0 内核、内置代码助手、画像/规则发现与三段编译器）

## 目标

新增零 Tauri/DB/网络依赖的纯 Rust 工作区 crate `crates/prompt-kit`，落地 L0 极简通用内核、内置只读「代码助手」预设、`profile.md`、全局与受信任工作区 Rules 发现解析、逐层字节预算诊断与三段式确定性 `PromptCompiler`（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 2 节）。

## 范围

- **做**：
  - 根 `Cargo.toml` `[workspace.dependencies]` 引入纯 Rust 轻量 YAML 解析依赖（零 C FFI / 零异步与网络，如 `serde-saphyr` 或 `yaml-rust2`）；新建 `crates/prompt-kit/`（首行 `#![forbid(unsafe_code)]`，`[lints] workspace = true`，依赖仅限 `agent-core`、`workspace-sandbox`、`serde`、`serde_json`、`sha2` 与该 YAML 库）。
  - `harness/bin/lib/rust_deps.py`：在 `_FORBIDDEN_CLOSURES` 登记 `"prompt-kit"` 禁用闭包（`_SYNC_NO_IO` 及精确 crate 名 `runtime-dto`、`runtime-config`、`agent-runtime`、`approval-policy`、`context-manager`、`provider-common`、`provider-anthropic`、`provider-openai-chat`、`provider-openai-responses`、`tool-fs`、`tool-terminal`、`terminal-pty`，不使用 `_matches_forbidden` 不支持的 `*` 通配符），在 `runtime-dto`/`runtime-config`/`context-manager`/`approval-policy` 禁用项补入 `"prompt-kit"`，并将 `"prompt-kit"` 加入 `_FORBID_UNSAFE_CRATES`（属收紧门禁，非放宽）。
  - 实现内置资产：L0 通用平台内核（`< 500` tokens，零编程假设）与唯一内置只读预设 `code-assistant`（「代码助手」）。
  - 实现资产解析与安全发现：
    - 用户全局（`<app_config_dir>`）：`profile.md`、`presets/*.md`、`rules/*.md`（支持 YAML frontmatter：`name`/`title`/`description`/`enabled`/`defaultModel`/`defaultReasoningEffort`/`defaultApprovalMode`/`allowedTools`/`allowedSkills`）；
    - 已信任空间（仅调用方传入 `workspace_trusted == true` 时扫描）：`.zach/rules/*.md`，以及 `external_instructions_enabled == true` 时的根目录 `AGENTS.md` / `CLAUDE.md`（规范化真实路径去重）。
  - 实现逐层预算裁决与三段 `PromptCompiler`：单规则 `8 KiB`、全局总计 `24 KiB`、空间总计 `32 KiB`，单文件物理读取上限 `256 KiB`，UTF-8 安全字符边界截断并生成结构化 `PromptDiagnostic`、`EffectivePromptBreakdown`（按层估算 token）及确定性 `PromptCacheKey`；预留 `AssetSource::CapabilityPack` 枚举变体供 P4 扩展。
- **不做**：
  - 不实现 `SKILL.md` / `load_skill` / `read_skill_resource`（归 `T-155`）与 `templates/*.md` / 写入 CRUD（归 `T-158`）；不接入 `agent-runtime` 或前端（与 `T-152` 在 Wave 2 并行零冲突）。

## 行为规格

1. **L0 空白态与缺失预设降级**：未指定 `preset_id` 时仅将 L0 平台内核写入 `static_blocks`，不含任何编程角色指令；指定了磁盘上已不存在的 `preset_id` 时不报错阻断，优雅降级至 L0 通用态并在 `diagnostics` 产出 `preset_missing` 警告。
2. **未信任工作区零泄露**：给定包含 `.zach/rules/` 与 `AGENTS.md` 的工作区，当 `workspace_trusted == false` 或 `workspace_root == None` 时，编译器不得读取任何工作区文件，`session_blocks` 零空间规则内容；仅当 `workspace_trusted == true` 才加载 `.zach/rules/*.md`，且仅当 `external_instructions_enabled == true` 才加载 `AGENTS.md`/`CLAUDE.md`。
3. **软链逃逸拦截与防 OOM 读上限**：给定指向根外文件（如工作区外私钥）的符号链接 `AGENTS.md` 或 `rules/evil.md`，经 `workspace-sandbox` 规范化后判为越界并拒绝读取，同时记录 `path_escape_blocked` 诊断；超过 `256 KiB` 的单文件在受限读取器内截断而不全量读入内存；`CLAUDE.md` 软链指向同工作区内 `AGENTS.md` 时按规范化路径去重只注入一次。
4. **确定性排序、预算裁决与缓存卫生**：同目录规则严格按规范化相对路径字典序拼接；超出 `8 KiB`（单条）/ `24 KiB`（全局）/ `32 KiB`（空间）上限时按 UTF-8 字符边界截断（含多字节中文绝不 panic），每处截断必产出带 `source_path`/`original_bytes`/`kept_bytes` 的诊断项；`dynamic_tail` 仅包含本地日期 `YYYY-MM-DD`、当前 `ApprovalMode` 与工作区绑定/信任态，绝不含小时/分钟/秒；相同 `preset_id` 与规范化 `workspace_root` 生成恒定 `cache_key`。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | L0 通用态、内置 `code-assistant`、frontmatter 解析、未信任隔离、软链逃逸拦截、`AGENTS.md`/`CLAUDE.md` 去重、`8/24/32 KiB` UTF-8 截断诊断与 `cache_key` 确定性全部通过 | `crates/prompt-kit` 单测 | `cargo test -p prompt-kit` |
| A2 | `prompt-kit` 依赖闭包零异步/网络/DB/Tauri、`#![forbid(unsafe_code)]`、`[lints] workspace = true` 通过 `rust_deps.py` 与 `agent-core` 清单校验 | 静态架构守卫 + 全量门禁 | `cargo test -p agent-core --test manifest; python harness/bin/hx.py gate` |

## 设计要点

- **模块切分防超行**：建议拆分为 `builtin.rs`（L0 与 `code-assistant`）、`frontmatter.rs`（YAML 解析）、`discovery.rs`（安全扫描与软链拦截）、`budget.rs`（UTF-8 边界预算与诊断）与 `compiler.rs`（三段装配与 `PromptCacheKey`），每文件控制在 250 行以内。
- **规则禁默认启用破坏性覆写**：自定义 `presets/<id>.md` 若声明 `id: code-assistant` 视为冲突忽略并记录 `preset_id_conflict` 诊断，确保内置只读预设身份稳定。

## 待澄清

- 无。
