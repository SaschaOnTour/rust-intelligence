/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Renames of modules. Their files are called like them, so other lines that lead to one of these have to go along: `mod common;` of every test program, and
//! `#[path = "../tests/common/mod.rs"]` of a benchmark. The texts tell these lines, also those of programs that the index does not have.

use super::alternatives::{now, In};
use super::closed::root_of;
use super::found::{documents_of, Found};
use super::givers::place_in;
use super::names_left_out::places_of_module;
use super::places::{place, range};
use super::target::New;
use super::typed::{self, Texts};
use super::uses::uri_of;
use super::without_index::name_of;
use super::{byte_at, Files, IndexView, World};
use crate::live::LiveLocation;
use crate::lsp::editing::cargo_meta::{all_targets, manifests_above};
use crate::lsp::editing::declared_files::{has_word, named_in, Named};
use crate::lsp::editing::manifest_strings::strings;
use crate::lsp::editing::moved_files::{each_line, Followed, Line, Moved};
use crate::lsp::editing::rename_alias_mod::moves_of;
use crate::lsp::error::{LspError, LspResult};
use crate::lsp::navigation::live_db_for;
use crate::lsp::position_converter::Moved as Text;
use crate::lsp::protocol::uri_to_path;
use ridx_format::{canonicalize_best_effort, canonicalize_cached, raw_names, WorkspaceIndex};
use serde_json::{json, Value};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the files of a workspace name of others, for the time of one rename.
#[derive(Default)]
pub(super) struct Lines {
    roots: OnceCell<BTreeSet<PathBuf>>,
    named: RefCell<HashMap<PathBuf, Option<Arc<Named>>>>,
}

impl Lines {
    /// For the program with the root `root` alone.
    pub fn of_root(root: &Path) -> Self {
        Self { roots: OnceCell::from(BTreeSet::from([root.to_path_buf()])), named: RefCell::default() }
    }
}

/// The names that the client or the index has for files.
pub(super) struct Names {
    /// The open ones, by their paths without links.
    open: HashMap<PathBuf, String>,
    /// The folder of the workspace, as it is and without links.
    root: Option<(PathBuf, PathBuf)>,
}

impl Names {
    pub fn new(ws: &WorkspaceIndex, world: &World<'_>) -> Self {
        let open = world.ov.open_file_paths().into_iter().map(|file| (canonicalize_best_effort(Path::new(&file)), file)).collect();
        Self { open, root: ws.workspace_root().map(|root| (root.to_path_buf(), canonicalize_best_effort(root))) }
    }

    pub fn of(&self, file: &Path) -> String {
        let real = canonicalize_cached(file);
        let below = || self.root.as_ref().and_then(|(root, of)| Some(root.join(real.strip_prefix(of).ok()?)));
        self.open.get(&real).cloned().unwrap_or_else(|| typed::name_of(below().as_deref().unwrap_or(&real)))
    }
}

/// What a rename does to the lines that lead to files.
#[derive(Default)]
struct Checked {
    /// The names of modules, by the file without links and the byte, that have to be changed too.
    stale: BTreeSet<(PathBuf, usize)>,
    /// The modules whose files are not moved yet.
    behind: Vec<(PathBuf, String, bool)>,
    /// The new paths in strings, by the file and the byte that the string starts at.
    paths: BTreeMap<(PathBuf, usize), (Range<usize>, String)>,
    /// The lines that would lead elsewhere.
    lost: Vec<(PathBuf, usize)>,
}

impl IndexView {
    /// The names of modules that have to be changed with those that `found`, the answer to a rename, changes: their lines lead to files that it moves. `found` gets the
    /// files of a module that it does not move yet, as that of `mod common;` in the body of a macro.
    pub(super) fn others_to_follow(&self, found: &mut Found<'_>, lines: &Lines, world: &mut World<'_>) -> LspResult<BTreeSet<In>> {
        // Each time at least one file more is moved.
        for _ in 0..LIMIT {
            let checked = self.check_lines(&found.value, lines, world);
            let mut moves: Vec<Value> = Vec::new();
            for (files, new_name, is_inline) in checked.behind {
                let own = moves_of(&files, &new_name, is_inline).map_err(LspError::request_failed)?;
                moves.extend(own.into_iter().map(|(old, new)| json!({ "kind": "rename", "oldUri": old, "newUri": new })));
            }
            if moves.is_empty() {
                let place = |(file, at): (PathBuf, usize)| {
                    let file = document_of(&file, &found.value, world);
                    let at = place_in(&now(&file, world), at);
                    (file, at)
                };
                return Ok(checked.stale.into_iter().map(place).collect());
            }
            found.move_files(moves.iter().collect());
        }
        Err(LspError::request_failed("Cannot rename the module: too many modules in each other go along"))
    }

