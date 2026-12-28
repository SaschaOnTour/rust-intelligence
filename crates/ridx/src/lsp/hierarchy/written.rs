/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which function of a text a call is in. One that is written in the call of a macro, `cfg_net! { fn open() { … } }`, has no node in the tree.

use ridx_syntax::{sema_fn, NodeId, SyntaxKind as K, SyntaxTree, TokenKind as T};
use std::cell::OnceCell;
use std::ops::Range;

/// A function as its text has it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Function {
    pub name: Range<usize>,
    pub all: Range<usize>,
    body: Range<usize>,
    /// Whether it is an item of an `impl` or a trait.
    pub is_member: bool,
}

/// The functions that are written in the calls of macros. They are looked for once.
#[derive(Default)]
pub(crate) struct Written(OnceCell<Vec<Function>>);

impl Written {
    /// The nearest function that has byte `at` in its body, of `tree`. A closure is of the function around it, and another item in the body is none of it.
    pub fn around(&self, tree: &SyntaxTree<'_>, at: usize) -> Option<Function> {
        let node = tree.covering(at);
        if let Some(function) = self.of_macro(tree, node, |function| function.body.contains(&at)) {
            return Some(function);
        }
        let item = tree.ancestors(node).find(|&n| tree.kind(n).is_item() && tree.kind(n) != K::MacroCall)?;
        of_node(tree, item).filter(|function| function.body.contains(&at))
    }

    /// The nearest function that has byte `at` anywhere, as in its name.
    pub fn at(&self, tree: &SyntaxTree<'_>, at: usize) -> Option<Function> {
        let node = tree.covering(at);
        let of_node = || std::iter::once(node).chain(tree.ancestors(node)).find(|&n| tree.kind(n) == K::Fn).and_then(|n| of_node(tree, n));
        self.of_macro(tree, node, |function| function.all.contains(&at)).or_else(of_node)
    }

    fn of_macro(&self, tree: &SyntaxTree<'_>, node: NodeId, is_it: impl Fn(&Function) -> bool) -> Option<Function> {
        if tree.kind(node) != K::TokenTree {
            return None;
        }
        let all = self.0.get_or_init(|| tree.descendants(tree.root()).filter(|&n| is_input(tree, n)).flat_map(|n| in_input(tree, n)).collect());
        // One in another starts behind it.
        all.iter().filter(|function| is_it(function)).max_by_key(|function| function.all.start).cloned()
    }
}

fn of_node(tree: &SyntaxTree<'_>, node: NodeId) -> Option<Function> {
    let name = tree.range(tree.child(node, K::Name).filter(|_| tree.kind(node) == K::Fn)?);
    let body = sema_fn::fn_body(tree, node).map_or(0..0, |body| tree.range(body));
    let is_member = tree.ancestors(node).nth(1).is_some_and(|n| matches!(tree.kind(n), K::Impl | K::Trait));
    Some(Function { name, all: tree.range(node), body, is_member })
}

/// Whether `node` is all that a macro is called with. The code of a `macro_rules!` declares nothing where it is written.
fn is_input(tree: &SyntaxTree<'_>, node: NodeId) -> bool {
    tree.kind(node) == K::TokenTree && tree.parent(node).is_some_and(|above| tree.kind(above) == K::MacroCall)
}

fn in_input(tree: &SyntaxTree<'_>, node: NodeId) -> Vec<Function> {
    let tokens: Vec<_> = tree.tokens_of(node).iter().filter(|token| !token.is_trivia()).collect();
    let mut found = Vec::new();
    // The brackets that are open: whether one is of an `impl` or a trait, and the function whose body it is.
    let mut open: Vec<(bool, Option<Function>)> = Vec::new();
    // The function without its body yet, with the number of brackets around it.
    let mut last: Option<(usize, Function)> = None;
    let mut is_impl = false;
    for (at, token) in tokens.iter().enumerate() {
        match token.kind {
            T::Fn => {
                if let Some(name) = tokens.get(at + 1).filter(|next| matches!(next.kind, T::Ident | T::RawIdent)) {
                    let is_member = open.last().is_some_and(|(is_impl, _)| *is_impl);
                    last = Some((open.len(), Function { name: name.range(), all: token.range(), body: 0..0, is_member }));
                }
            }
            T::Impl | T::Trait if last.is_none() => is_impl = true,
            T::Semi if last.as_ref().is_some_and(|(depth, _)| *depth == open.len()) => {
                let (_, mut function) = last.take().expect("there is one");
                function.all.end = token.range().end;
                found.push(function);
            }
            T::LParen | T::LBracket => open.push((false, None)),
            T::LBrace => {
                let body = last.take_if(|(depth, _)| *depth == open.len()).map(|(_, function)| Function { body: token.range(), ..function });
                open.push((std::mem::take(&mut is_impl) && body.is_none(), body));
            }
            T::RParen | T::RBracket | T::RBrace => {
                if let Some((_, Some(mut function))) = open.pop() {
                    (function.body.end, function.all.end) = (token.range().end, token.range().end);
                    found.push(function);
                }
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_in_the_calls_of_macros() {
        let text = "macro_rules! made { ($($a:tt)*) => { fn never() { x0(); } }; }
fn outer(_: [u8; { x1(); 0 }]) {
    made! { fn inner(f: fn(u8), g: impl Fn()) -> [u8; { x2(); 1 }] { x3(); let c = || { x4() }; { x5(); } } x6(); }
    x7();
}
made! { impl S { pub fn method(&self) { x8(); fn deep() { x9(); } } } trait T { fn told(); } pub mod m { fn free() { x10(); } } const X: u8 = x11(); }
";
        let (tree, written) = (ridx_syntax::parse(text), Written::default());
        let around = |mark: &str| written.around(&tree, text.find(mark).unwrap()).map(|function| (&text[function.name], function.is_member));
        let expected = [
            ("x0", None),
            ("x1", None),
            ("x2", Some(("outer", false))),
            ("x3", Some(("inner", false))),
            ("x4", Some(("inner", false))),
            ("x5", Some(("inner", false))),
            ("x6", Some(("outer", false))),
            ("x7", Some(("outer", false))),
            ("x8", Some(("method", true))),
            ("x9", Some(("deep", false))),
            ("x10", Some(("free", false))),
            ("x11", None),
        ];
        for (mark, function) in expected {
            assert_eq!(around(&format!("{mark}(")), function, "{mark}");
        }
        for name in ["outer", "inner", "method", "deep", "told", "free"] {
            let at = text.find(&format!("fn {name}")).unwrap() + 3;
            assert_eq!(written.at(&tree, at).map(|function| function.name), Some(at..at + name.len()), "{name}");
        }
    }
}
