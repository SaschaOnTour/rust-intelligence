/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What Cargo resolves for the package holding a file (`cargo metadata --no-deps --offline`), read as Cargo reads its
//! manifests, never by matching their lines: the edition, the workspace's root.

use super::manifest_strings::strings;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// By the nearest manifest: the text of every manifest above it, the manifests Cargo's answer read with their text
/// (a workspace's elsewhere, `package.workspace = "../control"`: review of b854363f), and the answer.
type Answers = HashMap<PathBuf, (String, Arc<Vec<(PathBuf, String)>>, Arc<Value>)>;

/// How far an answer that was kept is compared with what is on disk now.
#[derive(Clone, Copy, PartialEq)]
enum Check {
    /// It is asked for anew: what Cargo discovers cannot all be compared (review of 8c5b025d).
    Anew,
    /// For what it says of the package around the file: that package, and the root of its workspace.
    Package,
    /// All of its packages.
    All,
}

/// The patterns that name the packages of a workspace (`members = ["../members/*"]`). Those in `exclude` of a package name what it publishes.
fn patterns(manifest: &str) -> Vec<String> {
    let of_workspace = |key: &str| matches!(key, "workspace.members" | "workspace.default-members" | "workspace.exclude");
    let all = strings(manifest).into_iter().filter(|(key, _)| of_workspace(key)).map(|(_, string)| string);
    all.filter(|string| string.contains(['*', '?', '['])).collect()
}

/// What Cargo reads of a package: its manifest's text, and the entries of the directories it discovers targets in
/// (`src/main.rs` added makes another target with no manifest changed: review of 8b38fdc2).
fn fingerprint(manifest: &Path) -> String {
    // The entries under `dir`, two levels deep (`src/bin/tool/main.rs` is a target: review of f6ee3aa1).
    fn listing(dir: &Path, depth: u32, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            out.push(format!("{}/{name}", dir.display()));
            if depth > 0 && e.file_type().is_ok_and(|t| t.is_dir()) {
                listing(&e.path(), depth - 1, out);
            }
        }
    }
    let mut out = std::fs::read_to_string(manifest).unwrap_or_default();
    if let Some(dir) = manifest.parent() {
        // The package's own directory (a `build.rs` added is a target), its target directories, and every directory a
        // glob of the manifest reads (`members = ["../members/*"]`: a new member appears there, reviews of 53031a6e
        // and f6ee3aa1).
        let mut names = Vec::new();
        for (sub, depth) in [(".", 0), ("src", 2), ("examples", 1), ("tests", 1), ("benches", 1)] {
            listing(&dir.join(sub), depth, &mut names);
        }
        for glob in patterns(&out) {
            let fixed = glob.split(['*', '?', '[']).next().unwrap_or("");
            let base = fixed.rsplit_once('/').map_or("", |(b, _)| b);
            // Every level the pattern walks below its fixed base, one for each later component
            // (`../groups/*/members/*`: review of 8c5b025d); `**` any number of them.
            let below = glob[base.len()..].split('/').filter(|c| !c.is_empty()).count() as u32;
            let depth = if glob.contains("**") { 16 } else { below };
            listing(&dir.join(if base.is_empty() { "." } else { base }), depth, &mut names);
        }
        names.sort();
        out.push('\u{0}');
        out.push_str(&names.join("\u{0}"));
    }
    out
}

/// The manifests an answer of Cargo rests on, its workspace's and every package's, with their fingerprints.
fn read_manifests(v: &Value) -> Vec<(PathBuf, String)> {
    let root = v["workspace_root"].as_str().map(|r| Path::new(r).join("Cargo.toml"));
    let packages = v["packages"].as_array().into_iter().flatten().filter_map(|p| p["manifest_path"].as_str().map(PathBuf::from));
    root.into_iter().chain(packages).map(|m| (m.clone(), fingerprint(&m))).collect()
}

/// One run of `cargo metadata` for `manifest`; `None` where Cargo gives no answer.
fn run(manifest: &Path) -> Option<Value> {
    let out = std::process::Command::new(crate::indexer::cargo::program())
        .args(["metadata", "--format-version", "1", "--no-deps", "--offline", "--manifest-path"])
        .arg(manifest)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let mut answer = serde_json::from_slice::<Value>(&out.stdout).ok().filter(|_| out.status.success());
    // It names the package that was asked about. Without that all packages of a workspace have the same answer.
    answer.as_mut().and_then(Value::as_object_mut).into_iter().for_each(|answer| _ = answer.remove("workspace_default_members"));
    if answer.is_none() {
        // Why, for a failure only some runs see (prod-code #41: an edition 2024 package read as 2021 in CI).
        let why = String::from_utf8_lossy(&out.stderr);
        crate::lsp::logger::log_info(&format!("cargo metadata of {} gave no answer ({}): {}", manifest.display(), out.status, why.trim().lines().last().unwrap_or("")));
    }
    answer
}