    /// Changes the paths in strings that lead to what `found` moves. It is refused when another line leads there that it leaves as it is.
    pub(super) fn follow_paths(&self, found: &mut Found<'_>, lines: &Lines, world: &mut World<'_>) -> LspResult<()> {
        let checked = self.check_lines(&found.value, lines, world);
        let left = checked.stale.iter().chain(&checked.lost).next();
        if let Some((file, at)) = left {
            let file = document_of(file, &found.value, world);
            let line = place_in(&now(&file, world), *at).0 + 1;
            return Err(LspError::request_failed(format!("Cannot rename the module: line {line} of {file} leads to its file, too")));
        }
        for ((file, _), (place, path)) in checked.paths {
            let file = document_of(&file, &found.value, world);
            let text = now(&file, world);
            found.add_edit(&file, &uri_of(&file, world.ov), range(place_in(&text, place.start), place_in(&text, place.end)), &format!("{path:?}"));
        }
        Ok(())
    }

    fn check_lines(&self, answer: &Value, lines: &Lines, world: &mut World<'_>) -> Checked {
        let (mut checked, mut moved) = (Checked::default(), Moved::default());
        for change in answer["documentChanges"].as_array().into_iter().flatten().filter(|change| change["kind"] == "rename") {
            let path = |key: &str| PathBuf::from(uri_to_path(change[key].as_str().unwrap_or_default()));
            moved.add(&path("oldUri"), &path("newUri"));
        }
        // The names behind `mod` that get another one.
        let mut names: HashMap<(PathBuf, usize), String> = HashMap::new();
        let mut edited: HashSet<(PathBuf, usize)> = HashSet::new();
        for (uri, edits) in documents_of(answer) {
            let file = uri_to_path(uri);
            let (text, file) = (now(&file, world), canonicalize_best_effort(Path::new(&file)));
            for edit in edits.as_array().into_iter().flatten() {
                let Some(start) = place(&edit["range"]["start"]).map(|at| byte_at(&text, at)) else { continue };
                edited.insert((file.clone(), start));
                let new = edit["newText"].as_str().filter(|_| is_behind_mod(&text[..start])).map(|new| new.strip_prefix("r#").unwrap_or(new).to_string());
                names.extend(new.map(|new| ((file.clone(), start), new)));
            }
        }
        let asked = documents_of(answer).first().map(|(uri, _)| uri_to_path(uri)).unwrap_or_default();
        let edited = |file: &Path, at: usize| edited.contains(&(file.to_path_buf(), at));
        let Some(ws) = world.mr.find_workspace_for_path(Path::new(&asked)).filter(|_| !moved.is_empty() || !names.is_empty()) else { return checked };
        self.each_line_now(ws, lines, world, |line| {
            let file = canonicalize_best_effort(line.by);
            match line.follow(&moved, |at| names.get(&(file.clone(), at)).cloned()) {
                Followed::Yes(paths) => {
                    for (place, path) in paths {
                        let known = checked.paths.insert((file.clone(), place.start), (place.clone(), path.clone()));
                        // A file has two names, by a link, and its path cannot be right for both.
                        checked.lost.extend(known.filter(|(_, known)| *known != path).map(|_| (file.clone(), line.at)));
                    }
                }
                Followed::Stale(at) => _ = checked.stale.insert((file, at)),
                Followed::Behind(files, name, is_inline) => checked.behind.push((files, name, is_inline)),
                Followed::No => checked.lost.push((file, line.at)),
            }
        });
        // `mods!(common);` has no such line.
        for module in ws.modules_of_files(|file| !moved.keeps(file)) {
            let file = canonicalize_best_effort(&module.resolved_path());
            if world.ov.get(&file.to_string_lossy()).is_some_and(|open| open.is_dirty()) {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let start: usize = text.split_inclusive('\n').take(module.start_line as usize - 1).map(str::len).sum();
            let at = text[start..].char_indices().nth(module.start_col as usize - 1).map_or(start, |(at, _)| start + at);
            let is_name = raw_names::token_at(&text, at).is_some_and(|name| name.start == at && raw_names::is_token_of(&text[name], module.name));
            if is_name && !is_behind_mod(&text[..at]) && !edited(&file, at) {
                checked.stale.insert((file, at));
            }
        }
        checked
    }

    /// Calls `each` with the lines that lead to files by the texts of now.
    pub(super) fn each_line_now(&self, ws: &WorkspaceIndex, lines: &Lines, world: &World<'_>, each: impl FnMut(&Line<'_>)) {
        let names = Names::new(ws, world);
        let named_of = |file: &Path| {
            let real = canonicalize_best_effort(file);
            let named = || match names.open.get(&real).and_then(|file| world.ov.get(file)) {
                Some(open) => Some(Arc::new(named_in(&open.text))),
                None => self.left_out.named(&names.of(&real)).or_else(|| Some(Arc::new(named_in(&std::fs::read_to_string(&real).ok()?)))),
            };
            lines.named.borrow_mut().entry(real.clone()).or_insert_with(named).clone()
        };
        each_line(lines.roots.get_or_init(|| roots(ws, world)).iter().cloned(), named_of, each);
    }

