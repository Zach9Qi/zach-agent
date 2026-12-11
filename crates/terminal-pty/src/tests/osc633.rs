use std::path::{Path, PathBuf};

use crate::env::TerminalRole;
use crate::osc633::{
    CommandState, CwdTrust, Osc633Event, Osc633Tracker, Osc633Transition, generate_nonce,
    parse_osc633,
};

#[test]
fn parse_osc633_handles_standard_and_nonce_authenticated_records() {
    assert_eq!(parse_osc633("A"), Some(Osc633Event::PromptStart));
    assert_eq!(parse_osc633("B"), Some(Osc633Event::PromptEnd));
    assert_eq!(
        parse_osc633("C"),
        Some(Osc633Event::CommandStart { nonce: None })
    );
    assert_eq!(
        parse_osc633("C;abc123"),
        Some(Osc633Event::CommandStart {
            nonce: Some("abc123".to_owned()),
        })
    );
    assert_eq!(
        parse_osc633("D;0;abc123"),
        Some(Osc633Event::CommandFinished {
            exit_code: Some(0),
            nonce: Some("abc123".to_owned()),
        })
    );
    assert_eq!(
        parse_osc633("D;130"),
        Some(Osc633Event::CommandFinished {
            exit_code: Some(130),
            nonce: None,
        })
    );
    assert_eq!(
        parse_osc633("E;echo hi"),
        Some(Osc633Event::CommandLine {
            command: "echo hi".to_owned(),
            nonce: None,
        })
    );
    assert_eq!(
        parse_osc633(r"P;Cwd=C:\Users\dev\a;b"),
        Some(Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: r"C:\Users\dev\a;b".to_owned(),
            nonce: None,
        })
    );
    assert_eq!(
        parse_osc633(r"P;Nonce=deadbeef;Cwd=C:\work\proj"),
        Some(Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: r"C:\work\proj".to_owned(),
            nonce: Some("deadbeef".to_owned()),
        })
    );
    assert_eq!(parse_osc633("P;Cwd=/bad\0path"), None);
    assert_eq!(parse_osc633("Z;unknown"), None);
}

#[test]
fn generate_nonce_produces_unique_32_hex_chars() {
    let a = generate_nonce().expect("生成 nonce 失败");
    let b = generate_nonce().expect("生成 nonce 失败");
    assert_eq!(a.len(), 32);
    assert!(a.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
    assert_ne!(a, b);
}

#[test]
fn agent_tracker_blocks_spoofed_idle_cwd_and_busy_foreground_until_matching_nonce() {
    let mut tracker = Osc633Tracker::new(TerminalRole::Agent, PathBuf::from("/workspace"), true);
    assert_eq!(tracker.command_state(), &CommandState::Idle);
    assert_eq!(tracker.cwd_trust(), CwdTrust::Verified);

    let nonce = "0123456789abcdef0123456789abcdef".to_owned();
    tracker
        .begin_agent_command("cmd_1".to_owned(), nonce.clone(), 100)
        .expect("空闲态应允许启动命令");
    assert!(tracker.dispatch_gate_active());
    assert!(
        tracker
            .begin_agent_command("cmd_2".to_owned(), "ffff".to_owned(), 101)
            .is_err(),
        "运行中严禁并发派发第二条命令"
    );

    // 派发门控期间忽略无 nonce 的伪造 C
    assert_eq!(
        tracker.apply_event(&Osc633Event::CommandStart { nonce: None }, true),
        Osc633Transition::None
    );
    assert!(tracker.dispatch_gate_active());

    // 匹配 nonce 的 633;C 解除派发静默门控
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::CommandStart {
                nonce: Some(nonce.clone()),
            },
            true
        ),
        Osc633Transition::AgentDispatchConfirmed {
            command_id: "cmd_1".to_owned(),
        }
    );
    assert!(!tracker.dispatch_gate_active());

    // 子进程伪造 A / B / 无 nonce D / 错 nonce D / 无 nonce Cwd 全被忽略
    for forged in [
        Osc633Event::PromptStart,
        Osc633Event::PromptEnd,
        Osc633Event::CommandFinished {
            exit_code: Some(0),
            nonce: None,
        },
        Osc633Event::CommandFinished {
            exit_code: Some(0),
            nonce: Some("wrong-nonce".to_owned()),
        },
        Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: "/fake/safe".to_owned(),
            nonce: None,
        },
        Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: "/fake/safe2".to_owned(),
            nonce: Some("wrong-nonce".to_owned()),
        },
    ] {
        assert_eq!(
            tracker.apply_event(&forged, true),
            Osc633Transition::None,
            "伪造事件 {forged:?} 必须被忽略"
        );
    }
    assert_eq!(tracker.cwd(), Path::new("/workspace"));
    assert!(matches!(
        tracker.command_state(),
        CommandState::Running { .. }
    ));

    // 带正确 nonce 的 Cwd 更新才采信
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::Property {
                key: "Cwd".to_owned(),
                value: "/workspace/sub".to_owned(),
                nonce: Some(nonce.clone()),
            },
            true
        ),
        Osc633Transition::CwdChanged {
            cwd: PathBuf::from("/workspace/sub"),
            trust: CwdTrust::Verified,
        }
    );
    assert_eq!(tracker.cwd(), Path::new("/workspace/sub"));

    // 匹配 nonce 但前景进程组尚未归还 shell（foreground_idle = false）时仍不得转回 Idle
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::CommandFinished {
                exit_code: Some(0),
                nonce: Some(nonce.clone()),
            },
            false
        ),
        Osc633Transition::None
    );
    assert!(matches!(
        tracker.command_state(),
        CommandState::Running { .. }
    ));

    // 匹配 nonce 且 foreground_idle = true -> 切回 Idle 并立即作废 nonce
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::CommandFinished {
                exit_code: Some(7),
                nonce: Some(nonce.clone()),
            },
            true
        ),
        Osc633Transition::AgentCommandFinished {
            command_id: "cmd_1".to_owned(),
            exit_code: 7,
        }
    );
    assert_eq!(tracker.command_state(), &CommandState::Idle);

    // 重复重放同一 nonce 不应再次触发完成
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::CommandFinished {
                exit_code: Some(0),
                nonce: Some(nonce.clone()),
            },
            true
        ),
        Osc633Transition::None
    );

    // 纵深擦除必须把历史 nonce 从文本中抹除
    assert_eq!(
        tracker.scrub_nonces(&format!("before {nonce} after")),
        "before  after"
    );
}

