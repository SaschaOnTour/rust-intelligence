/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The type of what a function gives, when its body stands in place of a call.

use super::action_generics_sub::split_top_level_commas;
use super::action_inline_callers_macros::STD_MACROS;
use super::action_inline_callers_qualify::tokens;
use super::action_parse::{mask_comments_and_strings, ItemKindInfo, ParsedCursorItem};
use super::action_parse_items::{contains_word, has_keyword, skip_balanced};
use ridx_format::{raw_names, DefKind, WorkspaceIndex, WorkspaceSymbol};

/// Whether the body of `item` means the same where the function is called: a function without a receiver, type parameters and `Self`, whose result borrows
/// nothing and whose body calls no macros but those of the standard library. What a block infers, borrows or has to import differs for all others from call to
/// call.
pub(crate) fn is_plain_function(item: &ParsedCursorItem, masked_doc: &str) -> bool {
    let ItemKindInfo::Fn { generics_src, params_src, ret_src, where_src, body_range: Some((open, close)), .. } = &item.kind else { return false };
    let result = ret_src.as_deref().unwrap_or_default();
    let body = &masked_doc[*open..*close];
    // `line!()` and the like tell the place where they are written.
    let tells_its_place = |name: &str| matches!(name, "line" | "column" | "module_path");
    // `macro_rules! vec { … }` in the file: which one a call means depends on where it stands.
    let is_declared = |name: &str| {
        raw_names::places(masked_doc, name).any(|place| masked_doc[..place.start].trim_end().strip_suffix('!').is_some_and(|before| before.trim_end().ends_with("macro_rules")))
    };
    generics_src.trim().is_empty()
        && where_src.trim().is_empty()
        && !contains_word(params_src, "self")
        && !result.contains(['&', '\''])
        && !body[1..].trim_start().starts_with("#!")
        && ![params_src.as_str(), result].iter().any(|types| contains_word(types, "impl"))
        && ![params_src.as_str(), result, body].iter().any(|code| contains_word(code, "Self"))
        && tokens(body).into_iter().all(|(start, end)| {
            let name = raw_names::of_token(&body[start..end]);
            let rest = body[end..].trim_start();
            let is_macro = rest.starts_with('!') && !rest.starts_with("!=");
            !is_macro || STD_MACROS.contains(&name) && !body[..start].trim_end().ends_with("::") && !tells_its_place(name) && !is_declared(name)
        })
}

/// `body` with a new line behind a comment at its end, which would take in the brace that follows.
pub(crate) fn with_closed_comment(body: &str) -> String {
    let ends_in_comment = mask_comments_and_strings(body).trim_end().len() < body.trim_end().len();
    if ends_in_comment {
        format!("{body}\n")
    } else {
        body.to_string()
    }
}

/// Whether nothing but the `edits` and the declaration names the function in its file, and no other file belongs to its module.
pub(crate) fn is_named_nowhere_else(masked_doc: &str, name: &str, declaration: (usize, usize), edits: &[(usize, usize, String)]) -> bool {
    let rewritten = |at: usize| (declaration.0..declaration.1).contains(&at) || edits.iter().any(|(start, end, _)| (*start..*end).contains(&at));
    let has_files =
        raw_names::places(masked_doc, "mod").any(|word| masked_doc[word.end..].split(['{', ';']).next().is_some_and(|rest| masked_doc[word.end + rest.len()..].starts_with(';')));
    // An argument can hold another call: `f(m!(f(1)))`.
    let is_in_new_text = edits.iter().any(|(_, _, text)| contains_word(text, name));
    !has_files && !is_in_new_text && raw_names::places(masked_doc, name).all(|place| rewritten(place.start))
}

/// Whether a macro in the body gets a `?` or a `return` among its tokens and can write it into the function: `enum_map! { 1 => read()?, … }`. Those that only
/// turn tokens into others do not.
pub(crate) fn macro_can_return(masked: &str) -> bool {
    const WRITES_TOKENS: &[&str] = &["quote", "quote_spanned", "parse_quote", "parse_quote_spanned", "stringify"];
    let b = masked.as_bytes();
    masked.match_indices('!').any(|(at, _)| {
        let Some(name) = raw_names::token_at(masked, at).filter(|name| name.end == at) else { return false };
        let open = at + 1 + (masked[at + 1..].len() - masked[at + 1..].trim_start().len());
        let close = match b.get(open) {
            Some(b'(') => skip_balanced(b, open, b'(', b')'),
            Some(b'[') => skip_balanced(b, open, b'[', b']'),
            Some(b'{') => skip_balanced(b, open, b'{', b'}'),
            _ => return false,
        };
        let tokens = &masked[open..close.unwrap_or(masked.len())];
        !WRITES_TOKENS.contains(&raw_names::of_token(&masked[name])) && (super::action_inline_callers_params::has_own_question_mark(tokens) || has_keyword(tokens, "return"))
    })
}

