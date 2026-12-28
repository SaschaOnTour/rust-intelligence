/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names in the strings that attributes have: `make` in `#[serde(default = "make")]`, `path` in `#[error("no file {path}")]`. All code that a macro makes of
//! such a string has the place of the whole string, so none of these was a use.

use super::*;
use ridx_format::{format_string, raw_names};
use rustc_lexer::{FrontmatterAllowed, LiteralKind, TokenKind};
use rustc_span::{BytePos, Ident, Symbol};
use std::ops::Range;

impl HirVisitor<'_> {
    /// Records that `named` in the code stands for `res`, at the places that have the name when it is at a string. `is_named_there`: see `written`.
    pub(crate) fn add_ref(&mut self, named: Ident, res: Res, is_named_there: bool) {
        let span = named.span;
        let is_variable = matches!(res, Res::Local(_));
        let (is_named_there, res) = (is_named_there && !is_variable, self.field_or(res));
        let name = match res {
            Res::Def(_, did) => self.tcx.opt_item_name(did),
            Res::Local(id) => Some(self.tcx.hir_name(id)),
            _ => return,
        };
        let in_string = name.filter(|_| !span.from_expansion()).and_then(|name| self.with_text(span, |text| (found(text, name.as_str()), name)));
        if let Some((places, name)) = in_string.filter(|(places, _)| !places.is_empty()) {
            // What a name stands for that is there several times is told when all of them are known.
            let one = InString { span, name, res, is_named_there, in_derived_impl: self.in_derived_impl };
            let all: Vec<Range<usize>> = places.into_iter().map(|(place, _)| place).collect();
            return if all.len() == 1 { self.note_in_string(&one, &all) } else { self.in_strings.push(one) };
        }
        if let (true, true, Res::Def(_, field)) = (is_variable, span.from_expansion(), res) {
            self.note_in_attributes(field, span);
        }
        self.add_ref_at(named, res, is_named_there);
        if matches!(res, Res::Def(..) | Res::Local(_)) {
            for other in crate::format_refs::same_in_string(self.tcx, span) {
                self.add_ref_at(Ident::new(named.name, other), res, is_named_there);
            }
        }
    }

    /// Records the names in the strings that were left for the end. When all with one name stand for one item, it is that at each place. Of several items each has
    /// the places with what it is in, and a place that can be two of them is none's.
    pub(crate) fn note_in_strings(&mut self) {
        let mut all = std::mem::take(&mut self.in_strings);
        let key = |one: &InString| (one.span.lo(), one.span.hi(), one.name.as_u32());
        all.sort_by_key(key);
        for alike in all.chunk_by(|one, other| key(one) == key(other)) {
            let is_one = alike.iter().all(|one| one.res == alike[0].res);
            let places: Vec<Vec<Range<usize>>> = alike
                .iter()
                .map(|one| {
                    let owner = (!is_one).then(|| self.owner_of(one.res));
                    self.with_text(one.span, |text| names(text, one.name.as_str(), owner)).unwrap_or_default()
                })
                .collect();
            for (one, own) in alike.iter().zip(&places) {
                let is_of_another = |place: &Range<usize>| alike.iter().zip(&places).any(|(other, places)| other.res != one.res && places.contains(place));
                let own: Vec<Range<usize>> = own.iter().filter(|place| !is_of_another(place)).cloned().collect();
                self.note_in_string(one, &own);
            }
        }
    }

    /// Records `one` at `places`, bytes of the string.
    fn note_in_string(&mut self, one: &InString, places: &[Range<usize>]) {
        let around = std::mem::replace(&mut self.in_derived_impl, one.in_derived_impl);
        let at = |byte: usize| one.span.lo() + BytePos(byte as u32);
        for place in places {
            self.add_ref_at(Ident::new(one.name, Span::new(at(place.start), at(place.end), one.span.ctxt(), None)), one.res, one.is_named_there);
        }
        self.in_derived_impl = around;
    }

    /// What stands in front of a name of `res`, when the code has a path there.
    fn owner_of(&self, res: Res) -> Owner {
        use hir::def::DefKind::{AssocConst, AssocFn, AssocTy, Field};
        let Res::Def(kind, did) = res else { return Owner::default() };
        let is_member = matches!(kind, AssocConst | AssocFn | AssocTy | Field);
        Owner { name: item_path(self.tcx, did).rsplit("::").nth(1).map(str::to_string), is_member }
    }

    /// Whether the sources of this crate have a string at `span`.
    pub(crate) fn is_string(&self, span: Span) -> bool {
        self.with_text(span, |text| matches!(kind_of(text), Some(TokenKind::Literal { .. }))) == Some(true)
    }

    /// What `then` makes of the text that the sources of this crate have at `span`.
    pub(crate) fn with_text<T>(&self, span: Span, then: impl FnOnce(&str) -> T) -> Option<T> {
        let file = self.tcx.sess.source_map().lookup_source_file(span.lo());
        let bytes = file.relative_position(span.lo()).0 as usize..file.relative_position(span.hi()).0 as usize;
        file.src.as_deref().and_then(|text| text.get(bytes)).map(then)
    }
}

