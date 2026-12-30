//! The area's light, and the parts an area has besides what every area states, each drawn by the
//! shared forms under the words a designer reads: a card with its cross, or a line under Add.

use std::sync::Arc;

use engine::core::content::SchemaMark;
use engine::core::ground::Air;
use engine::core::math::Rgb;
use engine::core::units::{Celsius, Degrees, Seconds, Stops};
use engine::core::vfx::ShaderUse;
use engine::field;
use engine::systems::area::lighting::Sun;
use engine::systems::area::{AreaDef, AreaLight, MadeGround};
use engine::systems::area_instance::{
    AreaInstanceGoal, AreaInstanceRules, EntranceWords, PlayerCount,
};
use engine::systems::area_map::pictures::MapDetail;
use engine::systems::item::ItemStack;
use engine::systems::messages::Phrase;
use engine::systems::mount::MountsAllowed;
use engine::systems::region::AreaInside;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::egui::{self, Ui};
use ui::field::{FieldRoom, FieldState};
use ui::fold::FoldCard;
use ui::theme;

use super::area_fields::PanelPart;
use super::nodes::SceneBundle;
use super::{area_fields, area_places, area_select, area_told};
use crate::app::Editor;
use crate::doc::SceneChanges;
use crate::forms::{self, FormChange, FormCx};
use crate::project::ContentEdit;

/// A part of an area besides what every area states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Private,
    Mounts,
    Sky,
    Haze,
    LiesIn,
    SteepestWalk,
    SharperMap,
    FinerGround,
    ColderWithHeight,
    CharacterSelect,
    Sound,
}

impl Part {
    const ALL: [Part; 11] = [
        Part::Private,
        Part::Mounts,
        Part::Sky,
        Part::Haze,
        Part::LiesIn,
        Part::SteepestWalk,
        Part::SharperMap,
        Part::FinerGround,
        Part::ColderWithHeight,
        Part::CharacterSelect,
        Part::Sound,
    ];

    /// The field of the panel's form that stands for it.
    fn name(self) -> &'static str {
        match self {
            Part::Private => "private",
            Part::Mounts => "mounts",
            Part::Sky => "sky",
            Part::Haze => "haze",
            Part::LiesIn => "inside",
            Part::SteepestWalk => "steepest_walk",
            Part::SharperMap => "map_detail",
            Part::FinerGround => "made",
            Part::ColderWithHeight => "air",
            Part::CharacterSelect => "character_select",
            Part::Sound => "sound",
        }
    }

    /// Where the area's file states it: nowhere for the parts told apart otherwise.
    fn pointers(self) -> &'static [&'static str] {
        match self {
            Part::Private => &["/private"],
            Part::Mounts => &["/mounts"],
            Part::Sky => &["/light/dome", "/light/sky"],
            Part::Haze => &["/light/moist_scatter"],
            Part::LiesIn => &["/inside"],
            Part::SteepestWalk => &["/steepest_walk"],
            Part::SharperMap => &["/map_detail"],
            Part::FinerGround => &["/made"],
            Part::ColderWithHeight => &["/air/warmth", "/air"],
            Part::CharacterSelect | Part::Sound => &[],
        }
    }
}

/// What the cards of the parts just added hold until the area's file states them: a part the
/// game refuses as it was filled in stands on the panel with all of that, and goes into the file
/// with the change that mends it.
#[derive(Default)]
pub struct WaitingParts {
    inside: Option<AreaInside>,
    air: Option<Air>,
}

impl WaitingParts {
    /// Whether the part is one of those an area has whole or not at all.
    fn takes(part: Part) -> bool {
        matches!(part, Part::LiesIn | Part::ColderWithHeight)
    }

    fn holds(&self, part: Part) -> bool {
        match part {
            Part::LiesIn => self.inside.is_some(),
            Part::ColderWithHeight => self.air.is_some(),
            _ => false,
        }
    }

