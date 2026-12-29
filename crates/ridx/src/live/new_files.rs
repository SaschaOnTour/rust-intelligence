/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files that the index does not have yet: modules that are being written. The `mod` line of one is in a text that is newer than the
//! index, or it is not written so far. To the index such a file is empty, and all of its text is new. So it is with a file that is left out,
//! for the questions about itself (see [`super::left_out`]).

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ridx_format::{canonicalize_cached, WorkspaceIndex};
use ridx_syntax::name_res::{CrateId, FileId, ModuleTree};

use super::libraries::library_with;
use super::mod_lines::{is_in_a_call, lines_of};
use super::parent_files::Parent;
use super::parsed::CachedParsed;
use super::query::LiveDb;
use super::query_cfg::is_enabled_in;
use super::query_loc::lookup_live_text;
use super::query_state::LiveEngine;
use super::query_unit::{find_best_unit, score_unit};
use super::v5_db::RidxV5ItemDb;
use crate::overlay::OverlayManager;

/// How many new modules in each other are followed.
pub(super) const MAX_DEPTH: usize = 16;
/// How many modules that are written in one text can be around the `mod` line of a file.
const MAX_INLINE: usize = 4;
/// The folders where each file can be the root of a crate.
const ROOTS: [&str; 4] = ["bin", "examples", "tests", "benches"];

/// What is open: the texts that were handed over, and those of the editor.
pub(super) type Open<'a> = (&'a HashMap<PathBuf, Arc<String>>, Option<&'a OverlayManager>);

/// The folder of the module that `file` is, and its name: `src` and `made` for `src/made.rs` and for `src/made/mod.rs`.
pub(super) fn place_of(file: &Path) -> Option<(&Path, &str)> {
    let place = if file.file_name()? == "mod.rs" { file.parent()? } else { file };
    Some((place.parent()?, place.file_stem()?.to_str()?))
}

/// The other file that the `mod` line of `file` can lead to: `src/made/mod.rs` for `src/made.rs`, and the other way round.
pub(crate) fn other_place_of(file: &Path) -> Option<PathBuf> {
    let (folder, name) = place_of(file)?;
    Some(if file.ends_with("mod.rs") { folder.join(format!("{name}.rs")) } else { folder.join(name).join("mod.rs") })
}

/// The `mod` line of a module: the text that has it, and the byte of the name there. Each `#[cfg]` can have one.
type Line = (Arc<CachedParsed>, Vec<u32>);

/// What declares a module: the file with the line, and the unit of it when the index has that file.
struct Declared {
    file: PathBuf,
    unit: Option<usize>,
    line: Line,
}

/// Where a file belongs that the index does not have.
#[derive(Clone)]
pub(super) struct NewFile {
    /// The unit that will compile it.
    pub unit: usize,
    /// The lines that lead to it from a file that the index has, and none while it has no line.
    pub(super) lines: Vec<Line>,
    /// Whether all of its lines are left out, as in code for another platform, or it leaves itself out. The other files of the crate do not
    /// have it then.
    pub is_left_out: bool,
}

/// The folder that makes `file` the root of a crate: `tests` for `tests/api.rs`, `examples` for `examples/demo/main.rs`.
pub(super) fn folder_of_target(file: &Path) -> Option<&Path> {
    let is_known = |folder: &&Path| folder.file_name().is_some_and(|name| ROOTS.iter().any(|known| name == *known));
    let folder = file.parent()?;
    Some(folder).filter(is_known).or_else(|| folder.parent().filter(|_| file.ends_with("main.rs")).filter(is_known))
}

fn program_path(relative: &Path) -> bool {
    let target = |dir: &Path| ["tests", "examples", "benches", "src/bin"].iter().any(|name| dir == Path::new(name));
    relative == Path::new("src/main.rs") || relative.parent().is_some_and(|parent| target(parent) || relative.ends_with("main.rs") && parent.parent().is_some_and(target))
}

impl LiveEngine {
    /// Whether a unit of the index has `file`, a path without links. Of one that declares nothing it has the hash alone.
    pub(super) fn is_in_index(&self, ws: &WorkspaceIndex, file: &Path) -> bool {
        let has_hash = || ws.compiled_hash(&file.to_string_lossy()).is_some();
        self.state.units_of(&self.src, file).is_some() || *self.with_hash.borrow_mut().entry(file.to_path_buf()).or_insert_with(has_hash)
    }

