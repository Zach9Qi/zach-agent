---
status: done
updated: 2026-12-03
task: T-027
---

# T-027 文件沙箱工具

## 目标
新增独立官方工具 crate `crates/tool-fs/`，提供受工作区沙箱与审批策略约束的 `file_read`、`file_write`、`file_edit`、`file_list` 四个内置工具，支持有界分块流式读取、精确局部编辑、禁跟软链的目录列举、二进制拦截与输出截断。

## 范围
- **做**：
  - 新建 `crates/tool-fs/`（`package = "tool-fs"`，`Cargo.toml` 必须显式配置 `[lints]\nworkspace = true` 且 `src/lib.rs` 顶行声明 `#![forbid(unsafe_code)]`；仅依赖 `agent-core`、`approval-policy`、`serde`、`serde_json`、`tokio`，不改 `agent-core`、`approval-policy`、`src-tauri/` 与根 `Cargo.toml`）。
  - 严格按 [ADR-0012](../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 1 节实现 4 个 `agent_core::Tool` 实现及统一构造入口（如 `builtin_fs_tools(config: FsSandboxConfig) -> Result<Vec<Arc<dyn Tool>>, PolicyError>` 与配套 `PathToolSpec` 清单导出）：
    - `file_read`：必填 `path`，可选 `offset`（默认 `1`）、`limit`（默认 `200`，上限 `1000`）；检测并拒绝目录与二进制/非 UTF-8 文件；采用固定有界字节块（如 `8 KiB` 缓冲）流式按字节扫描换行、`\0` 与 UTF-8 边界，**严禁使用无界 `BufRead::read_line`**；含行号前缀与 `[已截断...]` 提示在内的**最终返回总文本严格 ≤ `65536` 字节（`64 KiB`）**（按 UTF-8 字符边界安全截断）。
    - `file_write`：必填 `path`、`content`（上限 `2 MiB`）；校验通过后按需创建缺失父目录并写入 UTF-8 文件。
    - `file_edit`：必填 `path`、`old_string`（非空）、`new_string`，可选 `replace_all`（默认 `false`）；目标文件上限 `2 MiB`；未命中或多处命中且未设 `replace_all` 时返回可恢复业务错误 `ToolOutput { is_error: true }`。
    - `file_list`：必填 `path`（工作区根目录传 `"."`），可选 `max_depth`（默认 `2`，上限 `5`）、`limit`（默认 `200`，上限 `500`）；使用 `symlink_metadata` / `DirEntry::file_type()` 仅对真实目录（`!is_symlink() && is_dir()`）递归，**严禁跟随目录符号链接与 Windows Directory Junction**；遍历期跳过命中 `denied_path_patterns` 的文件或目录，不暴露 `.env` / `secrets/**` 目录结构；按字典序稳定输出并在超限时附截断提示。
  - **执行期纵深防御**：每次 `Tool::execute` 内部调用 `approval_policy::WorkspacePathValidator` 与 `denied_path_patterns` 复核路径，遵循 `OutsidePolicy`（`Deny` 默认独立拒绝；`AllowViaApprovalGate` 仅放行通过 `OutsideWorkspace` 解析的安全规范化路径），并在打开/写入前二次核对 `symlink_metadata`/`canonicalize`；响应 `CancelToken`（支持大目录遍历与大文件扫描中途取消）。
  - 在 `crates/tool-fs/tests/` 中编写单测与集成测试（含与 `AgentRuntime` + `ApprovalPolicyEngine` + `ApprovalBroker` 挂载的真实闭环测试）。
- **不做**：
  - 不修改 `crates/agent-core/`、`crates/approval-policy/`、根 `Cargo.toml`、`src-tauri/` 或前端 `src/`（支持与 `T-022` 在独立 worktree 并行实施）。
  - 不实现网页读取或全文向量检索（分别属 M2/M3）。

## 行为规格
- 给定合法工作区内文本文件，当调用 `file_read`（含 `offset`/`limit`）、超 `64 KiB` 多行文件或**单行超 `64 KiB` 且无任何换行符的文件**，那么流式有界分块读不触发无界行缓冲内存膨胀，且含行号前缀与截断提示的最终返回总文本严格 ≤ `65536` 字节；给定含 `\0`/非法 UTF-8 二进制文件或目录路径，那么返回 `ToolOutput { is_error: true }` 且不发生 panic。
- 给定 `file_write` 写入工作区内尚不存在的子目录新文件，当路径校验通过时自动创建父目录并写入；给定超过 `2 MiB` 的 `content` 或 `file_edit` 中 `old_string` 缺失/重复命中（`replace_all: false`），那么不修改磁盘文件并返回 `ToolOutput { is_error: true }`。
- 给定工作区内存在指向区外的目录软链接/Junction、循环软链接（`loop -> ..`）及命中 `denied_path_patterns` 的条目（如 `.env`、`secrets/key.pem`），当调用 `file_list` 遍历时，那么不跟随目录软链/Junction、不死循环、不泄露禁用条目；超 `limit` 时按字典序截断；触发 `CancelToken` 时返回 `Err(CoreError::Cancelled)`。
- 给定相对路径 `..` 穿越、工作区内指向区外的软链接/Junction、经由越界软链接创建不存在目标文件、悬空软链接、Windows 驱动器相对/UNC/设备路径以及命中 `denied_path_patterns` 的路径：
  - 在默认 `OutsidePolicy::Deny` 下直接调用任意工具 `execute` 一律拒绝（`is_error: true`）且不读写磁盘；
  - 在 `OutsidePolicy::AllowViaApprovalGate` + `ApprovalPolicyEngine` + `ApprovalBroker` 集成下，硬拒绝项（空串、`\0`、驱动器相对、UNC、设备路径、`.env` 等禁用模式、悬空软链接）仍无条件拦截，合法工作区外路径在 `ApprovalBroker::resolve(..., Approve)` 后成功读写、在 `Deny` 后跳过执行且文件不被修改。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `file_read`、`file_write`、`file_edit`、`file_list` 边界参数、≤ 65536 字节含行号/提示总上限、二进制拒绝、禁用条目过滤与独立纵深防御单测通过，且 `crates/tool-fs/Cargo.toml` 含 `[lints]` `workspace = true` | `cargo test -p tool-fs --lib` |
| A2 | 单行超 64 KiB 无换行文件截断总字节断言、`file_list` 禁跟指向区外目录软链/循环软链与跳过禁用目录、不存在深层祖先防御，以及挂载 `AgentRuntime` + `ApprovalPolicyEngine` + `ApprovalBroker` 的批/拒/取消集成测试通过 | `cargo test -p tool-fs --tests` |
| A3 | 全工作区编译、格式、静态检查（含显式 `[lints] workspace = true` 校验）与机械守卫通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 工具名称、入参键名（`path` 与 `approval_policy::DEFAULT_PATH_ARG_KEYS` 及前端 `trace-steps.ts` 对齐）与纵深防御契约见 [ADR-0012](../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 1 节。
- 预计 diff 控制在新增 `crates/tool-fs/` 内（约 550–750 行含完整测试夹具）；因涉及文件安全沙箱（`risk: high`），实现 PR 门禁全绿后须调用 `reviewer` 审查。
- Windows 下符号链接集成测试需兼容非管理员未开开发者模式场景，复用 `T-020` 验证过的 `mklink /J` 目录联接回退策略（禁止 `#[ignore]`）；A1 单测显式解析本 crate `Cargo.toml` 断言 `[lints].workspace == true` 且 `src/lib.rs` 含 `#![forbid(unsafe_code)]`。

## 待澄清
无。