/// A name in a string, whose place the code has that a macro makes of it.
pub(crate) struct InString {
    span: Span,
    name: Symbol,
    res: Res,
    is_named_there: bool,
    in_derived_impl: bool,
}

/// What an item is in: the last name of that. `is_member`: a type, whose items can stand behind a `.`.
#[derive(Default)]
pub(crate) struct Owner {
    pub name: Option<String>,
    pub is_member: bool,
}

/// Where `text`, which the sources have at `span`, has the name `name`, if it is a string or a doc comment. With `owner` those places that are of an item of it.
pub(crate) fn named(text: &str, span: Span, name: Symbol, owner: Option<Owner>) -> Vec<Span> {
    let at = |byte: usize| span.lo() + BytePos(byte as u32);
    names(text, name.as_str(), owner).into_iter().map(|name| Span::new(at(name.start), at(name.end), span.ctxt(), None)).collect()
}

/// What `literal` is, if that is one string or one doc comment.
fn kind_of(literal: &str) -> Option<TokenKind> {
    // Nearly always this is a name.
    if !matches!(literal.as_bytes(), [b'"' | b'/', ..] | [b'r', b'"' | b'#', ..]) {
        return None;
    }
    let first = rustc_lexer::tokenize(literal, FrontmatterAllowed::No).next().filter(|token| token.len as usize == literal.len());
    first.map(|token| token.kind).filter(|kind| match kind {
        TokenKind::LineComment { doc_style } | TokenKind::BlockComment { doc_style, .. } => doc_style.is_some(),
        TokenKind::Literal { kind, .. } => matches!(kind, LiteralKind::Str { terminated: true } | LiteralKind::RawStr { n_hashes: Some(_) }),
        _ => false,
    })
}

fn names(literal: &str, name: &str, owner: Option<Owner>) -> Vec<Range<usize>> {
    let places = found(literal, name);
    owner.map_or_else(|| places.iter().map(|(place, _)| place.clone()).collect(), |owner| of_one(places.clone(), &owner))
}

/// Where the string or the doc comment `literal` has the name `name`, each with what stands in front: as an argument of a format string, or in the code that the
/// string is.
fn found(literal: &str, name: &str) -> Vec<(Range<usize>, Before)> {
    let found = arguments(literal, name);
    // A string in code can be a format string itself: `convert = "format!(\"{name}\")"`.
    let is_inner = |place: &Range<usize>| literal[..place.start].matches('"').count().is_multiple_of(2);
    let can_be_code = found.iter().all(is_inner) && matches!(kind_of(literal), Some(TokenKind::Literal { .. }));
    let code = if can_be_code { in_code(literal, name) } else { Vec::new() };
    if code.is_empty() {
        found.into_iter().map(|place| (place, Before::Nothing)).collect()
    } else {
        code
    }
}

/// Those of `places`, each with what stands in front of it, that are of an item of `owner`: `T: foo::Trait + bar::Trait` has two items of one name.
fn of_one(mut places: Vec<(Range<usize>, Before)>, owner: &Owner) -> Vec<Range<usize>> {
    if places.windows(2).any(|two| two[0].1 != two[1].1) {
        let is_behind = |before: &Before| matches!((before, &owner.name), (Before::Name(before), Some(name)) if before == name);
        // Without its owner it is an item of the module around, or of the value in front.
        let is_alone = |before: &Before| match before {
            Before::Dot => owner.is_member,
            Before::Nothing => !owner.is_member,
            Before::Name(before) => matches!(before.as_str(), "crate" | "self" | "super" | "Self"),
        };
        let has_any = places.iter().any(|(_, before)| is_behind(before));
        places.retain(|(_, before)| if has_any { is_behind(before) } else { is_alone(before) });
    }
    places.into_iter().map(|(place, _)| place).collect()
}

