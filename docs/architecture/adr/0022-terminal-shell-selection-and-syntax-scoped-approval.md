---
status: accepted
updated: 2026-12-10
---

# ADR-0022 受控终端 shell 可选择、移除 cmd.exe 与按 shell 语法授权契约（部分取代 0012）

## 背景

`terminal_exec` 现在写死宿主 shell：Windows 走 `cmd.exe /D /S /C "<cmd>"`（`crates/tool-terminal/src/process.rs` 的 `build_shell_command`），Unix 走 `/bin/sh -c`。工具描述不告诉模型当前 shell，模型在 Windows 上常写出 PowerShell 或 bash 语法，在 `cmd.exe` 下失败后反复重试。

审批侧的“会话内始终允许”用 `command_guard::has_unquoted_redirection_or_wildcard_for(raw, is_windows)` 与 `classify_safe_command_prefix_for(cmd, is_windows)` 判断能否授予安全前缀，宿主在 `src-tauri/src/approval.rs` 传 `cfg!(windows)`。这里的 `is_windows` 实际含义是“按 `cmd.exe` 的引号与转义语义复检”，与平台绑定而不是与真正执行命令的 shell 绑定；一旦执行 shell 可选，平台标志就会给出错误的安全结论。

`cmd.exe` 还有一个与选择无关的安全问题：它先在当前目录查找可执行文件，工作区里一个恶意的 `git.cmd` 或 `cargo.bat` 会在“始终允许 `git status`”授权下被执行。PowerShell 与 bash 默认不搜索当前目录。

人类已于 2026-12-09 拍板：Windows 可选“自动 / PowerShell 7 / Windows PowerShell 5.1 / Git Bash”，完全移除 `cmd.exe`（不作选项也不作兜底），“自动”= 有 pwsh 7 用 pwsh 7，否则 Windows PowerShell 5.1；WSL 放第二期；全局设置；切换只影响之后的命令；已选 shell 被卸载时回退“自动”并在设置页提示；已授予的“会话内始终允许”规则与授予时的 shell 绑定，切换后失效。

## 决策

### 1. shell 候选与解析

| 平台 | 偏好 id（`settings.json`） | 解析结果 `ShellKind` | 语法 `ShellSyntax` |
|---|---|---|---|
| Windows | `null`（自动） | 有 pwsh 用 `Pwsh`，否则 `WindowsPowerShell` | PowerShell |
| Windows | `pwsh` | `Pwsh` | PowerShell |
| Windows | `windowsPowerShell` | `WindowsPowerShell` | PowerShell |
| Windows | `gitBash` | `GitBash` | Posix |
| Unix | `null`（自动） | `Sh`（`/bin/sh`） | Posix |
| Unix | `bash` / `zsh` | `Bash` / `Zsh` | Posix |

- Unix 自动保持 `/bin/sh`：与现有行为一致，`CommandAnalyzer` 按 POSIX sh 设计。可选项只列 `/etc/shells` 中 sh 兼容的 bash、zsh；fish、csh、tcsh、pwsh 等非 POSIX shell 不列，因为守卫只有 POSIX 与 PowerShell 两套语法分类，列出来就要第三套。`sh` 不单列，它就是“自动”。
- 偏好 id 不属于当前平台或未探测到时，运行期回退“自动”的解析结果，不改写 `settings.json`；设置页据 `selectedUnavailable` 提示。不改写是为了重新安装后选择自动恢复，也避免读路径产生写盘副作用。
- 自动也解析不到可用 shell（Windows 缺失 `powershell.exe`）时，本轮不装配 `terminal_exec`，模型看不到该工具。

### 2. 探测规则（只做文件与注册表检查，不拉起进程）

