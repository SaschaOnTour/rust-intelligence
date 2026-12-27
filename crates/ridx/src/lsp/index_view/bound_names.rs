/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that code behind a `#[cfg(…)]` declares or imports. Only code that has to do with one of them can be something else in a configuration where
//! that condition is another one, so the rest is not asked about there again.

use super::conditions::{conditions_of_branch, macro_of, of_cfgs, Condition, Macros};
use super::setting::{IsSet, Setting};
use crate::live::branches;
use ridx_format::raw_names;
use ridx_syntax::name_res::parts_with_attributes;
use ridx_syntax::{use_leaves, NodeId, SyntaxKind as K, SyntaxTree, TokenKind as T};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

/// What code is behind: conditions, and the macros that it is in a call of. Which conditions those put around it the files tell that define them.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Behind {
    conditions: BTreeSet<Condition>,
    calls: BTreeSet<String>,
}

/// Words of the language that stand among the names.
const WORDS: [&str; 22] =
    ["as", "const", "dyn", "else", "enum", "extern", "fn", "for", "if", "impl", "in", "let", "match", "mut", "pub", "ref", "return", "self", "Self", "struct", "use", "where"];

/// The names of a file, by what they are behind.
pub(super) type BoundNames = BTreeMap<Behind, BTreeSet<String>>;

/// Those of `text`.
pub(super) fn bound_in(text: &str) -> BoundNames {
    let mut found = BoundNames::new();
    let tree = ridx_syntax::parse(text);
    add_list(&tree, tree.root(), &Behind::default(), &mut found);
    found
}

/// The names in `text`, without the words that say nothing.
pub(super) fn names_of(text: &str) -> impl Iterator<Item = String> + '_ {
    raw_names::tokens(text).map(|name| raw_names::of_token(&text[name])).filter(|name| !WORDS.contains(name)).map(str::to_string)
}

/// Adds the names of the items and statements in `list`.
fn add_list(tree: &SyntaxTree<'_>, list: NodeId, behind: &Behind, found: &mut BoundNames) {
    let of = |attribute: NodeId| of_cfgs(tree.src, tree.tokens_of(attribute));
    let is_inner = |attribute: NodeId| tree.tokens_of(attribute).iter().filter(|token| !token.is_trivia()).nth(1).is_some_and(|token| token.kind == T::Bang);
    let mut outer = behind.clone();
    outer.conditions.extend(tree.children(list).filter(|&part| tree.kind(part) == K::Attr && is_inner(part)).flat_map(of));
    let mut before = Vec::new();
    for part in tree.children(list) {
        if tree.kind(part) == K::Attr {
            before.push(part);
            continue;
        }
        let mut own = outer.clone();
        let attributes = std::mem::take(&mut before).into_iter().filter(|&attribute| !is_inner(attribute));
        own.conditions.extend(attributes.chain(tree.children(part).take_while(|&own| tree.kind(own) == K::Attr)).flat_map(of));
        add_item(tree, part, &own, found);
    }
}

