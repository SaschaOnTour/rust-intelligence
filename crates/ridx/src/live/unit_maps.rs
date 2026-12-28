/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The map of a unit with the items that its files have in texts that are not indexed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use ridx_format::WorkspaceIndex;
use ridx_syntax::name_res::{CrateDefMap, CrateId, CrateSnapshot, FileId, ModuleTree, OverlaySourceDb};

use super::changed_texts::{ChangedText, CrateNow};
use super::new_files::{Open, MAX_DEPTH};
use super::parsed::CachedParsed;
use super::query_state::LiveEngine;
use super::v5_db::RidxV5ItemDb;

/// The map of a unit with the items that its files have in a text that is not indexed.
pub(super) struct CachedDirtyCrate {
    /// What [`LiveEngine::maps`] was when it was made: another number for another map.
    pub(super) number: u64,
    pub(super) new_mod_tree: Option<Arc<ModuleTree>>,
    pub(super) def_map: CrateDefMap,
    /// The files on disk that the index does not have and that its modules are in.
    pub(super) reached: Vec<FileId>,
    /// The file that is a module of it alone: one that is left out, and that it was made for a question about.
    pub(super) left_out: Option<FileId>,
    /// Whether the code of the unit can name its crate as another one can.
    pub(super) names_itself: bool,
    /// The files that the question was about that it was made for, and those that it has for that alone (see [`super::setting_maps`]).
    pub(super) made_for: Vec<FileId>,
    pub(super) by_asking: Vec<FileId>,
}

/// Files that are modules of a crate also when no `mod` leads to them.
#[derive(Clone)]
pub(super) struct Strays {
    pub(super) all: Vec<FileId>,
    /// The one that is asked about, and those of the modules around it.
    pub(super) asked: Vec<FileId>,
}

impl LiveEngine {
    /// Makes the map of unit `r_idx` with the items of `changed`, and of the new files that they lead to.
    pub(super) fn make_map(&mut self, ws: &WorkspaceIndex, (r_idx, fid): (usize, FileId), mut changed: Vec<Arc<CachedParsed>>, strays: Strays, open: Open<'_>) -> Option<()> {
        if self.snapshots.get(&r_idx).is_some_and(CrateSnapshot::is_indexed_only) {
            RidxV5ItemDb::view_mut(ws, &mut self.src, &mut self.state).load_crate_sources(r_idx, &mut self.loaded_dirs, &mut self.src_loaded);
            let root_fid = self.resolve_root_fid(r_idx, fid);
            // The maps that are made of it later rest on it. So it has all crates that it leads to from the start.
            self.as_compiled(|engine| loop {
                let db = RidxV5ItemDb::view(ws, &engine.src, &engine.state);
                engine.snapshots.insert(r_idx, CrateSnapshot::build_clean(&db, &engine.src, CrateId(r_idx as u32), root_fid));
                if !engine.read_asked(ws) {
                    break;
                }
            });
        }
        self.find_new_files(ws, r_idx);
        self.add_named_in_std(r_idx, &mut changed, &strays);
        let krate = self.map_with(ws, r_idx, &mut changed, &strays, open)?;
        self.dirty_crates.insert(r_idx, krate);
        Some(())
    }

    /// The module tree has already resolved inline directories, cfg and path attributes.
    /// A file outside this package may still be in another workspace unit.
    fn load_module_sources(&mut self, ws: &WorkspaceIndex, unit: usize, tree: &ModuleTree) -> bool {
        let before = self.src.files.len();
        for diag in &tree.diagnostics {
            let ridx_syntax::name_res::mod_tree::ModDiag::UnresolvedModFile { tried_primary, tried_mod_rs, .. } = diag else {
                continue;
            };
            for file in std::iter::once(tried_primary).chain(tried_mod_rs) {
                let path = ridx_format::canonicalize_best_effort(&self.src.ws_root.join(file));
                if !path.starts_with(&self.src.canon_root) {
                    continue;
                }
                for (other, _) in ws.resolved_reader_file_ids(&path.to_string_lossy()) {
                    if other == unit || ws.is_reader_external(other) {
                        continue;
                    }
                    RidxV5ItemDb::view_mut(ws, &mut self.src, &mut self.state).load_crate_sources(other, &mut self.loaded_dirs, &mut self.src_loaded);
                    break;
                }
            }
        }
        before != self.src.files.len()
    }

