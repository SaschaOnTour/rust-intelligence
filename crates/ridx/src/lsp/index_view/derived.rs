/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The generated methods at the names of traits in a derive.

use super::places::{place_at, Place};
use super::target::Item;
use super::typed::{name_of, Texts};
use super::{byte_at, byte_of_place};
use crate::lsp::navigation::live_db_for;
use ridx_format::{raw_names, DefKind, ResolvedDefinition};
use ridx_syntax::SyntaxKind as K;

impl<'a> Texts<'a> {
    pub(super) fn generated_at(&self, file: &str, start: Place, name: &str) -> Option<ResolvedDefinition<'a>> {
        let (line, col) = if let Some(moved) = self.files.get(file) {
            let (before, _) = moved.name_before(start)?;
            super::visibilities::line_and_col(&moved.indexed, byte_at(&moved.indexed, before))
        } else {
            let text = self.text_now(file)?;
            super::visibilities::line_and_col(&text, byte_at(&text, start))
        };
        self.ws.method_at(file, line + 1, col, name).filter(|def| def.is_macro_expansion || self.ws.is_made(def))
    }

    pub(super) fn with_derive(&self, file: &str, at: usize, found: Option<Item<'a>>) -> Option<Item<'a>> {
        if self.files.is_empty() {
            return found;
        }
        let method = match &found {
            Some(Ok(def)) if def.kind == DefKind::AssocFn && !def.is_macro_expansion && !def.path.starts_with('<') => Some(def),
            None => None,
            _ => return found,
        };
        self.derived_method(file, at, method).map(Ok).or(found)
    }

    fn derived_method(&self, file: &str, at: usize, method: Option<&ResolvedDefinition<'_>>) -> Option<ResolvedDefinition<'a>> {
        let receiver = live_db_for(self.ws).lock().unwrap_or_else(|e| e.into_inner()).receiver_type(self.ws, file, at, self.now)?;
        let owner = match self.known_target(receiver)? {
            Ok(def) => self.place_now(&def)?,
            Err(place) => place,
        };
        let called = self.text_now(file)?;
        let name = raw_names::of_token(&called[raw_names::token_at(&called, at)?]);
        let file = name_of(&owner.file);
        let text = self.text_now(&file)?;
        if !text.contains("derive") {
            return None;
        }
        if owner.line == 0 {
            return None;
        }
        let ty = byte_of_place(&text, &owner);
        let tree = ridx_syntax::parse(&text);
        let node = tree.ancestors(tree.covering(ty)).find(|&n| matches!(tree.kind(n), K::Struct | K::Union | K::Enum))?;
        let mut answer = None;
        for attr in tree.children(node).filter(|&n| tree.kind(n) == K::Attr) {
            let mut tokens = tree.tokens_of(attr).iter().filter(|t| !t.is_trivia());
            if !tokens.nth(2).is_some_and(|t| t.text(&text) == "derive") {
                continue;
            }
            for token in tokens.filter(|t| matches!(t.kind, ridx_syntax::TokenKind::Ident | ridx_syntax::TokenKind::RawIdent)) {
                let Some(def) = self.generated_at(&file, place_at(&text, token.start as usize), name) else { continue };
                if let Some(method) = method {
                    let Some(declared) = self.ws.find_trait_item_declaration(&def) else { continue };
                    if !self.ws.is_same_declaration(method, &declared) {
                        continue;
                    }
                }
                if answer.is_some() {
                    return None;
                }
                answer = Some(def);
            }
        }
        answer
    }
}
