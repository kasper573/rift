//! A liquid's page: its look from the start, the rest added by name, and what it is to walk into
//! on one card.

use std::collections::HashSet;

use engine::core::math::Rgb;
use engine::core::units::{Meters, Seconds};
use engine::core::vfx::{VfxDef, VfxId};
use engine::systems::liquid::{HISSES_ON, LiquidDef, LiquidGlow, RainOn, Underfoot};
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use ui::egui::Ui;
use ui::field::{self, Choice};

use super::field_of;
use super::words::name_of;
use crate::forms::{self, FormChange, FormCx, LaidFields, PageTerms};
use crate::project::Project;
use crate::schema;
use crate::views::own_row::OwnRow;

pub(super) fn terms(project: &Project, liquid: &Value, laid: Option<&LaidFields>) -> PageTerms {
    let underfoot = field!(LiquidDef, underfoot);
    let walked_on = laid.is_some_and(|laid| laid.is_own(underfoot) || laid.is_of_base(underfoot));
    PageTerms {
        first: field_names!(LiquidDef, color, clarity, murk, drawn_by),
        tucked: if walked_on { ADDED } else { ADDED_OR_WADED },
        begin_empty: field_names!(LiquidDef, viscosity, rain, snow, floats),
        hidden: HashSet::from([field_name!(LiquidDef, underfoot)]),
        drawn: vec![(field_name!(LiquidDef, wading), wading)],
        settles: Some(hisses_from_the_start),
        begins: glow_from_the_start(project, liquid).into_iter().collect(),
        ..PageTerms::default()
    }
}

/// What a liquid is given by name while only its kind states it. One that says how it is
/// underfoot shows that on its card of wading from the start.
const ADDED: &[&str] = field_names!(
    LiquidDef, viscosity, flow, glow, gives, sounds, rain, snow, floats, freezes, footstep, ripples
);
const ADDED_OR_WADED: &[&str] = field_names!(
    LiquidDef, viscosity, flow, glow, gives, sounds, rain, snow, floats, freezes, footstep, wading,
    ripples
);

/// How bright a liquid first told to glow shines, against a white surface in full daylight.
const GLOWS_AT: f32 = 0.25;

/// The glow a liquid is first given, by its pointer: of the hue of its depths at its brightest,
/// as a white one would hide the liquid under it.
fn glow_from_the_start(project: &Project, liquid: &Value) -> Option<(String, Value)> {
    let reader = project.reader();
    let depths = reader.from_json::<Rgb>(liquid.pointer(field!(LiquidDef, color))?);
    let depths = depths.ok()?.color().to_linear();
    let strongest = depths.red.max(depths.green).max(depths.blue);
    let color = if strongest > 0.0 {
        Rgb::nearest((depths / strongest).into())
    } else {
        Rgb::WHITE
    };
    let glow = LiquidGlow {
        color,
        strength: GLOWS_AT,
    };
    let at = field!(LiquidDef, glow).to_owned();
    Some((at, reader.to_json(&glow).ok()?))
}

/// How often a drop hisses off each patch of a liquid first told to hiss, and how wide those
/// patches are: its designer sets them from there.
const HISSES_EVERY: Seconds = Seconds(0.5);
const HISSES_OVER: Meters = Meters(2.0);

/// Starts a liquid just turned to hissing under rain with an effect a drop's hiss can play, and
/// with drops falling often and wide enough for the game to take them.
fn hisses_from_the_start(project: &Project, liquid: &mut Value) {
    let reader = project.reader();
    let rain = field_name!(LiquidDef, rain);
    let Some(Ok(RainOn::Hisses {
        effect,
        every,
        scatter,
    })) = liquid
        .get(rain)
        .map(|held| reader.from_json::<RainOn>(held))
    else {
        return;
    };
    // The game takes no hiss that never falls, so only one just turned to hissing holds neither.
    if every != Seconds(0.0) || scatter != Meters(0.0) {
        return;
    }
    let starts = RainOn::Hisses {
        effect: hissing(project, effect),
        every: HISSES_EVERY,
        scatter: HISSES_OVER,
    };
    if let (Ok(starts), Some(fields)) = (reader.to_json(&starts), liquid.as_object_mut()) {
        fields.insert(rain.to_owned(), starts);
    }
}

/// `effect` where a drop's hiss can play it, else the first effect of the game that it can play.
fn hissing(project: &Project, effect: VfxId) -> VfxId {
    let Some(content) = project.content.as_ref() else {
        return effect;
    };
    let reader = project.reader();
    let plays = |effect: VfxId| {
        let mut layers = effect.get(content).layers.iter();
        layers.all(|layer| layer.plays_on(HISSES_ON))
    };
    let named = reader.to_json(&effect).ok();
    let named = named.as_ref().and_then(Value::as_str);
    if named.is_some_and(|path| content.by_path::<VfxDef>(path).is_some_and(plays)) {
        return effect;
    }
    let first = content.ids::<VfxDef>().find(|effect| plays(*effect));
    let first = first.map(|effect| Value::String(effect.path(content).to_owned()));
    let first = first.and_then(|path| reader.from_json::<VfxId>(&path).ok());
    first.unwrap_or(effect)
}

/// What it is to walk into the liquid: whether it is waded or walked on, and, of one that is
/// waded, how it slows whoever does.
fn wading(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let root = cx.root;
    let at = field!(LiquidDef, wading);
    let field = field_of(root, name_of(at));
    let mut beside = object.clone();
    let mut walked = FormChange::default();
    let mut changed = forms::own_card(ui, cx, (field, false), object, at, |ui, cx, held| {
        walked = underfoot(ui, cx, &mut beside);
        let underfoot = beside.get(field_name!(LiquidDef, underfoot));
        let solid = cx
            .project
            .reader()
            .from_json::<Underfoot>(underfoot.unwrap_or(&Value::Null))
            .is_ok_and(|underfoot| underfoot == Underfoot::Solid);
        if solid {
            return FormChange::default();
        }
        let shape = schema::non_null(root, field.schema);
        forms::object_without(ui, cx, shape, held, at, &[])
    });
    if walked.is_some() {
        let underfoot = field_name!(LiquidDef, underfoot);
        match beside.shift_remove(underfoot) {
            Some(held) => object.insert(underfoot.to_owned(), held),
            None => object.shift_remove(underfoot),
        };
        changed |= walked;
    }
    changed
}

/// Whether the liquid is waded or walked on.
fn underfoot(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let root = cx.root;
    let at = field!(LiquidDef, underfoot);
    let field = field_of(root, name_of(at));
    let label = field.label();
    let reader = cx.project.reader();
    let row = OwnRow {
        label: &label,
        about: forms::explanation(root, field.schema),
        field,
        path: at,
        width: None,
        back: None,
    };
    row.show(ui, cx, object, |ui, _, held| {
        let sides = [Underfoot::Waded, Underfoot::Solid];
        let now = reader.from_json::<Underfoot>(held).unwrap_or_default();
        let words = sides.map(|side| reader.to_json(&side).unwrap_or_default());
        let titles = words
            .each_ref()
            .map(|word| schema::called(root, field.schema, word.as_str().unwrap_or_default()));
        let choices = titles.each_ref().map(|title| Choice {
            title: title.as_str(),
            about: None,
        });
        let stands = sides.iter().position(|side| *side == now);
        let picked = field::kinds(ui, &label, &choices, stands).1;
        match picked {
            Some(picked) => {
                *held = words[picked].clone();
                FormChange::at(at)
            }
            None => FormChange::default(),
        }
    })
}
