//! 跨平台重定向/通配符/引号分歧词法复检与 ADR-0012 第 4 节受控安全前缀白名单。

use crate::SimpleCommand;

/// 受控终端“始终允许”安全前缀白名单（严格限定，绝不扩展为宽泛通配规则）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SafeCommandPrefix {
    GitStatus,
    GitDiff,
    GitLog,
    CargoCheck,
    CargoTest,
    CargoClippy,
    CargoFmtCheck,
    BunTest,
    BunRunLint,
    BunRunTypecheck,
}

fn is_windows_shell_meta(ch: char) -> bool {
    matches!(
        ch,
        '&' | '|'
            | ';'
            | '"'
            | '\''
            | '>'
            | '<'
            | '('
            | ')'
            | '{'
            | '}'
            | '*'
            | '?'
            | '['
            | ']'
            | '$'
            | '`'
            | '^'
            | '%'
            | '!'
    )
}

/// 按目标平台词法检查原始命令或简单命令是否包含未加引号的重定向、通配符、命令组、命令替换
/// 或与 `CommandAnalyzer`（POSIX 语义）存在分歧的引号/转义语法。
///
/// 安全取舍：
/// - 引号外遇到 `>`、`<`、`*`、`?`、`[`、`]`、`(`、`)`、`{`、`}`、`` ` ``、`\n`、`\r` 或 `$(`
///   一律判不安全，不因前导 `\` 放行；
/// - 引号外遇到 `\"` 或 `\'` 在双平台一律判不安全，避免 POSIX 与词法器在转义引号处失步；
/// - 双引号内遇到 `` ` ``、`$(`、`\n`、`\r` 一律判不安全；
/// - 当 `is_windows` 为真（`cmd.exe /D /S /C` 执行语义）时：
///   - `cmd.exe` 不识别单引号 `'` 为定界符，引号外遇到 `'` 直接判不安全（拦截 `git status 'x & whoami'`）；
///   - `cmd.exe` 将 `^` 视为转义符，引号外遇到 `^` 直接判不安全；
///   - `cmd.exe` 不将 `\` 视为转义符，引号外遇到 `\` 后跟 Shell 元字符（如 `\&`/`\|`/`\;`/`\"`）直接判不安全；
///   - 双引号内不跳过 `\`，遇到 `\"` 直接判不安全（拦截 `git status "a\" > .env "` 与 `"a\" & whoami "`）。
#[must_use]
pub fn has_unquoted_redirection_or_wildcard_for(raw: &str, is_windows: bool) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else if matches!(ch, '\n' | '\r') {
                return true;
            }
            i += 1;
            continue;
        }
        if in_double {
            if matches!(ch, '\n' | '\r') {
                return true;
            }
            if is_windows {
                // cmd.exe 不识别 \" 转义，反斜杠紧邻双引号会与 POSIX CommandAnalyzer 产生闭合分歧。
                if ch == '\\' && chars.get(i + 1) == Some(&'"') {
                    return true;
                }
            } else if ch == '\\' && matches!(chars.get(i + 1), Some('\\' | '"')) {
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '`' || (ch == '$' && chars.get(i + 1) == Some(&'(')) {
                return true;
            }
            i += 1;
            continue;
        }

        // --- 引号外 ---
        if ch == '\\' {
            if let Some(&next) = chars.get(i + 1) {
                if matches!(next, '"' | '\'') || (is_windows && is_windows_shell_meta(next)) {
                    return true;
                }
            } else {
                return true;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' => {
                if is_windows {
                    return true;
                }
                in_single = true;
            }
            '"' => in_double = true,
            '^' if is_windows => return true,
            '>' | '<' | '*' | '?' | '[' | ']' | '(' | ')' | '{' | '}' | '`' | '\n' | '\r' => {
                return true;
            }
            '$' if chars.get(i + 1) == Some(&'(') => return true,
            _ => {}
        }
        i += 1;
    }

    in_single || in_double
}

