/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What stands in place of a call after "Inline macro" and "Inline into all callers".

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use serde_json::{json, Value};
use std::path::Path;

/// The text that the action puts in place of the call at `mark` of `file`.
fn inlined(e: &mut Edited, file: &Path, mark: &str) -> Option<String> {
    let before = &e.texts[file][..e.texts[file].find(&mark.replace('|', ""))? + mark.find('|')?];
    let place = json!({ "line": before.matches('\n').count(), "character": before.rsplit('\n').next()?.len() });
    let more = json!({ "range": { "start": place, "end": place }, "context": { "diagnostics": [] } });
    let answer = e.ask("textDocument/codeAction", file, mark, more);
    let action = answer["result"].as_array()?.iter().find(|action| action["title"] == "Inline macro")?.clone();
    let edits = |edit: &Value| edit["changes"].as_object().and_then(|files| files.values().next().cloned());
    Some(edits(&action["edit"])?[0]["newText"].as_str()?.to_string())
}

#[test]
fn a_macro_of_another_crate_and_of_the_library_of_a_test() {
    let _lock = lock_indexer_test();
    let macros = "pub fn one() -> u8 { 1 }\n#[macro_export]\nmacro_rules! NAME { () => { $crate::one() }; }\n";
    let (dep, lib) = (macros.replace("NAME", "of_dep"), macros.replace("NAME", "of_app"));
    let files = [
        ("Cargo.toml", "[package]\nname='app'\nversion='0.1.0'\nedition='2021'\n[workspace]\nmembers=['dep']\n[dependencies]\ndep={path='dep'}\n"),
        ("dep/Cargo.toml", "[package]\nname='dep'\nversion='0.1.0'\nedition='2021'\n"),
        ("dep/src/lib.rs", dep.as_str()),
        ("src/lib.rs", &(lib + "pub fn a() -> u8 { dep::of_dep!() }\npub fn b() -> u8 { of_app!() }\n")),
        ("tests/it.rs", "#[test] fn a() { let v = app::of_app!(); assert_eq!(v, 1); }\n#[test] fn b() { let v = dep::of_dep!(); assert_eq!(v, 1); }\n"),
    ];
    let Some(mut e) = Edited::of_files("inlined_macros", &files) else { return };
    let [lib, test] = ["app/src/lib.rs", "tests/it.rs"].map(|end| {
        let is_it = |file: &&std::path::PathBuf| file.ends_with(end.trim_start_matches("app/")) && !file.components().any(|part| part.as_os_str() == "dep");
        e.texts.keys().find(is_it).unwrap().clone()
    });
    let got = [(&lib, "dep::|of_dep!"), (&lib, "{ |of_app!"), (&test, "app::|of_app!"), (&test, "dep::|of_dep!")].map(|(file, mark)| inlined(&mut e, file, mark));
    let expected = ["::dep::one()", "crate::one()", "({ ::app::one() })", "({ ::dep::one() })"].map(|text| Some(text.to_string()));
    assert_eq!(got, expected);
}

/// The text of the library after "Inline into all callers" at `mark`. None when it is not offered.
fn inlined_everywhere(name: &str, code: &str, mark: &str) -> Option<Option<String>> {
    let mut e = Edited::with(name, code)?;
    let file = e.lib.clone();
    let before = &code[..code.find(&mark.replace('|', "")).unwrap() + mark.find('|').unwrap()];
    let place = json!({ "line": before.matches('\n').count(), "character": before.rsplit('\n').next().unwrap().len() });
    let answer = e.ask("textDocument/codeAction", &file, mark, json!({ "range": { "start": place, "end": place }, "context": { "diagnostics": [] } }));
    let Some(action) = answer["result"].as_array().and_then(|all| all.iter().find(|action| action["title"] == "Inline into all callers")) else { return Some(None) };
    let action = if action["edit"].is_null() { e.ask("codeAction/resolve", &file, mark, action.clone())["result"].clone() } else { action.clone() };
    Some(e.after(&json!({ "result": action["edit"] })).map(|files| files[&file].clone()))
}

/// Faults of 0.7.2 in tower, anyhow, crypto-bigint and webbrowser.
#[test]
fn the_type_of_an_inlined_function_stays() {
    let _lock = lock_indexer_test();
    let builder = "pub struct Id;\npub struct B<L> { pub l: L }\nimpl B<Id> {\n    pub fn new() -> Self { B { l: Id } }\n}\npub fn f() -> B<Id> { B::<Id>::new() }\n";
    let Some(after) = inlined_everywhere("self_with_arguments", builder, "fn |new") else { return };
    assert!(after.as_ref().is_some_and(|text| text.contains("let ret: B<_> =")), "{after:?}");
    let slice = "fn n(args: &[&str]) -> usize { args.len() }\npub fn f(b: bool) -> usize { n(&[\"a\", if (b) { \"b\" } else { \"c\" }]) }\n";
    let after = inlined_everywhere("reference_to_a_list", slice, "fn |n").unwrap();
    assert!(after.as_ref().is_some_and(|text| text.contains("let args: &[&str] = &[")), "{after:?}");
    // Only the result of the function tells which type these are.
    let object = "pub trait T {}\nimpl T for u8 {}\npub struct W<X: ?Sized>(pub Box<X>);\nimpl W<dyn T> {\n    pub fn new() -> Self { W(Box::new(1u8)) }\n}\npub fn f() -> W<dyn T> { let w = W::<dyn T>::new(); w }\n";
    assert_eq!(inlined_everywhere("self_with_an_object", object, "fn |new").unwrap(), None);
    let wide = "pub struct U<const N: usize>(pub [u8; N]);\npub fn wide<const N: usize>(a: &[u8]) -> U<N> { U([a[0]; N]) }\nimpl<const N: usize> U<N> {\n    pub fn square(&self) -> Self { wide(&self.0) }\n    pub fn last(&self) -> u8 { let hi = self.square(); hi.0[0] }\n}\n";
    assert_eq!(inlined_everywhere("result_by_use", wide, "fn |square").unwrap(), None);
}
