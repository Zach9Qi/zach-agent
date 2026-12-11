//! 抗伪造 OSC 633 命令边界解析与会话状态追踪（ADR-0026 第 2 节）。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::env::TerminalRole;

/// 单个会话最多保留的历史 `nonce` 个数（用于纯文本输出纵深擦除兜底）。
pub const MAX_RETAINED_NONCES: usize = 64;

/// 终端当前工作目录的可信度级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CwdTrust {
    /// 初始工作目录或经合法 OSC 633 确认的可信目录。
    Verified,
    /// 不支持 OSC 633 或已进入全屏备用缓冲区，工作目录不可信。
    Untrusted,
}

/// 终端对外公开的命令执行态（严禁暴露内部单次 `nonce`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CommandState {
    Idle,
    Running {
        command_id: String,
        started_at_ms: u64,
    },
    Exited {
        exit_code: i32,
    },
}

/// 从终端输出流解析出的 OSC 633 协议事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc633Event {
    PromptStart,
    PromptEnd,
    CommandStart {
        nonce: Option<String>,
    },
    CommandFinished {
        exit_code: Option<i32>,
        nonce: Option<String>,
    },
    CommandLine {
        command: String,
        nonce: Option<String>,
    },
    Property {
        key: String,
        value: String,
        nonce: Option<String>,
    },
}

/// `Osc633Tracker::apply_event` 产出的状态迁移结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc633Transition {
    None,
    AgentDispatchConfirmed { command_id: String },
    AgentCommandFinished { command_id: String, exit_code: i32 },
    CwdChanged { cwd: PathBuf, trust: CwdTrust },
    StateChanged,
}

fn contains_forbidden_ctrl(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7F)
}

fn is_valid_nonce_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// 解析 OSC 633 payload（不含 `ESC ] 633 ;` 前缀与 BEL/ST 终止符）。
#[must_use]
pub fn parse_osc633(payload: &str) -> Option<Osc633Event> {
    if payload.is_empty() || contains_forbidden_ctrl(payload) {
        return None;
    }
    let (code, rest) = match payload.split_once(';') {
        Some((c, r)) => (c, Some(r)),
        None => (payload, None),
    };
    match code {
        "A" if rest.is_none() => Some(Osc633Event::PromptStart),
        "B" if rest.is_none() => Some(Osc633Event::PromptEnd),
        "C" => {
            let nonce = match rest {
                None | Some("") => None,
                Some(n) if is_valid_nonce_token(n) => Some(n.to_owned()),
                Some(_) => return None,
            };
            Some(Osc633Event::CommandStart { nonce })
        }
        "D" => parse_osc633_finished(rest),
        "E" => {
            let cmd = rest.filter(|s| !s.is_empty())?;
            Some(Osc633Event::CommandLine {
                command: cmd.to_owned(),
                nonce: None,
            })
        }
        "P" => parse_osc633_property(rest?),
        _ => None,
    }
}

fn parse_osc633_finished(rest: Option<&str>) -> Option<Osc633Event> {
    let Some(rest) = rest else {
        return Some(Osc633Event::CommandFinished {
            exit_code: None,
            nonce: None,
        });
    };
    if rest.is_empty() {
        return Some(Osc633Event::CommandFinished {
            exit_code: None,
            nonce: None,
        });
    }
    let (code_s, nonce_s) = match rest.split_once(';') {
        Some((c, n)) => (c, Some(n)),
        None => (rest, None),
    };
    let exit_code = if code_s.is_empty() {
        None
    } else {
        Some(code_s.parse::<i32>().ok()?)
    };
    let nonce = match nonce_s {
        None | Some("") => None,
        Some(n) if is_valid_nonce_token(n) => Some(n.to_owned()),
        Some(_) => return None,
    };
    Some(Osc633Event::CommandFinished { exit_code, nonce })
}

