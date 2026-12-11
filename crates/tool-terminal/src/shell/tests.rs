//! `tool-terminal::shell` 薄重导出契约验证（完整探测与回退矩阵已下沉至 `crates/terminal-pty/src/shell/tests.rs`）。

use command_guard::ShellSyntax;

use super::{ResolvedShell, ShellKind, ShellPreference, resolve_shell_from_options};

#[test]
fn tool_terminal_reexports_terminal_pty_shell_types_and_resolvers() {
    assert_eq!(ShellKind::Pwsh.syntax(), ShellSyntax::PowerShell);
    assert_eq!(ShellKind::GitBash.syntax(), ShellSyntax::Posix);

    let res = resolve_shell_from_options(ShellPreference::Auto, false, &[]);
    assert_eq!(
        res.resolved,
        Some(ResolvedShell::new(ShellKind::Sh, "/bin/sh"))
    );
    assert!(!res.selected_unavailable);
}
