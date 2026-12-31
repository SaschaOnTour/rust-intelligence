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

pub(super) fn conversion(code: &str, title: &str) -> Option<String> {
    let (temp, ws, mut ov, _) = setup_test_editing();
    let path = temp.join("src/shape.rs");
    let uri = format!("file://{}", path.display());
    ov.open_document(&uri, path.to_str().unwrap(), 1, code.to_string());
    let start = code.find("struct S").unwrap() + 7;
    let before = &code[..start];
    let line = before.matches('\n').count() as u32;
    let col = before.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
    let actions = query_deferred_and_resolve(&uri, line, col, &ws, &ov);
    actions.into_iter().find(|(t, _)| t == title).map(|(_, edits)| apply_text_edits(code, edits.as_array().unwrap()))
}

const TUPLE: &str = "Convert to tuple struct";
const NAMED: &str = "Convert to named struct";

#[test]
fn an_opaque_or_shadowing_nested_impl_does_not_borrow_the_outer_fields() {
    let shadow = "struct S(u8);
impl S {
    fn get(self) -> u8 {
        struct S(u8);
        impl S { fn read(self) -> u8 { self.0 } }
        self.0
    }
}";
    assert!(conversion(shadow, NAMED).is_none());
    let opaque = "macro_rules! pass { ($item:item) => { $item } }
struct S(u8);
impl S {
    fn get(self) -> u8 {
        struct Other(u8);
        pass! { impl Other { fn read(self) -> u8 { self.0 } } }
        self.0
    }
}";
    assert!(conversion(opaque, NAMED).is_none());
}

#[test]
fn nested_named_impl_keeps_its_constructor_and_field() {
    let code = "struct S { x: u8 }
impl S {
    fn get(self) -> u8 {
        struct Inner { x: u8 }
        impl Inner {
            fn new(x: u8) -> Self { Self { x } }
            fn read(self) -> u8 { self.x }
        }
        Inner::new(self.x).read()
    }
}";
    let out = conversion(code, TUPLE).unwrap();
    assert!(out.contains("Inner::new(self.0)"), "{out}");
    assert!(out.contains("Self { x }") && out.contains("{ self.x }"), "{out}");
    assert_rustc_compiles(&out, "nested named impl");
}

#[test]
fn conversion_calls_a_field_as_a_value() {
    let src = "struct S(fn(u8) -> u8);\nimpl S { fn apply(&self, x: u8) -> u8 { self.0(x) } }";
    let out = conversion(src, NAMED).unwrap();
    assert!(out.contains("(self.field1)(x)"), "{out}");
    assert_rustc_compiles(&out, "function-valued field");
    let commented = src.replace(".0(", ".0 /* call */ (");
    assert_rustc_compiles(&conversion(&commented, NAMED).unwrap(), "comment after a callable field");
}

#[test]
fn conversion_changes_numeric_labels_in_patterns_and_literals() {
    let src = "struct S(u8, u8);\nfn copy(value: S) -> S { let S { 1: x, .. } = value; S { 1: x, 0: 0 } }";
    let out = conversion(src, NAMED).unwrap();
    assert!(out.contains("S { field2: x, .. }"), "{out}");
    assert!(out.contains("S { field2: x, field1: 0 }"), "{out}");
    assert_rustc_compiles(&out, "named tuple syntax");
    let nested = "struct S(Option<Box<S>>);\nfn f() -> S { S(Some(Box::new(S { 0: None }))) }";
    let out = conversion(nested, NAMED).unwrap();
    assert!(out.contains("S { field1: None }"), "{out}");
    assert_rustc_compiles(&out, "nested numeric label");
    let pattern = "struct S(u8);\nfn f(values: Vec<S>) { for S { 0: x } in values { drop(x); } }";
    assert_rustc_compiles(&conversion(pattern, NAMED).unwrap(), "numeric label in a for pattern");
}