- pwsh：依次 `%ProgramFiles%\PowerShell\7\pwsh.exe`、宿主进程 `PATH` 中的 `pwsh.exe`。不探测版本号，名为 `pwsh` 的发行版按 PowerShell 7 处理（6.x 已于 2020 年停止支持）。
- Windows PowerShell 5.1：固定 `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`。
- Git Bash：安装根目录依次取 `HKLM\SOFTWARE\GitForWindows` 的 `InstallPath`、`HKCU` 同名键、`PATH` 中 `git.exe` 反推（`<root>\cmd\git.exe`、`<root>\bin\git.exe`、`<root>\mingw64\bin\git.exe`）、`%ProgramFiles%\Git`、`%LOCALAPPDATA%\Programs\Git`；候选根目录必须同时存在 `bin\bash.exe` 与 `usr\bin\bash.exe`，且路径不在 `%SystemRoot%` 与 `WindowsApps` 之下，以排除 `System32\bash.exe`（WSL 启动器）。
- Unix bash、zsh：`/etc/shells` 中按文件顺序取第一个存在的、文件名为 `bash` / `zsh` 的绝对路径。
- 共同约束：只接受绝对路径并以绝对路径拉起；`PATH` 中的相对条目（如 `.`）一律跳过；`PATH`、`SystemRoot`、`ProgramFiles` 取宿主进程环境，不受工作区影响。探测逻辑以可注入的环境、文件存在判断与注册表读取实现，便于在任意平台单测 Windows 分支。
- 每轮开始与每次 `get_terminal_shells` 都重新探测，不缓存。

### 3. 启动契约（统一不加载用户启动文件）

| `ShellKind` | 启动方式 | 命令文本传递 |
|---|---|---|
| `Pwsh` / `WindowsPowerShell` | `<exe> -NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -OutputFormat Text -EncodedCommand <base64>` | 前导段 + 用户命令 + 收尾段，整体按 UTF-16LE 编码再 Base64 |
| `GitBash` | `<root>\bin\bash.exe --noprofile --norc -c <固定脚本>` | 用户命令放进环境变量 `ZACH_AGENT_COMMAND`，固定脚本读出后 `unset` 再 `eval` |
| `Sh` | `/bin/sh -c <command>` | 直接作为 argv |
| `Bash` | `<path> --noprofile --norc -c <command>` | 直接作为 argv |
| `Zsh` | `<path> -f -c <command>` | 直接作为 argv |

- PowerShell 用 `-EncodedCommand` 而不用 `-Command <字符串>`：避免 pwsh（.NET 参数解析）与 powershell.exe 对内嵌双引号的解析差异，命令中的中文与引号原样到达。前导段设置 `$ProgressPreference = 'SilentlyContinue'`（避免进度记录以 `#< CLIXML` 写进 stderr）并在 `try` 中把 `[Console]::OutputEncoding` 与 `$OutputEncoding` 设为无 BOM UTF-8。
- PowerShell `-Command` / `-EncodedCommand` 的进程退出码只有 0/1，原生程序的非零退出码会被折成 1。前导段在设置编码后清空 `$Error`；收尾段另起一行，先保存 `$?`、最近错误记录与 `$LASTEXITCODE`：`$?` 为真时 `exit 0`；Windows PowerShell 5.1 在原生命令使用 `2>&1` 写 stderr 时会把输出包成 `NativeCommandError`/`NativeCommandErrorMessage` 并置 `$? = $false`，此时按 `$LASTEXITCODE` 收口（为 0 则 `exit 0`，非 0 则原样透传）；末尾存在非原生错误记录（如原生失败后紧接失败的 cmdlet）时 `exit 1`，避免沿用前一条原生命令遗留的 `$LASTEXITCODE`；其余失败场景有非零原生退出码则原样透传，否则 `exit 1`。用户命令末尾的注释不会吞掉收尾段，用户命令中的 `exit N` 照常生效。
- Git Bash 不把用户命令放进命令行：MSYS2 运行时按自己的规则（非 MSVCRT）切分 Windows 命令行并对未加引号参数做通配展开，固定脚本只需一次性验证，用户命令经环境变量原样传递。子进程 `PATH` 前置 `<root>\usr\bin` 与 `<root>\mingw64\bin`，保证 `ls`、`grep`、`git` 可用。
- 启动参数带 `-ExecutionPolicy RemoteSigned`（人类已确认，2026-12-09）：只作用于本进程，不覆盖组策略；本地 `.ps1` 可运行，下载来的未签名脚本仍被拦。Windows 客户端上 5.1 的默认策略是 Restricted，不传时 `.\build.ps1` 一类命令会直接失败。完整参数序列为 `-NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -OutputFormat Text -EncodedCommand <base64>`。
- 命令长度上限统一为 8,192 个 UTF-16 码元（编码后命令行低于 Windows `CreateProcess` 的 32,767 上限；原 `cmd.exe` 上限为 8,191），超限返回 `is_error` 与中文原因，不拉起进程。
- 进程树清理：Unix 保持 `process_group(0)` + `killpg`；Windows 在 `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP` 与 `taskkill /PID <pid> /T /F` 之外，为子进程挂载带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object（T-068 实测：Git Bash / MSYS2 执行外部命令时 `fork+exec` 会使中间子进程先行退出，导致 `sleep` 等进程 Win32 父 PID 断链而逃逸 `taskkill /T /F`）；终止时先 `taskkill /T /F` 清理存活父子链，再关闭 Job 句柄清扫断链子进程，对 PowerShell 与 Git Bash 均生效。
- Windows PowerShell 5.1 在“`-EncodedCommand` 启动 + 非交互 + stderr 被重定向”时无视 `-OutputFormat Text`，把错误记录以 `#< CLIXML` 开头的 XML 写进 stderr（T-067 实测；pwsh 7 尊重显式 `-OutputFormat`）。终端工具对 PowerShell 的 stderr 流式套一层 CLIXML 过滤：普通内容原样透传，行首 `#< CLIXML` 之后的文档只输出 `<S>` 文本节点并还原 `_xHHHH_` 与 XML 实体，进度等其余对象丢弃；过滤发生在捕获与增量推送之前，最终结果与执行期增量都是纯文本。
- 输出解码不变：仍按 UTF-8 有损解码。PowerShell 前导段与 MSYS 默认 UTF-8 覆盖大多数输出；直接按 ANSI 代码页（中文系统 936）写字节的原生程序仍可能出现替换字符，本批不做代码页转码。

