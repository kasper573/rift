//! What a look made on a skeleton may change: the skeleton's look options, the choices each offers,
//! derived from the models, parts and tints the content already holds, and the test a look a player
//! asks for must pass.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::appearance::{self, Appearance, BodySize};
use super::material::ShownTints;
use super::model::{ModelDef, ModelId};
use super::part::{ModelPartDef, ModelPartId};
use super::skeleton::{
    BodyRegion, BuildName, LookOptionKey, SkeletonDef, SkeletonId, Swatch, TintName,
};
use crate::core::content::{Content, RowCheck, SchemaMark};
use crate::core::math::{Rgb, Rng};

/// One thing a look made on a skeleton may change, and where its choices come from.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LookOption {
    /// The body: one of the models made on the skeleton.
    Model {
        /// What a saved look calls the choice.
        key: LookOptionKey,
        /// What players see the choice called.
        #[schemars(transform = SchemaMark::Words.with(true))]
        label: String,
    },
    /// What is laid over some regions: one of the skeleton's parts whose covers all fall within
    /// them, or none of them, so the model's own show.
    Parts {
        /// What a saved look calls the choice.
        key: LookOptionKey,
        /// What players see the choice called.
        #[schemars(transform = SchemaMark::Words.with(true))]
        label: String,
        /// The regions of the body the choice changes.
        #[schemars(transform = SchemaMark::Unordered.with(true))]
        regions: Vec<BodyRegion>,
    },
    /// The colour one tint is painted in: one of its swatches.
    Tint {
        /// What a saved look calls the choice.
        key: LookOptionKey,
        /// What players see the choice called.
        #[schemars(transform = SchemaMark::Words.with(true))]
        label: String,
        /// The tint the choice paints.
        tint: TintName,
    },
    /// How many times its model's size the body stands.
    Size {
        /// What a saved look calls the choice.
        key: LookOptionKey,
        /// What players see the choice called.
        #[schemars(transform = SchemaMark::Words.with(true))]
        label: String,
        least: BodySize,
        most: BodySize,
    },
}

impl LookOption {
    pub fn key(&self) -> &LookOptionKey {
        match self {
            LookOption::Model { key, .. }
            | LookOption::Parts { key, .. }
            | LookOption::Tint { key, .. }
            | LookOption::Size { key, .. } => key,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            LookOption::Model { label, .. }
            | LookOption::Parts { label, .. }
            | LookOption::Tint { label, .. }
            | LookOption::Size { label, .. } => label,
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
    Model(ModelId),
    /// None of the option's parts, so the model's own show.
    Plain,
    Part(ModelPartId),
    Swatch(Swatch),
}

/// Which of an option's choices a look holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookPicked {
    Choice(usize),
    /// What no choice is: parts or a colour of a look made by hand.
    Custom,
}

/// Why a look was refused: the option it breaks, or none when it holds a part or colour that no
/// option offers at all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LookRefusal {
    pub option: Option<LookOptionKey>,
}

/// The options a look on `skeleton` offers, in order: its own, or with none, only its models.
pub fn offered(skeleton: &SkeletonDef) -> Vec<LookOption> {
    if skeleton.look.is_empty() {
        vec![LookOption::Model {
            key: LookOptionKey::new("body"),
            label: String::new(),
        }]
    } else {
        skeleton.look.clone()
    }
}

/// The options offered on the skeleton `look` is made on.
pub fn offered_for(content: &Content, look: &Appearance) -> Vec<LookOption> {
    offered(skeleton_of(content, look).get(content))
}

/// The choices `option` offers a look standing in `look`'s body, in order: the plain choice first
/// where there is one.
pub fn choices(content: &Content, option: &LookOption, look: &Appearance) -> Vec<LookChoice> {
    let skeleton = skeleton_of(content, look);
    match option {
        LookOption::Model { .. } => models_of(content, skeleton)
            .into_iter()
            .map(LookChoice::Model)
            .collect(),
        LookOption::Parts { regions, .. } => {
            let build = build_of(content, look.model);
            std::iter::once(LookChoice::Plain)
                .chain(
                    parts_within(content, skeleton, regions)
                        .filter(|(_, part)| part.draws_on(build))
                        .map(|(id, _)| LookChoice::Part(id)),
                )
                .collect()
        }
        LookOption::Tint { tint, .. } => skeleton
            .get(content)
            .tints
            .iter()
            .find(|offered| &offered.name == tint)
            .map_or_else(Vec::new, |tint| {
                tint.swatches
                    .iter()
                    .cloned()
                    .map(LookChoice::Swatch)
                    .collect()
            }),
        LookOption::Size { .. } => Vec::new(),
    }
}