#[test]
fn fields_with_shape_dependent_attributes_stay_named() {
    for src in [
        "#[derive(Deserialize)]\nstruct S { #[serde(flatten)] rest: Map }",
        "#[derive(Deserialize)]\nstruct S { #[serde(default)] x: u8, y: u8 }",
        "#[derive(Deserialize)]\nstruct S { #[serde(default)] x: u8, #[cfg_attr(test, serde(default))] y: u8 }",
        "#[derive(Deserialize)]\nstruct S { #[cfg_attr(test, serde(flatten))] rest: Map }",
        "#[derive(Snafu)]\nstruct S { source: Error, location: Location }",
    ] {
        assert!(conversion(src, TUPLE).is_none(), "{src}");
    }
    assert!(conversion("#[derive(Deserialize)]\nstruct S { x: u8, #[serde(default)] y: u8 }", TUPLE).is_some());
    assert!(conversion("#[derive(Error)]\n#[error(\"bad {0}\")]\nstruct S(u8);", NAMED).is_none());
    assert!(conversion("#[derive(Serialize)]\n#[serde(remote = \"Str\")]\nstruct S<'a>(&'a str);", NAMED).is_none());
    assert!(conversion("#[cfg_attr(test, serde(remote = \"Str\"))]\nstruct S { x: u8 }", TUPLE).is_none());
}

#[test]
fn a_constructor_or_field_in_a_macro_body_blocks_conversion() {
    for (src, title) in [
        ("struct S(u8);\nmacro_rules! build { () => { S(0) } }", NAMED),
        ("struct S(u8);\nmacro_rules! build { () => { S(std::mem::size_of::<u8>() as u8) } }", NAMED),
        ("struct S(u8);\nmacro_rules! check { ($p:expr) => { assert_eq!($p.tokens.0, 2) } }", NAMED),
        ("struct S { value: u8 }\nmacro_rules! make { () => { $crate::S { value: 0 } } }", TUPLE),
    ] {
        assert!(conversion(src, title).is_none(), "{src}");
    }
}

#[test]
fn a_macro_in_another_source_can_construct_the_struct() {
    use crate::lsp::editing::action_struct_conv_macro::uses_shape;
    use ridx_format::{DefKind, WorkspaceIndex};
    use ridx_test_support::FixtureIndexBuilder;

    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("lib.rs");
    let macros = tmp.path().join("macros.rs");
    let index = tmp.path().join("index.ridx");
    let file = file.to_str().unwrap();
    let src = "pub struct S { pub value: u8 }";
    std::fs::write(file, src).unwrap();
    let mut builder = FixtureIndexBuilder::new("test_shape", "0.1.0");
    builder.add_def("S", "test_shape::S", DefKind::Struct, file, 1, 12, 1, 13);
    builder.add_def("make", "test_shape::make", DefKind::Macro, macros.to_str().unwrap(), 1, 14, 1, 18);
    builder.write_to_file(&index);
    let mut ws = WorkspaceIndex::open(&index).unwrap();
    ws.set_workspace_root(Some(tmp.path().to_path_buf()));
    std::fs::write(&macros, "macro_rules! make { () => { $crate::S { value: 1 } } }").unwrap();
    assert!(uses_shape(src, "S", 0, Some(&ws), file));
    std::fs::write(&macros, "macro_rules! make { () => { S(std::collections::HashMap::new()) } }").unwrap();
    assert!(uses_shape("struct S(Map);", "S", 1, Some(&ws), file));
    std::fs::write(&macros, "macro_rules! make { ($x:expr) => { $x.0 } }").unwrap();
    assert!(uses_shape("struct S(Map);", "S", 1, Some(&ws), file));
    std::fs::write(macros, "macro_rules! make { () => { Other(0) } } // S(3)").unwrap();
    assert!(!uses_shape(src, "S", 1, Some(&ws), file));
}

