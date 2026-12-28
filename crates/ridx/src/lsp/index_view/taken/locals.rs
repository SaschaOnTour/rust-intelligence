/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! If an edited and an untouched name now share a local declaration, one of them was captured.

use super::{Rename, K};
use crate::lsp::navigation::variable::places_in_text;
use crate::overlay::DocumentOverlay;

pub(super) fn capture(r: &Rename<'_>, uri: &str, file: &str) -> Option<usize> {
    let tree = &r.tree;
    let mut document = None;
    let mut parameters = Vec::new();
    for &at in r.changed.union(&r.existing) {
        let node = tree.covering(at);
        let Some(parent) = tree.parent(node) else { continue };
        let parameter = match tree.kind(parent) {
            K::IdentPat => tree.ancestors(parent).find(|&p| matches!(tree.kind(p), K::ParamList | K::LetStmt | K::MatchArm | K::ForExpr | K::BlockExpr)),
            K::TypeParam | K::ConstParam | K::LifetimeParam => tree.parent(parent),
            _ if tree.src[at..].starts_with('\'') => None,
            _ => continue,
        };
        if let Some(list) = parameter.filter(|&p| matches!(tree.kind(p), K::ParamList | K::GenericParamList)) {
            for &(known, pos) in &parameters {
                if known == list && r.changed.contains(&at) != r.changed.contains(&pos) && r.together(pos, at) {
                    return Some(if r.changed.contains(&at) { pos } else { at });
                }
            }
            parameters.push((list, at));
        }
        let doc = document.get_or_insert_with(|| DocumentOverlay::new(uri, file, 1, tree.src.to_string()));
        let (line, col) = doc.byte_to_char_line_col(at);
        let places = places_in_text(None, doc, line, col);
        for (l, c, ..) in places.all {
            let pos = doc.line_char_col_to_byte(l, c);
            if ridx_format::raw_names::token_at(tree.src, pos)
                .and_then(|word| tree.src[word.end..].trim_start().strip_prefix('!'))
                .is_some_and(|tail| tail.trim_start().starts_with(['(', '[', '{']))
            {
                continue;
            }
            if r.changed.contains(&pos) != r.changed.contains(&at) && r.together(at, pos) {
                return Some(if r.changed.contains(&at) { pos } else { at });
            }
        }
    }
    None
}