    /// Discover the files before solving imports. A newly reached file may itself declare modules.
    fn map_with(&mut self, ws: &WorkspaceIndex, r_idx: usize, changed: &mut Vec<Arc<CachedParsed>>, strays: &Strays, open: Open<'_>) -> Option<CachedDirtyCrate> {
        let programs = self.program_roots(r_idx, &strays.all);
        let names_itself = !programs.is_empty();
        self.state.names_itself = names_itself.then_some(r_idx);
        let mut depth = 0;
        let (tree, files) = loop {
            self.state.changed_texts.retain(|(krate, _), _| krate.0 as usize != r_idx);
            self.state.asked.anew.clear();
            for text in changed.iter() {
                self.state.changed_texts.insert((CrateId(r_idx as u32), text.file), ChangedText::new(Arc::clone(text)));
            }
            // The base of the snapshot always uses the flags that were compiled.
            let snap = self.snapshots.get_mut(&r_idx)?;
            let there = self.state.there.take();
            snap.ensure_dirty_base(&RidxV5ItemDb::view(ws, &self.src, &self.state), &self.src);
            self.state.there = there;
            let db = RidxV5ItemDb::view(ws, &self.src, &self.state);
            let files: Vec<FileId> = changed.iter().map(|text| text.file).collect();
            let texts = self.map_sources(changed, strays, &programs);
            let tree_of = |file| changed.iter().find(|text| text.file == file).map(|text| text.tree());
            let tree = self.snapshots.get(&r_idx)?.dirty_module_tree(&db, &texts, &files, tree_of);
            let Some(tree) = tree else { break (None, files) };
            if depth == MAX_DEPTH {
                break (Some(tree), files);
            }
            let loaded = self.load_module_sources(ws, r_idx, &tree);
            let found = self.find_reached(ws, &tree, changed, open);
            if found.is_empty() && !loaded {
                break (Some(tree), files);
            }
            changed.extend(found);
            changed.sort_by_key(|text| text.file);
            depth += 1;
        };
        let snap = self.snapshots.get(&r_idx)?;
        snap.put_ext_cache(std::mem::take(&mut self.shared_ext_cache));
        let texts = self.map_sources(changed, strays, &programs);
        let db = RidxV5ItemDb::view(ws, &self.src, &self.state);
        let tree_of = |file| changed.iter().find(|text| text.file == file).map(|text| text.tree());
        let (new_mod_tree, def_map) = snap.with_dirty_tree(&db, &texts, &files, tree_of, tree);
        self.shared_ext_cache = snap.take_ext_cache();
        self.maps += 1;
        let tree = new_mod_tree.as_deref().unwrap_or(&snap.mod_tree);
        let is_reached = |file: &FileId| !strays.all.contains(file) && self.new_files.contains(file) && tree.modules_for_file(*file).next().is_some();
        let reached = files.into_iter().filter(is_reached).collect();
        let left_out = self.asked_left_out();
        Some(CachedDirtyCrate { number: self.maps, new_mod_tree, def_map, reached, left_out, names_itself, made_for: Vec::new(), by_asking: Vec::new() })
    }

    fn map_sources(&self, changed: &[Arc<CachedParsed>], strays: &Strays, programs: &[FileId]) -> OverlaySourceDb<'_> {
        let mut texts = OverlaySourceDb::new(&self.src, self.src.files.len() as u32);
        for text in changed {
            texts.set_file_override(text.file, text.src.to_string());
        }
        texts.set_strays(strays.all.clone(), strays.asked.clone());
        texts.set_program_roots(programs.to_vec());
        texts
    }

    /// Gives the modules of the file `fid` their scopes when the snapshot of unit `r_idx` is made from the index alone.
    pub(super) fn bind_clean_file_if_indexed(&mut self, ws: &WorkspaceIndex, r_idx: usize, fid: FileId, canon: &Path, byte_offset: Option<u32>) {
        let Some(parsed) = self.parsed.clone() else { return };
        let st = parsed.tree();
        let db = RidxV5ItemDb::view(ws, &self.src, &self.state);
        let Some(snap) = self.snapshots.get(&r_idx).filter(|snap| snap.is_indexed_only() && snap.is_unbound_at(&db, fid, st, byte_offset)) else { return };
        let is_new = snap.mod_tree.modules_for_file(fid).next().is_none();
        if is_new && self.outside.contains(&(r_idx, fid)) {
            return;
        }
        let mod_path = if is_new { super::query_unit::register_single_file_spans(ws, &self.src, &mut self.state, r_idx, fid, canon) } else { Some(String::new()) };
        let snap = self.snapshots.get_mut(&r_idx);
        // A file that is not compiled in the unit has no module there: not the root, which is that of another file.
        let Some((snap, mod_path)) = snap.zip(mod_path).filter(|(snap, path)| snap.mod_tree.find_by_path(path).is_some()) else {
            self.outside.insert((r_idx, fid));
            return;
        };
        snap.put_ext_cache(std::mem::take(&mut self.shared_ext_cache));
        let db = RidxV5ItemDb::view(ws, &self.src, &self.state);
        snap.bind_indexed_file_at(&db, fid, st, &mod_path, byte_offset);
        self.shared_ext_cache = snap.take_ext_cache();
    }
}

/// The unit `r_idx` as it is now, for one who changes something else of the engine meanwhile.
pub(super) fn crate_now<'a>(snapshots: &'a HashMap<usize, CrateSnapshot>, changed: &'a HashMap<usize, CachedDirtyCrate>, r_idx: usize) -> Option<CrateNow<'a>> {
    let snapshot = snapshots.get(&r_idx)?;
    let indexed = (snapshot, None, &snapshot.clean_def_map);
    Some(changed.get(&r_idx).map_or(indexed, |krate| (snapshot, krate.new_mod_tree.as_deref(), &krate.def_map)))
}
