/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which files have a name in code that a `#[cfg(…)]` leaves out: a part of a file that the index has, or a whole module for another platform,
//! which it does not have.

mod read;

use super::bound_names::{bound_in, Bound};
use super::byte_of_place;
use super::closed::{id_of, root_of, Changed, IndexId, Sources, FRESH, WORKSPACES};
use super::conditional_texts::ConditionalTexts;
use super::conditions::{Condition, Flag, Macros};
use super::features::{Builds, Features};
use super::file_facts::FileFacts;
use super::flags::{flags_of_units, number_of_flags, units_for};
use super::givers::place_in;
use super::in_macros::place_to_ask;
use super::places::Place;
use super::setting::{IsSet, Setting};
use super::target::{Item, New};
use super::typed::{file_of, name_of, Texts};
use super::without_index::own_name;
use crate::live::{LiveLocation, SettingTexts};
use crate::lsp::editing::declared_files::Named;
use crate::lsp::position_converter::PositionConverter;
use crate::overlay::OverlayManager;
use ridx_format::{raw_names, DefKind, ResolvedDefinition, WorkspaceIndex};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

/// When a file was written, and its length.
pub(super) type Stamp = (SystemTime, u64);

/// What is known of a file with a `#[cfg(…)]`, or of one that is left out as a whole.
#[derive(Default)]
struct Conditional {
    /// The hash that the index has of its text, or 0 when it has none.
    hash: u64,
    /// That of a file that the index does not have.
    stamp: Option<Stamp>,
    units: OnceCell<Units>,
    /// Whether the conditions of the lines that lead to such a file leave it out.
    is_off: bool,
    /// Its code that is left out, in the text with that hash, and the names there.
    parts: Option<Vec<Range<usize>>>,
    names: HashSet<String>,
    /// Those in the calls of macros that leave out what they are called with.
    called: HashSet<String>,
    conditions: BTreeSet<Condition>,
    /// The conditions that its macros put around what they are called with.
    macros: Macros,
    /// Those that a `compile_error!` is behind.
    refused: Vec<BTreeSet<Condition>>,
}

/// What the code of a package tells of the configurations that it can be built in.
#[derive(Default)]
pub(super) struct Code {
    /// The features that conditions ask for.
    pub features: BTreeSet<String>,
    /// The conditions that a `compile_error!` is behind.
    pub refused: Vec<BTreeSet<Condition>>,
    /// The names that code behind conditions declares and imports.
    pub bound: Bound,
}

impl Code {
    /// The configurations beside the one with the flags `flags`, which `is_set` tells.
    pub fn builds<'a>(&'a self, features: &'a Features, (flags, is_set): (u64, IsSet<'a>)) -> Builds<'a> {
        Builds { features, named: &self.features, refused: &self.refused, is_set, flags }
    }
}

/// The units that the index has a file in.
pub(super) struct Units {
    /// Those that can name what it declares, and those that compile it, with its number in each.
    pub owners: Vec<usize>,
    pub compiled_in: Vec<(usize, u32)>,
    pub is_indexed: bool,
    /// The folder of its package.
    pub package: Option<PathBuf>,
    /// The units whose flags count for it, and the number of these.
    with_flags: Vec<usize>,
    pub flags: u64,
}

