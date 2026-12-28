/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The #name in a quote ends before a path separator.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use serde_json::json;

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
