/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Incoming and outgoing ranges agree for indexed and edited function values.
use super::{kept_settings_tests::Sample, lock_indexer_test, lsp_server::place};
use crate::lsp::protocol::path_to_uri;
use serde_json::json;
use std::collections::BTreeSet;

const SRC: &str = r#"#![allow(unused)]
mod a {
    pub fn name(x:u32) -> u32 { x+1 }
}
use a::name;
struct Hooks { cb: fn(u32)->u32 }
fn direct() { let _ = name(1); }
fn mapped() { let _ = Some(1).map(name); }
fn bound() { let f = name; }
fn imported() { use a::name; }
fn stored() { let _ = Hooks { cb: name }; }
fn indirect() { let f = name; let _ = f(1); }
fn typed() { let cb: fn(u32) -> u32 = name; }
fn casted() { let cb = name as fn(u32) -> u32; }
fn returned() -> fn(u32)->u32 { return name; }
fn other(x:u32)->u32 { x }
fn array() { let _arr: [fn(u32)->u32;2] = [name,other]; }
fn parens() { let _ = (name)(1); }
const F: fn(u32)->u32 = name;
struct T;
impl T { fn go(&self) {} }
fn method() { let _f = T::go; }
fn closure() { let _f = || name(1); }
fn both() { use a::name; let _ = name(1); }
"#;

