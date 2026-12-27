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
use super::target::{New, Target};
use super::typed::{name_of, place_of, Same, Uses};
use crate::live::LiveLocation;
use crate::lsp::position_converter::{Moved, PositionConverter};
use ridx_format::{DefKind, ResolvedDefinition};

impl Uses<'_> {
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
                self.is_item(def, target)
                    || !places.is_empty() && places.contains(&place_of(def, conv))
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
        // `Point(1, 2)` names the struct too.
        let kind = |def: &ResolvedDefinition<'_>| match def.kind {
            DefKind::StructCtor => DefKind::Struct,
            DefKind::VariantCtor => DefKind::Variant,
            kind => kind,
        };
        kind(def) == kind(target) && self.texts.ws.full_path(def) == self.texts.ws.full_path(target)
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
    pub fn is_part_of(&self, owner: Result<ResolvedDefinition<'_>, LiveLocation>) -> Same {
        let (target, owner) = match (self.target, owner) {
            (Target::Indexed(target, ..), Ok(owner)) => (target, owner),
            (Target::New(New { of: Some(Ok(of)), .. }), Ok(owner)) => return Same::from(self.is_item(&owner, of)),
            (Target::New(New { of: Some(Err(of)), .. }), Err(owner)) => return Same::from(owner == *of),
            _ => return Same::No,
        };
        // In a function of `List<T>` a struct has the path `List<T>::made::Of`, and its field `List::<T>::made::Of::size`.
        let path = |def: &ResolvedDefinition<'_>| self.texts.ws.full_path(def).replace("::<", "<");
        Same::from(path(target).rsplit_once("::").is_some_and(|(of, _)| of == path(&owner)))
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
