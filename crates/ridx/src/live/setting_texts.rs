/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The texts that files have in [settings](super::settings). Most files have the same one in many of them, so each is there once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use ridx_format::canonicalize_cached;
use ridx_syntax::name_res::FileId;

use super::parent_files::sources_in;
use super::parsed::CachedParsed;
use super::v5_ty_tables::fnv1a_str;

#[derive(Default)]
pub(super) struct SharedTexts {
    /// The texts that some setting has, by their hashes.
    texts: HashMap<u64, Weak<String>>,
    /// What is known of them, without a tree, which takes most of the memory: by their hashes, and by where they are in memory.
    parsed: HashMap<(FileId, u64), Weak<CachedParsed>>,
    by_place: HashMap<(FileId, usize), Weak<CachedParsed>>,
    /// The texts of files on disk and the files of folders that were asked for, until these are compared with the disk again.
    on_disk: RefCell<HashMap<PathBuf, Option<Arc<String>>>>,
    folders: RefCell<HashMap<PathBuf, Arc<[PathBuf]>>>,
    /// The paths of files, by their names.
    names: HashMap<String, Arc<[PathBuf]>>,
}

fn place_of(file: FileId, text: &Arc<String>) -> (FileId, usize) {
    (file, Arc::as_ptr(text) as usize)
}

impl SharedTexts {
    pub(super) fn clear(&mut self) {
        self.parsed.clear();
        self.by_place.clear();
        self.forget_disk();
    }

    pub(super) fn forget_disk(&mut self) {
        self.on_disk.get_mut().clear();
        self.folders.get_mut().clear();
        self.names.clear();
    }

    /// Forgets what no setting has when there are more than `most`.
    pub(super) fn trim(&mut self, most: usize) {
        if self.texts.len() > most {
            self.texts.retain(|_, text| text.strong_count() > 0);
            self.parsed.retain(|_, text| text.strong_count() > 0);
            self.by_place.retain(|_, text| text.strong_count() > 0);
        }
    }

    /// Whether some setting has a text of `file`.
    pub(super) fn has(&self, file: FileId) -> bool {
        self.parsed.iter().any(|((known, _), text)| *known == file && text.strong_count() > 0)
    }

    /// The text that `file` has on disk.
    pub(super) fn text_on_disk(&self, file: &Path) -> Option<Arc<String>> {
        let mut known = self.on_disk.borrow_mut();
        known.get(file).cloned().unwrap_or_else(|| {
            let text = std::fs::read_to_string(file).ok().map(Arc::new);
            known.insert(file.to_path_buf(), text.clone());
            text
        })
    }

    /// The Rust files that `folder` has.
    pub(super) fn sources_in(&self, folder: &Path) -> Arc<[PathBuf]> {
        Arc::clone(self.folders.borrow_mut().entry(folder.to_path_buf()).or_insert_with(|| sources_in(folder).into()))
    }

    /// The paths that `file` is asked for with: as it is called, and without links.
    pub(super) fn names_of(&mut self, file: &str) -> Arc<[PathBuf]> {
        let paths = || [PathBuf::from(file), canonicalize_cached(Path::new(file))].into_iter().chain(Path::new(file).canonicalize().ok()).collect();
        Arc::clone(self.names.entry(file.to_string()).or_insert_with(paths))
    }

    /// `text` as another setting has it, if one does.
    pub(super) fn text(&mut self, text: &str) -> Arc<String> {
        let hash = fnv1a_str(text);
        let known = self.texts.get(&hash).and_then(Weak::upgrade).filter(|known| **known == text);
        known.unwrap_or_else(|| {
            let new = Arc::new(text.to_string());
            self.texts.insert(hash, Arc::downgrade(&new));
            new
        })
    }

    /// The file `file` with the text `text`, if another setting has it.
    pub(super) fn parsed(&self, file: FileId, text: &Arc<String>) -> Option<CachedParsed> {
        let by_place = self.by_place.get(&place_of(file, text)).and_then(Weak::upgrade).filter(|known| Arc::ptr_eq(&known.src, text));
        let by_hash = || self.parsed.get(&(file, fnv1a_str(text)))?.upgrade().filter(|known| known.src == *text);
        by_place.or_else(by_hash).map(|known| known.without_tree())
    }

    /// Puts what is kept in place of `texts`, those of a setting that is left.
    pub(super) fn keep<'t>(&mut self, texts: impl Iterator<Item = &'t mut Arc<CachedParsed>>) {
        for text in texts {
            let key = (text.file, text.text_hash);
            let known = self.parsed.get(&key).and_then(Weak::upgrade).filter(|known| known.src == text.src);
            *text = known.unwrap_or_else(|| {
                let new = Arc::new(text.without_tree());
                self.parsed.insert(key, Arc::downgrade(&new));
                self.by_place.insert(place_of(new.file, &new.src), Arc::downgrade(&new));
                new
            });
        }
    }
}
