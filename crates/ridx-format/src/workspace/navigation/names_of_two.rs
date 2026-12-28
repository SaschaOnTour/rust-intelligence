/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A type, a function and a macro can have one name in a module, and `use life::Life;` brings all of them. When one gets another name, the `use` gets it too and
//! has to find the others under it.

use super::renamed_together::Other;
use super::*;
use crate::format::{RefEntry, Written};
use crate::workspace::root_items::{is_item_of_module, Namespace};
use crate::workspace::RenameRefusal;

/// How a message calls an item of this kind.
fn word_for(kind: DefKind) -> &'static str {
    match kind {
        DefKind::Mod => "the module",
        DefKind::Fn => "the function",
        DefKind::Macro => "the macro",
        DefKind::Const | DefKind::Static => "the constant",
        _ => "the type",
    }
}

/// Whether items of these kinds can have one name in a module.
pub(super) fn are_apart(one: DefKind, other: DefKind) -> bool {
    is_item_of_module(one) && is_item_of_module(other) && Namespace::of(one) != Namespace::of(other)
}

impl WorkspaceIndex {
    /// Whether there is another item with the name of `def`, here or in a dependency, that one `use` can bring together with it.
    pub(super) fn has_namesake_apart(&self, def: &ResolvedDefinition<'_>) -> bool {
        is_item_of_module(def.kind) && self.exact_symbols_by_name(def.name).iter().any(|symbol| are_apart(def.kind, symbol.kind))
    }

    /// Whether the file that has `brought`, a name in a `use`, uses its target by the name that this brings in: with no path in front.
    fn is_used_through(&self, (idx, fid): (usize, u32), brought: &RefEntry) -> bool {
        let reader = &self.readers[idx];
        // An exported macro has a path in the root of its crate and one in its module.
        let place = |r: &RefEntry| (r.target_line(), r.target_file_offset());
        let is_target = |r: &RefEntry| r.kind == brought.kind && (r.target_path_offset() == brought.target_path_offset() || r.target_line() > 0 && place(r) == place(brought));
        let is_it = |r: &&RefEntry| is_target(r) && r.span().start_line() != brought.span().start_line() && r.written() != Written::Unknown;
        let mut uses = reader.references_in_file(fid).iter().filter(is_it).peekable();
        let Some(text) = uses.peek().and_then(|_| self.read_source_file(&self.path_of_file(idx, reader.get_file(fid)).to_string_lossy())) else { return false };
        let lines: Vec<&str> = text.lines().collect();
        uses.any(|r| {
            let line = lines.get(r.span().start_line() as usize - 1).copied().unwrap_or_default();
            let before: String = line.chars().take(r.span().start_col() as usize - 1).collect();
            !before.trim_end().ends_with("::")
        })
    }

    /// What else the names at `refs`, the uses of `def`, stand for. A module takes its files along, so with one of another kind it cannot be renamed.
    pub(super) fn brought_with<'a>(&'a self, def: &ResolvedDefinition<'a>, refs: &[WorkspaceReference<'a>]) -> Result<Vec<Other<'a>>, RenameRefusal> {
        let mut others: Vec<Other<'a>> = Vec::new();
        for r in refs.iter().filter(|r| !r.is_macro_expansion && r.written != Written::OtherName) {
            let (line, col) = (r.span.start_line(), r.span.start_col());
            let readers = r.unit_key.map(|unit| self.readers_for_unit_fast(unit)).unwrap_or_default();
            for &idx in readers.iter() {
                let reader = &self.readers[idx];
                let Some(fid) = reader.find_file_id(r.file) else { continue };
                let there = reader.references_at_start(fid, line, col).iter();
                for entry in there.filter(|entry| !entry.is_macro_expansion() && entry.written() == Written::Name && are_apart(def.kind, DefKind::from(entry.kind))) {
                    let other = self.finalize_reader_resolution(idx, reader.resolve_ref_definition(entry));
                    let is_module = def.kind == DefKind::Mod || other.kind == DefKind::Mod;
                    if is_module || other.reader_idx.is_none_or(|of| self.is_reader_external(of)) {
                        // `use crate::render;` for the function brings the module `render` too, and nothing needs that.
                        if !self.is_used_through((idx, fid), entry) {
                            continue;
                        }
                        let file = r.resolved_path().display().to_string();
                        let other = format!("{} {}", word_for(other.kind), self.full_path(&other));
                        return Err(RenameRefusal::NameOfTwo { name: def.name.to_string(), file, line, other });
                    }
                    if !others.iter().any(|(known, ..)| self.is_same_declaration(known, &other)) {
                        others.push((other, r.resolved_path(), line));
                    }
                }
            }
        }
        Ok(others)
    }
}