    /// Keeps the part as `extras` holds it while the file doesn't state it, and lets go of it
    /// once the file does.
    fn keep(&mut self, part: Part, extras: &Extras, stated: bool) {
        let waits = !stated;
        match part {
            Part::LiesIn => self.inside = extras.inside.clone().filter(|_| waits),
            Part::ColderWithHeight => self.air = extras.air().filter(|_| waits),
            _ => {}
        }
    }

    fn let_go(&mut self, part: Part) {
        match part {
            Part::LiesIn => self.inside = None,
            Part::ColderWithHeight => self.air = None,
            _ => {}
        }
    }
}

/// The parts the area at `bundle` has: those its file states, and those added to it that it states
/// nothing of yet.
pub fn parts(editor: &mut Editor, bundle: &str) -> Vec<Part> {
    let view_key = super::view_key(bundle);
    editor.views.area.ensure_view(bundle);
    let Some(area) = area_fields::read(editor, bundle) else {
        return Vec::new();
    };
    let Some(told) = area_told::told(editor, bundle) else {
        return Vec::new();
    };
    let sounding = (told.whole.as_ref()).is_some_and(|(_, place)| !place.sounds.is_empty());
    let private = told.private.is_some();
    let Editor {
        project,
        form,
        views,
        ..
    } = editor;
    let Some(project) = project.as_ref() else {
        return Vec::new();
    };
    let laid = form.laid(project, bundle);
    let panel = &views.area.view(&view_key).panel;
    let (added, waiting) = (&panel.added, &panel.waiting);
    let stated = |part: Part| {
        let laid = laid.as_deref();
        laid.is_some_and(|laid| part.pointers().iter().any(|at| laid.is_own(at)))
    };
    Part::ALL
        .into_iter()
        .filter(|&part| {
            let added = added.contains(part.name());
            let said = stated(part) || added;
            match part {
                Part::Private => said && private,
                Part::LiesIn => said && area.inside.is_some() || waiting.holds(part),
                Part::ColderWithHeight => said && area.air.is_some() || waiting.holds(part),
                Part::CharacterSelect => area.overlook.is_some(),
                Part::Sound => sounding || added,
                _ => said,
            }
        })
        .collect()
}

/// Gives the area at `bundle` the part, holding only what it can't be without.
pub fn add_part(editor: &mut Editor, bundle: &str, part: Part) {
    editor.views.area.ensure_view(bundle);
    if part == Part::CharacterSelect && !area_select::is_named(editor, bundle) {
        editor.warn("Only the area named under Game › Interface can be character select.");
        return;
    }
    match part {
        Part::CharacterSelect => area_select::add_character_select(editor, bundle),
        _ => mark(editor, bundle, part),
    }
}

/// Takes the part from the area at `bundle`, as one step: what lies under the area's file shows
/// again.
pub fn take_part(editor: &mut Editor, bundle: &str, part: Part) {
    editor.views.area.ensure_view(bundle);
    let view = editor.views.area.view_mut(&super::view_key(bundle));
    view.panel.added.remove(part.name());
    view.panel.waiting.let_go(part);
    match part {
        Part::CharacterSelect => area_select::take_character_select(editor, bundle),
        Part::Sound => area_places::take_sounds(editor, bundle),
        _ => unstate(editor, bundle, part),
    }
}

