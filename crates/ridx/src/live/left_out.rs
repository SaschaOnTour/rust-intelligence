/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files that their crate leaves out: `#[cfg(windows)] mod made;` for another platform, a module behind a feature that is off, or a file with
//! `#![cfg(…)]` in it. To the rest of the crate they are not there. For the questions about such a file it is a module, and its names stand for
//! what its own text declares. So the crate has two maps in turn, for one request can ask about both.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ridx_format::{canonicalize_cached, WorkspaceIndex};
use ridx_syntax::name_res::{CrateId, FileId, ModuleId};

use super::changed_texts::ChangedText;
use super::new_files::{place_of, NewFile, Open, MAX_DEPTH};
use super::parent_files::{InFolder, Parent};
use super::parsed::CachedParsed;
use super::query_cfg::leaves_itself_out;
use super::query_state::LiveEngine;
use super::unit_maps::{CachedDirtyCrate, Strays};
use super::v5_db::RidxV5ItemDb;

/// The map of a unit that the last question did not take, with the texts that it was made from.
pub(super) struct Aside {
    pub(super) krate: CachedDirtyCrate,
    pub(super) texts: BTreeMap<(CrateId, FileId), ChangedText>,
}

/// Texts, each with the path of its file without links.
pub(super) type WithPaths = Arc<[(PathBuf, Arc<CachedParsed>)]>;

/// What is known of the texts while the engine is in a [setting](super::settings). None of them changes meanwhile.
#[derive(Default)]
pub(super) struct Together {
    pub(super) is_setting: bool,
    /// The new files that the question is about, with their texts, by the unit of each. They are in the map of their unit together, whichever is asked
    /// about.
    pub(super) texts: Vec<(usize, Arc<CachedParsed>)>,
    /// The same of each file that was asked about, by its name.
    of_asked: HashMap<String, Vec<(usize, Arc<CachedParsed>)>>,
    /// The modules around a new file that the index does not have either.
    around: HashMap<PathBuf, Vec<Arc<CachedParsed>>>,
    /// Where the files belong that the index does not have.
    pub(super) places: HashMap<PathBuf, Option<NewFile>>,
    /// The files that can declare them, and those of each folder with their texts, while the engine is in the setting.
    pub(super) parents: HashMap<PathBuf, Parent>,
    pub(super) folders: HashMap<PathBuf, InFolder>,
    /// The files that the index has with other items, by their paths without links, and those of each unit, with the new ones.
    pub(super) changed: Option<WithPaths>,
    pub(super) other_items: HashMap<usize, Arc<[Arc<CachedParsed>]>>,
    /// The maps of the units, without those that the engine has now.
    pub(super) maps: HashMap<usize, Vec<Aside>>,
}

impl Together {
    pub(super) fn in_setting() -> Self {
        Self { is_setting: true, ..Self::default() }
    }

    /// All texts, for one who has the same ones in another way.
    pub(super) fn texts_mut(&mut self) -> impl Iterator<Item = &mut Arc<CachedParsed>> {
        let of_asked = self.of_asked.values_mut().flatten().map(|(_, text)| text);
        let of_places = self.places.values_mut().flatten().flat_map(|place| place.lines.iter_mut().map(|(text, _)| text));
        let changed = self.changed.iter_mut().flat_map(|changed| Arc::make_mut(changed).iter_mut().map(|(_, text)| text));
        let of_units = self.other_items.values_mut().flat_map(|texts| Arc::make_mut(texts).iter_mut());
        let of_maps = self.maps.values_mut().flatten().flat_map(|map| map.texts.values_mut().map(ChangedText::parsed_mut));
        of_asked.chain(self.around.values_mut().flatten()).chain(of_places).chain(changed).chain(of_units).chain(of_maps)
    }
}

impl LiveEngine {
    /// Takes those of `files` that the index does not have into the map of their crate together, until another question is asked.
    pub(super) fn ask_together(&mut self, ws: &WorkspaceIndex, files: &[&str], open: Open<'_>) {
        self.together.texts.clear();
        for file in files {
            let texts = match self.together.of_asked.get(*file) {
                Some(known) => known.clone(),
                None => self.new_with(ws, file, open),
            };
            self.together.of_asked.insert(file.to_string(), texts.clone());
            for (unit, text) in texts {
                if !self.together.texts.iter().any(|(_, known)| known.file == text.file) {
                    self.together.texts.push((unit, text));
                }
            }
        }
    }

