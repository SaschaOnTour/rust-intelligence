/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! One macro input can declare the same variant name in several enums (#250).

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::names_of_others_tests::WITH_MACROS;
use serde_json::json;

const RULES: &str = r#"#[macro_export]
macro_rules! enums {
    ($($v:ident),*) => {
        pub enum Tag { $($v),* }
        pub enum Key { $($v),* }
        pub enum Live { $($v),* }
        pub enum Desired { $($v),* }
    };
}
"#;

const PROC: &str = r#"use proc_macro::{Delimiter, Group, TokenStream, TokenTree};

#[proc_macro]
pub fn enums(input: TokenStream) -> TokenStream {
    let mut output = TokenStream::new();
    for name in ["Tag", "Key", "Live", "Desired"] {
        output.extend(format!("pub enum {name}").parse::<TokenStream>().unwrap());
        output.extend([TokenTree::Group(Group::new(Delimiter::Brace, input.clone()))]);
    }
    output
}
"#;

const USES: &str = "
pub fn tag_one() -> Tag { Tag::Alpha }
pub fn tag_two(t: Tag) -> bool { matches!(t, Tag::Alpha) }
pub fn key_one() -> Key { Key::Alpha }
pub fn key_two() -> Key { Key::Alpha }
pub fn key_three(k: Key) -> bool { matches!(k, Key::Alpha) }
pub fn live_one() -> Live { Live::Alpha }
pub fn desired_one() -> Desired { Desired::Alpha }
pub fn beta() -> Tag { Tag::Beta }
";

const CALL: &str = "macros::enums!(Alpha, Beta);";
const LIBRARY: &str = "[package]\nname = \"macros\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

fn check(name: &str, macros: &str, declaration: &str) {
    let _lock = lock_indexer_test();
    let shared = declaration == CALL;
    let code = format!("{declaration}{USES}");
    let dep = if macros == PROC { WITH_MACROS[1].1 } else { LIBRARY };
    let files = [WITH_MACROS[0], (WITH_MACROS[1].0, dep), ("src/lib.rs", code.as_str()), ("macros/src/lib.rs", macros)];
    let Some(mut e) = Edited::of_files(name, &files) else { return };
    let file = e.lib.clone();

    // The lookup used by the CLI. The call and the pattern both refer to Tag.
    let index = ridx_format::WorkspaceIndex::open(file.parent().unwrap().parent().unwrap().join("target/ridx")).unwrap();
    let path = file.to_str().unwrap();
    let column = code.lines().nth(1).unwrap().find("Alpha").unwrap() as u32 + 1;
    let found = index.find_references_at(path, 2, column).unwrap();
    let mut lines: Vec<_> = found.references.iter().map(|r| r.span.start_line()).collect();
    lines.sort_unstable();
    assert_eq!(lines, [2, 3]);
    if shared {
        let from_arg = index.find_references_at("src/lib.rs", 1, 17).unwrap();
        assert_eq!(from_arg.references.len(), 7, "the argument by a relative path");
        assert_eq!(index.find_references_at(path, 1, 21).unwrap().references.len(), 7, "right after Alpha");
    }

    let expected = if shared { code.replace("Alpha", "Gamma") } else { code.replacen("Alpha", "Gamma", 1).replace("Tag::Alpha", "Tag::Gamma") };
    for shift in 0..=1 {
        let prefix = if shift == 1 { "// edited\n" } else { "" };
        if shift == 1 {
            e.edit(&file, &format!("{prefix}{code}"));
        }
        let renamed = e.renamed(&file, "Tag::Al|pha", "Gamma");
        assert_eq!(renamed[&file], format!("{prefix}{expected}"));
        let context = json!({"context": {"includeDeclaration": false}});
        for (mark, lines) in [
            ("Tag::Al|pha", &[2, 3][..]),
            ("matches!(t, Tag::Al|pha", &[2, 3]),
            ("Key::Al|pha", &[4, 5, 6]),
            ("Live::Al|pha", &[7]),
            ("Desired::Al|pha", &[8]),
            ("Tag::Be|ta", &[9]),
        ] {
            let found = e.ask("textDocument/references", &file, mark, context.clone());
            let expected: Vec<_> = lines.iter().map(|line| format!("lib:{}", line + shift)).collect();
            let word = if mark.contains("Be|ta") { "Beta" } else { "Alpha" };
            assert_eq!(e.lines(&found["result"], &file, word), expected, "{mark}, shift {shift}");
        }
        if shared {
            // The argument itself names all four variants.
            let found = e.ask("textDocument/references", &file, "enums!(Al|pha", context);
            let expected: Vec<_> = (2..=8).map(|line| format!("lib:{}", line + shift)).collect();
            assert_eq!(e.lines(&found["result"], &file, "Alpha"), expected);
        }
    }
}

#[test]
fn one_macro_argument_declares_four_variants() {
    check("ridx_rules_variants", RULES, CALL);
}

#[test]
fn one_proc_macro_argument_declares_four_variants() {
    check("ridx_proc_variants", PROC, CALL);
}

#[test]
fn variants_of_handwritten_enums_are_separate() {
    check("ridx_plain_variants", "", "pub enum Tag { Alpha, Beta } pub enum Key { Alpha, Beta } pub enum Live { Alpha, Beta } pub enum Desired { Alpha, Beta }");
}

#[test]
fn a_variant_used_from_another_crate_keeps_its_owner() {
    let _lock = lock_indexer_test();
    let lib = "macros::enums!(Alpha, Beta);\npub fn first() -> Tag { Tag::Alpha }\npub fn second() -> Key { Key::Alpha }\n";
    let test = "use app::Tag::Alpha;\nfn first() -> app::Tag { Alpha }\nfn second() -> app::Key { app::Key::Alpha }\n";
    let files = [WITH_MACROS[0], (WITH_MACROS[1].0, LIBRARY), ("src/lib.rs", lib), ("tests/other.rs", test), ("macros/src/lib.rs", RULES)];
    let Some(mut e) = Edited::of_files("ridx_variants_across_crates", &files) else { return };
    let (file, other) = (e.lib.clone(), e.shapes.clone());
    for (at, mark) in [(&file, "Tag::Al|pha"), (&other, "Tag { Al|pha")] {
        let found = e.ask("textDocument/references", at, mark, json!({"context": {"includeDeclaration": true}}));
        assert_eq!(e.lines(&found["result"], at, "Alpha"), ["lib:1", "lib:2", "other:1", "other:2"], "{mark}");
    }
    let renamed = e.renamed(&other, "Key::Al|pha", "Gamma");
    assert_eq!(renamed[&file], lib.replace("Alpha", "Gamma"));
    assert_eq!(renamed[&other], test.replace("Alpha", "Gamma"));
}

#[test]
fn references_on_the_shared_argument_include_macro_bodies() {
    let _lock = lock_indexer_test();
    let lib = "macros::enums!(Alpha, Beta);
macro_rules! tag { () => { Tag::Alpha } }
macro_rules! key { () => { Key::Alpha } }
pub fn both() -> (Tag, Key) { (tag!(), key!()) }
pub fn live() -> Live { Live::Alpha }
pub fn desired() -> Desired { Desired::Alpha }
";
    let files = [WITH_MACROS[0], (WITH_MACROS[1].0, LIBRARY), ("src/lib.rs", lib), ("macros/src/lib.rs", RULES)];
    let Some(mut e) = Edited::of_files("ridx_variant_macro_bodies", &files) else { return };
    let file = e.lib.clone();
    let context = json!({"context": {"includeDeclaration": false}});
    let from_live = e.ask("textDocument/references", &file, "Live::Al|pha", context.clone());
    assert_eq!(e.lines(&from_live["result"], &file, "Alpha"), ["lib:5"]);
    let all = e.ask("textDocument/references", &file, "enums!(Al|pha", context);
    assert_eq!(e.lines(&all["result"], &file, "Alpha"), ["lib:2", "lib:3", "lib:5", "lib:6"]);
}

#[test]
fn fresh_uses_of_the_shared_argument_in_an_open_buffer() {
    let _lock = lock_indexer_test();
    let code = format!("{CALL}{USES}");
    let files = [WITH_MACROS[0], (WITH_MACROS[1].0, LIBRARY), ("src/lib.rs", code.as_str()), ("macros/src/lib.rs", RULES)];
    let Some(mut e) = Edited::of_files("ridx_variant_buffer", &files) else { return };
    let file = e.lib.clone();
    let mut now = code;
    for owner in ["Tag", "Key", "Live", "Desired"] {
        now += &format!("pub fn fresh_{owner}() -> {owner} {{ {owner}::Alpha }}\n");
    }
    e.edit(&file, &now);
    for include in [false, true] {
        for (mark, expected) in [("enums!(Al|pha", vec![2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13]), ("Tag::Al|pha", vec![2, 3, 10])] {
            let found = e.ask("textDocument/references", &file, mark, json!({"context": {"includeDeclaration": include}}));
            let lines: Vec<_> = include.then_some(1).into_iter().chain(expected).map(|n| format!("lib:{n}")).collect();
            assert_eq!(e.lines(&found["result"], &file, "Alpha"), lines, "{mark}, include={include}");
        }
    }
}