/// The choice of `option` that `look` holds.
pub fn picked(content: &Content, option: &LookOption, look: &Appearance) -> LookPicked {
    let offered = choices(content, option, look);
    let found = match option {
        LookOption::Model { .. } => offered
            .iter()
            .position(|choice| *choice == LookChoice::Model(look.model)),
        LookOption::Parts { regions, .. } => match own_parts(content, look, regions).as_slice() {
            [] => Some(0),
            [only] => offered
                .iter()
                .position(|choice| *choice == LookChoice::Part(*only)),
            _ => None,
        },
        LookOption::Tint { tint, .. } => {
            let painted = painted(content, look, tint);
            offered.iter().position(|choice| {
                matches!(choice, LookChoice::Swatch(swatch) if Some(swatch.colour) == painted)
            })
        }
        LookOption::Size { .. } => Some(0),
    };
    found.map_or(LookPicked::Custom, LookPicked::Choice)
}

/// `look` with `choice` of `option`, and the options a change of body sent back to their plain
/// choice because what they held has no mesh for the new body.
pub fn with_choice(
    content: &Content,
    option: &LookOption,
    look: &Appearance,
    choice: &LookChoice,
) -> (Appearance, Vec<LookOptionKey>) {
    let mut changed = look.clone();
    match (option, choice) {
        (_, LookChoice::Model(model)) => return with_body(content, look, *model),
        (LookOption::Parts { regions, .. }, LookChoice::Plain) => {
            changed
                .parts
                .retain(|part| !covers_any(content, *part, regions));
        }
        (LookOption::Parts { regions, .. }, LookChoice::Part(part)) => {
            changed
                .parts
                .retain(|laid| !covers_any(content, *laid, regions));
            changed.parts.push(*part);
        }
        (LookOption::Tint { tint, .. }, LookChoice::Swatch(swatch)) => {
            changed.colours.0.insert(tint.clone(), swatch.colour);
        }
        _ => {}
    }
    (changed, Vec::new())
}

/// `look` standing in `model` instead: every option keeps what it holds where that still draws on
/// the new body, and goes back to its plain choice where it doesn't. The options that went back come
/// with it.
pub fn with_body(
    content: &Content,
    look: &Appearance,
    model: ModelId,
) -> (Appearance, Vec<LookOptionKey>) {
    let mut changed = Appearance {
        model,
        ..look.clone()
    };
    let build = build_of(content, model);
    let mut went_back = Vec::new();
    for option in offered_for(content, &changed) {
        let LookOption::Parts { key, regions, .. } = &option else {
            continue;
        };
        let undrawn = own_parts(content, &changed, regions)
            .into_iter()
            .any(|part| !part.get(content).draws_on(build));
        if undrawn {
            changed
                .parts
                .retain(|part| !covers_any(content, *part, regions));
            went_back.push(key.clone());
        }
    }
    (changed, went_back)
}

/// `look` with every option but those `locked` drawn anew from `rng`: the body first, then every
/// other option from what draws on that body.
pub fn randomized(
    content: &Content,
    look: &Appearance,
    locked: &[LookOptionKey],
    rng: &mut Rng,
) -> Appearance {
    let options = offered_for(content, look);
    let unlocked = |option: &&LookOption| !locked.contains(option.key());
    let mut drawn = look.clone();
    for option in options
        .iter()
        .filter(unlocked)
        .filter(|option| matches!(option, LookOption::Model { .. }))
    {
        if let Some(choice) = rng.choose(&choices(content, option, &drawn)).cloned() {
            drawn = with_choice(content, option, &drawn, &choice).0;
        }
    }
    for option in options
        .iter()
        .filter(unlocked)
        .filter(|option| !matches!(option, LookOption::Model { .. }))
    {
        if let LookOption::Size { least, most, .. } = option {
            drawn.size = BodySize(least.0 + (most.0 - least.0) * rng.rand_float());
            continue;
        }
        if let Some(choice) = rng.choose(&choices(content, option, &drawn)).cloned() {
            drawn = with_choice(content, option, &drawn, &choice).0;
        }
    }
    drawn
}

