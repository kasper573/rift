//! The clip on the stage laid out over its time: the moments marked on it as bars of rows to drag
//! and as a table to type, and the three buttons that mark one at the playhead.

use std::ops::Range;

use engine::core::audio::playback::SfxDef;
use engine::core::content::ContentFile;
use engine::core::units::{Meters, MetersPerSec, Millis};
use engine::systems::actor::body::{BodyDef, ClipMarks, ClipSound};
use engine::systems::actor::skeleton::ClipName;
use ui::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use ui::glyph::{Icon, Mark, phosphor};
use ui::input::NumberField;
use ui::{controls, drag, face, sheet, space, theme};

use super::BodyClip;
use crate::app::Editor;
use crate::import::elsewhere;
use crate::keymap::EditorKey;
use crate::names::title_of_file;
use crate::picker;
use crate::project::ContentEdit;
use crate::shown::{self, ShownStrip, ShownStripMark};
use crate::views::cues::STEP;
use crate::views::returned;

/// How wide a number of the strip is.
const NUMBER: f32 = 84.0;

/// A moment marked on a clip.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MarkOf {
    Hit,
    Step(usize),
    Sound(usize),
}

impl MarkOf {
    fn word(self) -> &'static str {
        match self {
            MarkOf::Hit => "Hit",
            MarkOf::Step(_) => "Footstep",
            MarkOf::Sound(_) => "Sound",
        }
    }

    fn icon(self) -> Icon {
        Icon::regular(match self {
            MarkOf::Hit => phosphor::TARGET,
            MarkOf::Step(_) => phosphor::FOOTPRINTS,
            MarkOf::Sound(_) => phosphor::MUSIC_NOTE,
        })
    }

    /// The row of the strip it stands on.
    fn row(self) -> usize {
        match self {
            MarkOf::Hit => 0,
            MarkOf::Step(_) => 1,
            MarkOf::Sound(_) => 2,
        }
    }
}

/// What a strip keeps from frame to frame: the mark that is marked, the one being dragged with
/// where it is, and whether a sound is being chosen for the playhead.
#[derive(Default)]
pub struct StripState {
    pub marked: Option<MarkOf>,
    drag: Option<(MarkOf, Millis)>,
    choosing: bool,
}

/// Every moment of `marks` with where it is.
pub fn marks_of(marks: &ClipMarks) -> Vec<(MarkOf, Millis)> {
    let steps = marks.steps.iter().enumerate();
    let steps = steps.map(|(index, at)| (MarkOf::Step(index), *at));
    let sounds = marks.sounds.iter().enumerate();
    let sounds = sounds.map(|(index, sound)| (MarkOf::Sound(index), marks.heard_at(sound)));
    let hit = marks.hit.map(|at| (MarkOf::Hit, at));
    hit.into_iter().chain(steps).chain(sounds).collect()
}

/// `marks` with `of` at `at`.
pub fn moved(marks: &ClipMarks, of: MarkOf, at: Millis) -> ClipMarks {
    let mut moved = marks.clone();
    match of {
        MarkOf::Hit => moved.hit = Some(at),
        MarkOf::Step(index) => {
            if let Some(step) = moved.steps.get_mut(index) {
                *step = at;
            }
        }
        MarkOf::Sound(index) => {
            if let Some(sound) = moved.sounds.get_mut(index) {
                sound.at = Some(at);
            }
        }
    }
    moved
}

/// `marks` without `of`.
pub fn without(marks: &ClipMarks, of: MarkOf) -> ClipMarks {
    let mut left = marks.clone();
    match of {
        MarkOf::Hit => left.hit = None,
        MarkOf::Step(index) => drop(left.steps.remove(index)),
        MarkOf::Sound(index) => drop(left.sounds.remove(index)),
    }
    left
}

/// Has the body at `key` mark `clip` as `marks` do.
pub fn set_marks(editor: &mut Editor, key: &str, clip: &ClipName, marks: ClipMarks) -> bool {
    let edit = ContentEdit::new(format!("Mark {clip} of {}", editor.name_of(key))).merging();
    editor.change(edit, key, |body: &mut BodyDef| {
        let mut marks = marks;
        marks.steps.sort_by(|a, b| a.0.total_cmp(&b.0));
        if marks == ClipMarks::default() {
            body.marks.remove(clip);
        } else {
            body.marks.insert(clip.clone(), marks);
        }
        Ok(())
    })
}

pub(super) fn show(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    row: &BodyDef,
    playing: Option<&BodyClip>,
) {
    let Some(clip) = playing else {
        ui.label(theme::muted("None of the body's files holds this clip."));
        return;
    };
    let marks = row.marks.get(&clip.name).cloned().unwrap_or_default();
    let mut changed = buttons(editor, ui, key, clip, &marks);
    space::group(ui);
    changed = timeline(editor, ui, key, clip, &marks).or(changed);
    space::group(ui);
    egui::ScrollArea::vertical()
        .id_salt(("marks", key))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            changed = table(editor, ui, key, clip, &marks).or(changed.take());
            file(editor, ui, row, clip);
        });
    if let Some(changed) = changed
        && changed != marks
    {
        set_marks(editor, key, &clip.name, changed);
    }
}

