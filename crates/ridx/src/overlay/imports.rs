/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Import scanner and normalization for dirty buffer dependency tracking.

use super::parser::end_of_attribute;
use crate::lsp::editing::action_parse::mask_comments_and_strings;
use ridx_format::raw_names::is_keyword_at;
use std::collections::HashSet;

/// What the path of `mod name;` starts with.
const MODULE: &str = "self::";

/// The names that two texts of a file bring into scope otherwise.
pub struct ChangedImports {
    /// (`_` for an anonymous trait import.) `None` when any name may have changed: no text before, or a glob import changed.
    names: Option<HashSet<String>>,
    /// Whether one of them may change a method or field: a name imported from another path than before, an anonymous trait import, or a module that is gone.
    reach_members: bool,
    /// Whether a line leads to a module that no line of the text before led to.
    pub has_new_module: bool,
}

impl ChangedImports {
    /// `None` when nothing changed. `before`: `None` when that is not known.
    pub fn between(before: Option<&str>, now: &str) -> Option<Self> {
        let Some(before) = before else {
            return (!extract_normalized_imports(now).is_empty()).then_some(Self { names: None, reach_members: true, has_new_module: true });
        };
        if extract_normalized_imports(before) == extract_normalized_imports(now) {
            return None;
        }
        let ((names_before, globs_before), (names_now, globs_now)) = (imported_names(before), imported_names(now));
        let names = |of: &HashSet<(String, String)>, not_in: &HashSet<(String, String)>| -> HashSet<String> {
            of.difference(not_in).map(|(name, _)| name.trim_start_matches("r#").to_string()).collect()
        };
        let (gone, added) = (names(&names_before, &names_now), names(&names_now, &names_before));
        let changed = (globs_before == globs_now).then(|| &gone | &added);
        if changed.as_ref().is_some_and(HashSet::is_empty) {
            return None;
        }
        let is_module = |(_, path): &(String, String)| path.starts_with(MODULE);
        let has_new_module = names_now.difference(&names_before).any(is_module);
        // Without `mod a;` the types of `a` are others, as those of `mod a { … }`.
        let has_lost_module = names_before.difference(&names_now).any(is_module);
        let reach_members = has_lost_module || gone.contains("_") || added.contains("_") || !gone.is_disjoint(&added);
        Some(Self { names: changed, reach_members, has_new_module })
    }

    /// These names. `None` when any may have changed.
    pub fn names(&self) -> Option<&HashSet<String>> {
        self.names.as_ref()
    }

    /// Whether they may change what `name` resolves to.
    pub fn reach(&self, name: &str) -> bool {
        self.names.as_ref().is_none_or(|names| names.contains(name.trim_start_matches("r#")))
    }

    /// The same for the name at the column `col`, from 1, of `line`: a name in a path depends on the first name of the path too. `is_member`: it is that of a method
    /// or a field.
    pub fn reach_at(&self, line: &str, col: u32, is_member: bool) -> bool {
        let segments = path_segments_at(line, col);
        segments.iter().any(|name| self.reach(name)) || self.names.is_none() || segments.len() <= 1 && is_member && self.reach_members
    }

    /// Whether they may change a method or a field.
    pub fn reach_members(&self) -> bool {
        self.names.is_none() || self.reach_members
    }
}

/// The segments of the path whose name is at 1-based char `col` of `line`, up to that name (`a::b::C` on `C` gives
/// `a`, `b`, `C`).
fn path_segments_at(line: &str, col: u32) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '#';
    let mut end = (col.saturating_sub(1) as usize).min(chars.len());
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    let mut start = end;
    while start > 0 && (is_word(chars[start - 1]) || chars[start - 1] == ':') {
        start -= 1;
    }
    chars[start..end].iter().collect::<String>().split("::").filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// What `text` brings into scope by name: every `(name, path)` of its `use` items at any depth (a function's own
