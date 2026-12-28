/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The call edges of a particular impl after applying a rename.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use serde_json::json;

const LIB: &str = "pub mod shapes;
use shapes::Circle;
pub trait Draw {
    fn draw(&self);
}
pub fn by_trait(c: &Circle) { Draw::draw(c); }
pub fn by_path(c: &Circle) { crate::Draw::draw(c); }
pub fn by_dot(c: &Circle) { c.draw(); }
pub fn dynamic(d: &dyn Draw) { d.draw(); }
pub fn generic<T: Draw>(x: &T) { x.draw(); }
pub fn copy(x: &Circle) -> Circle { x.clone() }
";
const SHAPES: &str = "use crate::Draw;
#[derive(Clone)]
pub struct Circle;
impl Draw for Circle {
    fn draw(&self) {}
}
pub struct Square;
impl Draw for Square {
    fn draw(&self) {}
}
pub fn inside(c: &Circle) { c.draw(); }
";

fn callers(e: &mut Edited, mark: &str) -> Vec<String> {
    let prepared = e.ask("textDocument/prepareCallHierarchy", &e.lib.clone(), mark, json!({}));
    let item = &prepared["result"][0];
    assert!(item.is_object(), "{prepared}");
    let answer = e.server.send(json!({"method":"callHierarchy/incomingCalls","params":{"item":item}}));
    let mut names: Vec<_> = answer["result"].as_array().unwrap().iter().map(|call| call["from"]["name"].as_str().unwrap().to_owned()).collect();
    names.sort();
    names
}

fn renamed(mark: &str, new: &str) -> Option<Edited> {
    let files = [("Cargo.toml", "[package]\nname='canvas'\nversion='0.1.0'\nedition='2021'\n"), ("src/lib.rs", LIB), ("src/shapes.rs", SHAPES)];
    let mut e = Edited::of_files("ridx_after_rename", &files)?;
    let file = if mark.contains("Circle") { &e.shapes } else { &e.lib }.clone();
    let edits = e.renamed(&file, mark, new);
    for (file, text) in edits {
        e.edit(&file, &text);
    }
    Some(e)
}

#[test]
fn a_concrete_method_after_rename() {
    let _lock = lock_indexer_test();
    for (mark, new, tr, method) in [("trait |Draw", "Paint", "Paint", "draw"), ("fn |draw", "sketch", "Draw", "sketch")] {
        let Some(mut e) = renamed(mark, new) else { return };
        let file = e.lib.clone();
        for ask in [format!("c.|{method}"), format!("{tr}::|{method}(c)")] {
            let refs = e.ask("textDocument/references", &file, &ask, json!({"context":{"includeDeclaration":true}}));
            assert_eq!(e.lines(&refs["result"], &file, method), ["lib:6", "lib:7", "lib:8", "shapes:5", "shapes:11"], "{ask}");
            assert_eq!(callers(&mut e, &ask), ["by_dot", "by_path", "by_trait", "inside"]);
        }
        let text = e.texts[&file].replace(&format!("crate::{tr}::{method}(c);"), "");
        e.edit(&file, &text);
        assert!(!callers(&mut e, &format!("c.|{method}")).iter().any(|name| name == "by_path"));
    }
}

#[test]
fn the_derived_method_after_rename() {
    let _lock = lock_indexer_test();
    let Some(mut e) = renamed("struct |Circle", "Disk") else { return };
    assert_eq!(callers(&mut e, "x.|clone"), ["copy"]);
}