fn parse_osc633_property(rest: &str) -> Option<Osc633Event> {
    let (nonce, prop_part) = if let Some(after_prefix) = rest.strip_prefix("Nonce=") {
        let (nonce_val, prop_rest) = after_prefix.split_once(';')?;
        if !is_valid_nonce_token(nonce_val) {
            return None;
        }
        (Some(nonce_val.to_owned()), prop_rest)
    } else {
        (None, rest)
    };
    let (key, value) = prop_part.split_once('=')?;
    if key.is_empty() {
        return None;
    }
    Some(Osc633Event::Property {
        key: key.to_owned(),
        value: value.to_owned(),
        nonce,
    })
}

/// 生成 128-bit（32 位小写十六进制）密码学随机单次 `nonce`。
pub fn generate_nonce() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes)?;
    let mut hex = String::with_capacity(32);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for b in bytes {
        hex.push(HEX[(b >> 4) as usize] as char);
        hex.push(HEX[(b & 0x0F) as usize] as char);
    }
    Ok(hex)
}

/// 单会话 OSC 633 与抗伪造边界状态机。
#[derive(Debug)]
pub struct Osc633Tracker {
    role: TerminalRole,
    osc633_supported: bool,
    cwd: PathBuf,
    cwd_trust: CwdTrust,
    alternate_screen: bool,
    state: CommandState,
    active_nonce: Option<String>,
    prompt_nonce: Option<String>,
    dispatch_gate_active: bool,
    pending_cancel: bool,
    known_nonces: VecDeque<String>,
}

impl Osc633Tracker {
    #[must_use]
    pub fn new(role: TerminalRole, initial_cwd: PathBuf, osc633_supported: bool) -> Self {
        Self::new_with_prompt_nonce(role, initial_cwd, osc633_supported, None)
    }

    /// 创建带会话级私有 `prompt_nonce`（仅存 shell 私有变量）的状态机，用于在 `Agent` `Idle` 态认证提示符 `Cwd`。
    #[must_use]
    pub fn new_with_prompt_nonce(
        role: TerminalRole,
        initial_cwd: PathBuf,
        osc633_supported: bool,
        prompt_nonce: Option<String>,
    ) -> Self {
        let valid_prompt_nonce = prompt_nonce.filter(|n| is_valid_nonce_token(n));
        Self {
            role,
            osc633_supported,
            cwd: initial_cwd,
            cwd_trust: if osc633_supported {
                CwdTrust::Verified
            } else {
                CwdTrust::Untrusted
            },
            alternate_screen: false,
            state: CommandState::Idle,
            active_nonce: None,
            prompt_nonce: valid_prompt_nonce,
            dispatch_gate_active: false,
            pending_cancel: false,
            known_nonces: VecDeque::new(),
        }
    }

    #[must_use]
    pub fn command_state(&self) -> &CommandState {
        &self.state
    }

