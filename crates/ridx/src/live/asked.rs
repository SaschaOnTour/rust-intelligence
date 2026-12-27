/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The crates of the index that questions lead to. At first the live layer reads the crate that is asked about, those that it names itself and
//! the standard library. A type of another crate can come from a function of one of these (`args::parse()` gives an `args_builder::Command`), and
//! only then its methods are looked for: such a crate is noted, read after the answer, and the question is asked again. So is a file whose declarations are
//! to be [read again](super::read_anew).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use ridx_format::WorkspaceIndex;
use ridx_syntax::name_res::{CrateId, ExtScopeCache, FileId, GlobalDefId};
use ridx_syntax::ty_infer::LocalCstDefs;

use super::changed_texts::ChangedText;
use super::query_state::LiveEngine;
use super::v5_db::{LiveState, RidxV5ItemDb};

/// What questions led to that was not read yet.
#[derive(Default)]
pub(crate) struct Asked {
    crates: Mutex<BTreeSet<usize>>,
    texts: Mutex<BTreeSet<(CrateId, FileId)>>,
    /// The texts that were read again, for the maps that there are.
    pub(super) anew: BTreeMap<(CrateId, FileId), ChangedText>,
}

impl LiveState {
    /// Notes a question about the crate of `def`. When that was not read yet, what the index says of it is missing in the answer.
    #[inline]
    pub(super) fn asks(&self, def: GlobalDefId) {
        let krate = def.krate.0 as usize;
        if self.shard_loaded.get(krate) == Some(&false) {
            self.asked.crates.lock().unwrap_or_else(PoisonError::into_inner).insert(krate);
        }
    }

    /// Notes that the declarations of `file` in the crate `krate` are to be read again.
    pub(super) fn asks_text(&self, krate: CrateId, file: FileId) {
        self.asked.texts.lock().unwrap_or_else(PoisonError::into_inner).insert((krate, file));
    }
}

impl LiveEngine {
    /// Reads the crates and texts that were asked about without having been read. Returns whether there are any: what was asked has to be asked again.
    pub(super) fn read_asked(&mut self, ws: &WorkspaceIndex) -> bool {
        let texts = std::mem::take(self.state.asked.texts.get_mut().unwrap_or_else(PoisonError::into_inner));
        for &(krate, file) in &texts {
            let changed = self.state.changed_texts.get(&(krate, file)).map(|text| Arc::clone(&text.parsed));
            let text = changed.unwrap_or_else(|| self.indexed(file, None));
            self.state.asked.anew.insert((krate, file), ChangedText::whole(text));
        }
        let asked = std::mem::take(self.state.asked.crates.get_mut().unwrap_or_else(PoisonError::into_inner));
        let new: Vec<usize> = asked.into_iter().filter(|&krate| !self.state.shard_loaded[krate]).collect();
        if new.is_empty() {
            if !texts.is_empty() {
                self.forget_fns(|_| true);
            }
            return !texts.is_empty();
        }
        let read = RidxV5ItemDb::view_mut(ws, &mut self.src, &mut self.state).materialize_shard_batch(new, &mut self.loaded_dirs, &mut self.src_loaded);
        self.pending_method_shards.extend_from_slice(&read);
        // What their tables lead to is no question.
        self.state.asked = Asked::default();
        self.shared_ext_cache = ExtScopeCache::new();
        self.shared_macro_defs = LocalCstDefs::new();
        // The names in what an edited text declares were looked up without them.
        self.state.changed_texts.values_mut().for_each(|text| *text = ChangedText::new(Arc::clone(&text.parsed)));
        self.aside.clear();
        self.forget_fns(|_| true);
        true
    }
}
