/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files of a crate that has no index, as its texts name them. Most lie below the root, but `#[path = "../shared.rs"] mod shared;`
//! does not, and beside a build script is the whole package.

use super::safe_delete_scan::string_value;
use ridx_format::canonicalize_best_effort;
use ridx_syntax::sema_fn::norm_ident;
use ridx_syntax::TokenKind as T;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A path in a text, and where its string is.
pub(in crate::lsp) type Written = (String, Range<usize>);

/// A module that a text names, and what it says there of the place of its files.
#[derive(Debug, Default, Clone, PartialEq)]
pub(in crate::lsp) struct Module {
    pub name: String,
    /// The byte that the name starts at.
    pub at: usize,
    /// The paths that attributes give. Each platform can have a path of its own.
    pub paths: Vec<Written>,
    /// Whether one of them is there under no condition, so that the name says nothing.
    pub is_elsewhere: bool,
}

/// What a text names of other files.
#[derive(Debug, Default, PartialEq)]
pub(in crate::lsp) struct Named {
    /// The modules with a file of their own, each behind those that are written around its line.
    pub modules: Vec<Vec<Module>>,
    /// What it includes.
    pub includes: Vec<Written>,
    /// The files that it has as text: `include_str!("more.txt")`.
    pub texts: Vec<Written>,
}

/// Reads the tokens, so also what is in a call of a macro, as of `cfg_if!`.
pub(in crate::lsp) fn named_in(text: &str) -> Named {
    if !text.contains("include") && !has_word(text, "mod") {
        return Named::default();
    }
    let tokens: Vec<_> = ridx_syntax::lex(text).into_iter().filter(|token| !token.is_trivia()).collect();
    let at = |i: usize| tokens.get(i).map_or("", |token| token.text(text));
    let string_at = |i: usize| {
        let token = tokens.get(i).filter(|token| token.kind.is_literal())?;
        Some((string_value(token.text(text))?, token.start as usize..token.end as usize))
    };
    // The attributes behind the last item: their paths, and whether one is there under no condition.
    let (mut paths, mut is_elsewhere) = (Vec::<Written>::new(), false);
    let module_at = |i: usize, paths: &mut Vec<Written>, is_elsewhere: bool| {
        let name = tokens.get(i).filter(|token| matches!(token.kind, T::Ident | T::RawIdent))?;
        Some(Module { name: norm_ident(name.text(text)).to_string(), at: name.start as usize, paths: std::mem::take(paths), is_elsewhere })
    };
    let (mut named, mut around) = (Named::default(), Vec::<Option<Module>>::new());
    for i in 0..tokens.len() {
        match (at(i), at(i + 1), at(i + 2)) {
            ("path", "=", _) => {
                let is_alone = i > 0 && at(i - 1) == "[";
                // `mod outer { #![path = "other"] … }`
                match around.last_mut().filter(|_| is_alone && i > 1 && at(i - 2) == "!") {
                    Some(outer) => outer.iter_mut().for_each(|outer| (outer.paths, outer.is_elsewhere) = (string_at(i + 2).into_iter().collect(), true)),
                    None => {
                        paths.extend(string_at(i + 2));
                        is_elsewhere |= is_alone;
                    }
                }
            }
            ("include", "!", _) => named.includes.extend(string_at(i + 3)),
            ("include_str" | "include_bytes", "!", _) => named.texts.extend(string_at(i + 3)),
            ("mod", _, ";") => {
                let own = module_at(i + 1, &mut paths, is_elsewhere);
                named.modules.extend(own.map(|own| around.iter().flatten().cloned().chain([own]).collect()));
            }
            ("{", ..) => {
                let name = i.checked_sub(1).filter(|&name| name > 0 && at(name - 1) == "mod");
                around.push(name.and_then(|name| module_at(name, &mut paths, is_elsewhere)));
                (paths, is_elsewhere) = (Vec::new(), false);
            }
            ("}", ..) => {
                around.pop();
                (paths, is_elsewhere) = (Vec::new(), false);
            }
            (";", ..) => (paths, is_elsewhere) = (Vec::new(), false),
            _ => {}
        }
    }
    named
}