    /// The text of `file` as it is now, open or on disk.
    pub(super) fn text_now(&self, file: &Path, (manual, overlays): Open<'_>) -> Option<Arc<String>> {
        if let Some(text) = manual.get(file) {
            return Some(Arc::clone(text));
        }
        let on_disk = || if self.together.is_setting { self.settings.shared.text_on_disk(file) } else { fs::read_to_string(file).ok().map(Arc::new) };
        lookup_live_text(file, file, manual, overlays).map(Arc::new).or_else(on_disk)
    }

    /// Where `file` belongs, a path without links that the index does not have: by its `mod` line in the texts as they are now, or by
    /// its folder while it has none that is compiled.
    pub(super) fn place_of_new_file(&mut self, ws: &WorkspaceIndex, file: &Path, open: Open<'_>) -> Option<NewFile> {
        if let Some(known) = self.together.places.get(file) {
            return known.clone();
        }
        let place = self.find_place(ws, file, open);
        if self.together.is_setting {
            self.together.places.insert(file.to_path_buf(), place.clone());
        }
        place
    }

    fn find_place(&mut self, ws: &WorkspaceIndex, file: &Path, open: Open<'_>) -> Option<NewFile> {
        if let Some(unit) = library_with(ws, &mut self.state, file) {
            return Some(NewFile { unit, lines: Vec::new(), is_left_out: true });
        }
        let is_source = file.extension().is_some_and(|extension| extension == "rs") && file.starts_with(&self.src.canon_root);
        if !is_source || !self.state.units_complete {
            return None;
        }
        if self.is_in_index(ws, file) {
            // Without the line that left it out all of its text is new.
            let unit = self.unit_without_items(ws, file)?;
            let is_left_out = self.leaves_itself_out(ws, file, open, unit);
            let has_left_itself_out = is_left_out || self.as_compiled(|engine| engine.leaves_itself_out(ws, file, (&HashMap::new(), None), unit));
            if !is_left_out || self.state.units_of(&self.src, file).is_some() {
                return has_left_itself_out.then_some(NewFile { unit, lines: Vec::new(), is_left_out });
            }
        }
        // One that was deleted, with nobody telling.
        let is_there = if self.together.is_setting { self.text_now(file, open).is_some() } else { file.is_file() || lookup_live_text(file, file, open.0, open.1).is_some() };
        if !is_there {
            return None;
        }
        let (mut module, mut lines) = (file.to_path_buf(), Vec::new());
        let unit = loop {
            let Some(declared) = self.declared(ws, &module, open) else { break None };
            let Some(declared) = declared.filter(|_| lines.len() < MAX_DEPTH) else { break Some(self.unit_by_folder(ws, file)?) };
            lines.push(declared.line);
            match declared.unit {
                Some(unit) => break Some(unit),
                None => module = declared.file,
            }
        };
        match unit.and_then(|unit| self.unit_with(ws, unit, &lines)) {
            Some(unit) => Some(NewFile { unit, lines, is_left_out: self.leaves_itself_out(ws, file, open, unit) }),
            None => Some(NewFile { unit: self.unit_by_folder(ws, file)?, lines: Vec::new(), is_left_out: true }),
        }
    }

