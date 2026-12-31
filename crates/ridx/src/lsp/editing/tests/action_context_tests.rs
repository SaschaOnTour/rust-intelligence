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

fn edit(src: &str, cursor: &str, title: &str) -> Option<String> {
    let (tmp, ws, mut ov, _) = setup_test_editing();
    let path = tmp.join("src/ctx.rs");
    let uri = format!("file://{}", path.display());
    ov.open_document(&uri, path.to_str().unwrap(), 1, src.to_string());
    let before = &src[..src.rfind(cursor).unwrap()];
    let line = before.matches('\n').count() as u32;
    let col = before.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
    let actions = query_deferred_and_resolve(&uri, line, col, &ws, &ov);
    actions.into_iter().find(|(t, _)| t == title).map(|(_, edits)| apply_text_edits(src, edits.as_array().unwrap()))
}

const DEFAULTS: &str = "Implement default members";
const CONVERT: &str = "Convert to tuple struct";

#[test]
fn impl_site_includes_inline_modules() {
    let src = "mod outer { mod r#inner { impl Trait for X {} } }";
    let mut dest = String::from("file");
    crate::lsp::editing::action_default_scope::append_inline_modules(src, src.find("{}").unwrap(), &mut dest);
    assert_eq!(dest, "file::outer::inner");
}

#[test]
fn imported_alias_shadowed_by_impl_parameter() {
    let src = r#"pub type Result<T,E> = core::result::Result<T,E>;
pub trait Decoder {
    fn start(&self);
    fn decode(&self) -> Result<u8, ()> { Ok(1) }
}
pub mod imp {
    use crate::{Decoder, Result};
    pub struct Out<T>(T);
    impl<Result> Decoder for Out<Result> {
        fn start(&self) {}
    }
}"#;
    assert_rustc_compiles(src, "shadowed alias");
    assert!(edit(src, "start(", DEFAULTS).is_none());
    let control = src.replace("impl<Result> Decoder for Out<Result>", "impl<T> Decoder for Out<T>");
    assert_rustc_compiles(&edit(&control, "start(", DEFAULTS).unwrap(), DEFAULTS);
}

#[test]
fn no_placeholder_lifetime_in_a_bound() {
    let src = r#"trait Access<'de> {}
trait Visitor<'de> {
    fn required(&self);
    fn visit<A>(&self, _: A) where A: Access<'de> {}
}
struct V;
impl Visitor<'_> for V {
    fn required(&self) {}
}"#;
    assert_rustc_compiles(src, "visitor");
    assert!(edit(src, "required(", DEFAULTS).is_none());
    let named = src.replace("impl Visitor<'_>", "impl<'x> Visitor<'x>");
    assert_rustc_compiles(&edit(&named, "required(", DEFAULTS).unwrap(), DEFAULTS);
}

#[test]
fn constructor_exposes_the_type_behind_an_alias() {
    let src = "#![deny(private_interfaces)]\ntype Inner = u8;\npub struct Wrapper(Inner);";
    let title = "Generate `new`";
    assert_rustc_compiles(&edit(src, "Wrapper(", title).unwrap(), title);
    let hidden = src.replace("type Inner = u8;", "struct Private;\ntype Alias = Private;\ntype Inner = Alias;");
    assert!(edit(&hidden, "Wrapper(", title).is_none());
    let local = format!("{hidden}\nfn other() {{ type Inner = u8; }}");
    assert!(edit(&local, "Wrapper(", title).is_none());
    let generic = "struct T;\ntype Alias<T> = Vec<T>;\npub struct Wrapper(Alias<u8>);";
    assert_rustc_compiles(&edit(generic, "Wrapper(", title).unwrap(), title);
    let imported = "mod hidden { pub(crate) struct Secret; }\nuse hidden::Secret;\ntype Alias = Secret;\npub struct Wrapper(Alias);";
    assert!(edit(imported, "Wrapper(", title).is_none());
    let default = "struct Secret;\ntype Alias<T = Secret> = Vec<T>;\npub struct Wrapper(Alias);";
    assert!(edit(default, "Wrapper(", title).is_none());
    let supplied = default.replace("Wrapper(Alias)", "Wrapper(Alias<u8>)");
    assert_rustc_compiles(&edit(&supplied, "Wrapper(", title).unwrap(), title);
    let imported = "mod inner { pub(crate) struct Hidden; }\nuse crate::inner as renamed;\npub struct Wrapper(renamed::Hidden);";
    assert!(edit(imported, "Wrapper(", title).is_none());
}

#[test]
fn record_patterns_can_reorder_complex_fields() {
    let src = "struct Pair { x: u8, y: u8 }\nfn f(p: Pair) -> u8 { let Pair { y: ref y, x } = p; x + y }";
    let updated = edit(src, "Pair { x", CONVERT).unwrap();
    assert!(updated.contains("Pair(x, ref y)"), "{updated}");
    assert_rustc_compiles(&updated, CONVERT);
    let nested = "struct Pair { x: u8, y: Option<u8> }\nfn f(p: Pair) -> u8 { let Pair { y: Some(a), x: ref b } = p else { return 0; }; a + b }";
    assert_rustc_compiles(&edit(nested, "Pair { x", CONVERT).unwrap(), CONVERT);
    let moved = "struct Pair { x: String, y: String }\nfn f(p: Pair) { let Pair { y: mut y, x: mut x } = p; }";
    assert!(edit(moved, "Pair { x", CONVERT).is_none());
}

#[test]
fn trace_shorthand_requires_a_field_name() {
    let src = "struct S { span: u8 }\nimpl S { fn log(&self) { tracing::debug!(?self.span); } }";
    assert!(edit(src, "S { span", CONVERT).is_none());
    assert!(edit(&src.replace("?self", "%self"), "S { span", CONVERT).is_none());
    let normal = src.replace("tracing::debug!(?self.span)", "assert_eq!(self.span, 0)");
    assert_rustc_compiles(&edit(&normal, "S { span", CONVERT).unwrap(), CONVERT);
}

#[test]
fn builder_field_defaults_need_names() {
    let src = "struct S { a: u8, #[builder(default = self.a)] b: u8 }";
    assert!(edit(src, "S { a", CONVERT).is_none());
}

#[test]
fn method_can_borrow_the_function_item_mutably() {
    let src = r#"trait Parse { fn peek(&mut self) -> u8; }
impl<T: Fn() -> u8> Parse for T { fn peek(&mut self) -> u8 { self() } }
fn f() {
    fn parser() -> u8 { 1 }
    assert_eq!(parser.peek(), 1);
}"#;
    let title = "Convert nested function to closure";
    assert_rustc_compiles(src, "method on a function");
    assert!(edit(src, "parser()", title).is_none());
    let borrowed = src.replace("assert_eq!(parser.peek(), 1);", "let _ = & mut (parser);");
    assert!(edit(&borrowed, "fn parser", title).is_none());
    let direct = src.replace("parser.peek()", "parser()");
    assert_rustc_compiles(&edit(&direct, "fn parser", title).unwrap(), title);
}
