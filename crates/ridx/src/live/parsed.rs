/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A text of a file with its syntax tree and what it has in common with the text that was indexed.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use ridx_syntax::name_res::FileId;
use ridx_syntax::sema_fn::norm_ident;
use ridx_syntax::{parse, parse_for_offset, OwnedTree, SyntaxTree, TokenKind};

use super::kept::Kept;
use super::meta::LineIndex;
use super::places::Places;
use super::v5_ty_tables::fnv1a_str;

/// The [`CachedParsed::text_hash`] of the text that was indexed.
pub(crate) const AS_INDEXED: u64 = u64::MAX;

/// A text of a file, parsed.
pub(crate) struct CachedParsed {
    pub file: FileId,
    pub text_hash: u64,
    pub src: Arc<String>,
    pub lines: LineIndex,
    /// Made when it is asked for, if this has none.
    tree: OnceLock<OwnedTree>,
    /// The bytes of the item that the text was parsed around. None when all of it was parsed.
    focus: Option<(u32, u32)>,
    /// Where its tokens are in the text that the definitions of its items were read from.
    pub places: Arc<Places>,
    /// Whether that is the text that was indexed: the index knows its definitions by their places there.
    pub has_indexed_items: bool,
    /// The items that it has in common with that text, when it has others too.
    pub kept: Option<Arc<Kept>>,
    /// The names behind each `mod` in it, once they are asked for.
    modules: Arc<OnceLock<HashSet<String>>>,
}

impl CachedParsed {
    /// The file as it was indexed. With `focus`, only what is around that byte is parsed in full.
    pub fn indexed(file: FileId, src: Arc<String>, lines: LineIndex, focus: Option<u32>) -> Self {
        let mut item = None;
        let tree = OwnedTree::new(Arc::clone(&src), |text| {
            let Some(at) = focus else { return parse(text) };
            let (tree, around) = parse_for_offset(text, at);
            item = around;
            tree
        });
        let places = Arc::new(Places::same(src.len()));
        Self { file, text_hash: AS_INDEXED, src, lines, tree: tree.into(), focus: item, places, has_indexed_items: true, kept: None, modules: Arc::default() }
    }

    /// The file with another text than `known`, the one that the definitions of its items were read from.
    pub fn edited(src: Arc<String>, known: &Self) -> Self {
        let (text_hash, lines) = (fnv1a_str(&src), LineIndex::new(&src));
        let tree = OwnedTree::new(Arc::clone(&src), parse);
        let places = Places::between(tree.tree(), known.tree());
        Self {
            file: known.file,
            text_hash,
            src,
            lines,
            tree: tree.into(),
            focus: None,
            has_indexed_items: known.has_indexed_items && places.is_some(),
            places: Arc::new(places.unwrap_or_default()),
            kept: None,
            modules: Arc::default(),
        }
    }

    /// The text with `more` written at the byte `at`. Whatever that is, all others of its items stay what they are.
    pub fn with_more(&self, at: usize, more: &str) -> Option<Self> {
        let (before, after) = self.src.split_at_checked(at)?;
        let src = Arc::new([before, more, after].concat());
        let (at, len) = (at as u32, more.len() as u32);
        Some(Self {
            file: self.file,
            text_hash: fnv1a_str(&src),
            lines: LineIndex::new(&src),
            tree: OnceLock::new(),
            src,
            focus: None,
            places: Arc::new(self.places.with_more(at, len)),
            has_indexed_items: self.has_indexed_items,
            kept: self.kept.as_ref().map(|kept| Arc::new(kept.with_more(at, len))),
            modules: Arc::default(),
        })
    }

    /// With what it has kept of `indexed`, the text that was indexed.
    pub fn beside(mut self, indexed: &Self) -> Self {
        if !self.has_indexed_items {
            self.kept = Some(Arc::new(Kept::between(self.tree(), indexed.tree())));
        }
        self
    }

    pub fn is_indexed(&self) -> bool {
        self.text_hash == AS_INDEXED
    }

    /// Whether what was parsed is enough for a question about the byte `at`, or about the whole file.
    pub fn is_enough(&self, at: Option<u32>) -> bool {
        self.focus.is_none_or(|(start, end)| at.is_some_and(|at| start <= at && at <= end))
    }

    pub fn tree(&self) -> &SyntaxTree<'_> {
        self.tree.get_or_init(|| OwnedTree::new(Arc::clone(&self.src), parse)).tree()
    }

    /// The same without the tree, which takes most of the memory.
    pub fn without_tree(&self) -> Self {
        let (src, lines, places, kept, modules) = (Arc::clone(&self.src), self.lines.clone(), Arc::clone(&self.places), self.kept.clone(), Arc::clone(&self.modules));
        let has_indexed_items = self.has_indexed_items;
        Self { file: self.file, text_hash: self.text_hash, src, lines, tree: OnceLock::new(), focus: None, places, has_indexed_items, kept, modules }
    }

    /// Whether `name` stands behind a `mod` in it.
    pub fn has_module(&self, name: &str) -> bool {
        let modules = self.modules.get_or_init(|| {
            let mut tokens = self.tree().tokens.iter().filter(|token| !token.is_trivia());
            let mut found = HashSet::new();
            while tokens.any(|token| token.kind == TokenKind::Mod) {
                found.extend(tokens.clone().next().map(|name| norm_ident(name.text(&self.src)).to_string()));
            }
            found
        });
        modules.contains(name)
    }
}
