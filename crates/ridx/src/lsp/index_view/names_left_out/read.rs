/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Reads what the files of a workspace leave out.

use super::super::conditions::{conditions_in, conditions_of_macros, macro_of, refused_in, Condition, Flag, Macros};
use super::super::file_facts::Facts;
use super::super::flags::{flags_of, number_of_all_flags};
use super::super::module_lines::{lines_of, modules_of, other_place, Lines};
use super::super::setting::Setting;
use super::super::typed::name_of;
use super::{stamp, Conditional, NamesLeftOut};
use crate::lsp::editing::declared_files::named_in;
use crate::lsp::navigation::live_db_for;
use ridx_format::{canonicalize_best_effort, canonicalize_cached, raw_names, WorkspaceIndex};
use ridx_syntax::SyntaxKind;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

impl NamesLeftOut {
    /// Compares the files with what is known of them. `sources`: those that the index has, each with the hash of its text.
    pub(super) fn read(&mut self, ws: &WorkspaceIndex, sources: &[(String, u64)]) {
        let variant = (ws.active_variant_id().map(str::to_string), number_of_all_flags(ws));
        let mut before = std::mem::take(&mut self.files);
        if self.variant != variant {
            before.clear();
            self.variant = variant;
        }
        let read = |file: &Path| std::fs::read_to_string(file).ok();
        let changed: HashSet<&String> = self.seen.files().collect();
        let sources: Vec<(String, u64)> = sources.iter().map(|(file, hash)| (file.clone(), if changed.contains(file) { 0 } else { *hash })).collect();
        self.facts.read(&sources);
        for (file, hash) in &sources {
            let Some(facts) = self.facts.get(file).filter(|facts| !facts.conditions.is_empty()) else { continue };
            // The units have other numbers in another index.
            let known = before.remove(file).filter(|known| known.hash == *hash && *hash != 0).map(|known| Conditional { units: OnceCell::new(), ..known });
            let of = known.or_else(|| Some(Conditional { hash: *hash, ..conditional(ws, file, &read(Path::new(file))?, facts) }));
            self.files.extend(of.map(|of| (file.clone(), of)));
        }
        let live = live_db_for(ws);
        let mut roots = {
            let mut live = live.lock().unwrap_or_else(|e| e.into_inner());
            live.forget_settings();
            live.roots(ws)
        };
        roots.extend(self.seen.targets.iter().cloned());
        let indexed: HashMap<PathBuf, &String> = sources.iter().map(|(file, _)| (canonicalize_cached(Path::new(file)), file)).collect();
        let missing = RefCell::new(BTreeSet::new());
        let named_of = |file: &Path| {
            if let Some((path, name)) = indexed.get_key_value(file).or_else(|| indexed.get_key_value(&canonicalize_cached(file))) {
                return Some((path.clone(), Arc::clone(&self.facts.get(name)?.named)));
            }
            let text = read(file);
            // One that is no text stays what it is.
            if text.is_none() && !file.exists() {
                missing.borrow_mut().insert(file.to_path_buf());
            }
            Some((canonicalize_best_effort(file), Arc::new(named_in(&text?))))
        };
        let lines: Vec<Lines> = roots.iter().map(|root| lines_of(root, named_of)).collect();
        // A module has one of `name.rs` and `name/mod.rs`. One that a `path` names has no other place.
        let is_module = |file: PathBuf| lines.iter().any(|lines| lines.contains_key(&canonicalize_best_effort(&file)));
        self.missing = missing.into_inner().into_iter().filter(|file| !other_place(file).is_some_and(is_module)).collect();
        let left_out: BTreeSet<&PathBuf> = lines.iter().flat_map(BTreeMap::keys).filter(|file| !indexed.contains_key(*file)).collect();
        for file in &left_out {
            let Some(text) = read(file) else { continue };
            let name = name_of(file);
            self.files.insert(name.clone(), as_a_whole(&name, &text));
        }
        self.macros.clear();
        for (name, conditions) in self.files.values().flat_map(|of| &of.macros) {
            self.macros.entry(name.clone()).or_default().extend(conditions.iter().cloned());
        }
        let (macros, facts) = (&self.macros, &self.facts);
        let has_call = |file: &str| facts.get(file).is_some_and(|facts| facts.has_call_of(macros));
        for (file, hash) in &sources {
            let text = has_call(file).then(|| read(Path::new(file))).flatten();
            let called = text.map(|text| names_in_calls(&text, macros, &flags_of(ws, file))).unwrap_or_default();
            if self.files.contains_key(file) || !called.is_empty() {
                self.files.entry(file.clone()).or_insert_with(|| Conditional { hash: *hash, ..Conditional::default() }).called = called;
            }
        }
        self.of_one_module.clear();
        self.declared.clear();
        self.around.clear();
        // Where no `mod` line is behind a condition.
        let is_plain = |file: &PathBuf| {
            let known = indexed.get(file).and_then(|file| facts.get(file));
            known.is_some_and(|facts| facts.conditions.is_empty() && !facts.has_call_of(macros))
        };
        // Two lines can lead to a file, each with another condition. The one of a file that is compiled holds.
        let can_be = |file: &PathBuf, condition: &Condition| {
            let compiled = indexed.get(file).filter(|file| ws.compiled_hash(file).is_some());
            compiled.is_none_or(|file| Setting::default().holds(condition, &flags_of(ws, file)))
        };
        let name = |file: &PathBuf| indexed.get(file).map_or_else(|| name_of(file), |name| name.to_string());
        let mut count: HashMap<&PathBuf, usize> = HashMap::new();
        lines.iter().flat_map(BTreeMap::keys).for_each(|file| *count.entry(file).or_default() += 1);
        self.crates_of.clear();
        for (number, lines) in lines.iter().enumerate().filter(|(_, lines)| lines.keys().any(|file| count[file] > 1)) {
            lines.keys().for_each(|file| self.crates_of.entry(name(file)).or_default().push(number));
        }
        for lines in &lines {
            let declared = lines.iter().filter(|(_, of_file)| !of_file.is_empty());
            let declared = declared.map(|(file, of_file)| (name(file), of_file.iter().map(|(by, at)| (name(by), *at)).collect()));
            self.declared.extend(declared);
            for (file, module) in modules_of(lines, macros, is_plain, can_be) {
                let file = name(file);
                if !module.others.is_empty() {
                    self.of_one_module.entry(file.clone()).or_default().extend(module.others.into_iter().map(name));
                }
                // Several crates can have it.
                match self.around.get_mut(&file) {
                    Some(known) if known.len() > module.conditions.len() => *known = module.conditions,
                    Some(_) => {}
                    None => _ = self.around.insert(file, module.conditions),
                }
            }
        }
        let off: BTreeSet<String> = self.files.iter().filter(|(file, of)| of.stamp.is_some() && self.is_left_out(ws, file)).map(|(file, _)| file.clone()).collect();
        self.files.iter_mut().filter(|(file, _)| off.contains(*file)).for_each(|(_, of)| of.is_off = true);
        self.code.borrow_mut().clear();
        self.texts.clear();
    }
}