    /// The `mod` line that leads to the file `module`: none when no text has one, and `None` when all that have one leave it out.
    fn declared(&mut self, ws: &WorkspaceIndex, module: &Path, open: Open<'_>) -> Option<Option<Declared>> {
        let (mut folder, name) = place_of(module)?;
        let (mut path, mut is_left_out) = (vec![name], false);
        loop {
            for (parent, text) in self.known_parents_in(folder, open).iter().filter(|(parent, _)| parent != module) {
                if !text.contains(name) {
                    continue;
                }
                let Parent { is_indexed, indexed, now } = self.parent(ws, parent, text, open)?;
                if !now.has_module(name) {
                    continue;
                }
                let Some(at) = lines_of(&now, &path) else {
                    is_left_out |= is_indexed && path.len() == 1 && is_in_a_call(&now, name);
                    continue;
                };
                let listed = self.src.as_listed(parent).into_owned();
                let unit = if is_indexed { Some(self.unit_of_indexed(ws, &listed, parent)?) } else { None };
                // The line was there and compiled, but the index does not have the file: something else has left it out.
                let before = unit.and_then(|unit| Some((unit, lines_of(&indexed, &path)?)));
                if before.is_some_and(|(unit, at)| self.as_compiled(|engine| engine.unit_with(ws, unit, &[(Arc::clone(&indexed), at)])).is_some()) {
                    return None;
                }
                let line = [(now, at)];
                if unit.is_some_and(|unit| self.unit_with(ws, unit, &line).is_none()) {
                    is_left_out = true;
                    continue;
                }
                let [line] = line;
                return Some(Some(Declared { file: parent.clone(), unit, line }));
            }
            // The folder can be of a module that is written in the text around it.
            let around = folder.parent().filter(|around| path.len() <= MAX_INLINE && !folder.join("Cargo.toml").is_file() && !around.join("Cargo.toml").is_file());
            let Some((around, inline)) = around.zip(folder.file_name().and_then(|name| name.to_str())) else { break };
            path.insert(0, inline);
            folder = around;
        }
        (!is_left_out).then_some(None)
    }

    /// The best unit of `file`, one that the index has, which its paths are written as `listed`.
    fn unit_of_indexed(&mut self, ws: &WorkspaceIndex, listed: &Path, file: &Path) -> Option<usize> {
        find_best_unit(ws, &mut self.state, listed, file, false).or_else(|| {
            let units = ws.units_with_source(&file.to_string_lossy());
            units.into_iter().filter_map(|unit| Some((score_unit(ws, &mut self.state, unit)?, unit))).min().map(|(_, unit)| unit)
        })
    }

    /// The first unit that compiles all of `lines`, of the crate that `best` is a unit of: `#[cfg(test)] mod name;` is one of its tests.
    fn unit_with(&mut self, ws: &WorkspaceIndex, best: usize, lines: &[Line]) -> Option<usize> {
        let units = std::iter::once(best).chain((0..self.state.metas.len()).filter(|&unit| unit != best)).collect::<Vec<_>>();
        units.into_iter().find(|&unit| self.is_same_crate(ws, best, unit) && self.compiles(ws, unit, lines))
    }

    fn compiles(&self, ws: &WorkspaceIndex, unit: usize, lines: &[Line]) -> bool {
        let (db, krate) = (RidxV5ItemDb::view(ws, &self.src, &self.state), CrateId(unit as u32));
        lines.iter().all(|(text, places)| !text.src.contains("cfg") || places.iter().any(|&at| is_enabled_in(text.tree(), at, &db, krate)))
    }

    /// The unit whose root is in the closest folder around `file`, the library first. For the root of a crate of its own, as a new test is,
    /// one that can name what it can: another of its kind, or the tests of the library.
    pub(super) fn unit_by_folder(&mut self, ws: &WorkspaceIndex, file: &Path) -> Option<usize> {
        let (mut best, targets) = (None, folder_of_target(file));
        for unit in 0..self.state.metas.len() {
            let package = self.state.metas[unit].source_root.as_deref().map(canonicalize_cached).filter(|package| file.starts_with(package));
            let Some((package, score)) = package.and_then(|package| Some((package, score_unit(ws, &mut self.state, unit)?))) else { continue };
            let meta = &self.state.metas[unit];
            let Some((root, folder)) = meta.root_rs_abs.as_deref().and_then(|root| Some((root, canonicalize_cached(root.parent()?)))) else { continue };
            let key = match targets {
                Some(targets) if folder == targets => (Reverse(package.as_os_str().len()), 0, score),
                Some(_) => (Reverse(package.as_os_str().len()), if !root.ends_with("lib.rs") { 3 } else { 2 - u8::from(meta.is_test_harness) }, score),
                // The root of a crate beside its `Cargo.toml` has the other targets in its folder too.
                None if !file.starts_with(&folder) || folder.join("Cargo.toml").is_file() => continue,
                None => (Reverse(folder.as_os_str().len()), 0, score),
            };
            if best.as_ref().is_none_or(|(known, _)| key < *known) {
                best = Some((key, unit));
            }
        }
        best.map(|(_, unit)| unit)
    }

