/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Declaration, constructor and field coverage for conversions between tuple and named structs.

use super::code_action_assists_tests::{assert_rustc_compiles, query_deferred_and_resolve};
use crate::overlay::OverlayManager;
use ridx_format::{DefKind, WorkspaceIndex};
use ridx_test_support::{apply_text_edits, FixtureIndexBuilder};

fn converted(src: &str, extra: Option<&str>, hidden: Option<&str>) -> Option<String> {
    with_uses(src, extra, hidden, |_, _, _| {})
}

fn with_uses(src: &str, extra: Option<&str>, hidden: Option<&str>, add: impl FnOnce(&mut FixtureIndexBuilder, &str, u32)) -> Option<String> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("lib.rs");
    let file = path.to_str().unwrap();
    let uri = format!("file://{file}");
    let name = src.find("struct Wrap").unwrap() + 7;
    let line = src[..name].matches('\n').count() as u32 + 1;
    let col = src[..name].rsplit('\n').next().unwrap().len() as u32 + 1;
    let mut builder = FixtureIndexBuilder::new("fx", "0.1.0");
    let target = hidden.unwrap_or("fx::Wrap");
    let id = builder.add_def("Wrap", target, DefKind::Struct, file, line, col, line, col + 4);
    builder.add_ref(target, file, line, col, line, col + 4, Some(id), Some(file), line, col, DefKind::Struct);
    add(&mut builder, file, id);
    if let Some(other) = extra {
        let field = src.find("x: u8").unwrap() as u32 + 1;
        let fid = builder.add_def("x", "fx::Wrap::x", DefKind::Field, file, 1, field, 1, field + 1);
        builder.add_ref("fx::Wrap::x", file, 1, field, 1, field + 1, Some(fid), Some(file), 1, field, DefKind::Field);
        let client = tmp.path().join("client.rs");
        std::fs::write(&client, other).unwrap();
        let start = other.find("Wrap").unwrap() as u32 + 1;
        builder.add_ref(target, client.to_str().unwrap(), 1, start, 1, start + 4, Some(id), Some(file), line, col, DefKind::Struct);
    }
    std::fs::write(file, src).unwrap();
    let index = tmp.path().join("fx.ridx");
    builder.write_to_file(&index);
    let mut ws = WorkspaceIndex::open(&index).unwrap();
    ws.set_workspace_root(Some(tmp.path().to_path_buf()));
    let mut ov = OverlayManager::new();
    ov.open_document(&uri, file, 1, src.to_owned());
    let title = if src[name..].starts_with("Wrap {") { "Convert to tuple struct" } else { "Convert to named struct" };
    query_deferred_and_resolve(&uri, line - 1, col, &ws, &ov).into_iter().find(|(t, _)| t == title).map(|(_, e)| apply_text_edits(src, e.as_array().unwrap()))
}

#[test]
fn an_indexed_struct_with_missing_uses_is_never_rewritten_from_text() {
    let code = "fn run<T>(value: T) {\n    struct Wrap<V>(V);\n    let w = Wrap(value);\n    drop(w.0);\n}";
    assert!(converted(code, None, Some("fx::Impl<T>::run::Wrap")).is_none());
    let code = "struct Wrap { x: u8 }\nfn run() {\n    let w = Wrap { x: 3 };\n    drop(w.x);\n}";
    assert!(converted(code, None, None).is_none());
}

#[test]
fn the_index_can_distinguish_a_function_from_a_constructor() {
    let code = "struct Wrap(u8);\nmod other { pub fn Wrap(x: u8) -> u8 { x } }\nfn make() -> Wrap { Wrap(other::Wrap(1)) }";
    let after = with_uses(code, None, None, |builder, file, id| {
        let f = builder.add_def("Wrap", "fx::other::Wrap", DefKind::Fn, file, 2, 20, 2, 24);
        builder.add_ref("fx::other::Wrap", file, 3, 33, 3, 37, Some(f), Some(file), 2, 20, DefKind::Fn);
        builder.add_ref("fx::Wrap", file, 3, 21, 3, 25, Some(id), Some(file), 1, 8, DefKind::Struct);
    })
    .unwrap();
    assert!(after.contains("Wrap { field1: other::Wrap(1) }"), "{after}");
    assert_rustc_compiles(&after, "function named like a constructor");
}