fn add_item(tree: &SyntaxTree<'_>, item: NodeId, behind: &Behind, found: &mut BoundNames) {
    let name = tree.child(item, K::Name).map(|name| raw_names::of_token(tree.text(name)).to_string());
    let mut add = |behind: &Behind, names: &mut dyn Iterator<Item = String>| found.entry(behind.clone()).or_default().extend(names);
    let start = tree.children(item).take_while(|&own| tree.kind(own) == K::Attr).last().map_or(tree.range(item).start, |attribute| tree.range(attribute).end);
    let text = &tree.src[start..tree.range(item).end];
    match tree.kind(item) {
        K::Use => {
            // One with `*` gives those of the module that it names.
            let leaves = use_leaves(tree, item).into_iter();
            add(behind, &mut leaves.filter_map(|leaf| leaf.alias.or_else(|| leaf.path.last().cloned())).map(|name| raw_names::of_token(&tree.src[name]).to_string()));
        }
        K::ExternCrate => add(behind, &mut names_of(text)),
        K::LetStmt => add(behind, &mut names_of(text.split('=').next().unwrap_or_default())),
        K::Impl => add(behind, &mut names_of(text.split('{').next().unwrap_or_default())),
        K::Struct | K::Enum | K::Union => {
            add(behind, &mut name.iter().cloned());
            for part in parts_with_attributes(tree, item) {
                // With another field it is another type.
                let mut own = behind.clone();
                own.conditions.extend(part.attributes.iter().flat_map(|attribute| of_cfgs(tree.src, attribute)));
                let of_part = raw_names::token_at(tree.src, part.name()).map(|name| raw_names::of_token(&tree.src[name]).to_string());
                add(&own, &mut name.iter().cloned().chain(of_part));
            }
        }
        K::MacroCall => {
            let Some(called) = macro_of(tree, item) else { return };
            let inside = tree.child(item, K::TokenTree).map(|brackets| tree.range(brackets));
            if let Some(inside) = inside.and_then(|range| tree.src.get(range.start + 1..range.end.saturating_sub(1))).filter(|inside| !inside.trim().is_empty()) {
                let mut add = |own: Behind, code: &str| {
                    let code = ridx_syntax::parse(code);
                    add_list(&code, code.root(), &own, found);
                };
                let all = branches(inside);
                if all.is_empty() {
                    let calls = behind.calls.iter().cloned().chain([called.to_string()]).collect();
                    add(Behind { calls, ..behind.clone() }, inside);
                }
                for branch in all {
                    let conditions = behind.conditions.iter().cloned().chain(conditions_of_branch(inside, &branch)).collect();
                    add(Behind { conditions, ..behind.clone() }, &inside[branch.code.clone()]);
                }
            }
            return;
        }
        _ => add(behind, &mut name.iter().cloned()),
    }
    // What is in it. A block without another condition tells nothing.
    for list in tree.children(item) {
        match tree.kind(list) {
            K::ItemList => add_list(tree, list, behind, found),
            _ if tree.text(list).contains("cfg") => add_blocks(tree, list, behind, found),
            _ => {}
        }
    }
}

/// Adds the names of the statements with a condition in the code of `node`.
fn add_blocks(tree: &SyntaxTree<'_>, node: NodeId, behind: &Behind, found: &mut BoundNames) {
    for block in std::iter::once(node).chain(tree.descendants(node)).filter(|&node| tree.kind(node) == K::BlockExpr) {
        let mut own = BoundNames::new();
        add_list(tree, block, behind, &mut own);
        own.remove(behind);
        own.into_iter().for_each(|(behind, names)| found.entry(behind).or_default().extend(names));
    }
}

/// A file as a module: what it is called, and the folder that its modules are in.
struct Module {
    file: String,
    name: String,
    folder: String,
}

impl Module {
    /// `name`: the one in the line that declares it. The root of a crate has none: its other modules know the one of a library as `crate`, and a test has
    /// few.
    fn of(file: &str, name: Option<&str>) -> Self {
        let plain = file.replace('\\', "/");
        let (folder, last) = plain.rsplit_once('/').unwrap_or(("", &plain));
        let is_root = name.is_none() && matches!(last, "lib.rs" | "main.rs");
        let own = last.trim_end_matches(".rs");
        let folder = if is_root || last == "mod.rs" { folder.to_string() } else { format!("{folder}/{own}") };
        Self { file: file.to_string(), name: name.unwrap_or(if is_root { "crate" } else { own }).to_string(), folder }
    }
}

/// The names in some code, and those of them that a `::` stands behind, or that a `use` has.
#[derive(Default)]
pub(super) struct Words {
    all: HashSet<String>,
    paths: HashSet<String>,
}

impl Words {
    fn add(&mut self, text: &str, is_use: bool) {
        for name in raw_names::tokens(text) {
            let word = raw_names::of_token(&text[name.clone()]);
            if WORDS.contains(&word) {
                continue;
            }
            if is_use || text[name.end..].trim_start().starts_with("::") {
                self.paths.insert(word.to_string());
            }
            self.all.insert(word.to_string());
        }
    }
}

