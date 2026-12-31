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
use crate::lsp::editing::tests::code_action_assists_tests::assert_rustc_compiles;
use serde_json::{json, Value};
use std::path::Path;

/// The action `title` at `mark` of `file`.
fn action(e: &mut Edited, file: &Path, mark: &str, title: &str) -> Option<Value> {
    let before = &e.texts[file][..e.texts[file].find(&mark.replace('|', ""))? + mark.find('|')?];
    let place = json!({ "line": before.matches('\n').count(), "character": before.rsplit('\n').next()?.len() });
    let more = json!({ "range": { "start": place, "end": place }, "context": { "diagnostics": [] } });
    let answer = e.ask("textDocument/codeAction", file, mark, more);
    answer["result"].as_array()?.iter().find(|action| action["title"] == title).cloned()
}

/// The text that "Inline macro" puts in place of the call at `mark` of `file`.
fn inlined(e: &mut Edited, file: &Path, mark: &str) -> Option<String> {
    let action = action(e, file, mark, "Inline macro")?;
    let edits = action["edit"]["changes"].as_object()?.values().next()?.clone();
    Some(edits[0]["newText"].as_str()?.to_string())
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
    let expected = ["::dep::one()", "crate::one()", "{ ::app::one() }", "{ ::dep::one() }"].map(|text| Some(text.to_string()));
    assert_eq!(got, expected);
}

/// The text of the library after "Inline into all callers" at `mark`. None when it is not offered.
fn inlined_everywhere(name: &str, code: &str, mark: &str) -> Option<Option<String>> {
    Some(all_inlined(&mut Edited::with(name, code)?, mark))
}

fn all_inlined(e: &mut Edited, mark: &str) -> Option<String> {
    let file = e.lib.clone();
    let mut action = action(e, &file, mark, "Inline into all callers")?;
    if action["edit"].is_null() {
        action = e.ask("codeAction/resolve", &file, mark, action)["result"].clone();
    }
    e.after(&json!({ "result": action["edit"] })).map(|files| files[&file].clone())
}

const PLAIN: &str = r##"#![deny(unused_parens)]
macro_rules! own { ($e:expr) => { $e + 1 } }
pub struct S(u8);
impl S {
    fn method(&self) -> u8 { self.0 }
    fn make() -> Self { S(1) }
    fn count(a: u8) -> u8 { a + 1 }
    pub fn uses(&self) -> u8 { let s = S::make(); let n = S::count(2); n + s.0 + self.method() }
}
pub struct Mask<const N: usize>([u8; N]);
impl<const N: usize> Mask<N> {
    fn size() -> usize { N }
    pub fn whole(&self) -> usize { let n = Mask::<N>::size(); n + self.0.len() }
}
fn generic<T: Copy>(a: T) -> T { a }
fn borrows(a: &[u8]) -> &[u8] { &a[1..] }
fn by_macro(a: u8) -> u8 { own!(a) }
fn spaced(a: u8) -> u8 { own !(a) }
macro_rules! matches { ($e:expr) => { $e } }
fn shadowed(a: u8) -> u8 { matches!(a) }
fn here() -> u32 { line!() }
#[track_caller]
fn attributed(a: u8) -> u8 { a + 1 }
fn tried(a: Option<u8>) -> Option<u8> { Some(a? + 1) }
fn nested(a: u8) -> u8 { a + 1 }
fn never(a: u8) -> ! { panic!("{a}") }
pub fn fails() { never(1) }
fn pair(a: u8) -> Option<(u8, u8)> { Some((a, 1)) }
fn last(a: Byte) -> u8 { a + 1 }
type Byte = u8;
impl Default for S {
    fn default() -> S {
        fn inner(a: u8) -> u8 { a + 1 }
        S(inner(1))
    }
}
fn first(a: Option<u8>) -> u8 { let get = move || { if a.is_none() { return 0; } 1 }; get() }
fn half(a: usize) -> usize { a / 2 }
fn quarter(a: usize) -> usize { half(a) / 2 }
pub fn hidden_name(a: usize) -> usize { let half = half(a); half + quarter(a) }
fn bytes(a: &[u8]) -> usize { a.len() }
fn said(a: Option<&str>) -> usize { a.map_or(0, str::len) }
pub fn arms(a: Option<u8>) -> usize {
    let n = match a { Some(1) => bytes(b"()"), _ => bytes(b"a") };
    n + usize::from(first(a)) + said(Some(1).map(|n: u8| n.to_string()).as_deref())
}
fn sum(a: &u8, b: u8) -> u8 { *a + b }
fn wide(text: &str) -> usize { text.len() }
fn positive(v: i32) -> bool { match v { n if n > 0 => true, _ => false } }
pub fn either(v: i32) -> bool { positive(v) || positive(-v) }
fn combine(x: usize, y: usize) -> usize { x + y * 2 }
fn empty(a: &[u8]) -> u64 { if a.is_empty() { 1 } else { 2 } }
fn hidden(text: &str) -> std::str::Chars { text.chars() }
fn of_list(a: &[usize]) -> std::slice::Iter<usize> { a.iter() }
pub fn arguments() -> usize {
    let x = 4;
    let n = empty(&[]);
    combine(10, x) + n.to_le_bytes().len() + hidden(&String::from("a")).count() + of_list(&[x, n as usize]).count()
}
fn coerced(v: &str) -> bool { matches(v) }
fn matches(v: &str) -> bool { v == "a" }
pub fn by_reference(v: &String) -> bool { if coerced(v) { return coerced(v); } v.is_empty() }
fn checked(a: usize) -> bool { a > 1 }
fn elsewhere(a: usize) -> usize { a + 1 }
#[cfg(any())]
pub fn other_configuration() -> usize { elsewhere(1) }
pub fn head(a: usize) -> usize { if checked(a) { elsewhere(a) } else { a } }
pub fn places(p: *const u8) -> usize {
    let by_closure = |text| wide(text);
    by_closure("a") + usize::from(sum(unsafe { &(*p) }, 1))
}
#[doc(alias = "crate::in_text")]
fn in_text(a: u8) -> u8 { a + 1 }
pub fn more(a: u8) -> u8 {
    let Some((b, _)) = pair(a) else { return attributed(a) };
    if b > 1 {
        return tried(Some(b)).unwrap_or(0);
    }
    let c = in_text(b);
    if c > 9 {
        return c;
    }
    last(b)
}
fn early(a: u8) -> Option<u8> { if a > 1 { return None; } Some(a) }
fn noted(a: u8) -> u8 {
    a + 1 // one more
}
fn listed(a: u8) -> usize { vec![a].len() }
pub fn all(v: &[u8]) -> (u8, usize, u8, u32) {
    let n = noted(early(1).unwrap_or(2));
    (generic(n), borrows(v).len() + listed(3), by_macro(4) + spaced(5) + shadowed(6), here())
}
#[cfg(not(any()))]
pub mod gated {
    fn only(a: u8) -> u8 { let only = a + 1; only }
    pub fn f() -> u8 { let n = only(1); if n > 1 { return only(n); } super::nested(1) }
}
"##;

