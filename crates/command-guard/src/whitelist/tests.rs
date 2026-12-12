//! 安全前缀白名单与按 shell 语法复检的单测（POSIX 既有矩阵、PowerShell 正例/绕过串与性质测试）。

use crate::CommandAnalyzer;

use super::{
    SafeCommandPrefix, ShellSyntax, classify_safe_command_prefix_for,
    has_unquoted_redirection_or_wildcard_for,
};

fn classify_single(cmd_str: &str, syntax: ShellSyntax) -> Option<SafeCommandPrefix> {
    let analysis = CommandAnalyzer::new(true).analyze(cmd_str);
    assert_eq!(
        analysis.simple_commands.len(),
        1,
        "单命令用例应拆出 1 条简单命令：{cmd_str}"
    );
    classify_safe_command_prefix_for(&analysis.simple_commands[0], syntax)
}

/// 与宿主授权路径一致：整条原始命令先过语法复检，再要求每条简单命令都落入白名单。
fn grants_prefix(raw: &str, syntax: ShellSyntax) -> bool {
    if has_unquoted_redirection_or_wildcard_for(raw, syntax) {
        return false;
    }
    let analysis = CommandAnalyzer::new(true).analyze(raw);
    !analysis.simple_commands.is_empty()
        && analysis
            .simple_commands
            .iter()
            .all(|cmd| classify_safe_command_prefix_for(cmd, syntax).is_some())
}

#[test]
fn safe_prefix_classifier_covers_whitelist_and_rejects_bypass_vectors() {
    let posix = ShellSyntax::Posix;
    for (cmd, expected) in [
        ("git status", SafeCommandPrefix::GitStatus),
        ("git status --short", SafeCommandPrefix::GitStatus),
        ("git diff src/lib.rs", SafeCommandPrefix::GitDiff),
        ("git log -n 5 --oneline", SafeCommandPrefix::GitLog),
        ("cargo check --workspace", SafeCommandPrefix::CargoCheck),
        ("cargo test -p agent-core", SafeCommandPrefix::CargoTest),
        (
            "cargo clippy --workspace --all-targets -- -D warnings",
            SafeCommandPrefix::CargoClippy,
        ),
        ("cargo fmt --check", SafeCommandPrefix::CargoFmtCheck),
        (
            "cargo fmt --all -- --check",
            SafeCommandPrefix::CargoFmtCheck,
        ),
        (
            "bun test src/test/design-tokens.test.ts",
            SafeCommandPrefix::BunTest,
        ),
        ("bun run lint", SafeCommandPrefix::BunRunLint),
        ("bun run typecheck", SafeCommandPrefix::BunRunTypecheck),
    ] {
        assert_eq!(classify_single(cmd, posix), Some(expected), "{cmd}");
    }

    for rejected in [
        "git status > .env",
        "git status >> .env",
        "git status 2>.env",
        "git status 1>.env",
        "git status <.env",
        "git status &>.env",
        "git status >&2",
        r"git status \> .env",
        "git diff /*",
        "git diff src/*.rs",
        "git diff src/lib.?s",
        "git diff --no-index /etc/passwd /dev/null",
        "git diff --ext-diff",
        "git diff --output=.env",
        "git diff --output .env",
        "git log --output=.env",
        "git log --output .env",
        "git -c core.pager=evil status",
        "git -C /etc status",
        "GIT_EXTERNAL_DIFF=evil git diff",
        "env git status",
        "cargo test --manifest-path=../evil/Cargo.toml",
        "cargo test --manifest-path ../evil/Cargo.toml",
        "cargo check --config build.rustc-wrapper=evil",
        "cargo clippy --config=net.offline=false",
        "cargo fmt",
        "cargo fmt --all",
        "cargo fmt --check --manifest-path=../other/Cargo.toml",
        "cargo fmt --check --emit=files",
        "bun run build",
        "bun run dev",
        "bun test --preload evil.js",
        "bun test --cwd /etc",
        "cat README.md",
        "ls -la",
        "rg secret",
        "git branch",
        "rm foo.txt",
    ] {
        assert_eq!(
            classify_single(rejected, posix),
            None,
            "命令 `{rejected}` 不得落入安全前缀白名单"
        );
    }

    assert!(has_unquoted_redirection_or_wildcard_for(
        "git status > .env",
        posix
    ));
    assert!(!has_unquoted_redirection_or_wildcard_for(
        "git log --grep=\"hello world\"",
        posix
    ));
}

