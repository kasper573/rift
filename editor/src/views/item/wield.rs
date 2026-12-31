//! A held item in the hand of a body, in any stance and clip, by the grip it has.

use std::collections::BTreeMap;

use engine::core::content::{Content, ContentFile, NamedContent};
use engine::systems::actor::render;
use engine::systems::actor::stance::{StanceId, StanceRow};
use engine::systems::actor::{ActorModel, Appearance, BodyDef, held};
use engine::systems::area::Pictured;
use engine::systems::item::{Grip, ItemDef, Wear};
use ui::egui::{Ui, Vec2};
use ui::{controls, face, link};

use super::{grip, propose};
use crate::app::Editor;
use crate::play;
use crate::project::ContentEdit;
use crate::shown::{self, ShownPreview};
use crate::views::area::viewport::{StageClip, StandingProp};
use crate::views::body::motion::PlayedMotion;
use crate::views::cues::Scrub;
use crate::views::options;
use crate::views::stage::{self, StageState};

/// What the stage of a held item shows: a body, by its path, in a stance by its word, playing
/// anything it plays.
#[derive(Default)]
pub struct WieldView {
    pub body: Option<String>,
    /// The stance it is held in, once one is picked: the one its category has until then.
    pub stance: Option<Option<String>>,
    pub shown: PlayedMotion,
    pub scrub: Scrub,
    /// Whether a handle of its grip is held: the hand stands still for it to be fitted on.
    gripped: bool,
    /// The stage, once a body is stood on it, framing as much as that body is tall.
    pub stage: Option<StageState>,
}

/// What a held item is shown by: the bodies that can hold it, each with what it is called, and which
/// of them does, in what stance.
struct HeldBy {
    content: Content,
    bodies: Vec<(String, String)>,
    body: String,
    stance: Option<String>,
    grip: Grip,
}

impl HeldBy {
    fn of(editor: &mut Editor, key: &str, row: &ItemDef) -> Option<HeldBy> {
        let category = super::category_of(editor, row);
        let (stance, grip) = category
            .as_deref()
            .and_then(|category| row.wear_as(category))
            .and_then(Wear::grasp)
            .map(|(stance, grip)| (stance, *grip))?;
        let stance = editor.reader()?.path_of(stance)?.to_owned();
        let content = editor.loaded()?;
        let bodies: Vec<(String, String)> = content
            .table::<BodyDef>()
            .iter()
            .filter(|(id, _)| {
                let model = ActorModel::loaded(&content, *id);
                model.is_some_and(|model| !model.hands().is_empty())
            })
            .map(|(id, _)| id.path(&content).to_owned())
            .map(|path| (path.clone(), editor.name_of(&path)))
            .collect();
        let played = play::played_body(editor, &content);
        let known = |path: &String| bodies.iter().any(|(known, _)| known == path);
        let view = &editor.views.item.view_mut(key).wield;
        let picked = view.body.clone().filter(known);
        let body = picked
            .or_else(|| Some(played).filter(known))
            .or_else(|| bodies.first().map(|(path, _)| path.clone()))?;
        let stance = view.stance.clone().unwrap_or(Some(stance));
        Some(HeldBy {
            content,
            bodies,
            body,
            stance,
            grip,
        })
    }

    fn model(&self) -> Option<&ActorModel> {
        let body = self.content.by_path::<BodyDef>(&self.body)?;
        ActorModel::loaded(&self.content, body)
    }

    fn stance_id(&self) -> Option<StanceId> {
        self.content.by_path::<StanceRow>(self.stance.as_deref()?)
    }
}

impl WieldView {
    /// Has whoever holds the item move so.
    pub(super) fn show(&mut self, motion: PlayedMotion) {
        if motion != self.shown {
            self.shown = motion;
            self.scrub.restart();
        }
    }
}

/// How whoever holds the item can move, each with what it is called.
pub(super) fn motions(
    editor: &mut Editor,
    key: &str,
    row: &ItemDef,
) -> Vec<(PlayedMotion, String)> {
    let held = HeldBy::of(editor, key, row);
    let choices = held.as_ref().and_then(HeldBy::model);
    let choices = choices.map_or_else(Vec::new, |model| PlayedMotion::every(model, None));
    let named = choices.into_iter();
    named
        .map(|choice| {
            let label = choice.label().to_owned();
            (choice, label)
        })
        .collect()
}

