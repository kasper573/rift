//! The stage of a body's page: the body doing what the page has marked, wearing what was clicked
//! there and what is tried on it, its layers running as they do in the game. A body in a gait walks
//! a loop round the middle with the camera following it, so its feet cover ground.

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use bevy::prelude::Quat;
use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::render::WorldPlace;
use engine::core::units::Meters;
use engine::systems::GameSettings;
use engine::systems::actor::body::{BodyDef, HITBOX_HEIGHTS, HITBOX_RADII};
use engine::systems::actor::model::cues_of;
use engine::systems::actor::skeleton::{ClipName, EquipmentSlot, LocalOffset, LocalTurn, MoveName};
use engine::systems::actor::stance::{self, StanceId, StanceRow};
use engine::systems::actor::{ActorModel, Appearance, LookDef, Motion, Pose, appearance, held};
use engine::systems::area::Pictured;
use engine::systems::item::{ItemDef, ItemId, Wear};
use ui::egui::{self, Rect, Ui, UiBuilder, Vec2};
use ui::input::NumberField;
use ui::{chip, controls, face, form, menu, sheet};

use super::grips::{self, Handle, HandleOf};
use super::hitbox;
use super::staged::{self, Staged};
use super::{BodyClip, Chosen, Tried, clips_of};
use crate::app::Editor;
use crate::project::ContentEdit;
use crate::shown::{self, ShownHandle, ShownPreview};
use crate::views::area::viewport::{StageClip, StageLayers, StandingActor};
use crate::views::{cues, stage as view_stage};

/// How far from the middle of the stage a body walks its loop.
const LOOP: f64 = 1.2;

/// Draws the stage of the body at `key`, read as `row`, over the upper part of the room `ui` has.
/// Gives the clip it plays.
pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str, row: &BodyDef) -> Option<BodyClip> {
    let (content, id) = super::built(editor, key)?;
    let model = ActorModel::get(&content, id);
    let tried = tried_on(editor, key, &content, model);
    let view = editor.views.body.views.view(key);
    let stance = tried.stance.or_else(|| {
        let word = view.stance.as_deref()?;
        content.by_path::<StanceRow>(word)
    });
    let shown = view.shown.clone();
    let resolved = model.resolve(stance, &shown.motion, shown.pose, 0);
    let name = view.clip.clone().unwrap_or_else(|| resolved.clip.clone());
    let playing = {
        let Editor { project, views, .. } = &mut *editor;
        let clips = clips_of(&project.as_ref()?.files, &mut views.gltfs, row);
        clips.into_iter().find(|clip| clip.name == name)
    };
    let view = editor.views.body.views.view_mut(key);
    let length = playing.as_ref().map(|clip| clip.length.millis());
    cues::advance(ui, &mut view.scrub, length);
    let playhead = view.scrub.playhead;
    let marks = row.marks.get(&name).cloned().unwrap_or_default();
    let crossed = length.map_or_else(Vec::new, |length| {
        view.scrub.crossed(&cues_of(&marks), length)
    });
    let gait = matches!(shown.motion, Motion::Action(action) if action.moves());
    let pace = marks.pace.filter(|_| gait);
    if let Some(pace) = pace
        && view.scrub.playing
    {
        let dt = f64::from(ui.input(|input| input.stable_dt).min(0.1));
        view.walked = (view.walked + pace.0.0 * dt) % (TAU * LOOP);
        ui.ctx().request_repaint();
    }
    let place = around(view.walked / LOOP, pace.is_some());
    view.stage.following = place.at - view_stage::center();
    let mut state = std::mem::take(&mut view.stage);
    let size = Vec2::new(
        ui.available_width(),
        (ui.available_height() * 0.5).max(140.0),
    );
    let turntable = view_stage::turntable(
        editor,
        ui,
        &format!("body:{key}"),
        size,
        &mut state,
        Pictured::Stage,
    );
    editor.views.body.views.view_mut(key).stage = state;
    let turntable = turntable?;
    let clip = playing.as_ref().map(|clip| clip.on_stage(row));
    let rig = model.rig().tree.clone();
    let pose = clip
        .as_ref()
        .and_then(|clip| staged::pose_of(editor, &rig, clip, playhead.seconds().0));
    let staged = staged::place(
        turntable.rect,
        turntable.response.clone(),
        turntable.canvas.clone(),
        &rig,
        pose.as_deref(),
        place.transform(&turntable.canvas.origin()).to_matrix(),
    );
    let mut handles = grips::of_body(row);
    let plays = playing.as_ref().map(|clip| &clip.name);
    let dragging = touch(
        editor,
        &turntable.over(ui),
        key,
        row,
        &staged,
        &mut handles,
        (place.at, plays),
    );
    if dragging {
        editor.views.toggles.turning = false;
    }
    let mut hands = model.hands().to_vec();
    for handle in &handles {
        if let HandleOf::Hand(index) = handle.of
            && let Some(hand) = hands.get_mut(index)
        {
            hand.offset = handle.at.offset;
            hand.turn = handle.at.turn;
        }
    }
    let props = view_stage::props(&content, model, &hands, &tried.held);
    let stepped = crossed.iter().any(|cue| cue.step);
    let look = appearance::look(&content, &tried.look, &tried.worn);
    let mut standing = view_stage::standing(
        model,
        model.dressed(&look),
        clip,
        playing.as_ref().map(|_| playhead.seconds()),
        crossed,
        props,
    );
    standing.place = place;
    standing.layers = Some(StageLayers {
        body: id,
        action: shown.motion.action(),
        stance,
        stepped,
    });
    let mut cast = vec![standing];
    if editor.views.body.views.view(key).tried == Some(Tried::Rider) {
        let seat = handles.iter().find(|handle| handle.of == HandleOf::Seat);
        cast.extend(seat.and_then(|seat| rider(&content, row, &staged, seat)));
    }
    let rect = turntable.rect;
    turntable.stand(editor, ui, cast, view_stage::StageLight::default());
    over(editor, ui, key, row, rect);
    playing
}

