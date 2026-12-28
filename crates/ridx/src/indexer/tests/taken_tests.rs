/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A rename keeps edited and untouched uses bound to their declarations.

use super::failed_build_tests::{index_opts, write};
use super::lsp_server::{place, Server};
use super::*;
use crate::indexer::driver::find_driver_binary;
use crate::indexer::orchestrate::try_run_indexing;
use serde_json::json;

#[test]
fn a_builder_would_take_an_existing_name() {
    use super::{macro_sources::MAKE, names_of_others_tests::WITH_MACROS, uses_left_out_tests::project_with};
    let _lock = lock_indexer_test();
    let code = "#[derive(macros::Make)]\npub struct Channel {pub size:u32}\npub struct PipeBuilder;\npub fn make(){let _=ChannelBuilder::default();}\n";
    let Some((mut e, files)) = project_with("ridx_taken_builder", &WITH_MACROS, &[("src/lib.rs", code), ("macros/src/lib.rs", MAKE)]) else { return };
    let file = &files[0].0;
    let answer = e.ask("textDocument/rename", file, "struct |Channel", json!({"newName":"Pipe"}));
    assert!(answer["error"]["message"].as_str().is_some_and(|msg| msg.contains("PipeBuilder") && msg.contains("lib.rs:3")), "{answer}");
    e.edit(file, &code.replace("PipeBuilder", "Spare"));
    let now = e.ask("textDocument/rename", file, "struct |Channel", json!({"newName":"Pipe"}));
    assert!(now["result"].is_object(), "{now}");
}

