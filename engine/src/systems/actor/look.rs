//! What a look may change: what its body lets players choose, the choices each offers, derived from
//! the bodies, clothes and paints the content already holds, and the test a look a player asks for
//! must pass.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::appearance::{self, Appearance, BodySize};
use super::body::{BodyDef, BodyId, ChosenByPlayers, SizeRange};
use super::model::ActorModel;
use super::model_editor::LookMessages;
use super::paints::ShownTints;
use super::pieces::PieceId;
use super::rigging;
use super::skeleton::{BodyRegion, LookOptionKey, Swatch, TintName};
use crate::core::content::{Content, RowCheck};
use crate::core::math::{Rgb, Rng};

/// One thing players choose of a look, and where its choices come from.
#[derive(Clone, Debug, PartialEq)]
pub struct LookOption {
    pub key: LookOptionKey,
    pub of: LookOptionOf,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LookOptionOf {
    /// The body: the one the others are based on, or any of those.
    Body,
    /// What is laid over some regions: any piece the body can wear whose covers all fall within
    /// them, or none of them, so what the body has on of itself shows.
    Clothes {
        label: String,
        regions: Vec<BodyRegion>,
    },
    /// The colour one paint lies in: one of its swatches.
    Paint { label: String, paint: TintName },
    /// How many times its own size the body stands.
    Size(SizeRange),
}

impl LookOption {
    /// What players read it as.
    pub fn label<'l>(&'l self, words: &'l LookMessages) -> &'l str {
        match &self.of {
            LookOptionOf::Body => words.body_option(),
            LookOptionOf::Size(_) => words.size_option(),
            LookOptionOf::Clothes { label, .. } | LookOptionOf::Paint { label, .. } => label,
        }
    }
}

/// Where the camera looks while an option is open: at the face, or the whole body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LookFraming {
    Face,
    Body,
}

/// A choice an option offers.
#[derive(Clone, Debug, PartialEq)]
pub enum LookChoice {
    Body(BodyId),
    /// None of the option's pieces, so what the body has on of itself shows.
    Plain,
    Piece(PieceId),
    Swatch(Swatch),
}

/// Which of an option's choices a look holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookPicked {
    Choice(usize),
    /// What no choice is: pieces or a colour of a look made by hand.
    Custom,
}

/// Why a look was refused: the option it breaks, or none when it holds a piece or colour that no
/// option offers at all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LookRefusal {
    pub option: Option<LookOptionKey>,
}

/// The options a look of `body` offers, in order: those it lets players choose, or with none, only
/// the body.
pub fn offered(body: &BodyDef) -> Vec<LookOption> {
    let chosen = if body.players_choose.is_empty() {
        &[ChosenByPlayers::Body][..]
    } else {
        &body.players_choose
    };
    chosen
        .iter()
        .filter_map(|chosen| {
            let of = match chosen {
                ChosenByPlayers::Body => LookOptionOf::Body,
                ChosenByPlayers::Size(range) => LookOptionOf::Size(*range),
                ChosenByPlayers::Clothes(group) => {
                    let group = body.wardrobe.get(group)?;
                    LookOptionOf::Clothes {
                        label: group.label.clone(),
                        regions: group.covers.clone(),
                    }
                }
                ChosenByPlayers::Paint(paint) => LookOptionOf::Paint {
                    label: body.paints.get(paint)?.label.clone(),
                    paint: paint.clone(),
                },
            };
            Some(LookOption {
                key: chosen.key(),
                of,
            })
        })
        .collect()
}

/// The options offered of the body `look` is of.
pub fn offered_for(content: &Content, look: &Appearance) -> Vec<LookOption> {
    offered(look.body.get(content))
}

/// The choices `option` offers a look standing in `look`'s body, in order: the plain choice first
/// where there is one.
pub fn choices(content: &Content, option: &LookOption, look: &Appearance) -> Vec<LookChoice> {
    match &option.of {
        LookOptionOf::Body => family(content, look.body)
            .into_iter()
            .map(LookChoice::Body)
            .collect(),
        LookOptionOf::Clothes { regions, .. } => {
            let within = |covers: &[BodyRegion]| {
                !covers.is_empty() && covers.iter().all(|region| regions.contains(region))
            };
            let wardrobe = ActorModel::get(content, look.body).wardrobe().into_iter();
            let pieces = wardrobe
                .filter(|(_, piece)| within(&piece.covers))
                .map(|(id, _)| LookChoice::Piece(id));
            std::iter::once(LookChoice::Plain).chain(pieces).collect()
        }
        LookOptionOf::Paint { paint, .. } => {
            let paint = look.body.get(content).paints.get(paint);
            paint.map_or_else(Vec::new, |paint| {
                let swatches = paint.swatches.iter().cloned();
                swatches.map(LookChoice::Swatch).collect()
            })
        }
        LookOptionOf::Size(_) => Vec::new(),
    }
}

