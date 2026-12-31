/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Record literals cannot stand bare at the head of an if, while, match or for expression.
//! Use the original call node to keep the complete path and distinguish patterns from expressions.

use ridx_syntax::{SyntaxKind as K, SyntaxTree};

pub(crate) fn paren_start(tree: &SyntaxTree<'_>, open: usize) -> Option<usize> {
    let args = tree.covering(open);
    if tree.kind(args) != K::ArgList {
        return None;
    }
    let call = tree.parent(args)?;
    if tree.kind(call) != K::CallExpr {
        return None;
    }
    let mut child = call;
    for node in tree.ancestors(call) {
        match tree.kind(node) {
            K::IfExpr | K::WhileExpr | K::ForExpr | K::MatchExpr => return Some(tree.range(call).start),
            K::ArgList | K::ArrayExpr | K::TupleExpr | K::ParenExpr | K::BlockExpr | K::MatchArm | K::MatchGuard | K::RecordExpr | K::ReturnExpr => return None,
            K::IndexExpr if tree.children(node).next() != Some(child) => return None,
            _ => child = node,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::paren_start;

    fn wraps(src: &str, ctor: &str) -> bool {
        let start = src.find(ctor).unwrap();
        let tree = ridx_syntax::parse(src);
        let p = paren_start(&tree, start + ctor.find('(').unwrap());
        assert!(p.is_none_or(|at| at == start), "{src}");
        p.is_some()
    }

    #[test]
    fn expressions_in_heads_are_wrapped() {
        for (src, ctor) in [
            ("fn f(v: V) { if v >= V(1, 59) { } }", "V(1, 59)"),
            ("fn f() { g(if ::foo::C(0) == x { 1 } else { 2 }); }", "::foo::C(0)"),
            ("fn f() { if foo::<A, B>() == r#mod::C(0) {} }", "r#mod::C(0)"),
            ("fn f() { if { true } && C(0) == x {} }", "C(0)"),
            ("fn f(d: C) { if d > C(0) {} }", "C(0)"),
            ("fn f(d: C) { while d != C(0) {} }", "C(0)"),
            ("fn f(d: C) { match C(0) { _ => {} } }", "C(0)"),
            ("fn f() { for x in m::C(0) {} }", "m::C(0)"),
            ("fn f(o: Option<C>) { if let Some(_) = o && o == Some(C(0)) {} else if o.is_none() && C(1) == x {} }", "C(1)"),
            ("fn f(o: C) { if let C(_) = o && o == crate::C(2) {} }", "crate::C(2)"),
        ] {
            assert!(wraps(src, ctor), "{src}");
        }
    }

    #[test]
    fn patterns_guards_and_bracketed_stay() {
        for (src, ctor) in [
            ("fn f(o: C) { if let C(x) = o {} }", "C(x)"),
            ("fn f(o: C) { while let Some(C(x)) = o {} }", "C(x)"),
            ("fn f(v: Vec<C>) { for C(x) in v {} }", "C(x)"),
            ("fn f(o: C) { match o { C(x) => {} } }", "C(x)"),
            ("fn f(o: C) { match o { x if x == C(1) => {} } }", "C(1)"),
            ("fn f(d: C) { if (d > C(0)) {} }", "C(0)"),
            ("fn f(d: C) { if g(C(0)) {} }", "C(0)"),
            ("fn f(d: C) { if [C(0)].contains(&d) {} }", "C(0)"),
            ("fn f(d: C) -> C { let x = d > C(0); C(3) }", "C(3)"),
            ("fn f(d: C) { if d > { C(0) } {} }", "C(0)"),
        ] {
            assert!(!wraps(src, ctor), "{src}");
        }
    }
}