/// These files of a workspace. Kept until another index is loaded, and longer for those that it has the same text of, while it is of the
/// same configuration.
#[derive(Default)]
pub(super) struct NamesLeftOut {
    of: Option<IndexId>,
    /// The folder of the workspace.
    root: PathBuf,
    /// The same of other workspaces, by their folders.
    aside: HashMap<PathBuf, NamesLeftOut>,
    /// What the text of each file tells.
    facts: FileFacts,
    /// The number of [`Sources`] that this was compared with the files at, and when that was.
    number: u64,
    looked: Option<Instant>,
    /// The files that had another text on disk than the one that was indexed.
    seen: Arc<Changed>,
    /// What is compiled: the variant, and the number of its flags.
    variant: (Option<String>, u64),
    files: BTreeMap<String, Conditional>,
    /// The macros of all files.
    macros: Macros,
    /// The conditions of the lines that lead to each file from the root of its crate.
    around: BTreeMap<String, BTreeSet<Condition>>,
    /// The files that are one module, each in another configuration: those of `#[cfg_attr(windows, path = "windows.rs")] mod sys;`.
    of_one_module: BTreeMap<String, BTreeSet<String>>,
    /// The lines that declare each file, one for each configuration: the text that has it, and the byte of the name there.
    declared: BTreeMap<String, Vec<(String, usize)>>,
    /// The crates that have each file, by numbers: for the crates that have one which others have too.
    crates_of: HashMap<String, Vec<usize>>,
    /// Where files would be that a `mod` line names and that are not there yet.
    missing: Vec<PathBuf>,
    /// The code of each package, by its folder.
    code: RefCell<HashMap<PathBuf, Rc<Code>>>,
    pub texts: ConditionalTexts,
}

/// The other places of `module`, one that the index does not have: the line that leads to its file, and the files that the line leads to. `declared`: the lines
/// that lead to each file.
pub(super) fn places_of_module(declared: &BTreeMap<String, Vec<(String, usize)>>, texts: &Texts<'_>, module: &New<'_>) -> Vec<LiveLocation> {
    let (file, text) = (name_of(&module.place.file), |file: &str| texts.text_now(file));
    let (is_file, at) = ((module.place.line, module.place.col) == (1, 1), text(&file).map_or(0, |text| byte_of_place(&text, &module.place)));
    let own = if is_file { declared.get(&file).cloned().unwrap_or_default() } else { vec![(file.clone(), at)] };
    if module.kind != DefKind::Mod {
        return Vec::new();
    }
    let start = |file: &String| LiveLocation { file: file.into(), line: 1, col: 1, end_line: 1, end_col: 1, live: true };
    let files: Vec<_> = declared.iter().filter(|(_, lines)| own.iter().any(|line| lines.contains(line))).collect();
    let name_at = |(by, at): &(String, usize)| {
        let (text, at) = (text(by)?, *at);
        let name = raw_names::token_at(&text, at).filter(|name| name.start == at)?;
        let (start, col) = (place_in(&text, at), |at: usize| text[text[..at].rfind('\n').map_or(0, |end| end + 1)..at].chars().count() as u32 + 1);
        Some(LiveLocation { file: by.into(), line: start.0 + 1, col: col(at), end_line: start.0 + 1, end_col: col(name.end), live: true })
    };
    let lines: BTreeSet<&(String, usize)> = files.iter().flat_map(|(_, lines)| *lines).chain(&own).collect();
    files.iter().map(|(file, _)| start(file)).chain(lines.into_iter().filter_map(name_at)).filter(|place| *place != module.place).collect()
}

impl NamesLeftOut {
    /// The files of `ws` that have the name `name` in code that is left out.
    pub fn files(&mut self, ws: &WorkspaceIndex, sources: &mut Sources, name: &str) -> Vec<String> {
        self.update(ws, sources);
        self.files.iter().filter(|(_, of)| of.names.contains(name) || of.called.contains(name)).map(|(file, _)| file.clone()).collect()
    }

    /// The files of the crates of `ws` that the index does not have.
    pub fn new_files(&mut self, ws: &WorkspaceIndex, sources: &mut Sources) -> Vec<String> {
        self.update(ws, sources);
        self.files.keys().filter(|file| self.is_new(file)).cloned().collect()
    }

    /// Whether `file` is one of them.
    pub fn is_new(&self, file: &str) -> bool {
        self.files.get(file).is_some_and(|of| of.stamp.is_some() && !of.is_off)
    }

    /// Whether the conditions of the lines that lead to `file` leave it out as a whole.
    pub fn is_off(&self, file: &str) -> bool {
        self.files.get(file).is_some_and(|of| of.is_off)
    }

