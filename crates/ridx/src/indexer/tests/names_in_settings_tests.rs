/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that the settings of a build decide about, and those that a derive makes. Faults of 0.7.2 in axum-core, insta and snafu.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::names_of_others_tests::WITH_MACROS;
use serde_json::json;

#[test]
fn a_setting_is_no_use_of_an_import_with_its_name() {
    let _lock = lock_indexer_test();
    let code = "#![cfg_attr(not(test), allow(dead_code))]
#[cfg(test)]
use std::prelude::v1::derive as test;
#[cfg(test)]
mod tests {
    #[crate::test(Clone)]
    struct Row;
    fn is_on() -> bool { cfg!(test) }
}
";
    let Some(mut e) = Edited::with("setting_and_alias", code) else { return };
    let file = e.lib.clone();
    assert_eq!(e.renamed(&file, "as |test", "made")[&file], code.replace("as test", "as made").replace("crate::test", "crate::made"));
    for at in ["not(|test)", "#[cfg(|test)]\nuse", "cfg!(|test)"] {
        let answer = e.ask("textDocument/rename", &file, at, json!({"newName":"made"}));
        assert_eq!(answer["error"]["code"], -32803, "{at}: {answer}");
    }
}

#[test]
fn an_import_can_be_called_like_the_macro_for_settings() {
    let _lock = lock_indexer_test();
    let code = "use std::matches as cfg;\npub fn f() -> bool { cfg!(1, 1) }\n";
    let Some(mut e) = Edited::with("alias_called_cfg", code) else { return };
    assert_eq!(e.renamed(&e.lib.clone(), "as |cfg", "choose")[&e.lib], code.replace("cfg", "choose"));
}

#[test]
fn an_item_that_the_settings_replace_with_one_of_another_crate() {
    let _lock = lock_indexer_test();
    let [on, off] = if cfg!(windows) { ["windows", "unix"] } else { ["unix", "windows"] };
    let code = format!(
        "#[cfg({on})]
pub use std::mem::swap;
#[cfg({off})]
mod own {{ pub fn swap(_: &mut u8, _: &mut u8) {{}} }}
#[cfg({off})]
pub use self::own::*;
pub mod user {{
    use crate::swap;
    pub fn f(a: &mut u8, b: &mut u8) {{ swap(a, b) }}
}}
"
    );
    let Some(mut e) = Edited::with("replaced_by_settings", &code) else { return };
    let answer = e.ask("textDocument/rename", &e.lib.clone(), "pub fn |swap", json!({"newName":"exchange"}));
    assert_eq!(answer["error"]["code"], -32803, "{answer}");
    assert!(answer["error"]["message"].as_str().unwrap().contains("with the settings in use"), "{answer}");
    // Where both are of this crate they change together.
    let ours = code.replace("pub use std::mem::swap;", &format!("mod other {{ pub fn swap(_: &mut u8, _: &mut u8) {{}} }}\n#[cfg({on})]\npub use self::other::*;"));
    let Some(mut e) = Edited::with("replaced_by_own", &ours) else { return };
    assert_eq!(e.renamed(&e.lib.clone(), "mod own { pub fn |swap", "exchange")[&e.lib], ours.replace("swap", "exchange"));
}

#[test]
fn a_module_that_a_derive_names_after_the_type() {
    let _lock = lock_indexer_test();
    let macros = "use proc_macro::{Delimiter, Group, Ident, TokenStream, TokenTree};
#[proc_macro_derive(Made)]
pub fn made(input: TokenStream) -> TokenStream {
    let name = input.into_iter().filter(|t| matches!(t, TokenTree::Ident(_))).last().unwrap();
    let body = \"pub fn build() -> u8 { 1 }\".parse().unwrap();
    let mut out: TokenStream = \"pub mod\".parse().unwrap();
    out.extend([TokenTree::from(Ident::new(\"row_made\", name.span())), Group::new(Delimiter::Brace, body).into()]);
    out
}
";
    let lib = "// The type is not on the first line.\n#[derive(macros::Made)]\npub struct Row;\npub fn f() -> u8 { row_made::build() }\n";
    let Some(mut e) = Edited::of_files("module_of_derive", &[WITH_MACROS[0], WITH_MACROS[1], ("src/lib.rs", lib), ("macros/src/lib.rs", macros)]) else { return };
    let answer = e.ask("textDocument/rename", &e.lib.clone(), "{ |row_made", json!({"newName":"other"}));
    assert_eq!(answer["error"]["code"], -32803, "{answer}");
}
