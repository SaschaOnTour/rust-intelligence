/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names of an inlined body that mean something else where the function is called: `let len = len(a);` hides the function `len` from what follows.

use super::action_inline_callers_qualify::tokens;
use super::action_parse::mask_comments_and_strings;
use ridx_format::raw_names;
use ridx_syntax::{NodeId, SyntaxKind, SyntaxTree};
use std::collections::BTreeSet;
use std::ops::Range;

/// The names that `function` takes from outside, each with whether it starts a path (`io::Result`). One that the body binds is left out, unless it is called.
fn names_from_outside(function: &str) -> BTreeSet<(&str, bool)> {
    let tree = ridx_syntax::parse(function);
    let bound: BTreeSet<&str> = names_in(&tree, tree.root()).map(|(name, _)| name).collect();
    let masked = mask_comments_and_strings(function);
    let named = tokens(&masked).into_iter().filter_map(|(start, end)| {
        let (before, after) = (masked[..start].trim_end(), masked[end..].trim_start());
        let is_member = before.ends_with("::") || before.ends_with('.') && !before.ends_with("..");
        let is_path = after.starts_with("::");
        let is_label = after.starts_with(':') && !is_path;
        let name = raw_names::of_token(&function[start..end]);
        (!is_member && !is_label && (!bound.contains(name) || after.starts_with('('))).then_some((name, is_path))
    });
    let own = tree.children(tree.root()).find_map(|item| tree.child(item, SyntaxKind::Name)).map(|name| raw_names::of_token(tree.text(name)));
    named.filter(|(name, _)| Some(*name) != own).collect()
}

/// The names declared below `node`, each with whether it is a variable.
fn names_in<'t>(tree: &'t SyntaxTree<'t>, node: NodeId) -> impl Iterator<Item = (&'t str, bool)> + 't {
    let names = tree.descendants(node).filter(|&name| tree.kind(name) == SyntaxKind::Name);
    names.map(|name| (raw_names::of_token(tree.text(name)), tree.parent(name).is_some_and(|parent| tree.kind(parent) == SyntaxKind::IdentPat)))
}

/// Whether a call at one of `calls` stands in a function that declares or imports a name the function at `function` takes from outside.
pub(crate) fn hides_a_name(doc: &str, function: Range<usize>, calls: &[usize]) -> bool {
    let from_outside = names_from_outside(&doc[function.clone()]);
    let is_hidden = |name: &str, is_variable: bool| from_outside.contains(&(name, false)) || !is_variable && from_outside.contains(&(name, true));
    let tree = ridx_syntax::parse(doc);
    let callers: BTreeSet<u32> = calls.iter().filter(|call| !function.contains(call)).filter_map(|&call| tree.covering_of(call, SyntaxKind::Fn)).map(|caller| caller.0).collect();
    callers.into_iter().map(NodeId).any(|caller| {
        let own = tree.child(caller, SyntaxKind::Name).map(|name| tree.range(name));
        let is_declared = tree.descendants(caller).filter(|&name| tree.kind(name) == SyntaxKind::Name && Some(tree.range(name)) != own).any(|name| {
            let is_variable = tree.parent(name).is_some_and(|parent| tree.kind(parent) == SyntaxKind::IdentPat);
            !function.contains(&tree.range(name).start) && is_hidden(raw_names::of_token(tree.text(name)), is_variable)
        });
        let imports = || tree.descendants(caller).filter(|&node| tree.kind(node) == SyntaxKind::Use);
        is_declared || imports().any(|node| tokens(tree.text(node)).into_iter().any(|(start, end)| is_hidden(raw_names::of_token(&tree.text(node)[start..end]), false)))
    })
}

#[cfg(test)]
mod tests {
    use super::hides_a_name;

    fn hides(function: &str, caller: &str) -> bool {
        let doc = format!("{function}\n{caller}");
        hides_a_name(&doc, 0..function.len(), &[doc.rfind("f(").unwrap()])
    }

    #[test]
    fn a_name_of_the_caller_hides_the_one_of_the_body() {
        let calls = "fn f(a: usize) -> usize { let n = len(a); n * MAX }";
        assert!(hides(calls, "fn g() { let len = len(1); f(2); }"));
        assert!(hides(calls, "fn g() { const MAX: usize = 3; f(2); }"));
        assert!(hides(calls, "fn g() { use other::MAX; f(2); }"));
        assert!(hides("fn f(a: Id) {}", "fn g(a: Id) { struct Id; f(a); }"));
        assert!(hides("fn f(a: u8) -> u8 { let len = len(a); len }", "fn g(len: u8) { f(len); }"));
        assert!(!hides(calls, "fn g(a: usize) { let n = 1; f(n); }"));
        assert!(!hides("fn f(a: S) -> usize { a.len + io::size(S { max: 1 }) }", "fn g(io: u8, max: u8, len: u8) { f(s); }"));
    }
}
