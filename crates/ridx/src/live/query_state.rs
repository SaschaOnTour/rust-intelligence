/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What [`super::query::LiveDb`] keeps between two requests: snapshots of the crates asked about, the maps of those with
//! new items, the texts of files with their trees, and the functions whose types were worked out.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ridx_format::{canonicalize_cached, WorkspaceIndex};
use ridx_syntax::name_res::{CrateSnapshot, ExtScopeCache, FileId, FileNameRes, GlobalDefId, ImplTargetKey};
use ridx_syntax::ty_infer::{BodyInferCtx, LocalCstDefs};

use crate::overlay::OverlayManager;

use super::changed_texts::CrateNow;
use super::left_out::{Aside, Together};
use super::meta::CorpusSourceDb;
use super::new_files::NewFile;
pub(crate) use super::parsed::CachedParsed;
use super::query_infer::{CachedFnInfer, FnKey};
use super::query_loc::lookup_live_text;
use super::settings::Settings;
use super::unit_maps::{crate_now, CachedDirtyCrate, Strays};
use super::v5_db::{LiveState, RidxV5ItemDb};
use super::v5_lazy::PoolStr;

pub(crate) struct LiveEngine {
    pub src: CorpusSourceDb,
    pub state: LiveState,
    pub(super) loaded_dirs: HashSet<PathBuf>,
    pub(super) src_loaded: Vec<bool>,
    /// The units whose files were compared with what is on disk.
    pub(super) is_compared: Vec<bool>,
    activated_roots: Vec<bool>,
    path_cache: HashMap<PathBuf, (usize, FileId, PathBuf)>,
    /// The unit of each file that was asked about, and whether one that does not have the file was looked for.
    file_to_unit: HashMap<PathBuf, (Option<usize>, bool)>,
    /// Whether the index has the hash of each file that was asked about and that no unit has items in.
    pub(super) with_hash: RefCell<HashMap<PathBuf, bool>>,
    /// The files that were asked about in a unit that does not compile them.
    pub(super) outside: HashSet<(usize, FileId)>,
    /// The files that the index does not have yet, and those of them that are left out.
    pub(super) new_files: HashSet<FileId>,
    pub(super) left_out: HashSet<FileId>,
    pub(super) together: Together,
    pub(super) settings: Settings,
    pub(super) snapshots: HashMap<usize, CrateSnapshot>,
    pub(crate) shared_ext_cache: ExtScopeCache,
    pub(super) dirty_crates: HashMap<usize, CachedDirtyCrate>,
    pub(super) aside: HashMap<usize, Aside>,
    /// Goes up with each map of new items that is made, and each time the places in one move.
    pub(super) maps: u64,
    pub(super) pending_method_shards: Vec<usize>,
    pub inherent_names_by_head: HashMap<ImplTargetKey, Vec<PoolStr>>,
    pub trait_method_names: HashMap<GlobalDefId, Vec<PoolStr>>,
    pub(crate) hidden: super::query_hidden::HiddenCache,
    /// The text that is asked about.
    pub parsed: Option<Arc<CachedParsed>>,
    /// The files as they were indexed.
    pub(super) indexed: HashMap<FileId, Arc<CachedParsed>>,
    /// The last text of each file that is open.
    pub(super) changed: HashMap<FileId, Arc<CachedParsed>>,
    pub fn_cache: HashMap<FnKey, CachedFnInfer>,
    /// The keys of `fn_cache`, the oldest first.
    pub(super) fn_fifo: VecDeque<FnKey>,
    /// The names in the whole of the last file that was asked about in a function with new items around it.
    pub(super) file_names: Option<(FnKey, Arc<FileNameRes>)>,
    pub infer_ctx: BodyInferCtx,
    pub shared_macro_defs: LocalCstDefs,
    /// The number of the map that `shared_macro_defs` was filled with.
    pub(super) macro_defs_items: u64,
    pub shared_file_res: FileNameRes,
}

impl LiveEngine {
    pub fn new(ws: &WorkspaceIndex) -> Self {
        let n = ws.crate_count();
        let (src, state) = LiveState::new_lazy(ws);
        Self {
            src,
            state,
            loaded_dirs: HashSet::new(),
            src_loaded: vec![false; n],
            is_compared: vec![false; n],
            activated_roots: vec![false; n],
            path_cache: HashMap::new(),
            file_to_unit: HashMap::new(),
            with_hash: RefCell::default(),
            outside: HashSet::new(),
            new_files: HashSet::new(),
            left_out: HashSet::new(),
            together: Together::default(),
            settings: Settings::default(),
            snapshots: HashMap::new(),
            shared_ext_cache: ExtScopeCache::new(),
            dirty_crates: HashMap::new(),
            aside: HashMap::new(),
            maps: 0,
            pending_method_shards: Vec::new(),
            inherent_names_by_head: HashMap::new(),
            trait_method_names: HashMap::new(),
            hidden: Default::default(),
            parsed: None,
            indexed: HashMap::new(),
            changed: HashMap::new(),
            fn_cache: HashMap::with_capacity(64),
            fn_fifo: VecDeque::with_capacity(64),
            file_names: None,
            infer_ctx: BodyInferCtx::new(),
            shared_macro_defs: LocalCstDefs::new(),
            macro_defs_items: 0,
            shared_file_res: FileNameRes::new(),
        }
    }