/// 按当前宿主平台词法检查命令是否包含不安全的重定向、通配符、命令组或引号/转义语法。
#[must_use]
pub fn has_unquoted_redirection_or_wildcard(raw: &str) -> bool {
    has_unquoted_redirection_or_wildcard_for(raw, cfg!(windows))
}

fn starts_with_bare_program(raw: &str, prog: &str) -> bool {
    let trimmed = raw.trim_start();
    match trimmed.strip_prefix(prog) {
        Some(rest) => rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace),
        None => false,
    }
}

fn is_flag_or_value(arg: &str, flag: &str) -> bool {
    arg == flag || arg.starts_with(&format!("{flag}="))
}

fn has_forbidden_cargo_arg(args: &[String]) -> bool {
    args.iter()
        .any(|arg| is_flag_or_value(arg, "--manifest-path") || is_flag_or_value(arg, "--config"))
}

fn has_forbidden_bun_arg(args: &[String]) -> bool {
    args.iter().any(|arg| {
        is_flag_or_value(arg, "--cwd")
            || is_flag_or_value(arg, "--preload")
            || arg == "-r"
            || is_flag_or_value(arg, "--config")
            || arg == "-c"
    })
}

/// 按指定平台词法规则将单条简单命令分类到 ADR-0012 第 4 节受控安全前缀白名单；
/// 任何未加引号重定向/通配符/命令组、跨平台引号分歧、禁用参数、包装器/环境变量前缀或白名单外命令均返回 `None`。
#[must_use]
pub fn classify_safe_command_prefix_for(
    cmd: &SimpleCommand,
    is_windows: bool,
) -> Option<SafeCommandPrefix> {
    if has_unquoted_redirection_or_wildcard_for(&cmd.raw, is_windows) {
        return None;
    }
    let first = cmd.tokens.first()?.as_str();
    let second = cmd.tokens.get(1)?.as_str();
    if !starts_with_bare_program(&cmd.raw, first) {
        return None;
    }

    match (first, second) {
        ("git", "status") => {
            if cmd.tokens[2..]
                .iter()
                .any(|arg| is_flag_or_value(arg, "--output"))
            {
                return None;
            }
            Some(SafeCommandPrefix::GitStatus)
        }
        ("git", "diff") => {
            let args = &cmd.tokens[2..];
            if args.iter().any(|arg| {
                arg == "--no-index" || arg == "--ext-diff" || is_flag_or_value(arg, "--output")
            }) {
                return None;
            }
            Some(SafeCommandPrefix::GitDiff)
        }
        ("git", "log") => {
            let args = &cmd.tokens[2..];
            if args
                .iter()
                .any(|arg| is_flag_or_value(arg, "--output") || arg == "--ext-diff")
            {
                return None;
            }
            Some(SafeCommandPrefix::GitLog)
        }
        ("cargo", "check") => {
            if has_forbidden_cargo_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::CargoCheck)
        }
        ("cargo", "test") => {
            if has_forbidden_cargo_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::CargoTest)
        }
        ("cargo", "clippy") => {
            if has_forbidden_cargo_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::CargoClippy)
        }
        ("cargo", "fmt") => {
            let args = &cmd.tokens[2..];
            if !args.iter().any(|arg| arg == "--check") {
                return None;
            }
            if has_forbidden_cargo_arg(args)
                || args.iter().any(|arg| {
                    is_flag_or_value(arg, "--config-path") || is_flag_or_value(arg, "--emit")
                })
            {
                return None;
            }
            Some(SafeCommandPrefix::CargoFmtCheck)
        }
        ("bun", "test") => {
            if has_forbidden_bun_arg(&cmd.tokens[2..]) {
                return None;
            }
            Some(SafeCommandPrefix::BunTest)
        }
        ("bun", "run") => {
            let script = cmd.tokens.get(2)?.as_str();
            let rest = &cmd.tokens[3..];
            if has_forbidden_bun_arg(rest) {
                return None;
            }
            match script {
                "lint" => Some(SafeCommandPrefix::BunRunLint),
                "typecheck" => Some(SafeCommandPrefix::BunRunTypecheck),
                _ => None,
            }
        }
        _ => None,
    }
}

