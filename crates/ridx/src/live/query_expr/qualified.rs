/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The method of a concrete receiver at a qualified call.

use super::*;
use ridx_syntax::name_res::ImplTargetKey;
use ridx_syntax::ty_infer::FrozenTyArena;

impl Body<'_> {
    /// Resolve a qualified method call using the concrete Self inferred for the path.
    pub(super) fn concrete(&self, table: &mut InferenceTable) -> Option<GlobalDefId> {
        let (st, defs, res) = (self.parsed.tree(), &self.entry.local_defs, &self.entry.file_res);
        let at = self.at as usize;
        let path = st.ancestors(st.covering(at)).find(|&n| st.kind(n) == K::PathExpr)?;
        let call = st.parent(path).filter(|&n| st.kind(n) == K::CallExpr)?;
        st.children(st.child(call, K::ArgList)?).next()?;
        let name = st.tokens.get(token_at(&st.tokens, self.at)?)?.text(st.src).trim_start_matches("r#");
        let method = self.function()?;
        let meta = defs.trait_of_assoc_fn(method, st, res, &self.db).or_else(|| self.db.trait_of_assoc_fn(method))?;
        let arena = &self.entry.arena;
        let InferTyKind::FnDef { args, .. } = arena.kind(self.type_of(&st.range(path))?) else { return None };
        let receiver = *arena.slice(args).first()?;
        let step = concrete_type(arena, receiver, &mut table.arena, 0)?;
        let target = match table.arena.kind(step) {
            InferTyKind::Adt { def, .. } => ImplTargetKey::Adt(def),
            InferTyKind::Prim(p) => ImplTargetKey::Prim(p),
            InferTyKind::Ref { is_mut, .. } => ImplTargetKey::Ref { is_mut },
            _ => return None,
        };
        let mut found = Vec::new();
        defs.trait_impl_method_cands(target, meta.trait_def, name, step, st, res, &self.db, table, &mut found);
        self.db.trait_impl_method_cands(target, meta.trait_def, name, step, &mut table.arena, &mut table.vars, &mut found);
        if found.is_empty() {
            let key = ImplTargetKey::Param;
            defs.trait_impl_method_cands(key, meta.trait_def, name, step, st, res, &self.db, table, &mut found);
            self.db.trait_impl_method_cands(key, meta.trait_def, name, step, &mut table.arena, &mut table.vars, &mut found);
            found.retain(|cand| cand.container_generics == 1 && self.db.check_blanket_method_bounds(cand, &[step], &mut table.arena, &mut table.vars));
        }
        // Two substitutions may pick different overrides, including the default on the trait.
        let first = found.first()?.method_def;
        (first != meta.trait_fn_def && found.iter().all(|c| c.method_def == first)).then_some(first)
    }
}

/// Copy concrete Self into the scratch arena. The ids of primitive types are common to both.
fn concrete_type(from: &FrozenTyArena, ty: InferTyId, to: &mut InferTyArena, depth: usize) -> Option<InferTyId> {
    if depth >= 24 {
        return None;
    }
    match from.kind(ty) {
        InferTyKind::Prim(_) => Some(ty),
        InferTyKind::Adt { def, args } => {
            let args = from.slice(args).iter().map(|&arg| concrete_type(from, arg, to, depth + 1)).collect::<Option<Vec<_>>>()?;
            Some(to.mk_adt(def, &args))
        }
        InferTyKind::Ref { is_mut, inner } => {
            let inner = concrete_type(from, inner, to, depth + 1)?;
            Some(to.mk_ref(is_mut, inner))
        }
        _ => None,
    }
}