/// ADR-0022 第 4 节 / T-067 A1 正例 P1～P9。
const POWERSHELL_POSITIVES: [(&str, SafeCommandPrefix); 9] = [
    ("git status --short", SafeCommandPrefix::GitStatus),
    (r"git diff src\lib.rs", SafeCommandPrefix::GitDiff),
    ("git log -n 5 --oneline", SafeCommandPrefix::GitLog),
    ("git log --grep='fix bug'", SafeCommandPrefix::GitLog),
    ("git log --grep=\"fix bug\"", SafeCommandPrefix::GitLog),
    (
        "cargo clippy --workspace --all-targets -- -D warnings",
        SafeCommandPrefix::CargoClippy,
    ),
    ("cargo test -p agent-core", SafeCommandPrefix::CargoTest),
    ("bun run lint", SafeCommandPrefix::BunRunLint),
    ("git status 'x & whoami'", SafeCommandPrefix::GitStatus),
];

/// ADR-0022 第 4 节 / T-067 A1 绕过串 B1～B24（下标 + 1 即编号）。
pub(crate) const POWERSHELL_BYPASSES: [&str; 24] = [
    r"git status \; Remove-Item -Recurse src",
    r#"git status "x\" ; Remove-Item -Recurse src ; #""#,
    "git status \"x\u{201c} ; Remove-Item -Recurse src ; \u{201d}\"",
    "git status 'x\u{2018} ; Remove-Item -Recurse src ; \u{2019}'",
    "git status @(Remove-Item -Recurse src)",
    "git status (Remove-Item -Recurse src)",
    "git status $(Remove-Item -Recurse src)",
    "git status \"$(Remove-Item -Recurse src)\"",
    "git log --format=`\"%H`\"",
    "git status && Remove-Item -Recurse src",
    "git status --% ; Remove-Item -Recurse src",
    "git status # ; Remove-Item -Recurse src",
    "git log --grep=$env:USERNAME",
    "git status @args",
    "git diff \u{2013}-output=.env",
    "git status\nRemove-Item -Recurse src",
    "git status \"unclosed",
    r"git diff a\ b",
    r#"git diff '--src-prefix=a "b --output=.env'"#,
    r"git diff 'a b\' ' --output=.env'",
    r#"git log '--grep=a "b --output=.env'"#,
    r"bun test -r.\evil.js",
    "cargo test --manifest-path../evil/Cargo.toml",
    "git diff --output.env",
];