#[test]
fn taken_names_in_saved_and_edited_files() {
    let _lock = lock_indexer_test();
    let Some(driver) = find_driver_binary() else { return };
    let dir = new_test_dir("ridx_taken");
    let root = dir.0.canonicalize().unwrap().join("ws");
    write(&root, "Cargo.toml", "[package]\nname='taken'\nversion='0.1.0'\nedition='2021'\n");
    let cases = [
        ("mod a {pub fn new<T>(){}} use a::*; fn old(){} fn f(){new::<u8>();}","fn |old","new",true),
        ("macro_rules! make {($t:ty)=>{impl $t {fn old(){} const NEW:u8=1;}}}\nstruct W; make!(W);\nfn run(){W::old();}", "W::|old","NEW",true),
        ("macro_rules! make {($t:ty)=>{impl $t {fn new(){} const OLD:u8=1;}}}\nstruct W; make!(W);\nfn run(){let _=W::OLD;}", "W::|OLD","new",true),
        ("macro_rules! make {($t:ty)=>{impl $t {fn old(){} fn taken(){}}}}\nstruct W; make!(W);\n#[cfg(test)] fn from_test(){W::old();}", "W::|old","taken",true),
        ("macro_rules! make {($t:ty)=>{impl $t {fn old(){} fn taken(){}}}}\nstruct W; make!(W);\n#[cfg(not(test))] fn from_lib(){W::old();}", "W::|old","taken",true),
        ("struct S; trait T {fn call(&self){}} impl T for S{}\nfn nested(){impl S {fn old(&self){}}}\nimpl S {fn f(&self){self.call()}}", "fn |old","call",true),
        ("struct Wrap<T, const N: usize>(Vec<T>);\nimpl<T, const N: usize> Wrap<T, N> {fn old(&self){}}\ntrait A {fn f(self);}\nimpl<'a,T, const N: usize> A for &'a Wrap<T, N> {fn f(self){let _=self.0.iter();}}", "fn |old","iter",false),
        ("struct Wrap<T, const N: usize>(Vec<T>);\nimpl<T, const N: usize> core::ops::Deref for Wrap<T, N>{type Target=[T]; fn deref(&self)->&[T]{&self.0}}\nimpl<T, const N: usize> Wrap<T, N> {fn old(&self){}}\ntrait A {fn f(self);}\nimpl<'a,T, const N: usize> A for &'a Wrap<T, N> {fn f(self){let _=self.iter();}}", "fn |old","iter",true),
        ("macro_rules! make {($t:ty)=>{impl $t {fn old(){} fn taken(){}}}}\nstruct W; make!(W);\nfn use_it(){W::old();}", "W::|old","taken",true),
        ("struct Wrap<T>(Vec<T>);\nimpl<T> core::ops::Deref for Wrap<T>{type Target=[T]; fn deref(&self)->&[T]{&self.0}}\nimpl<T> Wrap<T> {fn old(&self){}}\ntrait A {fn f(self);}\nimpl<T> A for &Wrap<T> {fn f(self){let _=self.iter();}}", "fn |old","iter",true),
        ("macro_rules! do_it {()=>{}}\nfn run(f:u8){do_it!();let _=f;}", "run(f:u8){|do_it","f",false),
        ("use std::slice; fn old(){} fn f(){let _=slice::from_ref(&1);}", "fn |old","slice",false),
        ("struct Buffer; fn copy<T: Copy>(_:T){}", "struct |Buffer","Copy",true),
        ("struct Buffer; fn copy<T: core::marker::Copy>(_:T){}", "struct |Buffer","Copy",false),
        ("struct Problem; fn f() -> Result<(),Problem> { Ok(()) }","struct |Problem","Ok",true),
        ("struct Problem; fn f() -> Result<(),Problem> { Result::Ok(()) }","struct |Problem","Ok",false),
        ("struct Guard { n:u8 } fn f<I>(x:I) { let _=Guard{n:1}; }","f<|I","Guard",true),
        ("struct Guard; fn f<I>(x:I) { let _:self::Guard=Guard; }","f<|I","Guard",false),
        ("trait A {type Item; fn f(x:Self::Item)->Result<(),()>;}", "type |Item","Result",false),
        ("struct Wrap(Vec<u8>);\nimpl core::ops::Deref for Wrap{type Target=[u8]; fn deref(&self)->&[u8]{&self.0}}\nimpl Wrap {fn old(&self){} fn f(&self){let _=self.iter();}}", "fn |old","iter",true),
        ("struct S; impl S {fn a(){}} trait T {fn other(&self){}} impl T for S{} fn f(s:S){s.other()}", "fn |a","other",false),
        ("struct A(B); struct B; impl A {fn a(&self) {self.0.other();}} impl B {fn other(&self){}}", "fn |a","other",false),
        ("fn case(debug:&str, bin:&str) {assert_eq!(debug,bin);}", " |bin:", "str",false),
        ("mod x {pub fn other(){}} pub fn a(){} pub fn f(){use x::other;other();}", "fn |a","other",false),
        ("pub fn a(){} pub fn f(){fn other(){} other();}", "fn |a","other",false),
        ("pub fn invalid_suffix() {}", "fn |invalid_suffix","_",true),
        ("macro_rules! items {($a:ident,$b:ident)=>{struct $a;struct $b;}} items!(Alpha,Beta); fn f(_:Alpha){}", "_:|Alpha","Beta",true),
        ("macro_rules! flags {($a:ident,$b:ident)=>{struct F; impl F {const $a:u8=1; const $b:u8=2;}}} flags!(AB,ABC); fn f(){let _=F::AB;}", "F::|AB","ABC",true),
        ("struct S<T>(T); impl S<u8>{ fn a(&self){} } impl S<bool>{ fn other(&self){} } fn f(s:S<bool>){s.other()}", "fn |a", "other", false),
        ("struct S<T,U=bool>(T,U); impl S<u8> { fn a() {} } impl S<u8,bool> { fn other() {} }", "fn |a", "other", true),
        ("struct S<T,U=bool>(T,U); impl S<u8> { fn a() {} } impl S<u8,u16> { fn other() {} }", "fn |a", "other", false),
        ("struct S<T>(T); impl<T> S<&T> { fn a() {} } impl S<&u8> { fn other() {} }", "fn |a", "other", true),
        ("struct S<T=u8>(T); impl S { fn a() {} } impl S<u8> { fn other() {} }", "fn |a", "other", true),
        ("struct S<T=u8>(T); impl S { fn a() {} } impl S<u16> { fn other() {} }", "fn |a", "other", false),
        ("use std::string::String as Str; struct S<T>(T); impl S<Str> {fn a(){}} impl S<String> {fn other(){}}", "fn |a","other",true),
        ("mod m {pub struct Widget {pub n:u32}} use m::Widget; fn old() {}", "fn |old", "Widget", false),
        ("mod m {pub struct Widget(pub u32);} use m::Widget; fn old() {}", "fn |old", "Widget", true),
        ("pub fn foo() {} fn bar() { foo(); }", "fn |foo", "foo", false),
        ("struct S<T>(T); impl<T> S<Vec<T>> { fn a() {} } impl S<Vec<u8>> { fn other() {} }", "fn |a", "other", true),
        ("struct S; impl S { fn a() {} } impl self::S { fn other() {} }", "fn |a", "other", true),
        ("struct S; impl S { fn a() {} } mod inner {impl super::S { fn other() {} }}", "fn |a", "other", true),
        ("fn f(a:u32) {let other = 1; let _=other; let _=a;}", "f(|a", "other", true),
        ("struct S<T>(T); impl<T> S<Vec<T>> {fn a(){}} impl S<Option<u8>> {fn other(){}}","fn |a","other",false),
        ("fn f<'a,'b>(a:&'a u32,b:&'b u32) {}", "f<'|a", "b", true),
        ("fn f(a:u32) -> u32 { let other = 1; a }", "f(|a", "r#other", true),
        ("fn f<'a, T>(x: &'a T) {}", "a, |T", "a", false),
        ("struct S<T>(T); impl<T> S<T> { fn a() {} } impl S<u8> { fn other() {} }", "fn |a", "other", true),
        ("struct S<T>(T); impl<T> S<Vec<T>> { fn a() {} } impl S<u8> { fn other() {} }", "fn |a", "other", false),
        ("fn f(a:u32)->String { let other = 1; format!(\"{a} {other}\") }", "let |other", "a", true),
        ("fn f(a:u32)->u32 { let b = a; let other = b; other }", "let |b", "other", false),
        ("fn f(a:u32)->u32 { let other = a; other }", "f(|a", "other", false),
        ("fn f(a:u32)->u32 { let other = 1; a + other }", "; |a +", "other", true),
        ("fn f(a:u32) { let _ = |other:u32| other; let _ = a; }", "f(|a", "other", false),
        ("fn a() {}\nfn f() { let other=1; let _=other; }", "fn |a", "other", false),
        ("struct S {a:u32}\nimpl S {fn other(&self){}}", "{|a:", "other", false),
        ("struct S; struct T; impl S {fn a(&self){}} impl T {fn other(&self){}}", "fn |a", "other", false),
        ("enum E { A { x:u8 }, B { other:u8 } }", "{ |x:", "other", false),
        ("struct S { #[cfg(unix)] a:u32, #[cfg(windows)] other:u32 }", "] |a:", "other", false),
        ("mod m { pub fn a(){} } mod n {pub mod other {}} use m::a; use n::other;", "fn |a", "other", false),
        ("fn f(a:u32)->u32 { let other = 1; let _=other; a }", "f(|a", "other", true),
        ("fn f(a:u32)->u32 { let other = 1; let _=other; a }", "f(|a", "fresh", false),
        ("fn f(a:u32) -> u32 { let other = 1; a }", "f(|a", "a", false),
        ("pub fn f(a: u32) -> u32 {\n    let other = 1;\n    a + other\n}\n", "f(|a:", "other", true),
        ("pub fn f(other: u32) -> u32 {\n    let a = 1;\n    a + other\n}\n", "let |a", "other", true),
        ("pub fn f(a: u32) -> u32 {\n    let b = a;\n    {\n        let other = 1;\n        let _ = other;\n    }\n    b\n}\n", "f(|a:", "other", false),
        ("pub fn f(a: u32) -> u32 {\n    let b = a;\n    {\n        let other = 1;\n        let _ = other;\n    }\n    b\n}\n", "let |b", "other", false),
        ("pub fn f(a: u32) -> u32 {\n    let g = |other: u32| other + a;\n    g(1)\n}\n", "f(|a:", "other", true),
        ("pub struct S {\n    pub a: u32,\n}\npub fn f(a: u32, other: u32) -> S {\n    let _ = other;\n    S { a }\n}\n", "f(|a:", "other", true),
        ("pub fn f(a: u32) -> String {\n    let other = 1;\n    format!(\"{a} {other}\")\n}\n", "f(|a:", "other", true),
        ("pub fn a() {}\npub fn other() {}\n", "fn |a", "other", true),
        ("pub fn a() {}\npub mod m {\n    pub fn other() {}\n}\n", "fn |a", "other", false),
        ("pub fn a() {}\n#[allow(non_camel_case_types)]\npub struct other;\n", "fn |a", "other", true),
        ("pub fn a() {}\npub mod other {}\n", "fn |a", "other", false),
        ("mod m {\n    pub fn a() {}\n}\nmod n {\n    pub fn other() {}\n}\nuse m::a;\nuse n::other;\npub fn f() {\n    a();\n    other();\n}\n", "fn |a", "other", true),
        ("fn a() -> u32 {\n    1\n}\npub fn f(other: u32) -> u32 {\n    a() + other\n}\n", "fn |a", "other", true),
        ("pub const LIMIT: u32 = 1;\npub fn f(a: u32) -> u32 {\n    match a {\n        LIMIT => 1,\n        n => n,\n    }\n}\n", "const |LIMIT", "Other", false),
        ("pub enum E {\n    A,\n    Other,\n}\n", "    |A,", "Other", true),
        ("pub struct S;\nimpl S {\n    pub fn a(&self) {}\n}\nimpl S {\n    pub fn other(&self) {}\n}\n", "fn |a", "other", true),
        ("pub struct S;\nimpl S {\n    pub fn a(&self) -> u32 {\n        1\n    }\n}\npub trait T {\n    fn other(&self) -> u32 {\n        2\n    }\n}\nimpl T for S {}\npub fn f(s: S) -> u32 {\n    s.other() + s.a()\n}\n", "fn |a", "other", true),
        ("#[cfg(unix)]\npub fn a() {}\n#[cfg(windows)]\npub fn other() {}\n", "fn |a", "other", false),
        ("pub fn f() -> u32 {\n    'a: loop {\n        'other: loop {\n            if true {\n                break 'a 1;\n            }\n            break 'other;\n        }\n    }\n}\n", "'|a: loop", "'other", true),
        ("pub fn f<A, Other>(a: A, b: Other) -> (A, Other) {\n    (a, b)\n}\n", "f<|A,", "Other", true),
        ("pub struct A;\npub fn f(_: Option<u8>, _: A) {}\n", "struct |A", "Option", true),
        ("mod m {\n    pub fn other() -> u32 {\n        1\n    }\n}\nuse m::*;\nfn a() -> u32 {\n    2\n}\npub fn f() -> u32 {\n    other() + a()\n}\n", "fn |a", "other", true),
        ("struct S {a:u32, other:u32}", "{|a:", "other", true),
        ("fn a() {}\nstruct other {x:u8}", "fn |a", "other", false),
        ("struct S {a:u32}\nstruct T {other:u32}", "{|a:", "other", false),
        ("fn a() {}\nfn r#other() {}", "fn |a", "other", true),
    ];
    let mut modules = String::new();
    for (i, (text, ..)) in cases.iter().enumerate() {
        modules.push_str(&format!("mod case{i};\n"));
        write(&root, &format!("src/case{i}.rs"), text);
    }
    write(&root, "src/lib.rs", &modules);
    try_run_indexing(index_opts(&root, &dir.0.join("cas"), &driver)).expect("index");
    let mut server = Server::start(&root);
    let mut failures = Vec::new();
    for (i, (text, mark, new, refuse)) in cases.iter().enumerate() {
        let file = root.join(format!("src/case{i}.rs"));
        for prefix in ["", "// unsaved\n\n"] {
            let text = format!("{prefix}{text}");
            let uri = server.open_with(&file, &text);
            let (line, character) = place(&text, mark);
            let params = json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character},"newName":new});
            let answer = server.send(json!({"method":"textDocument/rename","params":params}));
            let why = answer["error"]["message"].as_str().unwrap_or_default();
            let blocked = answer["error"]["code"] == -32803
                && why.contains(new.trim_start_matches('\''))
                && (why.contains(&format!("case{i}.rs:")) || (*new == "_" && why.contains("identifier")));
            let ok = answer["result"]["changes"][uri.as_str()].as_array().is_some_and(|edits| !edits.is_empty());
            if (*refuse && !blocked) || (!*refuse && !ok) {
                failures.push(format!("{i} {mark} {prefix:?}: {answer}"));
            }
            server.notify(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn renamed_glob_imports() {
    use super::kept_settings_tests::Sample;
    use crate::lsp::protocol::path_to_uri;
    let _lock = lock_indexer_test();
    let files = [
        ("Cargo.toml", "[package]\nname='glob'\nversion='0.1.0'\nedition='2021'\n"),
        ("src/lib.rs", "mod a; mod b; mod c; mod d; mod e; mod f; mod g;\npub use a::*; pub use b::*;\npub struct Old;\n"),
        ("src/a.rs", "pub struct First;\n"),
        ("src/b.rs", "pub struct Second;\nstruct Private;\n"),
        ("src/c.rs", "use super::*;\nfn x(){let _=String::new();}\nfn y(_:crate::First){}\n"),
        ("src/d.rs", "use super::*;\nuse std::vec::Vec;\nfn z(_:Vec<u8>){}\n"),
        ("src/e.rs", "use super::*; // no_implicit_prelude\nfn Option(){} fn use_it(_:Option<i32>){}\nfn local<Box>(_:Box){}\n"),
        ("src/g.rs", "mod m {pub struct Source;} mod n {pub struct Used;}\nuse m::*; use n::*;\nfn y(_:Used){}\n"),
        ("src/f.rs", "fn block(){use super::*;\nlet _:Result<(),()>=Ok(());}\n"),
    ];
    let Some(mut s) = Sample::of("ridx_glob_conflict", &files) else { return };
    for (f, mark, to, conflict) in [
        ("src/lib.rs", "struct |Old", "String", "c.rs:2"),
        ("src/a.rs", "struct |First", "Second", "lib.rs:2"),
        ("src/a.rs", "struct |First", "Private", ""),
        ("src/lib.rs", "struct |Old", "Vec", ""),
        ("src/lib.rs", "struct |Old", "Box", ""),
        ("src/lib.rs", "struct |Old", "Option", "e.rs:2"),
        ("src/lib.rs", "struct |Old", "Result", "f.rs:2"),
        ("src/g.rs", "struct |Source", "Used", "g.rs:3"),
    ] {
        let (line, character) = place(&s.text_of(f), mark);
        let uri = path_to_uri(s.root.join(f).to_str().unwrap());
        let answer = s.server.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character},"newName":to}}));
        if conflict.is_empty() {
            assert!(answer["result"].is_object(), "{answer}");
        } else {
            assert!(answer["error"]["message"].as_str().is_some_and(|why| why.contains(conflict)), "{to}: {answer}");
        }
    }
}

