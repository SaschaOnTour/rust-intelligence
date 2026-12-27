/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The maps of the units in a [setting](super::settings). While the engine is in one no text changes, so a map that was made there for one question is the
//! one for the next, unless that is about files that no line leads to.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ridx_format::{canonicalize_cached, WorkspaceIndex};
use ridx_syntax::name_res::{CrateId, FileId};

use super::left_out::WithPaths;
use super::new_files::Open;
use super::parsed::CachedParsed;
use super::query_cfg::leaves_itself_out;
use super::query_state::LiveEngine;
use super::unit_maps::{CachedDirtyCrate, Strays};
use super::v5_db::RidxV5ItemDb;

impl LiveEngine {
    /// Gets the unit `unit` ready for questions about the file `fid`, at the path `canon`, in the setting that the engine is in. Returns the number of its map,
    /// 0 when it has the items there that it has in the index.
    pub(super) fn activate_in_setting(&mut self, ws: &WorkspaceIndex, unit: usize, (fid, canon): (FileId, &Path), open: Open<'_>, at: Option<u32>) -> Option<u64> {
        let changed = self.other_items_in_setting(ws, unit, open);
        let asked = self.asked_in_setting(ws, unit, canon, open);
        let others = self.dirty_crates.iter().filter(|(other, krate)| **other != unit && krate.left_out.is_some());
        others.map(|(other, _)| *other).collect::<Vec<_>>().into_iter().for_each(|other| self.leave_map(other));
        if changed.is_empty() && asked.is_empty() {
            self.leave_map(unit);
            self.as_compiled(|engine| engine.bind_clean_file_if_indexed(ws, unit, fid, canon, at));
            return Some(0);
        }
        if !self.has_map_for(unit, &asked) {
            let mut texts = changed.to_vec();
            for text in &asked {
                if let Err(at) = texts.binary_search_by_key(&text.file, |known| known.file) {
                    texts.insert(at, Arc::clone(text));
                }
            }
            let new = texts.iter().map(|text| text.file).filter(|file| self.new_files.contains(file)).collect();
            let strays = Strays { all: new, asked: asked.iter().map(|text| text.file).collect() };
            self.make_map(ws, (unit, fid), texts.clone(), strays.clone(), open)?;
            while self.read_asked(ws) {
                // What the setting leads to and the crate itself does not. The modules of these crates were found without names.
                self.make_map(ws, (unit, fid), texts.clone(), strays.clone(), open)?;
            }
            self.note_asked(ws, unit, &changed, &asked);
        }
        let left_out = self.asked_left_out();
        let krate = self.dirty_crates.get_mut(&unit)?;
        krate.left_out = left_out;
        self.state.names_itself = krate.names_itself.then_some(unit);
        Some(krate.number)
    }

    /// The files of `unit` that have other items in the setting than in the index.
    fn other_items_in_setting(&mut self, ws: &WorkspaceIndex, unit: usize, open: Open<'_>) -> Arc<[Arc<CachedParsed>]> {
        if let Some(known) = self.together.other_items.get(&unit) {
            return Arc::clone(known);
        }
        self.find_changed_files(ws, unit);
        let changed = match self.together.changed.clone() {
            Some(known) => known,
            None => self.changed_in_setting(ws, open),
        };
        self.together.changed = Some(Arc::clone(&changed));
        let root = canonicalize_cached(self.state.metas[unit].source_root.as_deref().unwrap_or(&self.src.ws_root));
        let has_it = |file: &Path| self.state.units_of(&self.src, file).is_none_or(|units| units.iter().any(|&(of, _)| of == unit));
        let mut found: Vec<Arc<CachedParsed>> = changed.iter().filter(|(file, _)| file.starts_with(&root) && has_it(file)).map(|(_, text)| Arc::clone(text)).collect();
        if self.src.files.iter().any(|file| file.newer.is_some()) {
            let handed = open.0.keys().map(|file| canonicalize_cached(file));
            let known = handed.chain(open.1.into_iter().flat_map(|open| open.open_file_paths()).map(|file| canonicalize_cached(Path::new(&file)))).collect();
            found.extend(self.files_changed_on_disk(unit, &root, &known));
        }
        found.extend(self.open_new_files(ws, unit, open));
        found.sort_by_key(|text| text.file);
        found.dedup_by_key(|text| text.file);
        let found: Arc<[Arc<CachedParsed>]> = found.into();
        self.together.other_items.insert(unit, Arc::clone(&found));
        found
    }

    /// The same of all units, without the files that the index does not have: each with its path without links.
    fn changed_in_setting(&mut self, ws: &WorkspaceIndex, open: Open<'_>) -> WithPaths {
        let edited = open.1.into_iter().flat_map(|open| open.open_file_paths().into_iter().filter_map(|file| Some((PathBuf::from(&file), open.get(&file)?))));
        let edited = edited.filter(|(file, document)| document.is_dirty() && !open.0.contains_key(file)).map(|(file, document)| (file, document.text.clone().into()));
        let mut texts: Vec<(PathBuf, Arc<String>)> = open.0.iter().map(|(file, text)| (canonicalize_cached(file), Arc::clone(text))).chain(edited).collect();
        texts.sort_unstable_by(|(one, _), (other, _)| one.cmp(other));
        texts.dedup_by(|(one, _), (other, _)| one == other);
        let mut changed = Vec::new();
        for (file, text) in texts {
            let file = canonicalize_cached(&file);
            let Some(fid) = self.ensure_file_id(ws, &file, &file, open.0, open.1, None) else { continue };
            if self.place_of_new_file(ws, &file, open).is_some() {
                self.mark_new(fid);
            }
            if self.src.files[fid.0 as usize].text != text && !self.new_files.contains(&fid) {
                changed.extend(Some(self.changed_text(fid, &text)).filter(|text| !text.has_indexed_items).map(|text| (file, text)));
            }
        }
        changed.into()
    }