    fn update(&mut self, ws: &WorkspaceIndex, sources: &mut Sources) {
        if self.root != root_of(ws) {
            let mut aside = std::mem::take(&mut self.aside);
            let last = std::mem::replace(self, aside.remove(root_of(ws)).unwrap_or_default());
            if aside.len() + 1 >= WORKSPACES {
                aside.clear();
            }
            aside.insert(last.root.clone(), last);
            (self.aside, self.root) = (aside, root_of(ws).to_path_buf());
        }
        let (key, files) = (Some(id_of(ws)), sources.of(ws));
        if self.of != key || self.number != sources.number || self.looked.is_none_or(|at| at.elapsed() >= FRESH) {
            // No index tells of a change in a file that it does not have. It can declare others, and macros.
            let is_changed = |(file, of): (&String, &Conditional)| of.stamp.is_some() && stamp(file) != of.stamp;
            let seen = sources.seen(ws);
            if self.of != key || !seen.is_none_or(|seen| seen.is_same(&self.seen)) || self.files.iter().any(is_changed) || self.missing.iter().any(|file| file.exists()) {
                self.seen = seen.cloned().unwrap_or_default();
                self.read(ws, &files);
                self.of = key;
            }
            (self.number, self.looked) = (sources.number, Some(Instant::now()));
        }
    }

    pub fn macros(&self) -> &Macros {
        &self.macros
    }

    /// What the text of `file` on disk names of other files, when that is known.
    pub fn named(&self, file: &str) -> Option<Arc<Named>> {
        self.facts.get(file).map(|facts| Arc::clone(&facts.named))
    }

    /// Whether a crate has both files, also when a condition leaves it out as a whole. The index has nothing of what `tests/linux.rs` takes in elsewhere.
    pub fn are_of_one_crate(&self, file: &str, other: &str) -> bool {
        self.crates_of.get(file).zip(self.crates_of.get(other)).is_some_and(|(crates, others)| crates.iter().any(|number| others.contains(number)))
    }

    /// The files that are the module of `file` in other configurations.
    pub fn of_same_module(&self, file: &str) -> impl Iterator<Item = &String> {
        self.of_one_module.get(file).into_iter().flatten()
    }

    /// Where the module of the `mod` line of `module` is in other configurations: the start of each file that the line leads to, and the other lines that lead
    /// to one of these.
    pub fn others_of_module(&self, texts: &Texts<'_>, module: &ResolvedDefinition<'_>, conv: &mut PositionConverter) -> HashSet<(String, Place)> {
        let own = self.place_to_ask(texts, module, conv);
        let text = |file: &str| texts.files.get(file).map(|moved| moved.indexed.as_str().into()).or_else(|| texts.text_now(file));
        let place = |(by, at): &(String, usize)| Some((by.clone(), text(by).filter(|text| text.is_char_boundary(*at)).map(|text| place_in(&text, *at))?));
        let all = self.declared.iter().map(|(file, lines)| (file, lines.iter().filter_map(place).collect::<Vec<_>>()));
        all.filter(|(_, lines)| lines.contains(&own)).flat_map(|(file, lines)| lines.into_iter().chain([(file.clone(), (0, 0))])).collect()
    }

    /// The line that declares `file`: the compiled one when there are more.
    fn line_to(&self, texts: &Texts<'_>, file: &str) -> Option<&(String, usize)> {
        let lines = self.declared.get(file)?;
        let is_compiled = |(by, at): &&(String, usize)| texts.text_now(by).is_some_and(|text| *at < text.len()) && !texts.is_left_out(by, *at);
        lines.iter().find(|line| lines.len() > 1 && is_compiled(line)).or(lines.first())
    }

