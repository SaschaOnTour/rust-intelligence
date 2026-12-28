/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a name that a macro made is made of. `is_dark_red` of an enum with `Red` and `DarkRed` has the second one, as it is longer, and `ColorIter` of an enum
//! `Color` with the variant `Iter` has nothing of that: there is no `ColorRed` beside it.

use super::forms::Form;
use ridx_format::DefKind;
use std::cmp::Reverse;
use std::collections::HashSet;
use std::ops::Range;

/// What a macro has a name from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// It is that of the type, the function or the trait.
    Main,
    /// It is one of several that are alike: with 0 the variants of an enum, the fields of a struct or the parameters of a function, and with another number the
    /// fields of a variant or the parameters of a method.
    OneOf(usize),
    /// The call of a function-like macro has it.
    InCall,
}

/// A name that a macro is given, by the byte that it starts at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Given<'t> {
    pub at: usize,
    /// Without `r#`.
    pub name: &'t str,
    pub role: Role,
}

/// What tells a name that can be made of another one: one of the forms of that, or all but its last word in front.
pub(super) struct Marks {
    forms: HashSet<String>,
    start: Option<String>,
}

impl Marks {
    pub fn of(name: &str) -> Self {
        let forms = Form::all().map(|form| form.of(name)).filter(|name| !name.is_empty()).collect();
        Self { forms, start: before_last(name).map(str::to_string) }
    }

    pub fn are_in(&self, made: &str) -> bool {
        self.forms.iter().any(|form| made.contains(form.as_str())) || self.start.as_ref().is_some_and(|start| made.starts_with(start.as_str()))
    }
}

/// `name` without its last word: `Open` of `OpenError`. One in capitals, as `HTTP`, is one word.
fn before_last(name: &str) -> Option<&str> {
    let last = name.rfind(char::is_uppercase).filter(|&last| last > 0)?;
    let is_word = !name[..last].ends_with(char::is_uppercase) || name[last..].chars().nth(1).is_some_and(char::is_lowercase);
    is_word.then(|| &name[..last])
}

/// A name that a macro makes, of what is declared at a byte.
#[derive(Debug, Clone, Copy)]
pub(super) struct Made<'m> {
    pub name: &'m str,
    pub kind: DefKind,
    /// The names at its place: that of its item, or the one in a string that it is made of, and that of the field whose attribute has this.
    pub near: &'m [usize],
}

/// A name that is a part of another one: its number, where it stands there and how it is written.
type Part = (usize, Range<usize>, Form);

/// What can be such a part.
struct Reading {
    given: usize,
    at: Range<usize>,
    form: Form,
    /// What tells that it is one, the best first: the place, how many are alike, that it is no part of a part, and its length.
    rank: (u8, bool, usize, usize, bool),
}

/// Where `made` has `written` as words of its own.
fn places(made: &str, written: &str) -> Vec<Range<usize>> {
    let (Some(first), Some(last)) = (written.chars().next(), written.chars().next_back()) else { return Vec::new() };
    let is_free = |at: &Range<usize>| {
        let (before, after) = (made[..at.start].chars().next_back(), made[at.end..].chars().next());
        let starts = before.is_none_or(|before| before == '_' || first.is_uppercase() && !before.is_uppercase());
        // `HTTP` ends in `HTTPBuilder`, and not in `HTTPS`.
        let starts_word = || made[at.end..].chars().nth(1).is_some_and(char::is_lowercase);
        let ends = after.is_none_or(|after| after == '_' || after.is_ascii_digit() || after.is_uppercase() && (!last.is_uppercase() || starts_word()));
        starts && ends
    };
    made.match_indices(written).map(|(at, _)| at..at + written.len()).filter(is_free).collect()
}

/// The ways to write `name`, each with the forms that write it so.
fn ways_to_write(name: &str) -> Vec<(String, Vec<Form>)> {
    let mut ways: Vec<(String, Vec<Form>)> = Vec::new();
    for form in Form::all() {
        let written = form.of(name);
        match ways.iter_mut().find(|(known, _)| *known == written) {
            Some((_, forms)) => forms.push(form),
            None if written.is_empty() => {}
            None => ways.push((written, vec![form])),
        }
    }
    ways
}

