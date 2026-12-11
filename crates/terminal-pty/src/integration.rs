//! 5 种主流 shell（`pwsh`/`Windows PowerShell 5.1`/`Git Bash`/`bash`/`zsh`）与 `/bin/sh` 的 PTY 启动初始化脚本（ADR-0026 第 2 节）。

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use crate::env::TerminalRole;
use crate::osc633::generate_nonce;
use crate::shell::{ResolvedShell, ShellKind};

/// 临时 shell 初始化脚本目录的 RAII 清理守卫。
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

/// 单次 PTY 启动的命令行参数、附加环境变量、临时目录守卫与会话级私有 `prompt_nonce`。
#[derive(Debug)]
pub struct ShellLaunchPlan {
    pub args: Vec<String>,
    pub extra_env: Vec<(OsString, OsString)>,
    pub temp_dir: Option<TempInitDir>,
    pub osc633_supported: bool,
    /// `Agent` 托管终端在 `Idle` 提示符汇报 `Cwd` 时使用的私有认证令牌（绝不导出、绝不进命令行）。
    pub prompt_nonce: Option<String>,
}

/// 按角色与 shell 类型构造 PTY 启动计划。
pub fn build_launch_plan(role: TerminalRole, shell: &ResolvedShell) -> io::Result<ShellLaunchPlan> {
    let prompt_nonce = if role == TerminalRole::Agent && shell.kind.supports_osc633_integration() {
        Some(generate_nonce().map_err(|err| io::Error::other(err.to_string()))?)
    } else {
        None
    };

    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => build_powershell_plan(role, prompt_nonce),
        ShellKind::GitBash => build_bash_plan(role, true, prompt_nonce),
        ShellKind::Bash => build_bash_plan(role, false, prompt_nonce),
        ShellKind::Zsh => build_zsh_plan(role, prompt_nonce),
        ShellKind::Sh => Ok(ShellLaunchPlan {
            args: vec!["-i".to_owned()],
            extra_env: Vec::new(),
            temp_dir: None,
            osc633_supported: false,
            prompt_nonce: None,
        }),
    }
}

/// 构造 `Agent` 托管终端执行单条命令的派发输入行（含 Base64 编码命令与单次 `nonce`）。
#[must_use]
pub fn format_agent_dispatch_line(kind: ShellKind, command: &str, nonce: &str) -> String {
    let encoded = BASE64_STANDARD.encode(command.as_bytes());
    match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            // 使用点源 `. ` 使命令直接运行在全局交互作用域，保留持久变量与 cwd。
            format!(". __zach_exec '{encoded}' '{nonce}'\r")
        }
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh => {
            format!("__zach_exec '{encoded}' '{nonce}'\r")
        }
        ShellKind::Sh => {
            // POSIX `/bin/sh` 无 PROMPT_COMMAND 钩子：在单行内联私有非导出 nonce、SIGINT 清理与 633;C/D 边界；
            // 不发射 633;P;Cwd 以保持 cwd_trust 恒为 Untrusted（ADR-0026 第 2 节降级契约）。
            format!(
                "__zach_n='{nonce}'; trap 'if [ -n \"$__zach_n\" ]; then __zach_t=\"$__zach_n\"; __zach_n=\"\"; printf \"\\033]633;D;130;%s\\007\" \"$__zach_t\"; fi; trap - INT' INT; __zach_c=\"$(printf '%s' '{encoded}' | (base64 -d 2>/dev/null || base64 -D))\"; printf '\\033]633;C;%s\\007' \"$__zach_n\"; eval -- \"$__zach_c\"; __zach_rc=$?; if [ -n \"$__zach_n\" ]; then __zach_t=\"$__zach_n\"; __zach_n=\"\"; printf '\\033]633;D;%s;%s\\007' \"$__zach_rc\" \"$__zach_t\"; fi; trap - INT\r"
            )
        }
    }
}

fn encode_powershell_utf16_b64(script: &str) -> String {
    let utf16le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    BASE64_STANDARD.encode(utf16le)
}

