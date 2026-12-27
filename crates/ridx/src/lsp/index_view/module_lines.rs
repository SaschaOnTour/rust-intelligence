/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the `mod` lines of a crate tell of its files: the conditions of those that lead to each, and which files are one module.

use super::conditions::{conditions_around, conditions_of_path, Condition, Macros};
use crate::lsp::editing::declared_files::{declared_with, Named};
use ridx_format::raw_names;
use ridx_syntax::SyntaxKind;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The files of a crate, each with the lines that declare it: the file that has the line, and the byte of the name there. The root has none, and neither has
/// a file that is included.
pub(super) type Lines = BTreeMap<PathBuf, Vec<(PathBuf, usize)>>;

/// Those of the crate with the root `root`, by what `named_of` tells of the text of a file.
pub(super) fn lines_of(root: &Path, named_of: impl Fn(&Path) -> Option<(PathBuf, Arc<Named>)>) -> Lines {
    let mut others = Vec::new();
    let first = declared_with((root, true), named_of, |file, line| others.extend(line.map(|line| (file, line))));
    let mut lines: Lines = first.into_iter().map(|(file, line)| (file, line.into_iter().collect())).collect();
    for (file, line) in others {
        // `cfg_poll! { mod unix; }` and `cfg_not_poll! { mod unix; }`
        lines.entry(file).and_modify(|known| known.extend(Some(line).filter(|line| !known.is_empty() && !known.contains(line))));
    }
    lines
}

/// `name/mod.rs` for `name.rs`, and the other way round.
pub(super) fn other_place(file: &Path) -> Option<PathBuf> {
    if file.file_name()? == "mod.rs" {
        let folder = file.parent()?;
        return Some(folder.with_file_name(format!("{}.rs", folder.file_name()?.to_str()?)));
    }
    Some(file.with_extension("").join("mod.rs"))
}

/// What the `mod` lines of a crate tell of one of its files.
#[derive(Default)]
pub(super) struct Module<'l> {
    /// The conditions of those that lead to it from the root.
    pub conditions: BTreeSet<Condition>,
    /// The other files that lines beside its own declare as a module of the same name.
    pub others: BTreeSet<&'l PathBuf>,
}

/// A file, the one that has a line for it, and the byte of the name there.
type OneLine<'l> = (&'l PathBuf, &'l PathBuf, usize);

/// The conditions of the lines that declare the files of a crate.
struct Ways<'l> {
    lines: &'l Lines,
    own: HashMap<OneLine<'l>, BTreeSet<Condition>>,
    known: HashMap<&'l PathBuf, BTreeSet<Condition>>,
}

impl<'l> Ways<'l> {
    /// The conditions of all lines from the root to `file`. None when it is one of `after`, the files that this was asked for the sake of.
    fn to(&mut self, file: &'l PathBuf, after: &mut Vec<&'l PathBuf>) -> Option<BTreeSet<Condition>> {
        if let Some(known) = self.known.get(file) {
            return Some(known.clone());
        }
        if after.contains(&file) {
            return None;
        }
        after.push(file);
        let mut ways = BTreeSet::new();
        for (by, at) in self.lines.get(file).into_iter().flatten() {
            let around = self.to(by, after);
            ways.extend(around.map(|around| self.own.get(&(file, by, *at)).into_iter().flatten().cloned().chain(around).collect()));
        }
        after.pop();
        let conditions = any_of(ways);
        self.known.insert(file, conditions.clone());
        Some(conditions)
    }
}

/// The conditions of code that is there where all of one of `ways` hold.
fn any_of(ways: BTreeSet<BTreeSet<Condition>>) -> BTreeSet<Condition> {
    let mut all = ways.iter().skip(1).fold(ways.first().cloned().unwrap_or_default(), |all, way| all.intersection(way).cloned().collect());
    let others: Vec<Vec<Condition>> = ways.iter().map(|way| way.difference(&all).cloned().collect()).collect();
    if others.len() > 1 && others.iter().all(|way| !way.is_empty()) {
        all.insert(Condition::Any(others.into_iter().map(Condition::All).collect()));
    }
    all
}

/// The files of a crate with what is known of each. `is_plain`: whether a file has no such line behind a condition. `can_be`: whether the line of a file can
/// be behind a condition.
pub(super) fn modules_of<'l>(
    lines: &'l Lines,
    macros: &Macros,
    is_plain: impl Fn(&PathBuf) -> bool,
    can_be: impl Fn(&PathBuf, &Condition) -> bool,
) -> Vec<(&'l PathBuf, Module<'l>)> {
    let mut declared: BTreeMap<&PathBuf, Vec<(&PathBuf, usize)>> = BTreeMap::new();
    for (file, of_file) in lines {
        of_file.iter().for_each(|(by, at)| declared.entry(by).or_default().push((file, *at)));
    }
    let mut own: HashMap<OneLine<'_>, BTreeSet<Condition>> = HashMap::new();
    let mut beside: HashMap<&PathBuf, BTreeSet<&PathBuf>> = HashMap::new();
    for (by, files) in declared.into_iter().filter(|(by, _)| !is_plain(by)) {
        let text = std::fs::read_to_string(by).unwrap_or_default();
        if !text.contains("cfg") && !macros.keys().any(|name| text.contains(name.as_str())) {
            continue;
        }
        let tree = ridx_syntax::parse(&text);
        // The name with those of the modules around it: `mod a { mod sys; }` is no other `mod b { mod sys; }`.
        let path = |at: usize| {
            let around = tree.ancestors(tree.covering(at)).filter_map(|node| tree.child(node, SyntaxKind::Name).filter(|_| tree.kind(node) == SyntaxKind::Module));
            let own = raw_names::token_at(&text, at).map(|name| raw_names::of_token(&text[name]));
            own.into_iter().chain(around.map(|name| raw_names::of_token(tree.text(name)))).collect::<Vec<_>>()
        };
        for &(file, at) in &files {
            let others = files.iter().filter(|&&(other, of)| other != file && path(of) == path(at)).map(|(other, _)| *other);
            beside.entry(file).or_default().extend(others);
            own.insert((file, by, at), conditions_around(&tree, at, macros).into_iter().chain(conditions_of_path(&tree, at, file)).collect());
        }
    }
    // One of the lines of a file that is compiled holds. Where none seems to, that is for conditions which are not read rightly.
    for (file, of_file) in lines {
        let holds = |line: &OneLine<'_>| own.get(line).is_none_or(|conditions| conditions.iter().all(|one| can_be(file, one)));
        let of_file: Vec<OneLine<'_>> = of_file.iter().map(|(by, at)| (file, by, *at)).collect();
        if !of_file.iter().any(holds) {
            of_file.iter().for_each(|line| _ = own.get_mut(line).map(|conditions| conditions.retain(|one| can_be(file, one))));
        }
    }
    let mut ways = Ways { lines, own, known: HashMap::new() };
    lines.keys().map(|file| (file, Module { conditions: ways.to(file, &mut Vec::new()).unwrap_or_default(), others: beside.remove(file).unwrap_or_default() })).collect()
}
