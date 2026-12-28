/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Line mapping and whitespace/comment stripping for document overlays.

use super::{DocumentOverlay, LineMap};

/// `text` up to the byte `at`, without the spaces and comments at its end, also without the line comment that `at` is in. `opaque` are the
/// comments and literals of the text, in order.
pub(super) fn code_before<'t>(text: &'t str, opaque: &[(usize, usize)], at: usize) -> &'t str {
    let before = opaque.partition_point(|&(_, end)| end <= at);
    let comment = opaque.get(before).filter(|&&(start, _)| start < at && text[start..].starts_with("//"));
    let mut code = text[..comment.map_or(at, |&(start, _)| start)].trim_end();
    for &(start, end) in opaque[..before].iter().rev() {
        if end < code.len() || !text[start..].starts_with('/') {
            break;
        }
        code = text[..start].trim_end();
    }
    code
}

pub fn strip_trailing_whitespace_and_comments(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut cur = bytes.len();

    loop {
        while cur > 0 && bytes[cur - 1].is_ascii_whitespace() {
            cur -= 1;
        }

        if cur >= 2 && bytes[cur - 2] == b'*' && bytes[cur - 1] == b'/' {
            let mut depth = 1usize;
            let mut scan = cur - 2;
            let mut found_start = None;
            while scan >= 2 {
                if bytes[scan - 2] == b'*' && bytes[scan - 1] == b'/' {
                    depth += 1;
                    scan -= 2;
                } else if bytes[scan - 2] == b'/' && bytes[scan - 1] == b'*' {
                    depth -= 1;
                    scan -= 2;
                    if depth == 0 {
                        found_start = Some(scan);
                        break;
                    }
                } else {
                    scan -= 1;
                }
            }
            if let Some(start) = found_start {
                cur = start;
                continue;
            }
        }

        let line_start = s[..cur].rfind('\n').map_or(0, |end| end + 1);
        if let Some(comment) = s[line_start..cur].find("//") {
            // The `//` of `"https://…"` starts none, and a string that ends here can have started in a line above.
            if s[line_start..cur].contains('"') {
                let tokens = ridx_syntax::lex(&s[..cur]);
                return &s[..tokens.iter().rev().find(|token| !token.is_trivia()).map_or(0, |token| token.range().end)];
            }
            cur = line_start + comment;
            continue;
        }

        break;
    }

    &s[..cur]
}

pub fn strip_leading_whitespace_and_comments(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut cur = 0;

    loop {
        while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
            cur += 1;
        }

        if cur + 2 <= bytes.len() && bytes[cur] == b'/' && bytes[cur + 1] == b'/' {
            while cur < bytes.len() && bytes[cur] != b'\n' {
                cur += 1;
            }
            continue;
        }

        if cur + 2 <= bytes.len() && bytes[cur] == b'/' && bytes[cur + 1] == b'*' {
            let mut depth = 1usize;
            cur += 2;
            while cur + 2 <= bytes.len() {
                if bytes[cur] == b'/' && bytes[cur + 1] == b'*' {
                    depth += 1;
                    cur += 2;
                } else if bytes[cur] == b'*' && bytes[cur + 1] == b'/' {
                    depth -= 1;
                    cur += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    cur += 1;
                }
            }
            continue;
        }

        break;
    }

    &s[cur..]
}

pub fn is_byte_in_string_or_comment(line_str: &str, target_byte: usize) -> bool {
    let bytes = line_str.as_bytes();
    let mut i = 0;
    let len = bytes.len();
    while i < len {
        let b = bytes[i];
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            return target_byte >= i;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            let end = if closed { i } else { len };
            if target_byte >= start && target_byte < end {
                return true;
            }
            continue;
        }
        if b == b'\'' {
            // Distinguish lifetime (e.g. 'a, 'static) from char literal (e.g. 'c', '\n')
            let mut is_lifetime = false;
            if i + 1 < len && (bytes[i + 1] == b'_' || bytes[i + 1].is_ascii_alphabetic()) {
                let mut scan = i + 1;
                while scan < len && (bytes[scan] == b'_' || bytes[scan].is_ascii_alphanumeric()) {
                    scan += 1;
                }
                if scan >= len || bytes[scan] != b'\'' {
                    is_lifetime = true;
                }
            }
            if is_lifetime {
                i += 1;
                continue;
            }
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(len);
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            let end = if closed { i } else { len };
            if target_byte >= start && target_byte < end {
                return true;
            }
            continue;
        }
        i += 1;
    }
    false
}

