//! The previews of what lies on the ground: a terrain with what grows on it, and a liquid over
//! each bed it lies on, from its shore out past its clarity, each drawn by the game's own
//! renderer with someone walking there.

use std::f64::consts::TAU;

use bevy::prelude::Quat;
use engine::core::content::{Content, ContentFile};
use engine::core::math::{Offset, Pos};
use engine::core::render::WorldPlace;
use engine::core::units::{Meters, Millis, Radians};
use engine::systems::actor::model::{ActorModel, crossed_cues};
use engine::systems::actor::{Action, Motion, Pose};
use engine::systems::area::weather::WeatherDef;
use engine::systems::area::{
    self, Area, AreaReads, PICTURED_BED, PICTURED_CLARITIES, PICTURED_REACH, PICTURED_SHORE,
    Pictured, PicturedAir, TERRAIN_STAGE, TerrainDef, Weather,
};
use engine::systems::liquid::LiquidDef;
use engine::systems::player;
use strum::{AsRefStr, VariantArray};
use ui::egui::{self, Color32, Rect, Ui, Vec2};

use crate::app::Editor;
use crate::shown::{self, ShownPreview, ShownRun, ShownWay};
use crate::views::area::camera::{LENS, OrbitCamera, PITCH};
use crate::views::area::viewport::{StageClip, StandingActor};
use crate::views::not_shown;
use crate::views::options;
use crate::views::stage::{self as view_stage, StageLight, StageState, Turntable};

/// How a terrain's preview lies: dry, soaked by rain, or under snow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, AsRefStr)]
pub enum TerrainLies {
    #[default]
    #[strum(serialize = "dry")]
    Dry,
    #[strum(serialize = "wet")]
    Wet,
    #[strum(serialize = "snowed on")]
    SnowedOn,
}

impl TerrainLies {
    /// Whether the weather `falls` of a terrain's stage can show it lying so.
    fn shows_under(self, falls: &WeatherDef) -> bool {
        match self {
            TerrainLies::Dry => true,
            TerrainLies::Wet => falls.rain.is_some(),
            TerrainLies::SnowedOn => falls.rain.is_some() && falls.snow.is_some(),
        }
    }

    /// How hard the rain fell that leaves a terrain lying so: a cloudburst soaks it through, or
    /// covers it where the air turns it to snow.
    fn rained(self) -> f32 {
        match self {
            TerrainLies::Dry => 0.0,
            TerrainLies::Wet | TerrainLies::SnowedOn => 1.0,
        }
    }
}

/// What the previews of terrains and liquids keep between frames.
#[derive(Default)]
pub struct GroundPreview {
    pub lies: TerrainLies,
    pub walker: Walker,
}

/// Someone walking the ground of a preview, for its size to be told by and its steps heard.
#[derive(Default)]
pub struct Walker {
    /// The stage walked, the content it was read from and the corners of the way round it.
    way: Option<(String, u64, Vec<Pos<Meters>>)>,
    walked: Meters,
    played: Millis,
    paused: bool,
}

/// A terrain as the game draws it: forty metres of it with what grows on it at an hour of the
/// day, dry, soaked or under snow, someone walking there.
pub(super) fn show_terrain(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        let size = options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(terrain) = content.by_path::<TerrainDef>(key) else {
        let size = options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let lies = editor.views.preview.ground.lies;
    let hour = editor.views.toggles.lights.hour;
    let view_key = format!("preview:{}/{key}", TerrainDef::TABLE);
    let middle = TERRAIN_STAGE.bounds().center();
    let seen = if terrain.get(&content).stands.is_empty() {
        LITTER_SEEN
    } else {
        f64::from(TERRAIN_STAGE.width)
    };
    let air = match lies {
        TerrainLies::SnowedOn => PicturedAir::Freezing,
        TerrainLies::Dry | TerrainLies::Wet => PicturedAir::Mild,
    };
    let size = options::stage_size(ui);
    let turntable = turntable(
        editor,
        ui,
        view_key.clone(),
        size,
        looking_down_on(middle, seen),
        Pictured::Terrain(terrain, air),
    );
    let falls = turntable
        .as_ref()
        .map(|turntable| turntable.canvas.area().clone());
    let stood = turntable.map(|turntable| {
        let stops = |_: AreaReads<'_>| {
            (0..LOOP_STOPS)
                .map(|stop| TAU * f64::from(stop) / f64::from(LOOP_STOPS))
                .map(|turned| middle + Offset::new(LOOP.0 * turned.cos(), LOOP.0 * turned.sin()))
                .collect()
        };
        let rect = turntable.rect;
        let area = turntable.canvas.area();
        let lit = StageLight {
            hour: Some(hour),
            weather: Some(Weather {
                rain: 0.0,
                ..area.weather.first()
            }),
            rained: Some(lies.rained()),
        };
        (
            rect,
            walk(
                editor,
                ui,
                &content,
                turntable,
                (key, &view_key),
                stops,
                lit,
            ),
        )
    });
    let said = format!("{} at {:02}:00", lies.as_ref(), hour.0.round() as u32 % 24);
    plays(editor, ui, stood, (key, &said), |editor, ui| {
        let way = lying(ui, &mut editor.views.preview.ground.lies, falls.as_deref());
        options::hour_of_day(ui, &content, &mut editor.views.toggles.lights.hour);
        Some(way)
    });
}

