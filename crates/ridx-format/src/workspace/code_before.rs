/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The code in front of a name, which can be on lines above, behind comments.

use crate::raw_names::token_at;

/// The code in front of the name at a line and a column of `text`, without the comments and the space at its end.
pub(super) fn code_before(text: &str, line: u32, col: u32) -> &str {
    let start: usize = text.split_inclusive('\n').take((line as usize).saturating_sub(1)).map(str::len).sum();
    trimmed(&text[..start + text[start..].chars().take((col as usize).saturating_sub(1)).map(char::len_utf8).sum::<usize>()])
}

/// `text` without the comments and the space at its end.
fn trimmed(text: &str) -> &str {
    let mut code = text.trim_end();
    loop {
        let last = code.rfind('\n').map_or(0, |end| end + 1);
        // `//` in a string is no comment.
        let is_comment = |found: &usize| code[last..last + found].matches('"').count().is_multiple_of(2);
        let comment = match code.strip_suffix("*/") {
            Some(comment) => comment.rfind("/*"),
            None if text[code.len()..].contains('\n') => code[last..].match_indices("//").map(|(found, _)| found).find(is_comment).map(|found| last + found),
            None => None,
        };
        let Some(comment) = comment else { return code };
        code = code[..comment].trim_end();
    }
}

/// The last name of the path in front of the name at a line and a column of `text`, and the line and the column that it starts at: `b` of `a::b::name`, and of
/// `use a::{b::{c, name}}`.
pub(super) fn module_before(text: &str, line: u32, col: u32) -> Option<(&str, (u32, u32))> {
    let mut before = code_before(text, line, col);
    while !before.ends_with("::") {
        let mut depth = if before.ends_with(['{', ',']) { 0 } else { return None };
        // Back to the brace that is not closed there. A `use` has no `;`.
        while depth >= 0 {
            let last = before.chars().next_back().filter(|&last| last != ';')?;
            depth += i32::from(last == '}') - i32::from(last == '{');
            before = trimmed(&before[..before.len() - last.len_utf8()]);
        }
    }
    let path = trimmed(before.strip_suffix("::")?);
    let name = token_at(path, path.len())?;
    let line = path[..name.start].rfind('\n').map_or(0, |end| end + 1);
    let place = (path[..name.start].matches('\n').count() as u32 + 1, path[line..name.start].chars().count() as u32 + 1);
    Some((&path[name], place))
}

#[cfg(test)]
mod tests {
    /// What is asked about is `name`, the last one.
    #[test]
    fn the_code_in_front_of_a_name() {
        for (text, expected) in [
            ("pub fn name()", "pub fn"),
            ("pub fn\n    name()", "pub fn"),
            ("pub fn // of\n    // more::\n    name()", "pub fn"),
            ("pub fn /* of */ name()", "pub fn"),
            ("pub fn /* of */ // more\n/* yet\n more */ name()", "pub fn"),
            ("dep::\n        name!()", "dep::"),
            ("let a = 1; // see dep::\nname!()", "let a = 1;"),
            ("open(\"http://of\")\n    .name()", "open(\"http://of\")\n    ."),
            ("open(\"http://of\", // more\n    name)", "open(\"http://of\","),
            ("let вид = 1; name", "let вид = 1;"),
            ("// only\nname", ""),
            ("name", ""),
        ] {
            let at = text.rfind("name").unwrap();
            let line = text[..at].rfind('\n').map_or(0, |end| end + 1);
            let place = (text[..at].matches('\n').count() as u32 + 1, text[line..at].chars().count() as u32 + 1);
            assert_eq!(super::code_before(text, place.0, place.1), expected, "{text}");
        }
    }

    #[test]
    fn the_module_in_front_of_a_name() {
        for (text, expected) in [
            ("a::b::name()", Some("1:4 b")),
            ("a::r#b ::\n    name", Some("1:4 r#b")),
            ("a::\n  b::\n    name", Some("2:3 b")),
            ("use crate::name;", Some("1:5 crate")),
            ("use a::{b::{c, name}, d};", Some("1:9 b")),
            ("use a::{b::{c}, name};", Some("1:5 a")),
            ("pub use a::{\n    b,\n    name,\n};", Some("1:9 a")),
            ("use a::{b /* } */, /* c::{ */ name};", Some("1:5 a")),
            ("use a /* of */ :: // b::\n  { name };", Some("1:5 a")),
            ("use a::{b, {name}};", Some("1:5 a")),
            ("use {b::c, name};", None),
            ("fn of() { a::b(); call(c, name) }", None),
            ("fn of() { call(a::b, name) }", None),
            ("a::b { name }", None),
            ("name()", None),
            ("::name", None),
        ] {
            let at = text.rfind("name").unwrap();
            let line = text[..at].rfind('\n').map_or(0, |end| end + 1);
            let place = (text[..at].matches('\n').count() as u32 + 1, (at - line) as u32 + 1);
            let found = super::module_before(text, place.0, place.1);
            let shown = found.map(|(name, (line, col))| format!("{line}:{col} {name}"));
            assert_eq!(shown.as_deref(), expected, "{text}");
        }
    }
}