/// The light of the area, folded to a line about its sun.
pub(super) fn light(editor: &mut Editor, ui: &mut Ui, view_key: &str, bundle: &str) {
    let Some(area) = area_fields::read(editor, bundle) else {
        return;
    };
    let open = editor.views.area.view(view_key).panel.light_open;
    let mut shown = LightShown::of(&area.light);
    let sentence = match &area.light.sun {
        Some(sun) => format!("Sun {}° high", sun.elevation.0),
        None => "No sun".to_owned(),
    };
    let mut turned = false;
    let changed = area_fields::area_form(editor, bundle, |cx| {
        let mut changed = FormChange::default();
        turned = FoldCard {
            id: egui::Id::new(("area light", bundle)),
            title: "Light",
            sentence: &sentence,
            state: FieldState::Empty,
            said: None,
            open,
            marked: false,
            room: FieldRoom::Narrow,
        }
        .show(
            ui,
            |_| {},
            |ui| {
                let sun = [field!(LightShown, sun)];
                changed = forms::of_type_only(ui, cx, &mut shown, "/light", &sun);
                changed |= forms::of_type_without(ui, cx, &mut shown, "/light", &sun);
            },
        )
        .turned;
        changed
    });
    if turned {
        editor.views.area.view_mut(view_key).panel.light_open = !open;
    }
    if let Some(changed) = changed.filter(FormChange::is_some) {
        let label = changed.label(&editor.name_of(bundle)).unwrap_or_default();
        area_fields::change(editor, &label, bundle, |area| shown.set(&mut area.light));
    }
}

impl Part {
    /// What it stands under in the panel.
    fn sorted_under(self) -> PanelPart {
        match self {
            Part::Private | Part::Mounts | Part::LiesIn | Part::SteepestWalk => PanelPart::Place,
            Part::Sky | Part::Haze | Part::ColderWithHeight | Part::Sound => PanelPart::SkyAndAir,
            Part::FinerGround => PanelPart::Ground,
            Part::SharperMap | Part::CharacterSelect => PanelPart::MapAndView,
        }
    }
}

/// Whether the area has any of the parts that stand under `under`.
pub(super) fn has_any(editor: &mut Editor, bundle: &str, under: PanelPart) -> bool {
    let had = parts(editor, bundle);
    had.iter().any(|part| part.sorted_under() == under)
}

/// The parts the area has of those that stand under `under`; those it hasn't are kept for the
/// panel's `adder`.
pub(super) fn extras(editor: &mut Editor, ui: &mut Ui, bundle: &str, under: PanelPart) {
    // The two that have cards of their own stay off the form once the area has them. Character
    // select is offered only where the game shows it: elsewhere the game doesn't load with it.
    let had = parts(editor, bundle);
    let hidden: Vec<String> = Part::ALL
        .into_iter()
        .filter(|&part| {
            part.sorted_under() != under
                || part == Part::Sound && had.contains(&part)
                || part == Part::CharacterSelect
                    && (had.contains(&part) || !area_select::is_named(editor, bundle))
        })
        .map(|part| format!("/{}", part.name()))
        .collect();
    if under == Part::Private.sorted_under() {
        private_needs(editor, ui, bundle);
    }
    with_extras(editor, ui, bundle, |ui, cx, extras| {
        let hidden: Vec<&str> = hidden.iter().map(String::as_str).collect();
        let (changed, mut lacks) =
            cx.lacking(|cx| forms::of_type_without(ui, cx, extras, "", &hidden));
        for part in &mut lacks {
            part.category = Some(under.title());
        }
        cx.state.page_adds.extend(lacks);
        changed
    });
}

/// Says what the private copy can't be without that it lacks.
fn private_needs(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let told = area_told::told(editor, bundle);
    let private = told.as_ref().and_then(|told| told.private.as_ref());
    let lacks = private.map_or_default(RulesSoFar::lacks);
    if !lacks.is_empty() {
        let needs = ui::words::join_and(&lacks);
        ui.colored_label(
            theme::DANGER,
            format!("The private copy still needs {needs}."),
        );
    }
}

/// Keeps what the area lacks of what stands under `under` for the panel's `adder`, where it has
/// none of that to show.
pub(super) fn unseen(editor: &mut Editor, ui: &mut Ui, bundle: &str, under: PanelPart) {
    let nowhere = egui::UiBuilder::new().sizing_pass().invisible();
    let mut unseen = ui.new_child(nowhere);
    extras(editor, &mut unseen, bundle, under);
}

