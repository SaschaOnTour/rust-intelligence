/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Items in the calls of macros: `cfg_net! { pub struct Stream; }`. What a call has between its brackets is not parsed with the rest of the text.

use crate::live::branches;
use ridx_syntax::SyntaxKind as K;

/// The code around the byte `at` of `text` that is parsed as one, with the byte that it starts at: what the innermost call around it has between its brackets
/// where that are whole items, or all of `text`.
pub(super) fn code_around(text: &str, at: usize) -> (usize, &str) {
    let tree = ridx_syntax::parse(text);
    let node = tree.covering(at);
    let call = std::iter::once(node).chain(tree.ancestors(node)).find(|&node| tree.kind(node) == K::MacroCall);
    let brackets = call.and_then(|call| tree.child(call, K::TokenTree)).map(|brackets| tree.range(brackets));
    let inside = brackets.and_then(|brackets| Some((brackets.start + 1, text.get(brackets.start + 1..brackets.end.saturating_sub(1))?)));
    let Some((start, inside)) = inside.filter(|(start, inside)| (*start..=start + inside.len()).contains(&at)) else { return (0, text) };
    let branch = branches(inside).into_iter().map(|branch| branch.code).find(|code| (code.start..=code.end).contains(&(at - start)));
    let (start, code) = branch.map_or((start, inside), |code| (start + code.start, &inside[code]));
    let inner = ridx_syntax::parse(code);
    let around = inner.children(inner.root()).find(|&item| inner.range(item).contains(&(at - start))).map(|item| inner.kind(item));
    let (more, code) = code_around(code, at - start);
    match around {
        Some(kind) if kind.is_item() => (start + more, code),
        // Another call is one of items when it is called with some.
        Some(K::MacroCall) if more > 0 => (start + more, code),
        _ => (0, text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_items_of_a_call() {
        let text = "fn a() { b!(c); }\ncfg_x! { pub struct D; other! { fn e() { f!(g) } } }\ncfg_if! { if #[cfg(h)] { mod i; } else { fn j() {} } }\nmade! { k => l }\nstruct M;\nn!(o!(p));\n";
        let around = |mark: &str| {
            let (start, code) = code_around(text, text.find(mark).unwrap());
            assert_eq!(&text[start..start + code.len()], code, "{mark}");
            code.trim()
        };
        assert_eq!(["c)", "a()", "k =>", "M;", "p)"].map(around), [text.trim(); 5]);
        assert_eq!((around("D;"), around("e()"), around("g)")), ("pub struct D; other! { fn e() { f!(g) } }", "fn e() { f!(g) }", "fn e() { f!(g) }"));
        assert_eq!((around("i;"), around("j()")), ("mod i;", "fn j() {}"));
        let text = "cfg_a! {\n    pub(crate) type Handle = ();\n\n    cfg_b! {\n        fn create() {}\n    }\n}\n";
        let (start, code) = code_around(text, text.find("create").unwrap());
        assert_eq!((code.trim(), &text[start..start + code.len()]), ("fn create() {}", code));
    }
}