    /// The place to ask about `def` in the indexed texts: of a module with a file of its own that is in the line `mod name;`.
    pub fn place_to_ask(&self, texts: &Texts<'_>, def: &ResolvedDefinition<'_>, conv: &mut PositionConverter) -> (String, Place) {
        let is_file = def.kind == DefKind::Mod && (def.start_line, def.start_col) == (1, 1);
        let place = is_file.then(|| self.line_to(texts, &file_of(def))).flatten().and_then(|(by, at)| {
            let text = texts.files.get(by).map(|moved| moved.indexed.as_str().into()).or_else(|| texts.text_now(by))?;
            let is_name = |name: Range<usize>| name.start == *at && raw_names::is_token_of(&text[name], own_name(def));
            let is_there = text.is_char_boundary(*at) && raw_names::token_at(&text, *at).is_some_and(is_name);
            is_there.then(|| (by.clone(), place_in(&text, *at)))
        });
        place.unwrap_or_else(|| place_to_ask(texts.ws, def, conv))
    }

    /// `item`, or the compiled module that it is one of: in another configuration a module can have another file.
    pub fn or_compiled<'w>(&self, texts: &Texts<'w>, item: Item<'w>) -> Item<'w> {
        item.or_else(|place| self.compiled_module(texts, &place).ok_or(place))
    }