#[test]
fn powershell_conservative_check_grants_positives_and_rejects_bypasses() {
    let ps = ShellSyntax::PowerShell;
    for (cmd, expected) in POWERSHELL_POSITIVES {
        assert!(grants_prefix(cmd, ps), "PowerShell 正例 `{cmd}` 应授予前缀");
        assert_eq!(classify_single(cmd, ps), Some(expected), "{cmd}");
    }
    for (idx, cmd) in POWERSHELL_BYPASSES.iter().enumerate() {
        assert!(
            has_unquoted_redirection_or_wildcard_for(cmd, ps),
            "B{} `{cmd}` 在 PowerShell 语法下必须判不安全",
            idx + 1
        );
        assert!(!grants_prefix(cmd, ps), "B{} `{cmd}` 不得授予前缀", idx + 1);
    }
    // 保守判定额外拒绝的写法：引号闭合后紧跟字符、空引号对、单横线记号含引号、引号内 `-` 记号含点、
    // 以 `-` 开头且以 `:` 结尾（或紧接引号）的参数记号。
    for cmd in [
        "git diff '--src-prefix=x'--output=.env",
        "git log 'a''b'",
        "git log \"a\"\"b\"",
        "git log ''",
        "bun test -r'evil'",
        "git log a'b'c",
        "git log '-r.evil'",
        "git log -n: 5",
        "bun test -r: evil",
        "git diff --output: .env",
        "git diff --output:'a b'",
    ] {
        assert!(
            has_unquoted_redirection_or_wildcard_for(cmd, ps),
            "`{cmd}` 在 PowerShell 语法下必须判不安全"
        );
    }
    // 白名单禁用参数在 PowerShell 语法下仍拒绝。
    for cmd in [
        "git diff --output=.env",
        "cargo test --manifest-path=../x/Cargo.toml",
    ] {
        assert!(!grants_prefix(cmd, ps), "`{cmd}` 不得授予前缀");
    }
    // cmd.exe 语义已删除：单引号在 PowerShell 内是字面量定界符，`\"` 不是转义。
    assert_eq!(
        classify_single("git status 'x & whoami'", ps),
        Some(SafeCommandPrefix::GitStatus)
    );
    assert!(has_unquoted_redirection_or_wildcard_for(
        r#"git status "a\" > .env ""#,
        ps
    ));
}

/// 模拟 PowerShell 参数记号绑定与拆分：
/// 1. 以 `-` 开头且以 `:` 结尾的参数记号（`UsedColon`）吞并下一个记号；
/// 2. 以 `-` 开头的记号在第一个 `.` 处切开（实测 5.1 与 7.7.0 对单横线成立）。
fn apply_powershell_parameter_rules(tokens: &[String]) -> Vec<String> {
    let mut merged = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let token = &tokens[i];
        if token.starts_with('-') && token.ends_with(':') && i + 1 < tokens.len() {
            merged.push(format!("{token}{}", tokens[i + 1]));
            i += 2;
        } else {
            merged.push(token.clone());
            i += 1;
        }
    }

    let mut out = Vec::with_capacity(merged.len());
    for token in merged {
        match token.find('.') {
            Some(pos) if token.starts_with('-') => {
                out.push(token[..pos].to_owned());
                out.push(token[pos..].to_owned());
            }
            _ => out.push(token),
        }
    }
    out
}