#[test]
fn tuple_arguments_keep_the_evaluation_order() {
    let src = "struct S<'a> { n: &'a mut usize, rest: &'a [u8] }\nfn f<'a>(n: &'a mut usize, buf: &'a [u8]) -> S<'a> { S { rest: &buf[*n..], n } }";
    assert_rustc_compiles(src, "slice before mutable borrow");
    assert!(conversion(src, TUPLE).is_none());
    let src = "struct S { x: u8, y: u8 }\nfn f() -> S { S { y: one(), x: two() } }";
    assert!(conversion(src, TUPLE).is_none());
    let src = "struct S { x: u8, y: u8 }\nfn f() -> S { S { y: 1, x: 2 } }";
    assert_rustc_compiles(&conversion(src, TUPLE).unwrap(), "reordered constants");
}

#[test]
fn return_stops_the_condition_but_a_closure_does_not() {
    let src = "#![deny(unused_parens)]\nstruct S(u8);\nfn f() -> impl Fn() -> S { if return || S(0) {} unreachable!() }";
    let out = conversion(src, NAMED).unwrap();
    assert!(out.contains("return || S { field1: 0 }"), "{out}");
    assert_rustc_compiles(&out, "return in a condition");
    let src = "struct S(u8);\nfn f() { match || S(0) { _ => {} } }";
    let out = conversion(src, NAMED).unwrap();
    assert!(out.contains("match || (S { field1: 0 })"), "{out}");
    assert_rustc_compiles(&out, "closure in a match head");
}

#[test]
fn a_shadowed_binding_is_not_a_field_owner_without_an_index() {
    let src = "struct S(u8);\nfn f() -> S {\n    let s = S(1);\n    S({ let s = (2u8,); s.0 })\n}";
    assert!(conversion(src, NAMED).is_none());
    let src = "struct S { x: u8 }\nstruct Other { x: u8 }\nfn f() -> u8 {\n    let s = S { x: 1 };\n    { let s = Other { x: 2 }; s.x }\n}";
    assert!(conversion(src, TUPLE).is_none());
    let src = "struct S(u8);\nmod other { pub fn S(x: u8) -> u8 { x } }\nfn f() -> S { S(other::S(1)) }";
    assert!(conversion(src, NAMED).is_none());
    let src = "struct S(u8);\nimpl S { fn dup(self) -> Self { Self(self.0) } }";
    assert_rustc_compiles(&conversion(src, NAMED).unwrap(), "unindexed local constructor");
}

#[test]
fn brace_literals_in_condition_heads_get_parentheses() {
    let src = "#![deny(unused_parens)]\n#[derive(PartialEq, PartialOrd, Clone, Copy)]\nstruct S(u32, u32);\n\
impl S {\n    fn small(self) -> bool { if self < Self(9, 0) { true } else { false } }\n}\n\
pub fn f(v: S, o: Option<S>) -> u32 {\n    let mut n = u32::from(v.small());\n    if v >= S(1, 59) { n += 1; }\n\
    while v < S(0, n) { n += 1; }\n    match S(2, 0) { S(a, _) if a > n => n += a, _ => {} }\n\
    if (v > S(3, 0)) { n += 1; }\n    if v == crate::S(5, 5) && o.is_some() { n += 1; }\n\
    if let S(a, _) = v { n += a; }\n    while let Some(S(a, _)) = o { n += a; break; }\n\
    for S(a, b) in [v] { n += a + b; }\n    for x in [S(4, 0)] { n += u32::from(x == v); }\n    if [S(6, 0)].contains(&v) { n += 1; }\n    n\n}\n";
    let out = conversion(src, NAMED).expect("conversion offered");
    for head in ["if self < (Self {", "if v >= (S {", "while v < (S {", "match (S {", "if (v > S {", "if v == (crate::S {", "if let S {", "for S {", "for x in [S {", "if [S {"] {
        assert!(out.contains(head), "{head}:\n{out}");
    }
    assert_rustc_compiles(&out, "struct literals in condition heads");
}
