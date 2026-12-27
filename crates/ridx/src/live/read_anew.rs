/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Types of declarations that have the text which was indexed, and are other types all the same. In a [setting](super::settings) `sys::Handle` can be a struct
//! of another module than the one that was compiled, which the index has in the type of a field `handle: sys::Handle`. Where that one is not in the crate the
//! declaration is read again, from the text.

use ridx_syntax::name_res::{GlobalDefId, ItemDb};
use ridx_syntax::ty_infer::{InferTyArena, InferTyId, InferTyKind, TextItems, TySliceRange};

use super::changed_texts::MAX_HOPS;
use super::v5_db::RidxV5ItemDb;

impl RidxV5ItemDb<'_> {
    /// Whether one of `types`, which the index has, leads to something that the crate does not have in the setting.
    pub(super) fn leads_away(&self, types: &[InferTyId], arena: &InferTyArena) -> bool {
        self.there.is_some() && types.iter().any(|&ty| self.has_gone(ty, arena))
    }

    fn has_gone(&self, ty: InferTyId, arena: &InferTyArena) -> bool {
        let any = |types: TySliceRange| arena.slice(types).iter().any(|&ty| self.has_gone(ty, arena));
        match arena.kind(ty) {
            InferTyKind::Adt { def, args } | InferTyKind::FnDef { def, args } | InferTyKind::Dyn { principal: def, args } | InferTyKind::Opaque { def, args } => {
                self.is_gone(def) || any(args)
            }
            InferTyKind::Alias { trait_def, self_ty, args, .. } => self.is_gone(trait_def) || self.has_gone(self_ty, arena) || any(args),
            InferTyKind::Ref { inner, .. } | InferTyKind::Ptr { inner, .. } | InferTyKind::Slice(inner) | InferTyKind::Array { elem: inner, .. } => self.has_gone(inner, arena),
            InferTyKind::Tuple(types) | InferTyKind::FnPtr { sig: types } => any(types),
            _ => false,
        }
    }

    /// Whether the crate has nothing of `def`: the file of it is that of no module any more, or a condition leaves it out there and nothing else has its number.
    fn is_gone(&self, def: GlobalDefId) -> bool {
        let Some((snapshot, new_tree, map)) = self.within.filter(|(_, _, map)| map.krate == def.krate) else { return false };
        let file = self.def_file(def);
        let has_it = |tree: &ridx_syntax::name_res::ModuleTree| tree.modules_for_file(file).next().is_some();
        let is_left_out = || new_tree.is_some_and(|tree| !has_it(tree)) && has_it(&snapshot.mod_tree);
        file.is_some() && (is_left_out() || !self.is_there(def) && !map.items.iter().any(|item| item.index_def == def))
    }

    /// What `ask` gets from the text that declares `def`, which has all that the setting has. A text that was not read yet is read after the answer, and the
    /// question is asked again.
    pub(super) fn read_anew<R>(&self, def: GlobalDefId, ask: impl FnOnce(TextItems<'_>) -> Option<R>) -> Option<R> {
        let (krate, file) = (def.krate, self.def_file(def));
        if self.hops >= MAX_HOPS || self.within.is_none_or(|(_, _, map)| map.krate != krate) {
            return None;
        }
        match self.asked.anew.get(&(krate, file)) {
            Some(text) => self.ask(text, ask),
            None => {
                self.asks_text(krate, file);
                None
            }
        }
    }
}