/// The edition the manifest itself writes for its package (`edition = "2024"` in `[package]`, or `package.edition` at
/// its top), for when Cargo gives no answer: an inherited one (`edition.workspace = true`) is not known here.
fn declared_edition(manifest: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let read = strings(&text).into_iter().find(|(key, _)| key == "package.edition").map(|(_, edition)| edition);
    read.or_else(|| edition_line(&text)).filter(|edition| edition.len() == 4 && edition.bytes().all(|b| b.is_ascii_digit()))
}

/// The edition by its line below `[package]`, in a manifest that is being written: with an array that is not closed yet, say.
fn edition_line(text: &str) -> Option<String> {
    let mut open = None;
    let below = text.lines().filter(|line| !starts_in_string(line, &mut open)).map(str::trim).skip_while(|line| !line.starts_with("[package]")).skip(1);
    let line = below.take_while(|line| !line.starts_with('[')).find_map(|line| line.strip_prefix("edition")?.trim_start().strip_prefix('='))?;
    Some(line.trim_start().strip_prefix(['"', '\''])?.split(['"', '\'']).next()?.to_string())
}

/// Whether `line` starts in a string of several lines. `open`: the quotes that such a string began with, before the line and then behind it.
fn starts_in_string(line: &str, open: &mut Option<&'static str>) -> bool {
    let (is_inside, mut rest) = (open.is_some(), line);
    let next = |rest: &str, open: Option<&'static str>| {
        ["\"\"\"", "'''"].into_iter().filter(|quotes| open.is_none_or(|open| open == *quotes)).filter_map(|quotes| Some((rest.find(quotes)?, quotes))).min()
    };
    while let Some((at, quotes)) = next(rest, *open) {
        *open = if open.is_some() { None } else { Some(quotes) };
        rest = &rest[at + quotes.len()..];
    }
    is_inside
}

/// The manifests above `file`, the nearest first.
pub(crate) fn manifests_above(file: &Path) -> Vec<PathBuf> {
    file.ancestors().skip(1).map(|folder| folder.join("Cargo.toml")).filter(|manifest| manifest.is_file()).collect()
}

fn fingerprints(manifests: &[PathBuf]) -> String {
    manifests.iter().map(|manifest| fingerprint(manifest)).collect::<Vec<_>>().join("\u{1}")
}

/// `cargo metadata` of the nearest manifest above `file`, cached until the fingerprint of a manifest above the file, or
/// of one the answer rests on, changes; `None` with no manifest, or where Cargo gives no answer (not kept: a member
/// missing now may be there on the next request, review of c5dee55b).
fn metadata(file: &Path, check: Check) -> Option<Arc<Value>> {
    let manifests = manifests_above(file);
    metadata_beside(file, check, (&manifests, &fingerprints(&manifests))).ok()
}

/// Why there is no answer.
#[derive(Clone, Copy, PartialEq)]
enum Nothing {
    /// Cargo gives none.
    NoAnswer,
    /// What it reads changed while it was asked.
    Moving,
}

fn answers() -> &'static Mutex<Answers> {
    static ANSWERS: OnceLock<Mutex<Answers>> = OnceLock::new();
    ANSWERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The answer that is kept for the first one of `manifests`, when it goes for what is on disk now.
fn kept(check: Check, (manifests, before): (&[PathBuf], &str)) -> Option<Arc<Value>> {
    let answers = answers().lock().ok()?;
    let (key, read, answer) = answers.get(manifests.first()?).filter(|_| check != Check::Anew)?;
    // The first one is the root of the workspace.
    let read = if check == Check::Package { &read[..read.len().min(1)] } else { read };
    let mut others = read.iter().filter(|(manifest, _)| !manifests.contains(manifest));
    (key == before && others.all(|(manifest, before)| fingerprint(manifest) == *before)).then(|| Arc::clone(answer))
}

/// Whether the package around `file` is known without a run of Cargo.
pub(crate) fn is_kept(file: &Path) -> bool {
    let manifests = manifests_above(file);
    kept(Check::Package, (&manifests, &fingerprints(&manifests))).is_some()
}

