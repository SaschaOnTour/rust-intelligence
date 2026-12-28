/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that a macro is given: those of the item under its attribute or its derive, or what its call has between the brackets.

use super::readings::{Given, Role};
use crate::lsp::navigation::declared::{header_of, names_in};
use ridx_format::raw_names;
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree, Token, TokenKind as T};
use std::collections::HashSet;
use std::ops::Range;

/// The item or the call of a macro that has what is at the byte `at`: a name in it, or its attribute.
pub(super) fn input_at(tree: &SyntaxTree<'_>, at: usize) -> Option<NodeId> {
    let node = tree.covering(at);
    let is_input = |node: NodeId| tree.kind(node).is_item() || tree.kind(node) == K::MacroCall;
    let mut around = std::iter::once(node).chain(tree.ancestors(node));
    let found = around.find(|&node| is_input(node) || tree.kind(node) == K::Attr)?;
    let Some(outer) = tree.parent(found).filter(|_| tree.kind(found) == K::Attr) else { return Some(found) };
    // In a block it stands in front of the item. That of a parameter is in the function.
    let mut behind = tree.children(outer).skip_while(|&node| node != found);
    let item = behind.find(|&node| tree.kind(node) != K::Attr).filter(|&node| tree.kind(node).is_item());
    item.or_else(|| std::iter::once(outer).chain(around).find(|&node| is_input(node)))
}

/// The bytes of `input` with its attributes, which stand in front of it in a block.
pub(super) fn range_of(tree: &SyntaxTree<'_>, input: NodeId) -> Range<usize> {
    let own = tree.range(input);
    let before: Vec<NodeId> = tree.parent(input).map_or(Vec::new(), |outer| tree.children(outer).take_while(|&node| node != input).collect());
    let first = before.iter().rev().take_while(|&&node| tree.kind(node) == K::Attr).last();
    first.map_or(own.start, |&first| tree.range(first).start)..own.end
}

/// The call of a function-like macro that starts at the byte `at`, also inside of another call: where the last name of the macro starts, and what it has between
/// its brackets.
pub(super) fn call_at(tree: &SyntaxTree<'_>, at: usize) -> Option<(usize, Range<usize>)> {
    let mut code = code_from(tree, at);
    let name = path_in(tree, &mut code).and_then(|(name, behind)| (behind?.kind == T::Bang).then_some(name));
    let open = code.next().filter(|token| matches!(token.kind, T::LParen | T::LBracket | T::LBrace))?.end as usize;
    let mut depth = 1;
    let close = code.find(|token| {
        depth += i32::from(matches!(token.kind, T::LParen | T::LBracket | T::LBrace)) - i32::from(matches!(token.kind, T::RParen | T::RBracket | T::RBrace));
        depth == 0
    });
    Some((name?, open..close.map_or(tree.src.len(), |close| close.start as usize)))
}

/// The tokens from the byte `at` on, without spaces and comments.
fn code_from<'t>(tree: &'t SyntaxTree<'_>, at: usize) -> impl Iterator<Item = &'t Token> {
    let first = tree.tokens.partition_point(|token| (token.start as usize) < at);
    tree.tokens[first..].iter().filter(|token| !token.is_trivia())
}

/// Where the last name of the path starts that `code` has now, and the token behind it.
fn path_in<'t>(tree: &SyntaxTree<'_>, code: &mut impl Iterator<Item = &'t Token>) -> Option<(usize, Option<&'t Token>)> {
    let mut name = None;
    let behind = code.find(|token| {
        name = if matches!(token.kind, T::Ident | T::RawIdent) { Some(token.start as usize) } else { name };
        !matches!(token.kind, T::Ident | T::RawIdent | T::Colon | T::Dollar) && !matches!(token.text(tree.src), "crate" | "self" | "super")
    });
    Some((name?, behind))
}