/// What `made` is made of: names of `given`, each with where it stands and how it is written. `all`: the names that the macros make there.
pub(super) fn read(made: &Made<'_>, given: &[Given<'_>], all: &HashSet<&str>) -> Vec<Part> {
    let is_member = matches!(made.kind, DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy | DefKind::Field | DefKind::Variant);
    let is_near = |own: &Given<'_>| made.near.contains(&own.at);
    let alike = |role: Role| given.iter().filter(move |other| other.role == role);
    let mut found: Vec<Reading> = Vec::new();
    for (number, own) in given.iter().enumerate() {
        for (written, forms) in ways_to_write(own.name) {
            for at in places(made.name, &written) {
                // A macro can call a thing of its own like the type: `State` for each `StateBuilder`.
                if at == (0..made.name.len()) && !is_near(own) && own.role == Role::Main {
                    continue;
                }
                let (before, after) = (&made.name[..at.start], &made.name[at.end..]);
                let has = |form: Form, other: &Given<'_>| all.contains(format!("{before}{}{after}", form.of(other.name)).as_str());
                let of_others = |form: Form| alike(own.role).filter(|other| has(form, other)).count();
                // Those that are alike tell two forms apart that write this name in one way.
                let (support, form) = forms.iter().map(|&form| (of_others(form), form)).rev().max_by_key(|(support, _)| *support).unwrap_or((0, Form::SAME));
                let class = match own.role {
                    _ if is_near(own) => 4,
                    Role::OneOf(_) if support > 1 => 3,
                    Role::Main | Role::InCall => 2,
                    Role::OneOf(_) if is_member && alike(own.role).count() == 1 => 1,
                    Role::OneOf(_) => continue,
                };
                found.push(Reading { given: number, rank: (class, own.role == Role::OneOf(0), support, at.len(), form == Form::SAME), at, form });
            }
        }
    }
    found.sort_by_key(|reading| Reverse(reading.rank));
    let is_over = |one: &Range<usize>, other: &Range<usize>| one.start < other.end && other.start < one.end;
    let (mut taken, mut read) = (Vec::<Range<usize>>::new(), Vec::<Part>::new());
    for reading in &found {
        if taken.iter().any(|taken| is_over(taken, &reading.at)) {
            continue;
        }
        taken.push(reading.at.clone());
        // Two names that are as good as each other tell nothing.
        let is_clear = !found.iter().any(|other| given[other.given].at != given[reading.given].at && other.rank == reading.rank && is_over(&other.at, &reading.at));
        if is_clear {
            read.push((reading.given, reading.at.clone(), reading.form));
        }
    }
    read
}

/// The name of `made`, which has another last word than `name`, when that becomes `new_name`: `snafu` makes `OpenSnafu` of `OpenError`.
fn with_other_end(made: &str, name: &str, new_name: &str) -> Option<String> {
    let start = before_last(name)?;
    let end = made.strip_prefix(start).filter(|end| end.starts_with(char::is_uppercase))?;
    Some(format!("{}{end}", new_name.strip_suffix(&name[start.len()..]).filter(|start| !start.is_empty()).unwrap_or(new_name)))
}