/// The choice of `option` that `look` holds.
pub fn picked(content: &Content, option: &LookOption, look: &Appearance) -> LookPicked {
    let offered = choices(content, option, look);
    let found = match &option.of {
        LookOptionOf::Body => offered
            .iter()
            .position(|choice| *choice == LookChoice::Body(look.body)),
        LookOptionOf::Clothes { regions, .. } => {
            match own_pieces(content, look, regions).as_slice() {
                [] => Some(0),
                [only] => offered
                    .iter()
                    .position(|choice| *choice == LookChoice::Piece(*only)),
                _ => None,
            }
        }
        LookOptionOf::Paint { paint, .. } => {
            let painted = painted(content, look, paint);
            offered.iter().position(|choice| {
                matches!(choice, LookChoice::Swatch(swatch) if Some(swatch.colour) == painted)
            })
        }
        LookOptionOf::Size(_) => Some(0),
    };
    found.map_or(LookPicked::Custom, LookPicked::Choice)
}

/// `look` with `choice` of `option`, and the options a change of body sent back to their plain
/// choice because the new body can't wear what they held.
pub fn with_choice(
    content: &Content,
    option: &LookOption,
    look: &Appearance,
    choice: &LookChoice,
) -> (Appearance, Vec<LookOptionKey>) {
    let mut changed = look.clone();
    match (&option.of, choice) {
        (_, LookChoice::Body(body)) => return with_body(content, look, *body),
        (LookOptionOf::Clothes { regions, .. }, LookChoice::Plain) => {
            let taken = own_pieces(content, look, regions);
            changed.pieces.retain(|piece| !taken.contains(piece));
        }
        (LookOptionOf::Clothes { regions, .. }, LookChoice::Piece(piece)) => {
            let taken = own_pieces(content, look, regions);
            changed.pieces.retain(|laid| !taken.contains(laid));
            changed.pieces.push(*piece);
        }
        (LookOptionOf::Paint { paint, .. }, LookChoice::Swatch(swatch)) => {
            changed.colours.0.insert(paint.clone(), swatch.colour);
        }
        _ => {}
    }
    (changed, Vec::new())
}

/// `look` standing in `body` instead: every option keeps what it holds where the new body can wear
/// it, and goes back to its plain choice where it can't. The options that went back come with it.
pub fn with_body(
    content: &Content,
    look: &Appearance,
    body: BodyId,
) -> (Appearance, Vec<LookOptionKey>) {
    let mut changed = Appearance {
        body,
        ..look.clone()
    };
    let model = ActorModel::get(content, body);
    let mut went_back = Vec::new();
    for option in offered_for(content, &changed) {
        let LookOptionOf::Clothes { regions, .. } = &option.of else {
            continue;
        };
        let held = own_pieces(content, look, regions);
        if held.iter().any(|piece| model.piece(*piece).is_none()) {
            changed.pieces.retain(|piece| !held.contains(piece));
            went_back.push(option.key.clone());
        }
    }
    (changed, went_back)
}

/// `look` with every option but those `locked` drawn anew from `rng`: the body first, then every
/// other option from what that body can wear.
pub fn randomized(
    content: &Content,
    look: &Appearance,
    locked: &[LookOptionKey],
    rng: &mut Rng,
) -> Appearance {
    let options = offered_for(content, look);
    let unlocked = |option: &&LookOption| !locked.contains(&option.key);
    let (bodies, others): (Vec<_>, Vec<_>) = options
        .iter()
        .filter(unlocked)
        .partition(|option| option.of == LookOptionOf::Body);
    let mut drawn = look.clone();
    for option in bodies.into_iter().chain(others) {
        if let LookOptionOf::Size(SizeRange { from, to }) = option.of {
            drawn.size = BodySize(from.0 + (to.0 - from.0) * rng.rand_float());
            continue;
        }
        if let Some(choice) = rng.choose(&choices(content, option, &drawn)).cloned() {
            drawn = with_choice(content, option, &drawn, &choice).0;
        }
    }
    drawn
}

