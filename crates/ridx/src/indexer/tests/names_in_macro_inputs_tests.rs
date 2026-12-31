/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Unedited names in macro calls and generated users of re-exports.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::names_of_others_tests::WITH_MACROS;
use serde_json::json;

#[test]
fn a_function_in_matches_does_not_use_a_macro_of_the_same_name() {
    let _lock = lock_indexer_test();
    let code = "macro_rules! aa { ($e:expr) => { $e }; }
pub fn aa() -> u8 { aa!(1) }
pub fn g() -> bool { matches!(aa, _) }
";
    let Some(mut e) = Edited::with("item_in_matches", code) else { return };
    let file = e.lib.clone();
    for text in [code.to_string(), format!("// new\n{code}")] {
        if text != code {
            e.edit(&file, &text);
        }
        assert_eq!(e.renamed(&file, "macro_rules! |aa", "other")[&file], text.replace("! aa ", "! other ").replace("aa!(", "other!("));
    }
}

#[test]
fn a_value_passed_to_a_macro_does_not_name_a_macro() {
    let _lock = lock_indexer_test();
    let text = "macro_rules! consume { ($v:expr) => { $v }; }
macro_rules! foo { () => { 1 }; }
pub fn f(foo: u8) -> u8 { consume!(foo) + foo!() }";
    let Some(mut e) = Edited::with("value_not_macro", text) else { return };
    let renamed = e.renamed(&e.lib.clone(), "macro_rules! |foo", "one");
    assert_eq!(renamed[&e.lib], text.replace("! foo ", "! one ").replace("foo!()", "one!()"));
}

#[test]
fn check_an_argument_even_when_asked_at_a_use() {
    let _lock = lock_indexer_test();
    let text = "macro_rules! require { ($t:ty: $b:ident) => { const _: Option<$t> = None; }; }
pub enum Entry { First }
require!(Entry: Copy);
pub fn get() -> Entry { Entry::First }";
    let Some(mut e) = Edited::with("enum_as_argument", text) else { return };
    let answer = e.ask("textDocument/rename", &e.lib.clone(), "-> |Entry", json!({"newName":"Choice"}));
    if let Some(after) = e.after(&answer) {
        assert!(after[&e.lib].contains("require!(Choice:"), "{answer}");
    } else {
        assert_eq!(answer["error"]["code"], -32803, "{answer}");
    }
}

#[test]
fn a_type_in_a_macro_that_is_not_found_is_not_left_behind() {
    let _lock = lock_indexer_test();
    // As `assert_impl_all!` in a test whose dependency is missing: the index knows nothing of the call.
    for item in ["pub struct Row;", "pub enum Row { One }", "pub union Row { one: u8 }", "pub type Row = u8;", "pub trait Row {}"] {
        let code =
            format!("{item}\nmacro_rules! known {{ ($t:ident) => {{}} }}\nknown!(Row);\n#[cfg(test)]\nmod tests {{\n    use super::*;\n    nothing::assert_all!(Row: Send);\n}}\n");
        let Some(mut e) = Edited::with("type_in_unknown_macro", &code) else { return };
        let mark = format!("{} |Row", item.split(" Row").next().unwrap());
        let answer = e.ask("textDocument/rename", &e.lib.clone(), &mark, json!({"newName":"Line"}));
        assert_eq!(answer["error"]["code"], -32803, "{item}: {answer}");
        assert!(answer["error"]["message"].as_str().unwrap().contains("line 7"), "{item}: {answer}");
    }
    let code = "pub struct Row;\nmacro_rules! sized { ($t:ident: $b:ident) => { const _: Option<$t> = None; }; }\nsized!(Row: Copy);\n";
    let Some(mut e) = Edited::with("type_in_known_macro", code) else { return };
    assert_eq!(e.renamed(&e.lib.clone(), "struct |Row", "Line")[&e.lib], code.replace("Row", "Line"));
}