#[test]
fn unsupported_shell_and_alternate_screen_downgrade_cwd_trust_to_untrusted() {
    let sh_tracker = Osc633Tracker::new(TerminalRole::Agent, PathBuf::from("/w"), false);
    assert_eq!(sh_tracker.cwd_trust(), CwdTrust::Untrusted);

    let mut tracker = Osc633Tracker::new(TerminalRole::User, PathBuf::from("/w"), true);
    assert_eq!(tracker.cwd_trust(), CwdTrust::Verified);

    tracker.set_alternate_screen(true);
    assert!(tracker.alternate_screen());
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    // 备用缓冲区期间即便收到 633;P;Cwd 也不恢复 Verified
    tracker.apply_event(
        &Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: "/w/inside-tui".to_owned(),
            nonce: None,
        },
        true,
    );
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    // 离开备用缓冲区后，直到收到新的合法 633;P;Cwd 才恢复 Verified
    tracker.set_alternate_screen(false);
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    tracker.apply_event(
        &Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: "/w/after-tui".to_owned(),
            nonce: None,
        },
        true,
    );
    assert_eq!(tracker.cwd(), Path::new("/w/after-tui"));
    assert_eq!(tracker.cwd_trust(), CwdTrust::Verified);

    // 退出后拒绝再启动 Agent 命令
    let mut exited = Osc633Tracker::new(TerminalRole::Agent, PathBuf::from("/w"), true);
    exited.mark_exited(42);
    assert_eq!(
        exited.command_state(),
        &CommandState::Exited { exit_code: 42 }
    );
    assert!(
        exited
            .begin_agent_command("cmd".to_owned(), "1234".to_owned(), 1)
            .is_err()
    );
}

#[test]
fn agent_idle_and_post_alt_screen_reject_unauthenticated_cwd_and_require_prompt_nonce() {
    let pnonce = "aaaa1111bbbb2222cccc3333dddd4444".to_owned();
    let mut tracker = Osc633Tracker::new_with_prompt_nonce(
        TerminalRole::Agent,
        PathBuf::from("/outside/secret"),
        true,
        Some(pnonce.clone()),
    );

    // Idle 态下后台进程打印无 nonce 或错 nonce 的 633;P;Cwd 必须拒绝
    for forged in [
        Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: "/workspace".to_owned(),
            nonce: None,
        },
        Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: "/workspace".to_owned(),
            nonce: Some("wrongnonce".to_owned()),
        },
    ] {
        assert_eq!(tracker.apply_event(&forged, true), Osc633Transition::None);
    }
    assert_eq!(tracker.cwd(), Path::new("/outside/secret"));

    // 离开全屏 TUI 后，无 nonce Cwd 不得洗白 CwdTrust::Verified
    tracker.set_alternate_screen(true);
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);
    tracker.set_alternate_screen(false);
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::Property {
                key: "Cwd".to_owned(),
                value: "/workspace".to_owned(),
                nonce: None,
            },
            true
        ),
        Osc633Transition::None
    );
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    // 前景进程组未归还（foreground_idle = false）时即使带 prompt_nonce 也不采信
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::Property {
                key: "Cwd".to_owned(),
                value: "/workspace/real".to_owned(),
                nonce: Some(pnonce.clone()),
            },
            false
        ),
        Osc633Transition::None
    );
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    // 仅带匹配 prompt_nonce 且 foreground_idle = true 时同步目录并恢复 Verified
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::Property {
                key: "Cwd".to_owned(),
                value: "/workspace/real".to_owned(),
                nonce: Some(pnonce.clone()),
            },
            true
        ),
        Osc633Transition::CwdChanged {
            cwd: PathBuf::from("/workspace/real"),
            trust: CwdTrust::Verified,
        }
    );
    assert_eq!(tracker.cwd_trust(), CwdTrust::Verified);

    // Running 态下禁止使用 prompt_nonce 伪造 Cwd 或提前结束，必须使用本次命令单次 active_nonce
    let cmd_nonce = "99998888777766665555444433332222".to_owned();
    tracker
        .begin_agent_command("cmd_run".to_owned(), cmd_nonce, 200)
        .expect("启动命令失败");
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::Property {
                key: "Cwd".to_owned(),
                value: "/fake/pnonce".to_owned(),
                nonce: Some(pnonce.clone()),
            },
            true
        ),
        Osc633Transition::None
    );
    assert_eq!(tracker.cwd(), Path::new("/workspace/real"));
    assert_eq!(tracker.scrub_nonces(&format!("leak={pnonce}")), "leak=");

    // 长会话执行超过 64 条命令淘汰历史命令 nonce 后，会话级 prompt_nonce 仍持续被擦除
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::CommandFinished {
                exit_code: Some(0),
                nonce: Some("99998888777766665555444433332222".to_owned()),
            },
            true
        ),
        Osc633Transition::AgentCommandFinished {
            command_id: "cmd_run".to_owned(),
            exit_code: 0,
        }
    );
    for i in 0..70u32 {
        let n = format!("{i:032x}");
        tracker
            .begin_agent_command(format!("c_{i}"), n.clone(), u64::from(i))
            .expect("连续命令应可启动");
        tracker.apply_event(
            &Osc633Event::CommandFinished {
                exit_code: Some(0),
                nonce: Some(n),
            },
            true,
        );
    }
    assert_eq!(
        tracker.scrub_nonces(&format!("after70={pnonce}")),
        "after70="
    );
}

