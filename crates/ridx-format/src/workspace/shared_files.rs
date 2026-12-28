/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that several crates of the workspace compile, as `tests/common/mod.rs` of several test programs, and those that one crate has under several
//! names, by a link.

use super::WorkspaceIndex;
use crate::format::{join_resolving_overlap, DefKind};
use crate::paths::{canonicalize_best_effort, canonicalize_cached, normalize_path};
use crate::reader::ResolvedDefinition;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A file in a shard: the reader, and the number that the file has there.
type InShard = (usize, u32);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SharedFiles {
    /// Where they are, by the path without links.
    files: HashMap<PathBuf, Vec<InShard>>,
    /// That path, by the ones that the shards have.
    paths: HashMap<PathBuf, PathBuf>,
    /// The names that they have in the shards.
    names: HashSet<String>,
    /// One number for all shards of a crate: a library is compiled with its unit tests too, and once more for other features.
    crates: Vec<usize>,
    /// Whether the crate of each shard is one of the workspace.
    are_own: Vec<bool>,
    /// Whether a link leads to one.
    are_linked: bool,
    /// Where they are in crates that do not build, by the path without links: the shard of such a crate has an older text of the file than those of others. These are
    /// not among `files`.
    outdated: HashMap<PathBuf, Vec<InShard>>,
    all_outdated: HashSet<InShard>,
    /// The names of the items that one crate has in such a file where another one has something else. Found when a rename asks for them.
    pub(super) apart: OnceLock<HashSet<String>>,
}

impl SharedFiles {
    /// Whether a crate that does not build has an older text of one than others.
    pub(super) fn has_older_texts(&self) -> bool {
        !self.outdated.is_empty()
    }
}

/// The folders that were looked at: each without links, and the files in it that are no links.
type Folders = HashMap<PathBuf, (PathBuf, HashSet<OsString>)>;

/// `path` without links.
fn without_links(path: &Path, folders: &mut Folders) -> PathBuf {
    let Some((folder, name)) = path.parent().zip(path.file_name()) else { return canonicalize_best_effort(path) };
    if !folders.contains_key(folder) {
        let inside = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let files = inside.filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_symlink())).map(|entry| entry.file_name()).collect();
        folders.insert(folder.to_path_buf(), (canonicalize_best_effort(folder), files));
    }
    let (real, files) = &folders[folder];
    if files.contains(name) {
        real.join(name)
    } else {
        // A link, or the name in capital letters where the system takes both.
        canonicalize_best_effort(path)
    }
}

impl WorkspaceIndex {
    /// Read from the shards when it is asked for, and kept as long as they are.
    pub(super) fn shared(&self) -> Option<&SharedFiles> {
        (self.unit_match.resolved_uks.len() == self.readers.len()).then(|| self.unit_match.shared_files.get_or_init(|| self.find_shared_files()))
    }

    /// Whether there is such a file.
    pub(crate) fn has_shared_files(&self) -> bool {
        self.shared().is_some_and(|shared| !shared.files.is_empty())
    }

    /// Whether the crates have a file by a link, so that a client can know it by another name.
    pub fn has_links(&self) -> bool {
        self.shared().is_some_and(|shared| shared.are_linked)
    }

