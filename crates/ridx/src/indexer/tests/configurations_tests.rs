/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Renames in packages that are built in several configurations: with other features, on another system, for an example. Each package is one case. After the
//! rename of a name all configurations that a build can have still compile, so the names marked in a package are changed together, whichever of them is asked
//! about.

use super::lock_indexer_test;
use super::uses_left_out_tests::{assert_renamed_in, project_with};
use std::collections::BTreeSet;
use std::path::Path;

/// The name of a package, what its manifest has behind `[features]`, and its files.
type Package = (&'static str, &'static str, &'static [(&'static str, &'static str)]);

const PACKAGES: &[Package] = &[
    // A build without `alloc` has no `std` either.
    (
        "off",
        "default = [\"std\"]\nstd = [\"alloc\"]\nalloc = []\n",
        &[(
            "src/lib.rs",
            "#[cfg(feature = \"std\")]
mod clock { pub fn «clock.time»() -> u32 { 1 } }
#[cfg(not(feature = \"std\"))]
mod tick { pub fn «tick.time»() -> u32 { 2 } }
#[cfg(feature = \"std\")]
pub use clock::*;
#[cfg(not(feature = \"std\"))]
pub use tick::*;
#[cfg(feature = \"std\")]
pub fn rich() -> u32 { «clock.time»() }
#[cfg(not(feature = \"alloc\"))]
pub fn bare() -> u32 { «tick.time»() }
",
        )],
    ),
    // One with `full` has `net` too.
    (
        "never",
        "full = [\"net\"]\nnet = []\n",
        &[(
            "src/lib.rs",
            "#[cfg(feature = \"net\")]
mod remote { pub fn «remote.connect»() -> u8 { 1 } }
#[cfg(not(feature = \"net\"))]
mod local { pub fn «local.connect»() -> u8 { 2 } }
#[cfg(feature = \"net\")]
pub use remote::*;
#[cfg(not(feature = \"net\"))]
pub use local::*;
#[cfg(feature = \"full\")]
pub fn open() -> u8 { «remote.connect»() }
",
        )],
    ),
    // The code itself refuses `tls` alone.
    (
        "needs",
        "tls = []\nnative = [\"tls\"]\nrustls = [\"tls\"]\n",
        &[(
            "src/lib.rs",
            "pub struct Config { pub «depth»: u8 }
#[cfg(all(feature = \"tls\", not(any(feature = \"native\", feature = \"rustls\"))))]
compile_error!(\"`tls` needs `native` or `rustls`\");
#[cfg(any(feature = \"native\", feature = \"rustls\"))]
mod backend { pub use crate::Config; pub fn default() -> Config { Config { «depth»: 4 } } }
#[cfg(feature = \"tls\")]
pub fn connect(config: &backend::Config) -> u8 { config.«depth» + backend::default().«depth» }
",
        )],
    ),
    // One module with a file for each system.
    (
        "path",
        "fast = []\n",
        &[
            (
                "src/lib.rs",
                "#[cfg_attr(windows, path = \"win.rs\")]
#[cfg_attr(not(windows), path = \"unix.rs\")]
mod sys;
pub use sys::Fd;
#[cfg(feature = \"fast\")]
pub fn fast(fd: &Fd) -> u8 { fd.«number»() }
#[cfg(windows)]
pub fn only(fd: &Fd) -> u8 { fd.«number»() }
",
            ),
            ("src/win.rs", "pub struct Fd(pub u8);\nimpl Fd { pub fn «number»(&self) -> u8 { self.0 } }\n"),
            ("src/unix.rs", "pub struct Fd(pub u8);\nimpl Fd { pub fn «number»(&self) -> u8 { self.0 } }\n"),
        ],
    ),
    // The macro puts a path in front of the name that it is called with.
    (
        "pasted",
        "real = []\n",
        &[(
            "src/lib.rs",
            "mod raw { pub fn bind(port: u16) -> u16 { port } }
macro_rules! call { ($name:ident ($($arg:expr),*)) => { crate::raw::$name($($arg),*) }; }
macro_rules! plain { ($name:ident ($($arg:expr),*)) => { $name($($arg),*) }; }
#[cfg(feature = \"real\")]
pub fn «bind»(port: u16) -> u16 { call!(bind(port)) }
#[cfg(not(feature = \"real\"))]
pub fn «bind»(_: u16) -> u16 { 0 }
#[cfg(feature = \"real\")]
pub fn twice() -> u16 { plain!(«bind»(1)) + call!(bind(2)) }
",
        )],
    ),
    // `Option` has two traits with a type of this name, and one of them is there in two ways.
    (
        "types",
        "fast = []\n",
        &[(
            "src/lib.rs",
            "pub trait Data { type «data.Item»; fn shrink(item: Self::«data.Item») -> Self::«data.Item»; }
impl<T: Data> Data for Option<T> {
    type «data.Item» = Option<T::«data.Item»>;
    fn shrink(item: Self::«data.Item») -> Self::«data.Item» { item.map(T::shrink) }
}
pub trait Checked { type «checked.Item»; fn checked(self) -> Self::«checked.Item»; }
#[cfg(not(feature = \"fast\"))]
impl<T> Checked for Option<T> {
    type «checked.Item» = T;
    fn checked(self) -> Self::«checked.Item» { self.expect(\"checked\") }
}
#[cfg(feature = \"fast\")]
impl<T> Checked for Option<T> {
    type «checked.Item» = T;
    fn checked(self) -> Self::«checked.Item» { unsafe { self.unwrap_unchecked() } }
}
",
        )],
    ),
    // The name behind `as` stands for another function with `full`.
    (
        "alias",
        "full = [\"tls\"]\ntls = []\n",
        &[
            (
                "src/lib.rs",
                "#[cfg(not(feature = \"tls\"))]
#[path = \"plain.rs\"]
mod imp;
#[cfg(feature = \"tls\")]
#[path = \"secure.rs\"]
mod imp;
pub mod api { pub use crate::imp::open as «dial»; }
#[cfg(feature = \"full\")]
pub mod client;
",
            ),
            ("src/plain.rs", "pub fn open() -> u16 { 80 }\n"),
            ("src/secure.rs", "pub fn open() -> u16 { 443 }\n"),
            ("src/client.rs", "pub fn go() -> u16 { crate::api::«dial»() }\n"),
        ],
    ),
    // Two structs in a module that is left out itself.
    (
        "twins",
        "net = []\ncrypto = []\nclient = []\n",
        &[
            ("src/lib.rs", "#[cfg(feature = \"net\")]\npub mod net;\npub fn version() -> u16 { 1 }\n"),
            (
                "src/net.rs",
                "#[cfg(not(feature = \"crypto\"))]
pub struct Stream { pub «port»: u16 }
#[cfg(feature = \"crypto\")]
pub struct Stream { pub «port»: u16, pub key: u8 }
pub fn first(stream: &Stream) -> u16 { stream.«port» }
#[cfg(feature = \"client\")]
pub mod client {
    #[cfg(not(feature = \"crypto\"))]
    pub fn plain(stream: &super::Stream) -> u16 { stream.«port» }
}
",
            ),
        ],
    ),
    // A use behind a feature, and an item for each system.
    (
        "systems",
        "async = []\n",
        &[
            (
                "src/lib.rs",
                "#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix as sys;
#[cfg(windows)]
use windows as sys;
#[cfg(unix)]
pub struct Handle { pub «raw»: i32 }
#[cfg(windows)]
pub struct Handle { pub «raw»: u64 }
#[cfg(feature = \"async\")]
pub fn register(handle: &Handle) -> bool { handle.«raw» > 0 && sys::«poll»() > 0 }
",
            ),
            ("src/unix.rs", "pub fn «poll»() -> u32 { 1 }\n"),
            ("src/windows.rs", "pub fn «poll»() -> u32 { 2 }\n"),
        ],
    ),
    // Items in the calls of a macro that puts the condition around them.
    (
        "calls",
        "net = []\n",
        &[
            (
                "src/lib.rs",
                "macro_rules! cfg_net { ($($item:item)*) => { $( #[cfg(feature = \"net\")] $item )* } }
pub mod user;
cfg_net! {
    pub struct «Socket»(pub u16);
    pub fn «listen»() -> «Socket» { «Socket»(1) }
}
#[cfg(feature = \"net\")]
pub fn go(socket: &«Socket») -> u16 { socket.0 + «listen»().0 }
",
            ),
            ("src/user.rs", "cfg_net! { pub use crate::«Socket»; }\n#[cfg(feature = \"net\")]\npub fn of(socket: &«Socket») -> u16 { socket.0 }\n"),
        ],
    ),
    // One of two functions is in a call in a call.
    (
        "within",
        "default = [\"signal\"]\nsignal = []\nnet = []\n",
        &[(
            "src/lib.rs",
            "macro_rules! cfg_signal { ($($i:item)*) => { $( #[cfg(all(feature = \"signal\", not(elsewhere)))] $i )* } }
macro_rules! cfg_not_signal { ($($i:item)*) => { $( #[cfg(any(not(feature = \"signal\"), elsewhere))] $i )* } }
macro_rules! cfg_io { ($($i:item)*) => { $( #[cfg(any(feature = \"net\", feature = \"signal\"))] $i )* } }
cfg_io! { pub fn start() -> u8 { «create»(1) } }
cfg_signal! {
    fn «create»(io: u8) -> u8 { io }
}
cfg_not_signal! {
    pub(crate) type Handle = ();

    cfg_io! {
        fn «create»(io: u8) -> u8 { io + 1 }
    }
}
",
        )],
    ),
    // The condition is in the call of the inner macro.
    (
        "nested",
        "one = []\ntwo = []\nclient = []\nserver = []\n",
        &[
            (
                "src/lib.rs",
                "macro_rules! behind {
    ( #![$when:meta] $($one:item)* ) => { $( #[cfg($when)] $one )* }
}
macro_rules! proto {
    ($($one:item)*) => { behind! { #![all(any(feature = \"one\", feature = \"two\"), any(feature = \"client\", feature = \"server\"))] $($one)* } }
}
proto! {
    mod headers;
    mod role;
}
",
            ),
            (
                "src/headers.rs",
                "#[cfg(feature = \"one\")]\npub fn «close»(v: u8) -> bool { v == 1 }\n#[cfg(feature = \"client\")]\npub fn «chunked»() -> u8 { 2 }\npub fn «plain»() -> u8 { 3 }\n",
            ),
            (
                "src/role.rs",
                "use crate::headers;
#[cfg(feature = \"client\")]
pub fn set() -> u8 { headers::«chunked»() + headers::«plain»() + u8::from(headers::«close»(1)) }
#[cfg(feature = \"server\")]
pub fn read() -> bool { headers::«close»(2) && headers::«plain»() == 3 }
",
            ),
        ],
    ),
    (
        "branches",
        "\n[dependencies]\ncfg-if = { path = \"../cfg-if\" }\n",
        &[
            (
                "src/lib.rs",
                "cfg_if::cfg_if! {
    if #[cfg(target_os = \"linux\")] {
        mod epoll;
        use epoll as sys;
    } else if #[cfg(windows)] {
        mod iocp;
        use iocp as sys;
    } else {
        mod kqueue;
        use kqueue as sys;
    }
}
pub struct Poller { poller: sys::«Inner» }
impl Poller {
    pub fn new() -> Self { Poller { poller: sys::«Inner»::new() } }
    pub fn has_levels(&self) -> bool { self.poller.«supports_level»() }
}
",
            ),
            ("src/epoll.rs", "pub struct «Inner»;\nimpl «Inner» {\n    pub fn new() -> Self { «Inner» }\n    pub fn «supports_level»(&self) -> bool { true }\n}\n"),
            ("src/iocp.rs", "pub struct «Inner»;\nimpl «Inner» {\n    pub fn new() -> Self { «Inner» }\n    pub fn «supports_level»(&self) -> bool { false }\n}\n"),
            ("src/kqueue.rs", "pub struct «Inner»;\nimpl «Inner» {\n    pub fn new() -> Self { «Inner» }\n    pub fn «supports_level»(&self) -> bool { true }\n}\n"),
        ],
    ),
    (
        "cfg-if",
        "",
        &[(
            "src/lib.rs",
            "#[macro_export]
macro_rules! cfg_if {
    ($(if #[cfg($c:meta)] { $($t:tt)* }) else * else { $($e:tt)* }) => { $crate::cfg_if! { @ () $(($c) { $($t)* })* () { $($e)* } } };
    (@ ($($not:meta)*)) => {};
    (@ ($($not:meta)*) ($($c:meta)?) { $($t:tt)* } $($rest:tt)*) => {
        #[cfg(all($($c,)? $(not($not)),*))]
        $crate::cfg_if! { = $($t)* }
        $crate::cfg_if! { @ ($($not)* $($c)?) $($rest)* }
    };
    (= $($t:tt)*) => { $($t)* };
}
",
        )],
    ),
    // The type of a field and of a parameter is the one of another module. The lines that name it are the same in all configurations.
    (
        "fields",
        "poll = []\n",
        &[
            (
                "src/lib.rs",
                "mod sys;
pub struct Registry { selector: sys::Selector }
pub struct Poll { registry: Registry }
impl Poll {
    pub fn poll(&mut self) -> u8 { self.registry.selector.«select»() }
    pub(crate) fn of(by: &sys::Selector) -> u8 { by.«select»() }
}
",
            ),
            (
                "src/sys/mod.rs",
                "#[cfg(feature = \"poll\")]
mod queue;
#[cfg(feature = \"poll\")]
pub(crate) use self::queue::*;
#[cfg(not(feature = \"poll\"))]
mod shell;
#[cfg(not(feature = \"poll\"))]
pub(crate) use self::shell::Selector;
",
            ),
            ("src/sys/shell.rs", "pub struct Selector;\nimpl Selector {\n    pub fn «select»(&self) -> u8 { 0 }\n}\n"),
            ("src/sys/queue.rs", "pub struct Selector;\nimpl Selector {\n    pub fn «select»(&self) -> u8 { 1 }\n}\n"),
        ],
    ),
    // A struct with the name of the associated type that it is.
    (
        "parker",
        "",
        &[
            (
                "src/lib.rs",
                "pub trait Parks { type Handle; fn lock(&self) -> Self::Handle; }
#[cfg(not(windows))]
#[path = \"unix.rs\"]
mod imp;
#[cfg(windows)]
#[path = \"win.rs\"]
mod imp;
pub use imp::Parker;
",
            ),
            ("src/unix.rs", "pub struct Parker;\nimpl super::Parks for Parker {\n    type Handle = «Handle»;\n    fn lock(&self) -> «Handle» { «Handle» }\n}\npub struct «Handle»;\n"),
            ("src/win.rs", "pub struct Parker;\nimpl super::Parks for Parker {\n    type Handle = «Handle»;\n    fn lock(&self) -> «Handle» { «Handle» }\n}\npub struct «Handle»;\n"),
        ],
    ),
    // Two lists of systems with one in common.
    (
        "lists",
        "",
        &[(
            "src/lib.rs",
            "#[cfg(any(target_os = \"aix\", target_os = \"android\", target_os = \"cygwin\", target_os = \"dragonfly\", target_os = \"freebsd\", target_os = \"fuchsia\", target_os = \"haiku\", target_os = \"hurd\", target_os = \"redox\"))]
mod sys { pub fn «wait»() -> u8 { 1 } }
#[cfg(any(target_os = \"tvos\", target_os = \"visionos\", target_os = \"vita\", target_os = \"vxworks\", target_os = \"watchos\", target_os = \"solaris\", target_os = \"nuttx\", target_os = \"redox\"))]
pub fn rest() -> u8 {
    #[cfg(target_os = \"redox\")]
    return sys::«wait»();
    #[cfg(not(target_os = \"redox\"))]
    return 0;
}
",
        )],
    ),
    // Two lines lead to one file, each with a condition that the other one excludes.
    (
        "twice",
        "poll = []\next = [\"poll\"]\nnet = []\n",
        &[
            (
                "src/lib.rs",
                "pub struct «Interest»(pub u8);
#[cfg(feature = \"poll\")]
mod unix;
#[cfg(not(feature = \"poll\"))]
mod shell {
    mod plain;
    #[cfg(feature = \"net\")]
    #[path = \"../unix.rs\"]
    mod unix;
    // No build has both.
    #[cfg(feature = \"ext\")]
    pub fn never(_: &crate::«Interest») {}
}
",
            ),
            ("src/unix.rs", "#[cfg(feature = \"ext\")]\nmod pipe;\npub fn tcp(_: &crate::«Interest») {}\n"),
            ("src/unix/pipe.rs", "use crate::«Interest»;\npub fn pipe() -> «Interest» { «Interest»(1) }\n"),
            ("src/shell/plain.rs", "pub fn plain(_: &crate::«Interest») {}\n"),
        ],
    ),
    // What only the features of an example turn on.
    (
        "shown",
        "draw = []\nnet = []\n[[example]]\nname = \"show\"\nrequired-features = [\"draw\"]\n",
        &[
            ("src/lib.rs", "#[cfg(feature = \"draw\")]\npub mod draw;\npub fn base() {}\n"),
            (
                "src/draw.rs",
                "pub struct «Pen»;\nimpl «Pen» {\n    pub fn «line»(&self) -> u8 { 1 }\n}\n#[cfg(feature = \"net\")]\npub fn send(pen: &«Pen») -> u8 { pen.«line»() }\n",
            ),
            ("examples/show.rs", "use shown::draw::«Pen»;\nfn main() {\n    let pen = «Pen»;\n    pen.«line»();\n}\n"),
        ],
    ),
    // A test that is called like a crate of the toolchain.
    (
        "called",
        "",
        &[
            ("src/lib.rs", "pub struct «own.Reaper»;\nimpl «own.Reaper» {}\n#[cfg(elsewhere)]\nmod wait;\n#[cfg(elsewhere)]\npub fn far(_: wait::«wait.Reaper») {}\n"),
            ("src/wait.rs", "pub struct «wait.Reaper»;\nimpl «wait.Reaper» { pub fn new() -> «wait.Reaper» { «wait.Reaper» } }\npub fn both(_: crate::«own.Reaper», _: «wait.Reaper») {}\n"),
            ("tests/std.rs", "#[test]\nfn one() { let _ = called::«own.Reaper»; }\n"),
        ],
    ),
    // A variable that a short field pattern declares, in left-out code.
    (
        "pattern",
        "extra = []\n",
        &[(
            "src/lib.rs",
            "pub enum Known { Custom { «field.event»: u8 }, Other }
#[cfg(feature = \"extra\")]
pub fn known(k: &Known) -> u8 {
    match k {
        Known::Custom { «field.event»: event } => *event,
        Known::Other => 0,
    }
}
#[cfg(feature = \"extra\")]
pub fn plain(n: u8) -> u8 { let «plain.event» = n; «plain.event» }
",
        )],
    ),
    // Two traits with one name, each with the type.
    (
        "sealed",
        "",
        &[
            (
                "src/lib.rs",
                "mod inner { pub trait Mode { type «Storage»; } }
pub struct One;
impl inner::Mode for One { type «Storage» = u8; }
pub trait Mode: inner::Mode {}
pub mod raw;
",
            ),
            ("src/raw.rs", "use super::inner::Mode;\npub struct Two;\nimpl Mode for Two { type «Storage» = u16; }\n"),
        ],
    ),
    // An `impl` for all types whose own type is one of these, by a trait that is not known. Its bounds ask for the type that it is looked into for.
    (
        "endless",
        "remote = []\n",
        &[
            ("src/lib.rs", "#[cfg(feature = \"remote\")]\npub mod sys;\npub fn quota() -> u32 { 1 }\n"),
            (
                "src/sys.rs",
                "pub trait Dial: Sized {
    type Line: DialLine;
}
pub trait DialLine {
    type Stream;
    type Wait;
}
impl<S> Dial for S where S: remote::Service {
    type Line = S;
}
impl<S, T> DialLine for S where S: remote::Service<Answer = T>, S::Wait: Unpin + Send {
    type Stream = T;
    type Wait = S::Wait;
}
pub struct Plain;
impl Plain {
    pub fn «fresh»() -> Plain { Plain }
}
fn dial<D: Dial>(with: D) -> <D::Line as DialLine>::Stream { todo!() }
fn tries() {
    let plain = Plain::«fresh»();
    let stream = dial(plain);
    let other = remote::Thing::new();
}
",
            ),
        ],
    ),
];

#[test]
fn a_rename_keeps_each_configuration_compiling() {
    let _lock = lock_indexer_test();
    let members: Vec<String> = PACKAGES.iter().map(|(name, ..)| format!("{name:?}")).collect();
    let root = format!("[workspace]\nmembers = [{}]\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n", members.join(", "));
    let manifest = |(name, features, _): &Package| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\n{features}");
    let manifests: Vec<(String, String)> =
        PACKAGES.iter().map(|package| (format!("{}/Cargo.toml", package.0), manifest(package))).chain([("Cargo.toml".to_string(), root)]).collect();
    let files: Vec<(String, &str)> = PACKAGES.iter().flat_map(|(name, _, files)| files.iter().map(move |(file, text)| (format!("{name}/{file}"), *text))).collect();
    let files: Vec<(&str, &'static str)> = [("src/lib.rs", "")].into_iter().chain(files.iter().map(|(file, text)| (file.as_str(), *text))).collect();
    let manifests: Vec<(&str, &str)> = manifests.iter().map(|(file, text)| (file.as_str(), text.as_str())).collect();
    let Some((mut e, files)) = project_with("ridx_configurations", &manifests, &files) else { return };
    for (package, ..) in PACKAGES {
        let folder = e.lib.ancestors().nth(2).unwrap().join(package);
        let of_package: Vec<_> = files.iter().filter(|(file, _)| file.starts_with(&folder)).cloned().collect();
        let marked = |text: &str| text.split('«').skip(1).filter_map(|rest| Some(rest.split_once('»')?.0.to_string())).collect::<Vec<_>>();
        let names: BTreeSet<String> = of_package.iter().flat_map(|(_, text)| marked(text)).collect();
        // A module that the inner one of two macros declares is not known when another one like it is asked about. To an example the library with another
        // feature is a crate of its own.
        let is_asked = |file: &Path| !["nested/src/role.rs", "shown/examples/show.rs"].iter().any(|other| file.ends_with(other));
        assert_renamed_in(&mut e, &of_package, is_asked, names.iter().map(String::as_str));
    }
}
