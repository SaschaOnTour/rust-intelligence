/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names in the bodies of the macros of one file: what the one at a place stands for.

use super::in_macros::{is_in_item, is_same_file};
use super::*;
use crate::format::{RefEntry, Span};
use std::collections::HashMap;

impl WorkspaceIndex {
    /// The names in the bodies of the macros of `file` whose places `is_there` holds for, each with its reader. Also the shard of a crate that only
    /// calls such a macro has them.
    fn known_in_macros_of<'a>(&'a self, file: &str, is_there: impl Fn(Span) -> bool) -> Vec<(usize, &'a RefEntry)> {
        let mut found: Vec<(usize, &RefEntry)> = Vec::new();
        for (idx, reader) in self.readers.iter().enumerate() {
            found.extend(reader.names_in_macros().iter().filter(|entry| is_there(entry.span()) && !self.is_outdated((idx, entry.span().file_id()))).map(|entry| (idx, entry)));
        }
        if found.is_empty() {
            return found;
        }
        // Two packages can have a file of one name, and of nearly one text.
        let having = self.resolved_reader_file_ids(file);
        let Some(path) = having.first().map(|&(idx, fid)| self.path_of_file(idx, self.readers[idx].get_file(fid))) else {
            found.retain(|(idx, entry)| is_same_file(self.readers[*idx].get_file(entry.span().file_id()), file));
            return found;
        };
        let mut known = HashMap::new();
        found.retain(|(idx, entry)| {
            let there = (*idx, entry.span().file_id());
            let is_it = |path_there: PathBuf| having.contains(&there) || self.is_same_file(&path_there, &path);
            *known.entry(there).or_insert_with(|| is_it(self.path_of_file(there.0, self.readers[there.0].get_file(there.1))))
        });
        found
    }

    /// The variable, the parameter or the lifetime of the code around a macro or its call that the name in the body at this place stands for.
    pub fn declared_around_macro<'a>(&'a self, file: &str, line: u32, col: u32) -> Option<ResolvedDefinition<'a>> {
        let def = self.definition_in_macro_at(file, line, col).filter(|def| is_in_item(def.kind))?;
        let declared = self.definition_in_macro_at(&def.resolved_path().to_string_lossy(), def.start_line, def.start_col);
        declared.is_none().then_some(def)
    }

    /// Whether the name that starts at this place of `file`, in the body of a macro, stands for something in the code of a call.
    pub fn is_known_in_macro(&self, file: &str, line: u32, col: u32) -> bool {
        !self.known_in_macros_of(file, |span| (span.start_line(), span.start_col()) == (line, col)).is_empty()
    }

    /// What the name in the body of a macro at this place stands for: the first of its meanings that the workspace has, if there are several.
    pub(crate) fn definition_in_macro_at<'a>(&'a self, file: &str, line: u32, col: u32) -> Option<ResolvedDefinition<'a>> {
        let mut found = self.known_in_macros_of(file, |span| span.start_line() == line && (span.start_col()..=span.end_col()).contains(&col));
        let path = |(idx, entry): &(usize, &RefEntry)| self.readers[*idx].get_str(entry.target_path_offset());
        // On the end of one name another one can start, and a field stands before the variable that is its value.
        let is_later = |of: &(usize, &RefEntry)| (std::cmp::Reverse(of.1.span().start_col()), DefKind::from(of.1.kind) != DefKind::Field, path(of).to_string());
        found.sort_by_cached_key(is_later);
        let resolve = |&(idx, entry): &(usize, &'a RefEntry)| self.finalize_reader_resolution(idx, self.readers[idx].resolve_ref_definition(entry));
        let first = found.first().map(resolve)?;
        let is_own = |def: &ResolvedDefinition<'_>| !self.is_external_target(def.file, &def.resolved_path(), def.unit_key);
        if is_own(&first) {
            return Some(first);
        }
        Some(found.iter().skip(1).map(resolve).find(is_own).unwrap_or(first))
    }
}
