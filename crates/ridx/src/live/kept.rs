/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The items that a text of a file has in common with the one that was indexed. The index answers for these, with all that the compiler
//! knew: what a macro made of a call, the bounds of an `impl`. The others are read from the text.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use memmap2::Mmap;
use ridx_format::{DefKind, IndexReader};
use ridx_syntax::name_res::{CrateId, FileId, GlobalDefId, ItemDb, MacroRulesDef};
use ridx_syntax::sema_fn::norm_ident;
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree};

use super::module_items::{Changed, Item};
use super::places::{Places, Tokens};
use super::query_cfg::is_enabled_in;
use super::v5_db::RidxV5ItemDb;
use super::v5_ty_tables::TraitImplInfo;

/// What a text with other items than the indexed one has kept of that.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    places: Places,
    /// The bytes that those places have in the indexed text, in order.
    there: Vec<(u32, u32)>,
    edited: Vec<Edited>,
    /// Whether the text is the indexed one with other conditions, so that each item is where it was. It has a word for true or false in place of flags.
    pub has_other_conditions: bool,
}

/// An item that was edited since.
#[derive(Debug, Clone)]
struct Edited {
    /// The bytes that it had in the indexed text.
    bytes: Range<u32>,
    /// The names that are in it no more.
    lost: HashSet<String>,
    is_call: bool,
}

impl Edited {
    fn names(&self, at: u32, name: &str) -> bool {
        self.bytes.contains(&at) && !self.lost.contains(name)
    }
}

impl Kept {
    pub fn between(text: &SyntaxTree<'_>, indexed: &SyntaxTree<'_>) -> Self {
        let (mut here, mut there) = (Vec::new(), Vec::new());
        Item::collect(text, text.root(), &[0], &mut here);
        Item::collect(indexed, indexed.root(), &[0], &mut there);
        let mut by_key: HashMap<(u64, u64), VecDeque<usize>> = HashMap::new();
        for (at, item) in there.iter().enumerate() {
            by_key.entry((item.module(), item.key)).or_default().push_back(at);
        }
        let same: Vec<Option<usize>> = here.iter().map(|item| by_key.get_mut(&(item.module(), item.key))?.pop_front()).collect();
        let is_found: HashSet<usize> = same.iter().flatten().copied().collect();
        let new: Vec<&Item<'_, '_>> = here.iter().zip(&same).filter(|(_, same)| same.is_none()).map(|(item, _)| item).collect();
        let gone: Vec<&Item<'_, '_>> = there.iter().enumerate().filter(|(at, _)| !is_found.contains(at)).map(|(_, item)| item).collect();
        let is_flag = |(here, there): (u8, u8)| here == there || matches!(here, b'*' | b'_' | b' ');
        let has_other_conditions = text.src.len() == indexed.src.len() && text.src.bytes().zip(indexed.src.bytes()).all(is_flag);
        let mut kept = Self { has_other_conditions, ..Self::default() };
        if let Some(changed) = Changed::between((&here, &new), (&there, &gone)) {
            for (item, same) in here.iter().zip(same) {
                let Some(known) = same.map(|at| &there[at]) else { continue };
                if !changed.concerns(item) {
                    kept.places.extend(Places::between_tokens(&item.tokens, &known.tokens));
                } else if item.tree.kind(item.node) != K::MacroCall {
                    // Its names can stand for something else.
                    kept.add_edited(item, known);
                }
            }
            for item in new {
                let is_it = |was: &&&Item<'_, '_>| was.modules == item.modules && was.tree.kind(was.node) == item.tree.kind(item.node) && was.is_called_as(item);
                gone.iter().find(is_it).into_iter().for_each(|was| kept.add_edited(item, was));
            }
        }
        kept.places.sort();
        kept.there = kept.places.others();
        kept.add_calls(&here, &there);
        kept
    }

    /// Keeps those of the nodes `here` that were `there`: parts of an item that was edited elsewhere.
    fn add_same(&mut self, (tree, here): (&SyntaxTree<'_>, Vec<NodeId>), (indexed, there): (&SyntaxTree<'_>, Vec<NodeId>)) {
        let known: Vec<_> = there.into_iter().map(|node| Tokens::of_node(indexed, node)).collect();
        for node in here {
            let tokens = Tokens::of_node(tree, node);
            self.places.extend(known.iter().find(|known| known.key() == tokens.key()).and_then(|known| Places::between_tokens(&tokens, known)));
        }
    }