/// Picks how a terrain's preview lies, of the ways the weather of its stage, `stage`, can show: a
/// preview left lying otherwise lies dry.
fn lying(ui: &mut Ui, lies: &mut TerrainLies, stage: Option<&Area>) -> ShownWay {
    let shows = |lies: &TerrainLies| stage.is_none_or(|area| lies.shows_under(&area.weather));
    if !shows(lies) {
        *lies = TerrainLies::Dry;
    }
    let ways: Vec<(TerrainLies, String)> = (TerrainLies::VARIANTS.iter())
        .filter(|lies| shows(lies))
        .map(|lies| (*lies, lies.as_ref().to_owned()))
        .collect();
    let rect = options::pick(ui, "Weather", &ways, lies);
    ShownWay {
        name: lies.as_ref().to_owned(),
        rect,
    }
}

/// A liquid as the game draws it: over each bed it lies on in the areas that lay it, from the
/// shore out to twice its clarity, under a sky picked beside it, someone wading in as far as it
/// lets them.
pub(super) fn show_liquid(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        let size = options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(liquid) = content.by_path::<LiquidDef>(key) else {
        let size = options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let clarity = liquid.get(&content).clarity;
    let beds = area::pictured_beds(&content, liquid);
    let view_key = format!("preview:{}/{key}", LiquidDef::TABLE);
    let across = PICTURED_SHORE.0 + PICTURED_REACH.0;
    let down = (beds.len() as f64 * PICTURED_BED.0).max(f64::from(engine::core::ground::MIN_SIDE));
    let size = options::stage_size(ui);
    let turntable = turntable(
        editor,
        ui,
        view_key.clone(),
        size,
        looking_down_on(
            Pos::new(across / 2.0, down / 2.0),
            across * NEAR_SEEN_NARROWER,
        ),
        Pictured::Liquid(liquid),
    );
    let mut stood = None;
    if let Some(turntable) = turntable {
        let painter = turntable.over(ui).painter().clone();
        let font = egui::FontId::proportional(11.5);
        for (band, bed) in beds.iter().enumerate() {
            let at = Pos::new(PICTURED_SHORE.0 / 2.0, (band as f64 + 0.5) * PICTURED_BED.0);
            painter.text(
                turntable.canvas.to_screen(at),
                egui::Align2::CENTER_CENTER,
                editor.name_of(bed.path(&content)),
                font.clone(),
                Color32::WHITE,
            );
        }
        let deepest = Meters(clarity.0 * PICTURED_CLARITIES);
        let marks = [
            (Meters(0.0), "shore".to_owned()),
            (Meters(clarity.0 / 4.0), metres_deep(clarity.0 / 4.0)),
            (clarity, format!("{}: clarity", metres_deep(clarity.0))),
            (deepest, metres_deep(deepest.0)),
        ];
        for (depth, said) in marks {
            let out = area::pictured_out(clarity, depth);
            let near = Pos::new(PICTURED_SHORE.0 + out.0, down);
            let far = Pos::new(PICTURED_SHORE.0 + out.0, 0.0);
            let (near, far) = (
                turntable.canvas.lifted(near, Meters(0.0)),
                turntable.canvas.lifted(far, Meters(0.0)),
            );
            painter.line_segment(
                [near, far],
                egui::Stroke::new(1.0, Color32::from_white_alpha(70)),
            );
            painter.text(
                near + Vec2::new(0.0, 4.0),
                egui::Align2::CENTER_TOP,
                said,
                font.clone(),
                Color32::WHITE,
            );
        }
        let area = turntable.canvas.area().clone();
        let stops = |on: AreaReads<'_>| wade_out(on, beds.len(), across);
        let rect = turntable.rect;
        let lit = options::light(editor, &area);
        let walks = walk(
            editor,
            ui,
            &content,
            turntable,
            (key, &view_key),
            stops,
            lit,
        );
        stood = Some((rect, walks));
    }
    let said = editor.views.toggles.lights.sky.as_ref().to_owned();
    plays(editor, ui, stood, (key, &said), options::lights);
}

/// Stands the ground of `turntable` in the light `lit` with the game's player on it, walking the
/// way round `stops`. Whether there is a way to walk.
fn walk(
    editor: &mut Editor,
    ui: &Ui,
    content: &Content,
    turntable: Turntable,
    (key, view_key): (&str, &str),
    stops: impl FnOnce(AreaReads<'_>) -> Vec<Pos<Meters>>,
    lit: StageLight,
) -> bool {
    let generation = editor
        .project
        .as_ref()
        .map_or(0, |project| project.content_generation);
    let area = turntable.canvas.area().clone();
    let paused = editor.views.toggles.is_paused(key);
    let walker = &mut editor.views.preview.ground.walker;
    walker.paused = paused;
    let (actor, walks) = walker.stand(ui, content, &area, (view_key, generation), stops);
    turntable.stand(editor, ui, vec![actor], lit);
    walks
}

/// The `rows` under a ground's stage. Tells the probe what the preview `stood` shows, `said` in
/// words, and the way it is shown, which the rows pick.
fn plays(
    editor: &mut Editor,
    ui: &mut Ui,
    stood: Option<(Rect, bool)>,
    (key, said): (&str, &str),
    rows: impl FnOnce(&mut Editor, &mut Ui) -> Option<ShownWay>,
) {
    let walks = stood.is_some_and(|(_, walks)| walks);
    options::play_or_pause(editor, ui, key, true);
    let walks = walks && !editor.views.toggles.is_paused(key);
    let way = rows(editor, ui);
    if let Some((rect, _)) = stood
        && shown::probed(ui.ctx())
    {
        shown::preview(
            ui.ctx(),
            ShownPreview {
                rect,
                plays: None,
                handles: Vec::new(),
                pieces: Vec::new(),
                run: Some(ShownRun {
                    said: said.to_owned(),
                    running: walks,
                    way,
                }),
            },
        );
    }
}

impl Walker {
    /// The game's player on `area`, the ground of the stage `view_key` as the content of
    /// `generation` has it: on the way round `stops`, walking on along it as fast as its walk covers ground and the liquid it wades leaves it. Whether there
    /// is a way to walk.
    fn stand(
        &mut self,
        ui: &Ui,
        content: &Content,
        area: &Area,
        (view_key, generation): (&str, u64),
        stops: impl FnOnce(AreaReads<'_>) -> Vec<Pos<Meters>>,
    ) -> (StandingActor, bool) {
        let known = (self.way.as_ref())
            .is_some_and(|(stage, read, _)| stage == view_key && *read == generation);
        if !known {
            self.way = (area.known(|on| way_round(on, &stops(on))))
                .map(|way| (view_key.to_owned(), generation, way));
            self.walked = Meters(0.0);
        }
        if self.way.is_none() {
            ui.ctx().request_repaint();
        }
        let way = self.way.as_ref().map_or(&[][..], |(_, _, way)| way);
        let model = {
            let class = player::def(content).first_class().get(content);
            ActorModel::get(content, class.look.resolve(content).body)
        };
        let walk = model.resolve(None, &Motion::Action(Action::Walk), Pose::Idle, 0);
        let pace = walk.pace.filter(|_| way.len() > 1);
        let mut actor = view_stage::person(content, Meters(0.0));
        let (at, faces) = along(way, self.walked).unwrap_or((
            way.first().copied().unwrap_or(actor.place.at),
            Offset::new(0.0, 1.0),
        ));
        if let Some(pace) = pace {
            let dt = ui.input(|input| input.stable_dt).min(0.1);
            let dt = if self.paused { 0.0 } else { dt };
            let kept = area.at_hand().pace_at(content, at);
            let before = self.played;
            self.played = Millis(before.0 + dt * kept * 1000.0);
            self.walked.0 += pace.0.0 * f64::from(model.scale() * kept * dt);
            let length = walk.length.millis();
            actor.clip = Some(StageClip::played(model.rig(), walk.played));
            actor.held = Some(Millis(self.played.0 % length.0.max(1.0)).seconds());
            actor.crossed = crossed_cues(walk.cues, length, false, Some(before), self.played)
                .into_iter()
                .cloned()
                .collect();
            ui.ctx().request_repaint();
        }
        actor.place = WorldPlace {
            at,
            foot: area.at_hand().stood_at(at),
            rotation: Quat::from_rotation_y(faces.x.atan2(faces.y) as f32),
            ..actor.place
        };
        (actor, pace.is_some())
    }
}

/// The way into the liquid pictured on the area `on` reads over `beds` beds, `across` metres out from the dry
/// end: from the shore out to the last point a body can stand at, along the bed that lets it
/// farthest, the one nearest the middle where several do.
fn wade_out(on: AreaReads<'_>, beds: usize, across: f64) -> Vec<Pos<Meters>> {
    let reach = on.walk();
    let beds = beds.max(1);
    let from_middle = |band: &usize| (*band as f64 + 0.5 - beds as f64 / 2.0).abs();
    let mut bands: Vec<usize> = (0..beds).collect();
    bands.sort_by(|a, b| from_middle(a).total_cmp(&from_middle(b)));
    let mut farthest: Option<[Pos<Meters>; 2]> = None;
    for band in bands {
        let shore = Pos::new(PICTURED_SHORE.0 / 4.0, (band as f64 + 0.5) * PICTURED_BED.0);
        let deepest = (0..)
            .map(|step| shore + Offset::new(f64::from(step) * WADE_STEP.0, 0.0))
            .take_while(|at| at.x < across && reach.walkable(*at))
            .last();
        if let Some(deepest) = deepest
            && farthest.is_none_or(|[_, far]| deepest.x > far.x)
        {
            farthest = Some([shore, deepest]);
        }
    }
    farthest.map_or_else(Vec::new, Vec::from)
}

/// The corners of the way through those of `stops` a body can stand at and back to the first:
/// each a point to walk straight to from the one before, round whatever stands between.
fn way_round(on: AreaReads<'_>, stops: &[Pos<Meters>]) -> Vec<Pos<Meters>> {
    let reach = on.walk();
    let mut way: Vec<Pos<Meters>> = Vec::new();
    for stop in stops.iter().chain(stops.first()) {
        match way.last() {
            None if reach.walkable(*stop) => way.push(*stop),
            None => {}
            Some(from) => way.extend(reach.route(*from, *stop).unwrap_or_default()),
        }
    }
    way
}

/// Where a body that has walked `walked` along `way` stands and which way it faces: round and
/// round a way that ends where it starts, there and back along any other.
fn along(way: &[Pos<Meters>], walked: Meters) -> Option<(Pos<Meters>, Offset<Meters>)> {
    let legs = || way.iter().zip(way.iter().skip(1));
    let length: f64 = legs().map(|(from, to)| (*to - *from).length()).sum();
    if length <= 0.0 {
        return None;
    }
    let lap = if way.first() == way.last() {
        length
    } else {
        2.0 * length
    };
    let lapped = walked.0.rem_euclid(lap);
    let back = lapped > length;
    let mut left = if back { lap - lapped } else { lapped };
    for (from, to) in legs() {
        let leg = *to - *from;
        let long = leg.length();
        if left <= long && long > 0.0 {
            let faces = if back { leg * -1.0 } else { leg };
            return Some((*from + leg * (left / long), faces));
        }
        left -= long;
    }
    None
}

/// The stage `view_key` keeps, `size` large, drawing `pictured`: first seen through `camera`.
pub(super) fn turntable(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: String,
    size: Vec2,
    camera: OrbitCamera,
    pictured: Pictured,
) -> Option<Turntable> {
    let mut state = editor
        .views
        .preview
        .stages
        .remove(&view_key)
        .unwrap_or_else(|| StageState::looking(camera));
    let turntable = view_stage::turntable(editor, ui, &view_key, size, &mut state, pictured);
    editor.views.preview.stages.insert(view_key, state);
    turntable
}

/// Stands the ground of `turntable` bare, in the light previews are shown in.
pub(super) fn stand(editor: &mut Editor, ui: &Ui, turntable: Turntable) {
    let lit = options::light(editor, turntable.canvas.area());
    turntable.stand(editor, ui, Vec::new(), lit);
}

/// How much of a terrain nothing stands on its preview first takes in, across: near enough for
/// what lies on it to show, which the game draws near the viewer only. One with stands is first
/// seen whole, for its clumps and glades to show.
const LITTER_SEEN: f64 = 14.0;
/// How far from the middle of a terrain's stage its walker walks round, and through how many
/// points of the round its way is found.
const LOOP: Meters = Meters(5.0);
const LOOP_STOPS: u32 = 8;
/// How many times what lies in the middle must fit for what lies nearest to fit too.
const NEAR_SEEN_NARROWER: f64 = 1.45;
/// How far apart a liquid is tried for how far out it lets a wader go.
const WADE_STEP: Meters = Meters(0.25);

/// A camera looking down at `at` from the editor's pitch, from as far as takes in `across`
/// metres of ground.
pub(super) fn looking_down_on(at: Pos<Meters>, across: f64) -> OrbitCamera {
    OrbitCamera {
        target: at,
        yaw: Radians(0.0),
        pitch: PITCH.radians(),
        distance: Meters(across / 2.0 / f64::from((LENS.radians().0 / 2.0).tan())),
        ..OrbitCamera::default()
    }
}

fn metres_deep(depth: f64) -> String {
    format!("{} m", crate::forms::metres((depth * 10.0).round() / 10.0))
}