/// The folders that the modules inside of `around` are in. A path starts in the folder `beside`, in which the file is, and a name in `own`, that of its modules.
fn folders_inside(beside: &Path, own: PathBuf, around: &[Module]) -> Vec<PathBuf> {
    let inside = |module: &Module, beside: &Path, own: &Path| {
        let by_name = (!module.is_elsewhere).then(|| own.join(&module.name));
        module.paths.iter().map(|(path, _)| beside.join(path)).chain(by_name).collect::<Vec<_>>()
    };
    let Some((first, rest)) = around.split_first() else { return vec![own] };
    rest.iter().fold(inside(first, beside, &own), |folders, module| folders.iter().flat_map(|folder| inside(module, folder, folder)).collect())
}

/// Whether `text` has `word` with no letter beside it, in a comment or a string too.
pub(in crate::lsp) fn has_word(text: &str, word: &str) -> bool {
    let is_apart = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(word).any(|(at, _)| is_apart(text[..at].chars().next_back()) && is_apart(text[at + word.len()..].chars().next()))
}

/// The files of the crate with the root `root`, without links: each that `text_of` has a text of, and that one of them names.
pub(in crate::lsp) fn declared_files(root: &Path, text_of: impl Fn(&Path) -> Option<String>) -> BTreeSet<PathBuf> {
    declared_by(root, text_of).into_keys().collect()
}

/// Where a file is declared: the file that has the line, without links, and the byte where the name is there.
pub(in crate::lsp) type Line = Option<(PathBuf, usize)>;

/// The same, each with the line that declares it. The root has none, and neither has a file that is included.
pub(in crate::lsp) fn declared_by(root: &Path, text_of: impl Fn(&Path) -> Option<String>) -> BTreeMap<PathBuf, Line> {
    declared_in(root, true, text_of)
}

/// The same for `file`, which is the root of a crate or a module.
pub(in crate::lsp) fn declared_in(file: &Path, is_root: bool, text_of: impl Fn(&Path) -> Option<String>) -> BTreeMap<PathBuf, Line> {
    declared_with((file, is_root), |file| Some((canonicalize_best_effort(file), Arc::new(named_in(&text_of(file)?)))), |_, _| {})
}