fn build_powershell_plan(
    role: TerminalRole,
    prompt_nonce: Option<String>,
) -> io::Result<ShellLaunchPlan> {
    let mut args = vec!["-NoLogo".to_owned()];
    let temp_dir = if role == TerminalRole::Agent {
        args.push("-NoProfile".to_owned());
        // Agent 初始化脚本经临时 UTF-8 BOM 文件点源加载并在首行自毁，不将 prompt_nonce 暴露在命令行参数中。
        let dir = TempInitDir::create("ps")?;
        let script_path = dir.path().join("init.ps1");
        let pnonce = prompt_nonce.as_deref().unwrap_or_default();
        let script = render_powershell_agent_init(pnonce);
        // UTF-8 BOM 确保 Windows PowerShell 5.1 正确按 UTF-8 解析 `➜` 字符。
        let mut bytes = Vec::with_capacity(3 + script.len());
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        bytes.extend_from_slice(script.as_bytes());
        std::fs::write(&script_path, bytes)?;

        let escaped = script_path.to_string_lossy().replace('\'', "''");
        let loader = format!(". '{escaped}'");
        args.extend([
            "-NoExit".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "RemoteSigned".to_owned(),
            "-EncodedCommand".to_owned(),
            encode_powershell_utf16_b64(&loader),
        ]);
        Some(dir)
    } else {
        args.extend([
            "-NoExit".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "RemoteSigned".to_owned(),
            "-EncodedCommand".to_owned(),
            encode_powershell_utf16_b64(POWERSHELL_USER_INIT),
        ]);
        None
    };

    Ok(ShellLaunchPlan {
        args,
        extra_env: Vec::new(),
        temp_dir,
        osc633_supported: true,
        prompt_nonce,
    })
}

fn build_bash_plan(
    role: TerminalRole,
    is_git_bash: bool,
    prompt_nonce: Option<String>,
) -> io::Result<ShellLaunchPlan> {
    let dir = TempInitDir::create(if is_git_bash { "gitbash" } else { "bash" })?;
    let rc_path = dir.path().join("init.sh");
    let cwd_expr = if is_git_bash {
        r#"cygpath -w "$PWD" 2>/dev/null || printf '%s' "$PWD""#
    } else {
        r#"printf '%s' "$PWD""#
    };
    let script = match role {
        TerminalRole::Agent => {
            render_bash_agent_init(cwd_expr, prompt_nonce.as_deref().unwrap_or_default())
        }
        TerminalRole::User => render_bash_user_init(cwd_expr),
    };
    std::fs::write(&rc_path, script)?;

    let rc_arg = if is_git_bash {
        rc_path.to_string_lossy().replace('\\', "/")
    } else {
        rc_path.to_string_lossy().into_owned()
    };

    let mut args = Vec::new();
    if role == TerminalRole::Agent {
        args.push("--noprofile".to_owned());
    }
    args.extend(["--rcfile".to_owned(), rc_arg, "-i".to_owned()]);
    Ok(ShellLaunchPlan {
        args,
        extra_env: Vec::new(),
        temp_dir: Some(dir),
        osc633_supported: true,
        prompt_nonce,
    })
}

fn build_zsh_plan(role: TerminalRole, prompt_nonce: Option<String>) -> io::Result<ShellLaunchPlan> {
    let dir = TempInitDir::create("zsh")?;
    let zshrc_path = dir.path().join(".zshrc");
    let script = match role {
        TerminalRole::Agent => render_zsh_agent_init(prompt_nonce.as_deref().unwrap_or_default()),
        TerminalRole::User => ZSH_USER_INIT.to_owned(),
    };
    std::fs::write(&zshrc_path, script)?;

    let mut extra_env = vec![(OsString::from("ZDOTDIR"), dir.path().as_os_str().to_owned())];
    if role == TerminalRole::User
        && let Some(orig) = std::env::var_os("ZDOTDIR")
    {
        extra_env.push((OsString::from("__ZACH_ORIG_ZDOTDIR"), orig));
    }

    Ok(ShellLaunchPlan {
        args: vec!["-i".to_owned()],
        extra_env,
        temp_dir: Some(dir),
        osc633_supported: true,
        prompt_nonce,
    })
}

