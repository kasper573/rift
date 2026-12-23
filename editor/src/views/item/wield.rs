//! The wield page of a held item, *In the hand*: the stance it puts its wearer in, and how it sits
//! in the hand, judged on a body holding it in any stance and clip. What is told under it says which
//! bodies show the item, which wear it unseen, and which do something of their own with it.

use engine::core::content::{ContentFile, NamedContent};
use engine::core::units::{Hertz, Meters};
use engine::systems::GameSettings;
use engine::systems::actor::render;
use engine::systems::actor::stance::{HeldIn, StanceRow};
use engine::systems::actor::{ActorModel, Appearance, BodyDef, appearance, held};
use engine::systems::area::Pictured;
use engine::systems::item::{
    Grip, ItemDef, KeptOff, PropAxis, PropHold, PropHoldKind, Steady, Wear,
};
use std::collections::BTreeMap;
use strum::VariantArray;
use ui::egui::{self, RichText, Ui, Vec2};
use ui::input::NumberField;
use ui::{controls, form, panel, theme};

use super::propose;
use crate::app::Editor;
use crate::names::in_words;
use crate::project::ContentEdit;
use crate::views::area::viewport::{StageClip, StandingProp};
use crate::views::body::motion::PlayedMotion;
use crate::views::body::stage::{offset_field, turn_field};
use crate::views::cues::{self, Scrub};
use crate::views::stage::{self, StageState};

/// What the wield page's stage shows: a body, by its path, in a stance by its word, playing
/// anything it plays.
pub struct WieldView {
    pub body: Option<String>,
    pub stance: Option<String>,
    pub shown: PlayedMotion,
    pub scrub: Scrub,
    pub stage: StageState,
}

impl Default for WieldView {
    fn default() -> WieldView {
        WieldView {
            body: None,
            stance: None,
            shown: PlayedMotion::default(),
            scrub: Scrub::default(),
            stage: StageState::framing(1.1),
        }
    }
}

/// Puts the held item at `key` in the stance at `stance`, held by `grip`.
pub fn set_wield(editor: &mut Editor, key: &str, stance: &str, grip: Grip) -> bool {
    let named = editor.name_of(key);
    set_wield_as(
        editor,
        key,
        stance,
        grip,
        ContentEdit::new(format!("Wield {named}")),
    )
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef) {
    let category = super::category_of(editor, row);
    let Some((stance, grip)) = category
        .as_deref()
        .and_then(|category| row.wear_as(category))
        .and_then(Wear::grasp)
        .map(|(stance, grip)| (stance, *grip))
    else {
        return;
    };
    let Some(reader) = editor.reader() else {
        return;
    };
    let stance_path = reader.path_of(stance).unwrap_or_default().to_owned();
    let width = ui.available_width();
    let fields_width = (width * 0.36).clamp(260.0, 400.0);
    let [left, right] = panel::split(ui, fields_width);
    panel::body(ui, left, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("wield", key))
            .auto_shrink([false, false])
            .show(ui, |ui| fields(editor, ui, key, &stance_path, grip));
    });
    panel::body(ui, right, |ui| {
        stage_side(editor, ui, key, &stance_path, grip)
    });
}

