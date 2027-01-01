/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An absolute path in the coordinates a reader stores its files in, looked up by spelling, and the workspace crates
//! that compile a file from outside their package.

use super::{fast_path_starts_with, is_clean_posix_bytes};
use crate::paths::{canonicalize_cached, normalize_path, resolve_cached};
use crate::workspace::WorkspaceIndex;
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

impl WorkspaceIndex {
    /// `top`, the readers whose source root holds `file_path`, unless none of them compiles it while workspace crates
    /// elsewhere do: they include it from outside their package by `#[path]` (a `crates/core` that takes all of `src/`,
    /// the root package's directory, from modules the root package's own crates do not compile). Then those crates.
    pub(super) fn or_includers(&self, top: Vec<usize>, file_path: &str) -> Vec<usize> {
        let p = Path::new(file_path);
        let ws = self.workspace_root.as_deref();
        let anchored = ws.filter(|_| p.is_relative()).map(|ws| ws.join(p));
        let abs = anchored.as_deref().unwrap_or(p);
        let names: Vec<&str> = [Some(file_path), anchored.as_deref().and_then(Path::to_str)].into_iter().flatten().collect();
        // The file as the file system resolves it, once per request and remembered: own sources are recorded that way, and
        // an includer may store a linked file by its target (review of PR #22).
        let resolved = std::cell::OnceCell::new();
        let canonical = || resolved.get_or_init(|| abs.is_absolute().then(|| canonicalize_cached(abs)).filter(|c| c != abs)).as_deref();
        // A reader also holds a file its sidecar hashes, as a reader with an empty file table knows its files, but only
        // as one of its own sources when it lists them: a unit hashes files it only read spans from too, a dependency's
        // generic or inline item, which another crate compiles (reviews of PR #22).
        // Both under the names asked for and under the resolved one (review of PR #22).
        let named = |set: &dyn Fn(&str) -> bool| names.iter().any(|n| set(n)) || canonical().and_then(Path::to_str).is_some_and(set);
        let recorded = |i: usize| {
            let hashed = self.reader_file_hashes.get(i).is_some_and(|h| named(&|n| h.contains_key(n)));
            let own = self.paths.get(i).and_then(|path| self.own_sources.get(path));
            hashed && own.is_none_or(|own: &HashSet<String>| named(&|n| own.contains(n)))
        };
        if top.iter().any(|&i| self.target_file_id_for_reader(i, file_path).is_some() || recorded(i)) {
            return top;
        }
        // The candidates come from the tables of stored spellings, under the request's path and the one it resolves to, as
        // given and relative to the workspace root: proving that no crate includes a new file costs a few hash lookups,
        // not a scan of every package (review of PR #22). Without valid tables, every reader is a candidate.
        let mut candidates: Vec<usize> = (0..self.readers.len()).filter(|&i| !self.is_reader_dependency(i) && recorded(i)).collect();
        let um = &self.unit_match;
        if um.is_valid_for_readers(&self.readers) {
            for q in std::iter::once(abs).chain(canonical()) {
                for key in [q.to_str(), ws.and_then(|w| q.strip_prefix(w).ok()).and_then(|r| r.to_str())].into_iter().flatten() {
                    candidates.extend(um.file_to_readers.get(key).into_iter().chain(um.dotted_files.get(key)).flatten().map(|&(r, _)| r));
                }
            }
        } else {
            candidates.extend(0..self.readers.len());
        }
        // A package that reaches the file by `..` out of its own directory stores it so: the form relative to its root.
        candidates.extend(std::iter::once(abs).chain(canonical()).flat_map(|q| self.parent_spelling_readers(q)));
        candidates.sort_unstable();
        candidates.dedup();
        // Each one confirmed by spelling, never resolving paths of other packages (`lexical_file_id`).
        let spelled = |i: usize, q: &Path| {
            if q.is_absolute() {
                self.lexical_file_id(i, q, is_clean_posix_bytes(q.as_os_str().as_encoded_bytes())).is_some()
            } else {
                q.to_str().is_some_and(|s| self.reader_find_file_id(i, s).is_some())
            }
        };
        let includes = |i: usize| recorded(i) || spelled(i, abs) || canonical().is_some_and(|c| spelled(i, c));
        let includers: Vec<usize> = candidates.into_iter().filter(|&i| !self.is_reader_dependency(i) && !top.contains(&i) && includes(i)).collect();
        if includers.is_empty() {
            top
        } else {
            includers
        }
    }