/// What is tried on the body, as it wears and holds it.
struct TriedOn {
    look: Appearance,
    worn: BTreeMap<EquipmentSlot, ItemId>,
    held: BTreeMap<stance::HandIndex, ItemId>,
    stance: Option<StanceId>,
}

fn tried_on(editor: &Editor, key: &str, content: &Content, model: &ActorModel) -> TriedOn {
    let view = editor.views.body.views.view(key);
    let wears = view.wears.values().cloned().collect();
    let look = LookDef {
        wears: Some(wears),
        ..LookDef::of(model.id())
    };
    let mut on = TriedOn {
        look: look.resolve(content),
        worn: BTreeMap::new(),
        held: BTreeMap::new(),
        stance: None,
    };
    let item = match &view.tried {
        Some(Tried::Item(path)) => content.by_path::<ItemDef>(path),
        Some(Tried::Rider) | None => None,
    };
    let Some(item) = item else {
        return on;
    };
    match item.get(content).wear(content) {
        Some(Wear::Worn { slot, .. }) => {
            on.worn.insert(slot.clone(), item);
        }
        Some(Wear::Held { .. } | Wear::Tool { .. }) => {
            on.held = held::listed(content, model.hands().len(), &[item]).hands;
            on.stance = stance::of_hands(content, &on.held);
        }
        None => {}
    }
    on
}

/// A new character sitting where `seat` is on the body as `staged` has it.
fn rider(
    content: &Content,
    row: &BodyDef,
    staged: &Staged,
    seat: &Handle,
) -> Option<StandingActor> {
    let ridden = row.ridden.as_ref()?;
    let settings = content.try_built::<GameSettings>()?;
    let class = settings.player.classes.first()?.get(content);
    let look = class.look.resolve(content);
    let model = ActorModel::loaded(content, look.body)?;
    let sits = Motion::Move(MoveName::new(ridden.rides.as_str()));
    let clip = model.standing_clip(None, &sits, Pose::Idle);
    let joint = staged.joint(seat.at.joint.as_str())?;
    let sits = staged.in_scene(joint) * grips::frame_of(seat);
    let (_, rotation, at) = sits.to_scale_rotation_translation();
    let ground = staged.canvas.origin().ground_pos(at);
    let stands = view_stage::standing(
        model,
        model.dressed(&appearance::look(content, &look, &BTreeMap::new())),
        Some(StageClip::played(model.rig(), clip)),
        None,
        Vec::new(),
        Vec::new(),
    );
    Some(StandingActor {
        place: WorldPlace {
            rotation,
            ..WorldPlace::at(ground, Meters(f64::from(at.y)))
        },
        ..stands
    })
}