    /// Whether both units compile the same crate, as a library and its tests are.
    pub(super) fn is_same_crate(&mut self, ws: &WorkspaceIndex, one: usize, other: usize) -> bool {
        if one == other || self.state.metas[one].source_root != self.state.metas[other].source_root {
            return one == other;
        }
        self.state.ensure_meta(ws, one);
        self.state.ensure_meta(ws, other);
        let root = |unit: usize| self.state.metas[unit].root_rs_abs.as_deref();
        root(one).is_some() && root(one) == root(other)
    }

    /// A package's tests/ holds targets. Its src/tests/ holds ordinary modules.
    pub(super) fn program_roots(&self, r_idx: usize, files: &[FileId]) -> Vec<FileId> {
        if files.is_empty() {
            return Vec::new();
        }
        let meta = &self.state.metas[r_idx];
        let Some(package) = meta.source_root.as_deref().map(canonicalize_cached) else {
            return Vec::new();
        };
        files
            .iter()
            .copied()
            .filter(|&file| {
                // A new file can be open under a link to the package, before even its folder exists.
                let path = ridx_format::canonicalize_best_effort(&self.src.path_of(file));
                meta.root_rs_abs.as_ref() != Some(&path) && path.strip_prefix(&package).is_ok_and(program_path)
            })
            .collect()
    }

    /// Takes `file` for one that the index does not have.
    pub(super) fn mark_new(&mut self, file: FileId) {
        if self.new_files.insert(file) {
            self.indexed.remove(&file);
            self.changed.remove(&file);
            self.settings.forget_file(file);
            self.forget_fns(|key| key.file == file);
        }
    }

    /// Forgets the new file `file`, which is no more.
    pub(super) fn forget_new_file(&mut self, file: FileId) {
        self.src.by_abs.retain(|_, known| *known != file);
        self.src.by_rel.retain(|_, known| *known != file);
        self.new_files.remove(&file);
        self.settings.forget_file(file);
        self.changed.remove(&file);
        self.forget_fns(|key| key.file == file);
    }

    /// The open files that the index does not have and that are modules of unit `r_idx`, or will be, when they declare something.
    pub(super) fn open_new_files(&mut self, ws: &WorkspaceIndex, r_idx: usize, open: Open<'_>) -> Vec<Arc<CachedParsed>> {
        let (manual, overlays) = open;
        let paths = manual.keys().cloned().chain(overlays.map_or_else(Vec::new, OverlayManager::open_file_paths).into_iter().map(PathBuf::from));
        let mut texts = Vec::new();
        for path in paths.collect::<Vec<_>>() {
            let canon = canonicalize_cached(&path);
            let Some(place) = self.place_of_new_file(ws, &canon, open) else { continue };
            let Some((file, text)) = self.ensure_file_id(ws, &canon, &canon, manual, overlays, None).zip(lookup_live_text(&path, &canon, manual, overlays)) else { continue };
            self.mark_new(file);
            // Where a line leads to a file that leaves itself out, its text tells that there is no module.
            if place.is_left_out && place.lines.is_empty() {
                continue;
            }
            if place.unit != r_idx && !(self.is_same_crate(ws, place.unit, r_idx) && self.compiles(ws, r_idx, &place.lines)) {
                continue;
            }
            texts.extend(Some(self.changed(file, &text)).filter(|text| !text.has_indexed_items));
        }
        texts
    }

    /// Adds to `changed` the new files that modules of unit `r_idx` were found in when its map was made.
    pub(super) fn add_reached(&mut self, r_idx: usize, changed: &mut Vec<Arc<CachedParsed>>, open: Open<'_>) {
        for file in self.dirty_crates.get(&r_idx).map_or_else(Vec::new, |krate| krate.reached.clone()) {
            if let Err(at) = changed.binary_search_by_key(&file, |known| known.file) {
                changed.splice(at..at, self.new_text(file, open));
            }
        }
    }