fn edges(s: &mut Sample, name: &str, incoming: bool) -> BTreeSet<(String, u64, u64)> {
    let file = "src/lib.rs";
    let text = s.text_of(file);
    let (line, character) = place(&text, &format!("fn |{name}("));
    let uri = path_to_uri(s.root.join(file).to_str().unwrap());
    let answer = s.server.send(json!({"method":"textDocument/prepareCallHierarchy","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character}}}));
    let item = &answer["result"][0];
    assert_eq!(item["name"], name, "{answer}");
    let (method, side) = if incoming { ("callHierarchy/incomingCalls", "from") } else { ("callHierarchy/outgoingCalls", "to") };
    let response = s.server.send(json!({"method":method,"params":{"item":item}}));
    let mut edges = BTreeSet::new();
    for edge in response["result"].as_array().unwrap() {
        for span in edge["fromRanges"].as_array().unwrap() {
            let at = &span["start"];
            assert!(edges.insert((edge[side]["name"].as_str().unwrap().to_string(), at["line"].as_u64().unwrap(), at["character"].as_u64().unwrap())), "duplicate in {response}");
        }
    }
    edges
}

#[test]
fn function_values_in_both_directions() {
    let _lock = lock_indexer_test();
    let Some(mut s) = Sample::of("ridx_caller_values", &[("Cargo.toml", "[package]\nname='callbacks'\nversion='0.1.0'\nedition='2021'\n"), ("src/lib.rs", SRC)]) else { return };
    let mut failures = Vec::new();
    for edited in [false, true] {
        if edited {
            s.edit("src/lib.rs", SRC.replace("() {", "() {  ").replace(" { return", " {   return"));
        }
        for (callee, callers) in
            [("name", &["direct", "mapped", "bound", "stored", "indirect", "typed", "casted", "returned", "array", "parens", "closure", "both"][..]), ("go", &["method"][..])]
        {
            let incoming = edges(&mut s, callee, true);
            let text = s.text_of("src/lib.rs");
            let expected = callers
                .iter()
                .map(|&caller| {
                    let (line, body) = text.lines().enumerate().find(|(_, l)| l.starts_with(&format!("fn {caller}("))).unwrap();
                    (caller.to_string(), line as u64, body.rfind(callee).unwrap() as u64)
                })
                .collect::<BTreeSet<_>>();
            if incoming != expected {
                failures.push(format!("edited={edited} {callee} missing {:?} extra {:?}", expected.difference(&incoming), incoming.difference(&expected)));
            }
            for (caller, l, c) in expected {
                let outgoing = edges(&mut s, &caller, false);
                let hits: Vec<_> = outgoing.iter().filter(|(n, _, _)| n == callee).collect();
                if hits != [&(callee.to_string(), l, c)] {
                    failures.push(format!("edited={edited} {caller} -> {outgoing:?}"));
                }
            }
        }
        assert!(edges(&mut s, "imported", false).is_empty());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn macro_arguments_and_aliases_in_both_directions() {
    let _lock = lock_indexer_test();
    let src = r#"pub mod m {pub fn name(x:u8)->u8{x}}
use m::name;
use m::name as alias;
macro_rules! pass { ($f:expr)=>{$f(1)}; }
fn in_vec() { let _:Vec<fn(u8)->u8>=vec![name]; }
fn in_vec_two() { let _:Vec<fn(u8)->u8>=vec![m::name, name]; }
fn in_assert() { assert_eq!(Some(1).map(name),Some(1)); }
fn in_own_macro() { pass!(name); }
fn called_in_assert() { assert_eq!(name(1),1); }
fn by_alias() { let _=Some(1).map(alias); }
fn called_by_alias() { alias(1); }
fn let_in_macro() { println!("{}", {let f=name; f(1)}); }
fn text_only() { println!("name {}", stringify!(name)); }
"#;
    let Some(mut s) = Sample::of("ridx_macro_values", &[("Cargo.toml", "[package]\nname='macros'\nversion='0.1.0'\nedition='2021'\n"), ("src/lib.rs", src)]) else { return };
    let mut failures = Vec::new();
    for edited in [false, true] {
        if edited {
            s.edit("src/lib.rs", src.replace("() {", "() {  "));
        }
        let incoming = edges(&mut s, "name", true);
        for caller in ["in_vec", "in_vec_two", "in_assert", "in_own_macro", "called_in_assert", "by_alias", "called_by_alias", "let_in_macro", "text_only"] {
            let expected = match caller {
                "in_vec_two" => 2,
                "text_only" => 0,
                _ => 1,
            };
            let from = incoming.iter().filter(|(n, _, _)| n == caller).map(|(_, l, c)| (*l, *c)).collect::<Vec<_>>();
            let to = edges(&mut s, caller, false).into_iter().filter(|(n, _, _)| n == "name").map(|(_, l, c)| (l, c)).collect::<Vec<_>>();
            if from.len() != expected || from != to {
                failures.push(format!("{edited} {caller} {from:?} {to:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn only_the_nearest_function_body_owns_a_use() {
    let _lock = lock_indexer_test();
    let src="pub const fn name() {}\nfn holder() { let f = holder; }\nfn signature(_: [u8; { let f = name; name(); 0 }]) {}\nfn outer() {\n    fn inner() { let f = name; name(); }\n    let c = || name();\n}\nfn same() { fn nested() { name(); } }\nfn enclosing() { const X: () = name(); }\n";
    let Some(mut s) = Sample::of("ridx_nearest_caller", &[("Cargo.toml", "[package]\nname='nested'\nversion='0.1.0'\nedition='2021'\n"), ("src/lib.rs", src)]) else { return };
    let mut failures = Vec::new();
    for edit in [false, true] {
        if edit {
            s.edit("src/lib.rs", src.replace("{ ", "{  "));
        }
        for (name, inc, want) in [
            ("holder", true, &["holder"][..]),
            ("holder", false, &["holder"][..]),
            ("signature", false, &[][..]),
            ("outer", false, &["name"][..]),
            ("inner", false, &["name", "name"][..]),
            ("enclosing", false, &[][..]),
            ("same", false, &[][..]),
            ("nested", false, &["name"][..]),
            ("name", true, &["inner", "inner", "nested", "outer"][..]),
        ] {
            let got = edges(&mut s, name, inc).into_iter().map(|v| v.0).collect::<Vec<_>>();
            if got != want {
                failures.push(format!("edited={edit} {name} incoming={inc} {got:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn functions_that_are_written_in_the_calls_of_macros() {
    let _lock = lock_indexer_test();
    let src = "macro_rules! made { ($($a:tt)*) => { $($a)* }; }
pub fn helper() {}
pub fn outer() {
    made! {
        fn inner() { helper(); }
    }
    inner();
}
made! {
    pub fn top() { helper(); }
}
pub struct S;
made! {
    impl S {
        pub fn method(&self) { helper(); }
    }
}
";
    let Some(mut s) = Sample::of("ridx_written_callers", &[("Cargo.toml", "[package]\nname='written'\nversion='0.1.0'\nedition='2021'\n"), ("src/lib.rs", src)]) else { return };
    for edited in [false, true] {
        if edited {
            s.edit("src/lib.rs", src.replace("{ helper", "{   helper"));
        }
        for (name, is_incoming, want) in [
            ("helper", true, &["inner", "method", "top"][..]),
            ("inner", false, &["helper"][..]),
            ("top", false, &["helper"][..]),
            ("method", false, &["helper"][..]),
            ("outer", false, &["inner"][..]),
        ] {
            let got = edges(&mut s, name, is_incoming).into_iter().map(|edge| edge.0).collect::<Vec<_>>();
            assert_eq!(got, want, "edited={edited} {name} incoming={is_incoming}");
        }
    }
}