fn buttons(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    clip: &BodyClip,
    marks: &ClipMarks,
) -> Option<ClipMarks> {
    let mut changed = None;
    ui.horizontal_wrapped(|ui| {
        let view = editor.views.body.views.view_mut(key);
        let at = view.scrub.playhead;
        let word = if view.scrub.goes_on() {
            "Pause"
        } else {
            "Play"
        };
        if controls::keyed(ui, word, Some(&EditorKey::PlayPreview.cap()), true).clicked() {
            view.scrub.turn();
        }
        if controls::marked(ui, Mark::Plus, "Hit").clicked() {
            view.strip.marked = Some(MarkOf::Hit);
            changed = Some(moved(marks, MarkOf::Hit, at));
        }
        if controls::marked(ui, Mark::Plus, "Footstep").clicked() {
            let mut stepped = marks.clone();
            stepped.steps.push(at);
            changed = Some(stepped);
        }
        if controls::marked(ui, Mark::Plus, "Sound").clicked() {
            view.strip.choosing = !view.strip.choosing;
        }
        ui.end_row();
        ui.label(face::small_faint("Playhead"));
        let mut typed = at.0.round();
        if NumberField::new("playhead", &mut typed)
            .range(0.0..=clip.length.millis().0)
            .unit("ms")
            .width(NUMBER)
            .show(ui)
        {
            view.scrub.playing = false;
            view.scrub.playhead = Millis(typed);
        }
        if view.plays_in_rounds() {
            editor.views.toggles.rounds.options(ui);
        }
    });
    if editor.views.body.views.view(key).strip.choosing
        && let Some(sound) = chosen_sound(editor, ui, key)
    {
        let view = editor.views.body.views.view_mut(key);
        view.strip.choosing = false;
        let mut heard = marks.clone();
        heard.sounds.push(ClipSound {
            sound,
            at: (!view.scrub.playing).then_some(view.scrub.playhead),
        });
        changed = Some(heard);
    }
    changed
}

fn chosen_sound(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
) -> Option<engine::core::audio::playback::SfxId> {
    let shapes = editor.shapes;
    let root = shapes.shape_of(BodyDef::TABLE);
    let picked = editor.with_form(BodyDef::TABLE, Some(key), root, |cx| {
        picker::row_added(ui, cx, SfxDef::TABLE, "/marks/sound")
    });
    editor.reader()?.id_of(&picked??)
}

const HEADS: f32 = 104.0;
const RULER: f32 = 20.0;
const ROW: f32 = 26.0;
/// How close to a mark, in points, the pointer takes it.
const REACH: f32 = 7.0;