#[test]
fn early_cancel_during_dispatch_gate_and_sh_fallback_never_deadlock() {
    let pnonce = "11112222333344445555666677778888".to_owned();
    let mut tracker = Osc633Tracker::new_with_prompt_nonce(
        TerminalRole::Agent,
        PathBuf::from("/w"),
        true,
        Some(pnonce.clone()),
    );

    // 路径 A：dispatch_gate_active 期间提前取消，收到 633;C 后触发延迟 Ctrl+C，收到 633;D 后回 Idle
    let n1 = "aaaa0000bbbb1111cccc2222dddd3333".to_owned();
    tracker
        .begin_agent_command("c1".to_owned(), n1.clone(), 1)
        .expect("启动 c1 失败");
    tracker.mark_cancel_pending();
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::CommandStart {
                nonce: Some(n1.clone()),
            },
            true
        ),
        Osc633Transition::AgentDispatchConfirmed {
            command_id: "c1".to_owned(),
        }
    );
    assert!(tracker.take_pending_cancel());
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::CommandFinished {
                exit_code: Some(130),
                nonce: Some(n1),
            },
            true
        ),
        Osc633Transition::AgentCommandFinished {
            command_id: "c1".to_owned(),
            exit_code: 130,
        }
    );
    assert_eq!(tracker.command_state(), &CommandState::Idle);

    // 路径 B：派发命令行被行编辑层丢弃未进入 __zach_exec，重绘认证提示符 Cwd 时自动解除门控回 Idle
    let n2 = "eeee0000ffff11110000222233334444".to_owned();
    tracker
        .begin_agent_command("c2".to_owned(), n2, 2)
        .expect("启动 c2 失败");
    tracker.mark_cancel_pending();
    assert_eq!(
        tracker.apply_event(
            &Osc633Event::Property {
                key: "Cwd".to_owned(),
                value: "/w".to_owned(),
                nonce: Some(pnonce),
            },
            true
        ),
        Osc633Transition::AgentCommandFinished {
            command_id: "c2".to_owned(),
            exit_code: 130,
        }
    );
    assert!(!tracker.dispatch_gate_active());
    assert_eq!(tracker.command_state(), &CommandState::Idle);

    // 路径 C：/bin/sh 降级（osc633_supported == false）通过内联 nonce 正常完成，同时 cwd_trust 恒为 Untrusted
    let mut sh_tracker = Osc633Tracker::new(TerminalRole::Agent, PathBuf::from("/w"), false);
    let n3 = "1234567890abcdef1234567890abcdef".to_owned();
    sh_tracker
        .begin_agent_command("sh1".to_owned(), n3.clone(), 3)
        .expect("sh 启动失败");
    assert_eq!(
        sh_tracker.apply_event(
            &Osc633Event::CommandStart {
                nonce: Some(n3.clone()),
            },
            true
        ),
        Osc633Transition::AgentDispatchConfirmed {
            command_id: "sh1".to_owned(),
        }
    );
    assert!(!sh_tracker.dispatch_gate_active());
    assert_eq!(
        sh_tracker.apply_event(
            &Osc633Event::CommandFinished {
                exit_code: Some(5),
                nonce: Some(n3),
            },
            true
        ),
        Osc633Transition::AgentCommandFinished {
            command_id: "sh1".to_owned(),
            exit_code: 5,
        }
    );
    assert_eq!(sh_tracker.cwd_trust(), CwdTrust::Untrusted);
}
