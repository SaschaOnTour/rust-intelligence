/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `Implement default members` implements the trait the impl header names (not a bound's trait of the same name) and
//! keeps the meaning of prelude names the trait's module shadows (`fmt::Result`, `io::Result<T>`, a crate's `Result<T>`).

use super::code_action_assists_tests::{assert_rustc_compiles, query_deferred_and_resolve};
use super::setup_test_editing;
use crate::lsp::editing::action_default_resolve::trait_name_at;
use crate::overlay::OverlayManager;
use ridx_format::{DefKind, WorkspaceIndex};
use ridx_test_support::{apply_text_edits, FixtureIndexBuilder};
use std::fs;
use std::path::{Path, PathBuf};

const TITLE: &str = "Implement default members";

fn implemented(code: &str, uri: &str, line: u32, ws: &WorkspaceIndex, ov: &OverlayManager) -> Option<String> {
    let actions = query_deferred_and_resolve(uri, line, 8, ws, ov);
    actions.iter().find(|(t, _)| t == TITLE).map(|(_, e)| apply_text_edits(code, e.as_array().unwrap()))
}

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("ridx_default_shadow_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src")).unwrap();
    root
}

/// An index holding the trait `path` defined at `def` in `def_file` and referenced from `refs` of `impl_file`.
fn index_with_trait(root: &Path, path: &str, def_file: &str, def: (u32, u32), impl_file: &str, refs: &[(u32, u32, u32)]) -> WorkspaceIndex {
    let mut builder = FixtureIndexBuilder::new("fx", "0.1.0");
    let name = path.rsplit("::").next().unwrap();
    let id = builder.add_def(name, path, DefKind::Trait, def_file, def.0, def.1, def.0, def.1 + name.len() as u32);
    for &(line, col, _) in refs {
        builder.add_ref(path, impl_file, line, col, line, col + name.len() as u32, Some(id), Some(def_file), def.0, def.1, DefKind::Trait);
    }
    let ridx = root.join("index.ridx");
    builder.write_to_file(&ridx);
    let mut ws = WorkspaceIndex::open(&ridx).unwrap();
    ws.set_workspace_root(Some(root.to_path_buf()));
    ws
}

#[test]
fn test_default_members_keep_a_crate_result_alias_the_impl_imports() {
    let (temp, ws, mut ov, _) = setup_test_editing();
    let path = temp.join("src/shadow_alias.rs");
    let uri = format!("file://{}", path.to_str().unwrap());
    let code = concat!(
        "pub type Result<T> = core::result::Result<T, String>;\n",
        "pub trait Decoder {\n",
        "    fn decode_chain(&self, tokens: Vec<String>) -> Result<Vec<String>>;\n",
        "    fn decode(&self, tokens: Vec<String>) -> Result<String> {\n",
        "        let _ = self.decode_chain(tokens)?;\n",
        "        Ok(String::new())\n",
        "    }\n",
        "}\n",
        "pub mod imports {\n",
        "    use crate::{Decoder, Result};\n",
        "    pub struct Joined;\n",
        "    impl Decoder for Joined {\n",
        "        fn decode_chain(&self, tokens: Vec<String>) -> Result<Vec<String>> { Ok(tokens) }\n",
        "    }\n",
        "}\n",
        "pub mod bare {\n",
        "    use crate::Decoder;\n",
        "    pub struct Plain;\n",
        "    impl Decoder for Plain {\n",
        "        fn decode_chain(&self, tokens: Vec<String>) -> crate::Result<Vec<String>> { Ok(tokens) }\n",
        "    }\n",
        "}\n",
    );
    ov.open_document(&uri, path.to_str().unwrap(), 1, code.to_string());
    let updated = implemented(code, &uri, 12, &ws, &ov).expect("the impl's module imports the trait's `Result`");
    assert!(updated.contains("fn decode(&self, tokens: Vec<String>) -> Result<String> {") && !updated.contains("core::result::Result<String>"), "{updated}");
    assert_rustc_compiles(&updated, TITLE);
    // The prelude's `Result` there takes two arguments: a bare copy cannot be right, and no path is known without the index.
    assert_eq!(implemented(code, &uri, 18, &ws, &ov), None);
}

