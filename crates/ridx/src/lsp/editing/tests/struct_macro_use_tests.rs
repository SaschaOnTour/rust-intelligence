/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A macro in a different file reads a field or generates its name. Neither is an ordinary reference.

use super::code_action_assists_tests::query_deferred_and_resolve;
use crate::overlay::OverlayManager;
use ridx_format::writer::{IndexWriter, PlaceInMacro, RawDefinition, RawReference};
use ridx_format::{DefKind, WorkspaceIndex, Written};

fn offer(body: bool, field: &str, target_unit: &str, named: bool) -> bool {
    offer_at(body, field, target_unit, named, None)
}

fn offer_at(body: bool, field: &str, target_unit: &str, named: bool, local_derive: Option<&str>) -> bool {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("lib.rs");
    let path = file.to_str().unwrap();
    let decl = if named { "struct S(u8);\n" } else { "pub struct S { pub x: u8 }\n" };
    let src = format!("#[derive(Debug)]\n{decl}#[derive(Clone)]\nstruct Mirror;\n");
    let source = src.as_str();
    let line = 2;
    std::fs::write(path, source).unwrap();
    let other = tmp.path().join("test.rs");
    let code = if body { "macro_rules! read { ($p:expr) => { $p.x } }" } else { "#[derive(FromArgs)] struct Args;" };
    std::fs::write(&other, code).unwrap();
    let mut writer = IndexWriter::new("sample", "0.1.0");
    writer.set_unit_key("unit");
    for (id, name, full, kind) in [(1, "S", "sample::S", DefKind::Struct), (2, "x", "sample::S::x", DefKind::Field)] {
        if named && name == "x" {
            continue;
        }
        let col = decl.find(name).unwrap() as u32 + 1;
        writer.add_definition(RawDefinition {
            def_id: id,
            kind,
            visibility: 0,
            is_macro_expansion: false,
            name: name.into(),
            file: path.into(),
            path: full.into(),
            signature: None,
            start_line: line,
            start_col: col,
            end_line: line,
            end_col: col + 1,
        });
    }
    let (origin, at, col) = match local_derive {
        Some(name) => (&file, if name == "Debug" { 1 } else { 3 }, 10),
        None => (&other, 1, code.rfind(if body { "x" } else { "FromArgs" }).unwrap() as u32 + 1),
    };
    let edge = RawReference {
        file: origin.to_string_lossy().into_owned(),
        start_line: at,
        start_col: col,
        end_line: at,
        end_col: col + local_derive.map_or(if body { 1 } else { 8 }, |n| n.len() as u32),
        target_def_id: None,
        target_path: field.into(),
        target_file: Some(path.into()),
        target_unit: Some(target_unit.into()),
        target_line: line,
        target_col: decl
            .find(if !named {
                "x"
            } else if field == "sample::S" {
                "S"
            } else {
                "u8"
            })
            .unwrap() as u32
            + 1,
        kind: if field == "sample::S" { DefKind::StructCtor } else { DefKind::Field },
        is_write: false,
        is_macro_expansion: !body,
    };
    if body {
        writer.add_name_in_macro(edge, Written::Name, PlaceInMacro { is_of_other_crate: false, is_declaration: false });
    } else {
        writer.add_reference_as(edge, Written::Unknown, true);
    }
    let index = tmp.path().join("index.ridx");
    writer.write_to(&mut std::fs::File::create(&index).unwrap()).unwrap();
    let mut ws = WorkspaceIndex::open(&index).unwrap();
    ws.set_workspace_root(Some(tmp.path().to_owned()));
    let uri = format!("file://{path}");
    let mut ov = OverlayManager::new();
    ov.open_document(&uri, path, 1, source.to_string());
    let title = if named { "Convert to named struct" } else { "Convert to tuple struct" };
    query_deferred_and_resolve(&uri, line - 1, decl.find('S').unwrap() as u32, &ws, &ov).iter().any(|(t, _)| t == title)
}

fn offers_tuple(body: bool, field: &str, target_unit: &str) -> bool {
    offer(body, field, target_unit, false)
}

#[test]
fn the_structs_own_derive_follows_its_new_shape() {
    assert!(offer_at(false, "sample::S::0", "unit", true, Some("Debug")));
    assert!(offer_at(false, "sample::S", "unit", true, Some("Debug")));
    assert!(offer_at(false, "sample::S::x", "unit", false, Some("Debug")));
}

#[test]
fn a_derive_on_another_item_in_the_same_file_keeps_its_fields() {
    assert!(!offer_at(false, "sample::S::0", "unit", true, Some("Clone")));
    assert!(!offer_at(false, "sample::S::x", "unit", false, Some("Clone")));
}

#[test]
fn another_types_derive_reads_the_tuple_field() {
    assert!(!offer(false, "sample::S::0", "unit", true));
    assert!(offer(false, "sample::Other::0", "unit", true));
}

#[test]
fn a_macro_emits_a_call_to_the_constructor() {
    assert!(!offer(false, "sample::S", "unit", true));
    assert!(offer(false, "sample::S", "different", true));
}

#[test]
fn a_derive_writes_the_field_name() {
    assert!(!offers_tuple(false, "sample::S::x", "unit"));
    assert!(offers_tuple(false, "sample::Other::x", "unit"));
}

#[test]
fn another_file_names_the_field_in_a_macro_body() {
    assert!(!offers_tuple(true, "sample::S::x", "unit"));
    assert!(offers_tuple(true, "sample::S::x", "different"));
}