/// The attributes of the item `item`. In a block they stand in front of it.
fn attributes_of(tree: &SyntaxTree<'_>, item: NodeId) -> Vec<NodeId> {
    let inside = range_of(tree, item);
    let around = tree.children(item).chain(tree.parent(item).into_iter().flat_map(|outer| tree.children(outer)));
    around.filter(|&node| tree.kind(node) == K::Attr && inside.contains(&tree.range(node).start)).collect()
}

fn is_derive(tree: &SyntaxTree<'_>, attribute: NodeId) -> bool {
    tree.tokens_of(attribute).iter().filter(|token| !token.is_trivia()).nth(2).is_some_and(|first| first.text(tree.src) == "derive")
}

/// Where the names of the macros start that can have made code at the byte `at`: that of the call or of the derive there. At another place of an item it can be any
/// that its attributes have.
pub(super) fn macros_at(tree: &SyntaxTree<'_>, at: usize) -> Vec<usize> {
    if let Some((name, _)) = call_at(tree, at) {
        return vec![name];
    }
    let attributes = input_at(tree, at).filter(|&input| tree.kind(input) != K::MacroCall).map_or(Vec::new(), |item| attributes_of(tree, item));
    if attributes.iter().any(|&node| tree.range(node).contains(&at) && is_derive(tree, node)) {
        return path_in(tree, &mut code_from(tree, at)).map(|(name, _)| name).into_iter().collect();
    }
    let names = attributes.iter().flat_map(|&node| tree.tokens_of(node)).filter(|token| matches!(token.kind, T::Ident | T::RawIdent));
    names.map(|token| token.start as usize).collect()
}

/// Whether the macro that made code at the byte `at` is given one of the names at the bytes `renamed`, in a string too. That of a derive is not one that it is given,
/// and code that has the place of a string is made of that. True where no macro is called.
pub(super) fn is_given(tree: &SyntaxTree<'_>, at: usize, renamed: &HashSet<usize>) -> bool {
    let string = code_from(tree, at).next().filter(|token| token.start as usize == at && matches!(token.kind, T::Str | T::RawStr));
    let (range, derives) = if let Some(string) = string {
        (string.range(), Vec::new())
    } else if let Some((_, inside)) = call_at(tree, at) {
        (inside, Vec::new())
    } else if let Some(input) = input_at(tree, at) {
        (range_of(tree, input), attributes_of(tree, input).into_iter().filter(|&node| is_derive(tree, node)).map(|node| tree.range(node)).collect())
    } else {
        return true;
    };
    renamed.iter().any(|at| range.contains(at) && !derives.iter().any(|derive| derive.contains(at)))
}

/// The names that the attributes of `input` have behind a `=`: `Maker` in `#[builder(name = Maker)]` and in `#[builder(name = "Maker")]`.
fn values(tree: &SyntaxTree<'_>, input: NodeId) -> Vec<Range<usize>> {
    let all = range_of(tree, input);
    let code: Vec<&Token> = code_from(tree, all.start).take_while(|token| (token.start as usize) < all.end).collect();
    let (mut depth, mut found) = (0, Vec::new());
    for (at, token) in code.iter().enumerate() {
        let last = at.checked_sub(1).map(|before| code[before].kind);
        match token.kind {
            T::LBracket if depth > 0 || last == Some(T::Hash) => depth += 1,
            T::RBracket if depth > 0 => depth -= 1,
            T::Ident | T::RawIdent if depth > 0 && last == Some(T::Eq) && code.get(at + 1).is_none_or(|next| next.kind != T::Colon) => found.push(token.range()),
            T::Str | T::RawStr if depth > 0 && last == Some(T::Eq) => found.extend(name_in(tree, token)),
            _ => {}
        }
    }
    found
}

/// The name that the string `token` is.
fn name_in(tree: &SyntaxTree<'_>, token: &Token) -> Option<Range<usize>> {
    let text = token.text(tree.src);
    let start = text.find('"')? + 1;
    let name = raw_names::token_at(text, start)?;
    (name.start == start && text[name.end..].trim_end_matches('#') == "\"").then(|| token.start as usize + name.start..token.start as usize + name.end)
}

