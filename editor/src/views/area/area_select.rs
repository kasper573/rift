//! Character select, on the area the game shows it over: where its camera looks from, and the
//! numbered slots an account's characters wait in, whose order a saved character holds.

use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::render::{WorldPlace, facing_rotation};
use engine::core::units::{Degrees, Meters, Radians, Storey};
use engine::systems::actor::{Action, ActorModel, Appearance, BodyDef, BodyId, Motion, appearance};
use engine::systems::area::character_select::{CharacterPlace, Overlook};
use engine::systems::area::{Area, AreaDef, AreaId};
use engine::systems::class::ClassDef;
use ui::egui::{self, Ui};
use ui::field::{self, Choice, FieldRoom, FieldState};
use ui::fold::FoldCard;
use ui::glyph::Mark;
use ui::input::NumberField;
use ui::{chip, controls, face, form, menu};

use super::area_parts::{self, Part};
use super::camera::OrbitCamera;
use super::pins::{self, PinHit};
use super::viewport::{AlwaysShows, StageClip, StandingActor};
use super::{AreaSnapshot, area_fields, view_key};
use crate::app::Editor;
use crate::forms::{self, FormChange, FormCx};

/// Whether the game's settings name the area at `bundle` as the one character select shows.
pub fn is_named(editor: &Editor, bundle: &str) -> bool {
    let Some(project) = editor.project.as_ref() else {
        return false;
    };
    let named: Option<AreaId> =
        (project.settings().ok()).and_then(|settings| settings.interface.character_select_area);
    named.is_some() && named == project.reader().id_of::<AreaDef>(bundle)
}

/// Gives the area character select, its view the stage's and its one slot where the stage looks.
pub(super) fn add_character_select(editor: &mut Editor, bundle: &str) {
    let Some(area) = area_fields::read(editor, bundle) else {
        return;
    };
    let camera = camera(editor, bundle);
    let bundle = bundle.to_owned();
    once_seen(editor, camera, area.clone(), move |editor| {
        let overlook = viewed(&camera, &area, vec![slot_at(camera.target)]);
        area_fields::change(editor, "Add character select", &bundle, |area| {
            area.overlook = Some(overlook);
        });
    });
}

/// Takes character select off the area, which the game's settings must no longer name.
pub(super) fn take_character_select(editor: &mut Editor, bundle: &str) {
    if let Some(why) = kept_on(editor, bundle) {
        editor.warn(why);
        return;
    }
    area_fields::change(editor, "Take character select off", bundle, |area| {
        area.overlook = None;
    });
}

/// Sets the view character select looks from to the stage's; with a slot open, sets the side that
/// slot is seen from instead.
pub fn set_view(editor: &mut Editor, bundle: &str) {
    let Some(area) = area_fields::read(editor, bundle) else {
        return;
    };
    let Some(overlook) = area.overlook.clone() else {
        return;
    };
    let camera = camera(editor, bundle);
    let slot = open_slot_of(editor, bundle).filter(|&slot| slot < overlook.slots.len());
    let bundle = bundle.to_owned();
    once_seen(editor, camera, area.clone(), move |editor| {
        see_from(editor, &bundle, &camera, (&area, &overlook), slot);
    });
}

fn see_from(
    editor: &mut Editor,
    bundle: &str,
    camera: &OrbitCamera,
    (area, overlook): (&AreaDef, &Overlook),
    slot: Option<usize>,
) {
    let (label, set) = match slot {
        Some(slot) => {
            let place = &overlook.slots[slot];
            let eye = camera.eye(area.heights.at_hand()).0;
            let toward = Radians::of(eye - place.at);
            let from = (toward.0.to_degrees() - place.facing.0).rem_euclid(360.0);
            let mut set = overlook.clone();
            set.slots[slot].view = Degrees(from.round());
            (format!("Set the view of slot {}", slot + 1), set)
        }
        None => {
            let set = viewed(camera, area, overlook.slots.clone());
            ("Set the view of character select".to_owned(), set)
        }
    };
    area_fields::change(editor, &label, bundle, |area| area.overlook = Some(set));
}

