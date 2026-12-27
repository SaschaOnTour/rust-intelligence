/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The texts of the files that have conditions, with the places of these. In another setting a file has the same text with other flags, and a question about
//! a name goes through many settings.

use super::conditions::{conditions, Flag, Placed};
use super::features::Features;
use super::names_left_out::{stamp, Stamp};
use super::setting::Setting;
use crate::live::SettingTexts;
use crate::overlay::OverlayManager;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Weak};

struct Known {
    /// None of a file that is not there.
    text: Option<String>,
    placed: Vec<Placed>,
    /// When the file was written that the text was read from. None of one that is open.
    stamp: Option<Stamp>,
    /// The texts that it has in settings, by the flags that are others there. Many settings have the same one.
    there: HashMap<Vec<(usize, bool)>, Weak<String>>,
}

impl Known {
    fn new(file: &str, open: Option<&str>) -> Self {
        let stamp = stamp(file).filter(|_| open.is_none());
        let text = open.map_or_else(|| std::fs::read_to_string(file).ok(), |open| Some(open.to_string()));
        let placed = text.as_ref().map_or_else(Vec::new, |text| conditions(text, &ridx_syntax::lex(text)));
        Self { text, placed, stamp, there: HashMap::new() }
    }

    fn is_as_now(&self, file: &str, open: Option<&str>) -> bool {
        open.map_or_else(|| (self.stamp.is_some() || self.text.is_none()) && self.stamp == stamp(file), |open| self.text.as_deref() == Some(open))
    }

    fn text_in(&mut self, setting: &Setting, is_set: &dyn Fn(&Flag) -> bool) -> Option<Arc<String>> {
        let (text, others) = (self.text.as_ref()?, setting.others(&self.placed, is_set));
        if others.is_empty() {
            return None;
        }
        let key = others.iter().map(|(place, value)| (place.start, *value)).collect();
        let known = self.there.get(&key).and_then(Weak::upgrade);
        Some(known.unwrap_or_else(|| {
            let new = Arc::new(Setting::put(text, &others));
            self.there.insert(key, Arc::downgrade(&new));
            new
        }))
    }
}

/// The features of a package, with the time at which its manifest was written.
type OfManifest = (Option<Stamp>, Rc<Features>);

#[derive(Default)]
pub(super) struct ConditionalTexts {
    known: RefCell<BTreeMap<String, Known>>,
    /// All texts of a package in a setting beside these flags, as long as something is kept of that setting.
    of_settings: RefCell<HashMap<(PathBuf, u64, Setting), Weak<SettingTexts>>>,
    /// The features of each package, by its folder.
    features: RefCell<HashMap<PathBuf, OfManifest>>,
}

/// When the manifest of `package` was written.
fn written(package: &Path) -> Option<Stamp> {
    stamp(&package.join("Cargo.toml").to_string_lossy())
}

impl ConditionalTexts {
    /// Another question is asked. The files can have other texts since the last one.
    pub fn begin(&self, now: &OverlayManager) {
        let mut known = self.known.borrow_mut();
        let before = known.len();
        known.retain(|file, known| known.is_as_now(file, now.get(file).map(|open| open.text.as_str())));
        if known.len() != before {
            self.of_settings.borrow_mut().clear();
        }
        self.features.borrow_mut().retain(|package, (known, _)| *known == written(package));
    }

    pub fn features(&self, package: &Path) -> Rc<Features> {
        let mut known = self.features.borrow_mut();
        let read = || (written(package), Rc::new(Features::of(package)));
        Rc::clone(&known.entry(package.to_path_buf()).or_insert_with(read).1)
    }

    pub fn clear(&self) {
        self.known.borrow_mut().clear();
        self.of_settings.borrow_mut().clear();
        self.features.borrow_mut().clear();
    }

    /// The texts that those of `files` have in `setting` that have another one there. They are the ones of `package` with a condition that is another one.
    pub fn of<'f>(
        &self,
        (package, flags, setting): (&Path, u64, &Setting),
        files: impl Iterator<Item = &'f String>,
        is_set: &dyn Fn(&Flag) -> bool,
        now: &OverlayManager,
    ) -> Arc<SettingTexts> {
        let key = (package.to_path_buf(), flags, setting.clone());
        if let Some(texts) = self.of_settings.borrow().get(&key).and_then(Weak::upgrade) {
            return texts;
        }
        let mut known = self.known.borrow_mut();
        let mut text = |file: &String| {
            let open = || now.get(file).map(|open| open.text.as_str());
            known.entry(file.clone()).or_insert_with(|| Known::new(file, open())).text_in(setting, is_set)
        };
        let texts = Arc::new(files.filter_map(|file| Some((file.clone(), text(file)?))).collect::<SettingTexts>());
        self.of_settings.borrow_mut().insert(key, Arc::downgrade(&texts));
        texts
    }
}

#[cfg(test)]
mod tests {
    use super::super::conditions::conditions_in;
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_text_is_read_again_when_it_is_another_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs").to_string_lossy().into_owned();
        let off = |_: &Flag| false;
        let with = |text: &str| Setting::default().with(&BTreeSet::from([conditions_in(&format!("#[cfg({text})]")).pop_first().unwrap()]), &off).unwrap();
        let (texts, mut open) = (ConditionalTexts::default(), OverlayManager::new());
        let of = |open: &OverlayManager, setting: &str| {
            texts.begin(open);
            texts.of((dir.path(), 0, &with(setting)), [&file].into_iter(), &off, open).get(&file).cloned()
        };
        let told = |open: &OverlayManager| of(open, "windows").map(|text| text.to_string());
        assert_eq!(told(&open), None);
        std::fs::write(&file, "#[cfg(windows)] fn a() {}\n").unwrap();
        assert_eq!(told(&open).as_deref(), Some("#[cfg(*      )] fn a() {}\n"));
        std::fs::write(&file, "#[cfg(windows)] fn other() {}\n").unwrap();
        assert_eq!(told(&open).as_deref(), Some("#[cfg(*      )] fn other() {}\n"));
        open.open_document("", &file, 1, "#[cfg(windows)] fn b() {}".to_string());
        assert_eq!(told(&open).as_deref(), Some("#[cfg(*      )] fn b() {}"));
        // Another setting that has nothing else there has the same text.
        let (one, other) = (of(&open, "windows").unwrap(), of(&open, "all(windows, loom)").unwrap());
        assert!(Arc::ptr_eq(&one, &other));
        open.close(&file);
        assert_eq!(told(&open).as_deref(), Some("#[cfg(*      )] fn other() {}\n"));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(told(&open), None);
    }
}
