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
    assert_eq!(item["kind"], 6, "{mark}: {prepared}");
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
    let file = e.lib.clone();
    let refs = e.ask("textDocument/references", &file, "x.|clone", json!({"context":{"includeDeclaration":true}}));
    assert_eq!(refs["result"].as_array().unwrap().len(), 2, "{refs}");
    assert!(refs["result"].as_array().unwrap().iter().any(|r| r["uri"].as_str().unwrap().ends_with("shapes.rs")), "{refs}");
    assert_eq!(callers(&mut e, "x.|clone"), ["copy"]);
    let types = e.shapes.clone();
    e.edit(&types, &SHAPES.replace("Clone", "Clone, Debug"));
    e.edit(&file, &format!("{LIB}pub fn extra(y: &Circle) -> Circle {{ y.clone() }}\n"));
    assert_eq!(callers(&mut e, "y.|clone"), ["copy", "extra"]);
    e.edit(&types, SHAPES);
    assert_eq!(callers(&mut e, "y.|clone"), ["copy", "extra"]);
}

#[test]
fn calls_in_edited_text() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Draw {
    fn draw(&self) -> u32;
}
pub struct Circle;
pub struct Square;
impl Draw for Circle {
    fn draw(&self) -> u32 { 1 }
}
impl Draw for Square {
    fn draw(&self) -> u32 { 2 }
}
pub fn by_dot(c: &Circle) -> u32 { c.draw() }
pub fn by_trait(c: &Circle) -> u32 {
    Draw::draw(c)
}
pub fn square(s: &Square) -> u32 { Draw::draw(s) }
pub fn last() {}
";
    let Some(mut e) = Edited::with("ridx_by_trait", lib) else { return };
    let file = e.lib.clone();
    for expr in [" Draw::draw(c)", "let _ = 1;\n    Draw::draw(c) + 1", "<Circle as Draw>::draw(c)", "Circle::draw(c)"] {
        let text = lib.replace("Draw::draw(c)", expr);
        e.edit(&file, &text);
        for ask in ["c.|draw", "::|draw(c)"] {
            assert_eq!(callers(&mut e, ask), ["by_dot", "by_trait"], "{expr} {ask}");
        }
        let changes = e.renamed(&file, "fn |draw", "paint");
        assert_eq!(changes[&file], text.replace("draw", "paint"));
    }
    let text = lib.replace("Draw", "Paint").replace("last() {}", "last() { }");
    e.edit(&file, &text);
    assert_eq!(callers(&mut e, "c.|draw"), ["by_dot", "by_trait"]);
}

#[test]
fn qualified_calls_use_only_a_concrete_receiver() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Draw { fn draw(&self); }
pub struct Circle<T>(T);
impl<T> Draw for Circle<T> { fn draw(&self) {} }
pub fn direct(c: &Circle<u32>) { c.draw(); }
pub fn last() {}
";
    let Some(mut e) = Edited::with("ridx_ufcs_generic", lib) else { return };
    let file = e.lib.clone();
    e.edit(
        &file,
        &format!(
            "{lib}
pub fn concrete(c: &Circle<u32>) {{ Draw::draw(c); }}
pub fn by_dyn(d: &dyn Draw) {{ Draw::draw(d); }}
pub fn generic<T: Draw>(g: &T) {{ Draw::draw(g); }}
"
        ),
    );
    assert_eq!(callers(&mut e, "c.|draw"), ["concrete", "direct"]);
    let own = e.ask("textDocument/prepareCallHierarchy", &file, "fn |draw", json!({}));
    assert_eq!(own["result"][0]["kind"], 12, "{own}");
}

#[test]
fn a_function_without_self_keeps_the_trait_target() {
    let _lock = lock_indexer_test();
    let lib = "pub struct Input;
pub trait Make { fn make(x: &Input) -> Self; }
impl Make for Input { fn make(_: &Input) -> Self { Input } }
pub fn use_it(x: &Input) -> Input { Make::make(x) }
";
    let Some(mut e) = Edited::with("ridx_static_method", lib) else { return };
    let file = e.lib.clone();
    e.edit(&file, &lib.replace("Make::make", " Make::make"));
    let item = e.ask("textDocument/prepareCallHierarchy", &file, "Make::|make", json!({}));
    assert_eq!(item["result"][0]["selectionRange"]["start"]["line"], 1, "{item}");
}
