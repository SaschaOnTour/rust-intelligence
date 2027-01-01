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
use super::owners::{linked_files, module_dir};
use super::{MultiRootWorkspace, Path, PathBuf};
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
        let first = self.unloaded.first()?;
        if let Some(file) = files.iter().find(|p| !self.roots().any(|root| p.starts_with(root))) {
            return Some((first, file));
        }
        for root in &self.unloaded {
            for (_, targets) in self.links.iter().filter(|(src, _)| src.starts_with(root)) {
                if let Some(file) = targets.iter().find_map(|path| files.get(path)) {
                    return Some((root, file));
                }
            }
            if let Some(file) = included_from(root, files, ov) {
                return Some((root, file));
            }
        }
        None
    }
}

/// Only for requests about uses while a folder lacks an index. A false positive here
/// delays a rename until that folder finishes indexing.
fn included_from<'a>(root: &Path, files: &'a BTreeSet<PathBuf>, ov: &OverlayManager) -> Option<&'a Path> {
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
        if !follow_children(&path, text, !real.starts_with(root), &mut todo) {
            // Only the compiler can tell where this include leads.
            return files.first().map(PathBuf::as_path);
        }
    }
    None
}

/// The folder walk already covers ordinary modules inside the root. Outside it, look for
/// children beside a linked file and under the directory named after its stem.
fn follow_children(path: &Path, text: &str, outside: bool, todo: &mut Vec<PathBuf>) -> bool {
    if text.contains("include") {
        let words: Vec<_> = ridx_syntax::lex(text).into_iter().filter(|t| !t.is_trivia()).map(|t| t.text(text)).collect();
        for (i, word) in words.iter().enumerate() {
            if *word == "include" && words.get(i + 1) == Some(&"!") && !words.get(i + 3).is_some_and(|s| s.starts_with('"') || s.starts_with('r') && s.contains('"')) {
                return false;
            }
        }
    }
    if outside && text.contains("mod") {
        let tree = ridx_syntax::parse(text);
        for module in tree.descendants(tree.root()).filter(|&n| tree.kind(n) == K::Module && tree.child(n, K::ItemList).is_none()) {
            let Some(id) = tree.child(module, K::Name) else { return false };
            let name = ridx_syntax::sema_fn::norm_ident(tree.text(id));
            let Some(dir) = module_dir(&tree, path, module) else { return false };
            for base in [dir, path.with_extension("")] {
                todo.push(base.join(format!("{name}.rs")));
                todo.push(base.join(name).join("mod.rs"));
            }
        }
    }
    true
}