/// Puts the stage's camera where character select looks from, seeing as widely.
pub fn look_through(editor: &mut Editor, bundle: &str) {
    let Some(area) = area_fields::read(editor, bundle) else {
        return;
    };
    let Some(overlook) = &area.overlook else {
        return;
    };
    let (overlook, bundle) = (overlook.clone(), bundle.to_owned());
    let (ground, spots) = (area.heights.clone(), [overlook.eye, overlook.target]);
    editor.once_known(&ground.clone(), &spots, move |editor| {
        let camera = OrbitCamera::looking_through(
            ground.at_hand(),
            (overlook.eye, overlook.eye_height),
            (overlook.target, overlook.target_height),
            overlook.fov,
        );
        editor.views.area.view_mut(&view_key(&bundle)).camera = camera;
    });
}

/// Adds a slot at the middle of the stage, last in the list, and opens it.
pub fn add_slot(editor: &mut Editor, bundle: &str) {
    let place = slot_at(camera(editor, bundle).target);
    let mut last = None;
    area_fields::change(editor, "Add a character slot", bundle, |area| {
        if let Some(overlook) = &mut area.overlook {
            overlook.slots.push(place);
            last = Some(overlook.slots.len() - 1);
        }
    });
    if last.is_some() {
        open_slot(editor, bundle, last);
    }
}

/// Removes the last slot.
pub fn remove_last_slot(editor: &mut Editor, bundle: &str) {
    if let Some(last) = slot_count(editor, bundle).checked_sub(1) {
        remove_slot(editor, bundle, last);
    }
}

/// Removes `slot` where it is the last, the only one that can go, since the others' numbers are
/// held by saved characters; else says why it stays.
pub fn remove_slot(editor: &mut Editor, bundle: &str, slot: usize) {
    let count = slot_count(editor, bundle);
    if let Some(why) = slot_stays(editor, bundle, slot, count) {
        editor.warn(why);
        return;
    }
    open_slot(editor, bundle, None);
    area_fields::change(editor, "Remove the last character slot", bundle, |area| {
        if let Some(overlook) = &mut area.overlook {
            overlook.slots.pop();
        }
    });
}

fn slot_count(editor: &Editor, bundle: &str) -> usize {
    area_fields::read(editor, bundle)
        .and_then(|area| area.overlook.as_ref().map(|overlook| overlook.slots.len()))
        .unwrap_or_default()
}

/// Opens `slot`, which lights its pin on the stage.
pub fn open_slot(editor: &mut Editor, bundle: &str, slot: Option<usize>) {
    editor.views.area.ensure_view(bundle);
    if slot.is_some() {
        editor.unselect_parts();
    }
    editor.views.area.view_mut(&view_key(bundle)).pin = slot.map(PinHit::Slot);
}

/// The slot that is open.
pub fn open_slot_of(editor: &Editor, bundle: &str) -> Option<usize> {
    match editor.views.area.view(&view_key(bundle)).pin {
        Some(PinHit::Slot(slot)) => Some(slot),
        _ => None,
    }
}