    /// The compiled module that `place` is one of: the start of a file that its line leads to, or the name in that line.
    fn compiled_module<'w>(&self, texts: &Texts<'w>, place: &LiveLocation) -> Option<ResolvedDefinition<'w>> {
        let file = name_of(&place.file);
        let own = match (place.line, place.col) {
            (1, 1) => self.declared.get(&file)?.clone(),
            _ => vec![(file.clone(), byte_of_place(&texts.text_now(&file)?, place))],
        };
        // Another line can lead to the same file: `#[cfg(a)] mod part;` beside `#[cfg(not(a))] pub mod part;`.
        let same = self.declared.values().filter(|lines| lines.len() > 1 && own.iter().any(|line| lines.contains(line))).flatten();
        own.iter().chain(same).find_map(|(by, at)| {
            let text = texts.text_now(by).filter(|text| raw_names::token_at(text, *at).is_some_and(|name| name.start == *at))?;
            texts.declared(by, &text, *at)?.ok().filter(|def| def.kind == DefKind::Mod)
        })
    }

    /// The other places of `module`, one that the index does not have: see [`places_of_module`].
    pub fn places_of_module(&self, texts: &Texts<'_>, module: &New<'_>) -> Vec<LiveLocation> {
        places_of_module(&self.declared, texts, module)
    }

    /// The conditions of the lines that lead to `file`. Where they do not hold it is no part of the crate.
    pub fn around(&self, file: &str) -> BTreeSet<Condition> {
        self.around.get(file).cloned().unwrap_or_default()
    }

    /// Whether these conditions leave out `file`.
    fn is_left_out(&self, ws: &WorkspaceIndex, file: &str) -> bool {
        let (_, is_set) = self.flags(ws, file);
        self.around.get(file).is_some_and(|conditions| !conditions.iter().all(|one| Setting::default().holds(one, &is_set)))
    }

    /// The units of `file`, one of those with a condition.
    pub fn units(&self, ws: &WorkspaceIndex, file: &str) -> Option<&Units> {
        let of = self.files.get(file)?;
        Some(of.units.get_or_init(|| {
            let (owners, compiled_in) = (ws.readers_of_file(file), ws.resolved_reader_file_ids(file));
            let package = owners.first().and_then(|unit| ws.source_root_at(*unit)).map(Path::to_path_buf);
            let with_flags = self.units_with_flags(ws, file);
            let flags = number_of_flags(ws, &with_flags);
            Units { owners, compiled_in, is_indexed: of.hash != 0 || ws.compiled_hash(file).is_some(), package, with_flags, flags }
        }))
    }

    /// The units whose flags count for `file`: those that compile it, or else the closest file that a `mod` line leads to it from.
    fn units_with_flags(&self, ws: &WorkspaceIndex, file: &str) -> Vec<usize> {
        let (mut by, mut seen) = (file, HashSet::new());
        while let Some(lines) = self.declared.get(by).filter(|_| seen.insert(by) && ws.units_with_source(by).is_empty()) {
            let is_compiled = |(by, _): &&(String, usize)| !ws.units_with_source(by).is_empty();
            let Some((next, _)) = lines.iter().find(is_compiled).or(lines.first()) else { break };
            by = next;
        }
        units_for(ws, by)
    }

    /// The flags that `file` is compiled with, or would be if its conditions held, and their number.
    pub fn flags<'w>(&self, ws: &'w WorkspaceIndex, file: &str) -> (u64, impl Fn(&Flag) -> bool + 'w) {
        let known = self.units(ws, file).map(|units| (units.flags, units.with_flags.clone()));
        let (number, units) = known.unwrap_or_else(|| {
            let units = self.units_with_flags(ws, file);
            (number_of_flags(ws, &units), units)
        });
        (number, flags_of_units(ws, units))
    }

    /// What the files of `package` with a condition tell of its builds.
    pub fn code_of(&self, ws: &WorkspaceIndex, package: &Path) -> Rc<Code> {
        if let Some(known) = self.code.borrow().get(package) {
            return Rc::clone(known);
        }
        let mut code = Code::default();
        let mut texts: HashMap<&str, String> = HashMap::new();
        for (file, of) in self.files.iter().filter(|(file, _)| self.units(ws, file).is_some_and(|units| units.package.as_deref() == Some(package))) {
            of.conditions.iter().for_each(|one| one.add_features(&mut code.features));
            let around = self.around(file);
            code.refused.extend(of.refused.iter().map(|conditions| conditions.union(&around).cloned().collect()));
            let known = self.facts.get(file).and_then(|facts| facts.bound.clone());
            let read = || (!around.is_empty()).then(|| std::fs::read_to_string(file).ok()).flatten().map(|text| Arc::new(bound_in(&text)));
            known.or_else(read).iter().for_each(|names| {
                let line = self
                    .declared
                    .get(file)
                    .and_then(|lines| lines.first())
                    .map(|(by, at)| (&*texts.entry(by).or_insert_with(|| std::fs::read_to_string(by).unwrap_or_default()), *at));
                let name = line.and_then(|(text, at)| Some(raw_names::of_token(&text[raw_names::token_at(text, at)?]))).filter(|name| !name.is_empty());
                code.bound.add((file, name), names, &around, &self.macros);
            });
        }
        let code = Rc::new(code);
        self.code.borrow_mut().insert(package.to_path_buf(), Rc::clone(&code));
        code
    }

    /// The configuration of `package` where `conditions` hold that is the nearest to the one with the flags `flags`, which `is_set` tells, or that with all
    /// features.
    pub fn setting(&self, ws: &WorkspaceIndex, (package, flags, is_set): (&Path, u64, IsSet<'_>), conditions: &BTreeSet<Condition>, has_all: bool) -> Option<Setting> {
        let (features, code) = (self.texts.features(package), self.code_of(ws, package));
        let builds = code.builds(&features, (flags, is_set));
        if has_all {
            builds.most(conditions)
        } else {
            builds.least(conditions).or_else(|| builds.alone(conditions))
        }
    }

    /// The code of `file` that is left out, in the text that was indexed, when that is known.
    pub fn parts(&self, file: &str) -> Option<&[Range<usize>]> {
        self.files.get(file).filter(|of| of.hash != 0)?.parts.as_deref()
    }

    /// The files of `package` that have another text in `setting`, a setting beside the flags `flags` that `is_set` tells, with these texts.
    pub fn changed(&self, ws: &WorkspaceIndex, (package, flags, setting): (&Path, u64, &Setting), is_set: &dyn Fn(&Flag) -> bool, now: &OverlayManager) -> Arc<SettingTexts> {
        let is_of_package = |file: &str| self.units(ws, file).is_some_and(|units| units.package.as_deref() == Some(package));
        let files = self.files.iter().filter(|(file, of)| of.conditions.iter().any(|one| setting.changes(one, is_set)) && is_of_package(file));
        self.texts.of((package, flags, setting), files.map(|(file, _)| file), is_set, now)
    }
}

pub(super) fn stamp(file: &str) -> Option<Stamp> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len()))
}
