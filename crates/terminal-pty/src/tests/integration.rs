use crate::env::TerminalRole;
use crate::integration::{build_launch_plan, format_agent_dispatch_line};
use crate::shell::{ResolvedShell, ShellKind};

#[test]
fn launch_plans_cover_five_shells_for_agent_and_user_roles_with_clean_temp_cleanup() {
    let cases = [
        (ShellKind::Pwsh, r"C:\Program Files\PowerShell\7\pwsh.exe"),
        (
            ShellKind::WindowsPowerShell,
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        ),
        (ShellKind::GitBash, r"C:\Program Files\Git\bin\bash.exe"),
        (ShellKind::Bash, "/bin/bash"),
        (ShellKind::Zsh, "/bin/zsh"),
    ];

    for (kind, path) in cases {
        let shell = ResolvedShell::new(kind, path);

        let agent =
            build_launch_plan(TerminalRole::Agent, &shell).expect("构造 Agent 启动计划失败");
        assert!(agent.osc633_supported, "{kind:?} 必须支持 OSC 633");
        assert!(!agent.args.is_empty(), "{kind:?} Agent 必须携带初始化参数");

        let user = build_launch_plan(TerminalRole::User, &shell).expect("构造 User 启动计划失败");
        assert!(user.osc633_supported, "{kind:?} User 必须支持 OSC 633");

        match kind {
            ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
                assert!(agent.args.iter().any(|a| a == "-NoProfile"));
                assert!(agent.args.iter().any(|a| a == "-NoExit"));
                assert!(!user.args.iter().any(|a| a == "-NoProfile"));
                assert!(user.args.iter().any(|a| a == "-NoExit"));
            }
            ShellKind::GitBash | ShellKind::Bash => {
                assert!(agent.args.iter().any(|a| a == "--rcfile"));
                assert!(user.args.iter().any(|a| a == "--rcfile"));
                let agent_dir = agent
                    .temp_dir
                    .as_ref()
                    .expect("Bash Agent 需要临时初始化脚本目录")
                    .path()
                    .to_path_buf();
                let rc = std::fs::read_to_string(agent_dir.join("init.sh")).expect("读取 init.sh");
                assert!(rc.contains("633;C;"));
                assert!(rc.contains("633;D;"));
                assert!(rc.contains("633;P;Nonce="));
                assert!(rc.contains("unset __zach_nonce"));
                assert!(
                    !rc.contains("export __zach_nonce"),
                    "nonce 严禁导出为环境变量"
                );
                assert!(rc.contains("➜"), "Agent 提示符须使用 Oh My Zsh 风格箭头");

                let user_dir = user
                    .temp_dir
                    .as_ref()
                    .expect("Bash User 需要临时初始化脚本目录")
                    .path()
                    .to_path_buf();
                let user_rc =
                    std::fs::read_to_string(user_dir.join("init.sh")).expect("读取 user init.sh");
                assert!(
                    user_rc.contains(".bashrc"),
                    "User 终端必须加载用户 ~/.bashrc"
                );
                drop(agent);
                drop(user);
                assert!(!agent_dir.exists(), "TempInitDir Drop 后须清理临时目录");
                assert!(!user_dir.exists(), "TempInitDir Drop 后须清理临时目录");
            }
            ShellKind::Zsh => {
                assert!(
                    agent
                        .extra_env
                        .iter()
                        .any(|(k, _)| k.to_string_lossy() == "ZDOTDIR")
                );
                let agent_dir = agent
                    .temp_dir
                    .as_ref()
                    .expect("Zsh Agent 需要临时 ZDOTDIR")
                    .path()
                    .to_path_buf();
                let rc = std::fs::read_to_string(agent_dir.join(".zshrc")).expect("读取 .zshrc");
                assert!(rc.contains("633;C;"));
                assert!(rc.contains("633;D;"));
                assert!(rc.contains("unset __zach_nonce"));
                assert!(!rc.contains("export __zach_nonce"));
                assert!(rc.contains("➜"));
                let user_dir = user
                    .temp_dir
                    .as_ref()
                    .expect("Zsh User 需要临时 ZDOTDIR")
                    .path()
                    .to_path_buf();
                let user_rc =
                    std::fs::read_to_string(user_dir.join(".zshrc")).expect("读取 user .zshrc");
                assert!(user_rc.contains(".zshrc"), "User zsh 必须加载原用户 .zshrc");
                drop(agent);
                drop(user);
                assert!(!agent_dir.exists());
                assert!(!user_dir.exists());
            }
            ShellKind::Sh => {}
        }
    }

    let sh = ResolvedShell::new(ShellKind::Sh, "/bin/sh");
    let sh_plan = build_launch_plan(TerminalRole::Agent, &sh).expect("sh 启动计划失败");
    assert!(!sh_plan.osc633_supported);
}

#[test]
fn agent_dispatch_line_is_single_line_and_safe_for_quotes_and_newlines() {
    for kind in [
        ShellKind::Pwsh,
        ShellKind::WindowsPowerShell,
        ShellKind::GitBash,
        ShellKind::Bash,
        ShellKind::Zsh,
    ] {
        let line =
            format_agent_dispatch_line(kind, "echo 'a \"b\"'\necho 中文", "0123456789abcdef");
        assert!(
            line.ends_with('\r'),
            "{kind:?} 派发行应以 \\r 结尾：{line:?}"
        );
        let body = line.trim_end_matches('\r');
        assert!(!body.contains('\n'), "{kind:?} 派发行必须为单行：{body:?}");
        assert!(body.contains("0123456789abcdef"));
        if matches!(kind, ShellKind::Pwsh | ShellKind::WindowsPowerShell) {
            assert!(
                body.starts_with(". __zach_exec "),
                "PowerShell 必须使用点源保留全局持久作用域：{body:?}"
            );
        } else {
            assert!(body.starts_with("__zach_exec "));
        }
    }
}