/// The hitbox and the handles over the stage, picked by a click and dragged: `handles` are left as
/// a drag under way has them. Says whether one is dragged, so the stage keeps still.
fn touch(
    editor: &mut Editor,
    ui: &Ui,
    key: &str,
    row: &BodyDef,
    staged: &Staged,
    handles: &mut [Handle],
    (at, plays): (Pos<Meters>, Option<&ClipName>),
) -> bool {
    let toggles = &editor.views.toggles;
    let (hitbox_shown, grips_shown) = (toggles.hitbox, toggles.grips);
    let view = editor.views.body.views.view_mut(key);
    if !hitbox_shown {
        view.hitbox.let_go();
    }
    view.chosen = view.chosen.filter(|chosen| match chosen {
        Chosen::Hitbox => hitbox_shown,
        Chosen::Handle(of) => grips_shown && handles.iter().any(|handle| handle.of == *of),
    });
    let chosen = view.chosen;
    let sized = if hitbox_shown {
        hitbox::overlay(
            ui,
            &staged.canvas,
            &staged.response,
            at,
            row.hitbox.into(),
            chosen == Some(Chosen::Hitbox),
            &mut view.hitbox,
        )
    } else {
        hitbox::Touched::default()
    };
    view.grips.work_on(handles);
    let handle = match chosen {
        Some(Chosen::Handle(of)) => Some(of),
        _ => None,
    };
    let touched = if grips_shown {
        grips::overlay(editor, ui, key, staged, handles, handle)
    } else {
        grips::Touched::default()
    };
    let named = |of: HandleOf| match of {
        HandleOf::Hand(index) => row.hands.get(index).map_or("Hand", |hand| &hand.name),
        HandleOf::Seat => "Seat",
    };
    let hitbox_handles = (sized.handles.iter()).map(|&(of, at)| ShownHandle {
        moves: of.moves().to_owned(),
        picked: chosen == Some(Chosen::Hitbox),
        at,
    });
    shown::preview(
        ui.ctx(),
        ShownPreview {
            rect: staged.rect,
            plays: plays.map(ToString::to_string),
            handles: (touched.origins.iter())
                .map(|&(of, at)| ShownHandle {
                    moves: named(of).to_owned(),
                    picked: handle == Some(of),
                    at,
                })
                .chain(hitbox_handles)
                .collect(),
            pieces: Vec::new(),
            run: None,
        },
    );
    let view = editor.views.body.views.view_mut(key);
    let clicked = staged.response.clicked() && !touched.claims_click;
    view.chosen = match (touched.picked, sized.picked) {
        (Some(of), _) => Some(Chosen::Handle(of)),
        (None, true) => Some(Chosen::Hitbox),
        (None, false) if clicked => None,
        (None, false) => view.chosen,
    };
    let dragging = view.hitbox.dragging();
    if let Some(sized) = sized.sized {
        super::set_hitbox(editor, key, sized);
    }
    if let Some(kept) = touched.kept {
        set_handle(editor, key, kept);
    }
    dragging
}

/// Has the body at `key` hold its hand or seat where `handle` is.
pub fn set_handle(editor: &mut Editor, key: &str, handle: Handle) -> bool {
    let named = editor.name_of(key);
    let label = match handle.of {
        HandleOf::Hand(_) => format!("Move a hand of {named}"),
        HandleOf::Seat => format!("Move the seat of {named}"),
    };
    editor.change(
        ContentEdit::new(label).merging(),
        key,
        |body: &mut BodyDef| {
            match handle.of {
                HandleOf::Hand(index) => {
                    let hand = body.hands.get_mut(index).ok_or("the hand is gone")?;
                    hand.at = handle.at;
                }
                HandleOf::Seat => {
                    let ridden = body.ridden.as_mut().ok_or("nobody rides it any more")?;
                    ridden.seat = handle.at;
                }
            }
            Ok(())
        },
    )
}

