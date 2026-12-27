/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that can declare a module: `mod.rs` and the root of a crate for what is beside them, `made.rs` for the folder `made`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ridx_format::WorkspaceIndex;

use super::new_files::{folder_of_target, Open};
use super::parsed::CachedParsed;
use super::query_state::LiveEngine;

/// The files of a folder that declare modules beside them.
const PARENTS: [&str; 3] = ["mod.rs", "lib.rs", "main.rs"];

/// The files that can declare the modules of a folder, with their texts.
pub(super) type InFolder = Arc<[(PathBuf, Arc<String>)]>;

/// A file that can declare modules: its text as it was indexed, and as it is now.
#[derive(Clone)]
pub(super) struct Parent {
    pub(super) is_indexed: bool,
    pub(super) indexed: Arc<CachedParsed>,
    pub(super) now: Arc<CachedParsed>,
}

/// The Rust files in `folder`.
pub(super) fn sources_in(folder: &Path) -> Vec<PathBuf> {
    let inside = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    inside.filter(|path| path.extension().is_some_and(|extension| extension == "rs")).collect()
}

impl LiveEngine {
    /// Those of [these](Self::parents_in) that are there, with their texts.
    pub(super) fn known_parents_in(&mut self, folder: &Path, open: Open<'_>) -> InFolder {
        if let Some(known) = self.together.folders.get(folder) {
            return Arc::clone(known);
        }
        let with_text = |parent: PathBuf| self.text_now(&parent, open).map(|text| (parent, text));
        let parents: InFolder = self.parents_in(folder).into_iter().filter_map(with_text).collect();
        if self.together.is_setting {
            self.together.folders.insert(folder.to_path_buf(), Arc::clone(&parents));
        }
        parents
    }

    /// The files that can declare the modules of `folder`, as they can be called.
    fn parents_in(&self, folder: &Path) -> Vec<PathBuf> {
        let beside = folder.file_name().map(|name| folder.with_file_name(format!("{}.rs", name.to_string_lossy())));
        let mut parents: Vec<PathBuf> = PARENTS.iter().map(|parent| folder.join(parent)).chain(beside).collect();
        if folder_of_target(&folder.join(PARENTS[2])) == Some(folder) {
            parents.extend(if self.together.is_setting { self.settings.shared.sources_in(folder).to_vec() } else { sources_in(folder) });
        }
        parents
    }

    /// The file `path` with the text `text` as one that can declare modules. While the engine is in a setting no text changes.
    pub(super) fn parent(&mut self, ws: &WorkspaceIndex, path: &Path, text: &Arc<String>, open: Open<'_>) -> Option<Parent> {
        if let Some(known) = self.together.parents.get(path) {
            return Some(known.clone());
        }
        let (is_indexed, id) = (self.is_in_index(ws, path), self.ensure_file_id(ws, path, path, open.0, open.1, None)?);
        if !is_indexed {
            self.mark_new(id);
        }
        let indexed = self.indexed(id, None);
        let now = if indexed.src == *text { Arc::clone(&indexed) } else { self.changed_text(id, text) };
        let found = Parent { is_indexed, indexed, now };
        if self.together.is_setting {
            self.together.parents.insert(path.to_path_buf(), found.clone());
        }
        Some(found)
    }
}