/// The same with the manifests above `file` and their fingerprint as it was before Cargo is asked.
fn metadata_beside(file: &Path, check: Check, (manifests, before): (&[PathBuf], &str)) -> Result<Arc<Value>, Nothing> {
    let nearest = manifests.first().ok_or(Nothing::NoAnswer)?.clone();
    if let Some(known) = kept(check, (manifests, before)) {
        return Ok(known);
    }
    // The manifests an answer rests on are known from a first run; their fingerprints are taken before the run whose
    // answer is kept, so a change after it is seen on the next request, never paired with an older answer (review of
    // 8b38fdc2).
    let first = run(&nearest).ok_or(Nothing::NoAnswer)?;
    // The snapshot is taken after the first run: Cargo may write `Cargo.lock` beside the manifest on it.
    let key = fingerprints(manifests);
    let read = read_manifests(&first);
    let answer = run(&nearest).ok_or(Nothing::NoAnswer)?;
    // The inputs read again after the kept run must be the snapshot's, the same manifests with the same fingerprints,
    // and the manifests above the file the key's: a change seen during this lookup gives no answer now, not only no
    // cache (review of f6ee3aa1).
    let after = read_manifests(&answer);
    let key_after = fingerprints(manifests);
    // A nearer manifest made during the lookup owns the file now (review of 8c5b025d).
    if after != read || key_after != key || manifests_above(file) != manifests {
        return Err(Nothing::Moving);
    }
    let mut answers = answers().lock().map_err(|_| Nothing::NoAnswer)?;
    // The packages of a workspace share its answer.
    let same = answers.values().find(|(_, others, known)| **known == answer && **others == read).map(|(_, others, known)| (Arc::clone(others), Arc::clone(known)));
    let (read, answer) = same.unwrap_or_else(|| (Arc::new(read), Arc::new(answer)));
    answers.insert(nearest, (key, read, Arc::clone(&answer)));
    Ok(answer)
}

/// The package that compiles `file` by `answer`, and whether it lies around the file: the one with the deepest folder around that, its own or the one
/// that the root of a target is in (`path = "../scripts/tool.rs"`). None whose manifest is gone since.
fn package_of<'j>(answer: &'j Value, file: &Path) -> Option<(&'j Value, bool)> {
    let file = ridx_format::canonicalize_best_effort(file);
    let depth = |folder: &Path| Some(ridx_format::canonicalize_best_effort(folder)).filter(|folder| file.starts_with(folder)).map(|folder| folder.components().count());
    let depths = |package: &'j Value| {
        let manifest = Path::new(package["manifest_path"].as_str()?);
        let own = depth(manifest.parent()?);
        let roots = package["targets"].as_array().into_iter().flatten().filter_map(|target| Path::new(target["src_path"].as_str()?).parent());
        let deepest = roots.filter_map(depth).chain(own).max().filter(|_| manifest.is_file())?;
        // Its own folder goes before a target of another one there.
        Some(((deepest, own.is_some()), package))
    };
    let ((_, is_around), package) = answer["packages"].as_array()?.iter().filter_map(depths).max_by_key(|(depth, _)| *depth)?;
    Some((package, is_around))
}

/// What `of` tells of the package that compiles `file` by `answer`.
fn of_package<T>(answer: &Value, file: &Path, of: impl Fn(&Value) -> Option<T>) -> Option<T> {
    match package_of(answer, file)? {
        (package, true) => of(package),
        // Its manifest is none of those that were compared.
        _ => of(package_of(&*metadata(file, Check::All)?, file)?.0),
    }
}

/// The root files of the targets of the package holding `file` (`src/lib.rs`, `src/main.rs`, ..): where crate-level
/// declarations such as `extern crate` are.
pub(crate) fn target_roots(file: &Path) -> Option<Vec<PathBuf>> {
    let roots = |package: &Value| Some(package["targets"].as_array()?.iter().filter_map(|t| t["src_path"].as_str().map(PathBuf::from)).collect());
    of_package(&*metadata(file, Check::Package)?, file, roots)
}

/// The targets of all packages in the workspace of the manifest `manifest`: the manifest of the package, the name and the root file of each. `None` when Cargo
/// does not tell them, as while a manifest is edited.
pub(crate) fn all_targets(manifest: &Path) -> Option<Vec<(PathBuf, String, PathBuf)>> {
    let answer = metadata(manifest, Check::All)?;
    let of_package = |package: &Value| {
        let manifest = package["manifest_path"].as_str().map(PathBuf::from);
        let target = |target: &Value| Some((manifest.clone()?, target["name"].as_str()?.to_string(), PathBuf::from(target["src_path"].as_str()?)));
        package["targets"].as_array().into_iter().flatten().filter_map(target).collect::<Vec<_>>()
    };
    Some(answer["packages"].as_array().into_iter().flatten().flat_map(of_package).collect())
}