#[test]
fn items_of_two_blocks_are_renamed_apart() {
    let _lock = lock_indexer_test();
    for (item, used) in [("macro_rules! aa { () => {}; }", "aa!();"), ("const fn aa() {}", "aa();"), ("struct aa;", "let _ = aa;"), ("enum aa {}", "let _: Option<aa> = None;")] {
        let block = format!("const _: () = {{\n    {item}\n    {used}\n}};\n");
        let code = format!("{block}{block}");
        let Some(mut e) = Edited::with("two_blocks", &code) else { return };
        let mark = format!("{}\n    {used}\n}};\nconst", item.replace("aa", "|aa"));
        assert_eq!(e.renamed(&e.lib.clone(), &mark, "bb")[&e.lib], format!("{}{block}", block.replace("aa", "bb")), "{item}");
    }
    // The second definition takes the place of the first from there on.
    let code = "macro_rules! aa { () => {}; }\naa!();\nmacro_rules! aa { (1) => {}; }\naa!(1);\n";
    let Some(mut e) = Edited::with("macro_again", code) else { return };
    assert_eq!(e.renamed(&e.lib.clone(), "macro_rules! |aa { () ", "bb")[&e.lib], code.replacen("aa", "bb", 2));
}

#[test]
fn importing_a_module_in_another_test_does_not_declare_it_here() {
    let _lock = lock_indexer_test();
    let files = [
        ("Cargo.toml", "[package]\nname='app'\nversion='0.1.0'\nedition='2021'\n"),
        ("src/lib.rs", "pub mod subscriber { pub fn mock() {} }"),
        ("tests/span.rs", "use app::*;\n#[test] fn here() { let subscriber=subscriber::mock(); let _=subscriber; }"),
        ("tests/other.rs", "use app::subscriber;\n#[test] fn other() { subscriber::mock(); }"),
    ];
    let Some(mut e) = Edited::of_files("separate_test_imports", &files) else { return };
    let answer = e.ask("textDocument/rename", &e.shapes.clone(), "=|subscriber::mock", json!({"newName":"client"}));
    if let Some(after) = e.after(&answer) {
        assert!(after[&e.lib].contains("mod client"), "{answer}");
        assert!(after.values().all(|text| !text.contains("subscriber::mock")), "{answer}");
        assert!(after[&e.shapes].contains("let subscriber=client::mock()"));
    } else {
        assert_eq!(answer["error"]["code"], -32803, "{answer}");
    }
}

#[test]
fn a_rename_cannot_leave_an_input_of_a_macro_behind() {
    let _lock = lock_indexer_test();
    let lib = "macro_rules! emit { ($m:ident) => { $m!(); }; }
macro_rules! data { () => { pub struct Row; }; }
emit!(data);
macro_rules! require { ($t:ty: $b:ident) => { const _: Option<$t> = None; }; }
pub enum Entry { First }
require!(Entry: Copy);
pub struct Target { pub size:u32 }
macro_rules! builder { ($name:ident { $f:ident: $t:ty }) => {
    pub struct Builder { pub $f: $t }
    impl Builder { pub fn finish(self) -> $name { $name { $f: self.$f } } }
}; }
builder!(Target { size:u32 });
";
    let Some(mut e) = Edited::with("macro_inputs", lib) else { return };
    let file = e.lib.clone();
    for (at, new, before) in
        [("macro_rules! |data", "values", "emit!(data)"), ("enum |Entry", "Choice", "require!(Entry:"), ("builder!(Target { |size", "length", "Target { pub size:")]
    {
        let answer = e.ask("textDocument/rename", &file, at, json!({"newName":new}));
        if let Some(after) = e.after(&answer) {
            assert!(!after[&file].contains(before), "{at}: {answer}");
        } else {
            assert_eq!(answer["error"]["code"], -32803, "{answer}");
        }
    }
}

#[test]
fn an_alias_that_an_expansion_uses_from_a_test() {
    let _lock = lock_indexer_test();
    let files = [
        WITH_MACROS[0],
        WITH_MACROS[1],
        ("src/lib.rs", "mod internal { pub struct Dispatch; }\npub mod plumbing { pub use crate::internal::Dispatch as Call; }\n"),
        (
            "macros/src/lib.rs",
            r#"#[proc_macro]
pub fn invoke(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    "fn generated() { let _ = app::plumbing::Call; }".parse().unwrap()
}"#,
        ),
        ("tests/use.rs", "macros::invoke!();\n"),
    ];
    let Some(mut e) = Edited::of_files("export_used_by_macro", &files) else { return };
    let answer = e.ask("textDocument/rename", &e.lib.clone(), "as |Call", json!({"newName":"Execute"}));
    assert_eq!(answer["error"]["code"], -32803, "{answer}");
}