/// The rows of marks over the clip's time, with the playhead through them. Gives the marks as a
/// drag that let go or a key left them.
fn timeline(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    clip: &BodyClip,
    marks: &ClipMarks,
) -> Option<ClipMarks> {
    let length = clip.length.millis();
    let size = Vec2::new(ui.available_width(), RULER + 3.0 * ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Slider,
            true,
            format!("The time of {}", clip.name),
        )
    });
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        3.0,
        theme::INPUT,
        Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let time = rect.min.x + HEADS + 12.0..rect.max.x - 12.0;
    ruler(&painter, rect, &time, length);
    let view = editor.views.body.views.view_mut(key);
    let state = &mut view.strip;
    let marked = marks_of(&match state.drag {
        Some((of, at)) => moved(marks, of, at),
        None => marks.clone(),
    });
    let place = |(of, at): (MarkOf, Millis)| {
        let y = rect.min.y + RULER + ROW * (of.row() as f32 + 0.5);
        Pos2::new(x_of(&time, length, at), y)
    };
    for (row, of) in [MarkOf::Hit, MarkOf::Step(0), MarkOf::Sound(0)]
        .into_iter()
        .enumerate()
    {
        let y = rect.min.y + RULER + ROW * row as f32;
        painter.hline(rect.x_range(), y, Stroke::new(1.0, theme::BORDER));
        let icon = Rect::from_center_size(
            Pos2::new(rect.min.x + 16.0, y + ROW / 2.0),
            Vec2::splat(13.0),
        );
        of.icon().paint(&painter, icon, theme::MUTED);
        let word = match of {
            MarkOf::Hit => "Hit",
            MarkOf::Step(_) => "Footsteps",
            MarkOf::Sound(_) => "Sounds",
        };
        painter.text(
            Pos2::new(rect.min.x + 30.0, y + ROW / 2.0),
            egui::Align2::LEFT_CENTER,
            word,
            egui::FontId::proportional(13.0),
            theme::TEXT,
        );
    }
    let pointer = response.hover_pos().or(response.interact_pointer_pos());
    let mark_at = |pointer: Pos2| {
        let marks = marked.iter().map(|&mark| (mark, place(mark)));
        drag::nearest(marks, pointer, REACH)
    };
    let hot = pointer.and_then(mark_at).map(|(of, _)| of);
    for &(of, at) in &marked {
        let lit = hot == Some(of) || state.marked == Some(of);
        diamond(&painter, place((of, at)), color_of(of), lit);
    }
    let playhead = x_of(&time, length, view.scrub.playhead);
    painter.vline(playhead, rect.y_range(), Stroke::new(1.5, theme::ACCENT));
    shown::strip(
        ui.ctx(),
        ShownStrip {
            rect,
            clip: clip.name.to_string(),
            lasts: length,
            playing: view.scrub.goes_on(),
            playhead: (
                view.scrub.playhead,
                Pos2::new(playhead, rect.min.y + RULER / 2.0),
            ),
            marks: (marked.iter())
                .map(|&(of, time)| ShownStripMark {
                    kind: of.word(),
                    picked: state.marked == Some(of),
                    time,
                    at: place((of, time)),
                })
                .collect(),
        },
    );
    let mut landed = None;
    let at_pointer = pointer.map(|pointer| time_at(&time, length, pointer.x));
    let pressed = drag::pressed_on(&response, mark_at);
    if response.drag_started_by(egui::PointerButton::Primary) {
        state.drag = pressed;
        state.marked = pressed.map(|(of, _)| of);
    }
    if let Some(at) = at_pointer {
        let dragged = response.dragged_by(egui::PointerButton::Primary);
        if dragged && let Some((_, held)) = &mut state.drag {
            *held = at;
        } else if response.clicked()
            && let Some(of) = pressed.map(|(of, _)| of).or(hot)
        {
            state.marked = Some(of);
        } else if dragged || response.clicked() {
            state.marked = None;
            view.scrub.playing = false;
            view.scrub.playhead = at;
        }
        if dragged || response.clicked() {
            response.request_focus();
            ui.ctx().request_repaint();
        }
    }
    if response.drag_stopped()
        && let Some((of, at)) = state.drag.take()
    {
        landed = Some(moved(marks, of, at));
    }
    if response.has_focus() {
        landed = keys(ui, view, marks, &marked, length).or(landed);
    }
    landed
}

/// What a key does to the strip that has the keyboard: the arrows move the mark that is marked, or
/// the playhead, and *Delete* takes the mark off.
fn keys(
    ui: &mut Ui,
    view: &mut super::BodyView,
    marks: &ClipMarks,
    shown: &[(MarkOf, Millis)],
    length: Millis,
) -> Option<ClipMarks> {
    let (left, right, delete) = ui.input_mut(|input| {
        let none = egui::Modifiers::NONE;
        (
            input.consume_key(none, egui::Key::ArrowLeft),
            input.consume_key(none, egui::Key::ArrowRight),
            input.consume_key(none, egui::Key::Delete),
        )
    });
    let step = f32::from(i8::from(right) - i8::from(left)) * STEP.0;
    let marked = view.strip.marked;
    let marked = marked.and_then(|of| shown.iter().find(|(known, _)| *known == of));
    match marked {
        Some((of, _)) if delete => {
            view.strip.marked = None;
            Some(without(marks, *of))
        }
        Some((of, at)) if step != 0.0 => Some(moved(
            marks,
            *of,
            Millis((at.0 + step).clamp(0.0, length.0)),
        )),
        None if step != 0.0 => {
            view.scrub.playing = false;
            view.scrub.playhead = Millis((view.scrub.playhead.0 + step).clamp(0.0, length.0));
            None
        }
        _ => None,
    }
}

fn ruler(painter: &egui::Painter, rect: Rect, time: &Range<f32>, length: Millis) {
    let every = [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0]
        .into_iter()
        .find(|every| (time.end - time.start) * every / length.0.max(1.0) >= 48.0)
        .unwrap_or(20000.0);
    let mut at = 0.0;
    while at <= length.0 {
        let x = x_of(time, length, Millis(at));
        painter.vline(
            x,
            rect.min.y + RULER..=rect.max.y,
            Stroke::new(1.0, ui::ink::wash(theme::BORDER, 0.6)),
        );
        painter.text(
            Pos2::new(x, rect.min.y + RULER / 2.0),
            egui::Align2::CENTER_CENTER,
            format!("{}s", at / 1000.0),
            egui::FontId::proportional(11.0),
            theme::MUTED,
        );
        at += every;
    }
}