fn render_powershell_agent_init(prompt_nonce: &str) -> String {
    format!(
        r#"if ($PSCommandPath) {{ Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue }}
$ProgressPreference = 'SilentlyContinue'
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)
try {{ [Console]::OutputEncoding = $OutputEncoding; [Console]::InputEncoding = $OutputEncoding }} catch {{}}
Remove-Module PSReadLine -ErrorAction SilentlyContinue
$script:__zach_pnonce = '{prompt_nonce}'
$script:__zach_nonce = $null
$script:__zach_last_code = 0
function global:__zach_emit_done([int]$code) {{
  $esc = [char]27; $bel = [char]7
  $cwd = (Get-Location).ProviderPath
  $n = $script:__zach_nonce
  $script:__zach_nonce = $null
  if ($n) {{
    [Console]::Write("$esc]633;P;Nonce=$n;Cwd=$cwd$bel$esc]633;D;$code;$n$bel")
  }} else {{
    $pn = $script:__zach_pnonce
    [Console]::Write("$esc]633;P;Nonce=$pn;Cwd=$cwd$bel$esc]633;D;$code$bel")
  }}
}}
function global:__zach_exec([string]$b64, [string]$n) {{
  $esc = [char]27; $bel = [char]7
  $script:__zach_nonce = $n
  $script:__zach_last_code = 130
  $__zach_cmd = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String($b64))
  [Console]::Write("$esc]633;C;$n$bel")
  $global:LASTEXITCODE = 0
  $Error.Clear()
  $__zach_code = 130
  try {{
    Invoke-Expression $__zach_cmd
    $__zach_ok = $?
    $__zach_err = if ($Error.Count -gt 0) {{ $Error[0] }} else {{ $null }}
    $__zach_lc = Get-Variable -Name LASTEXITCODE -ValueOnly -ErrorAction Ignore
    if ($__zach_err -is [System.Management.Automation.ErrorRecord] -and $__zach_err.FullyQualifiedErrorId -in 'NativeCommandError','NativeCommandErrorMessage','NativeCommandExitException') {{
      $__zach_code = if ($__zach_lc -is [int]) {{ $__zach_lc }} else {{ 1 }}
    }} elseif ($__zach_err -ne $null) {{ $__zach_code = 1 }}
    elseif (-not $__zach_ok) {{ $__zach_code = if ($__zach_lc -is [int] -and $__zach_lc -ne 0) {{ $__zach_lc }} else {{ 1 }} }}
    elseif ($__zach_lc -is [int] -and $__zach_lc -ne 0) {{ $__zach_code = $__zach_lc }}
    else {{ $__zach_code = 0 }}
  }} catch {{
    [Console]::Error.WriteLine($_)
    $__zach_code = 1
  }} finally {{
    $script:__zach_last_code = $__zach_code
  }}
}}
function global:prompt {{
  $esc = [char]27; $bel = [char]7
  if ($script:__zach_nonce) {{ __zach_emit_done $script:__zach_last_code }}
  $cwd = (Get-Location).ProviderPath
  $leaf = Split-Path -Leaf $cwd
  if (-not $leaf) {{ $leaf = $cwd }}
  $ac = if ($script:__zach_last_code -eq 0) {{ '32' }} else {{ '31' }}
  $pn = $script:__zach_pnonce
  "$esc]633;P;Nonce=$pn;Cwd=$cwd$bel$esc]633;A$bel$esc[${{ac}}m➜$esc[0m $esc[36m$leaf$esc[0m $esc]633;B$bel"
}}
"#
    )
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

