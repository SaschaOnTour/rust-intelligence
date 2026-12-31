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
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree};
use std::collections::BTreeSet;
use std::ops::Range;

/// A name and where it is known.
struct Declared<'t> {
    name: &'t str,
    is_variable: bool,
    scope: Range<usize>,
}

/// What the function bodies of `tree` declare and import. A variable is known behind its `let`, an item in its whole block.
fn declared<'t>(tree: &'t SyntaxTree<'t>) -> Vec<Declared<'t>> {
    let scope = |node: NodeId| {
        let is_scope = |&node: &NodeId| matches!(tree.kind(node), K::BlockExpr | K::MatchArm | K::ClosureExpr | K::ForExpr | K::IfExpr | K::WhileExpr | K::Fn);
        tree.ancestors(node).find(is_scope).map(|node| tree.range(node))
    };
    let mut out = Vec::new();
    for node in tree.descendants(tree.root()) {
        let Some(parent) = tree.parent(node) else { continue };
        match (tree.kind(node), tree.kind(parent)) {
            (K::Name, K::IdentPat) => {
                let name = raw_names::of_token(tree.text(node));
                // `None => …` and `MAX => …` compare, they declare nothing.
                let Some(mut scope) = scope(node).filter(|_| !name.starts_with(char::is_uppercase)) else { continue };
                if let Some(statement) = tree.ancestors(node).take_while(|&up| tree.range(up) != scope).find(|&up| matches!(tree.kind(up), K::LetStmt | K::LetElse)) {
                    scope.start = tree.range(statement).end;
                }
                out.push(Declared { name, is_variable: true, scope });
            }
            (K::Name, _) => out.extend(scope(parent).map(|scope| Declared { name: raw_names::of_token(tree.text(node)), is_variable: false, scope })),
            (K::Use, _) => {
                let (text, Some(scope)) = (tree.text(node), scope(node)) else { continue };
                out.extend(tokens(text).into_iter().map(|(start, end)| Declared { name: raw_names::of_token(&text[start..end]), is_variable: false, scope: scope.clone() }));
            }
            _ => {}
        }
    }
    out
}

/// The names that `function` takes from outside, each with whether it starts a path (`io::Result`): variables hide no such name.
fn names_from_outside(function: &str) -> BTreeSet<(&str, bool)> {
    let tree = ridx_syntax::parse(function);
    let declared = declared(&tree);
    let masked = mask_comments_and_strings(function);
    let named = tokens(&masked).into_iter().filter_map(|(start, end)| {
        let (before, after) = (masked[..start].trim_end(), masked[end..].trim_start());
        let is_member = before.ends_with("::") || before.ends_with('.') && !before.ends_with("..");
        let is_path = after.starts_with("::");
        let is_label = after.starts_with(':') && !is_path;
        let name = raw_names::of_token(&function[start..end]);
        let is_declared = tree.kind(tree.covering(start)) == K::Name || declared.iter().any(|known| known.name == name && known.scope.contains(&start));
        (!is_member && !is_label && !is_declared).then_some((name, is_path))
    });
    named.collect()
}

/// Whether a name that the function at `function` takes from outside is another one at a call.
pub(crate) fn hides_a_name(doc: &str, function: Range<usize>, calls: &[usize]) -> bool {
    let from_outside = names_from_outside(&doc[function.clone()]);
    let tree = ridx_syntax::parse(doc);
    declared(&tree).iter().any(|known| {
        // What the function sees too means the same there.
        let is_new = !known.scope.contains(&function.start);
        let is_used = from_outside.contains(&(known.name, false)) || !known.is_variable && from_outside.contains(&(known.name, true));
        is_new && is_used && calls.iter().any(|call| known.scope.contains(call) && !function.contains(call))
    })
}

#[cfg(test)]
mod tests {
    use super::hides_a_name;

    fn hides(function: &str, caller: &str) -> bool {
        let doc = format!("{caller}\n{function}");
        let start = doc.rfind(function).unwrap();
        hides_a_name(&doc, start..doc.len(), &[doc.find(" f(").unwrap() + 1])
    }

    #[test]
    fn a_name_of_the_caller_hides_the_one_of_the_body() {
        let calls = "fn f(a: usize) -> usize { let n = len(a); n * MAX }";
        assert!(hides(calls, "fn g() { let len = len(1); f(2); }"));
        assert!(hides(calls, "fn g() { const MAX: usize = 3; f(2); }"));
        assert!(hides(calls, "fn g() { use other::MAX; f(2); }"));
        assert!(hides(calls, "fn g(len: usize) { let h = |a| { f(a); }; }"));
        assert!(hides(calls, "const X: usize = { const fn len(a: usize) -> usize { a } f(1) };"));
        assert!(hides("fn f(a: Id) {}", "fn g(a: Id) { struct Id; f(a); }"));
        assert!(hides("fn f(a: u8) -> u8 { let len = len(a); len }", "fn g(len: u8) { f(len); }"));
        assert!(hides("fn f(a: u8) -> u8 { { let len = a; } map(len) }", "fn g(len: u8) { f(len); }"));
    }

    #[test]
    fn other_names_of_the_caller_hide_nothing() {
        let calls = "fn f(a: usize) -> usize { let n = len(a); n * MAX }";
        assert!(!hides(calls, "fn g(a: usize) { let n = 1; f(n); }"));
        assert!(!hides(calls, "fn g(a: usize) { f(a); let len = 1; }"));
        assert!(!hides(calls, "fn g(a: usize) { { let len = 1; } f(a); }"));
        assert!(!hides("fn f(a: S) -> usize { a.len + io::size(S { max: 1 }) }", "fn g(io: u8, max: u8, len: u8) { f(s); }"));
        assert!(!hides("fn f(a: O) -> u8 { match a { None => 0, _ => 1 } }", "fn g(a: O) { match a { None => { f(None); } _ => {} } }"));
        let beside = "fn g() { fn len(a: usize) -> usize { a } fn f(a: usize) -> usize { len(a) } f(1); }";
        let start = beside.find("fn f").unwrap();
        assert!(!hides_a_name(beside, start..beside.find(" f(1)").unwrap(), &[beside.find("f(1)").unwrap()]));
    }
}
