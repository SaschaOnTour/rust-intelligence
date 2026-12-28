/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that macros make of others: `#[derive(Builder)]` on `Channel` declares `ChannelBuilder`, and `#[derive(EnumIs)]` makes `is_red` of the variant `Red`. The
//! sources have such a name only where it is used. A rename changes these uses too, for the macro writes another name after it.

mod forms;
mod given;
mod left;
mod readings;

use super::found::{documents_of, starts, Found};
use super::givers::place_in;
use super::places::{byte_of_col, Place};
use super::typed::{is_item, name_of};
use super::uses::uri_of;
use super::{about, byte_at, edited, Files, IndexView, World};
use crate::lsp::editing::{handle_rename, rename_uses_of_made};
use crate::lsp::error::{LspError, LspResult};
use crate::lsp::position_converter::{Moved, OnDisk, PositionConverter};
use crate::lsp::protocol::uri_to_path;
use crate::overlay::{DocumentOverlay, OverlayManager};
use readings::{Made, Marks};
use ridx_format::{raw_names, RenameRefusal, ResolvedDefinition, WorkspaceIndex};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// A file as it was indexed.
struct Indexed {
    text: String,
    /// Where its lines start.
    lines: Vec<usize>,
    /// What it is now, when that is another text.
    moved: Option<Arc<Moved>>,
}

impl Indexed {
    /// None when ridx does not have the text that was indexed. `files`: the open ones with another text.
    fn of(ws: &WorkspaceIndex, file: &str, files: &Files, conv: &mut PositionConverter) -> Option<Self> {
        let on_disk = |moved: &Arc<Moved>| OnDisk::Moved(moved.clone());
        let moved = match files.get(file).map_or_else(|| conv.on_disk(ws, file), on_disk) {
            OnDisk::Moved(moved) => Some(moved),
            OnDisk::Indexed => None,
            OnDisk::Unknown => return None,
        };
        let text = moved.as_ref().map(|moved| moved.indexed.clone()).or_else(|| ws.read_source_file(file))?;
        let lines = std::iter::once(0).chain(text.match_indices('\n').map(|(end, _)| end + 1)).collect();
        Some(Self { text, lines, moved })
    }

    /// The byte at a line and a column in characters, both from 1.
    fn byte(&self, line: u32, col: u32) -> Option<usize> {
        let start = *self.lines.get((line as usize).checked_sub(1)?)?;
        Some(start + byte_of_col(self.text[start..].lines().next().unwrap_or_default(), col))
    }

    /// Where the text at the bytes `span` of one line is now.
    fn now(&self, span: Range<usize>) -> Option<Place> {
        let span = (place_in(&self.text, span.start), place_in(&self.text, span.end));
        self.moved.as_ref().map_or(Some(span), |moved| moved.found(span)).map(|(start, _)| start)
    }

    /// Where the names were that the edits `edits` of the file at `uri` change.
    fn renamed(&self, (uri, edits): (&str, &Value)) -> HashSet<usize> {
        let mut changed = HashSet::new();
        starts(edits, uri, &mut changed);
        let before = |at: Place| self.moved.as_ref().map_or(Some(at), |moved| Some(moved.name_before(at)?.0));
        changed.into_iter().filter_map(|(_, at)| Some(byte_at(&self.text, before(at)?))).collect()
    }

    /// Where the name at the byte `at` is now.
    fn name_now(&self, at: usize) -> Option<Place> {
        self.now(raw_names::token_at(&self.text, at)?)
    }
}

/// What a rename changes with a name in a file.
#[derive(Default)]
struct With<'a> {
    /// The items that macros make of it, each with its new name.
    made: Vec<(ResolvedDefinition<'a>, String)>,
    /// Where it is that of a parameter for which a macro declares an item, in bytes.
    parameters: Vec<usize>,
}