#[test]
fn a_variant_declaration_and_a_call_do_not_construct_the_struct() {
    let code = "struct Wrap(u8);\nenum Choice { Wrap(Wrap) }\nfn make(w: Wrap) -> Choice { Choice::Wrap(w) }";
    let after = with_uses(code, None, None, |builder, file, _| {
        let v = builder.add_def("Wrap", "fx::Choice::Wrap", DefKind::Variant, file, 2, 15, 2, 19);
        let at = code.lines().nth(2).unwrap().rfind("Wrap").unwrap() as u32 + 1;
        builder.add_ref("fx::Choice::Wrap", file, 3, at, 3, at + 4, Some(v), Some(file), 2, 15, DefKind::Variant);
    })
    .unwrap();
    assert!(after.contains("Wrap(Wrap)") && after.contains("Choice::Wrap(w)"), "{after}");
    assert_rustc_compiles(&after, "variant named like the struct");
}

#[test]
fn a_constructor_rewrite_must_include_the_access_it_encloses() {
    let code = "struct Wrap(u8);\nimpl Wrap { fn dup(&self) -> Self { Self(self.0) } }";
    assert!(converted(code, None, None).is_none());
    let after = with_uses(code, None, None, |builder, file, id| {
        builder.add_ref("fx::Wrap", file, 2, 6, 2, 10, Some(id), Some(file), 1, 8, DefKind::Struct);
        let f = builder.add_def("0", "fx::Wrap::0", DefKind::Field, file, 1, 13, 1, 15);
        let at = code.lines().nth(1).unwrap().find('0').unwrap() as u32 + 1;
        builder.add_ref("fx::Wrap::0", file, 2, at, 2, at + 1, Some(f), Some(file), 1, 13, DefKind::Field);
    })
    .unwrap();
    assert!(after.contains("self.field1"), "{after}");
    assert_rustc_compiles(&after, "field inside Self");
}

#[test]
fn an_associated_type_is_not_a_nested_impl() {
    let code = "struct Wrap(u8);\ntrait Go { type Wrap; }\nimpl Go for Wrap { type Wrap = u8; }";
    let after = converted(code, None, None).unwrap();
    assert!(after.contains("type Wrap = u8;") && after.contains("field1: u8"), "{after}");
    assert_rustc_compiles(&after, "associated type named like the struct");
}

#[test]
fn nested_impl_keeps_its_own_self_type_and_fields() {
    let code = "fn run() {
    struct Seed(i64);
    impl Seed {
        fn get(self) -> i64 {
            struct Visitor(i64);
            impl Visitor {
                fn new(x: i64) -> Self { Self(x) }
                fn read(self) -> i64 { self.0 }
            }
            Visitor::new(self.0).read()
        }
    }
    let _ = Seed(2).get();
}";
    let after = super::struct_conversion_tests::conversion(code, "Convert to named struct").unwrap();
    assert!(after.contains("Visitor::new(self.field1)"), "{after}");
    assert!(after.contains("Self(x)") && after.contains("{ self.0 }"), "{after}");
    assert_rustc_compiles(&after, "nested impl");
}

#[test]
fn a_qualified_variant_is_never_the_tuple_constructor() {
    let code = "struct Wrap(u8);\nenum Choice { Wrap(u8) }\nfn run() -> Choice { Choice::Wrap(1) }";
    assert!(converted(code, None, None).is_none(), "no indexed proof of the constructor");
}

#[test]
fn an_external_rest_pattern_cannot_name_a_private_field() {
    let other = "fn test() { assert!(matches!(value(), Some(Wrap { .. }))); }";
    assert!(converted("pub struct Wrap { x: u8 }", Some(other), None).is_none());
    assert!(converted("pub struct Wrap { pub(crate) x: u8 }", Some(other), None).is_none());
    assert!(converted("pub struct Wrap { pub x: u8 }", Some(other), None).is_some());
}
