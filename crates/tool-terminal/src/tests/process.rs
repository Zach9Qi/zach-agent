#![cfg(test)]

use std::sync::Arc;

use agent_core::ToolCapability;
use terminal_pty::PtyManager;

use crate::{
    MAX_COMMAND_UTF16_UNITS, TOOL_TERMINALS, builtin_terminal_aux_tools, check_command_length,
};

#[test]
fn command_length_limit_counts_utf16_units() {
    assert!(check_command_length(&"a".repeat(MAX_COMMAND_UTF16_UNITS)).is_ok());
    let err = check_command_length(&"a".repeat(MAX_COMMAND_UTF16_UNITS + 1))
        .expect_err("超长命令必须被拒绝");
    assert!(err.contains("命令过长"));
    assert!(check_command_length(&"中".repeat(MAX_COMMAND_UTF16_UNITS)).is_ok());
    assert!(check_command_length(&"\u{1F600}".repeat(MAX_COMMAND_UTF16_UNITS / 2 + 1)).is_err());
}

#[test]
fn builtin_terminal_aux_tools_expose_read_only_terminals_tool() {
    let pty = Arc::new(PtyManager::new());
    let tools = builtin_terminal_aux_tools(pty);
    let names: Vec<String> = tools.iter().map(|t| t.definition().name).collect();
    assert_eq!(names, vec![TOOL_TERMINALS]);
    assert_eq!(tools[0].capability(), ToolCapability::ReadOnly);
    assert!(tools[0].definition().description.is_ascii());
    assert_eq!(
        tools[0].definition().input_schema["additionalProperties"],
        serde_json::json!(false)
    );
}