/// The button at `corner` that adds what the area lacks.
pub(super) fn adder(editor: &mut Editor, ui: &mut Ui, bundle: &str, corner: egui::Pos2) {
    let lacks = std::mem::take(&mut editor.form.page_adds);
    with_extras(editor, ui, bundle, |ui, cx, extras| {
        forms::corner_adder(ui, cx, extras, ("", corner), &lacks)
    });
}

/// Works on the parts of the area with `edit`, and does to the area what that changes.
fn with_extras(
    editor: &mut Editor,
    ui: &mut Ui,
    bundle: &str,
    edit: impl FnOnce(&mut Ui, &mut FormCx, &mut Extras) -> FormChange,
) {
    let had = parts(editor, bundle);
    let Some(area) = area_fields::read(editor, bundle) else {
        return;
    };
    let view_key = super::view_key(bundle);
    let told = area_told::told(editor, bundle);
    let private = told.as_ref().and_then(|told| told.private.as_ref());
    let mut extras = Extras::of(
        &area,
        private,
        &had,
        &editor.views.area.view(&view_key).panel.waiting,
    );
    let changed = area_fields::area_form(editor, bundle, |cx| edit(ui, cx, &mut extras));
    let Some(path) = changed.as_ref().and_then(|changed| changed.0.as_deref()) else {
        return;
    };
    let name = path.trim_start_matches('/').split('/').next();
    let Some(part) = Part::ALL.into_iter().find(|part| Some(part.name()) == name) else {
        return;
    };
    let has = extras.has(part);
    let had = had.contains(&part);
    if had && !has {
        take_part(editor, bundle, part);
        return;
    }
    if !has {
        return;
    }
    if !had {
        add_part(editor, bundle, part);
    }
    let label = changed.and_then(|changed| changed.label(&editor.name_of(bundle)));
    let label = label.unwrap_or_default();
    if let (Part::Private, Some(private)) = (part, &extras.private) {
        state_private(editor, bundle, private, &label);
    } else if had || WaitingParts::takes(part) {
        let stated = state(editor, bundle, part, &extras, &label);
        let view = editor.views.area.view_mut(&view_key);
        view.panel.waiting.keep(part, &extras, stated);
    }
}

/// Has the area's file state the part as `extras` holds it: whether it does now.
fn state(editor: &mut Editor, bundle: &str, part: Part, extras: &Extras, label: &str) -> bool {
    let Some(area) = area_fields::read(editor, bundle) else {
        return false;
    };
    let mut stated = (*area).clone();
    extras.set(part, &mut stated);
    editor.write_area_fields(label, bundle, Arc::new(stated))
}

/// What the area at `bundle` says of being private, whole or not.
pub(super) fn private_so_far(editor: &Editor, bundle: &str) -> Option<RulesSoFar> {
    let project = editor.project.as_ref()?;
    let laid = project.laid_json(bundle)?;
    let area: AreaSoFar = project.reader().from_json(&laid).ok()?;
    area.private
}

/// Has the area's file state what `private` holds, what it still lacks left for its maker to give
/// later. Words the game can't read are refused where they were typed.
fn state_private(editor: &mut Editor, bundle: &str, private: &PrivateCopy, label: &str) {
    for at in PrivateCopy::WORDS {
        editor.form.errors.remove(at);
    }
    let rules = match private.so_far() {
        Ok(rules) => rules,
        Err(Misworded { at, why }) => {
            editor.form.errors.insert(at.to_owned(), why);
            return;
        }
    };
    let Some(area) = area_fields::read(editor, bundle) else {
        return;
    };
    let mut area = (*area).clone();
    area.private = rules.clone().whole();
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let reader = project.reader();
    let Some(laid) = project.laid_json(bundle) else {
        return;
    };
    let after = reader.from_json::<AreaSoFar>(&laid).and_then(|so_far| {
        reader.to_json(&AreaSoFar {
            private: Some(rules),
            ..so_far
        })
    });
    let mut edit = ContentEdit::new(label);
    let written = after.and_then(|after| {
        edit.write_laid(project, bundle, &after);
        let scene = SceneBundle::Area(Arc::new(area));
        edit.change_scene(&reader, bundle, scene, SceneChanges::default())
            .map(|_| ())
    });
    match written {
        Ok(()) => {
            editor.apply(edit);
        }
        Err(reason) => editor.warn(format!("{label}: {reason}")),
    }
}