/// Where the camera looks while `option` is open on `look`: at the face for what lies on the
/// regions a portrait of the body shows alone, and for a paint that every piece of the look showing
/// it lies on (a piece a portrait shows covers any of those regions); at the whole body otherwise.
pub fn framing(content: &Content, look: &Appearance, option: &LookOption) -> LookFraming {
    let model = ActorModel::get(content, look.body);
    let portrait = look.body.get(content).shown_in_portrait();
    let face = match &option.of {
        LookOptionOf::Clothes { regions, .. } => {
            !regions.is_empty() && regions.iter().all(|region| portrait.contains(region))
        }
        LookOptionOf::Paint { paint, .. } => {
            let showing: Vec<PieceId> = appearance::look(content, look, &BTreeMap::new())
                .pieces
                .into_iter()
                .map(|laid| laid.piece)
                .filter(|piece| ShownTints::of(content, *piece).contains(paint))
                .collect();
            let shown = |piece: &PieceId| {
                let worn = model.piece(*piece);
                worn.is_some_and(|worn| worn.covers_any(&portrait))
            };
            !showing.is_empty() && showing.iter().all(shown)
        }
        LookOptionOf::Body | LookOptionOf::Size(_) => false,
    };
    if face {
        LookFraming::Face
    } else {
        LookFraming::Body
    }
}

/// Whether a player may hold `look`: every piece it lays is a choice of exactly one option, no
/// option holds more than one, every colour it paints is a swatch an option offers, and its size
/// lies in the range its body offers, or is the body's own where that offers none.
pub fn check(content: &Content, look: &Appearance) -> Result<(), LookRefusal> {
    let options = offered_for(content, look);
    let refused = |option: &LookOption| LookRefusal {
        option: Some(option.key.clone()),
    };
    let mut claimed: BTreeSet<PieceId> = BTreeSet::new();
    for option in &options {
        match &option.of {
            LookOptionOf::Clothes { regions, .. } => {
                let own = own_pieces(content, look, regions);
                if own.len() > 1 || picked(content, option, look) == LookPicked::Custom {
                    return Err(refused(option));
                }
                claimed.extend(own);
            }
            LookOptionOf::Paint { paint, .. } => {
                if look.colours.0.contains_key(paint)
                    && picked(content, option, look) == LookPicked::Custom
                {
                    return Err(refused(option));
                }
            }
            LookOptionOf::Size(SizeRange { from, to }) => {
                if !(*from..=*to).contains(&look.size) {
                    return Err(refused(option));
                }
            }
            LookOptionOf::Body => {}
        }
    }
    let unoffered_piece = look.pieces.iter().any(|piece| !claimed.contains(piece));
    let unoffered_paint = look.colours.0.keys().any(|colour| {
        !options.iter().any(
            |option| matches!(&option.of, LookOptionOf::Paint { paint, .. } if paint == colour),
        )
    });
    let sized = |option: &LookOption| matches!(option.of, LookOptionOf::Size(_));
    let unoffered_size = !look.size.is_own() && !options.iter().any(sized);
    if unoffered_piece || unoffered_paint || unoffered_size {
        Err(LookRefusal { option: None })
    } else {
        Ok(())
    }
}

/// Whether `after` differs from `before` only in the options `opens` names, every option when it
/// names none.
pub fn changes_only(
    content: &Content,
    before: &Appearance,
    after: &Appearance,
    opens: &[LookOptionKey],
) -> Result<(), LookRefusal> {
    if opens.is_empty() {
        return Ok(());
    }
    for option in offered_for(content, before) {
        if opens.contains(&option.key) {
            continue;
        }
        let same = match &option.of {
            LookOptionOf::Body => before.body == after.body,
            LookOptionOf::Clothes { regions, .. } => {
                let pieces = |look: &Appearance| -> BTreeSet<PieceId> {
                    own_pieces(content, look, regions).into_iter().collect()
                };
                pieces(before) == pieces(after)
            }
            LookOptionOf::Paint { paint, .. } => {
                before.colours.0.get(paint) == after.colours.0.get(paint)
            }
            LookOptionOf::Size(_) => before.size == after.size,
        };
        if !same {
            return Err(LookRefusal {
                option: Some(option.key),
            });
        }
    }
    Ok(())
}

