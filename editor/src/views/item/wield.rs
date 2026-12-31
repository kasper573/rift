//! A held item in the hand of a body, in any stance and clip, by the grip it has.

use std::collections::BTreeMap;

use engine::core::content::{Content, ContentFile, NamedContent};
use engine::systems::actor::render;
use engine::systems::actor::stance::{StanceId, StanceRow};
use engine::systems::actor::{ActorModel, Appearance, BodyDef, held};
use engine::systems::area::Pictured;
use engine::systems::item::{Grip, ItemDef, Wear};
use ui::egui::{self, Ui, Vec2};
use ui::{controls, face, form, link};

use super::{grip, propose};
use crate::app::Editor;
use crate::does::run;
use crate::play;
use crate::project::ContentEdit;
use crate::shown::{self, ShownPreview};
use crate::views::area::viewport::{StageClip, StandingProp};
use crate::views::body::motion::PlayedMotion;
use crate::views::cues::{self, Scrub};
use crate::views::stage::{self, StageState};
use crate::views::steps;

const ASKED: f32 = 190.0;

/// What the stage of a held item shows: a body, by its path, in a stance by its word, playing
/// anything it plays.
pub struct WieldView {
    pub body: Option<String>,
    pub stance: Option<String>,
    pub shown: PlayedMotion,
    /// Held still until a clip is asked for or played: a grip is fitted on a hand that stays.
    pub scrub: Scrub,
    /// The stage, once a body is stood on it, framing as much as that body is tall.
    pub stage: Option<StageState>,
}

impl Default for WieldView {
    fn default() -> WieldView {
        WieldView {
            body: None,
            stance: None,
            shown: PlayedMotion::default(),
            scrub: Scrub::still(),
            stage: None,
        }
    }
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
    stage_side(editor, ui, key, &stance_path, grip);
}

