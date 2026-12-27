/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The strings of a manifest with their keys. What Cargo makes of them it tells itself; these say what it reads for that.

/// A value that others are in.
enum Around {
    Array,
    /// The key that `{ … }` stands behind, with those around it.
    Table(Vec<String>),
}

/// Each value in the TOML text `text` with its key: `workspace.members` for `[workspace]` and `members = ["a"]`. A number, a date or `true` is there as it
/// is written.
pub(in crate::lsp) fn strings(text: &str) -> Vec<(String, String)> {
    let (mut found, mut rest) = (Vec::new(), text);
    // The key that is read, with that of its table, how many parts of it are the table's, and whether its value comes now.
    let (mut key, mut of_table, mut is_value): (Vec<String>, usize, bool) = (Vec::new(), 0, false);
    let mut around: Vec<Around> = Vec::new();
    while let Some(first) = rest.chars().next() {
        let end = match first {
            '#' => rest.find('\n').unwrap_or(rest.len()),
            '"' | '\'' => {
                let (string, end) = string(rest, first);
                if is_value {
                    found.push((key.join("."), string));
                } else {
                    key.push(string);
                }
                end
            }
            '[' if is_value => {
                around.push(Around::Array);
                1
            }
            // `[workspace]`, or `[[bin]]`.
            '[' => {
                (key, of_table) = (Vec::new(), 0);
                1
            }
            ']' if is_value => {
                around.pop();
                1
            }
            ']' => {
                of_table = key.len();
                1
            }
            '{' => {
                around.push(Around::Table(key.clone()));
                is_value = false;
                1
            }
            '}' => {
                if let Some(Around::Table(outer)) = around.pop() {
                    (key, is_value) = (outer, true);
                }
                1
            }
            '=' => {
                is_value = true;
                1
            }
            ',' => {
                if let Some(Around::Table(outer)) = around.last() {
                    (key, is_value) = (outer.clone(), false);
                }
                1
            }
            '\n' if around.is_empty() => {
                key.truncate(of_table);
                is_value = false;
                1
            }
            _ if is_in_key(first) => {
                let end = rest.find(|c| !is_in_key(c)).unwrap_or(rest.len());
                let word = rest[..end].to_string();
                if is_value {
                    found.push((key.join("."), word));
                } else {
                    key.push(word);
                }
                end
            }
            _ => first.len_utf8(),
        };
        rest = &rest[end..];
    }
    found
}

fn is_in_key(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

/// The string that `text` starts with, basic (`"a"`) or literal (`'a'`), on one line or between three quotes, and where it ends.
fn string(text: &str, quote: char) -> (String, usize) {
    let long = quote.to_string().repeat(3);
    let delimiter = if text.starts_with(&long) { &*long } else { &long[..1] };
    let (mut string, mut at) = (String::new(), delimiter.len());
    if delimiter.len() == 3 {
        // A line end right behind the quotes is none of the string.
        at += ["\n", "\r\n"].iter().find(|end| text[at..].starts_with(**end)).map_or(0, |end| end.len());
    }
    while let Some(c) = text[at..].chars().next() {
        if text[at..].starts_with(delimiter) {
            // Before the three quotes that end it a string can have one or two of its own.
            let own = text[at + delimiter.len()..].chars().take(delimiter.len() - 1).take_while(|c| *c == quote).count();
            string.extend(std::iter::repeat_n(quote, own));
            return (string, at + own + delimiter.len());
        }
        if c == '\n' && delimiter.len() == 1 {
            break;
        }
        at += c.len_utf8();
        if c == '\\' && quote == '"' {
            at += escape(&text[at..], &mut string);
        } else {
            string.push(c);
        }
    }
    (string, at)
}

/// Adds what a `\` before `text` stands for to `string`. Returns how much of the text belongs to it.
fn escape(text: &str, string: &mut String) -> usize {
    let Some(kind) = text.chars().next() else { return 0 };
    let digits = match kind {
        'x' => 2,
        'u' => 4,
        'U' => 8,
        // Between three quotes the string goes on where the next text is.
        _ if kind.is_whitespace() => return text.len() - text.trim_start().len(),
        _ => {
            string.push(match kind {
                'b' => '\u{8}',
                't' => '\t',
                'n' => '\n',
                'f' => '\u{c}',
                'r' => '\r',
                'e' => '\u{1b}',
                other => other,
            });
            return kind.len_utf8();
        }
    };
    let code = text.get(1..=digits).and_then(|code| char::from_u32(u32::from_str_radix(code, 16).ok()?));
    string.push(code.unwrap_or(kind));
    code.map_or(1, |_| 1 + digits)
}

#[cfg(test)]
mod tests {
    use super::strings;

    #[test]
    fn strings_with_their_keys() {
        let of = |text: &str| strings(text).into_iter().map(|(key, string)| format!("{key}={string}")).collect::<Vec<_>>();
        // An apostrophe in a comment starts no string.
        let text = "[workspace]\nresolver = \"2\" # '2'\nmembers = [\n  # All of the project's crates, it's a \"glob\"\n  \"crates/*\",\n  'tools/a#b', # and this one's\n]\n[package]\nname = \"it's\"\n";
        assert_eq!(of(text), ["workspace.resolver=2", "workspace.members=crates/*", "workspace.members=tools/a#b", "package.name=it's"]);
        let text =
            "a.b = 'x\\'\n[c]\nd = { e = \"1\", f = { g = [\"2\", { h = \"3\" }, \"4\"], i = \"5\" } }\nj = 1\nk = \"6\"\n[[bin]]\nname = \"7\"\n[\"q\".'r s']\n\"t\" = \"8\"\n";
        assert_eq!(of(text), ["a.b=x\\", "c.d.e=1", "c.d.f.g=2", "c.d.f.g.h=3", "c.d.f.g=4", "c.d.f.i=5", "c.j=1", "c.k=6", "bin.name=7", "q.r s.t=8"]);
        let text = "d = \"\"\"\nedition = \"2015\" # '\n\"\"\"\ne = ''\nf = '''a'b'''\ng = \"\\\"\\\\\"\nh = \"open\ni = \"next\"\n";
        assert_eq!(of(text), ["d=edition = \"2015\" # '\n", "e=", "f=a'b", "g=\"\\", "h=open", "i=next"]);
        // The escapes of a basic string, and none in a literal one.
        let text = "a = \"\\u0073td\\t\\U0001F600\\\\ \\q \\u00\"\nb = '\\u0073'\nc = \"\"\"\none \\\n    two\\n\"\"\"\nd = '''\r\nx'''\n[dependencies]\ne = { version = \"1\", optional = true }\n";
        assert_eq!(of(text), ["a=std\t\u{1F600}\\ q u00", "b=\\u0073", "c=one two\n", "d=x", "dependencies.e.version=1", "dependencies.e.optional=true"]);
        // The last of the quotes end it, and the others are its own.
        let text = "a = [\"\"\"b\"\"\"\"]\nc = { d = ''''e''''', f = \"\"\"\"\"\"}\ng = \"\"\nh = 1\n";
        assert_eq!(of(text), ["a=b\"", "c.d='e''", "c.f=", "g=", "h=1"]);
        // What is broken ends somewhere.
        for text in ["]", "}", "a = ]", "a = }", "[", "a = [", "a = {", "=", ",", "a = \"", "a = \"\\", "'''", "é = \"ü\"", "a = \"\\u12", "a = \"\\uéé\"", "\"\"\"\\"] {
            strings(text);
        }
    }
}