/// The rules what players choose of a body follows that its schema can't state.
pub(crate) fn check_options(body: &BodyDef, cx: &mut RowCheck) {
    let mut keys: BTreeSet<LookOptionKey> = BTreeSet::new();
    let mut regions: BTreeMap<&BodyRegion, &str> = BTreeMap::new();
    for (index, chosen) in body.players_choose.iter().enumerate() {
        let at = format!("/players_choose/{index}");
        let key = chosen.key();
        if !keys.insert(key.clone()) {
            cx.error(
                at.clone(),
                "choice twice",
                format!("players choose {key} twice"),
                "each thing to choose once, by a name of its own",
            );
            continue;
        }
        match chosen {
            ChosenByPlayers::Body => {}
            ChosenByPlayers::Size(SizeRange { from, to }) => {
                if from.0 <= 0.0 || from > to {
                    cx.error(
                        format!("{at}/size/from"),
                        "no sizes",
                        format!("from {} to {}", from.0, to.0),
                        "a size above 0, and no larger than the largest",
                    );
                }
            }
            ChosenByPlayers::Clothes(group) => {
                let at = format!("{at}/clothes");
                let Some(of) = body.wardrobe.get(group) else {
                    let groups = body.wardrobe.keys();
                    cx.problem(at, rigging::unknown("group", group.as_str(), groups));
                    continue;
                };
                let called = shown(&of.label, group.as_str());
                if of.covers.is_empty() {
                    cx.error(
                        at.clone(),
                        "no regions",
                        format!("{called} covers nothing"),
                        "clothes that cover a part of the body",
                    );
                }
                let shared = of
                    .covers
                    .iter()
                    .find_map(|region| Some((region, *regions.get(region)?)));
                if let Some((region, other)) = shared {
                    cx.error(
                        at,
                        "region of two choices",
                        format!("{other} and {called} both cover {region}"),
                        "each part of the body changed by one choice",
                    );
                }
                for region in &of.covers {
                    regions.entry(region).or_insert(called);
                }
            }
            ChosenByPlayers::Paint(paint) => {
                let at = format!("{at}/paint");
                match body.paints.get(paint) {
                    None => cx.problem(
                        at,
                        rigging::unknown("paint", paint.as_str(), body.paints.keys()),
                    ),
                    Some(of) if of.swatches.is_empty() => cx.error(
                        at,
                        "paint without swatches",
                        format!(
                            "{} has no swatches to choose from",
                            shown(&of.label, paint.as_str())
                        ),
                        "a paint with colours to choose from",
                    ),
                    Some(_) => {}
                }
            }
        }
    }
}

/// `body`'s kin, in the order of their ids: the one the others are based on, and those.
pub fn family(content: &Content, body: BodyId) -> Vec<BodyId> {
    let bodies = content.table::<BodyDef>();
    let base = bodies.based_on(body).unwrap_or(body);
    bodies
        .ids()
        .filter(|&id| id == base || bodies.based_on(id) == Some(base))
        .collect()
}

/// Whether `one` and `other` are of one family, so a look of one can be changed to the other.
pub fn kin(content: &Content, one: BodyId, other: BodyId) -> bool {
    let bodies = content.table::<BodyDef>();
    let base = |body| bodies.based_on(body).unwrap_or(body);
    base(one) == base(other)
}

fn shown<'l>(label: &'l str, key: &'l str) -> &'l str {
    if label.is_empty() { key } else { label }
}

/// The pieces `look` lays over any of `regions`.
fn own_pieces(content: &Content, look: &Appearance, regions: &[BodyRegion]) -> Vec<PieceId> {
    let model = ActorModel::get(content, look.body);
    let over = |piece: &PieceId| {
        let worn = model.piece(*piece);
        worn.is_some_and(|worn| worn.covers_any(regions))
    };
    look.pieces.iter().copied().filter(over).collect()
}

/// The colour `look` paints `paint` in: its own, or the body's.
fn painted(content: &Content, look: &Appearance, paint: &TintName) -> Option<Rgb> {
    let own = look.colours.0.get(paint).copied();
    own.or_else(|| Some(look.body.get(content).paints.get(paint)?.colour))
}
