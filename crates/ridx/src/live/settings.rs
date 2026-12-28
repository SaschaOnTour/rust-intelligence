/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A crate in other settings than the one that the index has. What code stands for that this one leaves out is asked where its conditions hold, and there
//! some of the files have another text. A question about a name goes through many settings, and the next one through most of them again. So the maps that
//! were made in a setting are kept.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ridx_format::{canonicalize_cached, WorkspaceIndex};
use ridx_syntax::name_res::{CrateId, FileId};

use super::changed_texts::ChangedText;
use super::left_out::{Aside, Together};
use super::parsed::CachedParsed;
use super::query::LiveDb;
use super::query_state::LiveEngine;
use super::setting_texts::SharedTexts;
use super::unit_maps::CachedDirtyCrate;
use super::v5_db::RidxV5ItemDb;
use crate::overlay::{DocumentOverlay, OverlayManager};

/// About how many bytes the maps take that are kept of settings beside the one that is asked about, and what each setting counts for at least.
const MOST: usize = 128 << 20;
const LEAST: usize = 64 << 10;
/// How many texts and settings that are not kept are known by their hashes.
const MOST_NAMES: usize = 4096;

/// How long the files that the index does not have are taken to be as they were read.
const FRESH: Duration = Duration::from_secs(1);

/// The texts that files have in a setting, by the names of the files. Those that are not here have the one of now.
pub type SettingTexts = BTreeMap<String, Arc<String>>;

/// Whether a flag, `unix` or `feature = "net"`, is set in a setting. None of one that is as it was compiled.
pub type IsSetThere = dyn Fn(&str, Option<&str>) -> Option<bool> + Send + Sync;

/// The flags that are others in a setting. In the texts of their package each has a word for true or false in its place. This tells of those in the bodies of
/// macros, which the index has as they were.
pub struct FlagsThere {
    /// The folder of the package.
    pub package: PathBuf,
    pub is_set: Box<IsSetThere>,
}

impl RidxV5ItemDb<'_> {
    pub(super) fn flag_there(&self, krate: CrateId, key: &str, value: Option<&str>) -> Option<bool> {
        let there = self.there.as_ref()?;
        let is_of_package = self.metas.get(krate.0 as usize)?.source_root.as_ref() == Some(&there.package);
        is_of_package.then(|| (there.is_set)(key, value)).flatten()
    }
}

/// What goes by the texts that the files have: by those in the editor and on disk, or by those of a setting.
#[derive(Default)]
struct ByTexts {
    there: Option<Arc<FlagsThere>>,
    manual: HashMap<PathBuf, Arc<String>>,
    together: Together,
    dirty_crates: HashMap<usize, CachedDirtyCrate>,
    changed_texts: BTreeMap<(CrateId, FileId), ChangedText>,
    names_itself: Option<usize>,
    aside: HashMap<usize, Aside>,
    changed: HashMap<FileId, Arc<CachedParsed>>,
    left_out: HashSet<FileId>,
}

struct Known {
    key: u64,
    /// The texts as they were handed over.
    texts: Arc<SettingTexts>,
    /// The other texts that it was made with, those that are open and those on disk.
    beside: (u64, u64),
    by_texts: ByTexts,
    size: usize,
    /// When it was asked about last.
    last: u64,
}

#[derive(Default)]
pub(super) struct Settings {
    /// Those that were asked about, the last one at the end.
    known: Vec<Known>,
    /// When those were asked about last that are not kept, by their keys, and how often one was asked about.
    gone: HashMap<u64, u64>,
    asked: u64,
    /// The ones that the engine is in, each with what it had before.
    entered: Vec<Known>,
    pub(super) shared: SharedTexts,
    /// When the files that the index does not have were compared with those on disk.
    compared: Option<Instant>,
}

impl Settings {
    pub(super) fn clear(&mut self) {
        self.known.clear();
        self.gone.clear();
        self.shared.clear();
    }