/// What stands in front of a name in code: the last name of a path, or the `.` behind a value.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Before {
    Nothing,
    Dot,
    Name(String),
}

/// Where the format string `literal`, or the doc comment that is one, has an argument `name`. That of `r#type` is `type`. In one of `thiserror` 1 it can be `r#type`,
/// and `{type}` beside that is another argument.
pub(crate) fn arguments(literal: &str, name: &str) -> Vec<Range<usize>> {
    let all = match kind_of(literal) {
        Some(TokenKind::Literal { .. }) => format_string::names(literal),
        // `/// no file {path}`: what is in front is as wide as the start of a raw string.
        Some(_) => format_string::names(&format!("r#\"{}\"#", &literal[3..])),
        None => Vec::new(),
    };
    let mut all: Vec<Range<usize>> = all.into_iter().filter(|argument| literal[argument.clone()].trim_start_matches("r#") == name.trim_start_matches("r#")).collect();
    let is_raw = |argument: &Range<usize>| literal[argument.clone()].starts_with("r#");
    if all.iter().any(is_raw) {
        all.retain(is_raw);
    }
    all
}

/// Where the code in the string `literal` has the name `name`. Nothing when that is text, with one word or string beside the other.
fn in_code(literal: &str, name: &str) -> Vec<(Range<usize>, Before)> {
    let start = literal.find('"').map_or(0, |quote| quote + 1);
    let inside = &literal[start..literal.rfind('"').unwrap_or(start).max(start)];
    let code = if literal.starts_with('r') { inside.to_string() } else { without_escapes(inside) };
    let (mut at, mut is_behind_word, mut found) = (0, false, Vec::new());
    // The last name, how many `:` stand behind it, and what stands in front of the next token.
    let (mut last, mut colons, mut before) = (None::<String>, 0, Before::Nothing);
    for token in rustc_lexer::tokenize(&code, FrontmatterAllowed::No) {
        let (from, text) = (start + at, &code[at..at + token.len as usize]);
        at += text.len();
        let is_word = match token.kind {
            TokenKind::Whitespace | TokenKind::LineComment { .. } | TokenKind::BlockComment { .. } => continue,
            TokenKind::Ident | TokenKind::RawIdent => !raw_names::is_keyword_in(text, 2024),
            TokenKind::Literal { .. } => true,
            _ => false,
        };
        if is_word && is_behind_word {
            return Vec::new();
        }
        is_behind_word = is_word;
        match token.kind {
            TokenKind::Ident | TokenKind::RawIdent if raw_names::is_token_of(text, name) => found.push((from..from + text.len(), before.clone())),
            TokenKind::Literal { .. } => {
                let inner = format_string::names(text).into_iter().filter(|inner| text[inner.clone()] == *name.trim_start_matches("r#"));
                found.extend(inner.map(|inner| (from + inner.start..from + inner.end, Before::Nothing)));
            }
            _ => {}
        }
        colons = if token.kind == TokenKind::Colon { colons + 1 } else { 0 };
        before = match token.kind {
            TokenKind::Dot => Before::Dot,
            TokenKind::Colon if colons == 2 => last.clone().map_or(Before::Nothing, Before::Name),
            _ => Before::Nothing,
        };
        last = match token.kind {
            TokenKind::Ident | TokenKind::RawIdent => Some(raw_names::of_token(text).to_string()),
            TokenKind::Colon => last,
            _ => None,
        };
    }
    found
}

/// The text `written` between the quotes of a string with what its escapes stand for, each byte where it was: `\"` is `" `, and `\\` is ` \`.
fn without_escapes(written: &str) -> String {
    let (mut code, mut rest) = (String::with_capacity(written.len()), written);
    while let Some(at) = rest.find('\\') {
        code.push_str(&rest[..at]);
        let escape = &rest[at..];
        let length = match escape.as_bytes() {
            [_, b'"', ..] => {
                code.push_str("\" ");
                2
            }
            [_, b'\\', ..] => {
                code.push_str(" \\");
                2
            }
            [_, b'x', ..] => 4,
            [_, b'u', b'{', ..] => escape.find('}').map_or(escape.len(), |end| end + 1),
            [_, next, ..] if next.is_ascii() => 2,
            _ => 1,
        };
        let length = (length..=escape.len()).find(|&end| escape.is_char_boundary(end)).unwrap_or(escape.len());
        code.extend(std::iter::repeat_n(' ', at + length - (code.len() - (written.len() - rest.len()))));
        rest = &escape[length..];
    }
    code + rest
}

