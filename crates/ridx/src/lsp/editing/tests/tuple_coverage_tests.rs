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
    let title = if extra.is_some() { "Convert to tuple struct" } else { "Convert to named struct" };
    query_deferred_and_resolve(&uri, line - 1, col, &ws, &ov).into_iter().find(|(t, _)| t == title).map(|(_, e)| apply_text_edits(src, e.as_array().unwrap()))
}

#[test]
fn uncovered_local_constructor_cannot_be_left_behind() {
    let code = "fn run<T>(value: T) {\n    struct Wrap<V>(V);\n    let w = Wrap(value);\n    drop(w.0);\n}";
    let after = converted(code, None, Some("fx::Impl<T>::run::Wrap")).unwrap();
    assert!(after.contains("Wrap { field1: value }"), "{after}");
    assert_rustc_compiles(&after, "local constructor");
}

#[test]
fn a_constructor_rewrite_must_include_the_access_it_encloses() {
    let code = "struct Wrap(u8);\nimpl Wrap { fn dup(&self) -> Self { Self(self.0) } }";
    let after = converted(code, None, None).unwrap();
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
    struct Wrap(i64);
    impl Wrap {
        fn get(self) -> i64 {
            struct Visitor(i64);
            impl Visitor {
                fn new(x: i64) -> Self { Self(x) }
                fn read(self) -> i64 { self.0 }
            }
            Visitor::new(self.0).read()
        }
    }
    let _ = Wrap(2).get();
}";
    let after = converted(code, None, None).unwrap();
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