fn fields(editor: &mut Editor, ui: &mut Ui, key: &str, stance_path: &str, grip: Grip) {
    let Some(content) = editor.loaded() else {
        return;
    };
    let stances: Vec<(String, String)> = content
        .table::<StanceRow>()
        .iter()
        .map(|(id, stance)| (id.path(&content).to_owned(), stance.shown_name().to_owned()))
        .collect();
    let name_of = |word: &str| {
        let known = stances.iter().find(|(known, _)| known == word);
        known.map_or(word.to_owned(), |(_, name)| name.clone())
    };
    let mut picked = stance_path.to_owned();
    let mut edited = grip;
    egui::Grid::new(("wield-fields", key))
        .num_columns(2)
        .spacing(Vec2::new(10.0, 6.0))
        .show(ui, |ui| {
            ui.label("Stance");
            controls::combo(("wield-stance", key))
                .selected_text(name_of(&picked))
                .width(180.0)
                .show_ui(ui, |ui| {
                    for (word, name) in &stances {
                        ui.selectable_value(&mut picked, word.clone(), name);
                    }
                });
            ui.end_row();
            if let Some(stance) = content.by_path::<StanceRow>(stance_path) {
                ui.label("Held in");
                ui.label(theme::muted(held_in(stance.get(&content).held_in)));
                ui.end_row();
            }
            ui.label("Moved");
            offset_field(ui, &mut edited.offset);
            ui.end_row();
            ui.label("Turned");
            turn_field(ui, &mut edited.turn);
            ui.end_row();
            ui.label("Held");
            hold_field(ui, key, &mut edited.hold);
            ui.end_row();
            kept_off_fields(ui, &mut edited.hold);
            ui.label("Mirrored across");
            controls::combo(("wield-symmetry", key))
                .selected_text(<&str>::from(edited.symmetry))
                .width(180.0)
                .show_ui(ui, |ui| {
                    for &axis in PropAxis::VARIANTS {
                        ui.selectable_value(&mut edited.symmetry, axis, <&str>::from(axis));
                    }
                });
            ui.end_row();
        });
    let item = content
        .by_path::<ItemDef>(key)
        .filter(|_| edited.is_identity());
    if let Some((proposed, why)) = item.and_then(|item| propose::proposed(&content, item)) {
        ui.horizontal_wrapped(|ui| {
            if controls::button(ui, "Take a proposed grip").clicked() {
                edited = proposed;
            }
            ui.label(theme::faint(why));
        });
    }
    form::hint(
        ui,
        "In the fist the green axis runs along the handle out of the thumb's side and the blue one \
         out of the back of the hand. The other hand holds it turned over the axis it is mirrored \
         across, so it is never held inside out.",
    );
    if picked != stance_path || edited != grip {
        let label = if picked != stance_path {
            format!("Put {} in {}", editor.name_of(key), editor.name_of(&picked))
        } else {
            format!("Grip {}", editor.name_of(key))
        };
        set_wield_as(
            editor,
            key,
            &picked,
            edited,
            ContentEdit::new(label).merging(),
        );
    }
    ui.add_space(10.0);
    let Some(stance) = content.by_path::<StanceRow>(stance_path) else {
        return;
    };
    let made = content.table::<StanceRow>().iter().flat_map(|(_, row)| {
        let pairs = row.pairs().iter().filter(|pair| pair.contains(&stance));
        pairs.map(|[first, second]| {
            let name = |id: engine::systems::actor::StanceId| id.get(&content).shown_name();
            format!(
                "{} and {} make {}",
                name(*first),
                name(*second),
                row.shown_name()
            )
        })
    });
    let made: Vec<String> = made.collect();
    if made.is_empty() {
        return;
    }
    form::section_count(ui, "Together with another", made.len());
    for pair in made {
        ui.label(pair);
    }
    if controls::button(ui, "Edit it in the rules").clicked() {
        editor.open_row(StanceRow::TABLE, stance_path);
    }
}

/// How the hand holds it. A hold just chosen that must be kept off the chest starts beside it.
fn hold_field(ui: &mut Ui, key: &str, hold: &mut Option<PropHold>) {
    let held = hold.as_ref().map(PropHoldKind::from);
    let mut picked = held;
    controls::combo(("wield-hold", key))
        .selected_text(hold_words(held))
        .width(180.0)
        .show_ui(ui, |ui| {
            let kinds = PropHoldKind::VARIANTS.iter().copied().map(Some);
            for kind in std::iter::once(None).chain(kinds) {
                ui.selectable_value(&mut picked, kind, hold_words(kind));
            }
        });
    if picked != held {
        *hold = picked.map(|kind| match kind {
            PropHoldKind::Strapped => PropHold::Strapped(KeptOff::default()),
            PropHoldKind::Hangs => PropHold::Hangs(KeptOff::default()),
            PropHoldKind::Steady => PropHold::Steady(BESIDE_THE_CHEST),
        });
    }
}

/// Where a hand kept off the chest starts out, and on what spring, until the designer moves it.
const BESIDE_THE_CHEST: Steady = Steady {
    at: [Meters(0.3), Meters(0.0), Meters(0.3)],
    hz: Hertz(1.5),
    damping: 0.5,
};