/// A body whose meaning hangs on the call stays where it is. All others compile in place of the calls, and the function goes.
#[test]
fn only_a_plain_function_is_inlined() {
    let _lock = lock_indexer_test();
    let Some(mut e) = Edited::with("plain_functions", PLAIN) else { return };
    for name in [
        "method",
        "make",
        "size",
        "generic",
        "borrows",
        "by_macro",
        "spaced",
        "shadowed",
        "here",
        "attributed",
        "tried",
        "nested",
        "never",
        "in_text",
        "elsewhere",
        "quarter",
        "said",
        "hidden",
        "of_list",
    ] {
        assert_eq!(all_inlined(&mut e, &format!("fn |{name}")), None, "{name}");
    }
    for name in ["count", "early", "noted", "listed", "only", "pair", "last", "sum", "wide", "coerced", "inner", "first", "bytes", "checked", "combine", "empty", "positive"] {
        let after = all_inlined(&mut e, &format!("fn |{name}")).unwrap_or_else(|| panic!("{name} is not offered"));
        assert!(!after.contains(&format!("fn {name}")), "{name}:\n{after}");
        assert_rustc_compiles(&after, name);
    }
}

/// Faults of 0.7.2 in tower, anyhow, crypto-bigint and webbrowser.
#[test]
fn the_type_of_an_inlined_function_stays() {
    let _lock = lock_indexer_test();
    let slice = "fn n(args: &[&str]) -> usize { args.len() }\npub fn f(b: bool) -> usize { n(&[\"a\", if (b) { \"b\" } else { \"c\" }]) }\n";
    let Some(after) = inlined_everywhere("reference_to_a_list", slice, "fn |n") else { return };
    assert!(after.as_ref().is_some_and(|text| text.contains("let args: &[&str] = &[")), "{after:?}");
    // Only the result of the function tells which type these are.
    let object = "pub trait T {}\nimpl T for u8 {}\npub struct W<X: ?Sized>(pub Box<X>);\nimpl W<dyn T> {\n    pub fn new() -> Self { W(Box::new(1u8)) }\n}\npub fn f() -> W<dyn T> { let w = W::<dyn T>::new(); w }\n";
    assert_eq!(inlined_everywhere("self_with_an_object", object, "fn |new").unwrap(), None);
    let wide = "pub struct U<const N: usize>(pub [u8; N]);\npub fn wide<const N: usize>(a: &[u8]) -> U<N> { U([a[0]; N]) }\nimpl<const N: usize> U<N> {\n    pub fn square(&self) -> Self { wide(&self.0) }\n    pub fn last(&self) -> u8 { let hi = self.square(); hi.0[0] }\n}\n";
    assert_eq!(inlined_everywhere("result_by_use", wide, "fn |square").unwrap(), None);
}