/// The names at the byte `at` of `input`, the place of something that a macro made of that: the one that stands there, in a string too, and that of the field, the
/// variant or the parameter whose attribute it is in.
pub(super) fn names_at(tree: &SyntaxTree<'_>, input: NodeId, at: usize) -> Vec<usize> {
    let in_string = code_from(tree, at).next().and_then(|token| name_in(tree, token)).map(|name| name.start);
    [Some(at), in_string, name_behind(tree, input, at)].into_iter().flatten().collect()
}

/// Where the name starts of the field, the variant or the parameter of `input` that has the attribute around the byte `at`.
fn name_behind(tree: &SyntaxTree<'_>, input: NodeId, at: usize) -> Option<usize> {
    let end = tree.range(input).end;
    let (mut depth, mut is_behind) = (0, false);
    for (number, token) in code_from(tree, at).take_while(|token| (token.start as usize) < end).enumerate() {
        match token.kind {
            T::Hash if is_behind || number == 0 => is_behind = true,
            T::LParen | T::LBracket | T::LBrace => {
                is_behind |= number == 0 && token.kind == T::LBracket;
                depth += 1;
            }
            T::RParen | T::RBracket | T::RBrace if depth > 0 => depth -= 1,
            // The last bracket of the attribute.
            T::RBracket => is_behind = true,
            _ if depth > 0 || !is_behind => {}
            T::Ident | T::RawIdent => return Some(token.start as usize),
            _ if matches!(token.text(tree.src), "crate" | "mut" | "pub" | "ref") => {}
            _ => return None,
        }
    }
    None
}

/// Where `function` declares its parameters.
fn parameters<'t>(tree: &'t SyntaxTree<'_>, function: NodeId) -> impl Iterator<Item = Range<usize>> + 't {
    let all = tree.child(function, K::ParamList).into_iter().flat_map(|list| tree.children(list));
    all.filter_map(|one| Some(tree.range(tree.child(tree.child(one, K::IdentPat)?, K::Name)?)))
}

/// Whether the name at the byte `at` of `input` is that of a parameter.
pub(super) fn is_parameter(tree: &SyntaxTree<'_>, input: NodeId, at: usize) -> bool {
    std::iter::once(input).chain(tree.descendants(input)).filter(|&node| tree.kind(node) == K::Fn).any(|function| parameters(tree, function).any(|name| name.start == at))
}

/// The names of `input`, those that its attributes have too. One that a call has several times is at the first place that is one of `renamed`, if any is.
pub(super) fn names_of<'t>(tree: &SyntaxTree<'t>, input: NodeId, renamed: &HashSet<usize>) -> Vec<Given<'t>> {
    let given = |at: Range<usize>, role: Role| Given { at: at.start, name: tree.src[at].trim_start_matches("r#"), role };
    let once = |names: &mut dyn Iterator<Item = Range<usize>>| {
        let mut found: Vec<Given<'t>> = Vec::new();
        for one in names.map(|name| given(name, Role::InCall)) {
            match found.iter_mut().find(|known| known.name == one.name) {
                Some(known) if renamed.contains(&one.at) && !renamed.contains(&known.at) => *known = one,
                Some(_) => {}
                None => found.push(one),
            }
        }
        found
    };
    if tree.kind(input) == K::MacroCall {
        let tokens = tree.child(input, K::TokenTree).map_or(&[][..], |inside| tree.tokens_of(inside));
        return once(&mut tokens.iter().filter(|token| matches!(token.kind, T::Ident | T::RawIdent)).map(|token| token.range()));
    }
    let main = if tree.kind(input) == K::Impl { header_of(tree, input).map(|(ty, _)| ty) } else { tree.child(input, K::Name).map(|name| tree.range(name)) };
    let mut found: Vec<Given<'t>> = main.map(|name| given(name, Role::Main)).into_iter().collect();
    // Those of a variant are alike, and not like those of another one.
    found.extend(names_in(tree, input).map(|(_, variant, name)| given(name, Role::OneOf(variant.unwrap_or(0)))));
    let members = tree.child(input, K::ItemList).into_iter().flat_map(|list| tree.children(list));
    let members: Vec<NodeId> = members.filter(|&member| tree.child(member, K::Name).is_some()).collect();
    found.extend(members.iter().filter_map(|&member| tree.child(member, K::Name)).map(|name| given(tree.range(name), Role::OneOf(0))));
    for function in std::iter::once(input).chain(members).filter(|&node| tree.kind(node) == K::Fn) {
        let group = Role::OneOf(if function == input { 0 } else { tree.range(function).start });
        found.extend(parameters(tree, function).map(|name| given(name, group)));
    }
    let values = once(&mut values(tree, input).into_iter()).into_iter().filter(|value| !found.iter().any(|known| known.name == value.name && !renamed.contains(&value.at)));
    let values: Vec<Given<'t>> = values.collect();
    found.extend(values);
    found
}

