/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A struct literal may not stand bare in the head of `if`, `while`, `match` or `for … in`: `if v >= V { a: 1 } {`
//! does not parse. When `Name(..)` becomes `Name { .. }` there, the literal is wrapped in parentheses, which rustc
//! keeps without an `unused_parens` warning. Patterns (`if let Name(x) = …`, `for Name(x) in …`), match guards and
//! constructors already inside `( … )` or `[ … ]` are left as they are.

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Start of the path that ends with the name at `name_start` (`crate::a::Name`, `Self`).
pub(crate) fn path_start(masked: &str, name_start: usize) -> usize {
    let b = masked.as_bytes();
    let mut p = name_start;
    loop {
        let mut q = p;
        while q > 0 && b[q - 1].is_ascii_whitespace() {
            q -= 1;
        }
        if q < 2 || &b[q - 2..q] != b"::" {
            return p;
        }
        let mut s = q - 2;
        while s > 0 && b[s - 1].is_ascii_whitespace() {
            s -= 1;
        }
        let e = s;
        while s > 0 && is_ident(b[s - 1]) {
            s -= 1;
        }
        if s == e {
            return p;
        }
        p = s;
    }
}

#[derive(PartialEq)]
enum Head {
    None,
    Cond { in_let_pattern: bool },
    Match,
    ForPattern,
    ForExpr,
}

/// Where the statement around `at` begins: just past the nearest `{`, `}`, `;`, `,` or `=>` at the same depth.
/// `None` when an open `(` or `[` encloses `at`: a literal is allowed there.
fn segment_start(b: &[u8], at: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut k = at;
    while k > 0 {
        k -= 1;
        match b[k] {
            b')' | b']' => depth += 1,
            b'}' if depth > 0 => depth += 1,
            b'(' | b'[' if depth == 0 => return None,
            b'(' | b'[' | b'{' if depth > 0 => depth -= 1,
            b'{' | b'}' | b';' | b',' if depth == 0 => return Some(k + 1),
            b'>' if depth == 0 && k > 0 && b[k - 1] == b'=' => return Some(k + 1),
            _ => {}
        }
    }
    Some(0)
}

/// The head the depth-0 tokens of `b[lo..hi]` leave `hi` in.
fn head_before(b: &[u8], lo: usize, hi: usize) -> Head {
    let (mut head, mut depth, mut k) = (Head::None, 0usize, lo);
    while k < hi {
        let c = b[k];
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 => {
                let prev = if k > 0 { b[k - 1] } else { b' ' };
                let next = b.get(k + 1).copied().unwrap_or(b' ');
                if !matches!(prev, b'=' | b'!' | b'<' | b'>') && !matches!(next, b'=' | b'>') && head == (Head::Cond { in_let_pattern: true }) {
                    head = Head::Cond { in_let_pattern: false };
                }
            }
            _ if depth == 0 && is_ident(c) && (k == 0 || !is_ident(b[k - 1])) => {
                let mut e = k;
                while e < hi && is_ident(b[e]) {
                    e += 1;
                }
                let raw = k >= 2 && &b[k - 2..k] == b"r#";
                match &b[k..e] {
                    _ if raw => {}
                    b"if" | b"while" => head = Head::Cond { in_let_pattern: false },
                    b"let" if matches!(head, Head::Cond { .. }) => head = Head::Cond { in_let_pattern: true },
                    b"match" => head = Head::Match,
                    b"for" => head = Head::ForPattern,
                    b"in" if head == Head::ForPattern => head = Head::ForExpr,
                    _ => {}
                }
                k = e;
                continue;
            }
            _ => {}
        }
        k += 1;
    }
    head
}

/// Whether the first token past `from` at depth 0 that ends the expression is the `{` of a block (not `=>` of a guard).
fn block_follows(b: &[u8], from: usize) -> bool {
    let mut depth = 0usize;
    for k in from..b.len() {
        match b[k] {
            b'(' | b'[' => depth += 1,
            b')' | b']' if depth == 0 => return false,
            b')' | b']' => depth -= 1,
            b'{' if depth == 0 => return true,
            b'}' | b';' if depth == 0 => return false,
            b'=' if depth == 0 && b.get(k + 1) == Some(&b'>') => return false,
            _ => {}
        }
    }
    false
}

/// Where to put `(` when the constructor whose path starts at `start` and whose `( … )` ends before `end` is an
/// expression in a condition head; `None` when the brace literal may stay bare.
pub(crate) fn paren_start(masked: &str, start: usize, end: usize) -> Option<usize> {
    let b = masked.as_bytes();
    let lo = segment_start(b, start)?;
    let wrap = match head_before(b, lo, start) {
        Head::Cond { in_let_pattern } => !in_let_pattern,
        Head::Match | Head::ForExpr => true,
        Head::None | Head::ForPattern => false,
    };
    (wrap && block_follows(b, end)).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::{paren_start, path_start};

    fn wraps(src: &str, ctor: &str) -> bool {
        let start = src.find(ctor).unwrap();
        let paren = ctor.find('(').unwrap();
        let name = ctor[..paren].rfind("::").map_or(0, |i| i + 2);
        let end = super::super::skip_balanced(src.as_bytes(), start + paren, b'(', b')').unwrap();
        let path = path_start(src, start + name);
        assert_eq!(path, start, "{src}");
        paren_start(src, path, end).is_some()
    }

    #[test]
    fn expressions_in_heads_are_wrapped() {
        for (src, ctor) in [
            ("fn f(v: V) { if v >= V(1, 59) { } }", "V(1, 59)"),
            ("fn f(d: C) { if d > C(0) {} }", "C(0)"),
            ("fn f(d: C) { while d != C(0) {} }", "C(0)"),
            ("fn f(d: C) { match C(0) { _ => {} } }", "C(0)"),
            ("fn f() { for x in m::C(0) {} }", "m::C(0)"),
            ("fn f(o: Option<C>) { if let Some(_) = o && o == Some(C(0)) {} else if o.is_none() && C(1) == x {} }", "C(1)"),
            ("fn f(o: C) { if let C(_) = o && o == crate::C(2) {} }", "crate::C(2)"),
        ] {
            assert!(wraps(src, ctor), "{src}");
        }
    }

    #[test]
    fn patterns_guards_and_bracketed_stay() {
        for (src, ctor) in [
            ("fn f(o: C) { if let C(x) = o {} }", "C(x)"),
            ("fn f(o: C) { while let Some(C(x)) = o {} }", "C(x)"),
            ("fn f(v: Vec<C>) { for C(x) in v {} }", "C(x)"),
            ("fn f(o: C) { match o { C(x) => {} } }", "C(x)"),
            ("fn f(o: C) { match o { x if x == C(1) => {} } }", "C(1)"),
            ("fn f(d: C) { if (d > C(0)) {} }", "C(0)"),
            ("fn f(d: C) { if g(C(0)) {} }", "C(0)"),
            ("fn f(d: C) { if [C(0)].contains(&d) {} }", "C(0)"),
            ("fn f(d: C) -> C { let x = d > C(0); C(3) }", "C(3)"),
            ("fn f(d: C) { if d > { C(0) } {} }", "C(0)"),
        ] {
            assert!(!wraps(src, ctor), "{src}");
        }
    }
}