/// Refuses a rename of `def` when a macro writes its name, as `#[derive(Draw)]` does with those of the trait and its items: it writes them after that too. Those in
/// the body of a `macro_rules!` of the workspace are renamed there. `answer`: that to the rename, which can change the code that a derive of the workspace writes, too.
pub(super) fn check_not_written(ws: &WorkspaceIndex, def: &ResolvedDefinition<'_>, answer: &Value, (files, conv): (&Files, &mut PositionConverter)) -> LspResult<()> {
    let name = def.name.rsplit("::").next().unwrap_or(def.name);
    let places = ws.written_by_macros(def);
    if places.is_empty() {
        return Ok(());
    }
    let changed: Vec<(String, (&str, &Value))> = documents_of(answer).into_iter().map(|one| (uri_to_path(one.0), one)).collect();
    let macros: HashSet<String> = changed.iter().filter_map(|(file, _)| ws.crate_of_procedural_macros(Path::new(file))).collect();
    let mut is_left = |of: &str| {
        ws.files_of_procedural_macros(of).into_iter().any(|(path, source)| {
            let file = name_of(&path);
            let edits = changed.iter().filter(|(name, _)| *name == file).map(|(_, edits)| *edits);
            let renamed = Indexed::of(ws, &file, files, conv).map(|indexed| edits.flat_map(|edits| indexed.renamed(edits)).collect()).unwrap_or_default();
            left::is_in_strings(&source, name) || left::is_left_in_quotes(&source, (def.kind, name), &renamed, ws.quoted_places(def, &source).as_deref())
        })
    };
    let macros: HashSet<String> = macros.into_iter().filter(|of| !is_left(of)).collect();
    for alike in places.chunk_by(|(one, ..), (other, ..)| one == other) {
        let file = name_of(&alike[0].0);
        let Some(indexed) = Indexed::of(ws, &file, files, conv) else { continue };
        let tree = ridx_syntax::parse(&indexed.text);
        let renamed: HashSet<usize> = changed.iter().filter(|(name, _)| *name == file).flat_map(|(_, edits)| indexed.renamed(*edits)).collect();
        // The code of the macro has the new name after the rename.
        let is_renamed = |at: usize| {
            !macros.is_empty()
                && given::macros_at(&tree, at).into_iter().any(|name| {
                    let (line, col) = super::visibilities::line_and_col(&indexed.text, name);
                    ws.crates_of_macros_at(&file, line + 1, col).iter().any(|of| macros.contains(of))
                })
        };
        let written = alike.iter().filter_map(|&(_, line, col)| indexed.byte(line, col)).filter(|&at| !given::is_given(&tree, at, &renamed) && !is_renamed(at));
        // The macro can be gone from the text by now.
        if let Some((line, _)) = written.filter_map(|at| indexed.now(tree.tokens.iter().find(|token| token.range().contains(&at))?.range())).next() {
            return Err(LspError::request_failed(RenameRefusal::MadeByMacro { name: name.to_string(), file, line: line + 1 }.message()));
        }
    }
    Ok(())
}

/// What the rename with the answer `answer` is about, by the places that it changes: it can be asked in the body of a macro.
pub(super) fn item_of<'a>(ws: &'a WorkspaceIndex, answer: &Value, (files, conv): (&Files, &mut PositionConverter)) -> Option<ResolvedDefinition<'a>> {
    documents_of(answer).into_iter().find_map(|(uri, edits)| {
        let file = uri_to_path(uri);
        let indexed = Indexed::of(ws, &file, files, conv)?;
        let places: BTreeSet<usize> = indexed.renamed((uri, edits)).into_iter().collect();
        let places = places.into_iter().map(|at| super::visibilities::line_and_col(&indexed.text, at));
        places.filter_map(|(line, col)| ws.find_definition_at(&file, line + 1, col)).find(|def| is_item(def.kind))
    })
}