fn render_bash_agent_init(cwd_expr: &str, prompt_nonce: &str) -> String {
    format!(
        r#"__zach_pnonce="{prompt_nonce}"
__zach_nonce=""
__zach_last_code=0
[ -n "${{BASH_SOURCE[0]:-}}" ] && rm -f -- "${{BASH_SOURCE[0]}}" 2>/dev/null || true
__zach_cwd() {{ {cwd_expr}; }}
__zach_b64d() {{ base64 -d 2>/dev/null || base64 -D 2>/dev/null; }}
__zach_emit_done() {{
  local rc="$1"
  local cwd
  cwd="$(__zach_cwd)"
  if [[ -n "${{__zach_nonce:-}}" ]]; then
    local n="$__zach_nonce"
    unset __zach_nonce
    printf '\033]633;P;Nonce=%s;Cwd=%s\007\033]633;D;%s;%s\007' "$n" "$cwd" "$rc" "$n"
  else
    printf '\033]633;P;Nonce=%s;Cwd=%s\007\033]633;D;%s\007' "$__zach_pnonce" "$cwd" "$rc"
  fi
}}
__zach_exec() {{
  __zach_nonce="$2"
  __zach_last_code=130
  local __zach_cmd
  __zach_cmd="$(printf '%s' "$1" | __zach_b64d)"
  printf '\033]633;C;%s\007' "$__zach_nonce"
  eval -- "$__zach_cmd"
  __zach_last_code=$?
}}
__zach_prompt_cmd() {{
  local rc=$?
  if [[ -n "${{__zach_nonce:-}}" ]]; then
    __zach_emit_done "$__zach_last_code"
  fi
  local cwd leaf color
  cwd="$(__zach_cwd)"
  leaf="${{PWD##*/}}"
  [[ -z "$leaf" ]] && leaf="$PWD"
  if [[ "$__zach_last_code" -eq 0 ]]; then color=32; else color=31; fi
  printf '\033]633;P;Nonce=%s;Cwd=%s\007' "$__zach_pnonce" "$cwd"
  PS1="\[\033]633;A\007\]\[\033[${{color}}m\]➜\[\033[0m\] \[\033[36m\]${{leaf}}\[\033[0m\] \[\033]633;B\007\]"
  return "$rc"
}}
PROMPT_COMMAND="__zach_prompt_cmd"
"#
    )
}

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

fn render_zsh_agent_init(prompt_nonce: &str) -> String {
    format!(
        r#"__zach_pnonce="{prompt_nonce}"
__zach_nonce=""
__zach_last_code=0
[ -n "${{ZDOTDIR:-}}" ] && rm -f -- "${{ZDOTDIR}}/.zshrc" 2>/dev/null || true
__zach_b64d() {{ base64 -d 2>/dev/null || base64 -D 2>/dev/null; }}
__zach_emit_done() {{
  local rc="$1"
  if [[ -n "${{__zach_nonce:-}}" ]]; then
    local n="$__zach_nonce"
    unset __zach_nonce
    printf '\033]633;P;Nonce=%s;Cwd=%s\007\033]633;D;%s;%s\007' "$n" "$PWD" "$rc" "$n"
  else
    printf '\033]633;P;Nonce=%s;Cwd=%s\007\033]633;D;%s\007' "$__zach_pnonce" "$PWD" "$rc"
  fi
}}
__zach_exec() {{
  __zach_nonce="$2"
  __zach_last_code=130
  local __zach_cmd
  __zach_cmd="$(printf '%s' "$1" | __zach_b64d)"
  printf '\033]633;C;%s\007' "$__zach_nonce"
  eval -- "$__zach_cmd"
  __zach_last_code=$?
}}
__zach_precmd() {{
  if [[ -n "${{__zach_nonce:-}}" ]]; then
    __zach_emit_done "$__zach_last_code"
  fi
  local leaf="${{PWD:t}}"
  [[ -z "$leaf" ]] && leaf="$PWD"
  local color="32"
  [[ "$__zach_last_code" -ne 0 ]] && color="31"
  printf '\033]633;P;Nonce=%s;Cwd=%s\007' "$__zach_pnonce" "$PWD"
  PROMPT=$'%{{\033]633;A\007%}}%{{\033['"${{color}}"$'m%}}➜%{{\033[0m%}} %{{\033[36m%}}'"${{leaf}}"$'%{{\033[0m%}} %{{\033]633;B\007%}}'
}}
autoload -Uz add-zsh-hook
add-zsh-hook precmd __zach_precmd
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