/// Faults of the second round: http, httparse, serde_with and snafu.
#[test]
fn what_an_inlined_body_would_lose_or_not_reach() {
    let _lock = lock_indexer_test();
    let square = "fn sq(a: usize) -> usize { let b = a * a; b + 1 }\npub fn f(a: usize) -> usize { let n = sq(a + 1); n }\n";
    let Some(after) = inlined_everywhere("no_parentheses", square, "fn |sq") else { return };
    assert!(after.as_ref().is_some_and(|text| text.contains("let n = { let a: usize = a + 1;")), "{after:?}");
    let joined = "use std::marker::PhantomData;\npub struct J<A>(PhantomData<A>);\nimpl<A> J<A> {\n    pub fn new() -> Self { J(PhantomData) }\n    pub fn n(&self) -> usize { std::mem::size_of::<A>() }\n}\npub fn f() -> usize { J::<u16>::new().n() }\n";
    assert_eq!(inlined_everywhere("arguments_of_the_type", joined, "fn |new").unwrap(), None);
    let files = [
        ("Cargo.toml", "[package]\nname='app'\nversion='0.1.0'\nedition='2021'\n"),
        ("src/lib.rs", "mod inert;\npub use inert::Back;\npub fn f() -> Option<Back> { Some(Back::make()) }\n"),
        ("src/inert.rs", "pub struct Back(());\nimpl Back {\n    pub fn make() -> Self { Back(()) }\n}\n"),
        (
            "src/docs.rs",
            "macro_rules! constants { ($($(#[$doc:meta])* $name:ident;)*) => { $($(#[$doc])* pub const $name: u8 = 1;)* } }\nconstants! {\n    /// The first.\n    ONE;\n}\n",
        ),
    ];
    let mut files = files.map(|(file, text)| (file, text.to_string()));
    files[1].1.push_str("pub mod docs;\n");
    let files: Vec<(&str, &str)> = files.iter().map(|(file, text)| (*file, text.as_str())).collect();
    let mut e = Edited::of_files("private_constructor", &files).unwrap();
    let [inert, docs] = ["src/inert.rs", "src/docs.rs"].map(|end| e.texts.keys().find(|file| file.ends_with(end)).unwrap().clone());
    // The field of `Back` is private to its module, and the call is in another file.
    assert_eq!(action(&mut e, &inert, "fn |make", "Inline into all callers"), None);
    assert_eq!(inlined(&mut e, &docs, "|constants! {"), None);
}

/// Faults of the third round: enum-map, tokenizers, webbrowser, thiserror and httparse.
#[test]
fn what_a_macro_returns_and_what_a_list_is_of() {
    let _lock = lock_indexer_test();
    let returns = "macro_rules! first { ($e:expr) => { [$e] } }\nfn read() -> Result<u8, ()> { Err(()) }\nfn all() -> Result<(), ()> { let _ = first![read()?]; Ok(()) }\npub fn f() -> bool { let r = all(); r.is_ok() }\n";
    let Some(after) = inlined_everywhere("macro_that_returns", returns, "fn |all") else { return };
    assert_eq!(after, None);
    let empty = "fn count<'a, I: IntoIterator<Item = &'a u8>>(i: I) -> usize { i.into_iter().map(|&a| a as usize).sum() }\npub fn f() -> usize { let n = count(&[]); n }\n";
    assert_eq!(inlined_everywhere("empty_list", empty, "fn |count").unwrap(), None);
    let block =
        "macro_rules! or_none { ($e:expr) => {{ match $e { Some(a) => a, None => return None } }} }\npub fn f(a: Option<u8>) -> Option<u8> { let b = or_none!(a); Some(b) }\n";
    let mut e = Edited::with("macro_with_a_block", block).unwrap();
    let file = e.lib.clone();
    let text = inlined(&mut e, &file, "= |or_none!").unwrap();
    assert!(text.starts_with("{ match a") || text.starts_with("{match a"), "{text}");
    let files = [
        ("Cargo.toml", "[package]\nname='app'\nversion='0.1.0'\nedition='2021'\n"),
        ("src/lib.rs", "use std::io::Result;\npub mod other;\npub fn open(a: u8) -> Result<()> { let _ = a; Ok(()) }\n"),
        ("src/other.rs", "pub fn f() -> bool { let r = crate::open(1); r.is_ok() }\n"),
    ];
    let mut e = Edited::of_files("alias_of_std", &files).unwrap();
    let file = e.lib.clone();
    // The call is in another file, where `Result` is another type.
    assert_eq!(action(&mut e, &file, "fn |open", "Inline into all callers"), None);
}
