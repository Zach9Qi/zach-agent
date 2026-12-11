---
status: doing
updated: 2026-12-11
task: T-095
---

# T-095 下一代内置工具集契约、审批与上下文对齐及协议同步

## 目标
将内置工具集收口为 7 项面向模型的极简英文契约（`read`、`write`、`edit`、`grep`、`find`、`exec`、`terminals`），对齐 32 KiB / 10k tokens 双端截断预算、原子多段编辑与会话受控临时日志溢写，并完成 `approval-policy`、`context-manager`、`agent-runtime`、IPC 契约与前端协议最小同步。

## 范围
- 做：
  - `crates/agent-core/`：抽取共享确定性文本 Token 估算 `estimate_text_tokens`；为 `PathArgSpec` 增加 `default_value: Option<String>`（`optional_with_default`）以支持省略 `path` 时按默认路径参与工作区边界与 `denied_path_patterns` 校验。
  - `crates/approval-policy/`：在 `inspect_path_arguments` 支持 `PathArgSpec::default_value`，使 `grep`/`find` 省略 `path` 时仍默认按 `"."` 落入 `InsideWorkspace` 并校验禁用路径规则。
  - `crates/terminal-pty/`：提供 `ShellKind::english_syntax_hint()` 与 `VirtualScreen::read_sanitized_dual_full_plain`，将完整脱敏纯文本交由 `tool-terminal` 统一单级截断，消除与 `screen.rs` 的头尾截断冲突。
  - `crates/context-manager/`：`estimate.rs` 复用 `agent_core::estimate_text_tokens`；`file_inventory.rs` 适配 `read`/`find`/`grep` 与 `write`/`edit`；`micro_prune.rs` 对当前步末尾 `ToolResult` 在不超过 `32 KiB / 12k tokens` 时保留原文直通模型，避免小窗下二次裁剪为 4 KiB。
  - `crates/tool-fs/`（5 工具）：
    - `read`：默认 `2000` 行 + `32 KiB / 10k tokens` 封顶，单行超 `2000` 字符截断；支持 PNG/JPEG/WebP/GIF（`<= 5 MiB`）返回 `ToolResultContent::Image(Base64)` + 1 行文本元信息；支持 `read_only_roots` 只读访问会话执行日志目录。
    - `write`：创建/覆写 UTF-8 文件（`<= 2 MiB`），拦截 `read_only_roots` 写入，写前采集快照；覆写 `<= 256 KiB` UTF-8 文件时写入结构化 JSON diff 至 `display_text`，模型侧返回极简统计确认。
    - `edit`：单文件原子多段 `edits: [{ old, new, all? }]`，内置 BOM 保留、`CRLF/LF` 归一与行尾空白容错匹配，保留写前快照；返回带真实行号的紧凑 diff 给模型 + 完整 JSON diff 进 `display_text`，失败返回行号或近似区间自愈提示。
    - `grep`（新增）：基于 `ignore` + `regex` + `globset` 的原生跨平台搜索，遵守 `.gitignore` 与 `denied_path_patterns`、拒绝软链/目录联接与二进制文件；支持 `files`（默认）/ `content`（单行 400 字符截断）/ `count` 模式、`glob`/`context`/`ignore_case`/`literal`/`limit`。
    - `find`（替代 `file_list`）：合并目录树（省略 `pattern` 输出 2 空格缩进树）与 Glob 查找（传入 `pattern` 按 `mtime` 降序返回工作区相对路径），遵守 `.gitignore` 与禁用路径规则。
  - `crates/tool-terminal/`（2 工具）：
    - `exec`：一次性真 PTY 执行；统一单级 `32 KiB / 10k tokens` 截断（保留头 `2 KiB` + 尾剩余空间）并将超限全量脱敏纯文本溢写至会话隔离只读日志路径供 `read` 分页读取；紧凑状态头 `exit {code}` / `timeout {ms}ms`。
    - `terminals`：合并列表与读取——省略 `id` 返回紧凑单行终端清单，传入 `id` 返回单行元信息头与最近 `lines` 行输出。
  - `crates/agent-runtime/` 与 `src-tauri/` 及前端最小同步：更新 `BuiltinToolDefaultsDto` / `CONTROLLED_BUILTIN_TOOLS` / 审批装配 / 会话日志目录生命周期与清理 / `G-11` 守卫（`src-tauri/tests/workspace_layering/`）、双端黄金契约、`src/shared/builtin-tools.ts`、设置页权限项与时间轴/审批卡最小协议适配。
- 不做：
  - 不引入独立破坏性文件删除/重命名工具或自由文本 `apply_patch`。
  - 不在本 PR 内实施 `lowlight` 语法高亮、CSS `--syntax-*` 变量、`<ResponsiveDiffView />`、移除 `BuiltinDetail` 等纯前端展示改造（留待后续纯 UI PR）。

