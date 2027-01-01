/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Before a second index arrives, even a successful rename in the first root may be partial.
use super::owners::{linked_files, module_dir, path_attr};
use super::{MultiRootWorkspace, Path, PathBuf};
use crate::lsp::editing::safe_delete_scan::string_value;
use crate::overlay::OverlayManager;
use ridx_syntax::SyntaxKind as K;
use std::collections::{BTreeSet, HashSet};

impl MultiRootWorkspace {
    pub(crate) fn has_unloaded(&self) -> bool {
        !self.unloaded.is_empty()
    }

    /// For an external declaration any open package could be a caller. Inside a loaded
    /// workspace require evidence that the missing one links to a file in the answer.
    pub(crate) fn missing_owner<'a>(&'a self, files: &'a BTreeSet<PathBuf>, ov: &OverlayManager) -> Option<(&'a Path, &'a Path)> {
        match self.check_pending(files, ov) {
            Ok(missing) => missing,
            Err(folder) => Some((folder, files.first()?)),
        }
    }

    /// An unresolved include is a reason to warn, not evidence that an unrelated edit is unsafe.
    pub(crate) fn check_pending<'a>(&'a self, files: &'a BTreeSet<PathBuf>, ov: &OverlayManager) -> Result<Option<(&'a Path, &'a Path)>, &'a Path> {
        let Some(first) = self.unloaded.first() else { return Ok(None) };
        if let Some(file) = files.iter().find(|p| !self.roots().any(|root| p.starts_with(root))) {
            return Ok(Some((first, file)));
        }
        let mut unknown = None;
        for root in &self.unloaded {
            for (_, targets) in self.links.iter().filter(|(src, _)| src.starts_with(root)) {
                if let Some(file) = targets.iter().find_map(|path| files.get(path)) {
                    return Ok(Some((root, file)));
                }
            }
            let mut uncertain = false;
            if let Some(file) = included_from(root, files, ov, &mut uncertain) {
                return Ok(Some((root, file)));
            }
            if uncertain {
                unknown = Some(root.as_path());
            }
        }
        unknown.map_or(Ok(None), Err)
    }
}

/// Only for requests about uses while a folder lacks an index. A false positive here
/// delays a rename until that folder finishes indexing.
fn included_from<'a>(root: &Path, files: &'a BTreeSet<PathBuf>, ov: &OverlayManager, uncertain: &mut bool) -> Option<&'a Path> {
    let mut todo = vec![root.to_owned()];
    let mut seen = HashSet::new();
    while let Some(path) = todo.pop() {
        let real = ridx_format::canonicalize_cached(&path);
        if let Some(file) = files.get(&real) {
            return Some(file);
        }
        if !seen.insert(real.clone()) {
            continue;
        }
        if path.is_dir() {
            for entry in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                let child = entry.path();
                if matches!(entry.file_name().to_str(), Some("target" | ".git" | ".hg" | ".svn")) {
                    continue;
                }
                if child.extension().is_some_and(|e| e == "rs") || child.is_dir() {
                    todo.push(child);
                }
            }
            continue;
        }
        let disk;
        let text = if let Some(open) = path.to_str().and_then(|s| ov.get(s)).or_else(|| real.to_str().and_then(|s| ov.get(s))) {
            &open.text
        } else {
            if !path.is_file() {
                continue;
            }
            let Ok(saved) = std::fs::read_to_string(&path) else { continue };
            disk = saved;
            &disk
        };
        todo.extend(linked_files(&path, text));
        *uncertain |= !follow_children(&path, text, !real.starts_with(root), &mut todo);
    }
    None
}

/// The folder walk already covers ordinary modules inside the root. Outside it, look for
/// children beside a linked file and under the directory named after its stem.
fn follow_children(path: &Path, text: &str, outside: bool, todo: &mut Vec<PathBuf>) -> bool {
    let mut known = true;
    if text.contains("include") {
        let words: Vec<_> = ridx_syntax::lex(text).into_iter().filter(|t| !t.is_trivia()).map(|t| t.text(text)).collect();
        for (i, word) in words.iter().enumerate() {
            if *word == "include" && words.get(i + 1) == Some(&"!") {
                known &= include_target(path, words.get(i + 3..).unwrap_or_default(), outside, todo);
            }
        }
    }
    if outside && text.contains("mod") {
        let tree = ridx_syntax::parse(text);
        for module in tree.descendants(tree.root()).filter(|&n| tree.kind(n) == K::Module && tree.child(n, K::ItemList).is_none()) {
            if path_attr(&tree, module).is_some() {
                continue; // linked_files already followed the explicit path.
            }
            let Some(id) = tree.child(module, K::Name) else { return false };
            let name = ridx_syntax::sema_fn::norm_ident(tree.text(id));
            let Some(dir) = module_dir(&tree, path, module) else { return false };
            for base in [dir, path.with_extension("")] {
                todo.push(base.join(format!("{name}.rs")));
                todo.push(base.join(name).join("mod.rs"));
            }
        }
    }
    known
}

/// Resolve the package's directory, never the server process's environment. An ordinary
/// generated file under OUT_DIR cannot point back into another project's sources.
fn include_target(path: &Path, args: &[&str], outside: bool, todo: &mut Vec<PathBuf>) -> bool {
    let literal = |s: &str| s.starts_with('"') || s.starts_with('r') && s.contains('"');
    if args.first().is_some_and(|s| literal(s)) {
        return true; // Already collected by linked_files.
    }
    let ["concat", "!", "(", "env", "!", "(", key, ")", ",", suffix, ")", ..] = args else { return false };
    let Some(suffix) = string_value(suffix).filter(|s| s.starts_with(['/', '\\'])) else { return false };
    match string_value(key).as_deref() {
        Some("OUT_DIR") => !suffix.split(['/', '\\']).any(|part| part == ".."),
        Some("CARGO_MANIFEST_DIR") if !outside => {
            let Some(dir) = path.ancestors().skip(1).find(|p| p.join("Cargo.toml").is_file()) else { return false };
            todo.push(dir.join(suffix.trim_start_matches(['/', '\\'])));
            true
        }
        _ => false,
    }
}
