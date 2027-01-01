/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A library module declared `#[path = "../../shared/x.rs"]` lies outside its package. The shard stores it as rustc spells it
//! relative to the package, `src/../../shared/x.rs`, and a client asks by the canonical absolute path `<ws>/shared/x.rs`.

use super::file_id_routing_tests::{workspace, write_shard};
use super::WorkspaceIndex;
use crate::writer::{IndexWriter, RawReference};
use crate::{DefKind, RawDefinition};
use std::path::{Path, PathBuf};

const STORED: &str = "src/../../shared/x.rs";

/// Package `a`: `take` defined in the outside module, called from `src/lib.rs` line 3.
fn write_package_a(dir: &Path) -> PathBuf {
    let mut writer = IndexWriter::new("a", "0.1.0");
    writer.add_definition(RawDefinition {
        def_id: 1,
        kind: DefKind::Fn,
        visibility: 1,
        is_macro_expansion: false,
        name: "take".into(),
        path: "a::x::take".into(),
        signature: None,
        file: STORED.into(),
        start_line: 1,
        start_col: 1,
        end_line: 1,
        end_col: 10,
    });
    writer.add_reference(RawReference {
        file: "src/lib.rs".into(),
        start_line: 3,
        start_col: 8,
        end_line: 3,
        end_col: 12,
        target_def_id: Some(1),
        target_path: "a::x::take".into(),
        target_file: Some(STORED.into()),
        target_unit: None,
        target_line: 1,
        target_col: 1,
        kind: DefKind::Fn,
        is_write: false,
        is_macro_expansion: false,
    });
    let path = dir.join("a.ridx");
    writer.write_to(&mut std::fs::File::create(&path).unwrap()).unwrap();
    path
}

struct Fixture {
    ws: WorkspaceIndex,
    base: PathBuf,
}

fn fixture() -> (tempfile::TempDir, Fixture) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    for d in ["ws/a/src", "ws/b/src", "ws/shared", "shards"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    for f in ["ws/a/src/lib.rs", "ws/b/src/lib.rs", "ws/shared/x.rs", "ws/shared/y.rs", "ws/shared/unrelated.rs"] {
        std::fs::write(base.join(f), "").unwrap();
    }
    let shards = base.join("shards");
    let a = write_package_a(&shards);
    // Package `b` reaches another file of `shared` the same way: its `../shared/y.rs` is not the file of `a`.
    let b = write_shard(&shards, "b", &[("src/../../shared/y.rs", "other", 1), ("src/lib.rs", "b_item", 1)]);
    let (ws_root, a_root, b_root) = (base.join("ws"), base.join("ws/a"), base.join("ws/b"));
    let ws = workspace(&[(a, a_root.to_str(), false), (b, b_root.to_str(), false)], ws_root.to_str().unwrap());
    (dir, Fixture { ws, base })
}

#[test]
fn external_module_path_from_working_folder_and_relative_reader_root() {
    let (_dir, Fixture { mut ws, base }) = fixture();
    let absolute = base.join("ws/shared/x.rs");
    let fid = ws.readers[0].find_file_id(STORED).unwrap();
    for relative in [false, true] {
        if relative {
            ws.source_roots[0] = Some("a".into());
        }
        for file in [absolute.to_str().unwrap(), "shared/x.rs"] {
            assert_eq!(ws.target_file_id_for_reader(0, file), Some(fid), "{file}, relative root: {relative}");
            assert_eq!(ws.resolved_reader_file_ids(file), vec![(0, fid)]);
            assert_eq!(ws.find_references_at(file, 1, 2).unwrap().references.len(), 1);
        }
    }
}