## 行为规格
1. **7 项工具全英文极简 Schema 与严格校验**：
   - 给定全部 7 个内置工具的 `ToolDefinition`，所有顶层与嵌套对象均设置 `"additionalProperties": false`，描述与参数均为英文且拒绝未知入参。
2. **`read` 双维度上限、单行截断与多模态图片**：
   - 给定超过 2000 字符的单行或超过 `32 KiB / 10k tokens` 的文本文件，当调用 `read` 时，单行截断为 2000 字符并标注 `...[+{N} chars]`，整体输出不超过 `32 KiB` 与 `10k est_tokens` 并附带精确分页 `offset` 提示；空文件返回 `[empty file]`；读取 `<= 5 MiB` PNG/JPEG/WebP/GIF 返回 `ToolResultContent::Image(Base64)` + 单行元信息。
3. **`write` / `edit` 原子性、容错匹配、写前快照与双轨 diff**：
   - 给定含 UTF-8 BOM 与 `CRLF` 行尾或行尾多空格的文件，当调用 `edit` 执行多段 `edits[]` 时，任意一段未命中或非 `all` 多处命中必须整体中止且零磁盘写入（并给出近似区间或命中行号提示）；全部命中后写盘保留原 BOM 与 `CRLF`，向 `FileSnapshotRecorder` 写入原始字节快照，模型侧返回紧凑 diff，UI `display_text` 写入脱敏安全 JSON diff。
   - 给定 `write` 覆写已有 `<= 256 KiB` UTF-8 文件，写入前记录快照并在 `display_text` 写入 JSON diff；`write`/`edit` 拒绝写入 `read_only_roots`。
4. **`grep` / `find` 安全遍历与策略默认值**：
   - 给定含 `.gitignore`、`denied_path_patterns` 敏感文件与目录软链/Windows 目录联接的工作区，当省略 `path` 调用 `grep` 或 `find` 时，审批策略默认按 `"."` 判定为 `InsideWorkspace` 并核对禁用模式；执行期绝不遍历或跟随软链/联接、`.git/` 与敏感路径。
5. **`exec` 单级截断与受控日志溢写、`terminals` 紧凑输出与上下文保护**：
   - 给定 `exec` 输出超过 `32 KiB` 或 `10k est_tokens`，全量脱敏纯文本写入会话独立只读日志目录并返回可由 `read` 分页读取的路径，模型输出保留头 `2 KiB` 与报错尾部且总长严格 `<= 32 KiB` 与 `<= 10k est_tokens`；会话删除时清理对应日志目录。
   - 给定当前步末尾工具结果不超过 `32 KiB / 12k tokens`，`micro_prune` 在当步不对其执行 4 KiB 裁剪；旧步与超大块仍按软保护裁剪。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`approval-policy`、`terminal-pty`、`context-manager` 共享 Token 估算、默认路径策略与上下文保护单测全绿 | `cargo test -p agent-core; cargo test -p approval-policy; cargo test -p terminal-pty; cargo test -p context-manager` |
| A2 | `tool-fs` 5 工具（`read`/`write`/`edit`/`grep`/`find`）单测与沙箱/快照集成测试全绿 | `cargo test -p tool-fs` |
| A3 | `tool-terminal` 2 工具（`exec` 单级截断+溢写日志/`terminals`）与 PTY 集成测试全绿 | `cargo test -p tool-terminal` |
| A4 | `agent-runtime` 与 `src-tauri`（含 `G-11` 7 工具守卫、双端黄金契约、会话日志清理与回退）测试全绿 | `cargo test -p agent-runtime --test integration; cargo test -p zach-agent --test integration` |
| A5 | 前端类型检查、lint、单测与全仓门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- **共享 Token 估算单源化**：`estimate_text_tokens` 下沉至 `crates/agent-core/src/context_budget.rs`，由 `tool-fs`、`tool-terminal` 与 `context-manager` 共用，避免预算口径漂移。
- **会话隔离只读溢写目录**：`agent-runtime` 为绑定工作区的会话在系统临时目录下创建隔离的 `exec-logs/<session_id>` 目录，注入 `FsSandboxConfig.read_only_roots`、`TerminalConfig.spill_log_dir` 与 `PolicyConfig.extra_allowed_roots`；模型可免额外弹窗用 `read` 分页查阅，同时 `write`/`edit` 严禁写入该目录，且在 `delete_session` 时清理。
- **结构化 JSON diff 安全脱敏兼容**：`display_text` 的 `{ "hunks": [...] }` 经单行 `serde_json::to_string` 序列化（不含 `\x1b`），过 `security_redact::redact_display_text` 时自动进入深层 JSON AST 脱敏路径，确保即使文件内容含凭据也不会破坏 JSON 结构。
- **发布前直接替换**：遵循工作区约定不做旧工具名兼容层，同步更新前后端协议、`G-11` 守卫、黄金夹具与测试。

## 待澄清
无。
