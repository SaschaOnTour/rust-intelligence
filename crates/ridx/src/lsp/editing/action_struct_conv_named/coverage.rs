/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The index can miss a constructor nested in a generic item. A partial edit then leaves an old call
//! or field read. Let the local rewrite try instead, under its stricter rules for unindexed uses.

use super::{raw_names, ParsedCursorItem, Work};
use crate::lsp::editing::action_default_scope::enclosing_module_span;
use crate::lsp::editing::action_struct_conv_helpers::{collect_typed_locals, find_impl_body_spans_for, receiver_is_proven_owner, skip_optional_turbofish};

pub(super) fn complete(masked: &str, item: &ParsedCursorItem, work: &Work, arity: usize) -> bool {
    let (lo, hi) = item.enclosing_block.unwrap_or_else(|| enclosing_module_span(masked, item.decl_start_byte));
    let scope = &masked[lo..hi];
    let impls = find_impl_body_spans_for(&work.src, masked, lo, hi, &item.name);
    let own_impl = |i: usize| impls.iter().any(|&(a, b)| a < i && i < b);
    for name in [&*item.name, "Self"] {
        for at in raw_names::places(scope, name) {
            let start = lo + at.start;
            if start == item.name_byte || (name == "Self" && !own_impl(start)) || masked[..start].trim_end().ends_with('.') {
                continue;
            }
            let (_, end) = skip_optional_turbofish(&work.src, masked, lo + at.end);
            let next = masked[end..].trim_start();
            if next.starts_with('(') && !work.ctors.iter().any(|&(_, open)| open == masked.len() - next.len()) {
                return false;
            }
        }
    }
    let locals = collect_typed_locals(scope, &item.name);
    for (offset, _) in scope.match_indices('.') {
        let dot = lo + offset;
        let tail = masked[dot + 1..].trim_start();
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || masked[..dot].ends_with('.') || !tail[..digits].parse::<usize>().is_ok_and(|idx| idx < arity) {
            continue;
        }
        if receiver_is_proven_owner(masked, lo, dot, own_impl(dot), &locals) && !work.edits.iter().any(|e| e.0 == masked.len() - tail.len()) {
            return false;
        }
    }
    true
}
