/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A module can live outside every open folder. Its identity is its source file, not its module path.
use super::{MultiRootWorkspace, Path, PathBuf, WorkspaceIndex};
use crate::lsp::editing::safe_delete_scan::string_value;
use ridx_format::canonicalize_cached;
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree};
use std::collections::{HashMap, HashSet};

/// Source files named in open buffers, before their next compiler run.
pub(super) type Links = HashMap<PathBuf, Vec<PathBuf>>;

pub(super) fn path_attr(tree: &SyntaxTree<'_>, module: NodeId) -> Option<String> {
    tree.children(module).filter(|&n| tree.kind(n) == K::Attr).find_map(|attr| {
        let text = tree.text(attr);
        let words: Vec<_> = ridx_syntax::lex(text).into_iter().filter(|t| !t.is_trivia()).map(|t| t.text(text)).collect();
        match words.as_slice() {
            ["#", "[", "path", "=", lit, "]"] => string_value(lit),
            _ => None,
        }
    })
}

pub(super) fn module_dir(tree: &SyntaxTree<'_>, file: &Path, module: NodeId) -> Option<PathBuf> {
    let mut dir = file.parent()?.to_owned();
    let parents: Vec<_> = tree.ancestors(module).filter(|&id| tree.kind(id) == K::Module).collect();
    for (i, parent) in parents.into_iter().rev().enumerate() {
        if let Some(path) = path_attr(tree, parent) {
            dir.push(path);
        } else {
            if i == 0 && !matches!(file.file_stem()?.to_str()?, "lib" | "main" | "mod") {
                dir.push(file.file_stem()?);
            }
            dir.push(ridx_syntax::sema_fn::norm_ident(tree.text(tree.child(parent, K::Name)?)));
        }
    }
    Some(dir)
}

pub(super) fn linked_files(file: &Path, text: &str) -> Vec<PathBuf> {
    let Some(dir) = file.parent() else { return Vec::new() };
    if !text.contains("include") && !(text.contains("path") && text.contains("mod") && text.contains('#')) {
        return Vec::new();
    }
    let tree = ridx_syntax::parse(text);
    let mut found = Vec::new();
    for n in tree.descendants(tree.root()) {
        let path = match tree.kind(n) {
            K::Module if tree.child(n, K::ItemList).is_none() => path_attr(&tree, n).and_then(|name| Some(module_dir(&tree, file, n)?.join(name))),
            K::MacroCall if tree.text(n).contains("include") => {
                let call = tree.text(n);
                let tokens: Vec<_> = ridx_syntax::lex(call).into_iter().filter(|t| !t.is_trivia()).map(|t| t.text(call)).collect();
                tokens.windows(4).find(|w| w[0] == "include" && w[1] == "!").and_then(|w| string_value(w[3])).map(|path| dir.join(path))
            }
            _ => continue,
        };
        if let Some(path) = path {
            found.push(ridx_format::canonicalize_best_effort(&path));
        }
    }
    found
}

/// No dependency or data file read by a macro is a source to replace in a session compile.
fn compiled(ws: &WorkspaceIndex, path: &Path) -> bool {
    let Some(file) = ridx_format::without_verbatim_prefix(path).to_str() else { return false };
    let known = ws.resolved_reader_file_ids(file);
    if !known.is_empty() {
        return known.iter().any(|&(i, _)| !ws.is_reader_external(i));
    }
    // Files with no items can be present only in the compiler's list of source inputs.
    !crate::lsp::reindex::is_cached_source(path) && ws.units_with_source(file).into_iter().any(|i| !ws.is_reader_external(i))
}

impl MultiRootWorkspace {
    pub(crate) fn note_links(&mut self, file: &str, text: &str) {
        let path = canonicalize_cached(Path::new(file));
        let targets = linked_files(&path, text);
        if targets.is_empty() {
            self.links.remove(&path);
        } else {
            self.links.insert(path, targets);
        }
    }

    /// A save can introduce a module before the new index knows it. On close keep the
    /// links on disk, but drop any which only the discarded buffer contained.
    pub(crate) fn close_links(&mut self, file: &str) {
        self.note_links(file, &std::fs::read_to_string(file).unwrap_or_default());
    }