impl DocumentOverlay {
    /// Line correspondence between the compiled baseline and the live text; `None` while the
    /// buffer has no known baseline. Callers that map many lines build it once.
    ///
    /// A buffer with no known baseline that matches the file on disk (a std or dependency source opened after a
    /// jump into it: the workspace index records no hash for it) maps line for line, as the file would if it were
    /// not open. A workspace file whose recorded hash matches neither the buffer nor the disk is stale: no map.
    pub fn line_map(&self) -> Option<LineMap> {
        let baseline = self.compiled_text.as_deref().or_else(|| (self.unhashed_source && self.is_synced_with_disk()).then_some(self.text.as_str()))?;
        Some(LineMap::new(baseline, &self.text))
    }

    pub fn map_line_to_compiled(&self, live_line: u32) -> Option<u32> {
        self.line_map()?.to_baseline(live_line)
    }

    pub fn map_compiled_line_to_live(&self, compiled_line: u32) -> Option<u32> {
        self.line_map()?.to_live(compiled_line)
    }

    /// The text before the byte `at`, without the spaces and comments at its end, also without the line comment that `at` is in.
    pub fn code_before(&self, at: usize) -> &str {
        code_before(&self.text, &self.opaque, at)
    }

    /// Whether the name at byte `at` follows a `.`, on its line or one above (`x.\n    run()`): a method or field. A raw name
    /// (`x.r#match()`) counts with its `r#`.
    fn is_member_at(&self, at: usize) -> bool {
        let before = &self.text[..at.min(self.text.len())];
        let name_start = before.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '#').len();
        let code = self.code_before(name_start);
        code.ends_with('.') && !code.ends_with("..")
    }

    pub fn map_live_to_compiled(&self, line: u32, col: u32) -> Option<(u32, u32)> {
        let cl = self.map_line_to_compiled(line)?;
        Some((cl, col))
    }

    pub fn map_compiled_to_live(&self, compiled_line: u32, compiled_col: u32) -> Option<(u32, u32)> {
        let ll = self.map_compiled_line_to_live(compiled_line)?;
        Some((ll, compiled_col))
    }

    pub fn has_modified_imports(&self) -> bool {
        self.changed_imports().is_some()
    }

    /// The imports that were edited since the index was made.
    fn changed_imports(&self) -> Option<ChangedImports> {
        if self.compiled_text.as_deref() == Some(&self.text) || !self.is_dirty() {
            return None;
        }
        ChangedImports::between(self.compiled_text.as_deref(), &self.text)
    }

    /// Whether the name at `line:col` (1-based) may resolve otherwise than the index recorded because of an import
    /// edited since: its own `use` changed, a glob changed, or there is no baseline to compare with. An import of other
    /// names (a `use` added in `mod tests`) changes nothing for it.
    ///
    /// A name in a path depends on the path's first segment too (`models::Item` after `use v2::models`). A name after
    /// `.` is a method or field: an import of a name from another path than before may change its receiver's type or
    /// the trait providing it, and so may an anonymous trait import (`use a::Trait as _;`) that changed. A name only
    /// added or only removed changes none of the lines the index compiled: those that use an added name are new, and
    /// those that used a removed one mean what they meant (a `use` removed and another added kept the whole file from
    /// its index answers while its crate could not build).
    pub fn imports_changed_at(&self, line: u32, col: u32) -> bool {
        self.changed_imports().is_some_and(|changed| {
            let line_text = self.text.lines().nth(line.saturating_sub(1) as usize).unwrap_or("");
            self.get_ident_at(line, col).is_none() || changed.reach_at(line_text, col, self.is_member_at(self.line_char_col_to_byte(line, col)))
        })
    }

    /// Whether an import edited since the index was built may change what `name` resolves to in this file.
    pub fn imports_changed_for(&self, name: &str) -> bool {
        self.changed_imports().is_some_and(|changed| changed.reach(name))
    }
}

pub use super::imports::extract_normalized_imports;
use super::imports::ChangedImports;

pub fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (i, b) in text.as_bytes().iter().enumerate() {
        if *b == b'\n' {
            starts.push(i + 1);
        }
    }
    starts
}

/// Maps a 1-based line number from baseline text to live text based on prefix and suffix diffs.
/// Single-line form of [`LineMap`]; callers that map many lines of one text pair build the map
/// once instead.
pub fn map_text_line_to_live(baseline_text: &str, live_text: &str, baseline_line: u32) -> Option<u32> {
    LineMap::new(baseline_text, live_text).to_live(baseline_line)
}
