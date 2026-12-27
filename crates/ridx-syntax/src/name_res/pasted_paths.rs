/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names in the call of a macro that the macro puts a path in front of: `bind` in `syscall!(bind(socket))`, where the body has `libc::$name($($arg),*)`. They
//! stand for the item at the end of that path, and for no item of the name around the call.

use super::body_walk::FileResolver;
use super::db::GlobalDefId;
use super::mbe_parse::MacroRulesDef;
use super::path_ctx_resolve::RawSeg;
use super::path_res::{PathCtx, ResTarget};
use super::per_ns::LocalItemId;
use super::tok_slice_scan::{find_matching_delim, next_sig};
use crate::token::{Token, TokenKind as T};
use crate::tree::NodeId;
use std::collections::HashMap;

/// What the calls in a file were found to have of such names.
#[derive(Default)]
pub(super) struct Pasted<'a> {
    /// The macros that were looked at: the body of one that does so, with the name of its crate.
    macros: HashMap<(GlobalDefId, LocalItemId), Option<(&'a str, &'a str)>>,
    /// By the bytes that the names start at.
    names: HashMap<u32, Front>,
}

/// What a macro has in front of a name that it is called with.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Front {
    /// No path: the name stands for what it does where the call is.
    Nothing,
    /// `libc::`, and whether that begins with `::`.
    Path(bool, Vec<String>),
    /// A type, or what is before a dot.
    Other,
}

impl FileResolver<'_, '_> {
    /// Finds the names between the brackets that `toks` begin with, those of a call of the macro `called`, which that puts something in front of.
    pub(super) fn find_pasted(&mut self, called: Option<ResTarget>, toks: &[Token]) {
        let Some(ResTarget::Def { def, local, .. }) = called else { return };
        let (map, db) = (self.map, self.db);
        let body = || map.local_macro_body(local).map(|body| (body, "crate")).or_else(|| db.macro_rules_by_def(map.krate, def));
        let Some((body, of)) = *self.pasted.macros.entry((def, local)).or_insert_with(|| body().filter(|(body, _)| has_pasted(body))) else { return };
        let brackets = next_sig(toks, 0).filter(|(_, token)| matches!(token.kind, T::LParen | T::LBracket | T::LBrace));
        let Some((open, close)) = brackets.and_then(|(open, _)| Some((open, find_matching_delim(toks, open)?))) else { return };
        let start = toks[open].end;
        let Some(inner) = self.st.src.get(start as usize..toks[close].start as usize) else { return };
        let mut spans = Vec::new();
        let Some(made) = MacroRulesDef::of_body(body).and_then(|rules| rules.expand_with_spans(inner, start, of, &mut spans)) else { return };
        let mut found: HashMap<u32, Front> = HashMap::new();
        for span in spans {
            let (before, name) = (&made[..span.exp_start as usize], &made[span.exp_start as usize..span.exp_end as usize]);
            if !is_name(name) || is_spelled(before) {
                continue;
            }
            let front = front_of(before);
            let known = found.entry(span.orig_start).or_insert_with(|| front.clone());
            if *known != front {
                *known = if front == Front::Nothing || *known == Front::Nothing { Front::Nothing } else { Front::Other };
            }
        }
        self.pasted.names.extend(found.into_iter().filter(|(_, front)| *front != Front::Nothing));
    }

    /// What `name`, one in a call, stands for when the macro puts something in front of it: the item at the end of that path, or nothing that is known here.
    /// `None` for another name. `contexts`: those to try, in this order.
    pub(super) fn resolve_pasted(&mut self, name: RawSeg<'_>, contexts: &[PathCtx]) -> Option<Option<ResTarget>> {
        let front = self.pasted.names.get(&name.start)?.clone();
        let Front::Path(is_rooted, path) = front else { return Some(None) };
        let kind = |name: &str| match name {
            "crate" => T::Crate,
            "self" => T::SelfKw,
            "super" => T::Super,
            "Self" => T::SelfType,
            _ => T::Ident,
        };
        // They have no place in the text.
        let mut names: Vec<RawSeg<'_>> = path.iter().map(|of| RawSeg { start: 0, end: 0, tok_kind: kind(of), name: of, seg_node: NodeId(u32::MAX) }).collect();
        names.push(name);
        Some(contexts.iter().find_map(|&context| self.resolve_raw_path(NodeId(u32::MAX), is_rooted, &names, context)))
    }
}