pub(super) fn card(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    if !area_parts::parts(editor, bundle).contains(&Part::CharacterSelect) {
        return;
    }
    let Some(overlook) = area_fields::read(editor, bundle).and_then(|area| area.overlook.clone())
    else {
        return;
    };
    let kept = kept_on(editor, bundle);
    let open = !editor
        .views
        .area
        .view(&view_key(bundle))
        .panel
        .select_folded;
    let slot_open = open_slot_of(editor, bundle);
    let last = overlook.slots.len().saturating_sub(1);
    let last_stays = slot_stays(editor, bundle, last, overlook.slots.len());
    let count = overlook.slots.len();
    let sentence = format!("{count} slot{}", ui::words::plural(count));
    let mut edited = overlook.clone();
    let waits_as = (editor.views.area.view(&view_key(bundle)).panel)
        .waits_as
        .clone();
    let bodies = bodies(editor);
    let mut asked = None;
    let mut taken = false;
    let mut turned = false;
    let changed = area_fields::area_form(editor, bundle, |cx| {
        let mut changed = FormChange::default();
        turned = FoldCard {
            id: egui::Id::new(("character select", bundle)),
            title: "Character select",
            sentence: &sentence,
            state: FieldState::Empty,
            said: None,
            open,
            marked: false,
            room: FieldRoom::Narrow,
        }
        .show(
            ui,
            |ui| {
                let cross = ui
                    .add_enabled_ui(kept.is_none(), |ui| {
                        controls::remove(ui, "Character select")
                    })
                    .inner;
                taken = menu::refused(cross, kept).clicked();
            },
            |ui| {
                if controls::marked_primary(ui, Mark::Camera, "Set the view from here").clicked() {
                    asked = Some(Asked::SetView);
                }
                if controls::marked(ui, Mark::Eye, "Look through it").clicked() {
                    asked = Some(Asked::LookThrough);
                }
                for (words, value, unit, path) in [
                    ("Eye height", &mut edited.eye_height.0, "m", "eye_height"),
                    (
                        "Looks at height",
                        &mut edited.target_height.0,
                        "m",
                        "target_height",
                    ),
                ] {
                    form::kv(ui, words, |ui| {
                        if NumberField::new(path, value)
                            .unit(unit)
                            .width(96.0)
                            .show(ui)
                        {
                            changed |= FormChange::at(&format!("/overlook/{path}"));
                        }
                    });
                }
                form::kv(ui, "View angle", |ui| {
                    if NumberField::new("fov", &mut edited.fov.0)
                        .range(1.0..=170.0)
                        .unit("°")
                        .width(96.0)
                        .show(ui)
                    {
                        changed |= FormChange::at("/overlook/fov");
                    }
                });
                form::divider(ui, "Character slots");
                for (index, slot) in edited.slots.iter_mut().enumerate() {
                    let is_open = slot_open == Some(index);
                    let stays = (index != last).then_some(ONLY_THE_LAST).or(last_stays);
                    let path = format!("/overlook/slots/{index}");
                    let pressed = if is_open {
                        let (set, pressed) = open_slot_row(ui, cx, (index, slot), stays, &path);
                        changed |= set;
                        pressed
                    } else {
                        slot_row(ui, (index, slot), stays)
                    };
                    if pressed.is_some() {
                        asked = pressed;
                    }
                }
                if controls::marked(ui, Mark::Plus, "Another slot").clicked() {
                    asked = Some(Asked::Another);
                }
                if let Some(pressed) = preview_row(ui, waits_as.as_deref(), &bodies) {
                    asked = Some(pressed);
                }
            },
        )
        .turned;
        changed
    });
    if turned {
        let view = editor.views.area.view_mut(&view_key(bundle));
        view.panel.select_folded = open;
    }
    if let Some(label) = changed.and_then(|changed| changed.label(&editor.name_of(bundle))) {
        area_fields::change(editor, &label, bundle, |area| area.overlook = Some(edited));
    }
    match asked {
        Some(Asked::SetView) => set_view(editor, bundle),
        Some(Asked::LookThrough) => look_through(editor, bundle),
        Some(Asked::Open(slot)) => open_slot(editor, bundle, Some(slot)),
        Some(Asked::Another) => add_slot(editor, bundle),
        Some(Asked::RemoveLast) => remove_last_slot(editor, bundle),
        Some(Asked::WaitAs(body)) => {
            let view = editor.views.area.view_mut(&view_key(bundle));
            view.panel.waits_as = body;
        }
        None => {}
    }
    if taken {
        area_parts::take_part(editor, bundle, Part::CharacterSelect);
    }
}

/// The bodies a slot can be shown with, each by its file and its name.
fn bodies(editor: &mut Editor) -> Vec<(String, String)> {
    let Some(content) = editor.loaded() else {
        return Vec::new();
    };
    let files = content.table::<BodyDef>().paths().iter();
    let mut bodies: Vec<(String, String)> = files
        .map(|file| (file.clone(), editor.name_of(file)))
        .collect();
    bodies.sort_by(|(_, a), (_, b)| a.cmp(b));
    bodies
}

/// The body shown waiting in every slot, to pick or take away.
fn preview_row(ui: &mut Ui, shown: Option<&str>, bodies: &[(String, String)]) -> Option<Asked> {
    let choices: Vec<Choice> = (bodies.iter())
        .map(|(_, name)| Choice {
            title: name,
            about: None,
        })
        .collect();
    let picked = shown.and_then(|shown| bodies.iter().position(|(file, _)| file == shown));
    let said = picked.map_or("Preview character", |at| bodies[at].1.as_str());
    ui.horizontal(|ui| {
        let said = egui::RichText::new(said);
        let (_, pressed) =
            field::dropdown(ui, "Preview character", said, PREVIEW, &choices, picked);
        let gone = picked.is_some() && controls::remove(ui, "the preview character").clicked();
        match pressed {
            Some(at) => Some(Asked::WaitAs(Some(bodies[at].0.clone()))),
            None => gone.then_some(Asked::WaitAs(None)),
        }
    })
    .inner
}