/// Words of a private copy's entrance that are no message the game reads: where on its card, and
/// why.
struct Misworded {
    at: &'static str,
    why: String,
}

/// The fields of an area's file, among them what makes it private with what that still lacks.
#[derive(Serialize, Deserialize)]
struct AreaSoFar {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    private: Option<RulesSoFar>,
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

/// [`AreaInstanceRules`] as an area's file states them, whole or not.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct RulesSoFar {
    #[serde(skip_serializing_if = "Option::is_none")]
    players: Option<PlayerCount>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    price: Vec<ItemStack>,
    #[serde(skip_serializing_if = "WordsSoFar::is_empty")]
    says: WordsSoFar,
    #[serde(skip_serializing_if = "Option::is_none")]
    cooldown: Option<Seconds>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    goals: Vec<AreaInstanceGoal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    empties_after: Option<Seconds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    closes_after: Option<Seconds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lasts: Option<Seconds>,
}

/// [`EntranceWords`] as an area's file states them, whole or not.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct WordsSoFar {
    #[serde(skip_serializing_if = "Option::is_none")]
    empty: Option<Phrase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wrong: Option<Phrase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    right: Option<Phrase>,
}

impl WordsSoFar {
    fn is_empty(&self) -> bool {
        *self == WordsSoFar::default()
    }
}

impl RulesSoFar {
    /// What the game doesn't start without, in the order its card holds it.
    fn lacks(&self) -> Vec<String> {
        let says = &self.says;
        [
            (self.players.is_some(), "a number of players"),
            (self.cooldown.is_some(), "how long its starter waits"),
            (!self.price.is_empty(), "a price"),
            (says.empty.is_some(), "words for nothing put in"),
            (says.wrong.is_some(), "words for a wrong price"),
            (says.right.is_some(), "words for the right price"),
            (!self.goals.is_empty(), "what clears it"),
            (self.empties_after.is_some(), "how long it stays empty"),
            (
                self.closes_after.is_some(),
                "how long it stays once cleared",
            ),
        ]
        .into_iter()
        .filter(|(stated, _)| !stated)
        .map(|(_, what)| what.to_owned())
        .collect()
    }

    /// The rules, once they lack nothing.
    fn whole(self) -> Option<AreaInstanceRules> {
        if self.price.is_empty() || self.goals.is_empty() {
            return None;
        }
        Some(AreaInstanceRules {
            players: self.players?,
            price: self.price,
            says: EntranceWords {
                empty: self.says.empty?,
                wrong: self.says.wrong?,
                right: self.says.right?,
            },
            cooldown: self.cooldown?,
            goals: self.goals,
            empties_after: self.empties_after?,
            closes_after: self.closes_after?,
            lasts: self.lasts,
        })
    }
}

fn mark(editor: &mut Editor, bundle: &str, part: Part) {
    let view = editor.views.area.view_mut(&super::view_key(bundle));
    view.panel.added.insert(part.name());
}

