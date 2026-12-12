//! 共享 Rust 源码词法器唯一自检测试集：覆盖注释嵌套、原始/字节/C 字符串、转义字符字面量、
//! 括号配对与项级/字段/枚举变体/参数级 `#[cfg(test)]` 剥离边界。

use test_rust_lexer::{
    TokKind, code_tokens, matching_close, matching_close_pairs, prod_tokens, tokenize,
};

#[test]
fn handles_nested_comments_raw_strings_escaped_chars_and_cfg_test_boundaries() {
    let src = "\
/* 外层 /* 内层 */ 仍在注释里 fn fake() {} */
let a = r#\"inner \"quote\" fn fake2() {}\"#;
let b = br##\"bytes \"# \"##;
let c = cr\"c_raw\";
let ch = ['\\'', '\"', b'\\'', b'\"'];
let kw = r#match;
fn keep<'a>(x: &'a str) -> &'a str { x }
#[cfg(test)]
#[allow(dead_code)]
mod unit { fn only_test() {} }
fn after_test() {}
";
    let all = tokenize(src);
    assert!(
        all.iter()
            .any(|t| t.kind == TokKind::Ident("keep".to_owned()))
    );
    assert!(
        all.iter()
            .any(|t| t.kind == TokKind::Ident("only_test".to_owned()))
    );
    assert!(
        all.iter()
            .any(|t| t.kind == TokKind::Ident("match".to_owned()))
    );
    assert!(
        !all.iter()
            .any(|t| t.kind == TokKind::Ident("fake".to_owned()))
    );
    assert!(
        !all.iter()
            .any(|t| t.kind == TokKind::Ident("fake2".to_owned()))
    );
    assert!(
        !all.iter()
            .any(|t| matches!(&t.kind, TokKind::Ident(id) if id == "c_raw"))
    );

    let prod = prod_tokens(src);
    assert!(
        prod.iter()
            .any(|t| t.kind == TokKind::Ident("keep".to_owned()))
    );
    assert!(
        prod.iter()
            .any(|t| t.kind == TokKind::Ident("after_test".to_owned()))
    );
    assert!(
        !prod
            .iter()
            .any(|t| t.kind == TokKind::Ident("only_test".to_owned()))
    );
    assert!(prod_tokens("#![cfg(test)]\nfn test_only_file() {}\n").is_empty());

    // 转义单引号后紧邻逗号/双引号与块注释作分隔符时，token 流必须保持完整同步。
    let sync_src = "\
let pair = ['\\'', '\"']; use tauri::AppHandle;
let bytes = [b'\\'', b'\"']; use/*c*/tokio::net;
let br_lit = br\"use reqwest::Client;\";
let foo_bar = 1;
";
    let ct = code_tokens(sync_src);
    let words: Vec<&str> = ct.iter().map(|(_, t)| t.as_str()).collect();
    assert!(
        words
            .windows(4)
            .any(|w| w == ["use", "tauri", "::", "AppHandle"])
    );
    assert!(words.windows(4).any(|w| w == ["use", "tokio", "::", "net"]));
    assert!(!words.contains(&"reqwest"));

    // 结构体字段、枚举变体与函数参数级 #[cfg(test)] 必须在逗号/闭括号停住。
    let field_and_param_cfg = "\
pub struct State {
    #[cfg(test)]
    pub test_map: std::collections::HashMap<String, Vec<i32>>,
    pub lock: Mutex<()>,
    #[cfg(test)]
    pub last_flag: bool
}
pub enum Kind {
    #[cfg(test)]
    Mock { x: i32 },
    Real,
}
pub fn run(a: i32, #[cfg(test)] hook: Option<fn() -> i32>) {
    let real_body = 42;
}
";
    let prod_after_cfg = prod_tokens(field_and_param_cfg);
    assert!(!prod_after_cfg.iter().any(|t| matches!(
        &t.kind,
        TokKind::Ident(id)
            if id == "test_map" || id == "last_flag" || id == "Mock" || id == "hook"
    )));
    for expected in ["lock", "Real", "real_body"] {
        assert!(
            prod_after_cfg
                .iter()
                .any(|t| t.kind == TokKind::Ident(expected.to_owned())),
            "缺失生产标识符 {expected}"
        );
    }

    // 括号配对辅助一致性检查（Tok 与 pairs 版）。
    let nested = tokenize("fn f(a: [u8; (1 + 2)]) {}");
    let paren_open = nested
        .iter()
        .position(|t| t.kind == TokKind::Punct('('))
        .unwrap();
    assert_eq!(
        nested[matching_close(&nested, paren_open)].kind,
        TokKind::Punct(')')
    );
    let pairs = code_tokens("pub use foo::{a, b::{c, d}};");
    let brace_open = pairs.iter().position(|(_, t)| t == "{").unwrap();
    assert_eq!(pairs[matching_close_pairs(&pairs, brace_open)].1, "}");
}