#[cfg(test)]
mod tests {
    use super::{names, without_escapes, Owner};

    /// The places of `name` in `literal`, as `^` below it.
    fn marked(literal: &str, name: &str) -> String {
        let mut line = vec![' '; literal.chars().count()];
        for place in names(literal, name, None) {
            let start = literal[..place.start].chars().count();
            line[start..start + literal[place].chars().count()].fill('^');
        }
        line.into_iter().collect::<String>().trim_end().to_string()
    }

    #[test]
    fn a_name_in_a_string() {
        for (literal, expected) in [
            // Code: a path, a call, a bound.
            (r#""name""#, " ^^^^"),
            (r#""crate::name::other""#, "        ^^^^"),
            (r#""of(name(), &name)""#, "    ^^^^     ^^^^"),
            (r#""T: 'name + name<T>, r#name: Copy""#, "            ^^^^     ^^^^^^"),
            (r#""&mut name as dyn name""#, "      ^^^^        ^^^^"),
            ("r\"name\"", "  ^^^^"),
            ("r#\"name(\"name\", \"{name}\")\"#", "   ^^^^           ^^^^"),
            (r#""name(\"name {name}\", \n name, '\\\\')""#, " ^^^^         ^^^^        ^^^^"),
            (r#""\u{e9}\x41\'(name)""#, "              ^^^^"),
            ("\"é(\n    name)\"", "        ^^^^"),
            // What is formatted.
            (r#""name: {name:?} of name, {:name$}""#, "        ^^^^               ^^^^"),
            (r#""name \"{name}\" name""#, "         ^^^^"),
            ("/// name: {name}", "           ^^^^"),
            ("//! {name}", "     ^^^^"),
            ("/** {name}\n name */", "     ^^^^"),
            // Text, and what is no string.
            (r#""the name""#, ""),
            (r#""name of it""#, ""),
            ("/// name", ""),
            ("// {name}", ""),
            ("name", ""),
            ("r#name", ""),
            (r#"b"name""#, ""),
            (r#""name" + "name""#, ""),
            (r#""name"#, ""),
            ("\"\"", ""),
            ("\"", ""),
            ("", ""),
        ] {
            assert_eq!(marked(literal, "name"), expected, "{literal}");
        }
        // A format string has it without `r#`, and code with it.
        for (literal, expected) in [
            (r#""{type} type""#, "  ^^^^"),
            (r#""of(r#type)""#, "    ^^^^^^"),
            (r#""type""#, ""),
            (r#""(r#type, \"{type}\")""#, "  ^^^^^^     ^^^^"),
            (r#""{r#type:?} {type}""#, "  ^^^^^^"),
        ] {
            assert_eq!(marked(literal, "r#type"), expected, "{literal}");
        }
    }

    #[test]
    fn one_name_of_several_items() {
        for (literal, of, expected) in [
            (r#""T: a::name + b::name""#, "a.", "7"),
            (r#""T: a::name + b::name""#, "b.", "17"),
            (r#""T: a::name + b::name""#, "c.", ""),
            (r#""T: name + crate::name + b::name""#, "", "4 18"),
            (r#""of.name() + name() + b :: name()""#, "of.x", "4"),
            (r#""of.name() + name() + b :: name()""#, "", "13"),
            (r#""of.name() + name() + b :: name()""#, "b.", "27"),
            (r#""name(\"{name}\") + b::name()""#, "", "1 9"),
            (r#""a::name() + a::name()""#, "c.", "4 16"),
        ] {
            let (owner, member) = of.split_once('.').unwrap_or_default();
            let owner = Owner { name: Some(owner.to_string()).filter(|owner| !owner.is_empty()), is_member: !member.is_empty() };
            let found: Vec<String> = names(literal, "name", Some(owner)).into_iter().map(|place| place.start.to_string()).collect();
            assert_eq!(found.join(" "), expected, "{literal} of {of}");
        }
    }

    #[test]
    fn each_byte_stays_where_it_was() {
        for (written, expected) in [
            (r#"f(\"a\")"#, r#"f(" a" )"#),
            (r#"\"\\\"\""#, r#""  \" " "#),
            (r"a\nb\x41\u{1F600}c", "a  b             c"),
            ("a\\\n b", "a   b"),
            ("\\é\\", " é "),
            ("\\x4", "   "),
            ("\\u{12", "     "),
        ] {
            let code = without_escapes(written);
            assert_eq!((code.as_str(), code.len()), (expected, written.len()), "{written}");
        }
    }
}