    /// The new files that modules of `tree` are in and that `known` does not have.
    pub(super) fn find_reached(&mut self, ws: &WorkspaceIndex, tree: &ModuleTree, known: &[Arc<CachedParsed>], open: Open<'_>) -> Vec<Arc<CachedParsed>> {
        let mut files: Vec<FileId> = tree.modules.iter().map(|module| module.file).filter(|file| file.is_some()).collect();
        files.sort_unstable();
        files.dedup();
        files.retain(|&file| !known.iter().any(|text| text.file == file));
        // One that the index has in another unit can have another text in a setting.
        let changed = self.together.changed.iter().flat_map(|changed| changed.iter()).filter(|(_, text)| files.binary_search(&text.file).is_ok());
        let mut found: Vec<Arc<CachedParsed>> = changed.map(|(_, text)| Arc::clone(text)).collect();
        // The file can be indexed in a sibling test but new to this unit.
        for &file in &files {
            let path = canonicalize_cached(&self.src.path_of(file));
            let Some(units) = self.state.units_of(&self.src, &path) else { continue };
            if units.iter().any(|&(u, _)| u == tree.krate.0 as usize) || found.iter().any(|known| known.file == file) {
                continue;
            }
            if let Some(text) = self.text_now(&path, open) {
                let mut parsed = CachedParsed::indexed(file, Arc::clone(&text), super::meta::LineIndex::new(&text), None);
                parsed.has_indexed_items = false;
                found.push(Arc::new(parsed));
            }
        }
        files.retain(|&file| !self.is_in_index(ws, &canonicalize_cached(&self.src.path_of(file))));
        found.extend(files.into_iter().filter_map(|file| self.new_text(file, open)));
        found
    }

    /// The text of the new file `file`, open or on disk, when it declares something.
    pub(super) fn new_text(&mut self, file: FileId, (manual, overlays): Open<'_>) -> Option<Arc<CachedParsed>> {
        let path = self.src.path_of(file);
        let text = match lookup_live_text(&path, &canonicalize_cached(&path), manual, overlays) {
            Some(text) => text,
            None if !path.is_file() => return None,
            None => {
                self.src.refresh(file);
                self.src.files[file.0 as usize].on_disk().0.to_string()
            }
        };
        self.mark_new(file);
        Some(self.changed(file, &text)).filter(|text| !text.has_indexed_items)
    }
}

impl LiveDb {
    /// Whether `file`, which the index does not have, is by its folder the root of a crate, a test or an example say, and no module of another
    /// one: `mod common;` in `tests/api.rs`. No other file can name its items then.
    pub fn is_root_of_target(&mut self, ws: &WorkspaceIndex, file: &str, overlays: Option<&OverlayManager>) -> bool {
        self.sync_engine(ws);
        let canon = canonicalize_cached(Path::new(file));
        let place = self.engine.as_mut().and_then(|engine| engine.place_of_new_file(ws, &canon, (&self.manual_overlays, overlays)));
        folder_of_target(&canon).is_some() && place.is_none_or(|place| place.lines.is_empty())
    }

    /// Whether the index does not have `file` yet: a source file that is a module of one of its crates now, or will be with a `mod` line.
    pub fn is_new_file(&mut self, ws: &WorkspaceIndex, file: &str, overlays: Option<&OverlayManager>) -> bool {
        self.sync_engine(ws);
        let canon = canonicalize_cached(Path::new(file));
        self.engine.as_mut().and_then(|engine| engine.place_of_new_file(ws, &canon, (&self.manual_overlays, overlays))).is_some_and(|place| !place.is_left_out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_has_its_place() {
        for (file, place) in [("src/made.rs", ("src", "made")), ("src/made/mod.rs", ("src", "made")), ("src/a/b.rs", ("src/a", "b"))] {
            assert_eq!(place_of(Path::new(file)), Some((Path::new(place.0), place.1)), "{file}");
        }
        for (one, other) in [("src/made.rs", "src/made/mod.rs"), ("src/my_mod.rs", "src/my_mod/mod.rs")] {
            assert_eq!([one, other].map(|file| other_place_of(Path::new(file))), [other, one].map(|file| Some(PathBuf::from(file))));
        }
        for (file, folder) in [("tests/api.rs", Some("tests")), ("examples/demo/main.rs", Some("examples")), ("tests/common/mod.rs", None), ("src/bin/tool.rs", Some("src/bin"))] {
            assert_eq!(folder_of_target(Path::new(file)), folder.map(Path::new), "{file}");
        }
    }
}
