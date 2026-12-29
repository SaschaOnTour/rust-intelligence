/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A macro variable is bound by one arm, even when the same spelling names a module.

use super::givers::place_in;
use super::places::range;
use super::uses::text_of;
use super::{byte_at, Asked, World};
use crate::lsp::editing::{atomic_write::is_readonly_dependency, ident::is_valid_rust_ident, rename_unindexed::build_workspace_edit_json};
use crate::lsp::error::{LspError, LspResult};
use ridx_format::raw_names;
use ridx_syntax::{name_res::macro_arms, NodeId, SyntaxKind as K, SyntaxTree, Token, TokenKind as T};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

fn variables(tokens: &[Token]) -> impl Iterator<Item = &Token> {
    let mut dollar = false;
    tokens.iter().filter(|t| !t.is_trivia()).filter(move |t| {
        let after = dollar;
        dollar = t.kind == T::Dollar;
        // Rust accepts keywords after a dollar, except the special path root `$crate`.
        after && (matches!(t.kind, T::Ident | T::RawIdent) || t.kind.is_keyword() && t.kind != T::Crate)
    })
}

fn refusal(file: &str, text: &str, at: usize, reason: &str) -> LspError {
    let line = place_in(text, at).0 + 1;
    LspError::request_failed(format!("Cannot rename a macro variable in line {line} of {file}: {reason}"))
}

/// A rename coming from an ordinary declaration must not edit a macro variable.
pub(super) fn check(tree: &SyntaxTree<'_>, item: NodeId, changed: &[usize], file: &str) -> LspResult<()> {
    if let Some(t) = variables(tree.tokens_of(item)).find(|t| changed.contains(&(t.start as usize))) {
        return Err(refusal(file, tree.src, t.start as usize, "it belongs to a macro arm"));
    }
    Ok(())
}

pub(super) fn rename(msg: &Value, world: &mut World<'_>) -> Option<LspResult<Value>> {
    let asked = Asked::of(msg);
    let at = asked.at?;
    let text = text_of(&asked, world);
    let word = raw_names::token_at(&text, byte_at(&text, at))?;
    if !text.contains("macro_rules") || !text[..word.start].contains('$') {
        return None;
    }
    let tree = ridx_syntax::parse(&text);
    let item = tree.descendants(tree.root()).find(|&i| tree.kind(i) == K::MacroRules && tree.range(i).contains(&word.start))?;
    let fail = |why| Some(Err(refusal(&asked.file, &text, word.start, why)));
    if !variables(tree.tokens_of(item)).any(|t| t.range() == word) {
        return None;
    }
    let new = msg["params"]["newName"].as_str()?;
    let file = Path::new(&asked.file);
    if is_readonly_dependency(file, world.mr.find_workspace_for_path(file)) {
        return fail("the dependency is read only");
    }
    if !is_valid_rust_ident(new) || matches!(new, "_" | "r#_") {
        return fail("invalid new name");
    }
    let bare = |t: &Token| t.text(&text).trim_start_matches("r#");
    let old = text[word.clone()].trim_start_matches("r#");
    let same = |t: &&Token| bare(t) == old;
    for (pattern, body) in macro_arms(&tree, item) {
        let all = || variables(pattern).chain(variables(body));
        if !all().any(|t| t.range() == word) {
            continue;
        }
        if variables(pattern).filter(same).count() != 1 || body.iter().any(|t| t.text(&text) == "macro_rules") {
            return fail("cannot identify one binding");
        }
        let code: Vec<_> = body.iter().filter(|t| !t.is_trivia()).collect();
        if code.windows(2).any(|p| p[0].kind == T::Dollar && matches!(p[1].kind, T::Dollar | T::LBrace)) {
            return fail("the arm uses a metavariable expression or escaped dollar");
        }
        if all().any(|t| bare(t) == new.trim_start_matches("r#") && !same(&t)) {
            return fail("that name is already taken in this arm");
        }
        let edits = all()
            .filter(same)
            .map(|t| {
                let r = range(place_in(&text, t.start as usize), place_in(&text, t.end as usize));
                json!({"range":r,"newText":new})
            })
            .collect();
        let uri = msg["params"]["textDocument"]["uri"].as_str()?.to_owned();
        return Some(Ok(build_workspace_edit_json(HashMap::from([(uri, edits)]), Vec::new(), world.ov)));
    }
    fail("cannot identify a complete macro arm")
}