    /// The files that these lines lead to, each with the lines, when an open text has one that the index does not have. `files`: the open texts.
    pub(super) fn led_to_now(&self, ws: &WorkspaceIndex, files: &Files, world: &World<'_>) -> BTreeMap<String, Vec<(String, usize)>> {
        let mut found: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
        // Of a file without an index the lines that are on disk are known, as those of a module for another platform.
        let is_unsaved = |file: &str, moved: &Text| has_word(&moved.now, "mod") && std::fs::read_to_string(file).is_ok_and(|text| text != moved.now);
        let has_new = |(file, moved): (&String, &Arc<Text>)| match moved.is_unindexed {
            true => is_unsaved(file, moved),
            false => moved.changed_imports().is_some_and(|changed| changed.has_new_module),
        };
        if files.iter().any(has_new) {
            let names = Names::new(ws, world);
            self.each_line_now(ws, &Lines::default(), world, |line| found.entry(names.of(&line.to)).or_default().push((names.of(line.by), line.at)));
        }
        found
    }

    /// The other places of `module`, which new text of the program with the file `asked` has: its file, and the lines of that program which lead there. Each
    /// program has a module of its own for the file.
    pub(super) fn also_of_module(&self, asked: &str, texts: &Texts<'_>, module: &New<'_>, world: &World<'_>) -> Vec<LiveLocation> {
        let led_to = self.led_to_now(texts.ws, texts.files, world);
        let own = roots_of(&led_to, asked);
        let (files, lines): (Vec<_>, Vec<_>) = places_of_module(&led_to, texts, module).into_iter().partition(LiveLocation::is_file);
        let is_own = |line: &&LiveLocation| !roots_of(&led_to, &line.file.to_string_lossy()).is_disjoint(&own);
        let of_program: Vec<LiveLocation> = lines.iter().filter(is_own).cloned().collect();
        // A test names a module of the library.
        let is_of_another = of_program.is_empty() && module.place.is_file();
        files.into_iter().chain(if is_of_another { lines } else { of_program }).collect()
    }