/// The rows that pick who holds the item and in what stance, and what is told of how it is held.
pub fn options(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef) {
    let Some(mut held) = HeldBy::of(editor, key, row) else {
        return;
    };
    let bodies = std::mem::take(&mut held.bodies);
    options::pick(ui, "On", &bodies, &mut held.body);
    let stances = held.content.table::<StanceRow>().iter().map(|(id, def)| {
        let path = id.path(&held.content).to_owned();
        (Some(path), def.shown_name().to_owned())
    });
    let stances: Vec<(Option<String>, String)> = std::iter::once((None, "none".to_owned()))
        .chain(stances)
        .collect();
    options::pick(ui, "Stance", &stances, &mut held.stance);
    let view = &mut editor.views.item.view_mut(key).wield;
    view.body = Some(held.body.clone());
    view.stance = Some(held.stance.clone());
    let made = (held.stance_id()).map_or_else(Vec::new, |id| made_of(&held.content, id));
    if let Some(row) = held.stance.as_deref().filter(|_| !made.is_empty()) {
        ui.horizontal_wrapped(|ui| {
            ui.label(face::small_faint(made.join(" · ")));
            let link = controls::link(ui, "Change it in the rules");
            if let Some(press) = link::pressed(&link) {
                editor.follow(press, |editor| editor.open_row(StanceRow::TABLE, row));
            }
        });
    }
    if let Some(grip) = proposed(ui, &held.content, key, &held.grip) {
        grip_by(editor, key, grip);
    }
}

/// The body holding the item on the stage, in the chosen stance and motion.
pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &ItemDef, size: Vec2) {
    let Some(by) = HeldBy::of(editor, key, row) else {
        stage::impossible(ui, size, "No body in the game has hands to hold it.");
        return;
    };
    let (Some(model), content, grip) = (by.model(), &by.content, by.grip) else {
        return;
    };
    let stance_id = by.stance_id();
    let paused = editor.views.toggles.is_paused(key);
    let wield = &mut editor.views.item.view_mut(key).wield;
    let shown = wield.shown.clone();
    let resolved = model.resolve(stance_id, &shown.motion, shown.pose, 0);
    let clip = Some((
        StageClip::played(model.rig(), resolved.played),
        resolved.length.millis(),
    ));
    if std::mem::take(&mut wield.gripped) || paused {
        wield.scrub.stand();
    } else {
        let once = shown.motion.once();
        wield.scrub.advance(ui, resolved.length.millis(), once);
    }
    let playhead = wield.scrub.playhead;
    let crossed = (wield.scrub).crossed(resolved.cues, resolved.length.millis());
    let props: Vec<StandingProp> = content
        .by_path::<ItemDef>(key)
        .map(|item| {
            let shown = held::listed(content, model.hands().len(), &[item]).hands;
            render::hung(content, model, &shown)
                .into_keys()
                .filter_map(|at| {
                    let hand = model.hands().get(at.index())?;
                    stage::prop_in_hand(content, model, at, hand, item, &grip)
                })
                .collect()
        })
        .unwrap_or_default();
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
                editor.views.item.view_mut(key).wield.gripped = true;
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
            content,
            (&Appearance::of(model.id()), &BTreeMap::new()),
            clip.map(|(clip, _)| clip),
            held,
            crossed,
            props,
        );
        standing.layers = holds.then(|| stage::holding(model.id(), stance_id));
        let lit = options::light(editor, turntable.canvas.area());
        turntable.stand(editor, ui, vec![standing], lit);
    }
    if let Some(grip) = gripped {
        grip_by(editor, key, grip);
    }
}

/// Has the item at `key` held by `grip`.
fn grip_by(editor: &mut Editor, key: &str, grip: Grip) {
    let label = format!("Grip {}", editor.name_of(key));
    editor.change(
        ContentEdit::new(label).merging(),
        key,
        |item: &mut ItemDef| {
            item.grip_by(grip);
            Ok(())
        },
    );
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
