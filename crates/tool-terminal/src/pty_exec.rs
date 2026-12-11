//! `terminal_exec` 真 PTY 执行路径：持久化 `Agent` PTY 复用/新建、安全 `chdir` 包装、
//! 忙碌禁写、后台/超时保活、`ToolTerminalBound` 通知与无 ANSI 增量转发（ADR-0026 第 4 节）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agent_core::{
    CancelToken, CoreError, ToolCallContext, ToolOutput, ToolOutputChannel, ToolOutputDelta,
    ToolProgress, ToolResultContent,
};
use terminal_pty::{
    AgentCommandOutcome, CommandState, CreateSessionOptions, CwdTrust, PtyError, PtyManager,
    SanitizerConfig, ShellKind, TerminalRole, TerminalSessionMeta,
};
use tokio::sync::mpsc;
use workspace_sandbox::{WorkspacePathValidator, paths_equivalent};

use crate::config::{TerminalConfig, resolve_and_validate_cwd};
use crate::output::{
    MAX_STREAM_CAPTURE_BYTES, format_pty_completed_output, format_running_terminal_output,
    truncate_utf8,
};
use crate::{ParsedTerminalArgs, TERMINAL_TOOL_NAME, error_output};

/// `background: true` 模式下等待命令启动并捕获初期输出的短窗口（毫秒）。
const BACKGROUND_INITIAL_WAIT_MS: u64 = 300;
const DELTA_FORWARD_DRAIN_GRACE: Duration = Duration::from_millis(100);

struct ResolvedPtyTarget {
    terminal_id: String,
    shell_kind: ShellKind,
    chdir: Option<PathBuf>,
    created_fresh: bool,
}

/// 跨块流式剥离 ANSI 转义序列并规整 `\r\n`，确保时间轴实时预览不含原始控制序列。
#[derive(Debug, Default)]
pub(crate) struct AnsiTextStripper {
    state: StripState,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum StripState {
    #[default]
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

impl AnsiTextStripper {
    pub(crate) fn push(&mut self, chunk: &str) -> String {
        let mut out = String::with_capacity(chunk.len());
        for ch in chunk.chars() {
            match self.state {
                StripState::Normal => match ch {
                    '\x1b' => self.state = StripState::Esc,
                    '\r' => {}
                    c if c.is_control() && c != '\n' && c != '\t' => {}
                    c => out.push(c),
                },
                StripState::Esc => match ch {
                    '[' => self.state = StripState::Csi,
                    ']' => self.state = StripState::Osc,
                    '(' | ')' | '*' | '+' => self.state = StripState::Normal,
                    _ => self.state = StripState::Normal,
                },
                StripState::Csi => {
                    if ('@'..='~').contains(&ch) {
                        self.state = StripState::Normal;
                    }
                }
                StripState::Osc => match ch {
                    '\x07' => self.state = StripState::Normal,
                    '\x1b' => self.state = StripState::OscEsc,
                    _ => {}
                },
                StripState::OscEsc => {
                    if ch == '\\' {
                        self.state = StripState::Normal;
                    } else if ch != '\x1b' {
                        self.state = StripState::Osc;
                    }
                }
            }
        }
        out
    }
}

/// 构造不创建子 shell 且防注入的目录切换前缀包装：
/// - PowerShell：单引号字面量 `Set-Location -LiteralPath '...' -ErrorAction Stop`；
/// - POSIX shell：`if cd -- '...'; then <cmd> else false fi`，切目录失败时绝不执行后续命令。
#[must_use]
pub(crate) fn wrap_command_with_chdir(kind: ShellKind, dir: &Path, command: &str) -> String {
    match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            let escaped = dir.to_string_lossy().replace('\'', "''");
            format!("Set-Location -LiteralPath '{escaped}' -ErrorAction Stop\n{command}")
        }
        ShellKind::GitBash => {
            let normalized = dir.to_string_lossy().replace('\\', "/");
            let escaped = normalized.replace('\'', "'\\''");
            format!("if cd -- '{escaped}'; then\n{command}\nelse\nfalse\nfi")
        }
        ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
            let escaped = dir.to_string_lossy().replace('\'', "'\\''");
            format!("if cd -- '{escaped}'; then\n{command}\nelse\nfalse\nfi")
        }
    }
}

fn validate_terminal_id_arg(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.chars().any(char::is_control)
    {
        return Err("参数 `terminal_id` 不能为空且不得包含空白或控制字符".to_owned());
    }
    Ok(trimmed)
}