/// What stands over the picture: what is tried on the body with a way to try another, and the
/// numbers of what is picked.
fn over(editor: &mut Editor, ui: &mut Ui, key: &str, row: &BodyDef, rect: Rect) {
    let inner = rect.shrink(8.0);
    let mut top = ui.new_child(
        UiBuilder::new()
            .id_salt(("body tried", key))
            .max_rect(inner)
            .layout(egui::Layout::right_to_left(egui::Align::Min)),
    );
    trying(editor, &mut top, key, row);
    let foot = Rect::from_min_max(egui::pos2(inner.min.x, inner.max.y - NOTE_LINE), inner.max);
    let mut foot = ui.new_child(
        UiBuilder::new()
            .id_salt(("body numbers", key))
            .max_rect(foot)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    numbers(editor, &mut foot, key, row);
    let stands = editor
        .project
        .as_ref()
        .map(|project| project.files.revision());
    if let Some((told_at, refused)) = &editor.views.body.views.view(key).hitbox_refused
        && Some(*told_at) == stands
    {
        let room = Rect::from_min_max(
            inner.min,
            egui::pos2(inner.max.x, inner.max.y - NOTE_LINE - 6.0),
        );
        let mut over = ui.new_child(
            UiBuilder::new()
                .id_salt(("hitbox refused", key))
                .max_rect(room)
                .layout(egui::Layout::bottom_up(egui::Align::Min)),
        );
        sheet::note(&mut over, NOTE, |ui| {
            form::error_line(ui, Some(refused));
        });
    }
}

fn trying(editor: &mut Editor, ui: &mut Ui, key: &str, row: &BodyDef) {
    let Some(content) = editor.loaded() else {
        return;
    };
    let mut tried = editor.views.body.views.view(key).tried.clone();
    sheet::note(ui, NOTE, |ui| {
        ui.horizontal(|ui| {
            menu::button(ui, "Try an item or a rider", |ui| {
                menu::list(320.0).show(ui, |ui| {
                    if row.ridden.is_some() && menu::entry(ui, "A rider").clicked() {
                        tried = Some(Tried::Rider);
                        ui.close();
                    }
                    for (id, item) in content.table::<ItemDef>().iter() {
                        let worn = item.wear(&content).is_some();
                        if worn && menu::entry(ui, item.name.as_str()).clicked() {
                            tried = Some(Tried::Item(id.path(&content).to_owned()));
                            ui.close();
                        }
                    }
                });
            });
            let named = match &tried {
                Some(Tried::Item(path)) => Some(editor.name_of(path)),
                Some(Tried::Rider) => Some("A rider".to_owned()),
                None => None,
            };
            if let Some(named) = named
                && chip::closable(ui, &named).1
            {
                tried = None;
            }
        });
    });
    editor.views.body.views.view_mut(key).tried = tried;
}

/// The room round what a note over the stage holds, clear of the line drawn round its edge.
const NOTE: egui::Margin = egui::Margin::symmetric(12, 10);
/// How tall a note over the stage is that holds one line of controls.
const NOTE_LINE: f32 = controls::CONTROL_HEIGHT + 20.0;

/// How wide a number over the stage is.
const NUMBER: f32 = 76.0;

/// The hitbox by its two numbers, or the hand or seat that is picked by its six.
fn numbers(editor: &mut Editor, ui: &mut Ui, key: &str, row: &BodyDef) {
    sheet::note(ui, NOTE, |ui| {
        ui.horizontal(|ui| match editor.views.body.views.view(key).chosen {
            Some(Chosen::Handle(of)) => handle_numbers(editor, ui, key, row, of),
            Some(Chosen::Hitbox) | None => {
                let mut sized = row.hitbox;
                ui.label(face::small_faint("Hitbox: radius"));
                NumberField::new("hitbox radius", &mut sized.radius.0)
                    .range(HITBOX_RADII)
                    .unit("m")
                    .width(NUMBER)
                    .show(ui);
                ui.label(face::small_faint("height"));
                NumberField::new("hitbox height", &mut sized.height.0)
                    .range(HITBOX_HEIGHTS)
                    .unit("m")
                    .width(NUMBER)
                    .show(ui);
                if sized != row.hitbox {
                    super::set_hitbox(editor, key, sized.into());
                }
            }
        });
    });
}

fn handle_numbers(editor: &mut Editor, ui: &mut Ui, key: &str, row: &BodyDef, of: HandleOf) {
    let handles = grips::of_body(row);
    let Some(handle) = handles.iter().find(|handle| handle.of == of) else {
        return;
    };
    let named = match of {
        HandleOf::Hand(index) => row.hands.get(index).map_or("Hand", |hand| &hand.name),
        HandleOf::Seat => "Seat",
    };
    let mut edited = handle.clone();
    ui.label(face::small_faint(named));
    offset_field(ui, &mut edited.at.offset);
    turn_field(ui, &mut edited.at.turn);
    if edited != *handle {
        set_handle(editor, key, edited);
    }
}

/// How far something is from its joint, typed as three numbers; whether they changed.
pub(crate) fn offset_field(ui: &mut Ui, offset: &mut LocalOffset) -> bool {
    let [x, y, z] = &mut offset.0;
    NumberField::of("offset", [&mut x.0, &mut y.0, &mut z.0])
        .unit("m")
        .show(ui)
}

/// How something is turned from its joint, typed as three numbers; whether they changed.
pub(crate) fn turn_field(ui: &mut Ui, turn: &mut LocalTurn) -> bool {
    let [x, y, z] = &mut turn.0;
    NumberField::of("turn", [&mut x.0, &mut y.0, &mut z.0])
        .range(-180.0..=180.0)
        .unit("°")
        .show(ui)
}

/// Where a body stands `turned` radians round the loop, facing along it when it walks.
fn around(turned: f64, walking: bool) -> WorldPlace {
    let center = view_stage::center();
    if !walking {
        return WorldPlace::at(center, Meters(0.0));
    }
    let at = Pos::new(
        center.x + LOOP * turned.cos(),
        center.y + LOOP * turned.sin(),
    );
    WorldPlace {
        rotation: Quat::from_rotation_y(-turned as f32),
        ..WorldPlace::at(at, Meters(0.0))
    }
}