/// Cargo's kind (`lib`, `bin`, `example`, `test`, `bench`, `custom-build`, ..) and name of the target whose root file
/// is `crate_root`, as the manifest declares it: a binary example is an example, a `[[test]]` at any path has its own
/// name. Targets sharing the root file are told apart by `crate_name`, the crate's (`-` written `_`).
pub(crate) fn target_of(crate_root: &Path, crate_name: &str) -> Option<(String, String)> {
    let j = metadata(crate_root, Check::All)?;
    let crate_root = ridx_format::canonicalize_best_effort(crate_root);
    let targets = j["packages"].as_array()?.iter().flat_map(|p| p["targets"].as_array().into_iter().flatten());
    let rooted: Vec<&Value> = targets.filter(|t| t["src_path"].as_str().is_some_and(|s| ridx_format::canonicalize_best_effort(Path::new(s)) == crate_root)).collect();
    let target = match rooted.as_slice() {
        [one] => *one,
        many => *many.iter().find(|t| t["name"].as_str().is_some_and(|n| n.replace('-', "_") == crate_name))?,
    };
    Some((target["kind"].as_array()?.first()?.as_str()?.to_string(), target["name"].as_str()?.to_string()))
}

/// The edition of the package holding `file`: of the package whose directory holds it most closely.
/// A file Cargo gives no answer for (offline, a broken manifest) is not looked up again on every request: once a
/// manifest above it changes, or 30 s on, for a manifest elsewhere it rests on (`package.workspace`) or a failure that
/// passes (ocr reviews of 497ad33f and 4752ea2d).
pub(crate) fn package_edition(file: &Path) -> Option<String> {
    static FAILED: OnceLock<Mutex<HashMap<PathBuf, (String, std::time::Instant)>>> = OnceLock::new();
    let manifests = manifests_above(file);
    let nearest = manifests.first()?.clone();
    // As it is now: when something changes while Cargo is asked, it is asked again on the next request.
    let before = fingerprints(&manifests);
    let failed = FAILED.get_or_init(|| Mutex::new(HashMap::new()));
    // Without Cargo's answer, the edition the nearest manifest writes itself: in prod-code's CI a `cargo metadata` run
    // during the first index now and then gave none, and an edition 2024 package read as 2021 (#41).
    if failed.lock().ok()?.get(&nearest).is_some_and(|(k, at)| *k == before && at.elapsed() < std::time::Duration::from_secs(30)) {
        return declared_edition(&nearest);
    }
    let answer = match metadata_beside(file, Check::Package, (&manifests, &before)) {
        Ok(answer) => answer,
        Err(why) => {
            if why == Nothing::NoAnswer {
                failed.lock().ok()?.insert(nearest.clone(), (before, std::time::Instant::now()));
            }
            return declared_edition(&nearest);
        }
    };
    failed.lock().ok()?.remove(&nearest);
    of_package(&answer, file, |package| package["edition"].as_str().map(str::to_string))
}

/// The edition that tells which names are keywords in `file`: its package's, the newest where nothing tells it.
pub(crate) fn edition_year(file: &Path) -> u16 {
    package_edition(file).and_then(|edition| edition.parse().ok()).unwrap_or(2024)
}

/// Where the Cargo workspace holding a file keeps its sources, as Cargo resolves them (canonical).
pub(crate) struct Layout {
    pub root: PathBuf,
    pub target_dir: PathBuf,
    /// Every member's directory, outside the root too (`package.workspace = "../control"`).
    pub packages: Vec<PathBuf>,
    /// The directory of every target's root file, a declared hidden one too (`path = ".cases/caller.rs"`).
    pub targets: Vec<PathBuf>,
}

/// The layout of the Cargo workspace holding `file`, `Err` when a manifest is above it and Cargo gives no answer,
/// `Ok(None)` with no manifest at all.
pub(crate) fn layout(file: &Path) -> Result<Option<Layout>, ()> {
    if !file.ancestors().skip(1).any(|d| d.join("Cargo.toml").is_file()) {
        return Ok(None);
    }
    let j = metadata(file, Check::Anew).ok_or(())?;
    let canon = |s: &str| ridx_format::canonicalize_best_effort(Path::new(s));
    let packages = j["packages"].as_array().ok_or(())?;
    Ok(Some(Layout {
        root: j["workspace_root"].as_str().map(canon).ok_or(())?,
        target_dir: j["target_directory"].as_str().map(canon).ok_or(())?,
        packages: packages.iter().filter_map(|p| p["manifest_path"].as_str().and_then(|m| canon(m).parent().map(Path::to_path_buf))).collect(),
        targets: packages
            .iter()
            .flat_map(|p| p["targets"].as_array().into_iter().flatten())
            .filter_map(|t| t["src_path"].as_str().and_then(|s| canon(s).parent().map(Path::to_path_buf)))
            .collect(),
    }))
}

#[cfg(test)]
#[path = "tests/cargo_meta_tests.rs"]
mod tests;