    #[inline]
    pub fn locate_and_parse_file(&mut self, ws: &WorkspaceIndex, p: &Path, m: &HashMap<PathBuf, Arc<String>>, o: Option<&OverlayManager>) -> Option<(usize, FileId, PathBuf)> {
        let (r_idx, fid, canon) = self.resolve_file_entry_with(ws, p, m, o, None, true)?;
        self.parse_resolved_file(ws, r_idx, fid, &canon, m, o, None);
        Some((r_idx, fid, canon))
    }

    pub fn resolve_file_entry(
        &mut self,
        ws: &WorkspaceIndex,
        raw_path: &Path,
        manual: &HashMap<PathBuf, Arc<String>>,
        overlays: Option<&OverlayManager>,
        clean_hint: Option<&str>,
    ) -> Option<(usize, FileId, PathBuf)> {
        self.resolve_file_entry_with(ws, raw_path, manual, overlays, clean_hint, false)
    }

    fn resolve_file_entry_with(
        &mut self,
        ws: &WorkspaceIndex,
        raw_path: &Path,
        manual: &HashMap<PathBuf, Arc<String>>,
        overlays: Option<&OverlayManager>,
        clean_hint: Option<&str>,
        allow_ancestor_clean: bool,
    ) -> Option<(usize, FileId, PathBuf)> {
        if let Some(hit) = self.path_cache.get(raw_path).cloned() {
            self.src.refresh(hit.1);
            return Some(hit);
        }
        let no_overlays = manual.is_empty() && overlays.is_none_or(|o| o.open_count() == 0);
        let abs = if raw_path.is_absolute() { raw_path.to_path_buf() } else { self.src.ws_root.join(raw_path) };
        let canon =
            if self.src.canon_root == self.src.ws_root && self.state.units_by_file.contains_key(&abs) { abs.clone() } else { abs.canonicalize().unwrap_or_else(|_| abs.clone()) };
        // Which unit a new file belongs to can change with each text.
        let place = canonicalize_cached(&abs);
        if let Some(NewFile { unit, is_left_out, .. }) = self.place_of_new_file(ws, &place, (manual, overlays)) {
            let fid = self.ensure_file_id(ws, &place, &place, manual, overlays, clean_hint)?;
            _ = if is_left_out { self.left_out.insert(fid) } else { self.left_out.remove(&fid) };
            self.src.refresh(fid);
            self.mark_new(fid);
            return Some((unit, fid, place));
        }
        // One that left itself out, by a line that is gone.
        if let Some(fid) = self.src.by_abs.get(&place).copied().filter(|fid| self.left_out.remove(fid)) {
            self.forget_new_file(fid);
        }
        let allow_unindexed = allow_ancestor_clean || (!no_overlays && lookup_live_text(&abs, &canon, manual, overlays).is_some());
        let r_idx = if let Some(&(known, _)) = self.file_to_unit.get(&canon).filter(|(unit, was_allowed)| unit.is_some() || *was_allowed || !allow_unindexed) {
            known?
        } else {
            let found = super::query_unit::find_best_unit(ws, &mut self.state, &abs, &canon, allow_unindexed);
            self.file_to_unit.insert(canon.clone(), (found, allow_unindexed));
            found?
        };
        let fid = self.ensure_file_id(ws, &abs, &canon, manual, overlays, clean_hint)?;
        // What a file is that the index has nothing in hangs on its text.
        if self.state.metas[r_idx].is_dependency || !canon.starts_with(&self.src.canon_root) || self.unit_without_items(ws, &canon).is_none() {
            self.path_cache.insert(raw_path.to_path_buf(), (r_idx, fid, canon.clone()));
        }
        Some((r_idx, fid, canon))
    }

    pub fn locate_and_parse_file_with_hint(
        &mut self,
        ws: &WorkspaceIndex,
        raw_path: &Path,
        manual: &HashMap<PathBuf, Arc<String>>,
        overlays: Option<&OverlayManager>,
        clean_hint: Option<&str>,
        target_offset: Option<u32>,
    ) -> Option<(usize, FileId, PathBuf)> {
        let (r_idx, fid, canon) = self.resolve_file_entry(ws, raw_path, manual, overlays, clean_hint)?;
        self.parse_resolved_file(ws, r_idx, fid, &canon, manual, overlays, target_offset);
        Some((r_idx, fid, canon))
    }

