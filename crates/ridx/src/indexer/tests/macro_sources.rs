/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The sources of the procedural macros that the tests of renames use.

/// `#[derive(Make)]` works as several known ones do. For a struct it makes `PlanBuilder` at the name of the struct, which has a method `with_wide` for each field at
/// the place of the derive, and one with the name and the place of the field. `#[made(name = "Maker")]` tells how the builder is called, and `#[made(each = "stop")]`
/// or `#[made(prefix = "set")]` in front of a field how one more method is: what is made of a string has its place. For `OpenError` it makes `OpenSnafu`. For an enum
/// it makes `ColorIter`, and `is_dark_red` for each variant. `#[args]` gives a function `greet` a `GreetArgs` with a method for each parameter, at the place of that.
/// `#[derive(Draw)]` has all names in its own code.
pub(super) const MAKE: &str = "use proc_macro::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};
fn code(text: &str) -> TokenStream {
    text.parse().unwrap()
}
fn group(of: Delimiter, code: TokenStream) -> TokenStream {
    TokenTree::Group(Group::new(of, code)).into()
}
fn snake(name: &str) -> String {
    let mut made = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !made.is_empty() {
            made.push('_');
        }
        made.extend(c.to_lowercase());
    }
    made
}
fn ident(name: String, span: Span) -> TokenStream {
    TokenTree::Ident(Ident::new(&name, span)).into()
}
fn method(name: TokenStream, takes: &str) -> TokenStream {
    let mut made = code(\"pub fn\");
    made.extend(name);
    made.extend(code(takes));
    made
}
/// The names in front of a `:`, or in front of a `,` for those of an enum.
fn names(body: TokenStream, behind: &str) -> Vec<Ident> {
    let tokens: Vec<TokenTree> = body.into_iter().collect();
    let is_end = |at: usize| tokens.get(at).is_none_or(|next| next.to_string() == behind);
    let named = tokens.iter().enumerate().filter(|(at, _)| is_end(at + 1));
    named.filter_map(|(_, token)| if let TokenTree::Ident(name) = token { Some(name.clone()) } else { None }).collect()
}
fn parts(item: TokenStream, word: &str) -> (Ident, TokenStream) {
    let mut tokens = item.into_iter().skip_while(|token| token.to_string() != word).skip(1);
    let Some(TokenTree::Ident(name)) = tokens.next() else { panic!(\"a name\") };
    let body = tokens.find_map(|token| if let TokenTree::Group(body) = token { Some(body.stream()) } else { None });
    (name, body.unwrap_or_default())
}
/// The key and the string of each `#[made(key = …)]`, with the next name in front of a `:`.
fn told(of: &TokenStream) -> Vec<(String, Literal, String)> {
    let tokens: Vec<TokenTree> = of.clone().into_iter().collect();
    let mut found = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        let TokenTree::Group(attribute) = token else { continue };
        let inside: Vec<TokenTree> = attribute.stream().into_iter().collect();
        let [TokenTree::Ident(name), TokenTree::Group(of)] = &inside[..] else { continue };
        let words: Vec<TokenTree> = of.stream().into_iter().collect();
        let [TokenTree::Ident(key), _, TokenTree::Literal(text)] = &words[..] else { continue };
        let next = tokens[at..].windows(2).find(|two| two[1].to_string() == \":\").map(|two| two[0].to_string());
        if name.to_string() == \"made\" {
            found.push((key.to_string(), text.clone(), next.unwrap_or_default()));
        }
    }
    found
}
#[proc_macro_derive(Make, attributes(made))]
pub fn make(item: TokenStream) -> TokenStream {
    let is_enum = item.clone().into_iter().any(|token| token.to_string() == \"enum\");
    let own = told(&item).into_iter().map(|(_, text, _)| (text.to_string().replace('\"', \"\"), text.span())).next();
    let (name, body) = parts(item, if is_enum { \"enum\" } else { \"struct\" });
    let mut methods = TokenStream::new();
    let mut made = TokenStream::new();
    if is_enum {
        made.extend(code(\"pub struct\"));
        made.extend(ident(format!(\"{name}Iter\"), Span::call_site()));
        made.extend(code(\"; impl\"));
        made.extend(ident(name.to_string(), name.span()));
        for variant in names(body, \",\") {
            methods.extend(method(ident(format!(\"is_{}\", snake(&variant.to_string())), Span::call_site()), \"(&self) -> bool { true }\"));
        }
    } else {
        let called = match name.to_string().strip_suffix(\"Error\") {
            Some(start) => format!(\"{start}Snafu\"),
            None => format!(\"{name}Builder\"),
        };
        let builder = own.map_or(ident(called, name.span()), |(name, span)| ident(name, span));
        made.extend(code(\"#[derive(Default)] pub struct\"));
        made.extend(builder.clone());
        made.extend(code(\"; impl\"));
        made.extend(builder);
        for (key, text, field) in told(&body) {
            let word = text.to_string().replace('\"', \"\");
            let all = if key == \"prefix\" { vec![format!(\"{word}_{field}\")] } else { vec![word.clone(), format!(\"{word}_all\")] };
            all.into_iter().for_each(|name| methods.extend(method(ident(name, text.span()), \"(&self) -> u32 { 1 }\")));
        }
        for field in names(body, \":\") {
            methods.extend(method(ident(format!(\"with_{field}\"), Span::call_site()), \"(&self) -> u32 { 1 }\"));
            methods.extend(method(TokenTree::Ident(field).into(), \"(&self) -> u32 { 1 }\"));
        }
    }
    made.extend(group(Delimiter::Brace, methods));
    made
}
#[proc_macro_attribute]
pub fn args(_: TokenStream, item: TokenStream) -> TokenStream {
    let (name, takes) = parts(item.clone(), \"fn\");
    let words: Vec<String> = name.to_string().split('_').map(|word| word[..1].to_uppercase() + &word[1..]).collect();
    let args = ident(format!(\"{}Args\", words.concat()), Span::call_site());
    let mut made = item;
    made.extend(code(\"#[derive(Default)] pub struct\"));
    made.extend(args.clone());
    made.extend(code(\"; impl\"));
    made.extend(args);
    let methods = names(takes, \":\").into_iter().map(|taken| method(TokenTree::Ident(taken).into(), \"(&self) -> u32 { 1 }\"));
    made.extend(group(Delimiter::Brace, methods.collect()));
    made
}
/// `each!(made, One, Two)` is `made!(One); made!(Two);`, as `all_tuples!` of `variadics_please` does it.
#[proc_macro]
pub fn each(input: TokenStream) -> TokenStream {
    let names: Vec<TokenTree> = input.into_iter().step_by(2).collect();
    let mut all = TokenStream::new();
    for of in &names[1..] {
        all.extend([names[0].clone()]);
        all.extend(code(\"!\"));
        all.extend(group(Delimiter::Parenthesis, of.clone().into()));
        all.extend(code(\";\"));
    }
    all
}
#[proc_macro_derive(Draw)]
pub fn draw(item: TokenStream) -> TokenStream {
    let (name, _) = parts(item, \"struct\");
    let turn = \"let tool = crate::shapes::Tool { size: 1 }; tool.turn() + crate::shapes::Spin::spin(&tool)\";
    let mut made = code(&format!(\"impl crate::shapes::Draw for {name} {{ const WIDTH: usize = crate::shapes::helper(); fn draw(&self) -> usize {{ {turn} }} }}\"));
    // This is at the name of the struct, as if the text had it there.
    let mut there = code(\"crate::shapes::marked() + crate::shapes::Tool { size: 1 }.mark()\").into_iter().map(|mut token| {
        token.set_span(name.span());
        token
    });
    made.extend(code(\"pub const fn of_tool(crate::shapes::Tool { size: _ }: &crate::shapes::Tool) {} impl crate::shapes::Turn for (Square,) { fn turned(&self) {} }\"));
    made.extend(code(\"pub const fn of_name() -> usize\"));
    made.extend(group(Delimiter::Brace, there.by_ref().collect()));
    made
}
";

/// `#[derive(Read)]` for a struct with fields. The string of `#[code("…")]` is an expression, as those of `serde` are. The names in that of `#[shown("…{name}")]` and
/// in a comment are variables that have the place of all of it, as with `thiserror` and `displaydoc`, and those of `#[told("…{name}")]` are where the derive is, as
/// with `snafu`.
pub(super) const READ: &str = "use proc_macro::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};
fn at(span: Span, code: TokenStream) -> TokenStream {
    let set = |token: TokenTree| match token {
        TokenTree::Group(group) => {
            let mut group = Group::new(group.delimiter(), at(span, group.stream()));
            group.set_span(span);
            group.into()
        }
        mut token => {
            token.set_span(span);
            token
        }
    };
    code.into_iter().map(set).collect()
}
// What a macro gives as `$code` is in a group of its own.
fn string(of: TokenStream) -> Option<Literal> {
    match of.into_iter().next()? {
        TokenTree::Literal(text) => Some(text),
        TokenTree::Group(group) => string(group.stream()),
        _ => None,
    }
}
fn strings(item: TokenStream, all: &mut Vec<(String, Literal)>) {
    let tokens: Vec<TokenTree> = item.into_iter().collect();
    for (number, token) in tokens.iter().enumerate() {
        let TokenTree::Group(group) = token else { continue };
        let is_attribute = number > 0 && tokens[number - 1].to_string() == \"#\";
        let inside: Vec<TokenTree> = group.stream().into_iter().collect();
        match &inside[..] {
            [name, TokenTree::Group(of)] if is_attribute => all.extend(string(of.stream()).map(|text| (name.to_string(), text))),
            [name, _, TokenTree::Literal(text)] if is_attribute => all.push((name.to_string(), text.clone())),
            _ => strings(group.stream(), all),
        }
    }
}
fn names(text: &str) -> impl Iterator<Item = &str> {
    text.split('{').skip(1).filter_map(|rest| rest.split(['}', ':']).next()).filter(|name| !name.is_empty())
}
fn ident(name: &str, span: Span) -> TokenStream {
    let name = name.trim_start_matches(\"r#\");
    let raw = name == \"type\";
    TokenTree::Ident(if raw { Ident::new_raw(name, span) } else { Ident::new(name, span) }).into()
}
#[proc_macro_derive(Read, attributes(code, shown, told))]
pub fn read(item: TokenStream) -> TokenStream {
    let all: Vec<TokenTree> = item.clone().into_iter().collect();
    let name = all.iter().skip_while(|token| token.to_string() != \"struct\").nth(1).unwrap().clone();
    let Some(TokenTree::Group(body)) = all.last() else { panic!(\"a struct\") };
    let tokens: Vec<TokenTree> = body.stream().into_iter().collect();
    let code = |text: &str| text.parse::<TokenStream>().unwrap();
    let mut fields = TokenStream::new();
    for two in tokens.windows(2).filter(|two| two[1].to_string() == \":\") {
        fields.extend([two[0].clone()]);
        fields.extend(code(\",\"));
    }
    let mut inside = code(\"let Self\");
    inside.extend([TokenTree::Group(Group::new(Delimiter::Brace, fields))]);
    inside.extend(code(\"= self;\"));
    let mut found = Vec::new();
    strings(item, &mut found);
    for (kind, literal) in found {
        let text = literal.to_string().replace(\"\\\\\\\"\", \"\\\"\");
        let mut read = Vec::new();
        match &kind[..] {
            \"code\" => read.push(at(literal.span(), code(&text[1..text.len() - 1]))),
            \"told\" => read.extend(names(&text).map(|name| ident(name, Span::call_site()))),
            \"shown\" | \"doc\" => read.extend(names(&text).map(|name| ident(name, literal.span()))),
            _ => {}
        }
        for value in read {
            inside.extend(code(\"let _ =\"));
            inside.extend(value);
            inside.extend(code(\";\"));
        }
    }
    let mut made = code(\"#[automatically_derived] #[allow(unused_variables)] impl\");
    made.extend([name]);
    let mut method = code(\"pub fn read(&self)\");
    method.extend([TokenTree::Group(Group::new(Delimiter::Brace, inside))]);
    made.extend([TokenTree::Group(Group::new(Delimiter::Brace, method))]);
    made
}
";
