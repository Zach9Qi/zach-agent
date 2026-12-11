//! 5 种主流 shell（`pwsh`/`Windows PowerShell 5.1`/`Git Bash`/`bash`/`zsh`）与 `/bin/sh` 的两类启动计划：
//! 1. 人类交互终端启动计划（加载用户配置并追加 OSC 633 钩子）；
//! 2. Agent 一次性命令 PTY 启动计划（零磁盘临时文件、直取 OS 退出码、保留真 PTY 色彩与编码）。

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use crate::osc633::generate_nonce;
use crate::shell::{ResolvedShell, ShellKind};

/// Git Bash 一次性命令用于传递原始命令行的环境变量名（固定脚本读出后立即 `unset` 再 `eval`）。
pub const GIT_BASH_COMMAND_ENV: &str = "ZACH_AGENT_COMMAND";

/// Git Bash 一次性命令固定启动脚本：避免用户命令经过 MSYS2 Windows 命令行切分与通配展开。
const GIT_BASH_EPHEMERAL_SCRIPT: &str =
    r#"__zach_cmd=$ZACH_AGENT_COMMAND; unset ZACH_AGENT_COMMAND; eval -- "$__zach_cmd""#;

/// PowerShell 一次性命令前导段：关闭 CLIXML 进度记录，统一设置无 BOM UTF-8 输出编码并清空 `$Error`。
const POWERSHELL_EPHEMERAL_PRELUDE: &str = "$ProgressPreference = 'SilentlyContinue'\n\
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n\
try { [Console]::OutputEncoding = $OutputEncoding; [Console]::InputEncoding = $OutputEncoding } catch {}\n\
$Error.Clear()";

/// PowerShell 一次性命令收尾段：准确保留原生命令与 PowerShell cmdlet 的非零退出码。
const POWERSHELL_EPHEMERAL_EPILOGUE: &str = "$zachAgentOk = $?\n\
$zachAgentErr = if ($Error.Count -gt 0) { $Error[0] } else { $null }\n\
$zachAgentCode = Get-Variable -Name LASTEXITCODE -ValueOnly -ErrorAction Ignore\n\
if ($zachAgentOk) { exit 0 }\n\
if ($zachAgentErr -is [System.Management.Automation.ErrorRecord] -and $zachAgentErr.FullyQualifiedErrorId -in 'NativeCommandError','NativeCommandErrorMessage','NativeCommandExitException') { if ($zachAgentCode -is [int]) { exit $zachAgentCode }; exit 1 }\n\
if ($zachAgentErr -ne $null) { exit 1 }\n\
if ($zachAgentCode -is [int] -and $zachAgentCode -ne 0) { exit $zachAgentCode }\n\
exit 1";

/// 临时 shell 初始化脚本目录的 RAII 清理守卫（仅用于人类交互 bash/zsh rc 包装）。
#[derive(Debug)]
pub struct TempInitDir {
    path: PathBuf,
}

impl TempInitDir {
    fn create(prefix: &str) -> io::Result<Self> {
        let suffix = generate_nonce().map_err(|err| io::Error::other(err.to_string()))?;
        let dir = std::env::temp_dir().join(format!("zach-pty-{prefix}-{suffix}"));
        std::fs::create_dir_all(&dir)?;
        Ok(Self { path: dir })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempInitDir {
    fn drop(&mut self) {
        agent_core::ignore_cleanup_err(std::fs::remove_dir_all(&self.path));
    }
}

/// 单次人类交互 PTY 启动的命令行参数、附加环境变量与临时目录守卫。
#[derive(Debug)]
pub struct ShellLaunchPlan {
    pub args: Vec<String>,
    pub extra_env: Vec<(OsString, OsString)>,
    pub temp_dir: Option<TempInitDir>,
    pub osc633_supported: bool,
}

/// 单次 Agent 一次性命令 PTY 启动计划（零磁盘临时文件）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralLaunchPlan {
    pub args: Vec<String>,
    pub extra_env: Vec<(OsString, OsString)>,
}

/// 构造人类交互终端的 PTY 启动计划（保留用户配置并注入 OSC 633 钩子）。
pub fn build_launch_plan(shell: &ResolvedShell) -> io::Result<ShellLaunchPlan> {
    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => Ok(build_powershell_user_plan()),
        ShellKind::GitBash => build_bash_user_plan(true),
        ShellKind::Bash => build_bash_user_plan(false),
        ShellKind::Zsh => build_zsh_user_plan(),
        ShellKind::Sh => Ok(ShellLaunchPlan {
            args: vec!["-i".to_owned()],
            extra_env: Vec::new(),
            temp_dir: None,
            osc633_supported: false,
        }),
    }
}

/// 构造 Agent 一次性命令真 PTY 启动计划（不加载用户 profile/rc，不写临时文件）。
#[must_use]
pub fn build_ephemeral_launch_plan(kind: ShellKind, command: &str) -> EphemeralLaunchPlan {
    match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            let script = format!(
                "{POWERSHELL_EPHEMERAL_PRELUDE}\n{command}\n{POWERSHELL_EPHEMERAL_EPILOGUE}"
            );
            EphemeralLaunchPlan {
                args: vec![
                    "-NoLogo".to_owned(),
                    "-NoProfile".to_owned(),
                    "-ExecutionPolicy".to_owned(),
                    "RemoteSigned".to_owned(),
                    "-EncodedCommand".to_owned(),
                    encode_powershell_utf16_b64(&script),
                ],
                extra_env: Vec::new(),
            }
        }
        ShellKind::GitBash => EphemeralLaunchPlan {
            args: vec![
                "--noprofile".to_owned(),
                "--norc".to_owned(),
                "-c".to_owned(),
                GIT_BASH_EPHEMERAL_SCRIPT.to_owned(),
            ],
            extra_env: vec![(
                OsString::from(GIT_BASH_COMMAND_ENV),
                OsString::from(command),
            )],
        },
        ShellKind::Sh => EphemeralLaunchPlan {
            args: vec!["-c".to_owned(), command.to_owned()],
            extra_env: Vec::new(),
        },
        ShellKind::Bash => EphemeralLaunchPlan {
            args: vec![
                "--noprofile".to_owned(),
                "--norc".to_owned(),
                "-c".to_owned(),
                command.to_owned(),
            ],
            extra_env: Vec::new(),
        },
        ShellKind::Zsh => EphemeralLaunchPlan {
            args: vec!["-f".to_owned(), "-c".to_owned(), command.to_owned()],
            extra_env: Vec::new(),
        },
    }
}

