/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that belong to a dependency or to the standard library. A rename must not touch them, and must not take an own name for one of them.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::uses_left_out_tests::{assert_renamed_in, project_with};
use serde_json::json;
use std::path::Path;

pub(super) const WITH_MACROS: [(&str, &str); 2] = [
    ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"macros\"]\n\n[dependencies]\nmacros = { path = \"macros\" }\n"),
    ("macros/Cargo.toml", "[package]\nname = \"macros\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nproc-macro = true\n"),
];

/// As `#[tokio::test]` does it: the code around the body has the place of the last statement, so that an error of its type is shown there.
const RUN: &str = "use proc_macro::{Delimiter, Group, Ident, Punct, Spacing, TokenStream, TokenTree};
#[proc_macro_attribute]
pub fn run(_: TokenStream, item: TokenStream) -> TokenStream {
    let mut all: Vec<TokenTree> = item.into_iter().collect();
    let Some(TokenTree::Group(body)) = all.pop() else { panic!(\"a function\") };
    let inside: Vec<TokenTree> = body.stream().into_iter().collect();
    let is_end = |token: &TokenTree| matches!(token, TokenTree::Punct(one) if one.as_char() == ';');
    let last = inside[..inside.len() - 1].iter().rposition(is_end).map_or(0, |end| end + 1);
    let place = inside[last].span();
    let mut code: Vec<TokenTree> = Vec::new();
    for name in [\"crate\", \"runtime\", \"block\"] {
        if !code.is_empty() {
            for spacing in [Spacing::Joint, Spacing::Alone] {
                let mut colon = Punct::new(':', spacing);
                colon.set_span(place);
                code.push(colon.into());
            }
        }
        code.push(Ident::new(name, place).into());
    }
    let closure: TokenStream = [TokenTree::Punct(Punct::new('|', Spacing::Alone)), Punct::new('|', Spacing::Alone).into(), body.into()].into_iter().collect();
    code.push(Group::new(Delimiter::Parenthesis, closure).into());
    all.push(Group::new(Delimiter::Brace, code.into_iter().collect()).into());
    all.into_iter().collect()
}
";

#[test]
fn a_name_that_an_attribute_puts_its_own_code_at() {
    let _lock = lock_indexer_test();
    let lib = "pub mod runtime {
    pub fn block(of: impl FnOnce()) {
        of()
    }
}
pub fn «helper»(of: u32) -> u32 {
    of
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[macros::run]
    fn it() {
        let one = «helper»(1);
        «helper»(one);
    }
}
";
    let Some((mut e, files)) = project_with("ridx_at_last_statement", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", RUN)]) else { return };
    assert_renamed_in(&mut e, &files, |file| !file.ends_with("macros/src/lib.rs"), ["helper"].into_iter());
    let lib = files[0].0.clone();
    let answer = e.ask("textDocument/definition", &lib, "        hel|per(one)", json!({}));
    let one = answer["result"].as_array().map_or(&answer["result"], |all| &all[0]);
    assert_eq!(one["range"]["start"]["line"], 5, "{answer}");
}

/// The index has none of the modules there.
#[test]
fn a_module_in_front_of_the_name_of_a_macro() {
    let _lock = lock_indexer_test();
    let macros = "use proc_macro::TokenStream;\n#[proc_macro_derive(Empty)]\npub fn empty(_: TokenStream) -> TokenStream {\n    TokenStream::new()\n}\n#[proc_macro_attribute]\npub fn same(_: TokenStream, item: TokenStream) -> TokenStream {\n    item\n}\n#[proc_macro]\npub fn one(_: TokenStream) -> TokenStream {\n    \"1\".parse().unwrap()\n}\n";
    let lib = "mod «tools» {
    macro_rules! made {
        ($e:expr) => {
            $e + 1
        };
    }
    pub(crate) use made;
    pub mod «inner» {
        pub use macros::{one, same, Empty};
        pub(in crate::«tools») fn seen() {}
    }
    pub fn plain() {
        «inner»::seen();
    }
}
pub mod user;
#[derive(«tools»::«inner»::Empty)]
pub struct One;
#[«tools»::«inner»::same]
pub fn uses() -> u32 {
    «tools»::plain();
    «tools»::made!(1) + crate::«tools»::made![2] + «tools»::«inner»::one!()
}
";
    let user = "use crate::«tools» as kit;
pub mod tools {
    pub mod inner {
        pub use macros::Empty;
    }
}
#[derive(crate::«tools»::«inner»::Empty, kit::«inner»::Empty)]
pub struct Two;
#[derive(tools::inner::Empty)]
pub struct Three {
    #[cfg(any())]
    pub tools: tools::inner::Other,
}
";
    let Some((mut e, files)) = project_with("ridx_in_paths_of_macros", &WITH_MACROS, &[("src/lib.rs", lib), ("src/user.rs", user), ("macros/src/lib.rs", macros)]) else { return };
    let is_asked = |file: &Path| !file.ends_with("macros/src/lib.rs");
    assert_renamed_in(&mut e, &files, is_asked, ["tools", "inner"].into_iter());
}

/// Puts `struct index` beside `fn index`, as the routes of a web framework do.
const ROUTE: &str = "use proc_macro::{TokenStream, TokenTree};
#[proc_macro_attribute]
pub fn route(_: TokenStream, item: TokenStream) -> TokenStream {
    let name = item.clone().into_iter().skip_while(|token| token.to_string() != \"fn\").nth(1).unwrap();
    let mut all: TokenStream = \"#[allow(non_camel_case_types)] pub struct\".parse().unwrap();
    all.extend([name, TokenTree::Punct(proc_macro::Punct::new(';', proc_macro::Spacing::Alone))]);
    all.extend(item);
    all
}
";

#[test]
fn a_function_that_an_attribute_makes_a_type_for() {
    let _lock = lock_indexer_test();
    let lib = "#[macros::route]\npub fn index(of: u32) -> u32 {\n    of\n}\npub fn uses() -> u32 {\n    index(1)\n}\n";
    let Some((mut e, files)) = project_with("ridx_type_of_function", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", ROUTE)]) else { return };
    let hover = e.ask("textDocument/hover", &files[0].0, "pub fn ind|ex", json!({}));
    assert!(hover["result"]["contents"]["value"].as_str().is_some_and(|text| text.contains("fn index(of: u32) -> u32")), "{hover}");
    let callers = e.ask("textDocument/prepareCallHierarchy", &files[0].0, "pub fn ind|ex", json!({}));
    assert_eq!(callers["result"][0]["kind"], 12, "{callers}");
}

/// `#[derive(Parse)]` reads each field into a variable of its name, as that of `clap` does, and makes `OptParser` of `Opt`.
const PARSE: &str = "use proc_macro::{Delimiter, Group, Ident, TokenStream, TokenTree};
#[proc_macro_derive(Parse)]
pub fn parse(item: TokenStream) -> TokenStream {
    let all: Vec<TokenTree> = item.into_iter().collect();
    let Some(TokenTree::Group(fields)) = all.last() else { panic!(\"a struct\") };
    let Some(TokenTree::Ident(name)) = all.iter().rev().nth(1) else { panic!(\"a name\") };
    let tokens: Vec<TokenTree> = fields.stream().into_iter().collect();
    let fields = tokens.windows(2).filter(|two| matches!(&two[1], TokenTree::Punct(one) if one.as_char() == ':')).map(|two| two[0].clone());
    let code = |text: &str| text.parse::<TokenStream>().unwrap();
    let mut body = TokenStream::new();
    for field in fields {
        body.extend(code(\"let\"));
        body.extend([field.clone()]);
        body.extend(code(\"= 1; drop\"));
        body.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, field.into()))]);
        body.extend(code(\";\"));
    }
    let mut made = code(\"pub struct\");
    made.extend([TokenTree::Ident(Ident::new(&format!(\"{name}Parser\"), name.span()))]);
    made.extend(code(\"; pub fn parse()\"));
    made.extend([TokenTree::Group(Group::new(Delimiter::Brace, body))]);
    made
}
";

#[test]
fn a_field_that_a_derive_reads_into_a_variable() {
    let _lock = lock_indexer_test();
    let lib = "#[derive(macros::Parse)]\npub struct «Opt» {\n    pub «wide»: bool,\n    pub «high»: u32,\n}\npub fn uses(of: &«Opt») -> u32 {\n    parse();\n    if of.«wide» { of.«high» } else { 0 }\n}\n";
    let Some((mut e, files)) = project_with("ridx_read_by_derive", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", PARSE)]) else { return };
    assert_renamed_in(&mut e, &files, |file| !file.ends_with("macros/src/lib.rs"), ["Opt", "wide", "high"].into_iter());
    let lib = files[0].0.clone();
    let answer = e.ask("textDocument/references", &lib, "pub wi|de", json!({ "context": { "includeDeclaration": false } }));
    assert_eq!(e.lines(&answer["result"], &lib, "wide"), ["lib:8"]);
}

/// The build script writes a struct, a function and the use of one of the library.
#[test]
fn what_a_build_script_writes_stays() {
    let _lock = lock_indexer_test();
    let manifest = ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n");
    let made = "pub struct Made;\\npub fn made() -> Made {\\n    crate::own();\\n    Made\\n}\\n";
    let script = format!("fn main() {{\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{{out}}/made.rs\"), \"{made}\").unwrap();\n}}\n").leak();
    let lib = "include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\npub fn own() {}\npub fn uses() -> Made {\n    own();\n    made()\n}\npub fn free() {}\n";
    let Some((mut e, files)) = project_with("ridx_by_build_script", &[manifest], &[("src/lib.rs", lib), ("build.rs", script)]) else { return };
    let lib = files[0].0.clone();
    for (mark, name, line) in [("pub fn ow|n", "own", 3), ("    ma|de()", "made", 2), ("-> Ma|de", "Made", 1)] {
        let answer = e.ask("textDocument/rename", &lib, mark, json!({ "newName": "other" }));
        let message = answer["error"]["message"].as_str().unwrap_or_default();
        assert!(message.starts_with(&format!("Cannot rename '{name}': a build script writes line {line} of ")), "{mark}: {answer}");
    }
    assert_eq!(e.renamed(&lib, "pub fn fr|ee", "other")[&lib], files[0].1.replace("free", "other"));
}

/// `method` at `mark` of `file` is refused with `expected`.
fn assert_refused(e: &mut Edited, file: &Path, mark: &str, expected: &str) {
    for method in ["rename", "prepareRename"] {
        let answer = e.ask(&format!("textDocument/{method}"), file, mark, json!({ "newName": "other" }));
        assert_eq!(answer["error"]["message"], expected, "{method} at {mark}: {answer}");
    }
}

/// `pin_project!` writes `fn project` with a macro that gets the name from another one.
#[test]
fn a_method_that_a_macro_of_a_dependency_writes() {
    let _lock = lock_indexer_test();
    let manifests = [
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\npins = { path = \"../.cargo/registry/src/index/pins\" }\n",
        ),
        ("../.cargo/registry/src/index/pins/Cargo.toml", "[package]\nname = \"pins\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n"),
    ];
    let pins = "#[macro_export]
macro_rules! pinned {
    (pub struct $name:ident { $($field:ident: $ty:ty),* $(,)? }) => {
        pub struct $name { $($field: $ty),* }
        $crate::projected! { [$name] [project] }
    };
}
#[macro_export]
macro_rules! projected {
    ([$name:ident] [$method:ident]) => {
        impl $name {
            pub fn $method(&self) -> &Self {
                self
            }
        }
    };
}
";
    let lib = "pins::pinned! {
    pub struct «Delay» {
        «size»: u32,
    }
}
pub fn uses(of: &«Delay») -> u32 {
    of.project().«size»
}
";
    let files = [("src/lib.rs", lib), ("../.cargo/registry/src/index/pins/src/lib.rs", pins)];
    let Some((mut e, files)) = project_with("ridx_made_elsewhere", &manifests, &files) else { return };
    let own = files[0].0.clone();
    assert_refused(&mut e, &own, "of.pro|ject()", &format!("Cannot rename 'project': a macro that is called in line 1 of {} writes the name", own.display()));
    // What the call names is there.
    assert_renamed_in(&mut e, &files, |file| file.ends_with("ws/src/lib.rs"), ["Delay", "size"].into_iter());
}