/// Has the area's file no longer state the part, in one step however many values it is.
fn unstate(editor: &mut Editor, bundle: &str, part: Part) {
    let label = format!(
        "Take {} off {}",
        part.name().replace('_', " "),
        editor.name_of(bundle)
    );
    let mut first = true;
    for pointer in part.pointers() {
        let Some(project) = editor.project.as_ref() else {
            return;
        };
        let laid = editor.form.laid(project, bundle);
        if !laid.is_some_and(|laid| laid.is_own(pointer)) {
            continue;
        }
        let Some(without) = editor
            .reader()
            .and_then(|reader| reader.without(bundle, pointer))
        else {
            continue;
        };
        let mut edit = ContentEdit::new(label.clone());
        if !first {
            edit = edit.amending(&label);
        }
        edit.hold(bundle, without);
        editor.apply(edit);
        first = false;
    }
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct LightShown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Sun")]
    sun: Option<SunShown>,
    #[schemars(title = "In the shade")]
    ambient: Rgb,
    #[schemars(title = "Tint")]
    tint: Rgb,
    #[schemars(title = "Strength")]
    strength: f32,
    #[schemars(title = "Exposure")]
    exposure: Stops,
    #[schemars(title = "Saturation")]
    saturation: f32,
    #[schemars(title = "Contrast")]
    contrast: f32,
    #[schemars(title = "Warmth")]
    warmth: f32,
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct SunShown {
    #[serde(default)]
    #[schemars(title = "Height")]
    height: Degrees,
    #[serde(default)]
    #[schemars(title = "Direction")]
    direction: Degrees,
    #[serde(default)]
    #[schemars(title = "Colour")]
    colour: Rgb,
}

impl LightShown {
    fn of(light: &AreaLight) -> LightShown {
        LightShown {
            sun: light.sun.map(|sun| SunShown {
                height: sun.elevation,
                direction: sun.azimuth,
                colour: sun.color,
            }),
            ambient: light.ambient,
            tint: light.grade.color,
            strength: light.grade.strength,
            exposure: light.grade.exposure,
            saturation: light.grade.saturation,
            contrast: light.grade.contrast,
            warmth: light.grade.warmth,
        }
    }

    fn set(&self, light: &mut AreaLight) {
        light.sun = match (&light.sun, &self.sun) {
            // The form's fresh sun is a black one on the horizon, which lights nothing.
            (None, Some(_)) => AreaLight::day().sun,
            (_, sun) => sun.as_ref().map(|sun| Sun {
                elevation: sun.height,
                azimuth: sun.direction,
                color: sun.colour,
            }),
        };
        light.ambient = self.ambient;
        light.grade.color = self.tint;
        light.grade.strength = self.strength;
        light.grade.exposure = self.exposure;
        light.grade.saturation = self.saturation;
        light.grade.contrast = self.contrast;
        light.grade.warmth = self.warmth;
    }
}

/// The panel's form of the parts, in the order they are offered in.
#[derive(JsonSchema, Serialize, Deserialize)]
struct Extras {
    /// Each group that enters gets a copy of the area to itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Private copy")]
    private: Option<PrivateCopy>,
    /// Which ways of riding are allowed here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Mounts")]
    mounts: Option<Mounts>,
    /// What paints the open sky.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Sky")]
    sky: Option<OpenSky>,
    /// How the air thickens as it grows moist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Haze")]
    haze: Option<Haze>,
    /// The area, or a place of one, that players read this one as lying in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Lies in another area")]
    inside: Option<AreaInside>,
    /// The steepest slope one can walk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Steepest walk")]
    steepest_walk: Option<SteepestWalk>,
    /// How sharp the area's maps are drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Sharper map")]
    map_detail: Option<SharperMap>,
    /// How ground finer than any tile says is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Finer ground")]
    made: Option<MadeGround>,
    /// How warm it is, and how much colder higher up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Colder with height")]
    air: Option<Warmth>,
    /// Where character select's camera looks from and an account's characters wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Character select")]
    character_select: Option<OwnCard>,
    /// What is heard wherever no place has a sound of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Sound where no place has its own")]
    sound: Option<OwnCard>,
}

/// What makes an area private, as its card holds it.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
struct PrivateCopy {
    #[schemars(title = "Players", extend("default" = [1, 1]))]
    players: PlayerCount,
    #[schemars(title = "Price", transform = SchemaMark::Essential.with(true))]
    price: Vec<ItemStack>,
    #[schemars(title = "At the entrance")]
    says: AtTheEntrance,
    #[schemars(title = "Cleared when", transform = SchemaMark::Essential.with(true))]
    goals: Vec<AreaInstanceGoal>,
    #[schemars(title = "Starter waits")]
    cooldown: Seconds,
    #[schemars(title = "It closes")]
    closes: Closes,
}

/// When a private copy closes: so long after it empties, so long after it is cleared, and
/// however it stands once it has been open so long.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
struct Closes {
    #[schemars(title = "Empty for")]
    empty_for: Seconds,
    #[schemars(title = "Cleared for")]
    cleared_for: Seconds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Open for", transform = SchemaMark::Blank.with("no limit"))]
    open_for: Option<Seconds>,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
struct AtTheEntrance {
    #[schemars(title = "Nothing put in", transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Refers.with(true))]
    #[schemars(transform = SchemaMark::Prose.with(true))]
    empty: String,
    #[schemars(title = "Not the price", transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Refers.with(true))]
    #[schemars(transform = SchemaMark::Prose.with(true))]
    wrong: String,
    #[schemars(title = "The price is in", transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Refers.with(true))]
    #[schemars(transform = SchemaMark::Prose.with(true))]
    right: String,
}

impl PrivateCopy {
    /// Where its card holds what the entrance says.
    const WORDS: [&'static str; 3] = [
        "/private/says/empty",
        "/private/says/wrong",
        "/private/says/right",
    ];

    fn of(rules: &RulesSoFar) -> PrivateCopy {
        let words = |said: &Option<Phrase>| said.clone().map_or_default(String::from);
        PrivateCopy {
            players: rules.players.unwrap_or(PlayerCount { least: 1, most: 1 }),
            price: rules.price.clone(),
            says: AtTheEntrance {
                empty: words(&rules.says.empty),
                wrong: words(&rules.says.wrong),
                right: words(&rules.says.right),
            },
            goals: rules.goals.clone(),
            cooldown: rules.cooldown.unwrap_or_default(),
            closes: Closes {
                empty_for: rules.empties_after.unwrap_or_default(),
                cleared_for: rules.closes_after.unwrap_or_default(),
                open_for: rules.lasts,
            },
        }
    }

    /// What the area's file states of it, or which words of the entrance aren't any.
    fn so_far(&self) -> Result<RulesSoFar, Misworded> {
        let [empty, wrong, right] = PrivateCopy::WORDS;
        let said = |words: &str, at: &'static str| {
            (!words.is_empty())
                .then(|| Phrase::try_from(words.to_owned()))
                .transpose()
                .map_err(|why| Misworded { at, why })
        };
        Ok(RulesSoFar {
            players: Some(self.players),
            price: self.price.clone(),
            says: WordsSoFar {
                empty: said(&self.says.empty, empty)?,
                wrong: said(&self.says.wrong, wrong)?,
                right: said(&self.says.right, right)?,
            },
            cooldown: Some(self.cooldown),
            goals: self.goals.clone(),
            empties_after: Some(self.closes.empty_for),
            closes_after: Some(self.closes.cleared_for),
            lasts: self.closes.open_for,
        })
    }
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct Mounts {
    #[serde(default)]
    #[schemars(title = "Allowed")]
    allowed: MountsAllowed,
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct OpenSky {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dome: Option<ShaderUse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Over it")]
    sky: Option<engine::core::render::world::sky::Sky>,
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct Haze {
    #[serde(default)]
    #[schemars(title = "Thicker when moist")]
    moist_scatter: f32,
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct SteepestWalk {
    #[serde(default)]
    #[schemars(title = "Slope")]
    slope: Degrees,
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct SharperMap {
    #[serde(default = "no_detail")]
    #[schemars(title = "Pixels to a metre")]
    pixels: MapDetail,
}

fn no_detail() -> MapDetail {
    MapDetail(0.0)
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct Warmth {
    #[serde(default)]
    #[schemars(title = "At height 0")]
    at_zero: Celsius,
    #[serde(default)]
    #[schemars(title = "Colder per km")]
    lapse: Celsius,
}

#[derive(JsonSchema, Serialize, Deserialize)]
struct OwnCard {}

impl Extras {
    fn of(
        area: &AreaDef,
        private: Option<&RulesSoFar>,
        had: &[Part],
        waiting: &WaitingParts,
    ) -> Extras {
        let has = |part: Part| had.contains(&part);
        let inside = area.inside.clone().or_else(|| waiting.inside.clone());
        Extras {
            private: (private.filter(|_| has(Part::Private))).map(PrivateCopy::of),
            mounts: has(Part::Mounts).then(|| Mounts {
                allowed: area.mounts.clone(),
            }),
            sky: has(Part::Sky).then(|| OpenSky {
                dome: area.light.dome.clone(),
                sky: area.light.sky,
            }),
            haze: has(Part::Haze).then_some(Haze {
                moist_scatter: area.light.moist_scatter,
            }),
            inside: inside.filter(|_| has(Part::LiesIn)),
            steepest_walk: has(Part::SteepestWalk).then_some(SteepestWalk {
                slope: area.steepest_walk,
            }),
            map_detail: has(Part::SharperMap).then_some(SharperMap {
                pixels: area.map_detail,
            }),
            made: has(Part::FinerGround).then(|| area.made.clone()),
            air: (area.air.or(waiting.air))
                .filter(|_| has(Part::ColderWithHeight))
                .map(|air| Warmth {
                    at_zero: air.warmth,
                    lapse: air.lapse,
                }),
            character_select: None,
            sound: None,
        }
    }

    fn air(&self) -> Option<Air> {
        self.air.as_ref().map(|air| Air {
            warmth: air.at_zero,
            lapse: air.lapse,
        })
    }

    fn has(&self, part: Part) -> bool {
        match part {
            Part::Private => self.private.is_some(),
            Part::Mounts => self.mounts.is_some(),
            Part::Sky => self.sky.is_some(),
            Part::Haze => self.haze.is_some(),
            Part::LiesIn => self.inside.is_some(),
            Part::SteepestWalk => self.steepest_walk.is_some(),
            Part::SharperMap => self.map_detail.is_some(),
            Part::FinerGround => self.made.is_some(),
            Part::ColderWithHeight => self.air.is_some(),
            Part::CharacterSelect => self.character_select.is_some(),
            Part::Sound => self.sound.is_some(),
        }
    }

    /// Gives `area` the part as the card holds it, but for one that has a card or a writer of its
    /// own.
    fn set(&self, part: Part, area: &mut AreaDef) {
        match part {
            Part::Mounts => {
                if let Some(mounts) = &self.mounts {
                    area.mounts = mounts.allowed.clone();
                }
            }
            Part::Sky => {
                if let Some(sky) = &self.sky {
                    area.light.dome = sky.dome.clone();
                    area.light.sky = sky.sky;
                }
            }
            Part::Haze => {
                if let Some(haze) = &self.haze {
                    area.light.moist_scatter = haze.moist_scatter;
                }
            }
            Part::LiesIn => area.inside = self.inside.clone(),
            Part::SteepestWalk => {
                if let Some(walk) = &self.steepest_walk {
                    area.steepest_walk = walk.slope;
                }
            }
            Part::SharperMap => {
                if let Some(map) = &self.map_detail {
                    area.map_detail = map.pixels;
                }
            }
            Part::FinerGround => {
                if let Some(made) = &self.made {
                    area.made = made.clone();
                }
            }
            Part::ColderWithHeight => area.air = self.air(),
            Part::Private | Part::CharacterSelect | Part::Sound => {}
        }
    }
}
