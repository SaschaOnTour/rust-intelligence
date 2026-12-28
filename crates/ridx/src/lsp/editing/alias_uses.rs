/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The uses of the item behind a name that a `use … as` gives. An `extern crate a as b;` gives a crate one: there the index has nothing at the `a`, and at
//! the `b` a definition without uses.

use super::alias_names::{Import, Parsed, Text};
use crate::lsp::protocol::PositionConverter;
use crate::overlay::OverlayManager;
use ridx_format::{raw_names, DefKind, WorkspaceIndex, WorkspaceReference};
use std::ops::Range;

/// The uses of the crate that such a line in `asked` gives the name `word`: as one of the places tells them that have the name, and where the line has the name.
/// None of another name, and of one that the index has something for.
fn uses_of_crate<'w>(
    ws: &'w WorkspaceIndex,
    asked: &Text,
    word: &Range<usize>,
    (ov, conv): (&OverlayManager, &mut PositionConverter),
) -> Option<(usize, Vec<WorkspaceReference<'w>>)> {
    if !asked.text.contains("extern") {
        return None;
    }
    let (parsed, name) = (Parsed::new(asked), asked.plain(word));
    let is_known = || ws.is_known_at(&ws.resolved_reader_file_ids(&asked.file), asked.place_of(word.start), name);
    let closest = || if is_known() || !parsed.path_before(word.start).is_empty() { Vec::new() } else { parsed.closest_imports(name, word.start) };
    let line = parsed.imports.iter().find(|import| import.is_crate && import.leaf.alias.as_ref() == Some(word));
    let line = &line.or_else(|| closest().into_iter().find(|import| import.is_crate))?.leaf;
    let start = line.alias.as_ref()?.start;
    for (file, line, col) in ws.crate_by_other_names(&asked.file, asked.plain(&line.path[0])) {
        let Some(text) = Text::of(&file.to_string_lossy(), ov, conv) else { continue };
        let there = text.byte_at(line, col).and_then(|byte| raw_names::token_at(&text.text, byte));
        if there.is_some_and(|there| text.plain(&there) == name) {
            return Some((start, ws.references_of_name_at(&text.file, line, col)));
        }
    }
    Some((start, Vec::new()))
}

/// Whether `uses` are those of a crate. An `extern crate … as` without uses has none.
pub(super) fn is_about_crate(ws: &WorkspaceIndex, uses: &[WorkspaceReference<'_>]) -> bool {
    uses.first().is_none_or(|r| {
        let named = ws.find_definition_at(&r.resolved_path().to_string_lossy(), r.span.start_line(), r.span.start_col());
        named.is_some_and(|def| def.kind == DefKind::ExternCrate || ws.is_crate_root(&def))
    })
}

/// The place of the name `word` or of what gives it, and the uses of its item. None of an item's own name.
pub(super) fn uses_of<'w>(
    ws: &'w WorkspaceIndex,
    asked: &Text,
    word: &Range<usize>,
    texts: (&OverlayManager, &mut PositionConverter),
) -> Option<(usize, Vec<WorkspaceReference<'w>>)> {
    if let Some(found) = uses_of_crate(ws, asked, word, texts) {
        return Some(found);
    }
    let (line, col) = asked.place_of(word.start);
    if ws.named_itself_at(&asked.file, line, col).is_some() {
        return None;
    }
    match ws.has_another_name_at(&asked.file, line, col) {
        true => Some((word.start, ws.references_of_name_at(&asked.file, line, col))),
        false => given_to(ws, asked, word),
    }
}

/// What the text has the name `word` from, where the index does not know it: behind `as`, in the body of a macro, in code that a `#[cfg]`
/// leaves out. The place of the name in the `use`, and the uses of its item.
fn given_to<'w>(ws: &'w WorkspaceIndex, asked: &Text, word: &Range<usize>) -> Option<(usize, Vec<WorkspaceReference<'w>>)> {
    let (parsed, name) = (Parsed::new(asked), asked.plain(word));
    let imports = match parsed.imports.iter().find(|import| import.leaf.alias.as_ref() == Some(word)) {
        Some(import) => vec![import],
        None if ws.is_known_at(&ws.resolved_reader_file_ids(&asked.file), asked.place_of(word.start), name) => return None,
        None => {
            let path = parsed.path_before(word.start);
            let words: Vec<&str> = path.iter().filter_map(|&start| Some(&asked.text[raw_names::token_at(&asked.text, start)?])).collect();
            let module = match words.as_slice() {
                [] => None,
                ["self"] => parsed.scopes_around(word.start).last().map(|&(module, _)| module),
                ["crate"] if ws.module_paths_of_file(&asked.file).iter().any(|(path, _)| !path.contains("::")) => Some(0),
                _ => return None,
            };
            let is_there = |import: &&Import| Some(import.scope) == module && import.name().is_some_and(|own| asked.plain(own) == name);
            if module.is_none() {
                parsed.closest_imports(name, word.start)
            } else {
                parsed.imports.iter().filter(is_there).collect()
            }
        }
    };
    imports.into_iter().find_map(|import| {
        let item = import.leaf.path.last()?.start;
        let (line, col) = asked.place_of(item);
        let is_given = import.leaf.alias.is_some() || ws.has_another_name_at(&asked.file, line, col);
        let uses = if is_given { ws.references_of_name_at(&asked.file, line, col) } else { Vec::new() };
        (!uses.is_empty()).then(|| (import.leaf.alias.as_ref().map_or(item, |alias| alias.start), uses))
    })
}