/// Where the hand is kept off the chest and on what spring, for a hold that has such a place.
fn kept_off_fields(ui: &mut Ui, hold: &mut Option<PropHold>) {
    let mut steady = match hold {
        None => return,
        Some(PropHold::Steady(steady)) => Some(*steady),
        Some(PropHold::Strapped(kept) | PropHold::Hangs(kept)) => (kept.at)
            .zip(kept.hz)
            .zip(kept.damping)
            .map(|((at, hz), damping)| Steady { at, hz, damping }),
    };
    let always = matches!(hold, Some(PropHold::Steady(_)));
    if !always {
        ui.label("Kept off the chest");
        let mut on = steady.is_some();
        if controls::tick(ui, &mut on).changed() {
            steady = on.then_some(BESIDE_THE_CHEST);
        }
        ui.end_row();
    }
    if let Some(steady) = &mut steady {
        ui.label("Off the chest");
        let [out, up, ahead] = &mut steady.at;
        NumberField::of([&mut out.0, &mut up.0, &mut ahead.0])
            .unit("m")
            .show(ui);
        ui.end_row();
        ui.label("Swings");
        ui.horizontal(|ui| {
            NumberField::new(&mut steady.hz.0)
                .range(0.1..=10.0)
                .unit("a second")
                .show(ui);
            ui.label(theme::muted("losing"));
            NumberField::new(&mut steady.damping)
                .range(0.0..=1.0)
                .show(ui);
        });
        ui.end_row();
    }
    match (hold, steady) {
        (Some(PropHold::Steady(held)), Some(steady)) => *held = steady,
        (Some(PropHold::Strapped(kept) | PropHold::Hangs(kept)), steady) => {
            *kept = KeptOff {
                at: steady.map(|steady| steady.at),
                hz: steady.map(|steady| steady.hz),
                damping: steady.map(|steady| steady.damping),
            };
        }
        _ => {}
    }
}

fn hold_words(kind: Option<PropHoldKind>) -> &'static str {
    match kind {
        None => "In the fist",
        Some(PropHoldKind::Strapped) => "Strapped to the arm",
        Some(PropHoldKind::Hangs) => "Hanging",
        Some(PropHoldKind::Steady) => "Steady in the fist",
    }
}

/// A body holding the item on the stage, in the chosen stance and clip.
fn stage_side(editor: &mut Editor, ui: &mut Ui, key: &str, stance_path: &str, grip: Grip) {
    let Some(content) = editor.loaded() else {
        return;
    };
    let bodies: Vec<(String, &ActorModel)> = content
        .table::<BodyDef>()
        .iter()
        .filter_map(|(id, _)| {
            let model = ActorModel::loaded(&content, id)?;
            (!model.hands().is_empty()).then(|| (id.path(&content).to_owned(), model))
        })
        .collect();
    let view = &editor.views.item.view_mut(key).wield;
    let of_a_player = || {
        let settings = content.try_built::<GameSettings>()?;
        let class = settings.player.classes.first()?.get(&content);
        let body = class.look.laid(&content)?.body;
        Some(body.path(&content).to_owned())
    };
    let known = |path: &String| bodies.iter().any(|(known, _)| known == path);
    let mut body_path = (view.body.clone().filter(known))
        .or_else(|| of_a_player().filter(known))
        .or_else(|| bodies.first().map(|(path, _)| path.clone()));
    let mut stance = view.stance.clone().or_else(|| Some(stance_path.to_owned()));
    let mut shown = view.shown.clone();
    let Some((_, model)) = body_path
        .as_ref()
        .and_then(|path| bodies.iter().find(|(known, _)| known == path))
    else {
        form::hint(ui, "No body has hands, so nothing holds the item.");
        return;
    };
    let choices = PlayedMotion::every(model, None);
    ui.horizontal(|ui| {
        ui.label(theme::muted("on"));
        let named = body_path.as_ref().map(|path| editor.name_of(path));
        controls::combo(("wield-body", key))
            .selected_text(named.unwrap_or_default())
            .width(170.0)
            .show_ui(ui, |ui| {
                for (path, _) in &bodies {
                    let name = editor.name_of(path);
                    ui.selectable_value(&mut body_path, Some(path.clone()), name);
                }
            });
        ui.label(theme::muted("stance"));
        controls::combo(("wield-stage-stance", key))
            .selected_text(stance.as_deref().map_or("always".to_owned(), in_words))
            .width(150.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut stance, None, "always");
                for (id, def) in content.table::<StanceRow>().iter() {
                    let path = id.path(&content).to_owned();
                    ui.selectable_value(&mut stance, Some(path), def.shown_name());
                }
            });
        ui.label(theme::muted("plays"));
        controls::combo(("wield-shown", key))
            .selected_text(shown.label())
            .width(140.0)
            .show_ui(ui, |ui| {
                for choice in &choices {
                    ui.selectable_value(&mut shown, choice.clone(), choice.label());
                }
            });
    });
    let view = &mut editor.views.item.view_mut(key).wield;
    if body_path != view.body || stance != view.stance || shown != view.shown {
        view.body = body_path.clone();
        view.stance = stance.clone();
        view.shown = shown.clone();
        view.scrub.restart();
    }
    let stance_id = stance
        .as_deref()
        .and_then(|path| content.by_path::<StanceRow>(path));
    let resolved = model.resolve(stance_id, &shown.motion, shown.pose, 0);
    let clip = Some((
        StageClip::played(model.rig(), resolved.played),
        resolved.length.millis(),
    ));
    cues::advance(
        ui,
        &mut editor.views.item.view_mut(key).wield.scrub,
        clip.as_ref().map(|(_, length)| *length),
    );
    let scrub = &editor.views.item.view_mut(key).wield.scrub;
    let playhead = scrub.playhead;
    let crossed = scrub.crossed(resolved.cues, resolved.length.millis());
    let props: Vec<StandingProp> = content
        .by_path::<ItemDef>(key)
        .map(|item| {
            let shown = held::listed(&content, model.hands().len(), &[item]).hands;
            render::hung(&content, model, &shown)
                .into_keys()
                .filter_map(|at| {
                    let hand = model.hands().get(at.index())?;
                    stage::prop_in_hand(&content, model, at, hand, item, &grip)
                })
                .collect()
        })
        .unwrap_or_default();
    let size = Vec2::new(ui.available_width(), ui.available_height() - 24.0);
    let mut state = std::mem::take(&mut editor.views.item.view_mut(key).wield.stage);
    let turntable = stage::turntable(
        editor,
        ui,
        &format!("wield:{key}"),
        size,
        &mut state,
        Pictured::Stage,
    );
    editor.views.item.view_mut(key).wield.stage = state;
    if let Some(turntable) = turntable {
        let held = clip.as_ref().map(|_| playhead.seconds());
        let holds = !props.is_empty();
        let look = appearance::look(&content, &Appearance::of(model.id()), &BTreeMap::new());
        let mut standing = stage::standing(
            model.dressed(&look),
            clip.map(|(clip, _)| clip),
            held,
            crossed,
            props,
        );
        standing.layers = holds.then(|| stage::holding(model.id(), stance_id));
        turntable.stand(editor, ui, vec![standing], stage::StageLight::default());
    }
    form::hint(ui, cues::KEYS);
}

