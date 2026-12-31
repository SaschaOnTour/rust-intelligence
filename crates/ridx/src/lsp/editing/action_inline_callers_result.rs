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
use super::action_inline_callers_params::FnParamInfo;
use super::action_inline_callers_qualify::tokens;
use super::action_parse::{mask_comments_and_strings, ItemKindInfo, ParsedCursorItem};
use super::action_parse_items::{contains_word, has_keyword, skip_balanced};
use ridx_format::{raw_names, DefKind, WorkspaceIndex, WorkspaceSymbol};

/// Whether the body of `item` means the same where the function is called: a function without a receiver, type parameters and `Self`, whose result borrows
/// nothing, whose body has no `?` and calls no macros but those of the standard library, and that no attribute rewrites. What a block infers, borrows or has to import differs for all others from call to
/// call.
pub(crate) fn is_plain_function(item: &ParsedCursorItem, doc: &str, masked_doc: &str) -> bool {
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
        && !super::action_inline_callers_params::has_own_question_mark(body)
        && (!item.vis_prefix.is_empty() || !is_named_in_string(doc, masked_doc, &item.name))
        && has_plain_attributes(&masked_doc[item.first_attr_byte.min(item.decl_start_byte)..*open])
        // `let ret: ! = …` is not allowed.
        && !result.contains(['&', '\'', '!'])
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

/// Whether a string is the path of the function, as in `#[serde(default = "make")]`: a use that is not in the index.
fn is_named_in_string(doc: &str, masked_doc: &str, name: &str) -> bool {
    raw_names::places(doc, name).any(|place| masked_doc.as_bytes()[place.start] == b' ' && doc[..place.start].ends_with(['"', ':']) && doc[place.end..].starts_with('"'))
}

/// Whether a value of type `result` can borrow from an argument without a word of it in the signature, as `Chars` does.
pub(crate) fn can_hide_a_borrow(result: Option<&str>, params: &[FnParamInfo]) -> bool {
    let takes_reference = params.iter().any(|param| param.decl_ty.as_deref().is_some_and(|ty| ty.contains('&')));
    takes_reference && result.is_some_and(is_unknown_type)
}

/// Whether `ty` names more than the scalars and collections of the standard library: such a type can hold a reference.
pub(crate) fn is_unknown_type(ty: &str) -> bool {
    const OWNED: &[&str] = &["Arc", "Box", "Option", "Rc", "Result", "String", "Vec", "collections", "io", "std", "string", "vec"];
    let is_owned = |name: &str| super::action_inline_callers_params::is_primitive_scalar(name) || OWNED.contains(&name) || name.starts_with(|c: char| c.is_ascii_digit());
    tokens(ty).into_iter().any(|(start, end)| !is_owned(&ty[start..end]))
}

/// Whether the attributes in `head` leave the function as it is written. `#[salsa::tracked]` makes another one of it.
fn has_plain_attributes(head: &str) -> bool {
    const PLAIN: &[&str] = &["allow", "cfg", "cold", "deny", "deprecated", "doc", "expect", "inline", "must_use", "rustfmt", "warn"];
    head.match_indices("#[").all(|(at, _)| PLAIN.contains(&head[at + 2..].trim_start().split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default()))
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

/// Whether `masked[at..]` stands in an attribute, as the call in `#[validate(regex(path = pattern()))]`. A macro reads that.
pub(crate) fn is_in_attribute(masked: &str, at: usize) -> bool {
    let open = masked[..at].rfind("#[").map(|start| start + 1).or_else(|| masked[..at].rfind("#![").map(|start| start + 2));
    open.and_then(|open| skip_balanced(masked.as_bytes(), open, b'[', b']')).is_some_and(|end| at < end)
}

/// Whether `masked[scope]` calls the function `name` where `is_known` does not hold: under another configuration, or among the tokens of a macro. `owner` is the
/// type that an associated function belongs to.
pub(crate) fn has_unknown_call(masked: &str, scope: (usize, usize), name: &str, owner: Option<&str>, is_known: impl Fn(usize) -> bool) -> bool {
    raw_names::places(&masked[scope.0..scope.1], name).any(|place| {
        let (start, end) = (scope.0 + place.start, scope.0 + place.end);
        let before = masked[..start].trim_end();
        let qualifier = before.strip_suffix("::").map(|path| path.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default());
        let is_its_own = match (owner, qualifier) {
            (Some(owner), qualifier) => qualifier.is_some_and(|qualifier| qualifier == "Self" || qualifier == owner),
            (None, qualifier) => !before.ends_with('.') && qualifier.is_none_or(|qualifier| !qualifier.starts_with(char::is_uppercase)),
        };
        masked[end..].trim_start().starts_with('(') && is_its_own && !super::action_parse::follows_keyword(masked, start, "fn") && !is_known(start)
    })
}

/// Whether other files belong to the module: they can hold uses that this configuration leaves out.
pub(crate) fn has_more_files(masked_doc: &str) -> bool {
    let is_followed_by = |word: &str, end: char| {
        let name = |c: char| c.is_alphanumeric() || " _#".contains(c);
        raw_names::keywords(masked_doc, word).any(|at| masked_doc[at + word.len()..].trim_start_matches(name).starts_with(end))
    };
    is_followed_by("mod", ';') || is_followed_by("include", '!')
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

/// Whether a block stands in place of `masked[at..end]` without parentheses: `let a = { … };`, `f({ … })`, the end of a block. At the start of a statement and
/// behind `=>` it would end there, and `let … = { … } else` is not allowed.
pub(crate) fn is_value_place(masked: &str, at: usize, end: usize) -> bool {
    let (before, after) = (masked[..at].trim_end(), masked[end..].trim_start());
    if after.starts_with("else") || before.is_empty() {
        return false;
    }
    if before.ends_with(['{', ';', '}']) && after.starts_with('}') || before.ends_with(['{', ';']) && after.starts_with(';') {
        return true;
    }
    let is_head = ["if", "while", "match"].iter().any(|word| before.strip_suffix(word).is_some_and(|rest| raw_names::is_keyword_at(before, rest.len(), word)));
    if is_head && after.starts_with('{') {
        return true;
    }
    // An arm that is a block, and nothing behind it.
    if before.ends_with("=>") && after.starts_with([',', '}']) {
        return true;
    }
    // `|text| { … }`
    if before.ends_with('|') && after.starts_with([';', ')', ',']) {
        return true;
    }
    let is_given_back = ["return", "break"].iter().any(|word| before.strip_suffix(word).is_some_and(|rest| raw_names::is_keyword_at(before, rest.len(), word)));
    if is_given_back && after.starts_with([';', '}', ',']) {
        return true;
    }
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
