#![cfg(test)]

use std::sync::Arc;

use agent_core::SessionAlwaysScope;
use terminal_pty::PtyManager;

use crate::{
    MAX_COMMAND_UTF16_UNITS, TERMINAL_TOOL_NAME, TOOL_TERMINAL_LIST, TOOL_TERMINAL_READ,
    builtin_terminal_aux_metadata, builtin_terminal_aux_tools, builtin_terminal_tool_metadata,
    check_command_length,
};

#[test]
fn command_length_limit_counts_utf16_units() {
    assert!(check_command_length(&"a".repeat(MAX_COMMAND_UTF16_UNITS)).is_ok());
    let err = check_command_length(&"a".repeat(MAX_COMMAND_UTF16_UNITS + 1))
        .expect_err("超长命令必须被拒绝");
    assert!(err.contains("命令过长"));
    // 中文字符各占 1 个 UTF-16 码元，补充平面字符占 2 个。
    assert!(check_command_length(&"中".repeat(MAX_COMMAND_UTF16_UNITS)).is_ok());
    assert!(check_command_length(&"\u{1F600}".repeat(MAX_COMMAND_UTF16_UNITS / 2 + 1)).is_err());
}

#[test]
fn builtin_terminal_metadata_exposes_exact_three_tools_with_expected_scopes() {
    let all = builtin_terminal_tool_metadata();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].0, TERMINAL_TOOL_NAME);
    assert_eq!(all[0].1.session_always, SessionAlwaysScope::CommandPrefix);

    let aux = builtin_terminal_aux_metadata();
    assert_eq!(aux.len(), 2);
    assert_eq!(aux[0].0, TOOL_TERMINAL_LIST);
    assert_eq!(aux[0].1.session_always, SessionAlwaysScope::ToolName);
    assert_eq!(aux[1].0, TOOL_TERMINAL_READ);
    assert_eq!(aux[1].1.session_always, SessionAlwaysScope::ToolName);

    let pty = Arc::new(PtyManager::new());
    let tools = builtin_terminal_aux_tools(pty);
    let names: Vec<String> = tools.iter().map(|t| t.definition().name).collect();
    assert_eq!(names, vec![TOOL_TERMINAL_LIST, TOOL_TERMINAL_READ]);
    assert!(tools.iter().all(|t| t.policy_metadata().declared));
}
