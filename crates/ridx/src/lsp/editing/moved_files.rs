/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a rename that moves files does to the lines which lead to them: `mod common;` of each test program, `#[path = "../tests/common/mod.rs"]` of a
//! benchmark, `include!("more.rs")`. Each has to lead to the same file afterwards.

use super::declared_files::{Module, Named, Written};
use ridx_format::{canonicalize_best_effort, canonicalize_cached};
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::{is_separator, Component, Path, PathBuf};
use std::sync::Arc;

/// How many links can follow each other.
const LINKS: u8 = 8;

/// The files and folders that get another name, each by the folder that it is in, without links, and its name there. It can be a link itself.
#[derive(Debug, Default)]
pub(in crate::lsp) struct Moved(BTreeMap<PathBuf, String>);

/// `path` by the folder that it is in, without links.
fn entry(path: &Path) -> PathBuf {
    path.parent().zip(path.file_name()).map_or_else(|| path.to_path_buf(), |(folder, name)| canonicalize_cached(folder).join(name))
}

impl Moved {
    pub fn add(&mut self, from: &Path, to: &Path) {
        self.0.extend(to.file_name().map(|name| (entry(from), name.to_string_lossy().into_owned())));
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn new_name(&self, path: &Path) -> Option<&str> {
        self.0.get(&entry(path)).map(String::as_str)
    }

    /// `path`, which starts in `folder`, as it has to be written afterwards. None when it goes through nothing that is moved.
    fn followed(&self, folder: &Path, path: &str) -> Option<String> {
        let (mut at, mut followed, mut is_moved) = (folder.to_path_buf(), String::new(), false);
        for (number, part) in path.split_inclusive(is_separator).enumerate() {
            let name = part.trim_end_matches(is_separator);
            let new = match name {
                "" | "." => None,
                ".." => {
                    at = canonicalize_best_effort(&at);
                    at.pop();
                    None
                }
                _ => self.new_name(&at.join(name)),
            };
            is_moved |= new.is_some();
            followed.push_str(new.unwrap_or(name));
            followed.push_str(&part[name.len()..]);
            match name {
                // `/shared/common.rs`, `C:/shared/common.rs`
                "" if number == 0 => at = PathBuf::from(part),
                _ if name.ends_with(':') => at = PathBuf::from(part),
                "" | "." | ".." => {}
                _ => at.push(name),
            }
        }
        is_moved.then_some(followed)
    }

    /// The file or folder that `path`, which starts in `folder`, leads to afterwards: where it is now, without links. `folder` has none, too.
    fn leads_to(&self, folder: &Path, path: &Path, links: u8) -> Option<PathBuf> {
        let mut at = folder.to_path_buf();
        for part in path.components() {
            match part {
                Component::Prefix(_) => at = PathBuf::from(part.as_os_str()),
                Component::RootDir => at = canonicalize_best_effort(&at.join(part)),
                Component::CurDir => {}
                Component::ParentDir if !at.is_dir() => return None,
                Component::ParentDir => _ = at.pop(),
                Component::Normal(name) => {
                    let had_another = self.0.iter().find(|(from, to)| from.parent() == Some(&at) && name == to.as_str());
                    let there = had_another.map_or_else(|| at.join(name), |(from, _)| from.clone());
                    if had_another.is_none() && self.0.contains_key(&there) {
                        return None;
                    }
                    at = match std::fs::read_link(&there) {
                        Ok(target) => self.leads_to(&at, &target, links.checked_sub(1)?)?,
                        Err(_) => there,
                    };
                }
            }
        }
        at.exists().then_some(at)
    }

    /// Whether `path` leads to the same file afterwards.
    pub fn keeps(&self, path: &Path) -> bool {
        let root = Path::new("");
        self.leads_to(root, path, LINKS) == Self::default().leads_to(root, path, LINKS)
    }
}

/// A part of the way from the folder of a file to one that a line of it leads to.
#[derive(Clone, Copy)]
enum Step<'n> {
    /// The name of the file itself, without `.rs`: its modules are in a folder of this name.
    Own,
    Name(&'n Module),
    Path(&'n Written),
}

/// A line that leads to a file.
pub(in crate::lsp) struct Line<'n> {
    /// The file that has it, by the folder that it is in, without links.
    pub by: &'n Path,
    /// Where the name of the module is there, or the string.
    pub at: usize,
    /// Where it leads to.
    pub to: PathBuf,
    steps: Vec<Step<'n>>,
    /// What comes behind the last name.
    end: &'static str,
}

/// What a rename does to a line.
#[derive(Debug, PartialEq)]
pub(in crate::lsp) enum Followed {
    /// It leads to the same file, with these new paths in its strings.
    Yes(Vec<(Range<usize>, String)>),
    /// The module whose name is at this byte has to get the new name as well.
    Stale(usize),
    /// The module gets the new name, and its files do not: they are at this path, with `.rs` or as a folder. Whether it is one with braces, which has a folder
    /// alone.
    Behind(PathBuf, String, bool),
    /// It leads elsewhere.
    No,
}

impl Line<'_> {
    /// `moved`: the files that get another name. `renamed`: the new name of the module whose name is at a byte of the file.
    pub fn follow(&self, moved: &Moved, renamed: impl Fn(usize) -> Option<String>) -> Followed {
        let Some((folder, own)) = self.by.parent().zip(self.by.file_stem()) else { return Followed::No };
        // The way now, and the one afterwards.
        let (mut now, mut then) = (PathBuf::new(), PathBuf::new());
        let (mut paths, mut stale, mut behind) = (Vec::new(), None, None);
        for (number, step) in self.steps.iter().enumerate() {
            match step {
                Step::Own => {
                    now.push(own);
                    then.push(moved.new_name(self.by).map_or(own, |name| Path::new(name).file_stem().unwrap_or(own)));
                }
                Step::Name(module) => {
                    now.push(&module.name);
                    let is_inline = number + 1 < self.steps.len();
                    let is_file = !is_inline && self.end == ".rs";
                    let files = folder.join(&now);
                    let is_moved = moved.new_name(&if is_file { files.with_extension("rs") } else { files.clone() }).is_some();
                    let new = renamed(module.at);
                    match &new {
                        Some(new) if !is_moved => _ = behind.get_or_insert_with(|| (files, new.clone(), is_inline)),
                        None if is_moved => _ = stale.get_or_insert(module.at),
                        _ => {}
                    }
                    then.push(new.as_ref().unwrap_or(&module.name));
                }
                Step::Path((path, place)) => {
                    let new = moved.followed(&folder.join(&now), path);
                    now.push(path);
                    then.push(new.as_ref().unwrap_or(path));
                    paths.extend(new.map(|new| (place.clone(), new)));
                }
            }
        }
        let is_kept = moved.leads_to(folder, &with_end(then, self.end), LINKS) == Moved::default().leads_to(folder, &with_end(now, self.end), LINKS);
        match (stale, behind) {
            _ if is_kept => Followed::Yes(paths),
            (Some(at), _) => Followed::Stale(at),
            (None, Some((files, name, is_inline))) => Followed::Behind(files, name, is_inline),
            _ => Followed::No,
        }
    }
}

