//! A look as a file states it: which body, what it wears, in which colours and how large, on its
//! own or over a look several share.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::appearance::{self, Appearance, BodySize};
use super::body::BodyId;
use super::model::ActorModel;
use super::pieces::Pieces;
use super::skeleton::{Colours, PieceKey};
use crate::core::content::{
    Content, ContentFile, ContentId, FileShape, Loading, NamedContent, RowCheck, SchemaMark,
    laid_as_value,
};

pub type LookId = ContentId<LookRow>;

/// What somebody looks like.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[schemars(transform = laid_as_value)]
#[schemars(transform = SchemaMark::EitherOf.with(serde_json::json!(["body", "based_on"])))]
#[serde(deny_unknown_fields)]
pub struct LookDef {
    /// The shared look this one holds what differs from.
    #[schemars(transform = SchemaMark::Blank.with("a look of its own"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<LookId>,
    /// The body.
    #[schemars(transform = SchemaMark::Blank.with("the shared look's"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<BodyId>,
    /// The pieces laid over those the body has on of itself.
    #[schemars(transform = SchemaMark::Blank.with("the shared look's, or only what the body itself wears"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wears: Option<Vec<PieceKey>>,
    /// The colours it is painted in, where they are not the body's own.
    #[schemars(transform = SchemaMark::Blank.with("the shared look's, or the body's own"))]
    #[schemars(extend("default" = Colours::default()))]
    #[serde(default, skip_serializing_if = "Colours::is_empty")]
    pub colours: Colours,
    /// How many times its body's own size it stands.
    #[schemars(transform = SchemaMark::Blank.with("the shared look's, or the body's own size"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<BodySize>,
}

/// A look several can share.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookRow {
    /// What designers call it.
    pub name: String,
    /// The look itself.
    pub look: LookDef,
}

impl LookDef {
    /// The look of `body` as it is.
    pub fn of(body: BodyId) -> LookDef {
        LookDef {
            body: Some(body),
            ..LookDef::default()
        }
    }

    /// The look `appearance` is, each piece by its key.
    pub fn of_appearance(content: &Content, appearance: &Appearance) -> LookDef {
        let pieces = content.built::<Pieces>();
        let wears: Vec<PieceKey> = appearance
            .pieces
            .iter()
            .filter_map(|&piece| Some(pieces.get(piece)?.key.clone()))
            .collect();
        LookDef {
            based_on: None,
            body: Some(appearance.body),
            wears: (!wears.is_empty()).then_some(wears),
            colours: appearance.colours.clone(),
            size: (!appearance.size.is_own()).then_some(appearance.size),
        }
    }

    /// This look, which says all of itself, saying only what differs from the shared look
    /// `shared`, which is `over`.
    pub fn differing(self, shared: LookId, over: &LaidLook) -> LookDef {
        let wears = self.wears.unwrap_or_default();
        let size = self.size.unwrap_or_default();
        let colours = self.colours.0.into_iter();
        let colours = colours.filter(|(paint, colour)| over.colours.0.get(paint) != Some(colour));
        LookDef {
            based_on: Some(shared),
            body: self.body.filter(|body| *body != over.body),
            wears: (wears != over.wears).then_some(wears),
            colours: Colours(colours.collect()),
            size: (size != over.size.unwrap_or_default()).then_some(size),
        }
    }

    /// The look laid over the shared one it is based on: nothing where it names no body and
    /// neither does that.
    pub fn laid(&self, content: &Content) -> Option<LaidLook> {
        let table = content.table::<LookRow>();
        let shared = self.based_on.and_then(|look| table.get(look));
        self.over(shared.map(|row| &row.look))
    }

    /// The look laid over `shared`, the one it is based on.
    pub fn over(&self, shared: Option<&LookDef>) -> Option<LaidLook> {
        let body = self.body.or(shared.and_then(|shared| shared.body))?;
        let wears = self
            .wears
            .as_ref()
            .or(shared.and_then(|shared| shared.wears.as_ref()));
        Some(LaidLook {
            body,
            wears: wears.cloned().unwrap_or_default(),
            colours: match shared {
                Some(shared) => self.colours.over(&shared.colours),
                None => self.colours.clone(),
            },
            size: self.size.or(shared.and_then(|shared| shared.size)),
        })
    }

    /// The look as somebody has it: only for a look the loader passed.
    pub fn resolve(&self, content: &Content) -> Appearance {
        let laid = self.laid(content).expect("a look of a body");
        let pieces = content.built::<Pieces>();
        Appearance {
            body: laid.body,
            pieces: laid
                .wears
                .iter()
                .filter_map(|key| pieces.of(content, laid.body, key))
                .collect(),
            colours: laid.colours,
            size: laid.size.unwrap_or_default(),
        }
    }

    /// Whatever keeps the look, stated at `at`, from being somebody's.
    pub fn check(&self, content: &Content, at: &str, cx: &mut RowCheck) {
        if let Some(size) = self.size.filter(|size| size.0 <= 0.0) {
            cx.error(
                format!("{at}/size"),
                "out of range",
                size.0,
                "a size above 0",
            );
        }
        let Some(laid) = self.laid(content) else {
            if self.based_on.is_none() {
                cx.gap(
                    format!("{at}/body"),
                    "a look of no body",
                    "a body, or a shared look",
                );
            }
            return;
        };
        if ActorModel::loaded(content, laid.body).is_none() {
            return;
        }
        let stated = self.wears.as_deref().unwrap_or_default();
        let of_shared = self.wears.is_none() && self.body.is_some();
        let wears = if of_shared { &laid.wears } else { stated };
        appearance::check_wears(content, laid.body, wears, &format!("{at}/wears"), cx);
        let colours = if self.body.is_some() {
            &laid.colours
        } else {
            &self.colours
        };
        appearance::check_colours(content, laid.body, colours, &format!("{at}/colours"), cx);
    }
}

/// A look with nothing left to a shared one.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidLook {
    pub body: BodyId,
    pub wears: Vec<PieceKey>,
    pub colours: Colours,
    /// None where nothing says a size.
    pub size: Option<BodySize>,
}

impl ContentFile for LookRow {
    const TABLE: &'static str = "looks";
    const ONE: &'static str = "look";
    const SHAPE: FileShape = FileShape::Row;

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 64);
        if self.look.based_on.is_some() {
            cx.error(
                "/look/based_on",
                "shared look based on another",
                "a shared look based on a shared look",
                "a look of its own, since a shared look can't be based on another",
            );
        } else if self.look.body.is_none() {
            cx.gap("/look/body", format!("{} has no body", self.name), "a body");
        }
    }
}

impl NamedContent for LookRow {
    const READ: bool = false;

    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// Every shared look is one its body can wear.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, row) in loading.rows::<LookRow>(&content) {
        let mut check = RowCheck::default();
        if row.look.based_on.is_none() {
            row.look.check(&content, "/look", &mut check);
        }
        loading.row_errors(id, check);
    }
}
