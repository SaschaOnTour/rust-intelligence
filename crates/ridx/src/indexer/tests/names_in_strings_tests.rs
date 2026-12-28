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
use super::macro_sources::READ;
use super::names_of_others_tests::WITH_MACROS;
use super::uses_left_out_tests::{assert_renamed_in, places, project_with};
use crate::lsp::protocol::uri_to_path;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Renames each of `names` at all of its places, and once more with a new line on top of each file, which is open then.
pub(super) fn assert_renamed_twice(e: &mut Edited, files: &[(PathBuf, String)], names: &[&str]) {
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

/// The text does not tell which of them each is.
#[test]
fn two_methods_behind_values_in_a_string() {
    let _lock = lock_indexer_test();
    let lib = "pub struct One;\nimpl One {\n    pub fn made(&self) -> u32 {\n        1\n    }\n}\npub struct Two;\nimpl Two {\n    pub fn made(&self) -> u32 {\n        2\n    }\n}\n#[derive(macros::Read)]\npub struct Size {\n    #[code(\"One.made() + Two.made()\")]\n    pub wide: u32,\n}\n";
    let Some((mut e, files)) = project_with("ridx_methods_in_strings", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", READ)]) else { return };
    let answer = e.ask("textDocument/references", &files[0].0, "pub fn ma|de(&self) -> u32 {\n        1", json!({ "context": { "includeDeclaration": false } }));
    assert_eq!(answer["result"], json!([]), "{answer}");
}

/// A format string has the names without `r#`, and code has them with it, as those of a macro that reads the braces itself.
#[test]
fn a_raw_name_in_the_string_of_an_attribute() {
    let _lock = lock_indexer_test();
    let lib = "pub fn made() -> u32 {\n    1\n}\n#[derive(macros::Read)]\n#[shown(\"{type} of {plain}\")]\npub struct Size {\n    #[code(\"made()\")]\n    pub r#type: u32,\n    pub plain: u32,\n}\n#[derive(macros::Read)]\n#[shown(\"{r#type:?}\")]\npub struct Raw {\n    pub(crate) r#type: u32,\n}\n";
    let Some((mut e, files)) = project_with("ridx_raw_in_strings", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", READ)]) else { return };
    let file = files[0].0.clone();
    for mark in ["pub r#ty|pe", "{ty|pe}"] {
        assert_eq!(e.renamed(&file, mark, "kind")[&file], lib.replace("pub r#type", "pub kind").replace("{type}", "{kind}"), "{mark}");
    }
    for mark in ["pub(crate) r#ty|pe", "{r#ty|pe"] {
        for new in ["kind", "r#mod"] {
            assert_eq!(e.renamed(&file, mark, new)[&file], lib.replace("pub(crate) r#type", &format!("pub(crate) {new}")).replace("{r#type", &format!("{{{new}")), "{mark}");
        }
    }
    assert_eq!(e.renamed(&file, "pub pl|ain", "r#mod")[&file], lib.replace("pub plain", "pub r#mod").replace("{plain}", "{mod}"));
    assert_eq!(e.renamed(&file, "fn ma|de", "r#mod")[&file], lib.replace("made", "r#mod"));
    let hover = e.ask("textDocument/hover", &file, "{ty|pe}", json!({}));
    assert!(hover["result"]["contents"]["value"].as_str().is_some_and(|text| text.contains("r#type: u32")), "{hover}");
}

/// The string of `#[limits("…")]` is what stands behind `where`, as with `serde`. Of that of `#[title("…")]` the index has nothing.
#[test]
fn a_type_parameter_in_the_string_of_an_attribute() {
    let _lock = lock_indexer_test();
    let macros = "use proc_macro::{Group, TokenStream, TokenTree};
fn at(span: proc_macro::Span, code: TokenStream) -> TokenStream {
    code.into_iter().map(|mut token| { token.set_span(span); token }).collect()
}
#[proc_macro_derive(Bound, attributes(limits, title))]
pub fn bound(item: TokenStream) -> TokenStream {
    let all: Vec<TokenTree> = item.into_iter().collect();
    let inside = |of: &Group| of.stream().into_iter().nth(1).and_then(|of| if let TokenTree::Group(of) = of { of.stream().into_iter().next() } else { None });
    let mut limits = TokenStream::new();
    for token in &all {
        let TokenTree::Group(attribute) = token else { continue };
        let is_it = attribute.stream().into_iter().next().is_some_and(|name| name.to_string() == \"limits\");
        if let Some(text) = inside(attribute).filter(|_| is_it) {
            limits = at(text.span(), text.to_string().trim_matches('\"').parse().unwrap());
        }
    }
    let of = all.iter().position(|token| token.to_string() == \"struct\").unwrap();
    let mut made: TokenStream = \"impl\".parse().unwrap();
    made.extend(all[of + 2..of + 5].to_vec());
    made.extend(all[of + 1..of + 5].to_vec());
    made.extend(\"where\".parse::<TokenStream>().unwrap());
    made.extend(limits);
    made.extend(\"{ pub fn made() {} }\".parse::<TokenStream>().unwrap());
    made
}
";
    let lib = "#[derive(macros::Bound)]
#[limits(\"«One»: Copy + Into<Vec<«One»>>, u8: Into<«One»>\")]
#[title(\"the One of {«One»}\")]
pub struct Plan<«One»> {
    pub of: Vec<«One»>,
}
pub struct One;
impl<One> Plan<One> {
    pub fn all(&self) -> &[One] {
        &self.of
    }
}
";
    let Some((mut e, files)) = project_with("ridx_parameter_in_strings", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", macros)]) else { return };
    assert_renamed_twice(&mut e, &files, &["One"]);
    // The string of `#[limits("…")]` is code, and that of `#[title("…")]` has a format.
    let file = files[0].0.clone();
    e.edit(&file, &super::new_item_tests::with_name(lib, "", ""));
    let renamed = e.renamed(&file, "pub struct Plan<On|e>", "r#type");
    assert!(renamed[&file].contains("#[limits(\"r#type: Copy") && renamed[&file].contains("of {type}\")"), "{}", renamed[&file]);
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