    /// Pairs the calls that were edited, or name what was: those of one macro, in their order.
    fn add_calls(&mut self, here: &[Item<'_, '_>], there: &[Item<'_, '_>]) {
        let is_call = |item: &&Item<'_, '_>| item.tree.kind(item.node) == K::MacroCall;
        let mut edited: Vec<&Item<'_, '_>> = here.iter().filter(is_call).filter(|item| self.places.of(item.start(), item.start() + 1).is_none()).collect();
        let gone: Vec<&Item<'_, '_>> = there.iter().filter(is_call).filter(|was| !self.has(was.start(), "")).collect();
        for was in gone {
            if let Some(at) = edited.iter().position(|item| item.modules == was.modules && item.part(K::Path) == was.part(K::Path)) {
                self.add_edited(edited.remove(at), was);
            }
        }
    }

    /// Keeps what is left of `was`, the item that `item` was before.
    fn add_edited(&mut self, item: &Item<'_, '_>, was: &Item<'_, '_>) {
        if was.part(K::GenericParamList) == item.part(K::GenericParamList) {
            let parts = |item: &Item<'_, '_>, kind| item.tree.children(item.node).filter(|&n| item.tree.kind(n) == kind).collect::<Vec<_>>();
            // What a derive made of a type is still there while the type is edited.
            self.add_same((item.tree, parts(item, K::Attr)), (was.tree, parts(was, K::Attr)));
            // So is what a macro made that is called in an `impl`.
            let calls = |item: &Item<'_, '_>| {
                let members = item.tree.child(item.node, K::ItemList).filter(|_| item.tree.kind(item.node) == K::Impl);
                members.into_iter().flat_map(|members| item.tree.children(members)).filter(|&n| item.tree.kind(n) == K::MacroCall).collect::<Vec<_>>()
            };
            self.add_same((item.tree, calls(item)), (was.tree, calls(was)));
        }
        let (range, named) = (was.tree.range(was.node), item.tokens.names().collect::<HashSet<_>>());
        let lost = was.tokens.names().filter(|name| !named.contains(name)).map(str::to_string).collect();
        self.edited.push(Edited { bytes: range.start as u32..range.end as u32, lost, is_call: was.tree.kind(was.node) == K::MacroCall });
    }

    /// The same for the text with `len` bytes more at the byte `at`.
    pub fn with_more(&self, at: u32, len: u32) -> Self {
        Self { places: self.places.with_more(at, len), there: self.there.clone(), edited: self.edited.clone(), has_other_conditions: false }
    }

    /// Where the bytes `start..end`, a token or a part of one, are in the indexed text. `None` in an item that is new.
    pub fn of(&self, start: u32, end: u32) -> Option<(u32, u32)> {
        self.places.of(start, end)
    }

    /// Where the bytes `start..end` of the indexed text are now, a token of an item that was not edited.
    pub fn here(&self, start: u32, end: u32) -> Option<(u32, u32)> {
        self.places.here(start, end)
    }

    /// Whether the item `name` at the byte `at` of the indexed text is still there. What the call of a macro made that was edited is,
    /// unless the call has lost its name.
    pub fn has(&self, at: u32, name: &str) -> bool {
        let run = self.there.get(self.there.partition_point(|&(_, end)| end <= at));
        run.is_some_and(|&(start, _)| start <= at) || self.edited.iter().any(|item| item.is_call && item.names(at, name))
    }

    /// Whether nothing is left of it: also no edited item with that name in it.
    fn is_gone(&self, at: u32, name: &str) -> bool {
        !self.has(at, name) && !self.edited.iter().any(|item| item.names(at, name))
    }
}

/// Whether an item whose name starts at the byte `before` is the one whose name starts at `start`. The index has `type` for `r#type`.
pub(super) fn is_name_at(before: u32, start: u32) -> bool {
    [start, start + 2].contains(&before)
}