/// The name at the byte `at` of `text`, without `r#`.
pub(super) fn name_at(text: &str, at: usize) -> Option<&str> {
    raw_names::token_at(text, at).filter(|name| name.start == at).map(|name| text[name].trim_start_matches("r#"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names that the macro at `mark` is given, those that are alike with the same number.
    fn given(text: &str, mark: &str) -> String {
        let tree = ridx_syntax::parse(text);
        let at = text.find(&mark.replace('|', "")).unwrap() + mark.find('|').unwrap();
        let Some(input) = input_at(&tree, at) else { return "none".to_string() };
        let (mut groups, mut shown) = (Vec::new(), Vec::new());
        for one in names_of(&tree, input, &HashSet::from([text.rfind("again").unwrap_or_default()])) {
            shown.push(match one.role {
                Role::Main => one.name.to_string(),
                Role::InCall => format!("!{}@{}", one.name, one.at),
                Role::OneOf(group) => {
                    let number = groups.iter().position(|known| *known == group).unwrap_or(groups.len());
                    groups.extend((number == groups.len()).then_some(group));
                    format!("{number}{}", one.name)
                }
            });
        }
        shown.join(" ")
    }

    #[test]
    fn the_names_that_a_macro_is_given() {
        let text = "#[derive(Builder)]\n#[builder(x)]\npub struct Channel { r#type: u8, pub size: Vec<u8> }\nmod m {\n    #[bon]\n    impl a::Pool<u8> {\n        #[builder]\n        pub fn open(size: u32, mut other: u8) -> Self { x!(size) }\n        const A: u8 = 1;\n    }\n    fields!(wide high wide);\n    fn f() {\n        #[derive(A)]\n        enum E { X { y: u8, z: u8 }, W { y: u8 } }\n        made![one, again + again];\n    }\n}\n#[component]\nfn view(name: String, (a, b): (u8, u8)) {}\n";
        assert_eq!(given(text, "derive(|Builder"), "Channel 0type 0size");
        assert_eq!([given(text, "struct |Channel"), given(text, "|size: Vec")], ["Channel 0type 0size"; 2]);
        assert_eq!(given(text, "#[|bon"), "Pool 0open 0A 1size 1other");
        assert_eq!([given(text, "#[|builder]"), given(text, "|size: u32")], ["open 0size 0other"; 2]);
        assert_eq!(given(text, "derive(|A"), "E 0X 1y 1z 0W 2y");
        assert_eq!(given(text, "|fields!"), format!("!wide@{} !high@{}", text.find("wide").unwrap(), text.find("high").unwrap()));
        assert_eq!(given(text, "|made!"), format!("!one@{} !again@{}", text.find("one,").unwrap(), text.rfind("again").unwrap()));
        assert_eq!(given(text, "#[|component"), "view 0name");
        let tree = ridx_syntax::parse(text);
        let is_one = |mark: &str| {
            let at = text.find(&mark.replace('|', "")).unwrap() + mark.find('|').unwrap();
            is_parameter(&tree, input_at(&tree, at).unwrap(), at)
        };
        let text = "#[derive(Draw)]\n#[draw(width = \"of::wide\", made(1))]\nstruct One { high: u8 }\nfields!(low = 1);\nother!(a::fields![deep], (high));\n";
        let tree = ridx_syntax::parse(text);
        let has = |mark: &str, name: &str| is_given(&tree, text.find(mark).unwrap(), &raw_names::places(text, name).map(|place| place.start).collect());
        assert_eq!(["Draw", "draw", "width", "wide", "made", "One", "high", "low"].map(|name| has("Draw", name)), [false, true, true, true, true, true, true, false]);
        assert_eq!((has("\"of", "wide"), has("\"of", "high"), has("fields", "low")), (true, false, true));
        assert_eq!([has("a::fields", "deep"), has("a::fields", "high"), has("other", "high"), has("One", "x"), has("(high)", "x")], [true, false, true, false, false]);
        assert!(is_given(&tree, text.len() - 1, &HashSet::new()));
        let called = |mark: &str| call_at(&tree, text.find(mark).unwrap()).map(|(name, inside)| format!("{} {}", &text[name..name + 6], &text[inside]));
        assert_eq!([called("a::fields"), called("fields!(low"), called("One {")], [Some("fields deep".to_string()), Some("fields low = 1".to_string()), None]);
        assert_eq!([is_one("|size: u32"), is_one("mut |other"), is_one("fn |open"), is_one("|size: Vec")], [true, true, false, false]);
        let text = "#[derive(a::Draw, r#Low)]\n#[b::args(x)]\nstruct One { high: u8 }\nfn f() {\n    #[c::one]\n    fn g() {}\n    a::d!(x);\n}\n";
        let tree = ridx_syntax::parse(text);
        let macros = |mark: &str| macros_at(&tree, text.find(mark).unwrap()).into_iter().map(|at| name_at(text, at).unwrap()).collect::<Vec<_>>().join(" ");
        assert_eq!([macros("a::Draw"), macros("r#Low"), macros("a::d")], ["Draw", "Low", "d"]);
        assert_eq!([macros("One"), macros("#[b"), macros("g()"), macros("f()")], ["derive a Draw Low b args x", "derive a Draw Low b args x", "c one", ""]);
    }

    /// A name can be in a string, or be a word of the macro.
    #[test]
    fn the_names_in_attributes() {
        let text = "#[derive(Builder)]\n#[builder(name = \"Maker\", kind = Of, by = a::path, skip)]\nstruct Trip {\n    #[builder(each = r\"stop\", text = \"two words\")]\n    #[other]\n    pub(crate) stops: [u32; 2],\n    far: u32,\n}\n#[args]\nfn go(#[start(name = \"on\")] mut from: u32, #[end] to: u32) {}\nenum E { #[x(\"y\")] One { #[z = \"w\"] of: u8 } }\n";
        let named = |given: String| given.split(' ').map(|name| name.split('@').next().unwrap().to_string()).collect::<Vec<_>>().join(" ");
        assert_eq!(named(given(text, "derive(|Builder")), "Trip 0stops 0far !Maker !Of !stop");
        assert_eq!(named(given(text, "#[|start(")), "go 0from 0to !on");
        let tree = ridx_syntax::parse(text);
        let names = |mark: &str| {
            let at = text.find(mark).unwrap();
            names_at(&tree, input_at(&tree, at).unwrap(), at).into_iter().map(|at| name_at(text, at).unwrap_or("-")).collect::<Vec<_>>().join(" ")
        };
        assert_eq!([names("\"Maker"), names("Trip"), names("Builder)")], ["- Maker", "Trip", "Builder"]);
        assert_eq!(
            [names("r\"stop"), names("\"two"), names("#[other"), names("each"), names("u32; 2"), names("far")],
            ["r stop stops", "- stops", "- stops", "each stops", "u32", "far"]
        );
        assert_eq!([names("\"on"), names("from"), names("[end"), names("\"y"), names("\"w")], ["- on from", "from", "- to", "- y One", "- w of"]);
    }
}