fn resolve_chdir_for_reused_pty(
    validator: &WorkspacePathValidator,
    config: &TerminalConfig,
    meta: &TerminalSessionMeta,
    raw_cwd: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    if let Some(explicit_cwd) = raw_cwd {
        let target_dir = resolve_and_validate_cwd(validator, config, Some(explicit_cwd))?;
        let need_chdir =
            meta.cwd_trust != CwdTrust::Verified || !paths_equivalent(&meta.cwd, &target_dir);
        return Ok(need_chdir.then_some(target_dir));
    }

    match meta.cwd_trust {
        CwdTrust::Verified => {
            // 纵深防御：即使审批钩子已投影，执行期仍复核持久 cwd 是否命中禁用模式或越界策略。
            let persisted = meta.cwd.to_string_lossy();
            resolve_and_validate_cwd(validator, config, Some(&persisted))?;
            Ok(None)
        }
        CwdTrust::Untrusted => {
            // 不可信 cwd（如 /bin/sh 或全屏 TUI 残留）：强制重置回已校验的工作区根目录。
            let root = resolve_and_validate_cwd(validator, config, None)?;
            Ok(Some(root))
        }
    }
}

fn verify_explicit_target_meta(
    meta: &TerminalSessionMeta,
    session_id: &str,
    expected_shell: ShellKind,
) -> Result<(), String> {
    if meta.role != TerminalRole::Agent {
        return Err(
            "拒绝操作用户交互终端：terminal_exec 仅允许操作当前会话的 Agent 托管终端".to_owned(),
        );
    }
    if meta.session_id.as_deref() != Some(session_id) {
        return Err("拒绝跨会话操作终端：目标终端不属于当前对话会话".to_owned());
    }
    if meta.shell_kind != expected_shell {
        return Err(format!(
            "目标终端 shell（{}）与本轮受控 shell 快照（{}）不一致，请省略 terminal_id 以复用或新建匹配终端",
            meta.shell_kind.display_name(),
            expected_shell.display_name()
        ));
    }
    match meta.command_state {
        CommandState::Idle => Ok(()),
        CommandState::Running { .. } => Err("目标终端正在运行命令，严禁并发写入新命令".to_owned()),
        CommandState::Exited { exit_code } => Err(format!(
            "目标终端已退出（exit_code={exit_code}），无法继续执行命令"
        )),
    }
}

async fn resolve_or_spawn_pty_target(
    pty: &Arc<PtyManager>,
    validator: &WorkspacePathValidator,
    config: &TerminalConfig,
    session_id: &str,
    parsed: &ParsedTerminalArgs,
) -> Result<Result<ResolvedPtyTarget, String>, CoreError> {
    if let Some(raw_tid) = parsed.terminal_id.as_deref() {
        let tid = match validate_terminal_id_arg(raw_tid) {
            Ok(id) => id,
            Err(msg) => return Ok(Err(msg)),
        };
        let meta = match pty.get_session_meta(tid) {
            Ok(meta) => meta,
            Err(err) => return Ok(Err(err.to_string())),
        };
        if let Err(msg) = verify_explicit_target_meta(&meta, session_id, config.shell.kind) {
            return Ok(Err(msg));
        }
        let chdir =
            match resolve_chdir_for_reused_pty(validator, config, &meta, parsed.cwd.as_deref()) {
                Ok(dir) => dir,
                Err(msg) => return Ok(Err(msg)),
            };
        return Ok(Ok(ResolvedPtyTarget {
            terminal_id: meta.terminal_id,
            shell_kind: meta.shell_kind,
            chdir,
            created_fresh: false,
        }));
    }

    if let Some(meta) = pty.find_idle_agent_session(session_id, Some(config.shell.kind)) {
        let chdir =
            match resolve_chdir_for_reused_pty(validator, config, &meta, parsed.cwd.as_deref()) {
                Ok(dir) => dir,
                Err(msg) => return Ok(Err(msg)),
            };
        return Ok(Ok(ResolvedPtyTarget {
            terminal_id: meta.terminal_id,
            shell_kind: meta.shell_kind,
            chdir,
            created_fresh: false,
        }));
    }

    let spawn_cwd = match resolve_and_validate_cwd(validator, config, parsed.cwd.as_deref()) {
        Ok(dir) => dir,
        Err(msg) => return Ok(Err(msg)),
    };
    let opts = CreateSessionOptions {
        session_id: Some(session_id.to_owned()),
        role: TerminalRole::Agent,
        shell: config.shell.clone(),
        cwd: spawn_cwd,
        cols: None,
        rows: None,
        base_env: config.base_env.clone(),
        sanitizer: SanitizerConfig::default(),
    };
    let pty_spawn = Arc::clone(pty);
    let created = tokio::task::spawn_blocking(move || pty_spawn.create_session(opts))
        .await
        .map_err(|err| CoreError::Tool {
            tool_name: TERMINAL_TOOL_NAME.to_owned(),
            message: format!("创建 Agent PTY 后台任务异常中止: {err}"),
        })?;

    match created {
        Ok(meta) => Ok(Ok(ResolvedPtyTarget {
            terminal_id: meta.terminal_id,
            shell_kind: meta.shell_kind,
            chdir: None,
            created_fresh: true,
        })),
        Err(PtyError::LimitExceeded(msg) | PtyError::InvalidInput(msg)) => Ok(Err(msg)),
        Err(err) => Err(CoreError::Tool {
            tool_name: TERMINAL_TOOL_NAME.to_owned(),
            message: format!("启动终端子进程失败: {err}"),
        }),
    }
}