/// Whether the macro with the body `body` has a variable behind `::` or a dot.
fn has_pasted(body: &str) -> bool {
    let end = |name: &str| name.find(|c: char| c != '_' && !c.is_alphanumeric()).unwrap_or(name.len());
    let is_variable = |name: &str| !matches!(&name[..end(name)], "" | "crate");
    body.match_indices('$').any(|(at, _)| is_variable(&body[at + 1..]) && front_of(&body[..at]) != Front::Nothing)
}

fn is_name(text: &str) -> bool {
    let name = text.strip_prefix("r#").unwrap_or(text);
    name.starts_with(|c: char| c == '_' || c.is_alphabetic()) && name.chars().all(|c| c == '_' || c.is_alphanumeric())
}

/// Whether the macro makes a string of what follows: `stringify!($name)`.
fn is_spelled(before: &str) -> bool {
    let of = before.trim_end().strip_suffix('(').and_then(|before| before.trim_end().strip_suffix('!'));
    of.is_some_and(|of| of.trim_end().ends_with("stringify"))
}

/// What stands in front of the name behind `before`.
fn front_of(before: &str) -> Front {
    let before = before.trim_end();
    if before.ends_with('.') && !before.ends_with("..") {
        return Front::Other;
    }
    let (mut rest, mut names) = (before.strip_suffix("::"), Vec::new());
    while let Some(before) = rest.map(str::trim_end) {
        let start = before.rfind(|c: char| c != '_' && !c.is_alphanumeric()).map_or(0, |at| at + before[at..].chars().next().map_or(0, char::len_utf8));
        let name = &before[start..];
        if !is_name(name) {
            // `::libc::`, or a type: `<Of as Trait>::`, `Of::<u8>::`, `$of::`.
            return if names.is_empty() || before.ends_with(['>', '$']) { Front::Other } else { Front::Path(true, names) };
        }
        names.insert(0, name.to_string());
        let before = before[..start].strip_suffix("r#").unwrap_or(&before[..start]);
        if before.ends_with('$') {
            return Front::Other;
        }
        rest = before.trim_end().strip_suffix("::");
    }
    if names.is_empty() {
        Front::Nothing
    } else {
        Front::Path(false, names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_in_front_of_a_name() {
        let path = |is_rooted: bool, names: &[&str]| Front::Path(is_rooted, names.iter().map(ToString::to_string).collect());
        for (before, front) in [
            ("unsafe { libc :: ", path(false, &["libc"])),
            ("{ :: mio :: sys::", path(true, &["mio", "sys"])),
            ("return crate ::r#type::", path(false, &["crate", "type"])),
            ("= é::", path(false, &["é"])),
            ("Kind::<u8>::", Front::Other),
            ("<Kind as Named>::Of::", Front::Other),
            ("$of::", Front::Other),
            ("self . ", Front::Other),
            ("0..", Front::Nothing),
            ("const ", Front::Nothing),
            ("", Front::Nothing),
        ] {
            assert_eq!(front_of(before), front, "{before}");
        }
        assert!(has_pasted("{ ($name:ident) => { libc::$name() } }") && has_pasted("{ ($of:expr, $name:ident) => { $of.$name } }"));
        assert!(has_pasted("{ ($crate_name:ident) => { libc::$crate_name() } }") && !has_pasted("{ () => { of::$crate::made() } }"));
        assert!(!has_pasted("{ ($name:ident) => { $crate::made($name) } }") && !has_pasted("{ ($($end:expr),*) => { $(0..$end),* } }"));
        assert!(is_spelled("concat ! ( stringify ! ( ") && !is_spelled("format ! ( "));
    }
}