/// What is left out of `text`, the file `file` with the facts `facts`.
fn conditional(ws: &WorkspaceIndex, file: &str, text: &str, facts: &Facts) -> Conditional {
    let parts = live_db_for(ws).lock().unwrap_or_else(|e| e.into_inner()).left_out_code(ws, file, None);
    let names = parts.iter().filter_map(|part| text.get(part.clone())).flat_map(names_in).collect();
    Conditional { parts: Some(parts), names, conditions: facts.conditions.clone(), macros: facts.macros.clone(), refused: facts.refused.clone(), ..Conditional::default() }
}

/// The same of a file that is left out as a whole.
fn as_a_whole(file: &str, text: &str) -> Conditional {
    let (conditions, macros, names) = (conditions_in(text), conditions_of_macros(text), names_in(text).collect());
    Conditional { stamp: stamp(file), conditions, macros, names, refused: refused_in(text), ..Conditional::default() }
}

/// The names that `text` calls macros with which put a condition around them that does not hold: `cfg_windows! { mod pipe; }`.
fn names_in_calls(text: &str, macros: &Macros, is_set: &dyn Fn(&Flag) -> bool) -> HashSet<String> {
    let is_off = |conditions: &BTreeSet<Condition>| !conditions.iter().all(|one| Setting::default().holds(one, is_set));
    let off: Vec<&str> = macros.iter().filter(|(_, conditions)| is_off(conditions)).map(|(name, _)| name.as_str()).filter(|name| text.contains(*name)).collect();
    if off.is_empty() {
        return HashSet::new();
    }
    let tree = ridx_syntax::parse(text);
    let calls = tree.descendants(tree.root()).filter(|&node| tree.kind(node) == SyntaxKind::MacroCall);
    calls.filter(|&call| macro_of(&tree, call).is_some_and(|name| off.contains(&name))).flat_map(|call| names_in(tree.text(call))).collect()
}

fn names_in(text: &str) -> impl Iterator<Item = String> + '_ {
    raw_names::tokens(text).map(|name| raw_names::of_token(&text[name]).to_string())
}