/// Where the camera looks while `option` is open on `look`: at the face for what lies on the
/// skeleton's portrait regions alone, and for a tint that every part of the look showing it lies
/// on (a part a portrait shows covers any of those regions); at the whole body otherwise.
pub fn framing(content: &Content, look: &Appearance, option: &LookOption) -> LookFraming {
    let def = skeleton_of(content, look).get(content);
    let face = match option {
        LookOption::Parts { regions, .. } => {
            !regions.is_empty() && regions.iter().all(|region| def.portrait.contains(region))
        }
        LookOption::Tint { tint, .. } => {
            let showing: Vec<ModelPartId> = appearance::look(content, look, &BTreeMap::new())
                .parts
                .into_iter()
                .map(|laid| laid.part)
                .filter(|part| ShownTints::of(content, *part).contains(tint))
                .collect();
            !showing.is_empty()
                && showing
                    .iter()
                    .all(|part| covers_any(content, *part, &def.portrait))
        }
        LookOption::Model { .. } | LookOption::Size { .. } => false,
    };
    if face {
        LookFraming::Face
    } else {
        LookFraming::Body
    }
}

/// Whether a player may hold `look`: every part it lays is a choice of exactly one option, no
/// option holds more than one, every colour it paints is a swatch an option offers, and its size
/// lies in the skeleton's range, or is its model's where the skeleton offers none.
pub fn check(content: &Content, look: &Appearance) -> Result<(), LookRefusal> {
    let options = offered_for(content, look);
    let refused = |option: &LookOption| LookRefusal {
        option: Some(option.key().clone()),
    };
    let mut claimed: BTreeSet<ModelPartId> = BTreeSet::new();
    for option in &options {
        match option {
            LookOption::Parts { regions, .. } => {
                let own = own_parts(content, look, regions);
                if own.len() > 1 || picked(content, option, look) == LookPicked::Custom {
                    return Err(refused(option));
                }
                claimed.extend(own);
            }
            LookOption::Tint { tint, .. } => {
                if look.colours.0.contains_key(tint)
                    && picked(content, option, look) == LookPicked::Custom
                {
                    return Err(refused(option));
                }
            }
            LookOption::Size { least, most, .. } => {
                if !(*least..=*most).contains(&look.size) {
                    return Err(refused(option));
                }
            }
            LookOption::Model { .. } => {}
        }
    }
    let unoffered_part = look.parts.iter().any(|part| !claimed.contains(part));
    let unoffered_tint = look.colours.0.keys().any(|tint| {
        !options.iter().any(
            |option| matches!(option, LookOption::Tint { tint: offered, .. } if offered == tint),
        )
    });
    let unoffered_size = !look.size.is_model()
        && !options
            .iter()
            .any(|option| matches!(option, LookOption::Size { .. }));
    if unoffered_part || unoffered_tint || unoffered_size {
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
        if opens.contains(option.key()) {
            continue;
        }
        let same = match &option {
            LookOption::Model { .. } => before.model == after.model,
            LookOption::Parts { regions, .. } => {
                let parts = |look: &Appearance| -> BTreeSet<ModelPartId> {
                    own_parts(content, look, regions).into_iter().collect()
                };
                parts(before) == parts(after)
            }
            LookOption::Tint { tint, .. } => {
                before.colours.0.get(tint) == after.colours.0.get(tint)
            }
            LookOption::Size { .. } => before.size == after.size,
        };
        if !same {
            return Err(LookRefusal {
                option: Some(option.key().clone()),
            });
        }
    }
    Ok(())
}

