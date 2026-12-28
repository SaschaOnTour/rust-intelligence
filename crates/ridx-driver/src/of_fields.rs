/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The fields that macros read into variables: `path` for `#[error("no file {path}")]`. The sources have no variable there, and a name in the string is the field.

use super::*;
use ridx_format::raw_names;
use rustc_lexer::FrontmatterAllowed;
use rustc_metadata::creader::{CStore, LoadedMacro};
use rustc_span::{BytePos, ExpnKind, Ident, Symbol};

impl HirVisitor<'_> {
    /// Remembers the field `did` of the type `of`, declared at `span`. That of a type which a macro makes, `FileBuilder`, is another one at the same place.
    pub(crate) fn note_field(&mut self, did: DefId, of: DefId, span: Span) {
        let sources = self.tcx.sess.source_map();
        let is_written = |name: &Span| sources.span_to_snippet(*name).is_ok_and(|text| raw_names::is_token_of(&text, self.tcx.item_name(of).as_str()));
        if self.tcx.def_ident_span(of).filter(is_written).is_some() {
            self.fields.insert((span.lo(), span.ctxt()), did);
        }
    }

    /// Remembers that the pattern `pat`, which a macro wrote, reads the field `did` into a variable of its name.
    pub(crate) fn note_variable_of_field(&mut self, pat: &hir::Pat<'_>, did: DefId) {
        let hir::PatKind::Binding(_, id, name, _) = pat.kind else { return };
        let is_made = self.in_derived_impl || name.span.from_expansion() && !self.is_in_macro(name.span);
        if is_made && name.name == self.tcx.item_name(did) {
            self.of_fields.insert(id, did);
        }
    }

    /// `res`, or the field for a variable that a macro reads it into, or declares where the field is. It has `path` in one for `#[error("no file {path}")]`, and
    /// the sources have none.
    pub(crate) fn field_or(&self, res: Res) -> Res {
        let Res::Local(id) = res else { return res };
        let name = self.tcx.hir_ident(id);
        let there = || self.fields.get(&(name.span.lo(), name.span.ctxt())).filter(|&&field| self.tcx.item_name(field) == name.name);
        self.of_fields.get(&id).or_else(there).map_or(res, |&field| Res::Def(hir::def::DefKind::Field, field))
    }

    /// Records the uses of the field `did` in the format strings of the attributes that its struct or its variant has. The macro of `snafu` reads the names there,
    /// and what it makes of them is where it is called, as the variable at `span`.
    pub(crate) fn note_in_attributes(&mut self, did: DefId, span: Span) {
        let expansion = span.ctxt().outer_expn_data();
        let (Some(of), ExpnKind::Macro(..), Some(macro_id)) = (self.tcx.parent(did).as_local(), expansion.kind, expansion.macro_def_id) else { return };
        if !self.in_attributes.insert((did, macro_id)) {
            return;
        }
        let read = self.attributes_of(macro_id);
        let (id, name) = (self.tcx.local_def_id_to_hir_id(of), self.tcx.item_name(did));
        let (mut own, mut docs) = (Vec::new(), Vec::new());
        for attribute in self.tcx.hir_attrs(id) {
            match attribute {
                rustc_attr_ir::Attribute::DeriveHelper(item) | rustc_attr_ir::Attribute::Tool(item) if item.path.segments.first().is_some_and(|first| read.contains(first)) => {
                    own.extend(self.arguments_in(item.span, name))
                }
                rustc_attr_ir::Attribute::Parsed(rustc_attr_ir::AttributeKind::DocComment { span, .. }) => docs.extend(self.arguments_in(*span, name)),
                _ => {}
            }
        }
        // Where the attributes say nothing the comment does.
        for place in if own.is_empty() { docs } else { own } {
            self.add_ref_at(Ident::new(name, place), Res::Def(hir::def::DefKind::Field, did), false);
        }
    }

    /// The names of the attributes that the derive `of` reads.
    fn attributes_of(&self, of: DefId) -> Vec<Symbol> {
        if of.is_local() {
            return Vec::new();
        }
        match CStore::from_tcx(self.tcx).load_macro_untracked(self.tcx, of) {
            LoadedMacro::ProcMacro(extension) => extension.helper_attrs,
            LoadedMacro::MacroDef { .. } => Vec::new(),
        }
    }

    /// The places of `name` in the format strings that the sources have at `span`.
    fn arguments_in(&self, span: Span, name: Symbol) -> Vec<Span> {
        let text = self.tcx.sess.source_map().span_to_snippet(span).unwrap_or_default();
        let (mut start, mut found) = (0, Vec::new());
        for token in rustc_lexer::tokenize(&text, FrontmatterAllowed::No).filter(|_| !span.from_expansion()) {
            let literal = start..start + token.len as usize;
            start = literal.end;
            let at = |byte: usize| span.lo() + BytePos((literal.start + byte) as u32);
            let places = crate::in_literals::arguments(&text[literal.clone()], name.as_str()).into_iter();
            found.extend(places.map(|place| Span::new(at(place.start), at(place.end), span.ctxt(), None)));
        }
        found
    }
}
