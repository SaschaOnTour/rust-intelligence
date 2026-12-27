/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The branches of `cfg_if! { if #[cfg(a)] { … } else if #[cfg(b)] { … } else { … } }`. The code of one is there where its own condition holds and none of
//! those in front of it does.

use std::ops::Range;

use ridx_syntax::{Token, TokenKind as T};

/// One of them: the bytes of its attribute, of the code between its braces, and of the attributes in front of it.
pub(crate) struct Branch {
    pub own: Option<Range<usize>>,
    pub code: Range<usize>,
    pub before: Vec<Range<usize>>,
}

/// Those of `inside`, what a macro is called with. None where it is written otherwise.
pub(crate) fn branches(inside: &str) -> Vec<Branch> {
    let mut found = Vec::new();
    // Most calls are of other macros. A comment can be in front of the `if`.
    if !inside.trim_start().starts_with(['i', '/']) {
        return found;
    }
    let tokens: Vec<Token> = ridx_syntax::lex(inside).into_iter().filter(|token| !token.is_trivia()).collect();
    let text = |at: usize| tokens.get(at).map_or("", |token| token.text(inside));
    let close = |open: usize| {
        let mut depth = 0;
        (open..tokens.len()).find(|&at| {
            depth += match tokens[at].kind {
                T::LParen | T::LBracket | T::LBrace => 1,
                T::RParen | T::RBracket | T::RBrace => -1,
                _ => 0,
            };
            depth == 0
        })
    };
    let (mut at, mut before): (usize, Vec<Range<usize>>) = (0, Vec::new());
    loop {
        let mut own = None;
        if [text(at), text(at + 1), text(at + 2), text(at + 3)] == ["if", "#", "[", "cfg"] {
            let Some(end) = close(at + 2) else { return found };
            own = Some(tokens[at + 1].start as usize..tokens[end].end as usize);
            at = end + 1;
        } else if before.is_empty() {
            return found;
        }
        let Some(end) = Some(at).filter(|&at| text(at) == "{").and_then(close) else { return found };
        found.push(Branch { own: own.clone(), code: tokens[at].end as usize..tokens[end].start as usize, before: before.clone() });
        let Some(own) = own.filter(|_| text(end + 1) == "else") else { return found };
        before.push(own);
        at = end + 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_branches_of_a_call() {
        let told = |inside: &str| -> Vec<String> {
            let of = |branch: Branch| {
                let before: Vec<&str> = branch.before.iter().map(|one| &inside[one.clone()]).collect();
                format!("{}|{}|{}", branch.own.map_or("", |own| &inside[own]), inside[branch.code].trim(), before.join(" "))
            };
            branches(inside).into_iter().map(of).collect()
        };
        let all = " if #[cfg(all(a, b))] { mod x; fn y() { if c { d } else { e } } } else if #[cfg(b)] {} else { mod z; }";
        assert_eq!(told(all), ["#[cfg(all(a, b))]|mod x; fn y() { if c { d } else { e } }|", "#[cfg(b)]||#[cfg(all(a, b))]", "|mod z;|#[cfg(all(a, b))] #[cfg(b)]"]);
        assert_eq!(told("if #[cfg(a)] { mod x; }"), ["#[cfg(a)]|mod x;|"]);
        assert_eq!(told(" // The first.\n /* */ if #[cfg(a)] { mod x; }"), ["#[cfg(a)]|mod x;|"]);
        // One that is being written, and calls of other macros.
        assert_eq!(told("if #[cfg(a)] { mod x; } else if #[cfg(b)] { mod"), ["#[cfg(a)]|mod x;|"]);
        for other in ["", "if", "if a { b }", "if #[doc] { mod x; }", "#[cfg(a)] mod x;", "unix => { mod x; }"] {
            assert!(told(other).is_empty(), "{other}");
        }
    }
}
