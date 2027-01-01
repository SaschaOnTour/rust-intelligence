/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Document routing must not give an unrelated crate the first root's index.

use super::index_failed_tests::{package, publish_index, Loop};
use super::*;
use crate::lsp::protocol::path_to_uri;
use crate::lsp::MultiRootWorkspace;

#[test]
fn loading_or_removing_the_missing_folder_clears_its_warning() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let manifest = root.join("Cargo.toml");
    package(&root);
    let mut mr = MultiRootWorkspace::new();
    assert!(!mr.add_root(manifest.clone()));
    assert!(mr.has_unloaded());
    mr.remove_root(&manifest);
    assert!(!mr.has_unloaded());
    assert!(!mr.add_root(root.clone()));
    publish_index(&root);
    assert!(mr.add_root(root));
    assert!(!mr.has_unloaded());
}

#[test]
fn an_unloaded_root_can_reach_a_child_or_compute_an_include_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = ridx_format::canonicalize_best_effort(temp.path());
    let (a, b) = (root.join("a"), root.join("b"));
    package(&a);
    package(&b);
    publish_index(&a);
    let mut mr = MultiRootWorkspace::new();
    assert!(mr.add_root(a.clone()));
    assert!(!mr.add_root(b.clone()));
    let shared = a.join("src/shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("mod.rs"), "pub mod child;").unwrap();
    let child = shared.join("child.rs");
    std::fs::write(&child, "pub fn take() {}").unwrap();
    let files = [child.clone()].into();
    let ov = crate::overlay::OverlayManager::new();
    for source in ["#[path = \"../../a/src/shared/mod.rs\"] pub mod shared;", "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../a/src/shared/child.rs\"));"] {
        std::fs::write(b.join("src/lib.rs"), source).unwrap();
        assert_eq!(mr.missing_owner(&files, &ov), Some((b.as_path(), child.as_path())), "{source}");
    }
    std::fs::write(b.join("src/lib.rs"), "const S: &str = include_str!(concat!(\"a\", \"b\"));").unwrap();
    assert!(mr.missing_owner(&files, &ov).is_none());
    std::fs::write(b.join("src/lib.rs"), "#[path = \"../../a/src/shared/mod.rs\"] pub mod shared;").unwrap();
    std::fs::write(shared.join("mod.rs"), "#[path = \"actual.rs\"] pub mod child;").unwrap();
    assert!(mr.missing_owner(&files, &ov).is_none(), "an explicit path replaces the default child path");
    std::fs::write(shared.join("mod.rs"), "mod outer { pub mod child; }").unwrap();
    std::fs::create_dir_all(shared.join("outer")).unwrap();
    let nested = shared.join("outer/child.rs");
    std::fs::write(&nested, "pub fn take() {}").unwrap();
    assert!(mr.missing_owner(&[nested].into(), &ov).is_some());
}

#[test]
fn another_project_does_not_borrow_the_first_index() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    package(&a);
    package(&b);
    publish_index(&a);
    let mut l = Loop::new(&a);
    assert!(l.mr.add_root(a.clone()));
    assert!(l.mr.find_workspace_for_path(&a.join("src/new.rs")).is_some());
    for file in [b.join("src/lib.rs"), root.join("loose.rs")] {
        assert!(l.mr.find_workspace_for_path(&file).is_none());
        let key = file.to_str().unwrap();
        let uri = path_to_uri(key);
        l.ov.open_document(&uri, key, 1, "fn f() {}".into());
        let why = diagnostics_of(&l.lifecycle.flycheck, &l.ov, &l.mr, &l.lifecycle.reindex, key);
        assert!(matches!(why, Readiness::Unavailable(1, ref detail) if detail.detail == "notInAnyCrate"), "{why:?}");
    }
}

#[test]
fn external_module_is_owned_while_the_link_is_in_a_buffer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    let mut mr = MultiRootWorkspace::new();
    for sub in [&a, &b] {
        package(sub);
        publish_index(sub);
        assert!(mr.add_root(sub.clone()));
    }
    let file = root.join("shared.rs");
    std::fs::write(&file, "pub fn go() {}").unwrap();
    let parent = b.join("src/lib.rs");
    let parent = parent.to_str().unwrap();
    for text in ["#[path = \"../../shared.rs\"] mod x;", "include!(r#\"../../shared.rs\"#);"] {
        mr.note_links(parent, text);
        let owner = mr.find_workspace_for_path(&file).unwrap();
        assert_eq!(owner.workspace_root(), Some(b.as_path()));
        assert_eq!(mr.owners(&file).count(), 1);
        mr.note_links(parent, "");
        assert!(mr.find_workspace_for_path(&file).is_none());
    }
    mr.note_links(parent, "// include!(\"../../shared.rs\");\nfn unrelated() {}");
    assert!(mr.find_workspace_for_path(&file).is_none());
    std::fs::write(parent, "include!(\"../../shared.rs\");").unwrap();
    mr.close_links(parent);
    assert_eq!(mr.owners(&file).count(), 1);
    std::fs::write(parent, "pub fn unrelated() {}").unwrap();
    mr.refresh_links(&crate::overlay::OverlayManager::new());
    assert!(mr.find_workspace_for_path(&file).is_none());
    std::fs::create_dir_all(b.join("src/inner")).unwrap();
    mr.note_links(parent, "mod inner { #[path = \"../../../shared.rs\"] mod shared; }");
    assert_eq!(mr.owners(&file).count(), 1);
    let child = root.join("child.rs");
    std::fs::write(&child, "").unwrap();
    mr.note_links(file.to_str().unwrap(), "include!(\"child.rs\");");
    mr.note_links(child.to_str().unwrap(), "include!(\"shared.rs\");");
    assert_eq!(mr.owners(&child).count(), 1);
    mr.note_links(parent, "");
    assert_eq!(mr.owners(&child).count(), 0);
}
