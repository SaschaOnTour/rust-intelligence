/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Positional labels and function-valued fields need more than a digit replacement.

use crate::lsp::editing::action_struct_conv_fields::RawEdit;
use ridx_syntax::{SyntaxKind as K, SyntaxTree};

/// Numeric labels in `T { 0: a, .. }` become ordinary field names, whether this is a pattern or an expression.
/// Only inspect direct fields of this record. An inner record can be of a different type.
pub(crate) fn record(tree: &SyntaxTree<'_>, brace: usize, count: usize, edits: &mut Vec<RawEdit>) -> Option<()> {
    let record = tree.covering(brace);
    let list = match tree.kind(record) {
        K::RecordExprFieldList | K::RecordPat => record,
        K::RecordExpr => tree.child(record, K::RecordExprFieldList)?,
        // The brace starts a body after `-> S`, `impl S` or a control-flow header.
        K::BlockExpr | K::ItemList | K::MatchArmList => return Some(()),
        _ => return None,
    };
    for field in tree.children(list).filter(|&n| matches!(tree.kind(n), K::RecordExprField | K::RecordPatField)) {
        let (_, number) = tree.own_tokens(field).find(|(_, t)| t.kind == ridx_syntax::TokenKind::Int)?;
        let text = number.text(tree.src);
        let idx = text.parse::<usize>().ok()?;
        if idx >= count {
            return None;
        }
        edits.push((number.start as usize, number.end as usize, format!("field{}", idx + 1)));
    }
    Some(())
}

/// Rust parses `v.field1(x)` as a method call. Keep the receiver inside the parentheses too.
pub(crate) fn callable(tree: &SyntaxTree<'_>, masked: &str, edits: &mut Vec<RawEdit>) -> Option<()> {
    let mut opens = Vec::new();
    for (lo, hi, name) in edits.iter_mut() {
        if !name.starts_with("field") || !masked[*hi..].trim_start().starts_with('(') {
            continue;
        }
        let field = tree.covering(*lo);
        if tree.kind(field) != K::FieldExpr || tree.range(field).end != *hi {
            return None;
        }
        let start = tree.range(field).start;
        opens.push((start, start, "(".to_string()));
        name.push(')');
    }
    edits.extend(opens);
    Some(())
}
