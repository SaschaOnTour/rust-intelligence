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
use super::{owners::linked_files, MultiRootWorkspace, Path, PathBuf};
use crate::overlay::OverlayManager;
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
        } else if let Some(open) = path.to_str().and_then(|s| ov.get(s)).or_else(|| real.to_str().and_then(|s| ov.get(s))) {
            todo.extend(linked_files(&path, &open.text));
        } else if path.is_file() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                todo.extend(linked_files(&path, &text));
            }
        }
    }
    None
}
