/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The scopes of interpolations in quotes and metavariables in macro rules.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use serde_json::json;

#[test]
fn macro_variables_can_be_named_after_keywords() {
    let _lock = lock_indexer_test();
    let source = "pub fn item() {}
macro_rules! declare {
    ($type:ty, $fn:ident, $self:ident) => {
        pub fn $fn($self: $type) -> $type { $crate::item(); $self }
    };
}
declare!(u8, identity, value);
";
    let Some(mut e) = Edited::with("keyword_names", source) else { return };
    let file = e.lib.clone();
    for text in [source.to_string(), format!("// edited\n{source}")] {
        if text != source {
            e.edit(&file, &text);
        }
        for (name, decl, usage) in [("type", "$|type:ty", "-> $|type"), ("fn", "$|fn:ident", "fn $|fn("), ("self", "$|self:ident", "; $|self }")] {
            for at in [decl, usage] {
                assert_eq!(e.renamed(&file, at, "new_name")[&file], text.replace(&format!("${name}"), "$new_name"));
            }
        }
        let answer = e.ask("textDocument/rename", &file, "$|crate::item", json!({"newName":"new_name"}));
        assert!(answer.get("error").is_some(), "{answer}");
    }
}

#[test]
fn a_quoted_let_cannot_capture_an_interpolation() {
    let _lock = lock_indexer_test();
    let source = "macro_rules! quote { ($($t:tt)*) => { () } }
pub fn f(x: u32) { let _ = quote! { let x = 0; #x }; }
pub fn g(y: u32) { let _ = quote! { let y = 0; #y ::core::fmt }; }
";
    let Some(mut e) = Edited::with("quote_shadow", source) else { return };
    let file = e.lib.clone();
    for text in [source.to_string(), format!("// edited\n{source}")] {
        if text != source {
            e.edit(&file, &text);
        }
        for name in ["x", "y"] {
            let expected = text.replace(&format!("({name}:"), "(arg:").replace(&format!("#{name}"), "#arg");
            for at in [format!("(|{name}:"), format!("#|{name}")] {
                let refs = e.ask("textDocument/references", &file, &at, json!({"context":{"includeDeclaration":true}}));
                assert_eq!(refs["result"].as_array().unwrap().len(), 2, "{refs}");
                assert_eq!(e.renamed(&file, &at, "arg")[&file], expected);
            }
        }
    }
}

#[test]
fn rename_a_metavariable_in_one_arm_only() {
    let _lock = lock_indexer_test();
    let source = "pub mod mat2 {}
macro_rules! m {
    ($mat2:ident, $other:expr) => { ($mat2::ZERO, $mat2::ONE, $other) };
    ($mat2:expr) => { $mat2 };
    (p $pattern:pat) => { match value { A($pattern) | B($pattern) => () } };
    (v $validate:ident) => { $validate::<T>(input) };
}
";
    let Some(mut e) = Edited::with("arm_local", source) else { return };
    let file = e.lib.clone();
    for text in [source.to_string(), format!("// edited\n{source}")] {
        if text != source {
            e.edit(&file, &text);
        }
        for at in ["$|mat2:ident", "$|mat2::ZERO", "$|mat2::ONE"] {
            assert_eq!(e.renamed(&file, at, "ty")[&file], text.replacen("$mat2", "$ty", 3));
        }
        for (at, name) in [("B($|pattern)", "pattern"), ("$|validate::<T>", "validate")] {
            assert_eq!(e.renamed(&file, at, "fresh")[&file], text.replace(&format!("${name}"), "$fresh"));
        }
        for new in ["other", "_", "r#_"] {
            let err = e.ask("textDocument/rename", &file, "$|mat2::ZERO", json!({"newName":new}));
            assert_eq!(err["error"]["code"], -32803, "{err}");
        }
    }
}

fn check(e: &mut Edited, code: &str) {
    let file = e.lib.clone();
    for name in ["local", "parts", "param", "arg"] {
        let expected = code.replace(&format!("«{name}»"), "quote").replace(['«', '»'], "");
        let text = code.replace(['«', '»'], "");
        let places: Vec<_> = code.match_indices(&format!("«{name}»")).map(|(at, _)| code[..at].replace(['«', '»'], "").len()).collect();
        let lines: Vec<_> = places.iter().map(|&at| format!("lib:{}", text[..at].matches('\n').count() + 1)).collect();
        assert_eq!(lines.len(), 17);
        for &at in &[places[0], places[2]] {
            let refs = e.ask_at("textDocument/references", &file, at, json!({"context":{"includeDeclaration":true}}));
            assert_eq!(e.lines(&refs["result"], &file, name), lines, "references at {at} of {name}");
            let highlights = e.ask_at("textDocument/documentHighlight", &file, at, json!({}));
            assert_eq!(e.lines(&highlights["result"], &file, name), lines, "highlights at {at} of {name}");
            let answer = e.ask_at("textDocument/rename", &file, at, json!({"newName":"quote"}));
            assert_eq!(e.after(&answer).unwrap_or_else(|| panic!("{answer}"))[&file], expected, "rename at {at} of {name}");
        }
    }
}

#[test]
fn quote_interpolations_are_local_uses_in_saved_and_edited_text() {
    let _lock = lock_indexer_test();
    let mut code = String::new();
    let macros = ["quote", "quote_spanned", "parse_quote", "parse_quote_spanned"];
    for mac in macros {
        code += &format!("macro_rules! {mac} {{ ($($t:tt)*) => {{ () }} }}\n");
    }
    code += "pub fn f(«param»: u32) {\nlet «local» = 0;\nlet («parts», _) = (0, 0);\nlet _ = |«arg»: u32| {\n";
    for mac in macros {
        let start = if mac.ends_with("_spanned") { "span=>" } else { "" };
        for name in ["local", "parts", "param", "arg"] {
            code += &format!("{mac}! {{ {start} impl #«{name}» ::core::x #«{name}»::x #(#«{name}»)* ::x {name}::x #«{name}» }};\n");
        }
    }
    code += "};\n}\n";
    let plain = |s: &str| s.replace(['«', '»'], "");
    let Some(mut e) = Edited::with("ridx_quotes", &plain(&code)) else { return };
    check(&mut e, &code);
    let now = code.replace("impl #", "impl  #");
    e.edit(&e.lib.clone(), &plain(&now));
    check(&mut e, &now);
}