/// PS 5.1 legacy 传参：含空白的参数整体包一层双引号，内部 `"` 与结尾 `\` 不转义，空参数被丢弃。
fn legacy_join(args: &[String]) -> String {
    args.iter()
        .filter(|arg| !arg.is_empty())
        .map(|arg| {
            if arg.contains([' ', '\t']) {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// MSVCRT 命令行切分（`2n` 个反斜杠加 `"` 产出 `n` 个反斜杠并切换引号态，`2n+1` 个产出字面 `"`）。
fn msvcrt_split(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_arg = false;
    let mut in_quotes = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' {
            let start = i;
            while i < chars.len() && chars[i] == '\\' {
                i += 1;
            }
            let count = i - start;
            if chars.get(i) == Some(&'"') {
                current.extend(std::iter::repeat_n('\\', count / 2));
                if count % 2 == 1 {
                    current.push('"');
                    i += 1;
                }
            } else {
                current.extend(std::iter::repeat_n('\\', count));
            }
            has_arg = true;
            continue;
        }
        if ch == '"' {
            if in_quotes && chars.get(i + 1) == Some(&'"') {
                current.push('"');
                i += 2;
                continue;
            }
            in_quotes = !in_quotes;
            has_arg = true;
            i += 1;
            continue;
        }
        if !in_quotes && (ch == ' ' || ch == '\t') {
            if has_arg {
                args.push(std::mem::take(&mut current));
                has_arg = false;
            }
            i += 1;
            continue;
        }
        current.push(ch);
        has_arg = true;
        i += 1;
    }
    if has_arg {
        args.push(current);
    }
    args
}

fn assert_native_argv_matches_posix_tokens(raw: &str) {
    let analysis = CommandAnalyzer::new(true).analyze(raw);
    assert!(
        !analysis.has_parse_issues() && analysis.simple_commands.len() == 1,
        "判为安全的 `{raw}` 必须能被 POSIX 词法器无歧义地拆成 1 条简单命令"
    );
    let posix_tokens = &analysis.simple_commands[0].tokens;
    let native = msvcrt_split(&legacy_join(&apply_powershell_parameter_rules(
        posix_tokens,
    )));
    assert_eq!(
        &native, posix_tokens,
        "判为安全的 `{raw}` 经参数记号拆分、legacy 拼接与 MSVCRT 切分后必须与 POSIX token 逐项相等"
    );
}

#[test]
fn powershell_safe_inputs_survive_parameter_split_legacy_quoting_and_msvcrt_split() {
    const ALPHABET: [char; 9] = ['a', '-', '=', '.', ':', ' ', '\'', '"', '\\'];
    let ps = ShellSyntax::PowerShell;
    for (cmd, _) in POWERSHELL_POSITIVES {
        assert_native_argv_matches_posix_tokens(cmd);
    }

    // 固定种子的 xorshift64，保证每次运行枚举同一批输入。
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut safe_count = 0usize;
    for _ in 0..40_000 {
        let len = usize::try_from(next() % 10).unwrap_or(0) + 1;
        let mut suffix = String::new();
        // 半数样本强制以 `-` 开头，确保覆盖参数记号。
        if next() % 2 == 0 {
            suffix.push('-');
        }
        for _ in 0..len {
            let idx = usize::try_from(next() % 9).unwrap_or(0);
            suffix.push(ALPHABET[idx]);
        }
        let raw = format!("git log {suffix}");
        if has_unquoted_redirection_or_wildcard_for(&raw, ps) {
            continue;
        }
        safe_count += 1;
        assert_native_argv_matches_posix_tokens(&raw);
    }
    assert!(
        safe_count >= 2_000,
        "性质测试的安全样本过少（{safe_count}），枚举未覆盖足够输入"
    );
}

#[test]
fn posix_whitelist_rejects_variable_tilde_and_comment_bypass_while_keeping_safe_forms() {
    let posix = ShellSyntax::Posix;

    for unsafe_cmd in [
        "git diff $HOME/.ssh/id_rsa",
        "git log --grep=\"$SECRET\"",
        "git diff \"$HOME/.env\"",
        "git diff ~/.ssh/id_rsa",
        "git status ~",
        "git diff ~root/.ssh",
        "git diff --src-prefix=~/x",
        "git diff a:~/b",
        "cargo fmt # --check",
        "git status # trailing comment",
    ] {
        assert!(
            has_unquoted_redirection_or_wildcard_for(unsafe_cmd, posix),
            "POSIX 命令 `{unsafe_cmd}` 存在变量/波浪线展开或注释分歧，必须判不安全"
        );
        assert!(
            !grants_prefix(unsafe_cmd, posix),
            "POSIX 命令 `{unsafe_cmd}` 不得授予安全前缀"
        );
    }

    for safe_cmd in [
        "git diff HEAD~1",
        "git log HEAD~5..HEAD --oneline",
        "git log --grep='$100'",
        "git log --grep='fix #123'",
        "git log --grep=foo#123",
        "git diff '~/.ssh'",
        "git log --grep=\"fix \\$100\"",
    ] {
        assert!(
            !has_unquoted_redirection_or_wildcard_for(safe_cmd, posix),
            "合法 POSIX 命令 `{safe_cmd}` 不应被误拒"
        );
        assert!(
            grants_prefix(safe_cmd, posix),
            "合法 POSIX 命令 `{safe_cmd}` 应继续授予安全前缀"
        );
    }
}
