/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! How macros write a name in those that they make of it: `dark_blue` in `is_dark_blue` for `DarkBlue`, `HighUp` in `HighUpPart` for `high_up`.

/// Where a word starts in a name, beside behind a `_`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Split {
    /// At a capital letter behind a small one, and at the last capital letter in front of a small one: `HTTP Code2 D`, as the crate `heck` has it.
    Words,
    /// Between a letter and a digit as well: `HTTP Code 2 D`.
    Digits,
    /// At each capital letter: `H T T P Code2 D`.
    Capitals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Snake,
    Shouty,
    Camel,
    Flat,
}

/// A way to write a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Form(Option<(Case, Split)>);

impl Form {
    /// As it is.
    pub const SAME: Self = Self(None);

    /// All of them, the ones first that are met most.
    pub fn all() -> impl Iterator<Item = Self> {
        let splits = [Split::Words, Split::Digits, Split::Capitals].into_iter();
        let of_split = |split| [Case::Snake, Case::Camel, Case::Shouty, Case::Flat].map(|case| Self(Some((case, split))));
        std::iter::once(Self::SAME).chain(splits.flat_map(of_split))
    }

    /// `name` in this form.
    pub fn of(self, name: &str) -> String {
        let Some((case, split)) = self.0 else { return name.to_string() };
        let words = words_of(name, split).into_iter().map(|word| match case {
            Case::Snake | Case::Flat => word.to_lowercase(),
            Case::Shouty => word.to_uppercase(),
            Case::Camel => {
                let mut letters = word.chars();
                letters.next().map_or(String::new(), |first| first.to_uppercase().collect::<String>() + &letters.as_str().to_lowercase())
            }
        });
        words.collect::<Vec<_>>().join(if matches!(case, Case::Snake | Case::Shouty) { "_" } else { "" })
    }
}

fn words_of(name: &str, split: Split) -> Vec<String> {
    let mut words = Vec::new();
    for part in name.split('_').filter(|part| !part.is_empty()) {
        let letters: Vec<char> = part.chars().collect();
        let mut word = String::new();
        // Whether the last letter was a small one, and whether it was a capital. A digit is what the letter in front of it is.
        let (mut is_small, mut is_capital) = (false, false);
        for (at, &letter) in letters.iter().enumerate() {
            let before = at.checked_sub(1).map(|before| letters[before]);
            let is_last_capital = is_capital && letters.get(at + 1).is_some_and(|next| next.is_lowercase());
            let is_number = |letter: char| letter.is_ascii_digit();
            let starts = match split {
                Split::Capitals => letter.is_uppercase(),
                Split::Digits if before.is_some_and(|before| is_number(before) != is_number(letter)) => true,
                Split::Words | Split::Digits => letter.is_uppercase() && (is_small || is_last_capital),
            };
            if starts && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            word.push(letter);
            if letter.is_alphabetic() {
                (is_small, is_capital) = (!letter.is_uppercase(), letter.is_uppercase());
            }
        }
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_in_the_forms_that_macros_write() {
        let of = |case, split, name: &str| Form(Some((case, split))).of(name);
        for (name, snake, camel) in [
            ("DarkBlue", "dark_blue", "DarkBlue"),
            ("high_up", "high_up", "HighUp"),
            ("HTTPServer", "http_server", "HttpServer"),
            ("parseHTTP", "parse_http", "ParseHttp"),
            ("HTTP2Server", "http2_server", "Http2Server"),
            ("Color2D", "color2_d", "Color2D"),
            ("A", "a", "A"),
            ("LIMIT_MAX", "limit_max", "LimitMax"),
            ("_kept", "kept", "Kept"),
            ("ВидА", "вид_а", "ВидА"),
        ] {
            assert_eq!((of(Case::Snake, Split::Words, name), of(Case::Camel, Split::Words, name)), (snake.to_string(), camel.to_string()), "{name}");
        }
        assert_eq!([of(Case::Snake, Split::Digits, "Color2D"), of(Case::Snake, Split::Capitals, "HTTPCode")], ["color_2_d", "h_t_t_p_code"]);
        assert_eq!([of(Case::Shouty, Split::Words, "high_up"), of(Case::Flat, Split::Words, "DarkBlue")], ["HIGH_UP", "darkblue"]);
        assert_eq!((Form::SAME.of("r_Any"), Form::all().count()), ("r_Any".to_string(), 13));
    }
}