fn encode_powershell_utf16_b64(script: &str) -> String {
    let utf16le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    BASE64_STANDARD.encode(utf16le)
}

fn build_powershell_user_plan() -> ShellLaunchPlan {
    ShellLaunchPlan {
        args: vec![
            "-NoLogo".to_owned(),
            "-NoExit".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "RemoteSigned".to_owned(),
            "-EncodedCommand".to_owned(),
            encode_powershell_utf16_b64(POWERSHELL_USER_INIT),
        ],
        extra_env: Vec::new(),
        temp_dir: None,
        osc633_supported: true,
    }
}

fn build_bash_user_plan(is_git_bash: bool) -> io::Result<ShellLaunchPlan> {
    let dir = TempInitDir::create(if is_git_bash { "gitbash" } else { "bash" })?;
    let rc_path = dir.path().join("init.sh");
    let cwd_expr = if is_git_bash {
        r#"cygpath -w "$PWD" 2>/dev/null || printf '%s' "$PWD""#
    } else {
        r#"printf '%s' "$PWD""#
    };
    let script = render_bash_user_init(cwd_expr);
    std::fs::write(&rc_path, script)?;

    let rc_arg = if is_git_bash {
        rc_path.to_string_lossy().replace('\\', "/")
    } else {
        rc_path.to_string_lossy().into_owned()
    };

    Ok(ShellLaunchPlan {
        args: vec!["--rcfile".to_owned(), rc_arg, "-i".to_owned()],
        extra_env: Vec::new(),
        temp_dir: Some(dir),
        osc633_supported: true,
    })
}

fn build_zsh_user_plan() -> io::Result<ShellLaunchPlan> {
    let dir = TempInitDir::create("zsh")?;
    let zshrc_path = dir.path().join(".zshrc");
    std::fs::write(&zshrc_path, ZSH_USER_INIT)?;

    let mut extra_env = vec![(OsString::from("ZDOTDIR"), dir.path().as_os_str().to_owned())];
    if let Some(orig) = std::env::var_os("ZDOTDIR") {
        extra_env.push((OsString::from("__ZACH_ORIG_ZDOTDIR"), orig));
    }

    Ok(ShellLaunchPlan {
        args: vec!["-i".to_owned()],
        extra_env,
        temp_dir: Some(dir),
        osc633_supported: true,
    })
}

const POWERSHELL_USER_INIT: &str = r#"
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)
try { [Console]::OutputEncoding = $OutputEncoding; [Console]::InputEncoding = $OutputEncoding } catch {}
$script:__zach_orig_prompt = $function:prompt
function global:prompt {
  $ok = $?
  $code = if ($ok) { 0 } elseif ($LASTEXITCODE -is [int] -and $LASTEXITCODE -ne 0) { $LASTEXITCODE } else { 1 }
  $esc = [char]27; $bel = [char]7
  $cwd = (Get-Location).ProviderPath
  $inner = if ($script:__zach_orig_prompt) { & $script:__zach_orig_prompt } else { "PS $cwd> " }
  "$esc]633;P;Cwd=$cwd$bel$esc]633;D;$code$bel$esc]633;A$bel$inner$esc]633;B$bel"
}
"#;

fn render_bash_user_init(cwd_expr: &str) -> String {
    format!(
        r#"[ -f "$HOME/.bashrc" ] && . "$HOME/.bashrc"
__zach_cwd() {{ {cwd_expr}; }}
__zach_orig_prompt_command="${{PROMPT_COMMAND:-}}"
__zach_user_precmd() {{
  local rc=$?
  local cwd
  cwd="$(__zach_cwd)"
  printf '\033]633;P;Cwd=%s\007\033]633;D;%s\007' "$cwd" "$rc"
  if [[ -n "$__zach_orig_prompt_command" ]]; then
    eval "$__zach_orig_prompt_command"
  fi
  printf '\033]633;A\007'
}}
PROMPT_COMMAND="__zach_user_precmd"
PS1="${{PS1}}\[\033]633;B\007\]"
"#
    )
}

const ZSH_USER_INIT: &str = r#"
if [[ -n "${__ZACH_ORIG_ZDOTDIR:-}" ]]; then
  export ZDOTDIR="$__ZACH_ORIG_ZDOTDIR"
  unset __ZACH_ORIG_ZDOTDIR
else
  unset ZDOTDIR
fi
[ -f "${ZDOTDIR:-$HOME}/.zshrc" ] && . "${ZDOTDIR:-$HOME}/.zshrc"
__zach_user_preexec() {
  printf '\033]633;C\007'
}
__zach_user_precmd() {
  local rc=$?
  printf '\033]633;P;Cwd=%s\007\033]633;D;%s\007\033]633;A\007' "$PWD" "$rc"
}
autoload -Uz add-zsh-hook
add-zsh-hook preexec __zach_user_preexec
add-zsh-hook precmd __zach_user_precmd
PROMPT="${PROMPT}"$'%{\033]633;B\007%}'
"#;
