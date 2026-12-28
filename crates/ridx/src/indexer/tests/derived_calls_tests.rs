/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A generated method has its own place even when several derives share a line.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use serde_json::json;

const LIB: &str = r#"#[derive(Clone, Debug, PartialEq, Default)]
pub struct Circle(pub u32);
pub fn copy(c: &Circle) -> Circle { c.clone() }
pub fn same(c: &Circle, one: Circle) -> bool { c.eq(&one) }
pub fn show(c: &Circle) -> String { format!("{:?}", c) }
pub fn make() -> Circle { Circle::default() }
pub fn explicit(c: &Circle, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { std::fmt::Debug::fmt(c, f) }
"#;

fn check(e: &mut Edited) {
    let file = e.lib.clone();
    for (mark, attr, name) in [("c.|clone", "Clone", "copy"), ("c.|eq", "PartialEq", "same"), ("::|default", "Default", "make"), ("Debug::|fmt", "Debug", "explicit")] {
        let prepared = e.ask("textDocument/prepareCallHierarchy", &file, mark, json!({}));
        let item = &prepared["result"][0];
        assert_eq!(item["selectionRange"]["start"], json!({"line":0,"character":LIB.find(attr).unwrap()}), "{mark}: {prepared}");
        let answer = e.server.send(json!({"method":"callHierarchy/incomingCalls","params":{"item":item}}));
        let calls = answer["result"].as_array().unwrap();
        assert_eq!(calls.len(), 1, "{mark}: {answer}");
        assert_eq!(calls[0]["from"]["name"], name, "{mark}: {answer}");
    }
}

#[test]
fn indexed_calls_to_derived_methods_on_the_same_line() {
    let _lock = lock_indexer_test();
    let Some(mut e) = Edited::with("ridx_derived_calls", LIB) else { return };
    check(&mut e);
}
