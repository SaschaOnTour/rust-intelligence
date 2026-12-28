/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::cli::parse_cmd::write_tree;
use ridx_syntax::parse;

fn printed(src: &str) -> String {
    let mut out = Vec::new();
    write_tree(&parse(src), &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

/// A printed line: its depth, name and range, and the text of a token, read back from its quotes.
struct Line {
    depth: usize,
    name: String,
    start: usize,
    end: usize,
    text: Option<String>,
}

fn lines(src: &str) -> Vec<Line> {
    let line = |line: &str| {
        let (name, rest) = line.trim_start().split_once('@').unwrap();
        let (range, text) = rest.split_once(' ').map_or((rest, None), |(range, text)| (range, Some(text)));
        let (start, end) = range.split_once("..").unwrap();
        Line {
            depth: (line.len() - line.trim_start().len()) / 2,
            name: name.to_string(),
            start: start.parse().unwrap(),
            end: end.parse().unwrap(),
            text: text.map(|t| syn::parse_str::<syn::LitStr>(t).unwrap().value()),
        }
    };
    printed(src).lines().map(line).collect()
}

/// The name and text of each token of `src`, whitespace left out.
fn tokens(src: &str) -> Vec<(String, String)> {
    lines(src).into_iter().filter(|l| l.name != "Whitespace").filter_map(|l| Some((l.name, l.text?))).collect()
}

const COMMENTS: [&str; 4] = ["LineComment", "BlockComment", "OuterDocComment", "InnerDocComment"];

#[test]
fn test_the_tree_has_every_node_and_token_below_the_node_it_is_in() {
    let tree = r#"SourceFile@0..25
  OuterDocComment@0..5 "/// a"
  Whitespace@5..6 "\n"
  Fn@6..24
    Fn@6..8 "fn"
    Whitespace@8..9 " "
    Name@9..10
      Ident@9..10 "f"
    ParamList@10..12
      LParen@10..11 "("
      RParen@11..12 ")"
    Whitespace@12..13 " "
    BlockExpr@13..24
      LBrace@13..14 "{"
      Whitespace@14..15 " "
      Literal@15..22
        Str@15..22 "\"\\n é\""
      Whitespace@22..23 " "
      RBrace@23..24 "}"
  Whitespace@24..25 "\n"
"#;
    assert_eq!(printed("/// a\nfn f() { \"\\n é\" }\n"), tree);
    assert_eq!(printed(""), "SourceFile@0..0\n");
}

#[test]
fn test_the_tokens_give_the_source_back() {
    let sources = [
        "",
        "\n",
        "pub(crate) fn f<'a>(x: &'a str) -> u8 { x.len() as u8 + 0x1f }\n",
        "#![allow(unused)]\n#[derive(Debug)]\nstruct S { /* a */ x: u8, // b\n}\n",
        // Broken: open strings, comments and brackets, and text that is no Rust.
        "fn f( { let = ; \"open",
        "fn f() { /* open /* twice */",
        "}}} ) impl for { r#\"open\" 'ab \\ `",
        "match { x => , } struct",
        "use a::{b, ; fn",
        // The tree has nodes without tokens here.
        "fn f< :",
        "fn f( :",
        "impl :: <",
        // Not ASCII, and line breaks other than `\n`.
        "fn δ() { \"🦀 e\u{301}\"; 'λ' } // δ\u{85}\u{2028}\u{2029}\u{200e}\u{b}\u{c}\0",
        "fn f() {\r\n    // a\r\n    \"b\r\nc\"\r\n}\r\n\r",
        "\u{feff}fn f() {}\n",
        "#!/usr/bin/env run\nfn f() {}\n",
        "\u{feff}#!/usr/bin/env run\r\nfn f() {}",
    ];
    for src in sources {
        let (mut text, mut parents) = (String::new(), Vec::<(usize, usize)>::new());
        for line in lines(src) {
            parents.truncate(line.depth);
            assert_eq!(parents.len(), line.depth, "a level left out in {src:?}");
            let (from, to) = *parents.last().unwrap_or(&(0, src.len()));
            assert!(from <= line.start && line.start <= line.end && line.end <= to, "{}@{}..{} is not in its node in {src:?}", line.name, line.start, line.end);
            assert!(line.start >= text.len(), "{}@{}..{} is printed late in {src:?}", line.name, line.start, line.end);
            let Some(token) = line.text else {
                parents.push((line.start, line.end));
                continue;
            };
            assert_eq!((line.start, line.end), (text.len(), text.len() + token.len()), "{src:?}");
            text.push_str(&token);
        }
        assert_eq!(text, src);
    }
}

#[test]
fn test_doc_comments_have_names_of_their_own() {
    let comments = [
        ("// a", "LineComment"),
        ("//", "LineComment"),
        ("/// a", "OuterDocComment"),
        ("///", "OuterDocComment"),
        ("//// a", "LineComment"),
        ("//! a", "InnerDocComment"),
        ("//!", "InnerDocComment"),
        ("// ! a", "LineComment"),
        ("/* a */", "BlockComment"),
        ("/**/", "BlockComment"),
        ("/***/", "BlockComment"),
        ("/** a */", "OuterDocComment"),
        ("/** /* a */ */", "OuterDocComment"),
        ("/*** a */", "BlockComment"),
        ("/*! a */", "InnerDocComment"),
        ("/*!*/", "InnerDocComment"),
        ("/** open", "OuterDocComment"),
    ];
    for (text, name) in comments {
        assert_eq!(tokens(text), [(name.to_string(), text.to_string())]);
        let in_a_body = tokens(&format!("fn f() {{ {text}\n}}"));
        assert!(in_a_body.iter().any(|(n, t)| n == name && t.trim_end_matches("\n}") == text), "{text}: {in_a_body:?}");
    }
}

#[test]
fn test_a_comment_in_a_literal_is_no_comment() {
    let literals = [
        (r#""// a /* b""#, "Str"),
        (r#""\" /// a""#, "Str"),
        (r##"r#"" // a /* b"#"##, "RawStr"),
        (r#"b"// a /* b""#, "ByteStr"),
        (r##"br#"" /** a"#"##, "RawByteStr"),
        (r#"c"// a /* b""#, "CStr"),
        (r##"cr#"" //! a"#"##, "RawCStr"),
        ("'/'", "Char"),
        ("'\"'", "Char"),
        ("b'/'", "Byte"),
    ];
    for (text, name) in literals {
        // The comment behind it shows that the literal ends where it should.
        let found = tokens(&format!("const A: B = {text}; // c"));
        assert!(found.contains(&(name.to_string(), text.to_string())), "{found:?}");
        let comments: Vec<_> = found.iter().filter(|(name, _)| COMMENTS.contains(&name.as_str())).collect();
        assert_eq!(comments, [&("LineComment".to_string(), "// c".to_string())], "{text}");
    }
}

#[test]
fn test_macro_input_is_below_its_token_tree() {
    let found = lines("fn f() { /* out */ m!(a, [/* in */ \"s\"]); \"t\" }");
    // The nodes a token is in: the lines before it that are less deep than all after them.
    let around = |text: &str| {
        let at = found.iter().position(|l| l.text.as_deref() == Some(text)).unwrap();
        let mut depth = found[at].depth;
        let up = found[..at].iter().rev().filter(|l| l.depth < depth && std::mem::replace(&mut depth, l.depth) > 0);
        up.map(|l| l.name.as_str()).collect::<Vec<_>>()
    };
    for inside in ["/* in */", "\"s\""] {
        assert!(around(inside).contains(&"TokenTree"), "{inside}: {:?}", around(inside));
    }
    for outside in ["/* out */", "\"t\""] {
        assert!(!around(outside).contains(&"TokenTree"), "{outside}: {:?}", around(outside));
    }
}