    /// `file` with the modules around it that the index does not have, and its unit, if it is a new one.
    fn new_with(&mut self, ws: &WorkspaceIndex, file: &str, open: Open<'_>) -> Vec<(usize, Arc<CachedParsed>)> {
        let Some((unit, id, canon)) = self.locate_and_parse_file(ws, Path::new(file), open.0, open.1) else { return Vec::new() };
        let own = self.parsed.clone().filter(|text| self.new_files.contains(&id) && !text.has_indexed_items);
        let Some(own) = own else { return Vec::new() };
        let around = self.unindexed_around(ws, &canonicalize_cached(&canon), open);
        around.into_iter().chain([own]).map(|text| (unit, text)).collect()
    }
}

impl LiveEngine {
    /// The new files that the map of `unit` has for a question about `asked`, a new file at `path`: that one with the modules around it, and those that
    /// are asked about with it.
    pub(super) fn asked_texts(&mut self, ws: &WorkspaceIndex, unit: usize, (asked, path): (Option<Arc<CachedParsed>>, &Path), open: Open<'_>) -> Vec<Arc<CachedParsed>> {
        let mut texts: Vec<_> = self.together.texts.iter().filter(|(of, _)| *of == unit).map(|(_, text)| Arc::clone(text)).collect();
        let Some(asked) = asked.filter(|asked| !texts.iter().any(|text| text.file == asked.file)) else { return texts };
        if self.new_files.contains(&asked.file) {
            texts.extend(self.unindexed_around(ws, &canonicalize_cached(path), open));
        }
        texts.push(asked);
        texts
    }

    /// Whether a line of `file` itself, such as `#![cfg(windows)]`, leaves it out of `unit`.
    pub(super) fn leaves_itself_out(&self, ws: &WorkspaceIndex, file: &Path, open: Open<'_>, unit: usize) -> bool {
        let text = self.text_now(file, open).filter(|text| text.contains("#!") && text.contains("cfg"));
        text.is_some_and(|text| leaves_itself_out(&ridx_syntax::parse(&text), &RidxV5ItemDb::view(ws, &self.src, &self.state), CrateId(unit as u32)))
    }

    /// The unit of `file`, one that the index has nothing in, as of a file that left itself out: the hash of its text alone, or an empty crate
    /// that it is the root of.
    pub(super) fn unit_without_items(&mut self, ws: &WorkspaceIndex, file: &Path) -> Option<usize> {
        let Some(units) = self.state.units_of(&self.src, file) else { return self.unit_by_folder(ws, file) };
        let is_empty = |&(unit, _): &(usize, u32)| {
            let root = self.state.metas[unit].root_rs_abs.as_deref();
            ws.readers()[unit].definitions().len() <= 1 && root.is_some_and(|root| root == file || canonicalize_cached(root) == file)
        };
        units.iter().all(is_empty).then(|| units[0].0)
    }

    /// The file that is left out and that the question is about, if it is about one.
    pub(super) fn asked_left_out(&self) -> Option<FileId> {
        if let Some((_, first)) = self.together.texts.first() {
            return Some(first.file);
        }
        self.parsed.as_ref().map(|asked| asked.file).filter(|file| self.left_out.contains(file))
    }

    /// The modules around `file`, one that the index does not have, that it has nothing of either: those of a folder that is left out.
    pub(super) fn unindexed_around(&mut self, ws: &WorkspaceIndex, file: &Path, open: Open<'_>) -> Vec<Arc<CachedParsed>> {
        if let Some(known) = self.together.around.get(file) {
            return known.clone();
        }
        let (mut around, mut folder) = (Vec::new(), place_of(file).map(|(folder, _)| folder.to_path_buf()));
        while let Some(module) = folder.filter(|folder| around.len() < MAX_DEPTH && folder.starts_with(&self.src.canon_root) && !folder.join("Cargo.toml").is_file()) {
            // `extra/mod.rs`, or `extra.rs` beside the folder.
            let beside = module.file_name().map(|name| module.with_file_name(format!("{}.rs", name.to_string_lossy())));
            let mut parents = [Some(module.join("mod.rs")), beside].into_iter().flatten().filter(|parent| parent != file);
            let Some((parent, text)) = parents.find_map(|parent| self.text_now(&parent, open).map(|text| (parent, text))) else { break };
            // One that is compiled is a module of the crate also when it declares nothing there.
            if self.is_in_index(ws, &parent) && self.place_of_new_file(ws, &parent, open).is_none() {
                break;
            }
            let Some(id) = self.ensure_file_id(ws, &parent, &parent, open.0, open.1, None) else { break };
            self.mark_new(id);
            around.extend(Some(self.changed_text(id, &text)).filter(|text| !text.has_indexed_items));
            folder = module.parent().map(Path::to_path_buf);
        }
        if self.together.is_setting {
            self.together.around.insert(file.to_path_buf(), around.clone());
        }
        around
    }