/// The rules a skeleton's look options follow that its schema can't state.
pub(crate) fn check_options(skeleton: &SkeletonDef, cx: &mut RowCheck) {
    let mut keys = BTreeSet::new();
    let mut regions: BTreeSet<&BodyRegion> = BTreeSet::new();
    let mut tints: BTreeSet<&TintName> = BTreeSet::new();
    let (mut models, mut sizes) = (0, 0);
    for (index, option) in skeleton.look.iter().enumerate() {
        let at = format!("/look/{index}");
        cx.text(format!("{at}/key"), option.key().as_str(), 1, 32);
        cx.text(format!("{at}/label"), option.label(), 1, 32);
        if !keys.insert(option.key()) {
            cx.error(
                format!("{at}/key"),
                "look option twice",
                option.key().as_str(),
                "every look option keyed once",
            );
        }
        match option {
            LookOption::Model { .. } => models += 1,
            LookOption::Size { least, most, .. } => {
                sizes += 1;
                if least.0 <= 0.0 || least > most {
                    cx.error(
                        format!("{at}/least"),
                        "no sizes",
                        format!("from {} to {}", least.0, most.0),
                        "a size above zero, at most the greatest",
                    );
                }
            }
            LookOption::Parts {
                regions: offered, ..
            } => {
                if offered.is_empty() {
                    cx.error(
                        format!("{at}/regions"),
                        "no regions",
                        "an option of parts over no region",
                        "at least one of the skeleton's regions",
                    );
                }
                for (place, region) in offered.iter().enumerate() {
                    if !skeleton.regions.contains(region) {
                        cx.error(
                            format!("{at}/regions/{place}"),
                            "unknown region",
                            region.as_str(),
                            "one of the skeleton's regions",
                        );
                    } else if !regions.insert(region) {
                        cx.error(
                            format!("{at}/regions/{place}"),
                            "region of two options",
                            region.as_str(),
                            "each region changed by one option",
                        );
                    }
                }
            }
            LookOption::Tint { tint, .. } => {
                match skeleton.tints.iter().find(|offered| &offered.name == tint) {
                    None => cx.error(
                        format!("{at}/tint"),
                        "unknown tint",
                        tint.as_str(),
                        "one of the skeleton's tints",
                    ),
                    Some(offered) if offered.swatches.is_empty() => cx.error(
                        format!("{at}/tint"),
                        "tint without swatches",
                        tint.as_str(),
                        "a tint with swatches to pick from",
                    ),
                    Some(_) => {}
                }
                if !tints.insert(tint) {
                    cx.error(
                        format!("{at}/tint"),
                        "tint of two options",
                        tint.as_str(),
                        "each tint painted by one option",
                    );
                }
            }
        }
    }
    for (count, kind) in [(models, "model"), (sizes, "size")] {
        if count > 1 {
            cx.error(
                "/look",
                "option kind twice",
                format!("{count} {kind} options"),
                format!("at most one {kind} option"),
            );
        }
    }
}

/// The models made on `skeleton`, in the order of their paths.
pub fn models_of(content: &Content, skeleton: SkeletonId) -> Vec<ModelId> {
    content
        .table::<ModelDef>()
        .iter()
        .filter(|(_, model)| model.skeleton == skeleton)
        .map(|(id, _)| id)
        .collect()
}

/// The skeleton `look` is made on.
pub fn skeleton_of(content: &Content, look: &Appearance) -> SkeletonId {
    look.model.get(content).skeleton
}

fn build_of(content: &Content, model: ModelId) -> Option<&BuildName> {
    model.get(content).build.as_ref()
}

/// The parts of `skeleton` whose covers all fall within `regions`.
fn parts_within<'c>(
    content: &'c Content,
    skeleton: SkeletonId,
    regions: &'c [BodyRegion],
) -> impl Iterator<Item = (ModelPartId, &'c ModelPartDef)> {
    content
        .table::<ModelPartDef>()
        .iter()
        .filter(move |(_, part)| {
            part.skeleton == skeleton
                && !part.covers.is_empty()
                && part.covers.iter().all(|region| regions.contains(region))
        })
}

/// The parts `look` lays over any of `regions`.
fn own_parts(content: &Content, look: &Appearance, regions: &[BodyRegion]) -> Vec<ModelPartId> {
    look.parts
        .iter()
        .copied()
        .filter(|part| covers_any(content, *part, regions))
        .collect()
}

fn covers_any(content: &Content, part: ModelPartId, regions: &[BodyRegion]) -> bool {
    part.get(content)
        .covers
        .iter()
        .any(|region| regions.contains(region))
}

/// The colour `look` paints `tint` in: its own, its model's, or the skeleton's.
fn painted(content: &Content, look: &Appearance, tint: &TintName) -> Option<Rgb> {
    let model = look.model.get(content);
    look.colours
        .over(&model.colours)
        .over(&model.skeleton.get(content).tint_colours())
        .0
        .get(tint)
        .copied()
}