    /// Forgets the maps of `unit`, which has another snapshot now, also those that the engine goes back to.
    pub(super) fn forget_unit(&mut self, unit: usize) {
        self.known.iter_mut().for_each(|known| _ = known.by_texts.together.maps.remove(&unit));
        for before in self.entered.iter_mut().map(|before| &mut before.by_texts) {
            before.together.maps.remove(&unit);
            before.aside.remove(&unit);
            if before.dirty_crates.remove(&unit).is_some() {
                before.changed_texts.retain(|(krate, _), _| krate.0 as usize != unit);
            }
        }
    }

    /// Forgets all of them if one was made with a text of `file`, which is another file to the index now.
    pub(super) fn forget_file(&mut self, file: FileId) {
        self.entered.iter_mut().for_each(|before| _ = before.by_texts.changed.remove(&file));
        if self.shared.has(file) {
            self.clear();
        }
    }

    /// Keeps `left` for the next question, and forgets the ones that were asked about longest ago.
    fn keep(&mut self, mut left: Known) {
        self.asked += 1;
        left.last = self.asked;
        let before = self.gone.remove(&left.key);
        self.known.push(left);
        let mut size: usize = self.known.iter().map(|known| known.size).sum();
        while size > MOST && self.known.len() > 1 {
            // Questions go through the settings in one order. When there are more of them than are kept, the one that was asked about longest ago is the next
            // one that is needed, and this one after all others.
            let is_round = before.is_some_and(|before| self.known[0].last > before);
            let gone = self.known.remove(if is_round { self.known.len() - 1 } else { 0 });
            size -= gone.size;
            self.gone.insert(gone.key, gone.last);
        }
        self.shared.trim(MOST_NAMES);
        if self.gone.len() > MOST_NAMES {
            self.gone.clear();
        }
    }
}

impl ByTexts {
    fn texts_mut(&mut self) -> impl Iterator<Item = &mut Arc<CachedParsed>> {
        self.changed.values_mut().chain(self.together.texts_mut())
    }

    /// Takes texts of its own, whose trees are made when they are asked for.
    fn with_own_texts(&mut self) {
        let mut own: HashMap<*const CachedParsed, Arc<CachedParsed>> = HashMap::new();
        self.texts_mut().for_each(|text| *text = Arc::clone(own.entry(Arc::as_ptr(text)).or_insert_with(|| Arc::new(text.without_tree()))));
    }
}

impl LiveDb {
    /// Takes `texts` for those of their files, whatever these have in the editor or on disk, until [`Self::leave_setting`]. `key` is the one of the setting.
    /// `asked`: the files that it is asked about there. Those that the index does not have are in the map of their crate together. Asked about one after
    /// the other each would need a map of its own.
    pub fn enter_setting(&mut self, ws: &WorkspaceIndex, (key, texts, flags): (u64, Arc<SettingTexts>, Option<FlagsThere>), asked: &[&str], overlays: Option<&OverlayManager>) {
        self.sync_engine(ws);
        let Some(engine) = self.engine.as_mut() else { return };
        let beside = engine.texts_beside(ws, overlays);
        let known = engine.settings.known.iter().position(|known| known.key == key).map(|at| engine.settings.known.remove(at));
        let known = known.filter(|known| known.beside == beside && (Arc::ptr_eq(&known.texts, &texts) || known.texts == texts));
        let mut there = known.unwrap_or_else(|| {
            let mut manual = HashMap::new();
            for (file, text) in &*texts {
                manual.extend(engine.settings.shared.names_of(file).iter().map(|name| (name.clone(), Arc::clone(text))));
            }
            Known { key, by_texts: ByTexts { manual, together: Together::in_setting(), ..ByTexts::default() }, texts, beside, size: 0, last: 0 }
        });
        there.by_texts.there = flags.map(Arc::new);
        there.by_texts.with_own_texts();
        self.swap_texts(&mut there.by_texts);
        if let Some(engine) = self.engine.as_mut() {
            engine.settings.entered.push(there);
            engine.ask_together(ws, asked, (&self.manual_overlays, overlays));
        }
    }

