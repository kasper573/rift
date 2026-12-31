//! What *Show* paints over the stage: its ticks, any number of them on, and beside the button the
//! list of where the ground can't be walked. And *Listen*, which plays what is heard at the middle
//! of the stage and lists it.

use std::sync::Arc;

use bevy::tasks::futures::check_ready;
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{Degrees, Meters, StoreyPos};
use engine::core::work::{OffFrame, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::GameSettings;
use engine::systems::area::group::PlacedModule;
use engine::systems::area::soundscape::ZoneSource;
use engine::systems::area::{Area, LaidModule, WalkReach};
use serde::{Deserialize, Serialize};
use strum::VariantArray;
use ui::egui::Ui;
use ui::fitted::FittedRow;
use ui::glyph::Mark;
use ui::{controls, face, link, theme};

use super::{AreaFrame, AreaSnapshot, nodes};
use crate::app::Editor;
use crate::names::title_of_file;
use crate::views::sound::{self, HeardScene, SourcePick};

/// What *Show* can paint over the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize, VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum ShowTick {
    /// The outlines of everything in the scene, rather than only of what is selected or hovered.
    Outlines,
    /// The outline of walkable ground, what is too steep hatched, the footprints of things.
    Walk,
    /// Contour lines with their metres.
    Heights,
    /// Arrows with the speed of liquids that flow.
    Flow,
}

impl ShowTick {
    pub fn says(self) -> &'static str {
        match self {
            ShowTick::Outlines => "Outlines",
            ShowTick::Walk => "Where anyone can walk",
            ShowTick::Heights => "Heights",
            ShowTick::Flow => "Flow",
        }
    }
}

/// How much of the ground asked is too steep to walk on, and the parts of its walkable ground
/// that no walk joins, each by a point of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WalkSurvey {
    /// The share of the ground asked that is too steep, from nothing to all of it.
    pub too_steep: f32,
    /// Where the ground asked is steepest.
    pub steepest: Option<Pos<Meters>>,
    /// A point of each part of the walkable ground, the largest part first.
    pub parts: Vec<Pos<Meters>>,
    /// The ground asked, where that isn't all of the area's.
    pub stretch: Option<Rect<Meters>>,
}

