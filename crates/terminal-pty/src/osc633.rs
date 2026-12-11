//! 人类交互终端 OSC 633 状态与工作目录解析追踪器（ADR-0026 第 2 节）。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 终端当前工作目录的可信度级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CwdTrust {
    /// 初始工作目录或经合法 OSC 633 确认的可信目录。
    Verified,
    /// 不支持 OSC 633 或已进入全屏备用缓冲区，工作目录不可信。
    Untrusted,
}

/// 终端对外公开的命令执行态。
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
    CommandStart,
    CommandFinished { exit_code: Option<i32> },
    CommandLine { command: String },
    Property { key: String, value: String },
}

/// `Osc633Tracker::apply_event` 产出的状态迁移结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc633Transition {
    None,
    CwdChanged { cwd: PathBuf, trust: CwdTrust },
    StateChanged,
}

fn contains_forbidden_ctrl(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7F)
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
        "C" => Some(Osc633Event::CommandStart),
        "D" => parse_osc633_finished(rest),
        "E" => {
            let cmd = rest.filter(|s| !s.is_empty())?;
            Some(Osc633Event::CommandLine {
                command: cmd.to_owned(),
            })
        }
        "P" => parse_osc633_property(rest?),
        _ => None,
    }
}

fn parse_osc633_finished(rest: Option<&str>) -> Option<Osc633Event> {
    let Some(rest) = rest else {
        return Some(Osc633Event::CommandFinished { exit_code: None });
    };
    if rest.is_empty() {
        return Some(Osc633Event::CommandFinished { exit_code: None });
    }
    let code_s = rest.split_once(';').map_or(rest, |(c, _)| c);
    let exit_code = if code_s.is_empty() {
        None
    } else {
        Some(code_s.parse::<i32>().ok()?)
    };
    Some(Osc633Event::CommandFinished { exit_code })
}

fn parse_osc633_property(rest: &str) -> Option<Osc633Event> {
    let (key, value) = rest.split_once('=')?;
    if key.is_empty() {
        return None;
    }
    Some(Osc633Event::Property {
        key: key.to_owned(),
        value: value.to_owned(),
    })
}

/// 生成 128-bit（32 位小写十六进制）密码学随机标识（用于隔离临时初始化脚本目录名）。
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

/// 人类交互终端的 OSC 633 状态追踪器。
#[derive(Debug)]
pub struct Osc633Tracker {
    osc633_supported: bool,
    cwd: PathBuf,
    cwd_trust: CwdTrust,
    alternate_screen: bool,
    state: CommandState,
}

impl Osc633Tracker {
    #[must_use]
    pub fn new(initial_cwd: PathBuf, osc633_supported: bool) -> Self {
        Self {
            osc633_supported,
            cwd: initial_cwd,
            cwd_trust: if osc633_supported {
                CwdTrust::Verified
            } else {
                CwdTrust::Untrusted
            },
            alternate_screen: false,
            state: CommandState::Idle,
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

    /// 消费一条 OSC 633 事件，同步更新人类终端的 `cwd` 与命令运行态。
    pub fn apply_event(&mut self, event: &Osc633Event) -> Osc633Transition {
        if matches!(self.state, CommandState::Exited { .. }) {
            return Osc633Transition::None;
        }
        match event {
            Osc633Event::Property { key, value } if key == "Cwd" && !value.is_empty() => {
                self.update_cwd(value)
            }
            Osc633Event::CommandStart if matches!(self.state, CommandState::Idle) => {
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

    /// 切换备用缓冲区态：进入全屏 TUI 时将 `cwd_trust` 降为 `Untrusted`，离开后待下次 OSC 633 `Cwd` 恢复。
    pub fn set_alternate_screen(&mut self, active: bool) {
        self.alternate_screen = active;
        if active {
            self.cwd_trust = CwdTrust::Untrusted;
        }
    }

    /// 标记底层 shell 进程已退出。
    pub fn mark_exited(&mut self, exit_code: i32) {
        self.state = CommandState::Exited { exit_code };
    }
}