/// 按当前宿主平台将单条简单命令分类到受控安全前缀白名单。
#[must_use]
pub fn classify_safe_command_prefix(cmd: &SimpleCommand) -> Option<SafeCommandPrefix> {
    classify_safe_command_prefix_for(cmd, cfg!(windows))
}

#[cfg(test)]
mod tests {
    use crate::CommandAnalyzer;

    use super::{
        SafeCommandPrefix, classify_safe_command_prefix, classify_safe_command_prefix_for,
        has_unquoted_redirection_or_wildcard, has_unquoted_redirection_or_wildcard_for,
    };

    fn classify_single(cmd_str: &str) -> Option<SafeCommandPrefix> {
        let analyzer = CommandAnalyzer::new(true);
        let analysis = analyzer.analyze(cmd_str);
        assert_eq!(
            analysis.simple_commands.len(),
            1,
            "单命令用例应拆出 1 条简单命令：{cmd_str}"
        );
        classify_safe_command_prefix(&analysis.simple_commands[0])
    }

    #[test]
    fn safe_prefix_classifier_covers_whitelist_and_rejects_bypass_vectors() {
        assert_eq!(
            classify_single("git status"),
            Some(SafeCommandPrefix::GitStatus)
        );
        assert_eq!(
            classify_single("git status --short"),
            Some(SafeCommandPrefix::GitStatus)
        );
        assert_eq!(
            classify_single("git diff src/lib.rs"),
            Some(SafeCommandPrefix::GitDiff)
        );
        assert_eq!(
            classify_single("git log -n 5 --oneline"),
            Some(SafeCommandPrefix::GitLog)
        );
        assert_eq!(
            classify_single("cargo check --workspace"),
            Some(SafeCommandPrefix::CargoCheck)
        );
        assert_eq!(
            classify_single("cargo test -p agent-core"),
            Some(SafeCommandPrefix::CargoTest)
        );
        assert_eq!(
            classify_single("cargo clippy --workspace --all-targets -- -D warnings"),
            Some(SafeCommandPrefix::CargoClippy)
        );
        assert_eq!(
            classify_single("cargo fmt --check"),
            Some(SafeCommandPrefix::CargoFmtCheck)
        );
        assert_eq!(
            classify_single("cargo fmt --all -- --check"),
            Some(SafeCommandPrefix::CargoFmtCheck)
        );
        assert_eq!(
            classify_single("bun test src/test/design-tokens.test.ts"),
            Some(SafeCommandPrefix::BunTest)
        );
        assert_eq!(
            classify_single("bun run lint"),
            Some(SafeCommandPrefix::BunRunLint)
        );
        assert_eq!(
            classify_single("bun run typecheck"),
            Some(SafeCommandPrefix::BunRunTypecheck)
        );

        for rejected in [
            "git status > .env",
            "git status >> .env",
            "git status 2>.env",
            "git diff /*",
            "git diff --no-index /etc/passwd /dev/null",
            "git diff --ext-diff",
            "git diff --output=.env",
            "git -c core.pager=evil status",
            "env git status",
            "cargo test --manifest-path=../evil/Cargo.toml",
            "cargo check --config build.rustc-wrapper=evil",
            "cargo fmt",
            "bun run build",
            "bun test --preload evil.js",
            "cat README.md",
        ] {
            assert_eq!(
                classify_single(rejected),
                None,
                "命令 `{rejected}` 不得落入安全前缀白名单"
            );
        }

        // 跨平台词法差异覆盖（在 Unix 与 Windows CI 均生效）
        let analyzer = CommandAnalyzer::new(true);
        let win_single_quote = analyzer.analyze("git status 'x & whoami'");
        assert_eq!(
            classify_safe_command_prefix_for(&win_single_quote.simple_commands[0], true),
            None
        );
        assert!(has_unquoted_redirection_or_wildcard_for(
            r#"git status "a\" > .env ""#,
            true
        ));
        assert!(has_unquoted_redirection_or_wildcard("git status > .env"));
        assert!(!has_unquoted_redirection_or_wildcard(
            "git log --grep=\"hello world\""
        ));
    }
}