/// Which bodies show the item, which wear it unseen, and which do something of their own with it.
pub fn inspect(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        return;
    };
    let Some(item) = content.by_path::<ItemDef>(key) else {
        return;
    };
    let Some((stance, _)) = item.get(&content).wear(&content).and_then(Wear::grasp) else {
        return;
    };
    let def = stance.get(&content);
    panel::titled_tile(ui, false, "In the hand", |ui| {
        let taken = def.held_in.hands() as usize;
        form::kv_text(ui, "Held in", held_in(def.held_in));
        for (id, _) in content.table::<BodyDef>().iter() {
            let Some(model) = ActorModel::loaded(&content, id) else {
                continue;
            };
            let shows = match model.hands().len() {
                hands if hands >= taken => "shows it",
                0 => "has no hands, and wears it unseen",
                _ => "has too few hands, and wears it unseen",
            };
            let own = if model.has_stance(stance) {
                format!("plays its own {}", def.shown_name().to_lowercase())
            } else {
                "plays what it always does".to_owned()
            };
            let said = format!("{} · {shows} · {own}", id.name(&content));
            ui.label(RichText::new(said).size(12.5));
        }
    });
}

/// Where a stance has its thing held, in the words its table has for it.
fn held_in(held: HeldIn) -> &'static str {
    match held {
        HeldIn::MainHand => "Main hand",
        HeldIn::OffHand => "Off hand",
        HeldIn::EitherHand => "Either hand",
        HeldIn::BothHands => "Both hands",
        HeldIn::BothHandsOff => "Both hands, hanging from the off hand",
        HeldIn::AnyTwoHands => "Any two free hands",
        HeldIn::AnyTwoHandsLast => "Any two free hands, hanging from the second",
    }
}

fn set_wield_as(
    editor: &mut Editor,
    key: &str,
    stance: &str,
    grip: Grip,
    edit: ContentEdit,
) -> bool {
    let Some(stance) = editor
        .reader()
        .and_then(|reader| reader.id_of::<StanceRow>(stance))
    else {
        editor.warn(format!("{stance} is not a stance"));
        return false;
    };
    let hung = editor.read::<ItemDef>(key).and_then(Result::ok);
    let category = hung
        .as_ref()
        .and_then(|item| super::category_of(editor, item));
    let held = hung
        .as_ref()
        .zip(category.as_deref())
        .and_then(|(item, category)| item.wear_as(category)?.grasp())
        .map(|(held, _)| held);
    editor.change(edit, key, |item: &mut ItemDef| {
        if held.is_some() {
            item.hang((held != Some(stance)).then_some(stance), grip);
        }
        Ok(())
    })
}
