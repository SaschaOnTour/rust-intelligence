/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a rename leaves in the sources of a procedural macro of the workspace: names in its strings, and in the code of its `quote!`s.

use ridx_format::{raw_names, DefKind};
use ridx_syntax::{Token, TokenKind};
use std::collections::HashSet;
use std::ops::Range;

/// Whether the code that a procedural macro writes, in the text `source` of one of its files, still names `name` when the names at the bytes `renamed` are changed. `kind`:
/// that of what is called so. `of_trait`: the places of an item of a trait, for other traits can have one of this name.
pub(super) fn is_left_in_quotes(source: &str, (kind, name): (DefKind, &str), renamed: &HashSet<usize>, of_trait: Option<&[usize]>) -> bool {
    if of_trait.is_some_and(|places| places.iter().any(|at| !renamed.contains(at))) {
        return true;
    }
    let code: Vec<Token> = ridx_syntax::lex(source).into_iter().filter(|token| !token.is_trivia()).collect();
    let kind_at = |at: usize| code.get(at).map(|token| token.kind);
    let is_open = |kind: Option<TokenKind>| matches!(kind, Some(TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace));
    let is_close = |kind: TokenKind| matches!(kind, TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace);
    // How many brackets are open in a `quote!`.
    let mut depth = 0;
    code.iter().enumerate().any(|(at, token)| {
        let is_quote = |at: usize| matches!(code[at].text(source), "quote" | "quote_spanned" | "parse_quote" | "parse_quote_spanned") && kind_at(at + 1) == Some(TokenKind::Bang);
        if depth > 0 || at >= 2 && is_open(Some(token.kind)) && is_quote(at - 2) {
            depth += i32::from(is_open(Some(token.kind))) - i32::from(is_close(token.kind));
        }
        let last = at.checked_sub(1).and_then(kind_at);
        let is_named = match last {
            Some(TokenKind::Dot) => matches!(kind, DefKind::AssocFn | DefKind::Field),
            Some(TokenKind::Hash) => false,
            _ => of_trait.is_none(),
        };
        depth > 0 && is_named && raw_names::is_token_of(token.text(source), name) && !renamed.contains(&(token.start as usize))
    })
}

/// Whether it has `name` in code that is a string, where a rename leaves it: `"impl Draw for …"`.
pub(super) fn is_in_strings(source: &str, name: &str) -> bool {
    let is_code = |text: &str, place: Range<usize>| {
        let (before, behind) = (text[..place.start].trim_end(), text[place.end..].trim_start());
        let word = before.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
        let is_behind = matches!(word, "as" | "const" | "dyn" | "enum" | "fn" | "impl" | "mod" | "static" | "struct" | "trait" | "type" | "use") || before.ends_with(['.', ':']);
        is_behind || ["::", "(", "for ", "!"].iter().any(|next| behind.starts_with(next))
    };
    // `Ident::new("draw", …)`, `format_ident!("draw")` and `"draw".parse()`. In `is_ident("draw")` it is the name of an attribute.
    let is_made_a_name = |before: [&str; 3], behind: [&str; 2]| {
        matches!(before, [_, "new" | "new_raw" | "from_str" | "parse_str", "("] | ["format_ident", "!", "("]) || matches!(behind, [".", "parse"])
    };
    let tokens = ridx_syntax::lex(source).into_iter().filter(|token| !token.is_trivia());
    let tokens: Vec<(bool, &str)> = tokens.map(|token| (matches!(token.kind, TokenKind::Str | TokenKind::RawStr), token.text(source))).collect();
    let text = |at: Option<usize>| at.and_then(|at| tokens.get(at)).map_or("", |(_, text)| *text);
    tokens.iter().enumerate().filter(|(_, (is_string, _))| *is_string).any(|(at, (_, string))| {
        let inside = string.split_once('"').and_then(|(_, inside)| inside.rsplit_once('"')).map(|(inside, _)| inside);
        let is_name = || is_made_a_name([3, 2, 1].map(|by| text(at.checked_sub(by))), [1, 2].map(|by| text(Some(at + by))));
        inside == Some(name.trim_start_matches("r#")) && is_name() || raw_names::places(string, name).any(|place| is_code(string, place))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_in_code_that_is_a_string() {
        for (source, expected) in [
            (r#"code("impl crate::reader for X {}")"#, true),
            (r##"code(r#"fn reader() {}"#)"##, true),
            (r#"code("of.reader")"#, true),
            (r#"Ident::new("reader", span)"#, true),
            (r##"Ident::new(r#"reader"#, span)"##, true),
            (r#"format_ident!("reader")"#, true),
            (r#""reader" . parse().unwrap()"#, true),
            (r#"path.is_ident("reader")"#, false),
            (r#"Ident::new("readers", span)"#, false),
            (r#"panic!("no reader here")"#, false),
            ("quote!(fn reader() {}) // \"fn reader\"", false),
        ] {
            assert_eq!(is_in_strings(source, "reader"), expected, "{source}");
        }
    }

    #[test]
    fn a_name_that_stays_in_a_quote() {
        let plain = |code: &str| is_left_in_quotes(&format!("fn f() {{ draw(); quote! {{ {code} }} }}"), (DefKind::Fn, "draw"), &HashSet::new(), None);
        assert_eq!([plain("draw()"), plain("fn draw() {}"), plain("#draw"), plain("a.draw()")], [true, true, false, false]);
        let source = "fn f() { draw(a.draw()); quote! { #path::draw(); of.draw(#draw) } a::draw() }";
        let places: Vec<usize> = source.match_indices("draw").map(|(at, _)| at).collect();
        let left = |kind: DefKind, renamed: &[usize], of_trait: Option<&[usize]>| {
            let of_trait: Option<Vec<usize>> = of_trait.map(|all| all.iter().map(|&at| places[at]).collect());
            is_left_in_quotes(source, (kind, "draw"), &renamed.iter().map(|&at| places[at]).collect(), of_trait.as_deref())
        };
        assert_eq!([left(DefKind::Fn, &[], None), left(DefKind::Fn, &[2], None)], [true, false]);
        assert_eq!([left(DefKind::AssocFn, &[2], None), left(DefKind::AssocFn, &[2, 3], None)], [true, false]);
        assert_eq!([left(DefKind::AssocTy, &[], Some(&[])), left(DefKind::AssocTy, &[], Some(&[2])), left(DefKind::AssocTy, &[2], Some(&[2]))], [false, true, false]);
    }
}