/// The same by what `named_of` tells of the text of a file, with the path of it without links. `again`: gets each further line that leads to a file.
pub(in crate::lsp) fn declared_with(
    (file, is_root): (&Path, bool),
    named_of: impl Fn(&Path) -> Option<(PathBuf, Arc<Named>)>,
    mut again: impl FnMut(PathBuf, Line),
) -> BTreeMap<PathBuf, Line> {
    let mut files = BTreeMap::new();
    // Two lines can lead to a file, and one that has a `path` has the modules of the file in another folder.
    let mut read = BTreeSet::new();
    // Each with whether its modules are beside it, as those of `mod.rs` are, or in the folder of its name, and where it is when it is not there.
    let mut left = vec![(file.to_path_buf(), is_root || file.ends_with("mod.rs"), None, None)];
    while let Some((file, are_beside, line, other)) = left.pop() {
        let Some(((known, named), beside)) = named_of(&file).zip(file.parent()) else {
            left.extend(other.map(|other| (other, true, line, None)));
            continue;
        };
        if files.contains_key(&known) {
            again(known.clone(), line);
        } else {
            files.insert(known.clone(), line);
        }
        if !read.insert((known.clone(), are_beside)) {
            continue;
        }
        let own = if are_beside { beside.to_path_buf() } else { file.with_extension("") };
        left.extend(named.includes.iter().map(|(path, _)| (beside.join(path), true, None, None)));
        for (module, around) in named.modules.iter().filter_map(|modules| modules.split_last()) {
            let line = || Some((known.clone(), module.at));
            for folder in folders_inside(beside, own.clone(), around) {
                let from = if around.is_empty() { beside } else { &folder };
                left.extend(module.paths.iter().map(|(path, _)| (from.join(path), true, line(), None)));
                left.push((folder.join(format!("{}.rs", module.name)), false, line(), Some(folder.join(&module.name).join("mod.rs"))));
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_names_its_modules() {
        let of = |text: &str| {
            let named = named_in(text);
            let paths = |module: &Module| module.paths.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>();
            let around = |around: &[Module]| around.iter().map(|module| [paths(module), vec![module.name.clone()]].concat().join("|") + "/").collect::<String>();
            let own = |module: &Module| format!("{}{}{}", module.name, if module.is_elsewhere { "=" } else { "" }, paths(module).join("|"));
            let modules = named.modules.iter().filter_map(|modules| modules.split_last()).map(|(module, outer)| around(outer) + &own(module));
            let includes = named.includes.iter().map(|(path, _)| format!("+{path}")).chain(named.texts.iter().map(|(path, _)| format!("*{path}")));
            modules.chain(includes).collect::<Vec<_>>().join(" ")
        };
        for (text, expected) in [
            ("mod a;\npub(crate) mod r#type ;\n// mod b;\nmod c { fn f() {} }", "a type"),
            ("mod a { mod b { mod c; } mod d; } mod e;", "a/b/c a/d e"),
            ("#[path = \"x/y.rs\"]\npub mod a;\nmod b;", "a=x/y.rs b"),
            ("#[cfg_attr(unix, path = \"unix.rs\")]\n#[cfg_attr(windows, path = \"win.rs\")]\nmod a;", "aunix.rs|win.rs"),
            ("#[path = \"other\"] mod a { mod b; } mod c { mod d; }", "other|a/b c/d"),
            ("mod a { #![path = \"other\"] mod b; }", "other|a/b"),
            ("cfg_if! { if #[cfg(unix)] { mod a; } else { mod b; } }", "a b"),
            ("fn f() { let path = \"x\"; }\nmod a;\ninclude!(\"b.inc\");\ninclude!(concat!(\"c\"));", "a +b.inc"),
            ("#![doc = include_str!(\"../a.md\")]\nconst B: &[u8] = include_bytes!(r\"b.bin\");", "*../a.md *b.bin"),
        ] {
            assert_eq!(of(text), expected, "{text}");
        }
    }

    #[test]
    fn the_files_of_a_crate_are_those_its_texts_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonicalize_best_effort(dir.path());
        for (file, text) in [
            ("p/build.rs", "mod parts;\n#[path = \"../shared/all.rs\"]\nmod shared;\nfn main() {}\ninclude!(\"more.inc\");\n"),
            ("p/parts/mod.rs", "mod one;\nmod gone;\n#[cfg_attr(unix, path = \"on_unix\")]\n#[cfg_attr(windows, path = \"on_windows\")]\nmod inside { mod deep; }\n"),
            ("p/parts/on_unix/deep.rs", "#[path = \"../one.rs\"]\nmod one;\n"),
            ("p/parts/two.rs", "#[path = \"apart\"]\nmod named { mod below; }\n"),
            ("p/parts/on_windows/deep.rs", ""),
            ("p/parts/one.rs", "mod two;\n"),
            ("p/parts/one/two.rs", ""),
            ("p/parts/inside/deep.rs", "#[path = \"../../one.rs\"]\nmod again;\n"),
            ("p/more.inc", "fn more() {}\n"),
            ("p/other.rs", "mod parts;\n"),
            ("p/parts/apart/below.rs", ""),
            ("p/parts/two/apart/below.rs", ""),
            ("p/parts/other.rs", ""),
            ("shared/all.rs", "mod beside;\n"),
            ("shared/beside.rs", ""),
            ("shared/all/beside.rs", ""),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let files = declared_files(&root.join("p/build.rs"), |file| std::fs::read_to_string(file).ok());
        let below: Vec<String> = files.iter().map(|file| file.strip_prefix(&root).unwrap().display().to_string().replace('\\', "/")).collect();
        let deep = ["inside", "on_unix", "on_windows"].map(|folder| format!("p/parts/{folder}/deep.rs"));
        let mut expected =
            ["p/build.rs", "p/more.inc", "p/parts/mod.rs", "p/parts/one/two.rs", "p/parts/one.rs", "p/parts/two.rs", "p/parts/apart/below.rs", "shared/all.rs", "shared/beside.rs"]
                .map(str::to_string)
                .to_vec();
        expected.extend(deep);
        expected.sort_by_key(|file| PathBuf::from(file));
        assert_eq!(below, expected);
    }
}