impl WalkSurvey {
    /// What the list says in one line: none where all of the ground is walked as one.
    pub fn said(&self) -> Option<String> {
        let steep =
            (self.too_steep >= 0.005).then(|| format!("{:.0} % too steep", self.too_steep * 100.0));
        let apart =
            (self.parts.len() > 1).then(|| format!("{} parts not joined", self.parts.len()));
        match (steep, apart) {
            (None, None) => None,
            (steep, apart) => Some(
                [steep, apart]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
        }
    }
}

/// How many points across and down the ground is asked at.
const SURVEY_POINTS: usize = 96;

/// The stretch of `area` surveyed for a view looking at `target`: all of it where a walk of the
/// `longest` could cross it, else what lies about the view as far as one could lead. Whether
/// ground farther apart joins is no matter to anyone walking, and to ask it of a vast land would
/// not end.
fn surveyed_about(area: &Area, target: Pos<Meters>, longest: Meters) -> Option<Rect<Meters>> {
    let half = longest.0.max(1.0);
    if area.size.width.max(area.size.height) <= half * 2.0 {
        return None;
    }
    let nearest = |at: f64| (at / half).round() * half;
    let middle = Pos::new(nearest(target.x), nearest(target.y));
    let about = Rect::new(middle, Size::zero()).inflate(half, half);
    about.intersection(&Rect::new(Pos::new(0.0, 0.0), area.size))
}

/// Asks the ground of `area`, or the `stretch` of it, at a lattice of points: how much of it is
/// steeper than its steepest walk, and which parts of what can be walked no walk joins.
fn survey(area: &Area, stretch: Option<Rect<Meters>>, off: &OffFrame) -> WalkSurvey {
    let whole = stretch.unwrap_or_else(|| Rect::new(Pos::new(0.0, 0.0), area.size));
    let (from, size) = (whole.origin, whole.size);
    let step = (size.width.max(size.height) / SURVEY_POINTS as f64).max(1.0);
    let (across, down) = (
        (size.width / step).floor() as usize,
        (size.height / step).floor() as usize,
    );
    let walk = area.whole(off).walk();
    let mut steep = 0usize;
    let mut steepest: Option<(Degrees, Pos<Meters>)> = None;
    let mut parts: Vec<(usize, Pos<Meters>, WalkReach)> = Vec::new();
    let asked = across * down;
    for row in 0..down {
        for column in 0..across {
            let along = |nth: usize| (nth as f64 + 0.5) * step;
            let at = Pos::new(from.x + along(column), from.y + along(row));
            if let Some(slope) = area.whole(off).too_steep_at(at) {
                steep += 1;
                if steepest.is_none_or(|(most, _)| slope > most) {
                    steepest = Some((slope, at));
                }
            }
            if !walk.walkable(at) {
                continue;
            }
            let held = parts
                .iter()
                .position(|(_, _, reach)| reach.holds(&walk, at));
            match held {
                Some(part) => parts[part].0 += 1,
                None => parts.push((1, at, walk.reach_around(at, whole))),
            }
        }
    }
    parts.sort_by_key(|part| std::cmp::Reverse(part.0));
    WalkSurvey {
        too_steep: if asked == 0 {
            0.0
        } else {
            steep as f32 / asked as f32
        },
        steepest: steepest.map(|(_, at)| at),
        parts: parts.into_iter().map(|(_, at, _)| at).collect(),
        stretch,
    }
}

/// The survey of a view's area, asked beside the frames once for each reading of it, and again
/// when the view looks at another stretch of an area too vast to survey whole.
#[derive(Default)]
pub struct Surveyed {
    asked: Option<(u64, Option<Rect<Meters>>)>,
    survey: Option<Arc<WalkSurvey>>,
    asking: Option<WorkTask<WalkSurvey>>,
}

static SURVEYING: WorkKind = WorkKind::new("Asking where the ground is walked", WorkStep::Refining);

impl Surveyed {
    /// The survey of the snapshot's area as a view looking at `target` is told it: the one before
    /// until this one is answered, none before the first.
    pub fn of(
        &mut self,
        editor_work: &engine::core::work::Work,
        snapshot: &AreaSnapshot,
        target: Pos<Meters>,
    ) -> Option<Arc<WalkSurvey>> {
        let area = &snapshot.picture.area;
        let settings = snapshot.content.try_built::<GameSettings>()?;
        let stretch = surveyed_about(area, target, settings.walk_distance_cap);
        let asked = Some((snapshot.made, stretch));
        if self.asked != asked && self.asking.is_none() {
            let area = area.clone();
            self.asked = asked;
            self.asking = Some(editor_work.spawn(
                &SURVEYING,
                off_frame(move |off| survey(&area, stretch, off)),
            ));
        }
        if let Some(task) = &mut self.asking
            && let Some(answer) = check_ready(task)
        {
            self.survey = Some(Arc::new(answer));
            self.asking = None;
        }
        self.survey.clone()
    }
}

/// What *Show* says on its button: which ticks are on.
pub fn said(ticks: &[ShowTick]) -> String {
    match ticks {
        [] => "Show".to_owned(),
        on => format!(
            "Show: {}",
            on.iter()
                .map(|tick| tick.says())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The ticks, in the menu *Show* opens.
pub fn menu(editor: &mut Editor, ui: &mut Ui, view_key: &str) {
    ui.set_min_width(280.0);
    for &tick in ShowTick::VARIANTS {
        let view = editor.views.area.view_mut(view_key);
        let mut on = view.show.contains(&tick);
        let response = controls::check(ui, &mut on, tick.says());
        crate::shown::show_tick(ui.ctx(), tick.says(), on, response.rect);
        if response.changed() {
            view.set_shown(tick, on);
        }
    }
}

/// What stands beside *Show* while *Where you can walk* is ticked: where the ground isn't walked,
/// each with *Go to*.
pub fn unwalked(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &mut FittedRow,
    view_key: &str,
    snapshot: &AreaSnapshot,
) {
    let walk = (editor.views.area.view(view_key).show).contains(&ShowTick::Walk);
    if !walk || snapshot.area_id().is_none() {
        return;
    }
    let work = editor.work.clone();
    let view = editor.views.area.view_mut(view_key);
    let surveyed = view.surveyed.of(&work, snapshot, view.camera.target);
    match surveyed {
        Some(survey) => walk_list(editor, ui, row, view_key, &survey),
        None => {
            ui.spinner();
            ui.ctx().request_repaint();
        }
    }
}

/// *Listen*, on while what is heard at the middle of the stage plays, and beside it then each layer
/// heard with its share and *Solo*.
pub fn listen(editor: &mut Editor, ui: &mut Ui, row: &mut FittedRow, view_key: &str) {
    let view = editor.views.area.view_mut(view_key);
    let response = row
        .toggle(ui, Mark::Speaker, "Listen", &mut view.listens)
        .on_hover_text("Plays what is heard at the middle of the stage");
    let on = view.listens;
    super::strip::told(ui, "Listen", &response, on);
    if on {
        sound_list(editor, ui, row);
    }
}

/// *31 % too steep · 2 parts not joined*, opening into each with *Go to*.
fn walk_list(
    editor: &mut Editor,
    ui: &mut Ui,
    row: &mut FittedRow,
    view_key: &str,
    survey: &WalkSurvey,
) {
    let Some(said) = survey.said() else {
        return;
    };
    let mut go_to = None;
    let opened = row.menu(ui, (Some(Mark::Warning), &said), None, |ui| {
        ui.set_min_width(240.0);
        if survey.stretch.is_some() {
            ui.label(theme::muted("Of the ground about the middle of the stage"));
        }
        if let Some(at) = survey.steepest {
            ui.horizontal(|ui| {
                ui.label(format!("{:.0} % too steep", survey.too_steep * 100.0));
                if controls::button(ui, "Go to").clicked() {
                    go_to = Some(at);
                }
            });
        }
        if survey.parts.len() > 1 {
            for (nth, at) in survey.parts.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(match nth {
                        0 => "The largest part".to_owned(),
                        nth => format!("Part {}, not joined to it", nth + 1),
                    });
                    if controls::button(ui, "Go to").clicked() {
                        go_to = Some(*at);
                    }
                });
            }
        }
    });
    super::strip::told(ui, &said, &opened.response, false);
    if let Some(at) = go_to {
        editor.views.area.view_mut(view_key).camera.look_at(at);
    }
}

/// Each layer heard at the middle of the stage: its sound, its share in percent, and *Solo*.
fn sound_list(editor: &mut Editor, ui: &mut Ui, row: &mut FittedRow) {
    let Some(listening) = &editor.views.sound.listening else {
        return;
    };
    let rows = sound::heard_rows(listening);
    let total: f32 = rows.iter().map(|row| row.power).sum();
    let said = match rows.len() {
        0 => "Silence here".to_owned(),
        layers => format!("{layers} sound{} here", ui::words::plural(layers)),
    };
    let mut solo = listening.solo;
    let mut picked = None;
    let opened = row.menu(ui, (Some(Mark::Music), &said), None, |ui| {
        ui.set_min_width(320.0);
        if rows.is_empty() {
            ui.label(theme::muted(
                "Nothing sounds that reaches the middle of the stage.",
            ));
        }
        for row in &rows {
            let heard = &listening.heard[row.zone];
            let layer = &heard.zone.layers[row.layer];
            let share = if total > 0.0 { row.power / total } else { 0.0 };
            ui.horizontal(|ui| {
                ui.label(face::mono(title_of_file(layer.src.as_str())));
                ui.label(theme::muted(format!("{:.0} %", share * 100.0)));
                match &heard.source.pick {
                    Some(pick) => {
                        if let Some(press) = link::pressed(&ui.link(&heard.source.name)) {
                            picked = Some((pick.clone(), press));
                        }
                    }
                    None => {
                        ui.label(&heard.source.name);
                    }
                }
                let mut alone = solo == Some((row.zone, row.layer));
                if controls::toggle(ui, "Solo", &mut alone).changed() {
                    solo = alone.then_some((row.zone, row.layer));
                }
            });
        }
    });
    super::strip::told(ui, &said, &opened.response, false);
    if let Some(listening) = &mut editor.views.sound.listening {
        listening.solo = solo;
    }
    match picked {
        Some((SourcePick::Node(node), _)) => {
            if let Some(stands) = nodes::place_in_files(editor, &node) {
                editor.select_nodes(node.bundle(), vec![stands]);
            }
        }
        Some((SourcePick::File(path), press)) => {
            editor.follow(press, |editor| editor.open_path(&path));
        }
        None => {}
    }
}

/// Hears the area of `frame` from the middle of the stage while *Listen* is on, under the
/// hour and the weather the stage shows, and no longer once it isn't.
pub(super) fn hear(editor: &mut Editor, view_key: &str, frame: &AreaFrame) {
    let view = editor.views.area.view(view_key);
    let listens = view.listens;
    let heard_here = (editor.views.sound.listening.as_ref())
        .is_some_and(|listening| listening.area == frame.bundle);
    let Some(area) = frame.area_id().filter(|_| listens) else {
        if heard_here {
            editor.views.sound.listening = None;
        }
        return;
    };
    let at = StoreyPos::new(view.camera.target, view.storey());
    let sky = super::shown_sky(editor, frame);
    let scene = HeardScene {
        made: frame.made,
        content_generation: (editor.project.as_ref())
            .map_or(0, |project| project.content_generation),
    };
    let stale = (editor.views.sound.listening.as_ref()).is_none_or(|listening| {
        listening.area != frame.bundle
            || listening.scene != scene
            || listening.sky != sky.sky()
            || listening.at.storey != at.storey
            || listening.at.pos.distance_to(at.pos) > 0.5
    });
    if stale {
        let before = editor.views.sound.listening.take();
        sound::listen(editor, (&frame.content, scene), area, at, &sky, |source| {
            source_pick(frame, source)
        });
        let solo = before.and_then(|before| {
            let (zone, layer) = before.solo?;
            let alone = before.heard[zone].source.pick.as_ref()?;
            let heard = &editor.views.sound.listening.as_ref()?.heard;
            let zone = heard.iter().position(|heard| {
                let pick = heard.source.pick.as_ref();
                pick.is_some_and(|pick| is_same_source(editor, pick, alone))
                    && layer < heard.zone.layers.len()
            })?;
            Some((zone, layer))
        });
        if let Some(listening) = &mut editor.views.sound.listening {
            listening.solo = solo;
        }
    }
}

/// Whether `one` and `other` pick the same, each held since the scene it was heard in.
fn is_same_source(editor: &Editor, one: &SourcePick, other: &SourcePick) -> bool {
    match (one, other) {
        (SourcePick::Node(one), SourcePick::Node(other)) => {
            let stands = |node| nodes::place_in_files(editor, node);
            one.bundle() == other.bundle()
                && stands(one).is_some_and(|at| stands(other) == Some(at))
        }
        (SourcePick::File(one), SourcePick::File(other)) => one == other,
        _ => false,
    }
}

/// What a click on the name of what makes a sound picks: the node of the scene that lays it, or
/// the file of the terrain or the liquid that sounds.
fn source_pick(frame: &AreaFrame, source: &ZoneSource) -> Option<SourcePick> {
    let placed = &frame.picture.placed;
    let node = |found: Option<&PlacedModule>| {
        let node = frame.since_pictured(placed.origin_of(found?))?;
        Some(SourcePick::Node(frame.held(&node)))
    };
    match source {
        ZoneSource::Place(heard) => node(
            placed
                .iter()
                .find(|placed| matches!(&placed.module, LaidModule::Heard(laid) if laid == heard)),
        ),
        ZoneSource::Prop { prop, at } => node(placed.iter().find(|placed| {
            matches!(&placed.module, LaidModule::Prop(placement)
                if placement.prop == *prop && placement.at == *at)
        }))
        .or_else(|| (frame.hit(*at)).map(|node| SourcePick::Node(frame.held(&node)))),
        ZoneSource::Liquid(heard) => Some(SourcePick::File(
            heard.liquid.path(&frame.content).to_owned(),
        )),
        ZoneSource::Ground { terrain, .. } => {
            Some(SourcePick::File(terrain.path(&frame.content).to_owned()))
        }
    }
}