#[test]
fn glob_competitors_and_prelude_values() {
    use super::kept_settings_tests::Sample;
    use crate::lsp::protocol::path_to_uri;
    let _lock = lock_indexer_test();
    let files = [
        ("Cargo.toml", "[package]\nname='imports'\nversion='0.1.0'\nedition='2021'\n"),
        ("src/lib.rs", "mod my; mod branches; mod collections; mod values; mod implicit; mod library;\n"),
        ("src/my.rs", "pub struct Old;\npub struct Record {pub data:u32}\n"),
        ("src/branches.rs", "mod b {pub struct Choice;} mod c {pub struct Choice;}\nuse crate::my::*;\n#[cfg(not(windows))] use b::*;\n#[cfg(windows)] use c::*;\n#[cfg(not(windows))] fn f(_:Choice){}\n#[cfg(windows)] fn f(_:Choice){}\n"),
        ("src/collections.rs","use crate::my::*; use std::collections::*;\nfn map(_:HashMap<u8,u8>){}\n"),
        ("src/values.rs","mod b {pub struct Unit; pub struct Tuple(pub u8); pub fn build(){}}\nuse crate::my::*; use b::*;\nfn construct(){let _ = Unit;\nlet _ = Tuple(1);\nbuild();}\n"),
        ("src/implicit.rs","use crate::my::*;\nfn test<F:Fn()>(x:Option<u8>){if let Some(_) = x {}\nlet _:Option<u8>=None;\nlet _:Result<u8,()>=Ok(1);\nlet _:Result<u8,()>=Err(());}\n"),
        ("src/library/mod.rs","pub struct Unpin;\nmod nested { use crate::my::*; fn f(){use super::Unpin; let _:Unpin;} }\n"),
    ];
    let Some(mut sample) = Sample::of("ridx_glob_values", &files) else { return };
    let uri = path_to_uri(sample.root.join("src/my.rs").to_str().unwrap());
    let mut failures = Vec::new();
    for (old, name, where_) in [
        ("Old", "Choice", if cfg!(windows) { "branches.rs:6" } else { "branches.rs:5" }),
        ("Old", "HashMap", "collections.rs:2"),
        ("Old", "Unit", "values.rs:3"),
        ("Old", "Tuple", "values.rs:4"),
        ("Old", "build", "values.rs:5"),
        ("Record", "build", ""),
        ("Old", "Some", "implicit.rs:2"),
        ("Old", "None", "implicit.rs:3"),
        ("Old", "Ok", "implicit.rs:4"),
        ("Old", "Err", "implicit.rs:5"),
        ("Old", "Fn", "implicit.rs:2"),
        ("Old", "Unpin", ""),
        ("Record", "Unit", ""),
        ("Record", "Some", ""),
    ] {
        let (line, character) = place(&sample.text_of("src/my.rs"), &format!("struct |{old}"));
        let answer =
            sample.server.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character},"newName":name}}));
        let ok = if where_.is_empty() { answer["result"].is_object() } else { answer["error"]["message"].as_str().is_some_and(|why| why.contains(where_)) };
        if !ok {
            failures.push(format!("{old} -> {name}: {answer}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn globs_respect_the_imports_namespace() {
    use super::kept_settings_tests::Sample;
    use crate::lsp::protocol::path_to_uri;
    let _lock = lock_indexer_test();
    let files = [
        ("Cargo.toml", "[package]\nname='spaces'\nversion='0.1.0'\nedition='2021'\n"),
        ("src/lib.rs", "mod a; mod b; mod c; mod d; mod e; mod g; mod h; mod i; mod j; mod l;\n"),
        ("src/a.rs", "pub fn old(){}\npub const OLD:u8=0;\npub static DATA:u8=1;\npub struct Record{pub x:u8}\n"),
        ("src/b.rs", "pub fn other(){} pub const NEW:u8=2; pub static MORE:u8=3; pub const COUNT:u8=4; pub struct UNIT; pub struct Type{pub y:u8}"),
        ("src/c.rs", "use crate::a::*; use crate::b::*;\nfn f(){other();\nlet _=NEW;\nlet _=MORE;}"),
        ("src/d.rs", "use crate::a::*; use crate::b::*; mod x {pub fn Type(){}} use x::Type;\nfn f(_:Type){}"),
        ("src/e.rs", "use crate::a::*; mod x {pub struct invoke{pub x:u8}} use x::invoke; mod y {pub fn invoke(){}} use y::*;\nfn f(){invoke();}"),
        ("src/g.rs", "use crate::a::*; use crate::b::*; struct Array<const N:u8>;\nfn f(_:Array<COUNT>){}"),
        ("src/h.rs", "pub use crate::b as Taken; pub use crate::b as Seen; mod x {pub struct Taken;}"),
        ("src/i.rs", "use crate::a::*; use crate::h::*; use crate::b::{self as Taken};\nfn f(){Taken::other();}\nfn g(){Seen::other();}"),
        ("src/j.rs", "use crate::a::*; use crate::b::*;\nfn f(_:Vec<UNIT>){}\nfn g(_:Added){}\nfn h(_:Vec<Added>){}"),
        ("src/l.rs", ""),
    ];
    let Some(mut s) = Sample::of("ridx_glob_spaces", &files) else { return };
    // One that the index does not have yet.
    s.edit("src/b.rs", format!("{}\npub struct Added; pub type Fresh=u8; pub enum E {{V {{}}}} pub use E::*;", s.text_of("src/b.rs")));
    s.edit("src/l.rs", "use crate::a::*; mod y {pub fn Fresh(){}} use y::*; use crate::b::Fresh; use crate::b::*;\nfn f(){Fresh();}\nfn g(){let _=V {};}\n".into());
    // And one of a new file that nobody has open.
    std::fs::write(s.root.join("src/k.rs"), "mod inner {pub struct Brought;}\nuse crate::a::*; use inner::*;\nfn h(_:Brought){}\n").unwrap();
    std::fs::write(s.root.join("src/lib.rs"), format!("{}mod k;\n", s.text_of("src/lib.rs"))).unwrap();
    let uri = path_to_uri(s.root.join("src/a.rs").to_str().unwrap());
    let mut failures = Vec::new();
    for (mark, to, conflict) in [
        ("fn |old", "other", "c.rs:2"),
        ("const |OLD", "NEW", "c.rs:3"),
        ("static |DATA", "MORE", "c.rs:4"),
        ("struct |Record", "Type", "d.rs:2"),
        ("fn |old", "invoke", "e.rs:2"),
        ("const |OLD", "COUNT", "g.rs:2"),
        ("struct |Record", "Seen", "i.rs:3"),
        ("struct |Record", "Taken", ""),
        ("const |OLD", "UNIT", ""),
        ("struct |Record", "Added", "j.rs:3"),
        ("const |OLD", "Added", ""),
        ("fn |old", "Fresh", "l.rs:2"),
        ("struct |Record", "V", "l.rs:3"),
        ("struct |Record", "Brought", "k.rs:3"),
        ("struct |Record", "other", ""),
        ("fn |old", "Type", ""),
    ] {
        let (line, character) = place(&s.text_of("src/a.rs"), mark);
        let answer = s.server.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character},"newName":to}}));
        let ok = if conflict.is_empty() { answer["result"].is_object() } else { answer["error"]["message"].as_str().is_some_and(|why| why.contains(conflict)) };
        if !ok {
            failures.push(format!("{mark} -> {to}: {answer}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn nested_and_conditional_imports() {
    use super::kept_settings_tests::Sample;
    use crate::lsp::protocol::path_to_uri;
    let _lock = lock_indexer_test();
    let lib = "pub struct Old;\nmod inner;\n";
    let files = [
        ("Cargo.toml", "[package]\nname='nested'\nversion='0.1.0'\nedition='2021'\n[features]\na=[]\n"),
        ("src/lib.rs", lib),
        ("src/inner.rs", "use super::*;\nfn f(){use std::string::String; let _=String::new();}\n#[cfg(feature=\"a\")] use std::vec::Vec;\nfn g(_:Vec<u8>){}\n"),
    ];
    let Some(mut s) = Sample::of("ridx_nested_imports", &files) else { return };
    let uri = path_to_uri(s.root.join("src/lib.rs").to_str().unwrap());
    let mut failures = Vec::new();
    for (name, conflict) in [("String", ""), ("Vec", "inner.rs:4"), ("Option", "added.rs:2")] {
        if name == "Option" {
            s.edit("src/lib.rs", format!("{lib}mod added;\n"));
            s.edit("src/added.rs", "use super::*;\nfn f(_:Option<u8>){}\n".into());
        }
        let answer = s.server.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":uri},"position":{"line":0,"character":11},"newName":name}}));
        let ok = if conflict.is_empty() { answer["result"].is_object() } else { answer["error"]["message"].as_str().is_some_and(|why| why.contains(conflict)) };
        if !ok {
            failures.push(format!("{name}: {answer}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn taken_in_another_impl() {
    let _lock = lock_indexer_test();
    let Some(driver) = find_driver_binary() else { return };
    let dir = new_test_dir("ridx_taken_impl");
    let root = dir.0.canonicalize().unwrap().join("ws");
    write(&root, "Cargo.toml", "[package]\nname='taken'\nversion='0.1.0'\nedition='2021'\n");
    write(&root, "src/lib.rs", "mod a; mod b; mod c; pub struct S; pub struct T;");
    write(
        &root,
        "src/c.rs",
        "trait Called { fn existing(&self) {} }\nimpl Called for crate::S {}\nfn call(s:crate::S) {s.existing();}\n#[cfg(feature=\"more\")] impl crate::S {pub fn gated(&self){}}",
    );
    let text = "impl crate::S {pub fn fresh(&self){} pub const OLD:u8=1;}";
    write(&root, "src/a.rs", text);
    write(&root, "src/b.rs", "use crate::S;\nimpl S {pub fn busy(&self){} pub const NEW:u8=0;}\nimpl crate::T {pub fn free(&self){}}");
    try_run_indexing(index_opts(&root, &dir.0.join("cas"), &driver)).unwrap();
    let mut server = Server::start(&root);
    let uri = server.open(&root.join("src/a.rs"));
    let (line, character) = place(text, "fn |fresh");
    let mut rename =
        |new: &str| server.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character},"newName":new}}));
    let ok = rename("free");
    assert!(ok["result"].is_object(), "{ok}");
    let blocked = rename("busy");
    assert!(blocked["error"]["message"].as_str().is_some_and(|why| why.contains("b.rs:2")), "{blocked}");
    for name in ["existing", "gated"] {
        let result = rename(name);
        assert!(result["error"]["message"].as_str().is_some_and(|why| why.contains("c.rs:")), "{name}: {result}");
    }
    let (l, c) = place(text, "const |OLD");
    let clash = server.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":uri},"position":{"line":l,"character":c},"newName":"NEW"}}));
    assert!(clash["error"]["message"].as_str().is_some_and(|why| why.contains("b.rs:2")), "{clash}");
    server.open_with(&root.join("src/b.rs"), "use crate::S;\n\nimpl S {pub fn added(&self){}}");
    let params = json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character},"newName":"added"});
    let live = server.send(json!({"method":"textDocument/rename","params":params}));
    assert!(live["error"]["message"].as_str().is_some_and(|why| why.contains("b.rs:3")), "{live}");
}