impl RidxV5ItemDb<'_> {
    /// What the text that `file` has now has kept of the indexed one, when it has other items.
    pub(super) fn kept_of(&self, krate: CrateId, file: FileId) -> Option<&Kept> {
        let read = self.reading.filter(|text| text.file == file);
        read.or_else(|| self.changed_texts.get(&(krate, file)).map(|text| &*text.parsed))?.kept.as_deref()
    }

    /// Whether the index is not to be asked about `def`: it is gone from the text that its file has now, or it was edited in a text
    /// that tells what it is, that of any file of the crate that is asked about.
    pub(super) fn is_stale(&self, def: GlobalDefId) -> bool {
        !self.changed_texts.is_empty() && {
            let file = self.def_file(def);
            let is_told = self.reading.is_some_and(|text| text.file == file) || self.within.is_some_and(|(_, _, map)| map.krate == def.krate);
            let is_stale = |kept: &Kept| self.place_and_name(def, file).is_none_or(|(at, name)| if is_told { !kept.has(at, name) } else { kept.is_gone(at, name) });
            file.is_some() && self.kept_of(def.krate, file).is_some_and(is_stale)
        }
    }

    /// Whether the indexed module `module` can be the one that has `file` now. Its items were in another file, which is still there, when that is one for
    /// another configuration. A file that was compiled can include that one.
    pub(super) fn is_of_file(&self, module: GlobalDefId, file: FileId) -> bool {
        self.asks(module);
        let is_known = self.shards.get(module.krate.0 as usize).is_none_or(|shard| shard.file_map.contains(&file));
        is_known || self.file_of_module(module).is_none_or(|other| !self.src.path_of(other).is_file())
    }

    /// The file that the items of the indexed module `module` are in.
    pub(super) fn file_of_module(&self, module: GlobalDefId) -> Option<FileId> {
        self.asks(module);
        let items = self.shards.get(module.krate.0 as usize)?.items_of_module(module.index).iter();
        items.map(|&item| self.def_file(GlobalDefId::new(module.krate, item))).find(|file| file.is_some())
    }

    /// The index that has `def`, when it is to be asked about it.
    pub(super) fn reader_with(&self, def: GlobalDefId) -> Option<&IndexReader<Mmap>> {
        self.asks(def);
        self.ws.readers().get(def.krate.0 as usize).filter(|_| !self.is_stale(def))
    }

    pub(super) fn is_impl_stale(&self, imp: &TraitImplInfo) -> bool {
        let def = || self.ws.readers()[imp.r_idx as usize].impl_view(imp.impl_idx)?.def_index();
        !self.changed_texts.is_empty() && def().is_some_and(|def| self.is_stale(GlobalDefId::new(CrateId(imp.r_idx), def)))
    }

    /// The byte at which the name of `def` is in the text that `file` has now, when that is the indexed one with other conditions. The item there can be left
    /// out now, and another one can have its number.
    pub(super) fn place_before(&self, def: GlobalDefId, file: FileId) -> Option<u32> {
        let has_it = self.has_other_conditions(def.krate, file) && self.def_file(def) == file;
        self.place_and_name(def, file).filter(|_| has_it).map(|(at, _)| at)
    }

    /// Whether the conditions around the byte `at` of the text that `file` has now hold in `krate`.
    pub(super) fn is_compiled_at(&self, krate: CrateId, file: FileId, at: u32) -> bool {
        let text = self.reading.filter(|text| text.file == file).or_else(|| self.changed_texts.get(&(krate, file)).map(|text| &*text.parsed));
        text.is_none_or(|text| is_enabled_in(text.tree(), at, self, krate) && self.is_made_at(text.tree(), at, krate).unwrap_or(true))
    }

    /// Whether the macro that is called around the byte `at` of `text` makes something of that which its conditions leave there. `None` where no call is.
    fn is_made_at(&self, text: &SyntaxTree<'_>, at: u32, krate: CrateId) -> Option<bool> {
        let node = text.covering(at as usize);
        let call = std::iter::once(node).chain(text.ancestors(node)).find(|&node| text.kind(node) == K::MacroCall)?;
        let brackets = text.range(text.child(call, K::TokenTree)?);
        let inside = text.src.get(brackets.start + 1..brackets.end.saturating_sub(1))?;
        let (body, of) = self.macro_rules_with_crate(krate, "crate", text.text(text.child(call, K::Path)?).trim())?;
        let mut spans = Vec::new();
        let made = MacroRulesDef::of_body(body)?.expand_with_spans(inside, brackets.start as u32 + 1, of, &mut spans)?;
        let (made, mut there) = (ridx_syntax::parse(&made), spans.iter().filter(|span| (span.orig_start..span.orig_start + span.exp_end - span.exp_start).contains(&at)));
        Some(there.any(|span| {
            let at = span.exp_start + at - span.orig_start;
            is_enabled_in(&made, at, self, krate) && self.is_made_at(&made, at, krate).unwrap_or(true)
        }))
    }

    /// Whether no other condition leaves `def` out of the text that its file has now.
    pub(super) fn is_there(&self, def: GlobalDefId) -> bool {
        self.changed_texts.is_empty() || {
            let file = self.def_file(def);
            self.place_before(def, file).is_none_or(|at| self.is_compiled_at(def.krate, file, at))
        }
    }

    pub(super) fn has_kept(&self, def: GlobalDefId, file: FileId) -> bool {
        self.kept_of(def.krate, file).zip(self.place_and_name(def, file)).is_some_and(|(kept, (at, name))| kept.has(at, name))
    }

    /// The byte of the indexed text of `file` at which `def` is declared, and its name. An `impl` has none.
    fn place_and_name(&self, def: GlobalDefId, file: FileId) -> Option<(u32, &str)> {
        let reader = self.ws.readers().get(def.krate.0 as usize)?;
        let entry = reader.definitions().get(def.index as usize)?;
        let name = if DefKind::from(entry.kind) == DefKind::Impl { "" } else { norm_ident(reader.get_str(entry.name_offset())) };
        let (text, span) = (self.src.files.get(file.0 as usize)?, entry.span());
        Some((text.lines.to_byte(&text.text, span.start_line(), span.start_col())?, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ridx_syntax::parse;

    const INDEXED: &str = "use a::First;\n#[derive(Clone)]\npub struct One {\n    a: u8,\n}\nimpl One {\n    fn get(&self) -> u8 {\n        self.a\n    }\n}\nmod inner {\n    pub fn deep() {}\n}\nmade! {\n    struct Two { b: First }\n    struct Three;\n}\nfn last(first: First) {}\n";

    /// Which of `needles`, each once in the indexed text, are in what `text` has kept.
    fn kept(text: &str, needles: &[&'static str]) -> Vec<&'static str> {
        let found = Kept::between(&parse(text), &parse(INDEXED));
        needles.iter().copied().filter(|needle| found.has(INDEXED.find(needle).unwrap() as u32, needle)).collect()
    }

    #[test]
    fn what_was_not_edited_is_kept() {
        let all = ["One", "get", "deep", "Two", "Three", "last"];
        let added = format!("pub fn added() -> u8 {{ 1 }}\n{INDEXED}");
        assert_eq!(kept(&added, &all), all);
        // Also with a body that was edited, and in another order.
        assert_eq!(kept(&added.replace("self.a\n", "self.a + 1\n"), &all), all);
        let last = "fn last(first: First) {}\n";
        assert_eq!(kept(&format!("{last}{}", INDEXED.replace(last, "")), &all), all);
        let found = Kept::between(&parse(&added), &parse(INDEXED));
        let (here, there) = (added.find("deep").unwrap() as u32, INDEXED.find("deep").unwrap() as u32);
        assert_eq!((found.of(here, here + 4), found.of(8, 13)), (Some((there, there + 4)), None));
    }

    #[test]
    fn an_edited_item_is_read_from_the_text() {
        let field = INDEXED.replace("a: u8,", "a: u8,\n    c: u8,");
        // The derive is still what it was, and the impl.
        assert_eq!(kept(&field, &["Clone", "pub struct One", "get", "last"]), ["Clone", "get", "last"]);
        // Of an edited call what it still names.
        assert_eq!(kept(&INDEXED.replace("struct Three;", "struct Four;"), &["Two", "Three", "last"]), ["Two", "last"]);
        // What a call made in an `impl` whose other members were edited.
        let indexed = "impl One {\n    made! { fn from() }\n    fn get(&self) {}\n}\n";
        let found = Kept::between(&parse(&indexed.replace("get(&self)", "get(&self, by: u8)")), &parse(indexed));
        assert_eq!(["from", "get"].map(|name| found.has(indexed.find(name).unwrap() as u32, name)), [true, false]);
        // The name of an import that was edited is another item, wherever it is used.
        assert_eq!(kept(&INDEXED.replace("a::First", "b::First"), &["get", "Two", "last"]), ["get", "Two"]);
        assert_eq!(kept(&INDEXED.replace("a::First", "b::*"), &["get", "Two", "last"]), ["Two"]);
        // What the derives of an item made whose names can be others now is still there.
        assert_eq!(kept(&INDEXED.replace("use a::First;", "use a::First;\nuse b::*;"), &["Clone", "pub struct One", "get", "Two", "last"]), ["Clone", "Two"]);
        // What a module imports for itself concerns its own items.
        let tests = format!("{INDEXED}mod tests {{\n    use super::*;\n    use a::First;\n    fn test() {{}}\n}}\n");
        assert_eq!(kept(&tests, &["get", "deep", "Two", "last"]), ["get", "deep", "Two", "last"]);
        assert_eq!(kept(&tests.replace("use a::First;\n    fn", "pub use a::First;\n    fn"), &["get", "Two", "last"]), ["get", "Two"]);
        assert_eq!(kept(&INDEXED.replace("mod inner {", "mod inner {\n    use super::*;"), &["get", "deep", "last"]), ["get", "last"]);
        // Also by another name, which other modules see.
        let indexed = "mod a {\n    use x::Foo;\n    pub use Foo as Bar;\n    pub type Own = Foo;\n}\nfn bar(by: a::Bar) {}\nfn own(by: a::Own) {}\nfn none() {}\n";
        let found = Kept::between(&parse(&indexed.replace("x::Foo", "y::Foo")), &parse(indexed));
        let is_kept = |name: &str| found.has(indexed.find(&format!("fn {name}")).unwrap() as u32 + 3, name);
        assert_eq!(["bar", "own", "none"].map(is_kept), [false, false, true]);
        // So is one that is declared now.
        assert_eq!(kept(&format!("struct First;\n{INDEXED}"), &["get", "Two", "last"]), ["get", "Two"]);
    }

    #[test]
    fn a_module_counts_for_its_items() {
        let indexed = "mod one {\n    pub struct Same;\n    fn uses(same: Same) {}\n    fn alone() {}\n}\nmod two {\n    pub struct Same;\n    fn also(r#type: u8) {}\n}\n";
        let kept = |text: &str, needle: &str| Kept::between(&parse(text), &parse(indexed)).has(indexed.find(needle).unwrap() as u32, needle);
        assert!(kept(&format!("fn more() {{}}\n{indexed}"), "uses") && kept(&indexed.replace("fn also", "fn other() {}\n    fn also"), "uses"));
        // The other module still has one of that name.
        assert!(!kept(&indexed.replacen("pub struct Same;", "", 1), "uses"));
        let left_out = indexed.replace("mod two", "#[cfg(any())]\nmod two");
        assert!(kept(&left_out, "alone") && !kept(&left_out, "also"));
        let gone = |text: &str| Kept::between(&parse(text), &parse(indexed)).is_gone(indexed.find("r#type").unwrap() as u32, "type");
        assert!(!gone(&indexed.replace("r#type: u8", "r#type: u16")) && gone(&indexed.replace("r#type: u8", "kind: u8")));
    }

    #[test]
    fn an_edited_item_of_another_file_has_what_it_still_names() {
        let is_gone = |text: &str, needle: &str| {
            let name = needle.split(|c: char| !c.is_alphanumeric()).next().unwrap();
            Kept::between(&parse(text), &parse(INDEXED)).is_gone(INDEXED.find(needle).unwrap() as u32, name)
        };
        assert!(!is_gone(INDEXED, "a: u8"));
        assert!(!is_gone(&INDEXED.replace("a: u8,", "a: u8,\n    c: u8,"), "a: u8"));
        assert!(is_gone(&INDEXED.replace("a: u8,", "c: u8,"), "a: u8"));
        assert!(!is_gone(&INDEXED.replace("fn get(&self) -> u8", "fn get(&self, by: u8) -> u8"), "get"));
        assert!(is_gone(&INDEXED.replace("fn get(&self)", "fn got(&self)"), "get"));
        assert!(is_gone(&INDEXED.replace("fn last(first: First) {}\n", ""), "last"));
    }
}
