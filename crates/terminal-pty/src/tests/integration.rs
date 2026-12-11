use crate::integration::{GIT_BASH_COMMAND_ENV, build_ephemeral_launch_plan, build_launch_plan};
use crate::shell::{ResolvedShell, ShellKind};

#[test]
fn user_launch_plans_cover_five_shells_and_clean_temp_dirs_on_drop() {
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
        let user = build_launch_plan(&shell).expect("构造人类交互终端启动计划失败");
        assert!(user.osc633_supported, "{kind:?} 必须支持 OSC 633");

        match kind {
            ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
                assert!(!user.args.iter().any(|a| a == "-NoProfile"));
                assert!(user.args.iter().any(|a| a == "-NoExit"));
                assert!(user.temp_dir.is_none());
            }
            ShellKind::GitBash | ShellKind::Bash => {
                assert!(user.args.iter().any(|a| a == "--rcfile"));
                let user_dir = user
                    .temp_dir
                    .as_ref()
                    .expect("Bash 交互终端需要临时初始化脚本目录")
                    .path()
                    .to_path_buf();
                let user_rc =
                    std::fs::read_to_string(user_dir.join("init.sh")).expect("读取 user init.sh");
                assert!(
                    user_rc.contains(".bashrc"),
                    "交互终端必须加载用户 ~/.bashrc"
                );
                drop(user);
                assert!(!user_dir.exists(), "TempInitDir Drop 后须清理临时目录");
            }
            ShellKind::Zsh => {
                assert!(
                    user.extra_env
                        .iter()
                        .any(|(k, _)| k.to_string_lossy() == "ZDOTDIR")
                );
                let user_dir = user
                    .temp_dir
                    .as_ref()
                    .expect("Zsh 交互终端需要临时 ZDOTDIR")
                    .path()
                    .to_path_buf();
                let user_rc =
                    std::fs::read_to_string(user_dir.join(".zshrc")).expect("读取 user .zshrc");
                assert!(user_rc.contains(".zshrc"), "User zsh 必须加载原用户 .zshrc");
                drop(user);
                assert!(!user_dir.exists());
            }
            ShellKind::Sh => {}
        }
    }

    let sh = ResolvedShell::new(ShellKind::Sh, "/bin/sh");
    let sh_plan = build_launch_plan(&sh).expect("sh 启动计划失败");
    assert!(!sh_plan.osc633_supported);
}

#[test]
fn ephemeral_launch_plans_use_zero_temp_files_and_preserve_syntax_semantics() {
    for kind in [
        ShellKind::Pwsh,
        ShellKind::WindowsPowerShell,
        ShellKind::GitBash,
        ShellKind::Bash,
        ShellKind::Zsh,
        ShellKind::Sh,
    ] {
        let plan = build_ephemeral_launch_plan(kind, "echo 'a \"b\"'\necho 中文");
        assert!(!plan.args.is_empty(), "{kind:?} 必须返回启动参数");
        match kind {
            ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
                assert!(plan.args.iter().any(|a| a == "-NoProfile"));
                assert!(plan.args.iter().any(|a| a == "-EncodedCommand"));
                assert!(!plan.args.iter().any(|a| a == "-NoExit"));
                assert!(plan.extra_env.is_empty());
            }
            ShellKind::GitBash => {
                assert!(plan.args.iter().any(|a| a == "--noprofile"));
                assert!(plan.args.iter().any(|a| a == "--norc"));
                assert!(plan.extra_env.iter().any(|(k, v)| {
                    k.to_string_lossy() == GIT_BASH_COMMAND_ENV
                        && v.to_string_lossy() == "echo 'a \"b\"'\necho 中文"
                }));
            }
            ShellKind::Bash => {
                assert_eq!(plan.args[..3], ["--noprofile", "--norc", "-c"]);
                assert_eq!(plan.args[3], "echo 'a \"b\"'\necho 中文");
            }
            ShellKind::Zsh => {
                assert_eq!(plan.args[..2], ["-f", "-c"]);
                assert_eq!(plan.args[2], "echo 'a \"b\"'\necho 中文");
            }
            ShellKind::Sh => {
                assert_eq!(plan.args[0], "-c");
                assert_eq!(plan.args[1], "echo 'a \"b\"'\necho 中文");
            }
        }
    }
}