const PREVIEW: f32 = 190.0;

/// The body picked to be shown waiting, in each slot of the area at `bundle`: where the slot is,
/// facing as it says, in its pose.
pub(super) fn stand_in_slots(
    editor: &Editor,
    bundle: &str,
    content: &Content,
    area: &Area,
    dragged: Option<(usize, Pos<Meters>)>,
) -> Vec<StandingActor> {
    let Some(body) = waiting_body(editor, bundle, content) else {
        return Vec::new();
    };
    let def = area_fields::read(editor, bundle);
    let Some(overlook) = def.and_then(|def| def.overlook.clone()) else {
        return Vec::new();
    };
    let model = ActorModel::get(content, body);
    let look = worn_as(content, body);
    let figure = model.dressed(&appearance::look(content, &look, &BTreeMap::new()));
    let idle = Motion::Action(Action::Idle);
    (overlook.slots.iter().enumerate())
        .map(|(index, slot)| {
            let to = dragged.filter(|(slot, _)| *slot == index);
            let at = to.map_or(slot.at, |(_, to)| to);
            let clip = StageClip::played(model.rig(), model.standing_clip(None, &idle, slot.pose));
            let ground = area.at_hand().height_at(at, Storey::GROUND);
            StandingActor {
                body: figure.clone(),
                clip: Some(clip),
                place: WorldPlace {
                    rotation: facing_rotation(slot.facing.radians()),
                    ..WorldPlace::at(at, ground + model.hovers())
                },
                held: None,
                crossed: Vec::new(),
                props: Vec::new(),
                layers: None,
                shows: AlwaysShows::of(model),
            }
        })
        .collect()
}

/// How high over the ground whoever is shown waiting in the slots of `frame` reaches, none where
/// nobody is.
pub(super) fn waiting_height(editor: &Editor, frame: &AreaSnapshot) -> Meters {
    waiting_body(editor, &frame.bundle, &frame.content).map_or(Meters(0.0), |body| {
        let model = ActorModel::get(&frame.content, body);
        model.hovers() + model.hitbox().height
    })
}

/// The body picked to be shown waiting in the slots of the area at `bundle`.
fn waiting_body(editor: &Editor, bundle: &str, content: &Content) -> Option<BodyId> {
    let view = editor.views.area.view(&view_key(bundle));
    content.by_path::<BodyDef>(view.panel.waits_as.as_ref()?)
}

/// How a character of `body` looks: as the first class that has it starts, else the bare body.
fn worn_as(content: &Content, body: BodyId) -> Appearance {
    let looks = content.table::<ClassDef>().rows();
    let mut looks = looks.map(|class| class.look.resolve(content));
    looks
        .find(|look| look.body == body)
        .unwrap_or_else(|| Appearance::of(body))
}

/// The row of a slot: its number, which way its character faces and how it holds itself.
fn slot_row(
    ui: &mut Ui,
    (index, slot): (usize, &CharacterPlace),
    stays: Option<&'static str>,
) -> Option<Asked> {
    ui.horizontal(|ui| {
        let chip = slot_chip(ui, index, false);
        let pose = match slot.pose.as_ref() {
            "idle" => String::new(),
            pose => format!(" · {pose}"),
        };
        let faces = face::small_faint(format!("faces {}°{pose}", slot.facing.0));
        let faces = egui::Label::new(faces).selectable(false);
        let row = chip.union(ui.add(faces.sense(egui::Sense::click())));
        let row = match stays {
            Some(why) => row.on_hover_text(why),
            None => row,
        };
        let removed = stays.is_none() && removes_last(ui);
        (removed.then_some(Asked::RemoveLast)).or(row.clicked().then_some(Asked::Open(index)))
    })
    .inner
}