/// The body holding the item on the stage, in the chosen stance and clip.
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
    let played = play::played_body(editor, &content);
    let names: Vec<String> = bodies
        .iter()
        .map(|(path, _)| editor.name_of(path))
        .collect();
    let stances = content.table::<StanceRow>();
    let stance_named = |path: &str| {
        let id = content.by_path::<StanceRow>(path);
        id.map_or_else(String::new, |id| id.get(&content).shown_name().to_owned())
    };
    let body_named = |path: &str| {
        let at = bodies.iter().position(|(known, _)| known == path);
        at.map_or("", |at| names[at].as_str())
    };
    let plays = run::setup_of(editor, ui, ItemDef::TABLE, key);
    let player = plays.map(|setup| steps::run::body_of(&content, &setup));
    let player = player.map(|body| body.path(&content).to_owned());
    let view = &editor.views.item.view_mut(key).wield;
    let known = |path: &String| bodies.iter().any(|(known, _)| known == path);
    let own = player.clone().filter(known);
    // Whoever plays with the item is who holds it.
    let is_picked = own.is_none();
    let mut body_path = own
        .or_else(|| view.body.clone().filter(known))
        .or_else(|| Some(played).filter(known))
        .or_else(|| bodies.first().map(|(path, _)| path.clone()));
    let mut stance = view.stance.clone().or_else(|| Some(stance_path.to_owned()));
    let mut shown = view.shown.clone();
    let Some((_, model)) = body_path
        .as_ref()
        .and_then(|path| bodies.iter().find(|(known, _)| known == path))
    else {
        let size = crate::stage::size(ui);
        stage::impossible(ui, size, "No body in the game has hands to hold it.");
        return;
    };
    let choices = PlayedMotion::every(model, None);
    let on_whom = |ui: &mut Ui| {
        controls::combo(("wield-body", key))
            .selected_text(body_path.as_deref().map(body_named).unwrap_or_default())
            .width(ASKED)
            .show_ui(ui, |ui| {
                for ((path, _), name) in bodies.iter().zip(&names) {
                    ui.selectable_value(&mut body_path, Some(path.clone()), name);
                }
            });
    };
    let stance_of = |path: Option<&str>| content.by_path::<StanceRow>(path?);
    let mut taken = None;
    egui::Panel::bottom("wield options")
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
        .show(ui, |ui| {
            form::hint(ui, cues::KEYS);
            if is_picked {
                form::kv(ui, "On", on_whom);
            }
            form::kv(ui, "Stance", |ui| {
                let held = stance.as_deref();
                controls::combo(("wield-stage-stance", key))
                    .selected_text(held.map_or_else(|| "none".to_owned(), stance_named))
                    .width(ASKED)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut stance, None, "none");
                        for (id, def) in stances.iter() {
                            let path = id.path(&content).to_owned();
                            ui.selectable_value(&mut stance, Some(path), def.shown_name());
                        }
                    });
            });
            form::kv(ui, "Motion", |ui| {
                controls::combo(("wield-shown", key))
                    .selected_text(shown.label())
                    .width(ASKED)
                    .show_ui(ui, |ui| {
                        for choice in &choices {
                            ui.selectable_value(&mut shown, choice.clone(), choice.label());
                        }
                    });
            });
            let made =
                stance_of(stance.as_deref()).map_or_else(Vec::new, |id| made_of(&content, id));
            if let Some(row) = stance.as_deref().filter(|_| !made.is_empty()) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(face::small_faint(made.join(" · ")));
                    let link = controls::link(ui, "Change it in the rules");
                    if let Some(press) = link::pressed(&link) {
                        editor.follow(press, |editor| editor.open_row(StanceRow::TABLE, row));
                    }
                });
            }
            if shown.motion.once() {
                ui.horizontal(|ui| editor.views.toggles.rounds.options(ui));
            }
            taken = proposed(ui, &content, key, &grip);
        });
    let stance_id = stance_of(stance.as_deref());
    let view = &mut editor.views.item.view_mut(key).wield;
    if shown != view.shown {
        view.shown = shown.clone();
        view.scrub.restart();
    }
    if is_picked {
        view.body = body_path.clone();
    }
    view.stance = stance.clone();
    let resolved = model.resolve(stance_id, &shown.motion, shown.pose, 0);
    let clip = Some((
        StageClip::played(model.rig(), resolved.played),
        resolved.length.millis(),
    ));
    let rounds = editor.views.toggles.rounds;
    cues::advance(
        ui,
        &mut editor.views.item.view_mut(key).wield.scrub,
        clip.as_ref().map(|(_, length)| *length),
        shown.motion.once().then_some(rounds),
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
    let size = Vec2::new(ui.available_width(), ui.available_height());
    let view_key = format!("wield:{key}");
    let kept = editor.views.item.view_mut(key).wield.stage.take();
    let mut state =
        kept.unwrap_or_else(|| StageState::framing_body(model.hitbox(), model.hovers()));
    let turntable = stage::turntable(editor, ui, &view_key, size, &mut state, Pictured::Stage);
    editor.views.item.view_mut(key).wield.stage = Some(state);
    let mut gripped = None;
    let plays = shown.label();
    if let Some(turntable) = turntable {
        let hand = props
            .first()
            .and_then(|prop| model.hands().get(prop.hand.index()));
        let joint = editor.views.area.viewports.holding(&view_key);
        if let (Some(hand), Some(joint)) = (hand, joint) {
            let through = joint * render::gripping_frame(model, hand);
            let (dragged, handles) =
                grip::handles(&mut turntable.over(ui), turntable.rect, through, &grip);
            gripped = dragged;
            if handles.iter().any(|handle| handle.picked) {
                editor.views.item.view_mut(key).wield.scrub.playing = false;
            }
            shown::preview(
                ui.ctx(),
                ShownPreview {
                    rect: turntable.rect,
                    plays: Some(plays),
                    handles,
                    pieces: Vec::new(),
                    run: None,
                },
            );
        }
        let held = clip.as_ref().map(|_| playhead.seconds());
        let holds = !props.is_empty();
        let mut standing = stage::standing(
            &content,
            (&Appearance::of(model.id()), &BTreeMap::new()),
            clip.map(|(clip, _)| clip),
            held,
            crossed,
            props,
        );
        standing.layers = holds.then(|| stage::holding(model.id(), stance_id));
        turntable.stand(editor, ui, vec![standing], stage::StageLight::default());
    }
    if let Some(gripped) = gripped.or(taken) {
        let label = format!("Grip {}", editor.name_of(key));
        editor.change(
            ContentEdit::new(label).merging(),
            key,
            |item: &mut ItemDef| {
                item.grip_by(gripped);
                Ok(())
            },
        );
    }
}

/// The grip a press takes for the item at `key`, which has none yet, where something tells of one.
fn proposed(ui: &mut Ui, content: &Content, key: &str, grip: &Grip) -> Option<Grip> {
    let item = content
        .by_path::<ItemDef>(key)
        .filter(|_| grip.is_identity())?;
    let (proposed, why) = propose::proposed(content, item)?;
    let taken = ui.horizontal_wrapped(|ui| {
        let taken = controls::button(ui, "Take a proposed grip").clicked();
        ui.label(face::small_faint(why));
        taken
    });
    taken.inner.then_some(proposed)
}

/// What each pair of things held at once, one of them in `stance`, puts their holder in.
fn made_of(content: &Content, stance: StanceId) -> Vec<String> {
    let name = |id: StanceId| id.get(content).shown_name();
    let rows = content.table::<StanceRow>().iter();
    rows.flat_map(|(_, row)| {
        let pairs = row.pairs().iter().filter(|pair| pair.contains(&stance));
        pairs.map(|[first, second]| {
            format!(
                "{} and {} make {}",
                name(*first),
                name(*second),
                row.shown_name()
            )
        })
    })
    .collect()
}