/// Whether the code before the byte `at` takes a value, so that a block stands there without parentheses: `let a = { … };`, `f({ … })`. At the start of a
/// statement and behind `=>` a block would end there.
pub(crate) fn is_value_place(masked: &str, at: usize) -> bool {
    let before = masked[..at].trim_end();
    before.ends_with(['(', '[', ',']) || before.strip_suffix('=').is_some_and(|rest| !rest.ends_with(['=', '!', '<', '>']))
}

/// `self_ty` as `name` with each argument left open: `Box<_>` for `Box<T, A>` has as many as that. None for one with a trait object, whose type only the
/// annotation gives.
pub(crate) fn with_open_arguments(self_ty: &str, name: &str) -> Option<String> {
    let Some((_, arguments)) = self_ty.trim().strip_suffix('>').and_then(|ty| ty.split_once('<')) else { return Some(name.to_string()) };
    if ["dyn", "impl", "fn"].iter().any(|word| has_keyword(arguments, word)) {
        return None;
    }
    let parts = split_top_level_commas(arguments);
    let open: Vec<&str> = parts.iter().map(|part| part.trim()).filter(|part| !part.is_empty()).map(|part| if part.starts_with('\'') { "'_" } else { "_" }).collect();
    Some(format!("{name}<{}>", open.join(", ")))
}

/// Whether the last expression of `body` calls a function whose result has a generic parameter that none of its arguments has: `wide<const N: usize>(a: &[u8])
/// -> U<N>`. Its type comes from where the value goes.
pub(crate) fn result_hangs_on_use(body: &str, ws: &WorkspaceIndex) -> bool {
    let masked = mask_comments_and_strings(body);
    let mut depth = 0i32;
    let last = masked.bytes().enumerate().filter(|&(_, b)| {
        depth += i32::from(matches!(b, b'(' | b'[' | b'{')) - i32::from(matches!(b, b')' | b']' | b'}'));
        b == b';' && depth == 0
    });
    let tail = last.last().map_or(0, |(at, _)| at + 1);
    // The signature that the index has does not tell the generic parameters: those are read where the function is declared.
    let is_open = |symbol: &WorkspaceSymbol<'_>| {
        let Some(text) = std::fs::read_to_string(symbol.resolved_path()).ok() else { return false };
        let from_line: Vec<&str> = text.lines().skip(symbol.span.start_line().saturating_sub(1) as usize).take(40).collect();
        let text = mask_comments_and_strings(&from_line.join("\n"));
        let Some(name) = raw_names::places(&text, symbol.name).next() else { return false };
        let rest = text[name.end..].trim_start();
        let Some(end) = rest.starts_with('<').then(|| skip_balanced(rest.as_bytes(), 0, b'<', b'>')).flatten() else { return false };
        let (generics, rest) = rest.split_at(end);
        let head = &rest[..rest.find(['{', ';']).unwrap_or(rest.len())];
        let Some((arguments, result)) = head.rsplit_once("->") else { return false };
        let names = split_top_level_commas(&generics[1..end - 1]);
        let mut names = names.iter().map(|name| name.trim().trim_start_matches("const ").split(':').next().unwrap_or_default().trim());
        names.any(|name| !name.is_empty() && !name.starts_with('\'') && contains_word(result, name) && !contains_word(arguments, name))
    };
    let calls = masked[tail..].match_indices('(').filter_map(|(at, _)| raw_names::token_at(&masked, tail + at)).map(|name| raw_names::of_token(&masked[name]).to_string());
    calls.collect::<std::collections::BTreeSet<_>>().iter().any(|name| {
        let named = ws.exact_symbols_by_name(name);
        named.iter().filter(|symbol| matches!(symbol.kind, DefKind::Fn | DefKind::AssocFn)).any(is_open)
    })
}