/// The slot that is open, framed: its facing, its pose and the side it is seen from in its row.
fn open_slot_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    (index, slot): (usize, &mut CharacterPlace),
    stays: Option<&'static str>,
    path: &str,
) -> (FormChange, Option<Asked>) {
    let mut changed = FormChange::default();
    let mut asked = None;
    let degrees = |ui: &mut Ui, value: &mut Degrees, name: &str| {
        let turned = NumberField::new((path, name), &mut value.0)
            .unit("°")
            .width(DEGREES)
            .show(ui);
        if turned {
            FormChange::at(&format!("{path}/{name}"))
        } else {
            FormChange::default()
        }
    };
    ui::panel::tile_across(ui, true, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.horizontal(|ui| {
            let chip = slot_chip(ui, index, true);
            if let Some(why) = stays {
                chip.on_hover_text(why);
            }
            ui.label(face::small_faint("faces"));
            changed |= degrees(ui, &mut slot.facing, "facing");
            ui.label(face::small_faint("pose"));
            changed |= forms::of_type(ui, cx, &mut slot.pose, &format!("{path}/pose"));
        });
        ui.horizontal(|ui| {
            ui.label(face::small_faint("View"));
            changed |= degrees(ui, &mut slot.view, "view");
            if stays.is_none() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    asked = removes_last(ui).then_some(Asked::RemoveLast);
                });
            }
        });
        if let Some(why) = stays {
            ui.add(egui::Label::new(face::small_faint(why)).wrap());
        }
    });
    (changed, asked)
}

/// How wide the box of an angle of a slot stands.
const DEGREES: f32 = 52.0;

fn slot_chip(ui: &mut Ui, index: usize, open: bool) -> egui::Response {
    chip::mode_marked(ui, pins::SLOT_ICON, (index + 1).to_string(), open)
}

fn removes_last(ui: &mut Ui) -> bool {
    controls::remove(ui, "the last slot").clicked()
}

/// What a press on the card asks for.
enum Asked {
    SetView,
    LookThrough,
    Open(usize),
    Another,
    RemoveLast,
    /// The body of this file shown in every slot, or none.
    WaitAs(Option<String>),
}

const ONLY_THE_LAST: &str =
    "A saved character holds the number of its slot, so only the last one goes.";

/// Why the last of `count` slots can't go.
fn slot_stays(editor: &Editor, bundle: &str, slot: usize, count: usize) -> Option<&'static str> {
    if slot + 1 != count {
        Some(ONLY_THE_LAST)
    } else if count == 1 && is_named(editor, bundle) {
        Some("Character select needs a slot.")
    } else {
        None
    }
}

/// Why the area can't be without character select.
fn kept_on(editor: &Editor, bundle: &str) -> Option<&'static str> {
    is_named(editor, bundle).then_some("The game shows character select over this area.")
}

fn camera(editor: &mut Editor, bundle: &str) -> OrbitCamera {
    editor.views.area.ensure_view(bundle);
    editor.views.area.view(&view_key(bundle)).camera
}

/// Has `act` done once the ground of `area` that `camera` stands over and looks at is at hand.
fn once_seen(
    editor: &mut Editor,
    camera: OrbitCamera,
    area: Arc<AreaDef>,
    act: impl FnOnce(&mut Editor) + Send + Sync + 'static,
) {
    let eye = camera.eye(area.heights.at_hand()).0;
    let stands_on = [camera.target, eye];
    editor.once_known(&area.heights, &stands_on, act);
}

/// The view of `camera` over the ground of `area`, to the centimetre, with `slots`.
fn viewed(camera: &OrbitCamera, area: &AreaDef, slots: Vec<CharacterPlace>) -> Overlook {
    let (eye, eye_height) = camera.eye(area.heights.at_hand());
    Overlook {
        eye: centimetres(eye),
        eye_height: Meters(hundredth(eye_height.0)),
        target: centimetres(camera.target),
        target_height: Meters(hundredth(
            camera.through.map_or(0.0, |through| through.lift.0),
        )),
        fov: camera.lens(),
        slots,
    }
}

fn slot_at(at: Pos<Meters>) -> CharacterPlace {
    CharacterPlace {
        at: centimetres(at),
        facing: Degrees(0.0),
        pose: Default::default(),
        view: Degrees(0.0),
    }
}

fn centimetres(at: Pos<Meters>) -> Pos<Meters> {
    Pos::new(hundredth(at.x), hundredth(at.y))
}

fn hundredth(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}