#[test]
fn external_module_path_accepts_either_drive_spelling() {
    let (_dir, Fixture { mut ws, base }) = fixture();
    let canonical = base.join("ws/shared/x.rs");
    let drive = crate::without_verbatim_prefix(&canonical);
    let package = base.join("ws/a");
    let fid = ws.readers[0].find_file_id(STORED).unwrap();
    for root in [package.as_path(), crate::without_verbatim_prefix(&package)] {
        ws.source_roots[0] = Some(root.to_owned());
        for file in [canonical.as_path(), drive] {
            let file = file.to_str().unwrap();
            assert_eq!(ws.target_file_id_for_reader(0, file), Some(fid), "{root:?}, {file}");
            assert_eq!(ws.find_definition_at(file, 1, 2).map(|d| d.name), Some("take"), "{root:?}, {file}");
        }
    }
}

#[test]
fn external_module_path() {
    let (_dir, Fixture { ws, base }) = fixture();
    let canonical = base.join("ws/shared/x.rs");
    let canonical = canonical.to_str().unwrap();
    let fid = ws.readers[0].find_file_id(STORED).expect("the stored spelling");

    // Asking by the stored spelling relative to the package works, as before.
    let by_spelling = base.join("ws/a").join(STORED);
    assert_eq!(ws.resolved_reader_file_ids(by_spelling.to_str().unwrap()), vec![(0, fid)], "the package-relative spelling");

    // And so does the canonical absolute path: exactly the owning reader and file id.
    assert_eq!(ws.reader_indices_for_file(canonical), vec![0]);
    assert_eq!(ws.target_file_id_for_reader(0, canonical), Some(fid));
    assert_eq!(ws.target_file_id_for_reader(1, canonical), None, "another package's `../shared` is another file");
    assert_eq!(ws.resolved_reader_file_ids(canonical), vec![(0, fid)]);

    // The definition and the references found from that path.
    assert_eq!(ws.find_definition_at(canonical, 1, 2).map(|d| d.name), Some("take"));
    let refs = ws.find_references_at(canonical, 1, 2).expect("references of take");
    assert_eq!(refs.target_symbol, "take");
    let at: Vec<_> = refs.references.iter().map(|r| (r.span.file_id(), r.span.start_line())).collect();
    assert_eq!(at.len(), 1, "the call in src/lib.rs: {at:?}");
    assert_eq!(at[0].1, 3);

    // The other package's file, and files no package includes, are not matched.
    let y = base.join("ws/shared/y.rs");
    assert_eq!(ws.reader_indices_for_file(y.to_str().unwrap()), vec![1]);
    for unrelated in ["ws/shared/unrelated.rs", "ws/shared/missing.rs", "ws/a/src/lib.rs"] {
        let file = base.join(unrelated);
        let want: Vec<usize> = if unrelated == "ws/a/src/lib.rs" { vec![0] } else { Vec::new() };
        let got: Vec<usize> = ws.resolved_reader_file_ids(file.to_str().unwrap()).into_iter().map(|(i, _)| i).collect();
        assert_eq!(got.len(), want.len(), "{unrelated}: {got:?}");
        assert_eq!(ws.find_definition_at(file.to_str().unwrap(), 1, 2).map(|d| d.name), None, "{unrelated}");
    }
}

/// A link on the path: the canonical name is the target's, and a spelling `..` through a link is another file.
#[cfg(unix)]
#[test]
fn external_module_path_through_a_symlinked_directory() {
    let (_dir, Fixture { ws, base }) = fixture();
    let link = base.join("ws/shared_link");
    std::os::unix::fs::symlink(base.join("ws/shared"), &link).unwrap();
    let fid = ws.readers[0].find_file_id(STORED).unwrap();
    let through_link = link.join("x.rs");
    assert_eq!(ws.resolved_reader_file_ids(through_link.to_str().unwrap()), vec![(0, fid)], "a client's name through the link");
}

