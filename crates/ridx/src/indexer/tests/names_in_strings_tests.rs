/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names in the strings of attributes: `make` in `#[serde(default = "make")]`, `path` in `#[error("no file {path}")]`.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::names_of_others_tests::WITH_MACROS;
use super::uses_left_out_tests::{assert_renamed_in, places, project_with};
use crate::lsp::protocol::uri_to_path;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// `#[derive(Read)]` for a struct with fields. The string of `#[code("…")]` is an expression, as those of `serde` are. The names in that of `#[shown("…{name}")]` and
/// in a comment are variables that have the place of all of it, as with `thiserror` and `displaydoc`, and those of `#[told("…{name}")]` are where the derive is, as
/// with `snafu`.
const READ: &str = "use proc_macro::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};
fn at(span: Span, code: TokenStream) -> TokenStream {
    let set = |token: TokenTree| match token {
        TokenTree::Group(group) => {
            let mut group = Group::new(group.delimiter(), at(span, group.stream()));
            group.set_span(span);
            group.into()
        }
        mut token => {
            token.set_span(span);
            token
        }
    };
    code.into_iter().map(set).collect()
}
// What a macro gives as `$code` is in a group of its own.
fn string(of: TokenStream) -> Option<Literal> {
    match of.into_iter().next()? {
        TokenTree::Literal(text) => Some(text),
        TokenTree::Group(group) => string(group.stream()),
        _ => None,
    }
}
fn strings(item: TokenStream, all: &mut Vec<(String, Literal)>) {
    let tokens: Vec<TokenTree> = item.into_iter().collect();
    for (number, token) in tokens.iter().enumerate() {
        let TokenTree::Group(group) = token else { continue };
        let is_attribute = number > 0 && tokens[number - 1].to_string() == \"#\";
        let inside: Vec<TokenTree> = group.stream().into_iter().collect();
        match &inside[..] {
            [name, TokenTree::Group(of)] if is_attribute => all.extend(string(of.stream()).map(|text| (name.to_string(), text))),
            [name, _, TokenTree::Literal(text)] if is_attribute => all.push((name.to_string(), text.clone())),
            _ => strings(group.stream(), all),
        }
    }
}
fn names(text: &str) -> impl Iterator<Item = &str> {
    text.split('{').skip(1).filter_map(|rest| rest.split(['}', ':']).next()).filter(|name| !name.is_empty())
}
fn ident(name: &str, span: Span) -> TokenStream {
    let raw = name == \"type\";
    TokenTree::Ident(if raw { Ident::new_raw(name, span) } else { Ident::new(name, span) }).into()
}
#[proc_macro_derive(Read, attributes(code, shown, told))]
pub fn read(item: TokenStream) -> TokenStream {
    let all: Vec<TokenTree> = item.clone().into_iter().collect();
    let name = all.iter().skip_while(|token| token.to_string() != \"struct\").nth(1).unwrap().clone();
    let Some(TokenTree::Group(body)) = all.last() else { panic!(\"a struct\") };
    let tokens: Vec<TokenTree> = body.stream().into_iter().collect();
    let code = |text: &str| text.parse::<TokenStream>().unwrap();
    let mut fields = TokenStream::new();
    for two in tokens.windows(2).filter(|two| two[1].to_string() == \":\") {
        fields.extend([two[0].clone()]);
        fields.extend(code(\",\"));
    }
    let mut inside = code(\"let Self\");
    inside.extend([TokenTree::Group(Group::new(Delimiter::Brace, fields))]);
    inside.extend(code(\"= self;\"));
    let mut found = Vec::new();
    strings(item, &mut found);
    for (kind, literal) in found {
        let text = literal.to_string().replace(\"\\\\\\\"\", \"\\\"\");
        let mut read = Vec::new();
        match &kind[..] {
            \"code\" => read.push(at(literal.span(), code(&text[1..text.len() - 1]))),
            \"told\" => read.extend(names(&text).map(|name| ident(name, Span::call_site()))),
            \"shown\" | \"doc\" => read.extend(names(&text).map(|name| ident(name, literal.span()))),
            _ => {}
        }
        for value in read {
            inside.extend(code(\"let _ =\"));
            inside.extend(value);
            inside.extend(code(\";\"));
        }
    }
    let mut made = code(\"#[automatically_derived] #[allow(unused_variables)] impl\");
    made.extend([name]);
    let mut method = code(\"pub fn read(&self)\");
    method.extend([TokenTree::Group(Group::new(Delimiter::Brace, inside))]);
    made.extend([TokenTree::Group(Group::new(Delimiter::Brace, method))]);
    made
}
";

/// Renames each of `names` at all of its places, and once more with a new line on top of each file, which is open then.
fn assert_renamed_twice(e: &mut Edited, files: &[(PathBuf, String)], names: &[&str]) {
    let is_asked = |file: &Path| !file.ends_with(Path::new("macros").join("src").join("lib.rs"));
    assert_renamed_in(e, files, is_asked, names.iter().copied());
    let edited: Vec<(PathBuf, String)> =
        files.iter().map(|(file, code)| (file.clone(), if is_asked(file) { format!("// One more line.\n{code}") } else { code.clone() })).collect();
    for (file, code) in edited.iter().filter(|(file, _)| is_asked(file)) {
        e.edit(file, &super::new_item_tests::with_name(code, "", ""));
    }
    assert_renamed_in(e, &edited, is_asked, names.iter().copied());
}

/// The words `made` and `wide` stand in the strings as text too.
const LIB: &str = "pub mod tools;
pub fn «made»() -> u32 {
    1
}
#[derive(macros::Read)]
#[shown(\"wide {«wide»} {{wide}} by {«high»:?}, {«wide»:>4}\")]
#[code(\"tools::«Tools»::«new»(«made»())\")]
pub struct Size {
    #[code(\"«made»\")]
    pub «wide»: u32,
    /// The wide one is made here: {«high»}
    #[code(\"[crate::«made»(), tools::«more»::«deep»(\\\"made {}\\\", «made»())]\")]
    pub «high»: u32,
}
#[derive(macros::Read)]
#[told(r#\"\"wide\": {«told.wide»} \"#)]
pub struct Told {
    pub «told.wide»: u32,
    pub other: u32,
}
macro_rules! sized {
    ($name:ident, $code:literal) => {
        #[derive(macros::Read)]
        #[shown(\"{«body.wide»}\")]
        pub struct $name {
            #[code(\"«made»\")]
            pub «body.wide»: u32,
            #[code($code)]
            pub high: u32,
        }
    };
}
sized!(First, \"tools::«Tools»::«new»(1)\");
sized!(Second, \"«made»()\");
pub fn uses(of: &Size, told: &Told, first: &First) -> u32 {
    of.read();
    of.«wide» + of.«high» + told.«told.wide» + first.«body.wide» + «made»()
}
";
const TOOLS: &str = "pub struct «Tools»(pub u32);
impl «Tools» {
    pub fn «new»(of: u32) -> «Tools» {
        «Tools»(of)
    }
}
pub mod «more» {
    pub fn «deep»(_: &str, of: u32) -> u32 {
        of + crate::«made»()
    }
}
";

#[test]
fn a_rename_changes_the_strings_of_attributes() {
    let _lock = lock_indexer_test();
    let files = [("src/lib.rs", LIB), ("src/tools.rs", TOOLS), ("macros/src/lib.rs", READ)];
    let Some((mut e, files)) = project_with("ridx_in_strings", &WITH_MACROS, &files) else { return };
    assert_renamed_twice(&mut e, &files, &["made", "wide", "high", "told.wide", "body.wide", "Tools", "new", "more", "deep"]);
}

/// The string has two functions and a method of one name. That of an attribute which the derive does not read is text.
#[test]
fn one_name_of_several_items_in_a_string() {
    let _lock = lock_indexer_test();
    let lib = "pub mod one {\n    pub fn «one.make»() -> u32 {\n        1\n    }\n}\npub mod two {\n    pub fn «two.make»() -> u32 {\n        2\n    }\n}\npub struct Made;\nimpl Made {\n    pub fn «of.make»(&self) -> u32 {\n        3\n    }\n}\npub fn «make»() -> u32 {\n    4\n}\n#[derive(macros::Read, macros::Other)]\n#[told(\"{«made»}\")]\n#[other(\"{made}\")]\npub struct Size {\n    #[code(\"one::«one.make»() + crate::two::«two.make»() + Made.«of.make»() + «make»()\")]\n    pub «made»: u32,\n}\n";
    let other = "\n#[proc_macro_derive(Other, attributes(other))]\npub fn other(_: TokenStream) -> TokenStream {\n    TokenStream::new()\n}\n";
    let macros: &'static str = format!("{READ}{other}").leak();
    let Some((mut e, files)) = project_with("ridx_several_in_strings", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", macros)]) else { return };
    assert_renamed_twice(&mut e, &files, &["one.make", "two.make", "of.make", "make", "made"]);
}

/// It is in the module by a `use`, and is called with and without a path.
#[test]
fn one_item_by_two_ways_in_a_string() {
    let _lock = lock_indexer_test();
    let lib = "pub mod one {\n    pub fn «make»() -> u32 {\n        1\n    }\n}\nuse one::«make»;\n#[derive(macros::Read)]\npub struct Size {\n    #[code(\"one::«make»() + «make»()\")]\n    pub wide: u32,\n}\npub fn uses() -> u32 {\n    «make»()\n}\n";
    let Some((mut e, files)) = project_with("ridx_two_ways_in_strings", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", READ)]) else { return };
    assert_renamed_twice(&mut e, &files, &["make"]);
}

/// A format string has the names without `r#`, and code has them with it.
#[test]
fn a_raw_name_in_the_string_of_an_attribute() {
    let _lock = lock_indexer_test();
    let lib = "pub fn made() -> u32 {\n    1\n}\n#[derive(macros::Read)]\n#[shown(\"{type} of {plain}\")]\npub struct Size {\n    #[code(\"made()\")]\n    pub r#type: u32,\n    pub plain: u32,\n}\n";
    let Some((mut e, files)) = project_with("ridx_raw_in_strings", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", READ)]) else { return };
    let file = files[0].0.clone();
    for mark in ["pub r#ty|pe", "{ty|pe}"] {
        assert_eq!(e.renamed(&file, mark, "kind")[&file], lib.replace("r#type", "kind").replace("{type}", "{kind}"), "{mark}");
    }
    assert_eq!(e.renamed(&file, "pub pl|ain", "r#mod")[&file], lib.replace("pub plain", "pub r#mod").replace("{plain}", "{mod}"));
    assert_eq!(e.renamed(&file, "fn ma|de", "r#mod")[&file], lib.replace("made", "r#mod"));
    let hover = e.ask("textDocument/hover", &file, "{ty|pe}", json!({}));
    assert!(hover["result"]["contents"]["value"].as_str().is_some_and(|text| text.contains("r#type: u32")), "{hover}");
}

#[test]
fn questions_about_a_name_in_the_string_of_an_attribute() {
    let _lock = lock_indexer_test();
    let files = [("src/lib.rs", LIB), ("src/tools.rs", TOOLS), ("macros/src/lib.rs", READ)];
    let Some((mut e, files)) = project_with("ridx_asked_in_strings", &WITH_MACROS, &files) else { return };
    let plain = |code: &str| super::new_item_tests::with_name(code, "", "");
    let place = |text: &str, at: usize| (text[..at].matches('\n').count() as u64, text[..at].rsplit('\n').next().unwrap().len() as u64);
    let found = |one: &Value| {
        let number = |key: &str| one["range"]["start"][key].as_u64().unwrap_or(999);
        (PathBuf::from(uri_to_path(one["uri"].as_str().unwrap_or_default())), (number("line"), number("character")))
    };
    // What stands in front of each name where it is declared, and what the hover shows.
    for (name, declared, shown) in [
        ("made", "pub fn ", "fn made() -> u32"),
        ("wide", "    pub ", "wide: u32"),
        ("high", "    pub ", "high: u32"),
        ("told.wide", "    pub ", "wide: u32"),
        ("Tools", "pub struct ", "struct Tools"),
        ("new", "    pub fn ", "fn new(of: u32) -> Tools"),
        ("more", "pub mod ", "mod more"),
        ("deep", "    pub fn ", "fn deep"),
    ] {
        let all: Vec<(&PathBuf, usize)> = files.iter().flat_map(|(file, code)| places(code, name).into_iter().map(move |at| (file, at))).collect();
        let text_of = |file: &Path| plain(&files.iter().find(|(known, _)| known == file).unwrap().1);
        let expected: BTreeSet<_> = all.iter().map(|&(file, at)| (file.clone(), place(&text_of(file), at))).collect();
        let own = all.iter().find(|(file, at)| text_of(file)[..*at].ends_with(declared)).map(|&(file, at)| (file.clone(), place(&text_of(file), at)));
        for (file, at) in all {
            let answer = e.ask_at("textDocument/references", file, at, json!({ "context": { "includeDeclaration": true } }));
            assert_eq!(answer["result"].as_array().into_iter().flatten().map(found).collect::<BTreeSet<_>>(), expected, "{name} at {at} of {file:?}");
            let answer = e.ask_at("textDocument/definition", file, at, json!({}));
            assert_eq!(Some(found(answer["result"].as_array().map_or(&answer["result"], |all| &all[0]))), own, "{name} at {at} of {file:?}: {answer}");
            let hover = e.ask_at("textDocument/hover", file, at, json!({}));
            assert!(hover["result"]["contents"]["value"].as_str().is_some_and(|text| text.contains(shown)), "{name} at {at} of {file:?}: {hover}");
        }
    }
    // A word of the text names nothing.
    for mark in ["(\"wi|de {", "The wi|de one", "(\\\"ma|de {}"] {
        let answer = e.ask("textDocument/definition", &files[0].0, mark, json!({}));
        assert!(answer["result"].is_null() || answer["result"].as_array().is_some_and(Vec::is_empty), "{mark}: {answer}");
    }
}
