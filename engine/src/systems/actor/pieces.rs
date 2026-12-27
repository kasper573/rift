//! Every piece of every body's wardrobe, each by an id of its own for as long as the game runs, and
//! by its identity in what is saved.

use std::collections::{BTreeMap, HashMap};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::body::{BodyDef, BodyId};
use super::skeleton::{PieceGroupKey, PieceKey};
use crate::core::content::{BuiltOfRows, Content, pieces_of};

/// A piece of a body's wardrobe, valid only within the content it was found in. What a client sends may
/// name any number, so one is looked up, never taken to be there.
#[derive(
    JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(transparent)]
pub struct PieceId(u32);

impl PieceId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Every piece there is, in the order of their identities, which no renaming changes.
#[derive(Default)]
pub struct Pieces {
    all: Vec<PieceEntry>,
    by_key: HashMap<(BodyId, PieceKey), PieceId>,
    by_identity: HashMap<String, PieceId>,
}

/// A piece and the body it was made for.
#[derive(Clone, Debug, PartialEq)]
pub struct PieceEntry {
    /// What saves name it by.
    pub identity: String,
    pub body: BodyId,
    pub group: PieceGroupKey,
    pub key: PieceKey,
}

impl BuiltOfRows for Pieces {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(self.all.iter().enumerate())
    }
}

impl Pieces {
    /// Every piece of `bodies`, each with the body it is based on. A piece a body has from its base
    /// is its base's.
    pub fn of_bodies<'b>(
        content: &Content,
        bodies: impl IntoIterator<Item = (BodyId, &'b BodyDef, Option<&'b BodyDef>)>,
    ) -> Pieces {
        let mut all: Vec<PieceEntry> = Vec::new();
        for (id, body, base) in bodies {
            let of_base = |key: &PieceKey| {
                base.is_some_and(|base| base.pieces().any(|(_, known, _)| known == key))
            };
            for (group, key, piece) in body.pieces().filter(|(_, key, _)| !of_base(key)) {
                let own = || format!("{}#{key}", id.identity(content));
                all.push(PieceEntry {
                    identity: piece.id.clone().unwrap_or_else(own),
                    body: id,
                    group: group.clone(),
                    key: key.clone(),
                });
            }
        }
        all.sort_by(|a, b| a.identity.as_bytes().cmp(b.identity.as_bytes()));
        let ids = || (0..).map(PieceId);
        Pieces {
            by_key: ids()
                .zip(&all)
                .map(|(id, piece)| ((piece.body, piece.key.clone()), id))
                .collect(),
            by_identity: ids()
                .zip(&all)
                .map(|(id, piece)| (piece.identity.clone(), id))
                .collect(),
            all,
        }
    }

    pub fn get(&self, piece: PieceId) -> Option<&PieceEntry> {
        self.all.get(piece.index())
    }

    pub fn iter(&self) -> impl Iterator<Item = (PieceId, &PieceEntry)> {
        (0..).map(PieceId).zip(&self.all)
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The piece `body` knows as `key`: its own, or its base's.
    pub fn of(&self, content: &Content, body: BodyId, key: &PieceKey) -> Option<PieceId> {
        let named = |body: BodyId| self.by_key.get(&(body, key.clone())).copied();
        named(body).or_else(|| named(content.table::<BodyDef>().based_on(body)?))
    }

    /// The piece saves name by `identity`.
    pub fn identified(&self, identity: &str) -> Option<PieceId> {
        self.by_identity.get(identity).copied()
    }

    /// What `piece` is called where it is told of: its key.
    pub fn name(&self, piece: PieceId) -> &str {
        self.get(piece)
            .map_or("a piece there is not", |entry| entry.key.as_str())
    }
}