    /// Adds to `changed` the files of a crate of the standard library that have private items for the ones asked about: those of the modules
    /// that these name, those of their own folder, and the root. No index has these items. The whole of `core` would take seconds.
    pub(super) fn add_named_in_std(&mut self, r_idx: usize, changed: &mut Vec<Arc<CachedParsed>>, strays: &Strays) {
        if !self.state.metas[r_idx].is_sysroot {
            return;
        }
        let Some(tree) = self.snapshots.get(&r_idx).map(|snapshot| &snapshot.mod_tree) else { return };
        let asked: Vec<&Arc<CachedParsed>> = changed.iter().filter(|text| strays.asked.contains(&text.file)).collect();
        let folder_of = |text: &&Arc<CachedParsed>| self.src.path_of(text.file).parent().map(Path::to_path_buf);
        let folders: Vec<PathBuf> = asked.iter().filter_map(folder_of).filter(|folder| !folder.ends_with("src")).collect();
        let is_named = |name: &str| !name.is_empty() && asked.iter().any(|text| text.src.contains(&format!("{name}::")));
        let is_near = |file: &Path| folders.iter().any(|folder| file.starts_with(folder));
        let is_wanted = |at: usize, file: FileId| at == 0 || is_named(tree.name(ModuleId(at as u32))) || is_near(&self.src.path_of(file));
        let in_files = tree.modules.iter().enumerate().filter(|(_, module)| module.file.is_some());
        let mut files: Vec<FileId> = in_files.filter(|(at, module)| is_wanted(*at, module.file)).map(|(_, module)| module.file).collect();
        files.sort_unstable();
        files.dedup();
        files.retain(|file| !changed.iter().any(|text| text.file == *file));
        changed.extend(files.into_iter().filter_map(|file| self.new_text(file, (&HashMap::new(), None))).collect::<Vec<_>>());
        changed.sort_by_key(|text| text.file);
    }

    /// Takes the map of unit `r_idx` that has the items of `changed`, when that is the one set aside, and sets the last one aside. Without a file
    /// that is left out there is one map: each edit makes the next.
    pub(super) fn change_maps(&mut self, r_idx: usize, changed: &[Arc<CachedParsed>]) {
        let asked = self.asked_left_out();
        let is_it = |krate: &CachedDirtyCrate| {
            let own = krate.def_map.dirty_files.iter().filter(|file| !krate.reached.contains(file));
            krate.left_out == asked && own.copied().eq(changed.iter().map(|text| text.file))
        };
        let last = self.dirty_crates.get(&r_idx);
        let is_needed = asked.is_some() || self.aside.contains_key(&r_idx) || last.is_some_and(|krate| krate.left_out.is_some());
        if !is_needed || last.map_or(changed.is_empty(), is_it) {
            return;
        }
        let aside = self.set_aside(r_idx);
        self.take(r_idx, aside.filter(|aside| is_it(&aside.krate)));
    }

    /// Sets the map of unit `r_idx` aside. Answers the one that was there.
    fn set_aside(&mut self, r_idx: usize) -> Option<Aside> {
        let last = self.aside.remove(&r_idx);
        let map = self.lift_map(r_idx);
        self.aside.extend(map.map(|map| (r_idx, map)));
        last
    }

    /// Takes the map of `unit` away, with the texts that it was made from.
    pub(super) fn lift_map(&mut self, unit: usize) -> Option<Aside> {
        let krate = self.dirty_crates.remove(&unit)?;
        self.state.asked.anew.clear();
        let (texts, others) = std::mem::take(&mut self.state.changed_texts).into_iter().partition(|((of, _), _)| of.0 as usize == unit);
        self.state.changed_texts = others;
        Some(Aside { krate, texts })
    }

    pub(super) fn take(&mut self, r_idx: usize, map: Option<Aside>) {
        if let Some(Aside { krate, texts }) = map {
            self.dirty_crates.insert(r_idx, krate);
            self.state.changed_texts.extend(texts);
        }
    }

    /// Sets the maps aside that other units than `r_idx` have for a question about a file that is left out. To the code of `r_idx` such a file is not
    /// there, and of a library, whose files are read in this way, the map hides what the index has of the file.
    pub(super) fn set_others_aside(&mut self, r_idx: usize) {
        let others: Vec<usize> = self.dirty_crates.iter().filter(|(unit, krate)| **unit != r_idx && krate.left_out.is_some()).map(|(unit, _)| *unit).collect();
        for unit in others {
            let last = self.set_aside(unit);
            self.take(unit, last.filter(|last| last.krate.left_out.is_none()));
        }
    }
}
