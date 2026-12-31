/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Text helpers of `Implement default members`: a member's parameter list, trait generic substitution, reindenting.

use super::action_generics_sub::GenericDecl;
use super::action_parse::{is_ident_byte, mask_comments_and_strings};
use super::action_parse_decl::{extract_angle_generics, next_ident_token};
use super::action_parse_items::skip_balanced;
use std::collections::HashSet;

pub(crate) fn extract_first_paren_masked(fn_masked: &str) -> Option<String> {
    let mb = fn_masked.as_bytes();
    let mut i = 0usize;
    while i + 2 <= mb.len() {
        if &mb[i..i + 2] == b"fn" && (i == 0 || !is_ident_byte(mb[i - 1])) && (i + 2 == mb.len() || !is_ident_byte(mb[i + 2])) {
            let (_, name_end) = next_ident_token(fn_masked, i + 2)?;
            let (_, after_g) = extract_angle_generics(fn_masked, fn_masked, name_end);
            let mut p = after_g;
            while p < mb.len() && mb[p].is_ascii_whitespace() {
                p += 1;
            }
            let rp = skip_balanced(mb, p, b'(', b')')?;
            return Some(fn_masked[p + 1..rp - 1].to_string());
        }
        i += 1;
    }
    None
}

pub(crate) fn substitute_trait_generics(
    fn_src: &str,
    fn_masked: &str,
    params_masked: &str,
    trait_gens: &[GenericDecl],
    trait_args: &[String],
    shadowed: &HashSet<String>,
) -> (String, String, String) {
    if trait_gens.is_empty() {
        return (fn_src.to_string(), fn_masked.to_string(), params_masked.to_string());
    }
    let mut cur_src = fn_src.to_string();
    for (g, arg) in trait_gens.iter().zip(trait_args.iter()) {
        if shadowed.contains(&g.name) {
            continue;
        }
        cur_src = replace_ident_or_lt(&cur_src, &g.name, arg);
    }
    let new_masked = mask_comments_and_strings(&cur_src);
    let new_params = if let Some(lp) = new_masked.find('(') {
        skip_balanced(new_masked.as_bytes(), lp, b'(', b')').map(|rp| new_masked[lp + 1..rp - 1].to_string()).unwrap_or_default()
    } else {
        params_masked.to_string()
    };
    (cur_src, new_masked, new_params)
}

pub(crate) fn replace_ident_or_lt(src: &str, target: &str, replacement: &str) -> String {
    let masked = mask_comments_and_strings(src);
    let mb = masked.as_bytes();
    let tb = target.as_bytes();
    let mut out = String::with_capacity(src.len() + 16);
    let mut i = 0usize;
    while i < mb.len() {
        if i + tb.len() <= mb.len() && &mb[i..i + tb.len()] == tb {
            let prev_ok = i == 0 || (!is_ident_byte(mb[i - 1]) && mb[i - 1] != b'.' && !(i >= 2 && &mb[i - 2..i] == b"::"));
            let next_ok = i + tb.len() == mb.len() || !is_ident_byte(mb[i + tb.len()]);
            if prev_ok && next_ok {
                out.push_str(replacement);
                i += tb.len();
                continue;
            }
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(crate) fn reindent_member_block(fn_src: &str, member_indent: &str) -> String {
    let lines: Vec<&str> = fn_src.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let base_indent = lines.iter().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    let mut out = Vec::with_capacity(lines.len());
    out.push(format!("{member_indent}{}", lines[0].trim()));
    for l in lines.iter().skip(1) {
        if l.trim().is_empty() {
            out.push(String::new());
        } else {
            let strip = base_indent.min(l.len() - l.trim_start().len());
            out.push(format!("{member_indent}{}", &l[strip..]));
        }
    }
    out.join("\n")
}