    /// `p` (absolute) as the reader at `reader_idx` may store it, to try in order: relative to the workspace root, then
    /// relative to the reader's source root, each with the root it is relative to. A file under the reader's source root
    /// (under the workspace root, for a reader that records none) is tried in both forms. A workspace crate stores every
    /// file relative to the workspace root, also one outside its package that it includes by `#[path]` or `include!`
    /// (`crates/core/src/../../../src/api/client.rs`), so for it a file anywhere under the workspace root is tried in that
    /// form as well: a crate that takes all of the root package's `src/` that way had no go to definition in those files.
    /// A dependency stores its paths relative to its own package, where that form would name another file.
    fn stored_forms_of_absolute<'p, 's>(&'s self, reader_idx: usize, p: &'p Path, p_clean: bool) -> [Option<(Cow<'p, str>, &'s Path)>; 3] {
        let root_opt = self.reader_root(reader_idx);
        let ws_opt = self.workspace_root.as_deref();
        let in_root = match (root_opt, ws_opt) {
            (Some(root), _) if root.is_absolute() => fast_path_starts_with(p, p_clean, root),
            (Some(root), Some(ws)) => p.starts_with(ws.join(root)),
            (Some(_), None) => false,
            (None, Some(ws)) => fast_path_starts_with(p, p_clean, ws),
            (None, None) => true,
        };
        let relative_to = |base: &'s Path| p.strip_prefix(base).ok().and_then(|r| r.to_str()).map(|s| (Cow::Borrowed(s), base));
        let ws_rel = ws_opt.filter(|_| in_root || !self.is_reader_dependency(reader_idx)).and_then(relative_to);
        let root_rel = root_opt.filter(|_| in_root).and_then(relative_to);
        // A file outside the package that the package includes by `#[path = "../../shared/x.rs"]` is stored relative to the package
        // root with its `..` (`src/../../shared/x.rs`), found by the normalized form of that. Only a reader with such spellings looks.
        let parents = root_opt.filter(|_| !in_root && self.unit_match.reader_has_special(reader_idx)).and_then(|root| {
            let name = if root.is_absolute() { relative_with_parents(p, root)? } else { relative_with_parents(p, &ws_opt?.join(root))? };
            Some((Cow::Owned(name), root))
        });
        [ws_rel, root_rel, parents]
    }

    /// A client can also ask for the path relative to the workspace, outside the package.
    pub(super) fn anchored_file_id(&self, reader: usize, file: &Path) -> Option<(u32, String)> {
        if !self.unit_match.parent_files.get(file.file_name()?)?.contains(&reader) {
            return None;
        }
        let path = self.workspace_root.as_ref()?.join(file);
        let (id, stored) = self.lexical_file_id(reader, &path, false)?;
        Some((id, stored.into_owned()))
    }

    /// The readers of the workspace packages that store the absolute `p` by a `..` spelling out of their own directory, found by a
    /// table lookup per reader that has such spellings, never by a scan of the files of a reader.
    pub(in crate::workspace) fn parent_spelling_readers(&self, p: &Path) -> Vec<usize> {
        let Some(readers) = p.file_name().and_then(|name| self.unit_match.parent_files.get(name)) else { return Vec::new() };
        if !p.is_absolute() || !self.unit_match.is_valid_for_readers(&self.readers) {
            return Vec::new();
        }
        let p_clean = is_clean_posix_bytes(p.as_os_str().as_encoded_bytes());
        readers.iter().copied().filter(|&i| !self.is_reader_dependency(i) && self.lexical_file_id(i, p, p_clean).is_some()).collect()
    }

    /// `found`, when a reader of it compiles `file_path`, plus the readers that reach the absolute `abs` (or its resolved `canon`) by a `..` spelling out of their own
    /// directory, whichever package holds the file: another package's own claim never hides them. Free when no reader
    /// stores such a spelling: the file system is not asked then.
    pub(super) fn with_parent_spellings(&self, mut found: Vec<usize>, file_path: &str, abs: Option<&Path>, canon: Option<&Path>) -> Vec<usize> {
        let Some(abs) = abs.filter(|a| a.is_absolute()) else { return found };
        if self.unit_match.parent_files.is_empty() {
            return found;
        }
        let canonical = canon.map(Path::to_path_buf).unwrap_or_else(|| canonicalize_cached(abs));
        let mut others = self.parent_spelling_readers(abs);
        if canonical != abs {
            others.extend(self.parent_spelling_readers(&canonical));
        }
        if others.is_empty() {
            return found;
        }
        // A reader that only hashes the file (empty file table) is kept by `or_includers` as the owner over the includers.
        if !found.iter().any(|&i| self.target_file_id_for_reader(i, file_path).is_some()) {
            return found;
        }
        for i in others {
            if !found.contains(&i) {
                found.push(i);
            }
        }
        found
    }