/// The name of `made` when the names of `given` that start at one of `renamed` become `new_name`. None when it has none of them.
pub(super) fn renamed(made: &Made<'_>, given: &[Given<'_>], all: &HashSet<&str>, renamed: &HashSet<usize>, new_name: &str) -> Option<String> {
    let all_parts = read(made, given, all);
    let is_at = |own: &Given<'_>| made.near.contains(&own.at);
    let is_near = |own: &&Given<'_>| renamed.contains(&own.at) && (is_at(own) || own.role == Role::Main && !given.iter().any(is_at));
    if let Some(own) = given.iter().find(is_near).filter(|_| all_parts.is_empty()) {
        return with_other_end(made.name, own.name, new_name);
    }
    let mut parts: Vec<_> = all_parts.into_iter().filter(|(own, ..)| renamed.contains(&given[*own].at)).collect();
    parts.sort_by_key(|(_, at, _)| Reverse(at.start));
    let mut name = made.name.to_string();
    for (_, at, form) in parts {
        name.replace_range(at, &form.of(new_name));
    }
    (name != made.name).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each of `made` becomes when `old` gets the name `new`. A name of `given` is `name`, `|name` for a variant, `+name` for a field of one, or `!name` in a call. One
    /// of `made` is `name`, `name()` for a method, and `name@given` or `name@given+other` when it is declared at the place of that.
    fn after(given: &[&str], made: &[&str], (old, new): (&str, &str)) -> String {
        let role = |given: &str| match given.chars().next() {
            Some('|') => Role::OneOf(0),
            Some('+') => Role::OneOf(1),
            Some('!') => Role::InCall,
            _ => Role::Main,
        };
        let given: Vec<Given<'_>> = given.iter().enumerate().map(|(at, one)| Given { at, name: one.trim_start_matches(['|', '!', '+']), role: role(one) }).collect();
        let at = |name: &str| given.iter().position(|one| one.name == name).unwrap_or(usize::MAX);
        let near: Vec<[usize; 2]> = made
            .iter()
            .map(|one| {
                let (_, of) = one.split_once('@').unwrap_or((one, ""));
                let (first, second) = of.split_once('+').unwrap_or((of, of));
                [at(first), at(second)]
            })
            .collect();
        let made = made.iter().zip(&near).map(|(one, near)| {
            let name = one.split('@').next().unwrap_or_default();
            let kind = if name.ends_with("()") { DefKind::AssocFn } else { DefKind::Struct };
            Made { name: name.trim_end_matches("()"), kind, near }
        });
        let made: Vec<Made<'_>> = made.collect();
        let all: HashSet<&str> = made.iter().map(|made| made.name).collect();
        let names = made.iter().map(|made| renamed(made, &given, &all, &HashSet::from([at(old)]), new).unwrap_or("-".to_string()));
        names.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn names_that_are_made_of_a_type() {
        let builder = ["Channel", "|size", "|token"];
        assert_eq!(after(&builder, &["ChannelBuilder@Channel", "ChannelBuilderError", "build()"], ("Channel", "Pipe")), "PipeBuilder PipeBuilderError -");
        // What a field could have given, too.
        assert_eq!(after(&["Wide", "|wide", "|high"], &["WideBuilder", "with_wide()", "with_high()"], ("Wide", "Deep")), "DeepBuilder - -");
        assert_eq!(after(&["Wide", "|wide", "|high"], &["WideBuilder", "with_wide()", "with_high()"], ("wide", "deep")), "- with_deep() -".replace("()", ""));
        assert_eq!(after(&["Color", "|Iter", "|Red"], &["ColorIter", "is_iter()", "is_red()"], ("Iter", "Loop")), "- is_loop -");
        assert_eq!(after(&["HTTP", "|a"], &["HTTPBuilder@HTTP", "HTTPS", "HTTPSBuilder"], ("HTTP", "Web")), "WebBuilder - -");
        // A macro calls something of its own so, or has the name with more letters.
        assert_eq!(after(&["State", "|a"], &["State", "StateBuilder", "Statement", "Restate", "MyState2"], ("State", "Mode")), "- ModeBuilder - - MyMode2");
        assert_eq!(after(&["greet", "|name"], &["GreetBuilder", "greet_builder", "name()@name"], ("greet", "say_hello")), "SayHelloBuilder say_hello_builder -");
        assert_eq!(after(&["Pool", "|open", "|size"], &["PoolOpenBuilder", "PoolSizeBuilder"], ("open", "start")), "PoolStartBuilder -");
        assert_eq!(after(&["Pool", "|open", "|size"], &["PoolOpenBuilder", "PoolSizeBuilder"], ("Pool", "Tank")), "TankOpenBuilder TankSizeBuilder");
    }

    #[test]
    fn names_that_are_made_of_variants_and_fields() {
        let color = ["Color", "|Red", "|DarkRed", "|HTTPCode"];
        let made = ["is_red()", "is_dark_red()", "is_http_code()", "ColorIter"];
        assert_eq!(after(&color, &made, ("Red", "Blue")), "is_blue - - -");
        assert_eq!(after(&color, &made, ("DarkRed", "HTTPError")), "- is_http_error - -");
        assert_eq!(after(&color, &made, ("HTTPCode", "Red2D")), "- - is_red2_d -");
        assert_eq!(after(&color, &["is_h_t_t_p_code()", "is_red()"], ("HTTPCode", "BigRed")), "is_big_red -");
        // How the macro writes a digit is known from another one.
        assert_eq!(after(&["Kind", "|Utf8", "|Red"], &["is_utf_8()", "is_red()"], ("Red", "V2")), "- is_v_2");
        assert_eq!(after(&["Kind", "|Utf8", "|Red"], &["is_utf8()", "is_red()"], ("Red", "V2")), "- is_v2");
        // The methods have the names of the fields, at the place of the derive.
        assert_eq!(after(&["Plan", "|wide", "|high"], &["wide()", "high()", "new()"], ("wide", "deep")), "deep - -");
        // One field alone gives its name to a method.
        assert_eq!(after(&["Plan", "|wide"], &["with_wide_now()", "PlanWide"], ("wide", "deep")), "with_deep_now -");
        assert_eq!(after(&["Plan", "|with", "|wide"], &["with_wide_now()", "with_with_now()"], ("with", "using")), "- with_using_now");
        assert_eq!(after(&["Failed", "|Open", "|Read"], &["OpenSnafu@Open"], ("Open", "Close")), "CloseSnafu");
        // `snafu` leaves the last word out.
        assert_eq!(after(&["Failed", "|OpenError", "|Read"], &["OpenSnafu@OpenError"], ("OpenError", "CloseError")), "CloseSnafu");
        assert_eq!(after(&["Failed", "|OpenError", "|Read"], &["OpenSnafu@OpenError"], ("OpenError", "Shut")), "ShutSnafu");
        assert_eq!(after(&["Level2Error", "|source"], &["Level2Snafu", "Level3Snafu", "build()"], ("Level2Error", "LastError")), "LastSnafu - -");
        // A variant is nearer than the field of another one.
        assert_eq!(after(&["Kind", "|One", "|Two", "+one", "+two"], &["is_one()", "is_two()"], ("Two", "Six")), "- is_six");
        assert_eq!(after(&["Kind", "|One", "|Two", "+one", "+two"], &["is_one()", "is_two()"], ("two", "six")), "- -");
        assert_eq!(after(&["Trip", "|from", "|to"], &["maybe_to()@to", "to()@to", "from()@from"], ("to", "until")), "maybe_until until -");
        assert_eq!(after(&["!wide", "!high_up"], &["get_wide()", "WidePart", "HighUpPart", "WIDE_MAX"], ("wide", "so_deep")), "get_so_deep SoDeepPart - SO_DEEP_MAX");
        assert_eq!(after(&["!wide", "!high_up"], &["get_high_up()", "HighUpPart"], ("high_up", "low")), "get_low LowPart");
        // The attribute of one field says how its method is called, or has a part of that. The word can be one of the field, too.
        let plan = ["Plan", "|wide", "|set_high", "|low", "!set", "!one", "!PlanMaker"];
        assert_eq!(after(&plan, &["set_set_high()@set+set_high", "one()@one+low", "one_all()@one+low"], ("set_high", "deep")), "set_deep - -");
        assert_eq!(after(&plan, &["set_set_high()@set+set_high", "one()@one+low", "one_all()@one+low"], ("one", "two")), "- two two_all");
        assert_eq!(after(&plan, &["PlanMaker", "PlanMakerError", "PlanIter"], ("Plan", "Trip")), "- - TripIter");
        assert_eq!(after(&plan, &["PlanMaker", "PlanMakerError", "PlanIter"], ("PlanMaker", "Of")), "Of OfError -");
    }

    #[test]
    fn what_a_made_name_has() {
        let has = |name: &str| ["OpenErrorBuilder", "open_error", "OpenSnafu", "Open", "open", "ReOpen"].map(|made| Marks::of(name).are_in(made));
        assert_eq!(has("OpenError"), [true, true, true, true, false, false]);
        assert_eq!(has("Open"), [true, true, true, true, true, true]);
    }
}