/// What a name has around it, and what it was found to be: the names there.
pub(super) struct Around<'n> {
    pub file: &'n str,
    pub item: &'n Words,
    /// Those in the `use`s of the file.
    pub imports: &'n Words,
    pub found: &'n HashSet<String>,
}

impl Around<'_> {
    /// Whether the name can be looked up in `module`: it is written there, or beside a path through that module.
    fn sees(&self, module: &Module) -> bool {
        let has = |name: &str| self.item.paths.contains(name) || self.imports.paths.contains(name);
        let is_above = || (has("super") || module.name == "crate" && has("crate")) && self.file.replace('\\', "/").starts_with(&format!("{}/", module.folder));
        self.file == module.file || has(&module.name) || self.found.contains(&module.name) || is_above()
    }
}

/// The names of a package, by the conditions that they are behind and the module that has them.
#[derive(Default)]
pub(super) struct Bound {
    modules: Vec<Module>,
    sets: Vec<BTreeSet<Condition>>,
    /// The numbers of the conditions and of the module that give each name.
    names: HashMap<String, Vec<(usize, usize)>>,
    known: RefCell<Held>,
}

/// Which of the conditions hold in a setting beside the flags with a number.
type Held = HashMap<(u64, Setting), Arc<Vec<bool>>>;

/// Which conditions of a [`Bound`] count.
pub(super) struct Given<'b> {
    bound: &'b Bound,
    sets: Vec<bool>,
}

impl<'b> Given<'b> {
    /// Whether one of them gives a name that `around` has around it. `skipped`: one that does not count.
    pub fn concerns(&self, around: &Around<'_>, skipped: Option<&str>) -> bool {
        let is_it = |name: &String| Some(name.as_str()) != skipped && self.of(name, around).next().is_some();
        self.sets.contains(&true) && around.item.all.iter().chain(around.found).any(is_it)
    }

    /// Those that give `name` for what `around` tells.
    fn of<'a>(&'a self, name: &str, around: &'a Around<'a>) -> impl Iterator<Item = usize> + use<'a, 'b> {
        let all = self.bound.names.get(name).into_iter().flatten();
        all.filter(|(set, module)| self.sets[*set] && around.sees(&self.bound.modules[*module])).map(|(set, _)| *set)
    }

    /// Those that give a name which `around` has around it, or `own` alone.
    pub fn conditions(&self, around: &Around<'_>, own: Option<&str>) -> Vec<&'b BTreeSet<Condition>> {
        let sets: BTreeSet<usize> = match own {
            Some(own) => self.of(own, around).collect(),
            None => around.item.all.iter().flat_map(|name| self.of(name, around)).collect(),
        };
        sets.into_iter().map(|set| &self.bound.sets[set]).collect()
    }
}

impl Bound {
    /// Adds those of `file`, the module `name`, which is part of its crate where `around` holds.
    pub fn add(&mut self, (file, name): (&str, Option<&str>), names: &BoundNames, around: &BTreeSet<Condition>, macros: &Macros) {
        let module = self.modules.len();
        self.modules.push(Module::of(file, name));
        for (behind, names) in names {
            let of_macros = behind.calls.iter().filter_map(|name| macros.get(name)).flatten();
            let conditions: BTreeSet<Condition> = behind.conditions.iter().chain(of_macros).chain(around).cloned().collect();
            if conditions.is_empty() {
                continue;
            }
            let set = self.sets.iter().position(|known| *known == conditions).unwrap_or_else(|| {
                self.sets.push(conditions);
                self.sets.len() - 1
            });
            names.iter().for_each(|name| self.names.entry(name.clone()).or_default().push((set, module)));
        }
    }

