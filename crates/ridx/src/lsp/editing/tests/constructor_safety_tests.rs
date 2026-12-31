/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::code_action_assists_tests::{assert_rustc_compiles, query_deferred_and_resolve};
use super::setup_test_editing;
use ridx_test_support::apply_text_edits;

fn action(src: &str, title: &str) -> Option<String> {
    let (temp, ws, mut ov, _) = setup_test_editing();
    let path = temp.join("src/constructor.rs");
    let uri = format!("file://{}", path.display());
    ov.open_document(&uri, path.to_str().unwrap(), 1, src.to_string());
    let before = &src[..src.find("struct Wrapper").unwrap() + 7];
    let line = before.matches('\n').count() as u32;
    let col = before.rsplit('\n').next().unwrap().len() as u32;
    query_deferred_and_resolve(&uri, line, col, &ws, &ov).into_iter().find(|(t, _)| t == title).map(|(_, edits)| apply_text_edits(src, edits.as_array().unwrap()))
}

#[test]
fn no_public_constructor_exposes_a_private_type() {
    let src = "#![deny(private_interfaces)]\npub struct Wrapper { inner: Inner }\nenum Inner { A }";
    assert_rustc_compiles(src, "private field");
    assert!(action(src, "Generate `new`").is_none());
    let public = src.replace("enum Inner", "pub enum Inner");
    assert_rustc_compiles(&action(&public, "Generate `new`").unwrap(), "public argument type");
    let hidden = "mod inner { pub(super) struct Hidden; }\npub struct Wrapper { x: inner::Hidden }";
    assert!(action(hidden, "Generate `new`").is_none());
    let visible = "mod outer {\n    pub(crate) struct Inner;\n    pub(super) struct Wrapper(Inner);\n}";
    assert_rustc_compiles(&action(visible, "Generate `new`").unwrap(), "visible within the parent");
    let field = "struct value { n: u32 }\npub struct Wrapper { value: u32 }";
    assert_rustc_compiles(&action(field, "Generate `new`").unwrap(), "name in the value namespace");
}

#[test]
fn a_macro_can_forward_a_wrapper_to_a_conversion_macro() {
    let src = r#"pub struct Wrapper(u8);
macro_rules! inner { ($t:ident) => { impl From<u8> for $t { fn from(n: u8) -> Self { Self(n) } } } }
macro_rules! outer { ($t:ident) => { inner!($t); } }
outer!(Wrapper);
"#;
    assert_rustc_compiles(src, "forwarded wrapper");
    assert!(action(src, "Generate single field `From`").is_none());
    let other = src.replace("outer!(Wrapper);", "pub struct Other(u8); outer!(Other);");
    assert_rustc_compiles(&action(&other, "Generate single field `From`").unwrap(), "other wrapper");
}

#[test]
fn a_field_from_helper_already_writes_the_conversion() {
    const T: &str = "Generate single field `From`";
    for src in [
        "#[derive(From)]\nstruct Wrapper(u8);",
        "#[derive(derive_more::From)]\nstruct Wrapper(u8);",
        "#[derive(Error)]\nstruct Wrapper(# /* helper */ [from] std::io::Error);",
        "#[derive(Debug, Error)]\n#[error(transparent)]\nstruct Wrapper(#[from] std::io::Error);",
        "#[derive(Debug, Error)]\nstruct Wrapper { #[ r#from ] source: std::io::Error }",
        "#[derive(Debug, Error)]\nstruct Wrapper(#[cfg_attr(all(), cfg_attr(all(), from))] std::io::Error);",
    ] {
        assert!(action(src, T).is_none(), "{src}");
    }
    let harmless = "struct Wrapper { #[doc = \"from\"] #[doc(alias = \"from\")] source: std::io::Error }";
    assert_rustc_compiles(&action(harmless, T).unwrap(), "harmless field attribute");
}