    /// The readers whose file table holds `name` as spelled, from the table of spellings; only readers with a `\` in a stored
    /// spelling (a separator on Windows) are asked, and every reader when the tables are stale or `name` is not plain.
    pub(super) fn readers_storing(&self, name: &str) -> Vec<usize> {
        let table = self.unit_match.is_valid_for_readers(&self.readers).then(|| self.unit_match.readers_for_clean_file(name)).flatten();
        let Some(table) = table else { return (0..self.readers.len()).filter(|&i| self.reader_find_file_id(i, name).is_some()).collect() };
        let mut out: Vec<usize> = table.iter().map(|&(r, _)| r).collect();
        out.extend((0..self.readers.len()).filter(|&i| self.unit_match.reader_has_backslashes(i) && self.reader_find_file_id(i, name).is_some()));
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The file id of the absolute `p` in the file table of the reader at `reader_idx`, and the spelling that found it:
    /// `p` as stored, else one of its stored forms, compared without the file system. A stored spelling with `..` (a
    /// `#[path]` from outside the package) is taken only when it reaches `p` on the file system: through a symlinked
    /// directory `..` leads elsewhere than its lexical reading. A `p` on disk needs the spelling to resolve to it, and a
    /// spelling that does not resolve at all (a directory on the way gone) is no proof; only a `p` not on disk (a buffer
    /// never saved) is compared by its lexical reading (reviews of PR #22). Resolutions are remembered, so the check
    /// costs no file system call after the first.
    pub(crate) fn lexical_file_id<'p>(&self, reader_idx: usize, p: &'p Path, p_clean: bool) -> Option<(u32, Cow<'p, str>)> {
        let (reader, file) = (self.readers.get(reader_idx)?, p.to_str()?);
        let mut forms =
            std::iter::once((Cow::Borrowed(file), None)).chain(self.stored_forms_of_absolute(reader_idx, p, p_clean).into_iter().flatten().map(|(s, base)| (s, Some(base))));
        let (fid, spelling, base) = forms.find_map(|(s, base)| self.reader_find_file_id(reader_idx, &s).map(|fid| (fid, s, base)))?;
        let stored = Path::new(reader.get_file(fid));
        if stored.components().any(|c| c == Component::ParentDir) {
            let stored_abs = base.filter(|_| stored.is_relative()).map_or_else(|| stored.to_path_buf(), |b| b.join(stored));
            let stored_abs = if stored_abs.is_relative() { self.workspace_root.as_ref()?.join(stored_abs) } else { stored_abs };
            // Not on disk is a missing path; any other failure to resolve `p` (a directory it may not read) proves
            // nothing (review of PR #22, round 7).
            let missing = || std::fs::symlink_metadata(p).is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory));
            let same = match resolve_cached(p) {
                Some(on_disk) => resolve_cached(&stored_abs).is_some_and(|s| s == on_disk),
                None => missing() && normalize_path(&stored_abs) == normalize_path(p),
            };
            if !same {
                return None;
            }
        }
        Some((fid, spelling))
    }
}

/// `p` from `root`, both absolute: the `..` to leave the part of `root` that `p` is not under, then the rest of `p`. Only plain
/// names are followed; a `.` or `..` in either path gives none.
fn relative_with_parents(p: &Path, root: &Path) -> Option<String> {
    // On Windows canonicalize adds a verbatim drive prefix. The compiler and editor
    // can spell the same drive without it. Compare like prefixes before counting parents.
    let (p, root) = (crate::without_verbatim_prefix(p), crate::without_verbatim_prefix(root));
    let (p_parts, root_parts): (Vec<_>, Vec<_>) = (p.components().collect(), root.components().collect());
    let common = p_parts.iter().zip(&root_parts).take_while(|(a, b)| a == b).count();
    let plain = |parts: &[Component]| parts.iter().all(|c| matches!(c, Component::Normal(_)));
    if common == 0 || !plain(&p_parts[common..]) || !plain(&root_parts[common..]) {
        return None;
    }
    let mut out = PathBuf::new();
    root_parts[common..].iter().for_each(|_| out.push(".."));
    p_parts[common..].iter().for_each(|c| out.push(c));
    out.to_str().map(str::to_string)
}