    /// Goes back to the texts that the files had before [`Self::enter_setting`].
    pub fn leave_setting(&mut self) {
        let Some(mut left) = self.engine.as_mut().and_then(|engine| engine.settings.entered.pop()) else { return };
        if let Some(engine) = self.engine.as_mut() {
            engine.parsed = None;
            engine.leave_maps();
            // A text that several settings have counts for each of them in part. Each has it by the name of its file and by its path.
            let of_texts: usize = left.texts.values().map(|text| 2 * text.len() / Arc::strong_count(text)).sum();
            left.size = LEAST + of_texts + engine.size_of_maps();
        }
        self.swap_texts(&mut left.by_texts);
        if let Some(engine) = self.engine.as_mut() {
            engine.settings.shared.keep(left.by_texts.texts_mut());
            engine.settings.keep(left);
        }
        if self.is_outdated {
            self.clear();
        }
    }

    /// Forgets what was worked out in settings. Files have changed that nobody told of.
    pub fn forget_settings(&mut self) {
        if let Some(engine) = self.engine.as_mut() {
            engine.settings.clear();
        }
    }

    fn swap_texts(&mut self, other: &mut ByTexts) {
        std::mem::swap(&mut self.manual_overlays, &mut other.manual);
        let Some(engine) = self.engine.as_mut() else { return };
        std::mem::swap(&mut engine.together, &mut other.together);
        std::mem::swap(&mut engine.state.there, &mut other.there);
        std::mem::swap(&mut engine.dirty_crates, &mut other.dirty_crates);
        std::mem::swap(&mut engine.state.changed_texts, &mut other.changed_texts);
        std::mem::swap(&mut engine.state.names_itself, &mut other.names_itself);
        std::mem::swap(&mut engine.aside, &mut other.aside);
        std::mem::swap(&mut engine.changed, &mut other.changed);
        std::mem::swap(&mut engine.left_out, &mut other.left_out);
    }
}

impl LiveEngine {
    pub(super) fn is_in_setting(&self) -> bool {
        !self.settings.entered.is_empty()
    }

    /// What `ask` answers with the flags that were compiled. The texts stay those of the setting.
    pub(super) fn as_compiled<R>(&mut self, ask: impl FnOnce(&mut Self) -> R) -> R {
        let there = self.state.there.take();
        let answer = ask(self);
        self.state.there = there;
        answer
    }

    /// What tells the texts of now from others: of those that are open, and how often a file on disk was found with another one.
    fn texts_beside(&mut self, ws: &WorkspaceIndex, overlays: Option<&OverlayManager>) -> (u64, u64) {
        // Nobody has to tell of a change in a file that the index does not have.
        if self.settings.compared.is_none_or(|at| at.elapsed() >= FRESH) {
            self.new_files.iter().for_each(|&file| self.src.refresh(file));
            self.settings.shared.forget_disk();
            self.settings.compared = Some(Instant::now());
        }
        let mut hasher = DefaultHasher::new();
        // One that the index does not have is no other text while it is open as it is on disk, unless there is a newer one: the editor can have opened it
        // before.
        let is_any_newer = self.src.files.iter().any(|file| file.newer.is_some());
        let is_other = |document: &DocumentOverlay| document.is_dirty() && !(document.unhashed_source && document.is_synced_with_disk());
        // A new file is a module while it is open, also when no line leads to it.
        let is_new = |file: &str| {
            let file = canonicalize_cached(Path::new(file));
            let is_left_out = || self.src.by_abs.get(&file).is_some_and(|file| self.left_out.contains(file));
            file.starts_with(&self.src.canon_root) && !self.is_in_index(ws, &file) && !is_left_out()
        };
        let open = overlays.into_iter().flat_map(|overlays| overlays.open_file_paths().into_iter().filter_map(|file| Some((overlays.get(&file)?, file))));
        for (document, file) in open.filter(|(document, file)| is_any_newer || is_other(document) || is_new(file)) {
            (file, document.instance, document.version, document.content_hash, document.text.len(), document.is_dirty()).hash(&mut hasher);
        }
        (hasher.finish(), self.src.changes)
    }
}