/// `use` too), `extern crate` and `mod name;` declarations, and the paths of its globs (`super` for `use super::*;`),
/// whose names cannot be listed. An anonymous import (`use a::Trait as _;`) is named `_`: it changes what methods
/// resolve to. Each path carries the block it is declared in, keyed by the text of the line opening that block
/// (`mod tests {`, `fn f() {`): the same import in two blocks counts twice, and an edit elsewhere moves no key.
/// Comments and strings name nothing.
pub fn imported_names(text: &str) -> (HashSet<(String, String)>, HashSet<String>) {
    use crate::lsp::intelligence::use_tree;
    let masked = mask_comments_and_strings(text);
    let b = masked.as_bytes();
    let (mut names, mut globs) = (HashSet::new(), HashSet::new());
    let mut blocks: Vec<String> = Vec::new();
    // A name written `r#use` imports nothing.
    let word_at = |p: usize, w: &str| is_keyword_at(&masked, p, w) && b.get(p + w.len()).is_some_and(u8::is_ascii_whitespace);
    let mut p = 0;
    while p < b.len() {
        match b[p] {
            b'{' => {
                let line_start = masked[..p].rfind('\n').map_or(0, |i| i + 1);
                blocks.push(masked[line_start..p].trim().to_string());
            }
            b'}' => {
                blocks.pop();
            }
            _ => {}
        }
        let statement_end = || masked[p..].find(';').map(|i| p + i);
        if word_at(p, "use") {
            let block = blocks.join("/");
            if let Some(end) = statement_end() {
                for leaf in use_tree::use_leaves(&masked[p + 3..end]) {
                    let path = format!("{}@{block}", leaf.path);
                    if leaf.glob {
                        globs.insert(path);
                    } else {
                        names.insert((leaf.name.unwrap_or_else(|| "_".to_string()), path));
                    }
                }
                p = end;
                continue;
            }
        } else if word_at(p, "extern") && masked[p + 6..].trim_start().starts_with("crate") {
            let block = blocks.join("/");
            if let Some(end) = statement_end() {
                let decl: Vec<&str> = masked[p..end].split_whitespace().collect();
                let name = if decl.len() >= 5 && decl[3] == "as" { decl[4] } else { decl.get(2).copied().unwrap_or_default() };
                names.insert((name.to_string(), format!("extern crate {}@{block}", decl.get(2).copied().unwrap_or_default())));
                p = end;
                continue;
            }
        } else if word_at(p, "mod") {
            let rest = &masked[p + 3..];
            // `#` too: `mod r#type;` declares a module named `r#type`.
            let name_len = rest.trim_start().find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '#')).unwrap_or(0);
            let name = rest.trim_start()[..name_len].to_string();
            if rest.trim_start()[name_len..].trim_start().starts_with(';') {
                // With another `#[path = "…"]` it leads to another file.
                let item = masked[..p].rfind([';', '{', '}']).map_or(0, |end| end + 1);
                let file = if masked[item..p].contains("path") { text[item..p].trim().to_string() } else { String::new() };
                names.insert((name.clone(), format!("{MODULE}{name}{file}@{}", blocks.join("/"))));
            }
        }
        p += masked[p..].chars().next().map_or(1, char::len_utf8);
    }
    (names, globs)
}