fn spawn_delta_forwarder(
    mut rx: mpsc::UnboundedReceiver<String>,
    progress: ToolProgress,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut stripper = AnsiTextStripper::default();
        let mut emitted = 0usize;
        while let Some(chunk) = rx.recv().await {
            if emitted >= MAX_STREAM_CAPTURE_BYTES {
                continue;
            }
            let clean = stripper.push(&chunk);
            if clean.is_empty() {
                continue;
            }
            let budget = MAX_STREAM_CAPTURE_BYTES - emitted;
            let text = truncate_utf8(&clean, budget);
            if text.is_empty() {
                emitted = MAX_STREAM_CAPTURE_BYTES;
                continue;
            }
            emitted = emitted.saturating_add(text.len());
            progress.emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stdout,
                text: text.to_owned(),
            });
        }
    })
}

pub(crate) async fn execute_via_pty(
    pty: &Arc<PtyManager>,
    validator: &WorkspacePathValidator,
    config: &TerminalConfig,
    call: &ToolCallContext,
    parsed: &ParsedTerminalArgs,
    cancel: CancelToken,
    progress: ToolProgress,
) -> Result<ToolOutput, CoreError> {
    let target = match resolve_or_spawn_pty_target(pty, validator, config, &call.session_id, parsed)
        .await?
    {
        Ok(target) => target,
        Err(message) => return Ok(error_output(message)),
    };

    if cancel.is_cancelled() {
        if target.created_fresh {
            let pty_close = Arc::clone(pty);
            let tid = target.terminal_id;
            agent_core::ignore_cleanup_err(
                tokio::task::spawn_blocking(move || pty_close.close_session(&tid)).await,
            );
        }
        return Err(CoreError::Cancelled);
    }

    progress.bind_terminal(target.terminal_id.clone());

    let effective_command = match &target.chdir {
        Some(dir) => wrap_command_with_chdir(target.shell_kind, dir, &parsed.command),
        None => parsed.command.clone(),
    };
    let wait_ms = if parsed.background {
        parsed.timeout_ms.min(BACKGROUND_INITIAL_WAIT_MS)
    } else {
        parsed.timeout_ms
    };

    let (delta_tx, delta_rx) = mpsc::unbounded_channel();
    let forwarder = spawn_delta_forwarder(delta_rx, progress);

    let outcome = pty
        .run_agent_command(
            &target.terminal_id,
            &effective_command,
            Duration::from_millis(wait_ms),
            cancel,
            Some(delta_tx),
        )
        .await;

    if tokio::time::timeout(DELTA_FORWARD_DRAIN_GRACE, forwarder)
        .await
        .is_err()
    {
        // 极端情况下 forwarder 未及时退出，继续收口，不阻塞工具返回。
    }

    match outcome {
        Err(
            PtyError::Busy(msg)
            | PtyError::RoleMismatch(msg)
            | PtyError::Exited(msg)
            | PtyError::NotFound(msg)
            | PtyError::InvalidInput(msg)
            | PtyError::LimitExceeded(msg),
        ) => Ok(error_output(msg)),
        Err(PtyError::Io(msg)) => Err(CoreError::Tool {
            tool_name: TERMINAL_TOOL_NAME.to_owned(),
            message: msg,
        }),
        Ok(AgentCommandOutcome::Cancelled { .. }) => Err(CoreError::Cancelled),
        Ok(AgentCommandOutcome::TimedOut { output, .. }) => Ok(ToolOutput {
            content: vec![ToolResultContent::Text(format_running_terminal_output(
                &target.terminal_id,
                &output,
            ))],
            is_error: false,
        }),
        Ok(
            AgentCommandOutcome::Completed {
                exit_code, output, ..
            }
            | AgentCommandOutcome::Exited { exit_code, output },
        ) => Ok(ToolOutput {
            content: vec![ToolResultContent::Text(format_pty_completed_output(
                exit_code, &output,
            ))],
            is_error: exit_code != 0,
        }),
    }
}

#[cfg(test)]
#[path = "tests/pty_exec.rs"]
mod tests;