    /// Refuses a rename that moves a file which a `Cargo.toml` names.
    pub(super) fn check_manifests(&self, answer: &Value, world: &World<'_>) -> LspResult<()> {
        let moves: Vec<(PathBuf, PathBuf)> = answer["documentChanges"].as_array().into_iter().flatten().filter_map(moved_by).collect();
        let Some(ws) = moves.first().and_then(|(from, _)| world.mr.find_workspace_for_path(from)) else { return Ok(()) };
        let mut moved = Moved::default();
        moves.iter().for_each(|(from, to)| moved.add(from, to));
        let refuse = |manifest: &Path, root: &Path| {
            let root: PathBuf = root.strip_prefix(manifest.parent().unwrap_or(manifest)).unwrap_or(root).components().collect();
            Err(LspError::request_failed(format!("Cannot rename the module: {} has a target in its file {}", manifest.display(), root.display())))
        };
        let strings_of = |manifest: &Path| strings(&std::fs::read_to_string(manifest).unwrap_or_default());
        let is_path = |key: &str| key.ends_with(".path") || key == "package.build";
        let Some(targets) = all_targets(&root_of(ws).join("Cargo.toml")) else {
            // Cargo does not tell the targets. The paths in the manifests do.
            for manifest in moves.iter().flat_map(|(from, _)| manifests_above(from)).collect::<BTreeSet<_>>() {
                let roots = strings_of(&manifest).into_iter().filter(|(key, _)| is_path(key)).map(|(_, path)| manifest.with_file_name(path));
                if let Some(root) = roots.into_iter().find(|root| root.is_file() && !moved.keeps(root)) {
                    return refuse(&manifest, &root);
                }
            }
            return Ok(());
        };
        for (manifest, target, root) in targets.iter().filter(|(.., root)| !moved.keeps(root)) {
            let is_root = |path: &str| canonicalize_best_effort(&manifest.with_file_name(path)) == canonicalize_best_effort(root);
            let is_name = |key: &str| matches!(key.rsplit_once('.'), Some(("bin" | "test" | "example" | "bench", "name")));
            if strings_of(manifest).iter().any(|(key, value)| is_path(key) && is_root(value) || is_name(key) && value == target) {
                return refuse(manifest, root);
            }
        }
        Ok(())
    }
}

/// How often the lines are looked at again after more files were moved.
const LIMIT: usize = 16;

fn moved_by(change: &Value) -> Option<(PathBuf, PathBuf)> {
    let path = |key: &str| Some(PathBuf::from(uri_to_path(change[key].as_str()?)));
    path("oldUri").zip(path("newUri")).filter(|_| change["kind"] == "rename")
}

/// The files from which lines lead to `file` and none to them: the roots of the programs that have it. `led_to`: the lines that lead to each file.
fn roots_of(led_to: &BTreeMap<String, Vec<(String, usize)>>, file: &str) -> BTreeSet<String> {
    let (mut roots, mut seen, mut left) = (BTreeSet::new(), HashSet::new(), vec![file.to_string()]);
    while let Some(file) = left.pop() {
        match led_to.get(&file) {
            _ if !seen.insert(file.clone()) => {}
            Some(lines) => left.extend(lines.iter().map(|(by, _)| by.clone())),
            None => _ = roots.insert(file),
        }
    }
    roots
}

fn is_behind_mod(before: &str) -> bool {
    let before = before.trim_end().strip_suffix("mod").filter(|rest| rest.len() + "mod".len() < before.len());
    before.is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '#'))
}

/// The names of modules that `answer`, that to a rename, changes in the lines that declare them.
pub(super) fn modules_in(answer: &Value, world: &mut World<'_>) -> Vec<In> {
    let of_document = |(uri, edits): (&str, &Value), world: &mut World<'_>| {
        let file = uri_to_path(uri);
        let text = now(&file, world);
        let places = edits.as_array().into_iter().flatten().filter_map(|edit| place(&edit["range"]["start"]));
        places.filter(|&at| is_behind_mod(&text[..byte_at(&text, at)])).map(|at| (file.clone(), at)).collect::<Vec<_>>()
    };
    documents_of(answer).into_iter().flat_map(|document| of_document(document, world)).collect()
}

/// The roots of all crates of the workspace, also of those that the index does not have, and of the ones that are being written.
fn roots(ws: &WorkspaceIndex, world: &World<'_>) -> BTreeSet<PathBuf> {
    let live = live_db_for(ws);
    let mut live = live.lock().unwrap_or_else(|e| e.into_inner());
    let mut roots = live.roots(ws);
    roots.extend(all_targets(&root_of(ws).join("Cargo.toml")).into_iter().flatten().map(|(.., root)| root));
    let new = world.ov.open_file_paths().into_iter().filter(|file| ws.compiled_hash(file).is_none() && live.is_root_of_target(ws, file, Some(world.ov)));
    roots.extend(new.map(PathBuf::from));
    roots
}

/// The document of `file`, a path without links: that of `answer`, or as the client has it.
fn document_of(file: &Path, answer: &Value, world: &World<'_>) -> String {
    let known = documents_of(answer).into_iter().map(|(uri, _)| uri_to_path(uri)).find(|known| canonicalize_best_effort(Path::new(known)) == file);
    known.unwrap_or_else(|| world.mr.find_workspace_for_path(file).map_or_else(|| typed::name_of(file), |ws| name_of(ws, world, file)))
}