    fn held(&self, there: &Setting, (flags, is_set): (u64, IsSet<'_>)) -> Arc<Vec<bool>> {
        let mut known = self.known.borrow_mut();
        let held = || Arc::new(self.sets.iter().map(|conditions| conditions.iter().all(|one| there.holds(one, is_set))).collect());
        Arc::clone(known.entry((flags, there.clone())).or_insert_with(held))
    }

    /// The conditions that hold in one of two configurations beside the flags `flags` and not in the other one.
    pub fn between(&self, one: &Setting, other: &Setting, flags: (u64, IsSet<'_>)) -> Given<'_> {
        let (one, other) = (self.held(one, flags), self.held(other, flags));
        Given { bound: self, sets: one.iter().zip(&*other).map(|(one, other)| one != other).collect() }
    }

    /// Those that do not hold in `there`.
    pub fn missing(&self, there: &Setting, flags: (u64, IsSet<'_>)) -> Given<'_> {
        Given { bound: self, sets: self.held(there, flags).iter().map(|holds| !holds).collect() }
    }
}

/// The names in the `use`s of `tree`.
pub(super) fn names_imported(tree: &SyntaxTree<'_>) -> Words {
    let mut words = Words::default();
    tree.descendants(tree.root()).filter(|&node| tree.kind(node) == K::Use).for_each(|node| words.add(tree.text(node), true));
    words
}

/// The names in the item around each byte of `all`.
pub(super) fn names_around_all(tree: &SyntaxTree<'_>, all: impl Iterator<Item = usize>) -> Vec<Arc<Words>> {
    let mut known: Vec<(Range<usize>, Arc<Words>)> = Vec::new();
    all.map(|at| {
        if let Some((_, words)) = known.iter().find(|(range, _)| range.contains(&at)) {
            return Arc::clone(words);
        }
        let (range, words) = names_around(tree, at);
        let words = Arc::new(words);
        known.push((range, Arc::clone(&words)));
        words
    })
    .collect()
}

/// The names in the item around the byte `at`, and where that is.
fn names_around(tree: &SyntaxTree<'_>, at: usize) -> (Range<usize>, Words) {
    let node = tree.covering(at);
    let is_whole = |&node: &NodeId| matches!(tree.kind(node), K::Fn | K::Use | K::Struct | K::Enum | K::Union | K::Const | K::Static | K::TypeAlias | K::Trait | K::MacroCall);
    // The outermost one: a function in a function sees what is around it.
    let whole = std::iter::once(node).chain(tree.ancestors(node)).filter(is_whole).last();
    // Whole items can be in the call of a macro.
    let brackets = whole.filter(|&node| tree.kind(node) == K::MacroCall).and_then(|call| tree.child(call, K::TokenTree)).map(|brackets| tree.range(brackets));
    if let Some((start, text)) = brackets.and_then(|range| Some((range.start + 1, tree.src.get(range.start + 1..range.end.saturating_sub(1))?))) {
        let inside = ridx_syntax::parse(text);
        if (start..start + text.len()).contains(&at) && inside.children(inside.root()).any(|item| inside.kind(item).is_item()) {
            let (range, words) = names_around(&inside, at - start);
            return (range.start + start..range.end + start, words);
        }
    }
    let (range, mut words) = (whole.map_or(at..at, |node| tree.range(node)), Words::default());
    // An `impl` has a header for its members.
    for header in tree.ancestors(node).filter(|&node| tree.kind(node) == K::Impl) {
        words.add(tree.text(header).split('{').next().unwrap_or_default(), false);
    }
    words.add(&tree.src[range.clone()], whole.is_some_and(|node| tree.kind(node) == K::Use));
    (range, words)
}

#[cfg(test)]
mod tests {
    use super::super::conditions::{conditions_in, conditions_of_macros};
    use super::*;

    #[test]
    fn names_that_a_condition_gives() {
        let text = "#[cfg(windows)]\nuse win::{open, Handle as Raw};\nuse unix::shared;\ncfg_net! { pub mod tcp; #[cfg(loom)] pub fn park() {} }\nother! { fn free() {} }\n\
                    pub struct Config { pub size: u8, #[cfg(windows)] raw: u64 }\n#[cfg(loom)]\nimpl Lock for Mutex { fn lock(&self) { inner(); } }\nmod inline { #[cfg(windows)] pub const SIZE: u8 = 1; pub fn plain() {} }\n\
                    fn work() {\n    #[cfg(windows)]\n    let (pipe, mut at) = made();\n    #[cfg(loom)]\n    use mocked::Arc;\n    let used = 1;\n}\n";
        let macros = conditions_of_macros("macro_rules! cfg_net { ($($i:item)*) => { $(#[cfg(feature = \"net\")] $i)* } }\n");
        let mut bound = Bound::default();
        bound.add(("/a/src/net.rs", Some("net")), &bound_in(text), &BTreeSet::new(), &macros);
        let is_set = |_: &super::super::conditions::Flag| false;
        let with = |text: &str| Setting::default().with(&conditions_in(&format!("#[cfg({text})]")), &is_set).unwrap();
        let told = |bound: &Bound, one: &Setting, other: &Setting| {
            let given = bound.between(one, other, (0, &is_set));
            let mut names: Vec<&str> = bound.names.iter().filter(|(_, by)| by.iter().any(|(set, _)| given.sets[*set])).map(|(name, _)| name.as_str()).collect();
            names.sort_unstable();
            names.join(" ")
        };
        let none = Setting::default();
        assert_eq!(told(&bound, &none, &with("windows")), "Config Raw SIZE at open pipe raw");
        assert_eq!(told(&bound, &none, &with("feature = \"net\"")), "tcp");
        assert_eq!(told(&bound, &with("loom"), &with("all(loom, feature = \"net\")")), "park tcp");
        assert_eq!(told(&bound, &with("loom"), &none), "Arc Lock Mutex lock");
        assert_eq!(told(&bound, &none, &with("other")), "");
        // All of a file that another platform has.
        let mut of_file = Bound::default();
        of_file.add(("/a/src/sys/mod.rs", Some("sys")), &bound_in("use a::b;\npub fn poll() { c(); }\n"), &conditions_in("#[cfg(windows)]"), &macros);
        assert_eq!(told(&of_file, &none, &with("windows")), "b poll");
        // What counts for a name: another method does not, and neither does what a module has that it does not name.
        let concerns = |file: &str, item: &str, imports: &str, skipped: Option<&str>| {
            let (mut of_item, mut of_imports, found) = (Words::default(), Words::default(), HashSet::new());
            of_item.add(item, false);
            of_imports.add(imports, true);
            let around = Around { file, item: &of_item, imports: &of_imports, found: &found };
            (of_file.between(&none, &with("windows"), (0, &is_set)).concerns(&around, skipped), of_file.missing(&none, (0, &is_set)).conditions(&around, None).len())
        };
        assert_eq!(concerns("/a/src/lib.rs", "poll()", "", None), (false, 0));
        assert_eq!(concerns("/a/src/lib.rs", "sys.poll()", "", None), (false, 0));
        assert_eq!(concerns("/a/src/lib.rs", "sys :: poll()", "", None), (true, 1));
        assert_eq!(concerns("/a/src/lib.rs", "poll()", "use sys::*;", None), (true, 1));
        assert_eq!(concerns("/a/src/lib.rs", "poll()", "use sys::*;", Some("poll")), (false, 1));
        assert_eq!(concerns("/a/src/sys/mod.rs", "poll()", "", None), (true, 1));
        assert_eq!((concerns("/a/src/sys/a.rs", "poll()", "", None), concerns("/a/src/sys/a.rs", "super::poll()", "", None)), ((false, 0), (true, 1)));
    }

    #[test]
    fn names_of_the_item_around() {
        let text = "impl<T> Of<T> {\n    fn a(&self, of: B) { fn c() {} d() }\n    fn e() {}\n}\nuse f::{g, h};\n";
        let tree = ridx_syntax::parse(text);
        let around = |mark: &str| {
            let words = names_around(&tree, text.find(mark).unwrap()).1;
            let mut names: Vec<&str> = words.all.iter().map(String::as_str).collect();
            names.sort_unstable();
            (names.join(" "), words.paths.len())
        };
        assert_eq!([around("d()"), around("e()"), around("g,")], [("B Of T a c d of".to_string(), 0), ("Of T e".to_string(), 0), ("f g h".to_string(), 3)]);
    }
}