/// `way`, and behind the name of a module where its file is: `.rs`, or `/mod.rs`.
fn with_end(way: PathBuf, end: &str) -> PathBuf {
    match end.strip_prefix('/') {
        // In a path like `\\?\C:\tests` a `/` parts nothing.
        Some(file) => way.join(file),
        None => {
            let mut way = way.into_os_string();
            way.push(end);
            way.into()
        }
    }
}

/// `way` with one more step. The first one, when it is a path, starts beside the file, and a name in the folder of its modules.
fn with_step<'n>(way: &[Step<'n>], step: Step<'n>, are_beside: bool) -> Vec<Step<'n>> {
    let own = (way.is_empty() && !are_beside && !matches!(step, Step::Path(_))).then_some(Step::Own);
    way.iter().copied().chain(own).chain([step]).collect()
}

/// Calls `each` with the lines that lead to a file, of all crates with these roots. `named_of` tells what a file names.
pub(in crate::lsp) fn each_line(roots: impl IntoIterator<Item = PathBuf>, named_of: impl Fn(&Path) -> Option<Arc<Named>>, mut each: impl FnMut(&Line<'_>)) {
    // Each with whether its modules are beside it, as those of `mod.rs` are, or in the folder of its name.
    let mut left: Vec<(PathBuf, bool)> = roots.into_iter().map(|root| (entry(&root), true)).collect();
    let mut read = HashSet::new();
    while let Some((file, are_beside)) = left.pop() {
        let Some(named) = named_of(&file).filter(|_| read.insert((file.clone(), are_beside))) else { continue };
        let folder = file.parent().unwrap_or(&file);
        let mut found: Vec<(PathBuf, bool)> = Vec::new();
        // `inside`: whether the modules of what it leads to are beside that. None for what is no code.
        let mut lead = |steps: &[Step<'_>], at: usize, end: &'static str, inside: Option<bool>| {
            let mut way = folder.to_path_buf();
            for step in steps {
                match step {
                    Step::Own => way.push(file.file_stem().unwrap_or_default()),
                    Step::Name(module) => way.push(&module.name),
                    Step::Path((path, _)) => way.push(path),
                }
            }
            let way = with_end(way, end);
            let is_there = way.is_file();
            if is_there {
                each(&Line { by: &file, at, to: way.clone(), steps: steps.to_vec(), end });
                found.extend(inside.map(|are_beside| (entry(&way), are_beside)));
            }
            is_there
        };
        named.includes.iter().for_each(|path| _ = lead(&[Step::Path(path)], path.1.start, "", Some(true)));
        named.texts.iter().for_each(|path| _ = lead(&[Step::Path(path)], path.1.start, "", None));
        for (module, around) in named.modules.iter().filter_map(|modules| modules.split_last()) {
            let mut ways: Vec<Vec<Step<'_>>> = vec![Vec::new()];
            for outer in around {
                let steps = || outer.paths.iter().map(Step::Path).chain((!outer.is_elsewhere).then_some(Step::Name(outer)));
                ways = ways.iter().flat_map(|way| steps().map(|step| with_step(way, step, are_beside))).collect();
            }
            for way in ways {
                for path in &module.paths {
                    lead(&with_step(&way, Step::Path(path), are_beside), module.at, "", Some(true));
                }
                let by_name = with_step(&way, Step::Name(module), are_beside);
                if !module.is_elsewhere && !lead(&by_name, module.at, ".rs", Some(false)) {
                    lead(&by_name, module.at, "/mod.rs", Some(true));
                }
            }
        }
        left.append(&mut found);
    }
}

#[cfg(test)]
mod tests {
    use super::super::declared_files::named_in;
    use super::*;

    /// What becomes of each line of `files`, by the text behind it: with these moves and new names of modules, each by the text that has it.
    fn followed(files: &[(&str, &str)], moves: &[(&str, &str)], renamed: &[(&str, &str)]) -> Vec<(String, Followed)> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for (file, text) in files {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), text).unwrap();
        }
        let mut moved = Moved::default();
        moves.iter().for_each(|(from, to)| moved.add(&root.join(from), &root.join(to)));
        let mut all = Vec::new();
        each_line(
            [root.join(files[0].0)],
            |file| Some(Arc::new(named_in(&std::fs::read_to_string(file).ok()?))),
            |line| {
                let text = std::fs::read_to_string(line.by).unwrap();
                let new = |at: usize| renamed.iter().find(|(name, _)| text[at..].starts_with(name)).map(|(_, new)| new.to_string());
                let end = text[line.at..].find([';', ')', ']', ' ']).map_or(text.len(), |end| line.at + end);
                let followed = match line.follow(&moved, new) {
                    Followed::Behind(path, name, is_inline) => Followed::Behind(path.strip_prefix(&root).unwrap().to_path_buf(), name, is_inline),
                    followed => followed,
                };
                all.push((text[line.at..end].to_string(), followed));
            },
        );
        all.sort_by(|one, other| one.0.cmp(&other.0));
        all
    }

    #[test]
    fn a_line_leads_to_the_same_file_or_tells_what_is_left() {
        let root = "mod a;\n#[path = \"b/c.rs\"]\nmod d;\nmod f { mod g; }\ninclude!(\"b/e.rs\");\n";
        let files = [("root.rs", root), ("a.rs", ""), ("b/c.rs", ""), ("b/e.rs", ""), ("f/g.rs", "")];
        let nothing = || Followed::Yes(Vec::new());
        let path = |of: &str, new: &str| {
            let at = root.find(of).unwrap();
            Followed::Yes(vec![(at..at + of.len(), new.to_string())])
        };
        let told = |moves: &[(&str, &str)], renamed: &[(&str, &str)]| followed(&files, moves, renamed).into_iter().map(|(_, followed)| followed).collect::<Vec<_>>();
        let names: Vec<String> = followed(&files, &[], &[]).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["\"b/e.rs\"", "a", "d", "g"]);
        // The folder of the paths in strings.
        assert_eq!(told(&[("b", "x")], &[]), [path("\"b/e.rs\"", "x/e.rs"), nothing(), path("\"b/c.rs\"", "x/c.rs"), nothing()]);
        // A file with its module, the file alone, and the name alone.
        assert_eq!(told(&[("a.rs", "z.rs")], &[("a", "z")]), [nothing(), nothing(), nothing(), nothing()]);
        assert_eq!(told(&[("a.rs", "z.rs")], &[])[1], Followed::Stale(root.find("a;").unwrap()));
        assert_eq!(told(&[], &[("a", "z")])[1], Followed::Behind(PathBuf::from("a"), "z".to_string(), false));
        // The folder of a module with braces.
        assert_eq!(told(&[("f", "z")], &[("f", "z")])[3], nothing());
        assert_eq!(told(&[("f", "z")], &[])[3], Followed::Stale(root.find("f {").unwrap()));
        assert_eq!(told(&[], &[("f", "z")])[3], Followed::Behind(PathBuf::from("f"), "z".to_string(), true));
        // Another file has the name that a line needs.
        assert_eq!(told(&[("a.rs", "z.rs"), ("b/c.rs", "b/a.rs")], &[("a", "z")])[2], path("\"b/c.rs\"", "b/a.rs"));
    }

    /// In a file that is no root and no `mod.rs` a path starts beside it, and a name in its folder.
    #[test]
    fn where_the_modules_with_braces_are() {
        let owner = "#[path = \"p\"]\nmod a { mod b; }\nmod c {\n    #[path = \"q\"]\n    mod d { mod e; }\n    #[path = \"r.rs\"]\n    mod f;\n}\n";
        let files = [
            ("root.rs", "mod owner;\n"),
            ("owner.rs", owner),
            ("p/b.rs", ""),
            ("owner/p/b.rs", ""),
            ("owner/c/q/e.rs", ""),
            ("c/q/e.rs", ""),
            ("owner/c/r.rs", ""),
            ("c/r.rs", ""),
        ];
        let behind = |name: &str| {
            followed(&files, &[], &[(name, "z")])
                .into_iter()
                .filter_map(|(_, followed)| if let Followed::Behind(path, ..) = followed { Some(path) } else { None })
                .collect::<Vec<_>>()
        };
        assert_eq!((behind("b"), behind("e")), (vec![PathBuf::from("p/b")], vec![PathBuf::from("owner/c/q/e")]));
        let moved = followed(&files, &[("owner/c/r.rs", "owner/c/s.rs")], &[]).into_iter().find(|(name, _)| name == "f").unwrap().1;
        assert!(matches!(&moved, Followed::Yes(paths) if paths[0].1 == "s.rs"), "{moved:?}");
    }
}