/// Extracts and normalizes import statements from Rust source text,
/// safely respecting UTF-8 character boundaries and comment structures.
pub fn extract_normalized_imports(text: &str) -> Vec<String> {
    let mut imports = Vec::new();
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        let b = bytes[i];

        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1;
            while i + 1 < n && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                i = n;
            }
            continue;
        }

        if b == b'"' {
            i += 1;
            let mut closed = false;
            while i < n {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                i = n;
            }
            continue;
        }

        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        while i < n && !text.is_char_boundary(i) {
            i += 1;
        }
        if i >= n {
            break;
        }

        let rem = &text[i..];
        // `#[path = "…"]` tells which file `mod name;` leads to, as `#[cfg_attr(unix, path = "…")]` does.
        if rem.starts_with("#[") {
            let end = end_of_attribute(text, i).unwrap_or(n);
            if rem[..end - i].contains("path") {
                imports.push(text[i..end].to_string());
            }
            i = end;
            continue;
        }

        let is_import_start = (rem.starts_with("use ")
            || rem.starts_with("pub use ")
            || (rem.starts_with("pub(") && rem.contains(") use "))
            || rem.starts_with("mod ")
            || rem.starts_with("pub mod ")
            || rem.starts_with("extern crate "))
            && is_keyword_at(text, i, rem.split([' ', '(']).next().unwrap_or_default());

        if is_import_start {
            let start = i;
            let mut end = i;
            let mut depth: usize = 0;
            while end < n {
                let eb = bytes[end];
                if eb == b'{' {
                    depth += 1;
                    end += 1;
                } else if eb == b'}' {
                    depth = depth.saturating_sub(1);
                    end += 1;
                } else if eb == b';' && depth == 0 {
                    end += 1;
                    break;
                } else if let Some(ch) = text[end..].chars().next() {
                    end += ch.len_utf8();
                } else {
                    end = n;
                    break;
                }
            }
            while end < n && !text.is_char_boundary(end) {
                end += 1;
            }
            let raw_stmt = &text[start..end];
            let normalized = raw_stmt.split_whitespace().collect::<Vec<_>>().join(" ");
            imports.push(normalized);
            i = end;
            continue;
        }

        if let Some(ch) = text[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    imports
}

#[cfg(test)]
mod tests {
    use super::ChangedImports;

    #[test]
    fn a_line_that_leads_to_another_file_is_another_import() {
        let changed = |before: &str, now: &str| ChangedImports::between(Some(before), now);
        for (before, now) in [("mod a;\n", "// Moved.\nmod a;\n"), ("mod t {\n    fn a() {}\n}\n", "mod t {\n    fn b() {}\n}\n"), ("use a::B;\n", "use  a::B ;\n")] {
            assert!(changed(before, now).is_none(), "{now}");
        }
        for (before, now) in [("a b.rs", "ab.rs"), ("a]b.rs", "a]c.rs")] {
            assert!(changed(&format!("#[path = \"{before}\"]\nmod a;\n"), &format!("#[path = \"{now}\"]\nmod a;\n")).is_some_and(|of| of.reach("a")), "{now}");
        }
        assert!(changed("#[cfg_attr(unix, path = \"b.rs\")]\nmod a;\n", "#[cfg_attr(unix, path = \"c.rs\")]\nmod a;\n").is_some_and(|of| of.reach("a")));
        assert!(changed("#[allow(dead_code /* \" [ */)]\nuse a::b;\n", "#[allow(dead_code /* \" [ */)]\nuse c::b;\n").is_some_and(|of| of.reach("b")));
        assert!(changed("#[doc = \"]\"]\nuse a::b;\n", "#[doc = \"\\\"]\"]\nuse a::c;\n").is_some_and(|of| of.reach("b") && of.reach("c")));
        let of = changed("mod a;\nmod b;\n", "#[path = \"c.rs\"]\nmod a;\nmod b;\n").unwrap();
        assert_eq!((of.reach("a"), of.reach("b"), of.has_new_module, of.reach_members()), (true, false, true, true));
        // A name behind the module, one behind another, and a method.
        assert_eq!([of.reach_at("    a::run();", 8, false), of.reach_at("    b::run();", 8, false), of.reach_at("x.run()", 3, true)], [true, false, true]);
        assert!(changed("mod a;\n", "mod a {}\n").unwrap().reach_members() && !changed("mod a;\n", "mod a;\nmod b;\n").unwrap().reach_members());
        for (before, now, expected) in [
            ("mod a;\n", "mod a {\n    pub fn run() {}\n}\n", (true, false)),
            ("", "mod a;\n", (true, true)),
            ("mod a;\n", "", (true, false)),
            ("use b::a;\n", "use c::a;\n", (true, false)),
            ("use b::*;\n", "use c::*;\n", (true, false)),
        ] {
            let of = changed(before, now).unwrap();
            assert_eq!((of.reach("a"), of.has_new_module), expected, "{before} {now}");
        }
        assert!(ChangedImports::between(None, "fn a() {}\n").is_none() && ChangedImports::between(None, "mod a;\n").unwrap().reach("b"));
    }
}