impl IndexView {
    /// `answer`, that to a rename, with the edits of the uses of such names.
    pub(super) fn with_made(&mut self, msg: &Value, answer: Value, mut world: World<'_>) -> LspResult<Value> {
        let new_name = msg["params"]["newName"].as_str().unwrap_or_default().to_string();
        let (files, mut more, mut all) = (edited(world.mr, world.ov), Vec::new(), Vec::new());
        let old = old_name(&answer, &mut world).unwrap_or_default();
        let marks = Marks::of(&old);
        for (uri, edits) in documents_of(&answer) {
            let file = uri_to_path(uri);
            let Some(ws) = world.mr.find_workspace_for_path(Path::new(&file)) else { continue };
            // Nearly no file declares anything with the name in it.
            if !ws.can_have_made(&file, &old, |name| marks.are_in(name)) {
                continue;
            }
            let Some(indexed) = Indexed::of(ws, &file, &files, world.conv) else { continue };
            let with = changed_with(ws, (&file, &indexed), &indexed.renamed((uri, edits)), (&marks, new_name.trim_start_matches("r#")));
            for (def, name) in with.made {
                super::taken::generated(ws, &def, &name, world.ov)?;
                // One of its uses can be gone by now.
                let there = ws.places_of_made(&def).find_map(|place| {
                    let there = name_of(&place.resolved_path());
                    let indexed = Indexed::of(ws, &there, &files, world.conv)?;
                    let at = indexed.name_now(indexed.byte(place.span.start_line(), place.span.start_col())?)?;
                    Some((there, at))
                });
                more.extend(there.map(|(there, at)| (there, at, name, Some(def.name))));
                all.push((ws, def));
            }
            more.extend(with.parameters.into_iter().filter_map(|at| Some((file.clone(), indexed.name_now(at)?, new_name.clone(), None))));
        }
        let mut found = Found::new(msg, answer);
        let of_made = |made: &str, error: LspError| LspError::request_failed(format!("Cannot rename `{old}`: a macro makes `{made}` of it. {}", error.message));
        for (file, at, name, made) in more {
            let mut question = about(msg, &uri_of(&file, world.ov), at);
            question["params"]["newName"] = json!(name);
            let there = if let Some(made) = made {
                let world = World { mr: world.mr, ov: &mut *world.ov, conv: &mut *world.conv };
                let there = self.rename_in_texts(&question, world, &|msg, mr, ov, conv| rename_uses_of_made(msg, mr.doc_ws(msg), ov, conv), true);
                there.map_err(|error| of_made(made, error))?
            } else {
                // It is a variable to the text of its function alone.
                let mut open = OverlayManager::new();
                let text = super::alternatives::now(&file, &mut world);
                open.insert_overlay(&file, DocumentOverlay::new_with_provenance(uri_of(&file, world.ov), &file, DocumentOverlay::NOT_OPEN, text, true));
                handle_rename(&question, world.mr.doc_ws(&question), &open, world.conv)?
            };
            for (uri, edits) in documents_of(&there) {
                let file = uri_to_path(uri);
                for edit in edits.as_array().into_iter().flatten() {
                    found.add_edit(&file, &uri_of(&file, world.ov), edit["range"].clone(), edit["newText"].as_str().unwrap_or_default());
                }
            }
        }
        // Another macro can have such a name in its own code, and be the only one that has it.
        for (ws, made) in all {
            check_not_written(ws, &made, &found.value, (&files, &mut *world.conv)).map_err(|error| of_made(made.name, error))?;
        }
        Ok(found.value)
    }
}

/// The name that the edits of `answer` change, without `r#`.
fn old_name(answer: &Value, world: &mut World<'_>) -> Option<String> {
    let (uri, edits) = documents_of(answer).into_iter().find(|(_, edits)| edits.as_array().is_some_and(|edits| !edits.is_empty()))?;
    let text = super::alternatives::now(&uri_to_path(uri), world);
    let mut changed = HashSet::new();
    starts(edits, uri, &mut changed);
    let (_, first) = changed.into_iter().min_by_key(|(_, at)| *at)?;
    given::name_at(&text, byte_at(&text, first)).map(str::to_string)
}

/// What changes with the names at the bytes `renamed` of the indexed text of `file`, when they become `new_name`. `marks`: those of the name of now.
fn changed_with<'a>(ws: &'a WorkspaceIndex, (file, indexed): (&str, &Indexed), renamed: &HashSet<usize>, (marks, new_name): (&Marks, &str)) -> With<'a> {
    let mut with = With::default();
    let declared = ws.declared_in(file, &indexed.text);
    let is_one = |(def, _): &&(ResolvedDefinition<'_>, bool)| marks.are_in(def.name);
    let tree = ridx_syntax::parse(&indexed.text);
    let byte = |def: &ResolvedDefinition<'_>| indexed.byte(def.start_line, def.start_col);
    for (def, is_there) in declared.iter().filter(is_one) {
        let Some((at, input)) = byte(def).and_then(|at| Some((at, given::input_at(&tree, at)?))) else { continue };
        if *is_there {
            if !renamed.contains(&at) || !given::is_parameter(&tree, input, at) {
                continue;
            }
            with.parameters.push(at);
        }
        let inside = given::range_of(&tree, input);
        let all: HashSet<&str> = declared.iter().filter(|(other, _)| byte(other).is_some_and(|at| inside.contains(&at))).map(|(other, _)| other.name).collect();
        let near = given::names_at(&tree, input, at);
        let made = Made { name: def.name, kind: def.kind, near: &near };
        let name = readings::renamed(&made, &given::names_of(&tree, input, renamed), &all, renamed, new_name);
        with.made.extend(name.map(|name| (def.clone(), name)));
    }
    with.parameters.dedup();
    with
}