/// A workspace of packages `a`..`d` (roots `ws/<name>`); `names(base)` gives the file spellings each shard stores.
fn spelled(names: impl Fn(&Path) -> [Vec<String>; 4]) -> (tempfile::TempDir, WorkspaceIndex, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    for d in ["ws/a/src", "ws/b/src", "ws/c/src", "ws/d/src", "ws/shared", "shards"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    for f in ["ws/a/src/util.rs", "ws/shared/x.rs"] {
        std::fs::write(base.join(f), "").unwrap();
    }
    let mut shards = Vec::new();
    for (name, files) in ["a", "b", "c", "d"].into_iter().zip(names(&base)) {
        let rows: Vec<(&str, &str, u32)> = files.iter().map(|f| (f.as_str(), name, 1)).collect();
        shards.push((write_shard(&base.join("shards"), name, &rows), base.join("ws").join(name)));
    }
    let roots: Vec<_> = shards.iter().map(|(p, r)| (p.clone(), r.to_str(), false)).collect();
    let ws = workspace(&roots, base.join("ws").to_str().unwrap());
    (dir, ws, base)
}

/// Every reader of `file` and its file id, as the union of the per-reader queries.
fn union_of_queries(ws: &WorkspaceIndex, file: &str) -> Vec<(usize, u32)> {
    (0..ws.readers.len()).filter_map(|i| ws.target_file_id_for_reader(i, file).map(|fid| (i, fid))).collect()
}

fn readers_of(mut ids: Vec<(usize, u32)>) -> Vec<usize> {
    ids.sort_unstable();
    ids.into_iter().map(|(i, _)| i).collect()
}

/// A file outside every package root: one unit reaches it by `..`, another stores the same absolute path literally. The `..`
/// reader must not hide the literal one (step 1b used to return early).
#[test]
fn parent_spelling_does_not_hide_a_literal_absolute_spelling() {
    let (_dir, ws, base) = spelled(|b| [vec![STORED.into()], vec!["src/lib.rs".into()], vec![b.join("ws/shared/x.rs").to_str().unwrap().to_string()], vec!["src/lib.rs".into()]]);
    let canonical = base.join("ws/shared/x.rs");
    let canonical = canonical.to_str().unwrap();
    assert_eq!(ws.reader_indices_for_file(canonical), vec![0, 2]);
    assert_eq!(readers_of(ws.resolved_reader_file_ids(canonical)), vec![0, 2]);
    assert_eq!(readers_of(union_of_queries(&ws, canonical)), vec![0, 2]);
}

/// A file inside package `a` that `b` and `d` reach by `..` (one with mixed separators): `a`'s own claim and the early
/// return of `or_includers` must not hide them.
#[test]
fn parent_spellings_of_a_file_inside_another_package_are_all_readers() {
    let sep = std::path::MAIN_SEPARATOR;
    let (up, mixed) = (format!("src{sep}..{sep}..{sep}a{sep}src{sep}util.rs"), format!("src{sep}../../a/src/util.rs"));
    let (_dir, ws, base) = spelled(|_| [vec!["src/util.rs".into()], vec![up.clone()], vec!["src/lib.rs".into()], vec![mixed.clone()]]);
    let file = base.join("ws/a/src/util.rs");
    let file = file.to_str().unwrap();
    assert_eq!(ws.reader_indices_for_file(file), vec![0, 1, 3]);
    assert_eq!(readers_of(ws.resolved_reader_file_ids(file)), vec![0, 1, 3]);
    assert_eq!(readers_of(union_of_queries(&ws, file)), vec![0, 1, 3]);
    assert_eq!(readers_of(ws.resolved_reader_file_ids("a/src/util.rs")), vec![0, 1, 3]);
    // Another file of `a` is only `a`'s.
    assert_eq!(ws.reader_indices_for_file(base.join("ws/a/src/lib.rs").to_str().unwrap()), vec![0]);
}

#[test]
fn parent_spelling_from_the_workspace_root_also_names_a_sibling() {
    let (_dir, ws, base) = spelled(|_| [vec!["src/util.rs".into()], vec!["b/src/../../a/src/util.rs".into()], vec![], vec![]]);
    let file = base.join("ws/a/src/util.rs");
    assert_eq!(ws.reader_indices_for_file(file.to_str().unwrap()), vec![0, 1]);
    assert_eq!(readers_of(ws.resolved_reader_file_ids(file.to_str().unwrap())), vec![0, 1]);
}