    /// The modules, as they are declared, whose files are among those that `is_it` holds for.
    pub fn modules_of_files(&self, is_it: impl Fn(&Path) -> bool) -> Vec<ResolvedDefinition<'_>> {
        let (mut known, mut found) = (HashMap::new(), Vec::new());
        for idx in (0..self.readers.len()).filter(|&idx| self.is_own_crate(idx)) {
            let reader = &self.readers[idx];
            for file in (0..reader.files_count()).map(|fid| reader.get_file(fid)) {
                let path = known.entry((self.folder_of(idx), file)).or_insert_with(|| Some(self.path_of_file(idx, file)).filter(|path| is_it(path)));
                let modules = path.iter().flat_map(|path| self.modules_of_file_in(idx, &path.to_string_lossy()));
                let declared = modules.filter(|module| !module.is_empty()).filter_map(|module| {
                    let own = reader.from_root(&module).into_owned();
                    let declared = reader.definitions_at_path(&own).find(|(_, entry)| DefKind::from(entry.kind) == DefKind::Mod && !entry.is_reexport());
                    declared.map(|(_, entry)| self.make_resolved_definition(idx, entry))
                });
                found.extend(declared);
            }
        }
        found
    }

    /// All of them, by the path without links.
    pub(crate) fn all_shared_files(&self) -> impl Iterator<Item = (&Path, &[InShard])> {
        self.shared().into_iter().flat_map(|shared| &shared.files).map(|(file, having)| (file.as_path(), having.as_slice()))
    }

    /// Whether two paths that shards have are of one file.
    pub fn is_same_file(&self, one: &Path, other: &Path) -> bool {
        one == other || self.shared_path(one).is_some_and(|path| self.shared_path(other) == Some(path))
    }

    /// The same of two files by their names in shards, each with the folder that it starts in.
    pub(crate) fn is_one_file(&self, one: (Option<&Path>, &str), other: (Option<&Path>, &str)) -> bool {
        // Most files have one name.
        let can_have_two = |name: &str| self.shared().is_some_and(|shared| shared.names.contains(name));
        let path = |(folder, name): (Option<&Path>, &str)| folder.map_or_else(|| PathBuf::from(name), |folder| join_resolving_overlap(folder, Path::new(name)));
        one == other || can_have_two(one.1) && can_have_two(other.1) && self.is_same_file(&path(one), &path(other))
    }

    /// Whether the shard of the reader `idx` is of a crate of the workspace.
    pub(crate) fn is_own_crate(&self, idx: usize) -> bool {
        self.shared().map_or_else(|| !self.is_reader_external(idx), |shared| shared.are_own[idx])
    }

    /// The path without links of one of these. `file`: the path that a shard has.
    pub(crate) fn shared_path(&self, file: &Path) -> Option<&Path> {
        self.shared()?.paths.get(file).map(PathBuf::as_path)
    }

    /// Where the crates of the workspace have one of these. `file`: the path that a shard has.
    pub(crate) fn sharing(&self, file: &Path) -> &[InShard] {
        let shared = self.shared();
        shared.and_then(|shared| shared.files.get(shared.paths.get(file)?)).map_or(&[], Vec::as_slice)
    }

    /// The same for the path that a client has. A relative one starts in the folder of the workspace.
    pub(crate) fn sharing_asked(&self, file: &str) -> &[InShard] {
        let Some(shared) = self.shared().filter(|shared| !shared.files.is_empty()) else { return &[] };
        let file = self.anchored(Path::new(file));
        match self.sharing(&file) {
            [] => shared.files.get(&canonicalize_cached(&file)).map_or(&[], Vec::as_slice),
            known => known,
        }
    }

    /// Where crates that do not build have an older text of `file`, a path that a shard has.
    pub(crate) fn outdated(&self, file: &Path) -> &[InShard] {
        self.shared().and_then(|shared| shared.outdated.get(Some(shared).filter(|shared| !shared.outdated.is_empty())?.paths.get(file)?)).map_or(&[], Vec::as_slice)
    }

    /// The files that the shard of the reader `idx` has an older text of than others.
    pub(crate) fn outdated_in(&self, idx: usize) -> Vec<u32> {
        let outdated = self.shared().into_iter().flat_map(|shared| &shared.all_outdated);
        outdated.filter(|(other, _)| *other == idx).map(|&(_, fid)| fid).collect()
    }

    pub fn is_outdated(&self, file: InShard) -> bool {
        self.shared().is_some_and(|shared| shared.all_outdated.contains(&file))
    }

    /// The hash of the text of `file` that all but the outdated shards have, when there are such.
    pub(crate) fn hash_of_shared(&self, file: &str) -> Option<u64> {
        let shared = self.shared().filter(|shared| !shared.outdated.is_empty())?;
        let file = self.anchored(Path::new(file));
        let path = shared.paths.get(&*file).cloned().unwrap_or_else(|| canonicalize_cached(&file));
        let having = shared.files.get(&path).filter(|_| shared.outdated.contains_key(&path))?;
        having.iter().map(|&(idx, fid)| self.readers[idx].file_source_hash(fid)).find(|&hash| hash != 0)
    }

    /// `file` from the folder of the workspace, when it is relative.
    fn anchored<'p>(&self, file: &'p Path) -> Cow<'p, Path> {
        match self.workspace_root.as_deref().filter(|_| file.is_relative()) {
            Some(root) => Cow::Owned(root.join(file)),
            None => Cow::Borrowed(file),
        }
    }

    /// The readers of the crates of the package that `file` is in, and of the others that compile it.
    pub fn readers_of_file(&self, file: &str) -> Vec<usize> {
        let mut readers = self.reader_indices_for_file(file);
        let others: Vec<usize> = self.sharing_asked(file).iter().map(|&(idx, _)| idx).filter(|idx| !readers.contains(idx)).collect();
        readers.extend(others);
        readers
    }

    /// The first shard of each crate that compiles `file`, when these are several.
    pub fn crates_sharing(&self, file: &str) -> Vec<usize> {
        let mut known = HashSet::new();
        let first: Vec<usize> = self.sharing_asked(file).iter().map(|&(idx, _)| idx).filter(|&idx| known.insert(self.crate_number(idx))).collect();
        if first.len() > 1 {
            first
        } else {
            Vec::new()
        }
    }

    /// Whether the shards of the readers `one` and `other` are of one crate: a library and its unit tests.
    pub fn are_of_one_crate(&self, one: usize, other: usize) -> bool {
        one == other || self.shared().is_some_and(|shared| shared.crates[one] == shared.crates[other])
    }

    /// The number of the crate of the reader `idx`, which all its shards have.
    pub(crate) fn crate_number(&self, idx: usize) -> usize {
        self.shared().map_or(idx, |shared| shared.crates[idx])
    }

    /// Whether the crate of the reader `idx` uses another one that has its name, as `src/main.rs` can use `src/lib.rs`.
    pub(crate) fn links_namesake(&self, idx: usize) -> bool {
        let linked = self.reader_extern_units.get(idx).and_then(|units| units.get(self.readers[idx].crate_name()));
        linked.is_some_and(|unit| !self.readers_for_unit_fast(unit).iter().any(|&other| self.are_of_one_crate(idx, other)))
    }

    fn find_shared_files(&self) -> SharedFiles {
        let are_own: Vec<bool> = (0..self.readers.len()).map(|idx| !self.is_reader_external(idx)).collect();
        let own = || (0..self.readers.len()).filter(|&idx| are_own[idx]);
        let mut known = HashMap::new();
        let mut crates: Vec<usize> = (0..self.readers.len()).collect();
        for idx in own() {
            // A program can have the name of the library beside it.
            let root = self.crate_root(idx).map(|root| canonicalize_cached(&root.resolved_path()));
            let (reader, folder) = (&self.readers[idx], self.source_root_at(idx).map(canonicalize_cached));
            crates[idx] = *known.entry((reader.crate_name(), reader.crate_version(), folder, root)).or_insert(idx);
        }

        let mut named: HashMap<(Option<&Path>, &str), Vec<InShard>> = HashMap::new();
        for idx in own() {
            let reader = &self.readers[idx];
            (0..reader.files_count()).for_each(|fid| named.entry((self.folder_of(idx), reader.get_file(fid))).or_default().push((idx, fid)));
        }
        let (mut files, mut folders): (HashMap<PathBuf, Vec<InShard>>, Folders) = Default::default();
        let (mut paths, mut behind_links) = (HashMap::new(), HashSet::new());
        for ((folder, name), having) in named {
            let path = self.path_of_file(having[0].0, name);
            // Code of a dependency that a macro of it made is in many shards.
            if !super::is_external_dependency_path(&path) {
                let real = without_links(&path, &mut folders);
                // A client can open it by the path without them.
                let folders = [folder, self.workspace_root.as_deref()].into_iter().flatten();
                let below = folders.filter_map(|folder| Some(canonicalize_cached(folder).join(path.strip_prefix(folder).ok()?))).next();
                if below.is_some_and(|path| normalize_path(&path) != real) {
                    behind_links.insert(real.clone());
                }
                files.entry(real.clone()).or_default().extend(having);
                paths.insert(path, real);
            }
        }
        let name = |(idx, fid): InShard| self.readers[idx].get_file(fid);
        let is_shared = |having: &[InShard]| having.iter().any(|&other| crates[other.0] != crates[having[0].0] || name(other) != name(having[0]));
        files.retain(|real, having| is_shared(having) || behind_links.contains(real));
        files.values_mut().for_each(|having| having.sort_unstable());
        paths.retain(|_, real| files.contains_key(real));
        let names = files.values().flatten().map(|&file| name(file).to_string()).collect();
        let mut outdated = HashMap::new();
        for (real, having) in &mut files {
            let older = self.with_older_text(real, having);
            if !older.is_empty() {
                having.retain(|file| !older.contains(file));
                outdated.insert(real.clone(), older);
            }
        }
        let all_outdated = outdated.values().flatten().copied().collect();
        SharedFiles { files, paths, names, crates, are_own, are_linked: !behind_links.is_empty(), outdated, all_outdated, apart: OnceLock::new() }
    }

    /// Those of `having`, where the shards have `file`, with another text than the last one that was compiled.
    fn with_older_text(&self, file: &Path, having: &[InShard]) -> Vec<InShard> {
        let hash = |&(idx, fid): &InShard| self.readers[idx].file_source_hash(fid);
        let first = having.first().map_or(0, hash);
        if having.iter().all(|file| hash(file) == first) {
            return Vec::new();
        }
        let now = std::fs::read(file).ok().map(|text| crate::normalized_source_hash(&text)).filter(|now| having.iter().any(|file| hash(file) == *now));
        // The text can have been written again since.
        let written = |&(idx, fid): &InShard| (self.mtimes.get(idx).copied().flatten(), hash(&(idx, fid)));
        let last = now.or_else(|| having.iter().filter(|file| hash(file) != 0).max_by_key(|file| written(file)).map(hash));
        having.iter().filter(|file| hash(file) != 0 && Some(hash(file)) != last).copied().collect()
    }
}