    pub(crate) fn refresh_links(&mut self, ov: &crate::overlay::OverlayManager) {
        let closed: Vec<_> = self.links.keys().filter_map(|p| p.to_str()).filter(|p| ov.get(p).is_none()).map(str::to_owned).collect();
        for file in closed {
            self.close_links(&file);
        }
    }

    fn linked(&self, ws: &WorkspaceIndex, path: &Path) -> bool {
        if self.links.is_empty() {
            return false;
        }
        let mut pending = vec![path];
        let mut seen = HashSet::new();
        while let Some(next) = pending.pop() {
            if seen.insert(next) {
                for (source, targets) in &self.links {
                    if targets.iter().any(|p| p == next) {
                        if compiled(ws, source) {
                            return true;
                        }
                        pending.push(source);
                    }
                }
            }
        }
        false
    }

    /// File and roots are canonical. A request in a shared file can have more than one answer.
    pub(crate) fn owners<'a: 'b, 'b>(&'a self, file: &'b Path) -> impl Iterator<Item = (usize, &'a Path, &'a WorkspaceIndex)> + 'b {
        self.roots.iter().enumerate().filter_map(move |(i, (root, ws))| (compiled(ws, file) || self.linked(ws, file)).then_some((i, root.as_path(), ws)))
    }

    pub fn find_workspace_for_path(&self, file: &Path) -> Option<&WorkspaceIndex> {
        if self.roots.is_empty() {
            return None;
        }
        let path = canonicalize_cached(file);
        if let Some((focus, idx)) = &self.focus {
            if *focus == path {
                return Some(&self.roots[*idx].1);
            }
        }
        // Most requests are in the folder. Preserve the innermost root even for a new file.
        if let Some((_, ws)) = self.roots.iter().filter(|(r, _)| path.starts_with(r)).max_by_key(|(r, _)| r.as_os_str().len()) {
            return Some(ws);
        }
        // A shard can contain a rooted name without a drive. Canonicalizing it on
        // Windows supplies the current drive and loses the exact key in the file table.
        if !file.is_absolute() && file != path {
            if let Some(ws) = self.all_workspaces().find(|ws| file.to_str().is_some_and(|name| !ws.resolved_reader_file_ids(name).is_empty())) {
                return Some(ws);
            }
        }
        // The library shards use toolchain-relative paths. An editor opens their absolute names.
        if path.iter().any(|part| part == "library")
            && crate::lsp::navigation::type_definition_parse::sysroot_rust_src().is_some_and(|src| path.starts_with(canonicalize_cached(src).join("library")))
        {
            return self.first_workspace();
        }
        if self.roots.len() == 1 && crate::lsp::reindex::is_cached_source(&path) {
            let ws = &self.roots[0].1;
            return (crate::lsp::closed_files::has_source(ws, path.to_str()?) || self.linked(ws, &path)).then_some(ws);
        }
        self.owners(&path).max_by_key(|(_, root, _)| (root.as_os_str().len(), *root)).map(|(_, _, ws)| ws).or_else(|| {
            let file = path.to_str()?;
            self.all_workspaces().find(|ws| crate::lsp::closed_files::has_source(ws, file))
        })
    }

    /// A save or edit invalidates all the projects that read the file, even if one contains it.
    pub(crate) fn affected_roots(&self, reindex: &crate::lsp::reindex::Reindexer, file: &Path) -> Vec<PathBuf> {
        let mut roots: Vec<_> = super::workspace_root_of(self, reindex, file).into_iter().collect();
        if self.len() > 1 {
            let path = canonicalize_cached(file);
            for (_, root, _) in self.owners(&path) {
                if roots.first().is_none_or(|first| first != root) {
                    roots.push(root.to_owned());
                }
            }
        }
        roots
    }

    /// Ask another owner at the same declaration. Restore ordinary routing even if a handler unwinds.
    pub(crate) fn in_owner<T>(&mut self, file: &Path, index: usize, run: impl FnOnce(&Self) -> T) -> T {
        struct Scoped<'a>(&'a mut MultiRootWorkspace);
        impl Drop for Scoped<'_> {
            fn drop(&mut self) {
                self.0.focus = None;
            }
        }
        self.focus = Some((file.to_owned(), index));
        let scoped = Scoped(self);
        run(scoped.0)
    }
}