    #[must_use]
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    #[must_use]
    pub fn cwd_trust(&self) -> CwdTrust {
        self.cwd_trust
    }

    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.alternate_screen
    }

    /// 当 Agent 正在等待匹配 `nonce` 的 `633;C` 时返回 `true`（期间静默屏蔽内部调度回显）。
    #[must_use]
    pub fn dispatch_gate_active(&self) -> bool {
        self.dispatch_gate_active
    }

    /// 标记当前处于 `dispatch_gate_active` 的命令已被提前取消，待 `633;C;<nonce>` 到达后再安全补发 `^C`。
    pub fn mark_cancel_pending(&mut self) {
        if self.dispatch_gate_active {
            self.pending_cancel = true;
        }
    }

    /// 取出并重置待补发取消标记（在 `AgentDispatchConfirmed` 到达时消费）。
    #[must_use]
    pub fn take_pending_cancel(&mut self) -> bool {
        std::mem::take(&mut self.pending_cancel)
    }

    /// 在空闲 `Agent` 终端上登记一次新命令执行并武装单次 `nonce`。
    pub fn begin_agent_command(
        &mut self,
        command_id: String,
        nonce: String,
        started_at_ms: u64,
    ) -> Result<(), String> {
        if self.role != TerminalRole::Agent {
            return Err("仅 Agent 托管终端支持受控命令派发".to_owned());
        }
        if !is_valid_nonce_token(&nonce) {
            return Err("命令 nonce 非法".to_owned());
        }
        match &self.state {
            CommandState::Idle => {}
            CommandState::Running { .. } => {
                return Err("目标终端正在运行命令，严禁并发写入新命令".to_owned());
            }
            CommandState::Exited { exit_code } => {
                return Err(format!("目标终端已退出（exit_code={exit_code}）"));
            }
        }
        if self.known_nonces.len() >= MAX_RETAINED_NONCES {
            self.known_nonces.pop_front();
        }
        self.known_nonces.push_back(nonce.clone());
        self.active_nonce = Some(nonce);
        self.dispatch_gate_active = true;
        self.pending_cancel = false;
        self.state = CommandState::Running {
            command_id,
            started_at_ms,
        };
        Ok(())
    }

    /// 消费一条 OSC 633 事件；`foreground_idle` 表示操作系统前景进程组是否已归还给 shell 自身。
    pub fn apply_event(&mut self, event: &Osc633Event, foreground_idle: bool) -> Osc633Transition {
        if matches!(self.state, CommandState::Exited { .. }) {
            return Osc633Transition::None;
        }
        if self.role == TerminalRole::Agent {
            if self.active_nonce.is_some() {
                return self.apply_agent_running_event(event, foreground_idle);
            }
            return self.apply_agent_idle_event(event, foreground_idle);
        }
        self.apply_user_event(event)
    }

    fn apply_agent_running_event(
        &mut self,
        event: &Osc633Event,
        foreground_idle: bool,
    ) -> Osc633Transition {
        let Some(expected) = self.active_nonce.as_deref() else {
            return Osc633Transition::None;
        };
        match event {
            Osc633Event::CommandStart { nonce } if nonce.as_deref() == Some(expected) => {
                self.dispatch_gate_active = false;
                let command_id = match &self.state {
                    CommandState::Running { command_id, .. } => command_id.clone(),
                    _ => String::new(),
                };
                Osc633Transition::AgentDispatchConfirmed { command_id }
            }
            Osc633Event::Property { key, value, nonce }
                if key == "Cwd" && !value.is_empty() && nonce.as_deref() == Some(expected) =>
            {
                self.update_cwd(value)
            }
            Osc633Event::CommandFinished { exit_code, nonce }
                if nonce.as_deref() == Some(expected) && foreground_idle =>
            {
                let command_id = match &self.state {
                    CommandState::Running { command_id, .. } => command_id.clone(),
                    _ => String::new(),
                };
                self.active_nonce = None;
                self.dispatch_gate_active = false;
                self.pending_cancel = false;
                self.state = CommandState::Idle;
                Osc633Transition::AgentCommandFinished {
                    command_id,
                    exit_code: exit_code.unwrap_or(0),
                }
            }
            // 若在派发门控期间已触发提前取消且 shell 未执行命令行而直接重绘出带认证 prompt_nonce 的提示符 Cwd，
            // 则解除门控并按取消态恢复 Idle（防止永久锁死）。
            Osc633Event::Property { key, value, nonce }
                if self.dispatch_gate_active
                    && self.pending_cancel
                    && foreground_idle
                    && key == "Cwd"
                    && !value.is_empty()
                    && self.prompt_nonce.is_some()
                    && nonce.as_deref() == self.prompt_nonce.as_deref() =>
            {
                let command_id = match &self.state {
                    CommandState::Running { command_id, .. } => command_id.clone(),
                    _ => String::new(),
                };
                self.active_nonce = None;
                self.dispatch_gate_active = false;
                self.pending_cancel = false;
                self.state = CommandState::Idle;
                drop(self.update_cwd(value));
                Osc633Transition::AgentCommandFinished {
                    command_id,
                    exit_code: 130,
                }
            }
            // 运行中的 Agent 终端一律忽略伪造的 633;A/B、无 nonce 或错 nonce 的 C/D/P。
            _ => Osc633Transition::None,
        }
    }

    /// `Agent` 处于 `Idle` 态时，严禁采信无 `nonce` 或错 `nonce` 的 `633;P;Cwd`（防后台进程与 TUI 残留伪造/洗白目录）。
    fn apply_agent_idle_event(
        &mut self,
        event: &Osc633Event,
        foreground_idle: bool,
    ) -> Osc633Transition {
        match event {
            Osc633Event::Property { key, value, nonce }
                if foreground_idle
                    && key == "Cwd"
                    && !value.is_empty()
                    && self.prompt_nonce.is_some()
                    && nonce.as_deref() == self.prompt_nonce.as_deref() =>
            {
                self.update_cwd(value)
            }
            _ => Osc633Transition::None,
        }
    }

    fn apply_user_event(&mut self, event: &Osc633Event) -> Osc633Transition {
        match event {
            Osc633Event::Property { key, value, .. } if key == "Cwd" && !value.is_empty() => {
                self.update_cwd(value)
            }
            Osc633Event::CommandStart { .. } if matches!(self.state, CommandState::Idle) => {
                self.state = CommandState::Running {
                    command_id: "user".to_owned(),
                    started_at_ms: 0,
                };
                Osc633Transition::StateChanged
            }
            Osc633Event::CommandFinished { .. } | Osc633Event::PromptStart
                if matches!(self.state, CommandState::Running { .. }) =>
            {
                self.state = CommandState::Idle;
                Osc633Transition::StateChanged
            }
            _ => Osc633Transition::None,
        }
    }

    fn update_cwd(&mut self, raw: &str) -> Osc633Transition {
        let next_cwd = PathBuf::from(raw);
        let next_trust = if self.osc633_supported && !self.alternate_screen {
            CwdTrust::Verified
        } else {
            CwdTrust::Untrusted
        };
        if self.cwd == next_cwd && self.cwd_trust == next_trust {
            return Osc633Transition::None;
        }
        self.cwd = next_cwd.clone();
        self.cwd_trust = next_trust;
        Osc633Transition::CwdChanged {
            cwd: next_cwd,
            trust: next_trust,
        }
    }

    /// 切换备用缓冲区态：进入全屏 TUI 时将 `cwd_trust` 降为 `Untrusted`，离开后须等下次合法认证 `Cwd` 才恢复。
    pub fn set_alternate_screen(&mut self, active: bool) {
        self.alternate_screen = active;
        if active {
            self.cwd_trust = CwdTrust::Untrusted;
        }
    }

    /// 写入派发指令失败时原子回滚未真正启动的命令状态，恢复 `Idle`。
    pub fn abort_dispatch(&mut self) {
        if self.dispatch_gate_active {
            self.active_nonce = None;
            self.dispatch_gate_active = false;
            self.pending_cancel = false;
            self.state = CommandState::Idle;
        }
    }

    /// 标记底层 shell 进程已退出并清理所有未完成的命令 `nonce`。
    pub fn mark_exited(&mut self, exit_code: i32) {
        self.active_nonce = None;
        self.dispatch_gate_active = false;
        self.pending_cancel = false;
        self.state = CommandState::Exited { exit_code };
    }

    /// 纵深防御：擦除文本中可能残留的会话级 `prompt_nonce` 及当前/历史单次 `nonce`。
    #[must_use]
    pub fn scrub_nonces(&self, text: &str) -> String {
        let mut out = text.to_owned();
        if let Some(ref pn) = self.prompt_nonce
            && !pn.is_empty()
            && out.contains(pn.as_str())
        {
            out = out.replace(pn.as_str(), "");
        }
        for nonce in &self.known_nonces {
            if !nonce.is_empty() && out.contains(nonce.as_str()) {
                out = out.replace(nonce.as_str(), "");
            }
        }
        out
    }
}
