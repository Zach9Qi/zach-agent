//! `tool-terminal` 单测 shell 夹具与 `terminal-pty::shell` 语法/解析协同校验。

use command_guard::ShellSyntax;
use terminal_pty::shell::{
    ResolvedShell, ShellKind, ShellKindSyntax, ShellPreference, resolve_shell_from_options,
};

use super::test_shell;

#[test]
fn tool_terminal_test_shell_fixture_aligns_with_terminal_pty_resolvers() {
    let fixture = test_shell();
    assert!(!fixture.path.as_os_str().is_empty());
    assert_eq!(ShellKind::Pwsh.syntax(), ShellSyntax::PowerShell);
    assert_eq!(ShellKind::GitBash.syntax(), ShellSyntax::Posix);

    let res = resolve_shell_from_options(ShellPreference::Auto, false, &[]);
    assert_eq!(
        res.resolved,
        Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh"))
    );
    assert!(!res.selected_unavailable);
}