#[test]
fn test_default_members_implement_the_header_trait_not_a_bound_of_the_same_name() {
    let root = temp_root("header");
    let file = root.join("src/lib.rs");
    let f = file.to_str().unwrap();
    let code = concat!(
        "pub mod io {\n",
        "    pub trait Write {\n",
        "        fn write(&mut self, b: &[u8]) -> usize;\n",
        "        fn by_ref(&mut self) -> &mut Self where Self: Sized { self }\n",
        "    }\n",
        "}\n",
        "pub mod fmt {\n",
        "    pub trait Write {\n",
        "        fn write_str(&mut self, s: &str) -> usize;\n",
        "        fn write_char(&mut self, c: char) -> usize { let _ = c; self.write_str(\"\") }\n",
        "    }\n",
        "}\n",
        "pub struct Out<W>(pub W);\n",
        "impl<W: io::Write> fmt::Write for Out<W> {\n",
        "    fn write_str(&mut self, s: &str) -> usize { s.len() }\n",
        "}\n",
    );
    fs::write(&file, code).unwrap();
    let mut builder = FixtureIndexBuilder::new("fx", "0.1.0");
    let io = builder.add_def("Write", "fx::io::Write", DefKind::Trait, f, 2, 15, 2, 20);
    let fm = builder.add_def("Write", "fx::fmt::Write", DefKind::Trait, f, 8, 15, 8, 20);
    builder.add_ref("fx::io::Write", f, 14, 13, 14, 18, Some(io), Some(f), 2, 15, DefKind::Trait);
    builder.add_ref("fx::fmt::Write", f, 14, 25, 14, 30, Some(fm), Some(f), 8, 15, DefKind::Trait);
    let ridx = root.join("index.ridx");
    builder.write_to_file(&ridx);
    let mut ws = WorkspaceIndex::open(&ridx).unwrap();
    ws.set_workspace_root(Some(root.clone()));
    let ov = OverlayManager::new();
    let updated = implemented(code, &format!("file://{f}"), 14, &ws, &ov).expect("`fmt::Write` has a default member");
    assert!(updated.matches("fn write_char").count() == 2 && updated.matches("fn by_ref").count() == 1, "{updated}");
    assert_rustc_compiles(&updated, TITLE);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_default_members_write_a_std_trait_module_result_through_its_module() {
    let root = temp_root("std");
    let lib = root.join("library/core/src/fmt/mod.rs");
    fs::create_dir_all(lib.parent().unwrap()).unwrap();
    let trait_src = concat!(
        "pub type Result = result::Result<(), Error>;\n",
        "pub struct Error;\n",
        "pub trait Write {\n",
        "    fn write_str(&mut self, s: &str) -> Result;\n",
        "    fn write_char(&mut self, c: char) -> Result {\n",
        "        let _ = c;\n",
        "        self.write_str(\"\")\n",
        "    }\n",
        "}\n",
    );
    fs::write(&lib, trait_src).unwrap();
    let file = root.join("src/out.rs");
    let f = file.to_str().unwrap();
    let code = concat!("pub struct Out;\n", "impl std::fmt::Write for Out {\n", "    fn write_str(&mut self, _s: &str) -> std::fmt::Result { Ok(()) }\n", "}\n",);
    fs::write(&file, code).unwrap();
    let ws = index_with_trait(&root, "core::fmt::Write", lib.to_str().unwrap(), (3, 11), f, &[(2, 16, 0)]);
    let ov = OverlayManager::new();
    let updated = implemented(code, &format!("file://{f}"), 2, &ws, &ov).expect("`write_char` is a default member");
    assert!(updated.contains("fn write_char(&mut self, c: char) -> core::fmt::Result {"), "{updated}");
    assert_rustc_compiles(&updated, TITLE);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_default_members_write_a_reexported_io_result_with_its_argument() {
    let root = temp_root("io");
    let lib = root.join("library/std/src/io/mod.rs");
    fs::create_dir_all(lib.parent().unwrap()).unwrap();
    let trait_src = concat!(
        "pub use self::error::{Error, Result};\n",
        "pub trait Seek {\n",
        "    fn seek(&mut self, pos: u64) -> Result<u64>;\n",
        "    fn tell(&mut self) -> Result<u64> {\n",
        "        self.seek(0)\n",
        "    }\n",
        "}\n",
    );
    fs::write(&lib, trait_src).unwrap();
    let file = root.join("src/seek.rs");
    let f = file.to_str().unwrap();
    let code =
        concat!("pub trait Seek {\n", "    fn seek(&mut self, pos: u64) -> std::io::Result<u64>;\n", "    fn tell(&mut self) -> std::io::Result<u64> { self.seek(0) }\n", "}\n");
    // The copy is checked against a local mirror of the trait, so it compiles without the real `Seek`'s `SeekFrom`.
    let impl_code = concat!("pub struct Cursor;\n", "impl io::Seek for Cursor {\n", "    fn seek(&mut self, pos: u64) -> std::io::Result<u64> { Ok(pos) }\n", "}\n");
    fs::write(&file, impl_code).unwrap();
    let ws = index_with_trait(&root, "std::io::Seek", lib.to_str().unwrap(), (2, 11), f, &[(2, 10, 0)]);
    let ov = OverlayManager::new();
    let updated = implemented(impl_code, &format!("file://{f}"), 2, &ws, &ov).expect("`tell` is a default member");
    assert!(updated.contains("fn tell(&mut self) -> std::io::Result<u64> {"), "{updated}");
    let mirror = format!("pub mod io {{\n    {}\n}}\n{}", code.replace('\n', "\n    "), updated);
    assert_rustc_compiles(&mirror, TITLE);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_default_members_find_the_trait_name_after_the_impl_generics() {
    let hdr = "impl<W: io::Write, F: for<'a> Fn(&'a dyn io::Write)> fmt::Write for Out<W, F> {";
    let at = trait_name_at(hdr, 0, hdr.len() - 1, "Write").unwrap();
    assert_eq!(&hdr[at - 5..at], "fmt::");
    assert_eq!(trait_name_at("impl io::Write for X where X: fmt::Write {", 0, 41, "Write"), Some(9));
    let hdr = "impl 模块::Write for X {";
    assert_eq!(trait_name_at(hdr, 0, hdr.len() - 1, "Write"), hdr.find("Write"));
}
