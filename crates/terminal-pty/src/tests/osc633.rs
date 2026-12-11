use std::path::{Path, PathBuf};

use crate::osc633::{
    CommandState, CwdTrust, Osc633Event, Osc633Tracker, Osc633Transition, generate_nonce,
    parse_osc633,
};

#[test]
fn parse_osc633_handles_standard_records_and_rejects_control_chars() {
    assert_eq!(parse_osc633("A"), Some(Osc633Event::PromptStart));
    assert_eq!(parse_osc633("B"), Some(Osc633Event::PromptEnd));
    assert_eq!(parse_osc633("C"), Some(Osc633Event::CommandStart));
    assert_eq!(
        parse_osc633("D;130"),
        Some(Osc633Event::CommandFinished {
            exit_code: Some(130),
        })
    );
    assert_eq!(
        parse_osc633("D"),
        Some(Osc633Event::CommandFinished { exit_code: None })
    );
    assert_eq!(
        parse_osc633("E;echo hi"),
        Some(Osc633Event::CommandLine {
            command: "echo hi".to_owned(),
        })
    );
    assert_eq!(
        parse_osc633(r"P;Cwd=C:\Users\dev\a;b"),
        Some(Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: r"C:\Users\dev\a;b".to_owned(),
        })
    );
    assert_eq!(parse_osc633("P;Cwd=/bad\0path"), None);
    assert_eq!(parse_osc633("Z;unknown"), None);
}

#[test]
fn generate_nonce_produces_unique_32_hex_chars() {
    let a = generate_nonce().expect("生成随机标识失败");
    let b = generate_nonce().expect("生成随机标识失败");
    assert_eq!(a.len(), 32);
    assert!(a.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
    assert_ne!(a, b);
}

#[test]
fn user_tracker_tracks_running_state_cwd_and_alternate_screen_trust() {
    let sh_tracker = Osc633Tracker::new(PathBuf::from("/w"), false);
    assert_eq!(sh_tracker.cwd_trust(), CwdTrust::Untrusted);

    let mut tracker = Osc633Tracker::new(PathBuf::from("/w"), true);
    assert_eq!(tracker.command_state(), &CommandState::Idle);
    assert_eq!(tracker.cwd_trust(), CwdTrust::Verified);

    assert_eq!(
        tracker.apply_event(&Osc633Event::CommandStart),
        Osc633Transition::StateChanged
    );
    assert!(matches!(
        tracker.command_state(),
        CommandState::Running { .. }
    ));

    assert_eq!(
        tracker.apply_event(&Osc633Event::CommandFinished { exit_code: Some(0) }),
        Osc633Transition::StateChanged
    );
    assert_eq!(tracker.command_state(), &CommandState::Idle);

    tracker.set_alternate_screen(true);
    assert!(tracker.alternate_screen());
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    // 备用缓冲区期间即便收到 633;P;Cwd 也不恢复 Verified
    tracker.apply_event(&Osc633Event::Property {
        key: "Cwd".to_owned(),
        value: "/w/inside-tui".to_owned(),
    });
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    // 离开备用缓冲区后，直到收到新的 633;P;Cwd 才恢复 Verified
    tracker.set_alternate_screen(false);
    assert_eq!(tracker.cwd_trust(), CwdTrust::Untrusted);

    assert_eq!(
        tracker.apply_event(&Osc633Event::Property {
            key: "Cwd".to_owned(),
            value: "/w/after-tui".to_owned(),
        }),
        Osc633Transition::CwdChanged {
            cwd: PathBuf::from("/w/after-tui"),
            trust: CwdTrust::Verified,
        }
    );
    assert_eq!(tracker.cwd(), Path::new("/w/after-tui"));
    assert_eq!(tracker.cwd_trust(), CwdTrust::Verified);

    tracker.mark_exited(42);
    assert_eq!(
        tracker.command_state(),
        &CommandState::Exited { exit_code: 42 }
    );
    assert_eq!(
        tracker.apply_event(&Osc633Event::CommandStart),
        Osc633Transition::None
    );
}
