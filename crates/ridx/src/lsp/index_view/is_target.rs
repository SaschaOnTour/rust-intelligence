/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether an item that a name was found to stand for is the one asked about.

use super::byte_of_place;
use super::givers::place_in;
use super::places::Place;
use super::target::{Item, Target};
use super::typed::{name_of, place_of, Same, Uses};
use crate::live::LiveLocation;
use crate::lsp::navigation::declared::is_declared_at;
use crate::lsp::position_converter::{Moved, PositionConverter};
use ridx_format::{raw_names, DefKind, ResolvedDefinition};

impl Uses<'_> {
    /// Whether a line that the index does not have declares something with the name.
    pub fn is_declared_anew(&self) -> bool {
        self.texts.files.values().filter(|moved| moved.has_new(self.name)).any(|moved| {
            let tree = ridx_syntax::parse(&moved.now);
            let places = raw_names::places(&moved.now, self.name).map(|place| place.start);
            let is_new = |at: usize| moved.is_new(place_in(&moved.now, at).0) && is_declared_at(&tree, at);
            places.into_iter().any(is_new)
        })
    }

    pub fn is_target(&self, found: Result<ResolvedDefinition<'_>, LiveLocation>, conv: &mut PositionConverter) -> Same {
        // What implements an item of a trait is found with that.
        let is_member = self.is_kind(&[DefKind::AssocFn, DefKind::AssocConst, DefKind::AssocTy]);
        let is_new = matches!(self.target, Target::New(new) if new.is_of_trait);
        let of_trait = || match &found {
            Err(place) => self.texts.of_trait(place),
            // The index has the implementation, and does not know the item of the trait.
            Ok(def) if is_new => self.texts.of_trait(&self.texts.place_now(def)?),
            Ok(_) => None,
        };
        Same::from(self.is_itself(&found, conv) || is_member && self.is_of_trait() && of_trait().is_some_and(|item| self.is_itself(&item, conv)))
    }

    fn is_itself(&self, found: &Result<ResolvedDefinition<'_>, LiveLocation>, conv: &mut PositionConverter) -> bool {
        match (found, self.target) {
            (Ok(def), Target::Indexed(target, places, items)) => {
                // includeDeclaration can put the shared token of several variants in places.
                // For those the selected items decide, even when the span is the same.
                let by_place = items.is_none() || !matches!(target.kind, DefKind::Variant | DefKind::VariantCtor);
                self.is_item(def, target)
                    || by_place && !places.is_empty() && places.contains(&place_of(def, conv))
                    || items.as_ref().is_some_and(|items| items.has_definition(self.texts.ws, def))
            }
            (Err(place), Target::New(new)) => *place == new.place || new.also.contains(place),
            // A module by another file, or by another line for its file.
            (Err(place), Target::Indexed(target, places, _)) if target.kind == DefKind::Mod => {
                let file = name_of(&place.file);
                let start = self.texts.text_now(&file).map(|text| place_in(&text, byte_of_place(&text, place)));
                start.is_some_and(|start| places.contains(&(file, start)))
            }
            _ => false,
        }
    }

    fn is_item(&self, def: &ResolvedDefinition<'_>, target: &ResolvedDefinition<'_>) -> bool {
        self.texts.ws.is_same_declaration(def, target)
    }

    pub fn is_kind(&self, kinds: &[DefKind]) -> bool {
        match self.target {
            Target::Indexed(target, ..) => kinds.contains(&target.kind),
            Target::New(new) => kinds.contains(&new.kind),
        }
    }

    /// Whether the name declared at `span` of `file`, at the byte `at`, is the one of the target: there, or on the line that its line became.
    pub fn declares(&self, file: &str, moved: &Moved, (span, at): ((Place, Place), usize), conv: &mut PositionConverter) -> Same {
        let is_there = match self.target {
            Target::New(new) => new.is_at(file, moved, span.0),
            Target::Indexed(_, places, _) => places.iter().any(|(of, start)| of == file && moved.line_now(start.0).is_none() && moved.name_now(*start) == Some(span)),
        };
        let declared = || self.texts.declared(file, &moved.now, at).or_else(|| self.texts.declaration(file, at));
        let declared = declared();
        // What an `impl` has for an item of a trait is a use of that.
        let of_trait = declared.as_ref().filter(|_| self.is_of_trait()).and_then(|item| self.texts.ws.find_trait_item_declaration(item.as_ref().ok()?));
        match declared {
            _ if of_trait.is_some_and(|of| self.is_itself(&Ok(of), conv)) => Same::Yes,
            _ if is_there => Same::Declared,
            Some(item) if self.is_itself(&item, conv) => Same::Declared,
            item => item.map_or(Same::No, |item| self.is_target(item, conv)),
        }
    }

    /// Whether the target is a part of `owner`: a field of a struct, a type of a trait.
    pub fn is_part_of(&self, owner: Item<'_>) -> Same {
        let is_owner = |of: &Item<'_>| match (of, &owner) {
            (Ok(of), Ok(owner)) => self.is_item(owner, of),
            (Err(of), Err(owner)) => of == owner,
            _ => false,
        };
        let target = match self.target {
            Target::New(new) => return Same::from(new.of.as_ref().is_some_and(is_owner)),
            Target::Indexed(target, ..) => target,
        };
        // In a function of `List<T>` a struct has the path `List<T>::made::Of`, and its field `List::<T>::made::Of::size`.
        let path = |def: &ResolvedDefinition<'_>| self.texts.ws.full_path(def).replace("::<", "<");
        let of = path(target);
        let of = of.rsplit_once("::").map_or("", |(of, _)| of);
        // Another crate that compiles the file has it by a path of its own.
        let is_by_path = |owner: &ResolvedDefinition<'_>| self.texts.ws.declarations_of(owner).iter().any(|owner| path(owner) == of);
        // A struct that got another name since is new, and the line of the field can be as it was.
        let is_now = || self.texts.place_now(target).or_else(|| self.texts.on_kept_line(target)).and_then(|place| self.texts.new_at(place).of).is_some_and(|of| is_owner(&of));
        Same::from(owner.as_ref().map_or_else(|_| is_now(), is_by_path))
    }
}

impl From<bool> for Same {
    fn from(is_same: bool) -> Self {
        if is_same {
            Same::Yes
        } else {
            Same::No
        }
    }
}