### 4. 守卫按 shell 语法分类，删除 cmd.exe 语义

- `command-guard` 新增 `ShellSyntax { Posix, PowerShell }`。`has_unquoted_redirection_or_wildcard_for` 与 `classify_safe_command_prefix_for` 的 `is_windows: bool` 参数改为 `ShellSyntax`；删除 `cmd.exe` 分支（`^`、`%`、单引号非定界等规则）及隐含平台的 `has_unquoted_redirection_or_wildcard` / `classify_safe_command_prefix` 包装函数。POSIX 分支保持现有规则。
- PowerShell 分支采用保守白名单：整条原始命令只有在下列条件全部成立时才可能授予安全前缀，否则只能按整条命令精确字面授权。
  - 引号外只允许 ASCII 字母数字、空格、制表符与 `- _ . / : = + ~`；`\` 只允许出现在字母数字、`_`、`.`、`-` 之前（Windows 相对路径）。其余字符一律判不安全，包括 `` ` `` `$` `@` `#` `%` `!` `^` `,` `;` `|` `&` `<` `>` `(` `)` `{` `}` `[` `]` `*` `?`、换行与任何非 ASCII 字符（PowerShell 把 `–` `—` `―` 当作 `-`，把 `‘ ’ ‚ ‛ “ ” „` 当作引号）。
  - 以 `-` 开头的记号（含 `--`，以及以引号开头且引号内容以 `-` 开头的记号）不得含 `.`，引号内的 `.` 同样计入；以 `-` 开头的裸记号末尾或紧接引号处不得出现 `:`（防止 PowerShell 把带冒号的参数记号与下一参数合并，如 `-n: 5` 拼成 `-n:5`）；单横线开头的记号不得含引号，防止参数名与值在引号处被拆开。
  - 单引号内只允许除 `'` `"` `\` 以外的可打印 ASCII；双引号内只允许除 `"` `` ` `` `$` `\` 以外的可打印 ASCII；引号未闭合判不安全。
  - 空引号对（`''`、`""`）判不安全：PS 5.1 向原生程序传参时丢弃空参数，POSIX 词法器却保留一个空 token。
  - 闭合引号后必须紧跟空白或命令结尾：PowerShell 把 `'a''b'`、`"a""b"` 当作转义引号，以引号开头的参数在闭合处断开（`'x'--output=.env` 是两个参数），POSIX 词法器却把它们拼成一个 token。
  - 允许集合要同时防三层分歧：第一层是 PowerShell 自身与 POSIX 词法器的分歧；第二层是 PowerShell 把 `-` 开头的参数记号在第一个 `.` 处切开（人类 2026-12-09 实测：Windows PowerShell 5.1 与 pwsh 7.7.0 执行 `cmd /c echo -r.\evil.js --output.env --manifest-path../x -X:y`，都输出 `-r .\evil.js --output.env --manifest-path../x -X:y`，即单横线带点被拆，双横线带点与 `-X:y` 未被拆）。拆分后 `bun test -r.\evil.js` 在 POSIX 词法下是一个不等于 `-r` 的记号，原生程序收到的却是 `-r` 与 `.\evil.js`。双横线在实测版本中未被拆，但规则一并禁止，不依赖具体版本行为。第三层是 PowerShell 向原生程序传参时重新加引号。PS 5.1 与 pwsh 7.0～7.2 用 legacy 方式拼命令行，对含空白的参数整体包一层双引号，但不转义内部的 `"` 与结尾的 `\`；pwsh 7.3+ 目标为 `.cmd`/`.bat` 时同样走 legacy。原生程序再按 MSVCRT（或 `cmd.exe`）规则切分，单引号里藏的 `"` 或结尾 `\` 会把 `--output=.env` 拆成独立参数。因此单、双引号内都不允许 `"` 与 `\`。
  - 白名单式判定（只列允许的字符）比黑名单更不容易遗漏 PowerShell 的元字符；代价是含中文参数或 `$env:` 的命令只能精确授权。
- 同一 PowerShell 判定同时约束持久化策略中带 `commandPattern` 的 `Allow` 规则：`PolicyConfig` 新增 `command_syntax`，语法为 PowerShell 且整条原始命令不满足上述条件时，`Allow` 命令规则视为未命中，回落 `Ask`；`Deny` / `Ask` 规则照常匹配。否则 `git status*` 这类放行规则会被 `git status "x\" ; Remove-Item -Recurse src ; #"` 绕过（POSIX 词法器把它看成一条命令，PowerShell 执行三条）。
- `CommandAnalyzer` 仍是 POSIX 词法；高危基线与语法无关，补齐 PowerShell 常见写法：`Remove-Item` 及别名（`rm`、`ri`、`del`、`erase`、`rd`、`rmdir`）的 `-Recurse` 前缀缩写与 `-Recurse:$true`、以 `–` `—` `―` 开头的参数、`$env:SystemDrive` / `$env:SystemRoot` / `$env:windir` / `$env:HOMEDRIVE` / `${env:USERPROFILE}` 目标；`Format-Volume`、`Clear-Disk`、`Initialize-Disk`、`Remove-Partition`；`Start-Process`（含 `saps`、`start`）带 `-Verb RunAs`；`[scriptblock]::Create` 与下载器同现。`cmd.exe` 作为可被调用的程序仍然存在，`del /s`、`rd /s` 与 `cmd /c` 内联脚本解包保留。

### 5. “会话内始终允许”绑定 `ShellKind`，每轮固定一次 shell 快照

- 生效时机（人类已确认，2026-12-09）：宿主在每轮开始（与现有 `settings`/`policy` 快照同一时机）解析一次 shell，同一份 `ResolvedShell { kind, path }` 注入 `TerminalConfig`、`PolicyConfig.command_syntax`、`SessionApprovalHook` 与 `RunApprovalContext`。审批与执行因此用同一个 shell；运行中切换设置只影响下一轮，这就是“只影响之后执行的命令”的落点。`TerminalConfig::new` 必须显式接收 `ResolvedShell`，`tool-terminal` 不提供默认的自动解析，解析来源只有每轮快照这一处；“无可用 shell”由 `src-tauri` 装配时用 `Option` 表达。
- 主动切换：`set_terminal_shell` 写盘成功且切换前后 `effective` 的 `ShellKind` 不同时，调用 `SessionApprovalStore::clear_all()` 清空全部会话的“会话内始终允许”规则，做法与保存安全策略时一致。之后即使切回原 shell，旧规则也不再生效，需要重新授权。
- 被动切换：`SessionApprovalStore` 的命令规则键加入 `ShellKind`，即 `(tool_name, ShellKind, SafeCommandPrefix)` 与 `(tool_name, ShellKind, raw)`，匹配时要求当前轮 `ShellKind` 与授予时相同。这一绑定处理没有经过 `set_terminal_shell` 的变化：安装 pwsh 后自动从 5.1 变为 pwsh，或已选 shell 被卸载后回退自动。被动切换时规则只是不命中、不被删除，探测结果恢复原 kind 后会重新命中。绑定 `ShellKind` 而不只绑定 `ShellSyntax`：pwsh 7 与 5.1 对 `&&` 的解析不同，bash 与 zsh 对未加引号变量的分词不同，精确字面授权在不同实现下语义可能不同。

### 6. 工具描述注入当前 shell

本仓库宿主不下发系统提示，shell 信息只写进 `terminal_exec` 的 `description` 与 `command` 参数说明：包含显示名（如“PowerShell 7”“Windows PowerShell 5.1”“Git Bash”）与一句语法提示（PowerShell 用 `;` 分隔、`$env:NAME`；5.1 明确不支持 `&&`/`||`；Git Bash 路径用正斜杠）。切换 shell 会改变工具定义，Anthropic 提示缓存前缀在切换后的第一轮失效一次。

### 7. 持久化与 IPC（演进 ADR-0021 第 1 节）

- `settings.json` 的 `AppSettingsConfig` 新增 `terminalShell?: "pwsh" | "windowsPowerShell" | "gitBash" | "bash" | "zsh" | null`（`null` 或缺省为自动）。加载期未知字符串归 `null`，不导致整个文件回退默认；首发前不做旧格式兼容。
- 新增 2 项命令，`src-tauri/tests/config_contract.rs` 的 `EXPECTED_COMMANDS` 追加 `get_terminal_shells`、`set_terminal_shell` 两项，沿用 `settings_write_lock` 与原子写：
  - `get_terminal_shells() -> TerminalShellsDto`
  - `set_terminal_shell({ shell: TerminalShellPreference | null }) -> TerminalShellsDto`：`shell` 不属于当前平台或当前未探测到时返回 `INVALID_INPUT` 且不写盘；`null` 总是允许；写盘成功且 `effective` 的 kind 改变时清空会话规则（第 5 节）。
- `TerminalShellPreference = "pwsh" | "windowsPowerShell" | "gitBash" | "bash" | "zsh"`；`TerminalShellKind` 为前者加 `"sh"`。`TerminalShellsDto { selected: TerminalShellPreference | null, effective: TerminalShellOptionDto | null, selectedUnavailable: boolean, options: TerminalShellOptionDto[] }`，`TerminalShellOptionDto { id: TerminalShellKind, label, syntax: "powerShell" | "posix", available, path: string | null }`。`options` 为本平台全部可选候选（含不可用项，不含自动）；`effective` 是下一轮将使用的 shell（Unix 自动时 `id` 为 `"sh"`），为 `null` 表示无可用 shell。“自动”条目由前端结合 `effective.label` 展示，`options` 里没有它。

### 8. 不做

- WSL（第二期：`/mnt/d` 路径映射、`WSLENV` 敏感键过滤、跨 VM 进程树清理与沙箱边界需单独设计）。
- 按会话或按工作区的 shell 设置。
- PowerShell 专用词法器：本批守卫只做保守判定与基线补齐，见“后果”；待立项。
- 原生程序 ANSI 代码页输出的转码。

## 备选方案与放弃原因

- **保留 `cmd.exe` 作为选项或兜底**：当前目录可执行文件劫持无法在不改执行语义的前提下关闭；保留就要继续维护第三套引号语义。人类已决定移除。
- **PowerShell 用 `-Command <字符串>` 传参**：pwsh 与 powershell.exe 解析内嵌双引号的方式不同，需要两套转义并逐版本验证；`-EncodedCommand` 两者行为一致。
- **为 PowerShell 写完整词法器并按真实语义拆分语句**：可以让含 `;`、`$env:` 的命令也拿到安全前缀，但工作量与审查成本接近 `command-guard` 现有 POSIX 词法器（约 770 行）；本批先用白名单把授权面收窄，词法器作为后续独立任务。
- **审批规则绑定 `ShellSyntax`**：pwsh 7 与 5.1、bash 与 zsh 同语法不同语义，绑定 `ShellKind` 代价相同且更严。
- **切换设置立即作用于运行中的轮次**：审批与执行可能落在不同 shell 上，审批结论失效；改为每轮快照。

## 后果（好的和坏的）

- 好：模型知道当前 shell，Windows 上不再用 cmd 语法试错；去掉当前目录劫持面；审批安全结论与真实执行 shell 一致；`Allow` 命令规则在 PowerShell 下不再被引号分歧绕过。
- 坏：PowerShell 每条命令多 0.2～0.6 秒启动时间；PowerShell 下含 `$`、`;`、中文参数的命令拿不到安全前缀，只能精确授权；主动切换 shell 会清空所有会话的“会话内始终允许”规则。
- 残余风险（人类已确认本阶段保持现状，2026-12-09）：`CommandAnalyzer` 仍按 POSIX 拆分。PowerShell 特有的写法（`\;`、`"…\"`、智能引号、名字里的反引号转义如 ``Re`move-Item``、`@(...)` / `(...)` 参数子表达式、`ForEach-Object { }` 脚本块）会让 POSIX 拆分结果与实际执行的语句不一致，影响有三处：
  - 默认配置下 `terminal_exec` 本身就是不带 `commandPattern` 的工具级 `Allow`（`src-tauri/src/dto/policy.rs:36` 的 `BuiltinToolDefaultsDto` 默认值，由 `src-tauri/src/approval.rs:93-106` 生成 `default-allow-terminal_exec` 规则），命令不经人工审批直接执行。
  - 因此 PowerShell 下按 POSIX 拆分的高危基线是唯一防线，上述写法可以让它漏判。
  - 用户自定义的 `Deny` / `Ask` `commandPattern` 规则同样按 POSIX 拆分后的简单命令匹配，也能被 PowerShell 分隔写法绕过，如 `git status \; git push --force` 绕过 `Deny git push*`，``Re`move-Item -Recurse src`` 绕过 `Ask Remove-Item*`。
  - 本 ADR 的保守判定只保证会话规则与 `Allow` 命令规则不会放宽上述情形。完整的 PowerShell 词法器作为后续演进项原记于 [执行计划](../../exec-plans/completed/terminal-shell-selection.md)，已转记至 [tech-debt.md](../../exec-plans/tech-debt.md) `D-006`。

## 如何机械地守住这个决策

- `crates/command-guard`：PowerShell 绕过用例矩阵（见 T-067 A1）与 POSIX 既有矩阵并列，删掉任一判定条件都会有用例失败；另有一条性质测试锁定“参数记号拆分”与“传参重新加引号”两层：对每个判为安全的输入，先把 `-` 开头的记号在第一个 `.` 处切开，再按 PS 5.1 legacy 规则拼出命令行，再按 MSVCRT 规则切分，结果须与 POSIX 词法的 token 序列逐项相等；`is_windows` 形参与平台包装函数删除后，`cfg!(windows)` 不再出现在授权路径（`src-tauri/src/approval.rs`），由 `git grep -n "cfg!(windows)" -- src-tauri/src/approval.rs` 无输出核对。
- `crates/approval-policy`：PowerShell 语法下 `Allow` 命令规则对绕过串回落 `Ask` 的单测。
- `src-tauri`：被动切换后会话规则不命中、主动切换后规则被清空且切回也不命中的单测；`tests/config_contract.rs` 的 `EXPECTED_COMMANDS` 包含两项新命令。
- `crates/tool-terminal`：各 `ShellKind` 的启动参数（含 `-ExecutionPolicy RemoteSigned`）与收尾段由纯函数单测锁定；Windows CI 上对 pwsh 与 5.1 各跑一次退出码、中文输出与进程树清理集成用例。