fn diamond(painter: &egui::Painter, at: Pos2, color: Color32, lit: bool) {
    let reach = if lit { 7.0 } else { 5.5 };
    let points = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]
        .map(|(x, y)| at + Vec2::new(x, y) * reach);
    let stroke = if lit {
        Stroke::new(1.5, theme::ACCENT)
    } else {
        Stroke::NONE
    };
    painter.add(egui::Shape::convex_polygon(points.to_vec(), color, stroke));
}

fn color_of(of: MarkOf) -> Color32 {
    match of {
        MarkOf::Hit => theme::DANGER,
        MarkOf::Step(_) => theme::TEXT,
        MarkOf::Sound(_) => theme::OK,
    }
}

/// *Marks of this clip*: a row a mark, its time to type and the sound of one that sounds, then how
/// fast the clip covers ground.
fn table(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    clip: &BodyClip,
    marks: &ClipMarks,
) -> Option<ClipMarks> {
    let mut changed: Option<ClipMarks> = None;
    let marked = editor.views.body.views.view(key).strip.marked;
    sheet::section(ui, "Marks of this clip");
    let length = clip.length.millis();
    egui::Grid::new(("marks of", key))
        .num_columns(4)
        .spacing(Vec2::new(16.0, 4.0))
        .striped(true)
        .show(ui, |ui| {
            for (of, at) in marks_of(marks) {
                let row = ui.horizontal(|ui| {
                    ui.label(of.icon().text(13.0).color(theme::MUTED));
                    ui.add(controls::lit_line(marked == Some(of), of.word()))
                });
                if row.inner.clicked() {
                    editor.views.body.views.view_mut(key).strip.marked = Some(of);
                }
                let own = !matches!(of, MarkOf::Sound(index) if marks.sounds[index].at.is_none());
                ui.horizontal(|ui| {
                    let mut typed = at.0.round();
                    let field = NumberField::new(of, &mut typed)
                        .range(0.0..=length.0)
                        .unit("ms");
                    if field.show(ui) {
                        changed = Some(moved(marks, of, Millis(typed)));
                    }
                    if !own {
                        let when = if marks.hit.is_some() {
                            "at the hit"
                        } else {
                            "at the start"
                        };
                        ui.label(theme::faint(when));
                    }
                });
                match of {
                    MarkOf::Sound(index) => {
                        let mut heard = marks.sounds[index].sound;
                        let shapes = editor.shapes;
                        let root = shapes.shape_of(BodyDef::TABLE);
                        let picked = editor.with_form(BodyDef::TABLE, Some(key), root, |cx| {
                            let path = format!("/marks/{}/sounds/{index}/sound", clip.name);
                            picker::content(ui, cx, &mut heard, &path)
                        });
                        if picked == Some(true) {
                            let mut other = marks.clone();
                            other.sounds[index].sound = heard;
                            changed = Some(other);
                        }
                    }
                    _ => {
                        ui.label("");
                    }
                }
                if controls::remove(ui, of.word()).clicked() {
                    changed = Some(without(marks, of));
                }
                ui.end_row();
            }
            ui.label("Pace");
            ui.horizontal(|ui| {
                let mut pace = marks.pace.map_or(0.0, |pace| pace.0.0);
                if NumberField::new("pace", &mut pace)
                    .range(0.0..=30.0)
                    .unit("m/s")
                    .width(NUMBER)
                    .show(ui)
                {
                    changed = Some(ClipMarks {
                        pace: (pace > 0.0).then_some(MetersPerSec(Meters(pace))),
                        ..marks.clone()
                    });
                }
                if marks.pace.is_none() {
                    ui.label(theme::faint("plays at its own speed"));
                }
            });
            ui.end_row();
        });
    changed
}

/// Which of the body's files the clip lies in, and with how many others.
fn file(editor: &mut Editor, ui: &mut Ui, row: &BodyDef, clip: &BodyClip) {
    sheet::section(ui, "The file it lies in");
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let clips = super::clips_of(&project.files, &mut editor.views.gltfs, row);
    let path = clip.file.as_str();
    let others = clips.iter().filter(|other| other.file == clip.file).count() - 1;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{} lies in {}", clip.name, title_of_file(path)));
        ui.label(format!(
            "with {}.",
            ui::words::counted(others, "other clip")
        ));
    });
    if controls::button(ui, returned::EDIT_ELSEWHERE).clicked() {
        elsewhere::edit(editor, path);
    }
}

fn x_of(time: &Range<f32>, length: Millis, at: Millis) -> f32 {
    time.start + (time.end - time.start) * (at.0 / length.0.max(1.0)).clamp(0.0, 1.0)
}

fn time_at(time: &Range<f32>, length: Millis, x: f32) -> Millis {
    let along = ((x - time.start) / (time.end - time.start).max(1.0)).clamp(0.0, 1.0);
    Millis((along * length.0 / STEP.0).round() * STEP.0)
}