    /// The files that the question is about and that the unit is to have although no text of the index says so.
    fn asked_in_setting(&mut self, ws: &WorkspaceIndex, unit: usize, canon: &Path, open: Open<'_>) -> Vec<Arc<CachedParsed>> {
        let has_unread_tests = |text: &CachedParsed| self.state.metas[unit].lacks_tests && text.src.contains("test");
        let is_new = |text: &CachedParsed| self.new_files.contains(&text.file) && !text.has_indexed_items;
        let asked = self.parsed.as_ref().filter(|text| is_new(text) || has_unread_tests(text)).cloned();
        let mut texts: Vec<Arc<CachedParsed>> = Vec::new();
        for text in self.asked_texts(ws, unit, (asked, canon), open) {
            if !texts.iter().any(|known| known.file == text.file) {
                texts.push(text);
            }
        }
        texts
    }

    /// Notes for which questions the map is that was made for one about `asked`. `changed`: the files that it has in any case.
    fn note_asked(&mut self, ws: &WorkspaceIndex, unit: usize, changed: &[Arc<CachedParsed>], asked: &[Arc<CachedParsed>]) {
        let Some(krate) = self.dirty_crates.get(&unit) else { return };
        let (strays, is_library) = (krate.new_mod_tree.as_ref().map_or(&[][..], |tree| &tree.strays), self.state.metas[unit].is_sysroot);
        let db = RidxV5ItemDb::view(ws, &self.src, &self.state);
        let leaves_itself_out = |text: &CachedParsed| text.src.contains("#!") && text.src.contains("cfg") && leaves_itself_out(text.tree(), &db, CrateId(unit as u32));
        let is_added = |text: &CachedParsed| !changed.iter().any(|known| known.file == text.file) && (strays.contains(&text.file) || !self.new_files.contains(&text.file));
        let by_asking = asked.iter().filter(|text| is_library || is_added(text) || leaves_itself_out(text)).map(|text| text.file).collect();
        let made_for = asked.iter().map(|text| text.file).collect();
        if let Some(krate) = self.dirty_crates.get_mut(&unit) {
            (krate.made_for, krate.by_asking) = (made_for, by_asking);
        }
    }

    /// Whether the map `krate` of `unit` is the one for a question about `asked`: it has these files, and none that is there for another question.
    fn is_map_for(&self, unit: usize, krate: &CachedDirtyCrate, asked: &[Arc<CachedParsed>]) -> bool {
        let tree = krate.new_mod_tree.as_deref().or_else(|| Some(&self.snapshots.get(&unit)?.mod_tree));
        let is_module = |file: FileId| krate.def_map.dirty_files.contains(&file) && tree.is_some_and(|tree| tree.modules_for_file(file).next().is_some());
        let has_all = asked.iter().all(|text| krate.made_for.contains(&text.file) || !self.state.metas[unit].is_sysroot && is_module(text.file));
        has_all && krate.by_asking.iter().all(|file| asked.iter().any(|text| text.file == *file))
    }

    /// Takes the map of `unit` that is the one for a question about `asked`, if there is one.
    fn has_map_for(&mut self, unit: usize, asked: &[Arc<CachedParsed>]) -> bool {
        if self.dirty_crates.get(&unit).is_some_and(|krate| self.is_map_for(unit, krate, asked)) {
            return true;
        }
        let known = self.together.maps.get(&unit).and_then(|maps| maps.iter().position(|map| self.is_map_for(unit, &map.krate, asked)));
        let known = known.and_then(|at| Some(self.together.maps.get_mut(&unit)?.swap_remove(at)));
        self.leave_map(unit);
        let is_known = known.is_some();
        self.take(unit, known);
        is_known
    }

    /// Puts the map of `unit` to the others that were made in the setting.
    fn leave_map(&mut self, unit: usize) {
        if let Some(map) = self.lift_map(unit) {
            self.together.maps.entry(unit).or_default().push(map);
        }
    }

    pub(super) fn leave_maps(&mut self) {
        self.dirty_crates.keys().copied().collect::<Vec<_>>().into_iter().for_each(|unit| self.leave_map(unit));
        self.together.texts.clear();
        self.together.parents.clear();
        self.together.folders.clear();
    }

    /// About how many bytes the maps of the setting take.
    pub(super) fn size_of_maps(&self) -> usize {
        let maps = self.together.maps.iter().filter_map(|(unit, maps)| Some((&self.snapshots.get(unit)?.clean_def_map, maps)));
        maps.flat_map(|(clean, maps)| maps.iter().map(|map| map.krate.def_map.size_beside(clean))).sum()
    }
}