    /// Makes the file `fid` the one asked about: its open text, or the one on disk, which the index may not have yet.
    #[allow(clippy::too_many_arguments)]
    pub fn parse_resolved_file(
        &mut self,
        ws: &WorkspaceIndex,
        r_idx: usize,
        fid: FileId,
        canon: &Path,
        manual: &HashMap<PathBuf, Arc<String>>,
        overlays: Option<&OverlayManager>,
        target_offset: Option<u32>,
    ) {
        let no_overlays = manual.is_empty() && overlays.is_none_or(|o| o.open_count() == 0);
        let open = (!no_overlays).then(|| lookup_live_text(canon, canon, manual, overlays)).flatten();
        let newer = self.src.files[fid.0 as usize].newer.as_ref().map(|newer| Arc::clone(&newer.text));
        let new = self.new_files.contains(&fid).then(|| Arc::clone(&self.src.files[fid.0 as usize].text));
        self.parsed = Some(match open.as_ref().or(newer.as_deref()).or(new.as_deref()) {
            Some(text) => self.changed(fid, text),
            None => {
                // The index has the signatures of the other functions of the file.
                let is_enough = ws.readers().get(r_idx).is_some_and(|r| !r.fn_sigs().is_empty());
                self.indexed(fid, target_offset.filter(|_| is_enough))
            }
        });
    }

    pub fn ensure_unit_shards(&mut self, ws: &WorkspaceIndex, r_idx: usize) {
        if !self.activated_roots[r_idx] {
            self.activated_roots[r_idx] = true;
            let newly = RidxV5ItemDb::view_mut(ws, &mut self.src, &mut self.state).activate_reachable_shards(r_idx, &mut self.loaded_dirs, &mut self.src_loaded);
            self.pending_method_shards.extend_from_slice(&newly);
        }
    }

    pub fn activate_unit_and_def_map(
        &mut self,
        ws: &WorkspaceIndex,
        r_idx: usize,
        fid: FileId,
        canon: &Path,
        manual: &HashMap<PathBuf, Arc<String>>,
        overlays: Option<&OverlayManager>,
    ) -> Option<u64> {
        self.activate_unit_and_def_map_at(ws, r_idx, fid, canon, manual, overlays, None)
    }

    /// Gets the unit `r_idx` ready for questions about the file `fid`, or about its byte `byte_offset` alone. Returns the
    /// number of the map with its new items, 0 when it has none.
    #[allow(clippy::too_many_arguments)]
    pub fn activate_unit_and_def_map_at(
        &mut self,
        ws: &WorkspaceIndex,
        r_idx: usize,
        fid: FileId,
        canon: &Path,
        manual: &HashMap<PathBuf, Arc<String>>,
        overlays: Option<&OverlayManager>,
        byte_offset: Option<u32>,
    ) -> Option<u64> {
        self.ensure_unit_shards(ws, r_idx);
        self.read_asked(ws);
        self.ensure_snapshot(ws, r_idx, fid);
        // The names of its root can come from a crate that another one hands on.
        while self.read_asked(ws) {
            self.renew_snapshot(ws, r_idx, fid);
        }
        if self.together.is_setting {
            return self.activate_in_setting(ws, r_idx, (fid, canon), (manual, overlays), byte_offset);
        }
        let mut changed = self.files_with_other_items(ws, r_idx, manual, overlays);
        // One that is asked about without being open, or one with tests that the index does not have.
        let has_unread_tests = |text: &CachedParsed| self.state.metas[r_idx].lacks_tests && text.src.contains("test");
        // A new file that a line leads to is in the map already, when that was made for another one.
        let is_reached = |file: FileId| !self.left_out.contains(&file) && self.dirty_crates.get(&r_idx).is_some_and(|krate| krate.reached.contains(&file));
        let is_new = |text: &CachedParsed| self.new_files.contains(&text.file) && !text.has_indexed_items && !is_reached(text.file);
        let asked = self.parsed.as_ref().filter(|text| is_new(text) || has_unread_tests(text));
        let mut asked_files = Vec::new();
        for text in self.asked_texts(ws, r_idx, (asked.cloned(), canon), (manual, overlays)) {
            asked_files.push(text.file);
            if let Err(at) = changed.binary_search_by_key(&text.file, |known| known.file) {
                changed.insert(at, text);
            }
        }
        let strays = Strays { all: changed.iter().map(|text| text.file).filter(|file| self.new_files.contains(file)).collect(), asked: asked_files };
        self.set_others_aside(r_idx);
        self.change_maps(r_idx, &changed);
        if changed.is_empty() {
            if self.dirty_crates.remove(&r_idx).is_some() {
                self.state.changed_texts.retain(|(krate, _), _| krate.0 as usize != r_idx);
            }
            self.bind_clean_file_if_indexed(ws, r_idx, fid, canon, byte_offset);
            return Some(0);
        }
        self.add_reached(r_idx, &mut changed, (manual, overlays));
        if !self.keeps_map(r_idx, &changed) {
            self.make_map(ws, (r_idx, fid), changed.clone(), strays.clone(), (manual, overlays))?;
            while self.read_asked(ws) {
                self.renew_snapshot(ws, r_idx, fid);
                self.make_map(ws, (r_idx, fid), changed.clone(), strays.clone(), (manual, overlays))?;
            }
        }
        self.dirty_crates.get(&r_idx).map(|krate| krate.number)
    }

    pub fn active_def_map(&self, r_idx: usize) -> Option<CrateNow<'_>> {
        crate_now(&self.snapshots, &self.dirty_crates, r_idx)
    }
}
