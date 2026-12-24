//! The previews of what lies on the ground: a terrain with what grows on it, and a liquid over
//! each bed it lies on, from its shore out past its clarity, each drawn by the game's own
//! renderer with someone walking there.

use std::f64::consts::TAU;

use bevy::prelude::Quat;
use engine::core::content::{Content, ContentFile};
use engine::core::math::{Offset, Pos};
use engine::core::render::WorldPlace;
use engine::core::units::{HourOfDay, Meters, Millis, Radians};
use engine::systems::actor::model::{ActorModel, crossed_cues};
use engine::systems::actor::{Action, Motion, Pose};
use engine::systems::area::weather::{WeatherDef, Wind};
use engine::systems::area::{
    self, Area, PICTURED_BED, PICTURED_CLARITIES, PICTURED_REACH, PICTURED_SHORE, Pictured,
    PicturedAir, TERRAIN_STAGE, TerrainDef, Weather,
};
use engine::systems::liquid::LiquidDef;
use engine::systems::player;
use strum::{AsRefStr, VariantArray};
use ui::egui::{self, Color32, Rect, Ui, Vec2};
use ui::{chip, controls, theme};

use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::shown::{self, ShownPreview, ShownRun, ShownWay};
use crate::views::area::camera::{LENS, OrbitCamera, PITCH};
use crate::views::area::viewport::{StageClip, StandingActor};
use crate::views::stage::{self as view_stage, StageLight, StageState, Turntable};
use crate::views::world;

/// The light a ground's preview is drawn under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, AsRefStr)]
#[strum(serialize_all = "lowercase")]
pub enum PreviewLight {
    #[default]
    Noon,
    Sunset,
    Night,
    Overcast,
}

impl PreviewLight {
    /// The hour and the weather the preview is lit at, `fair` being the weather it has when none
    /// is picked.
    fn lit(self, fair: Weather) -> StageLight {
        let (hour, weather) = match self {
            PreviewLight::Noon => (HourOfDay::NOON, fair),
            PreviewLight::Sunset => (HourOfDay(17.5), fair),
            PreviewLight::Night => (HourOfDay(0.0), fair),
            PreviewLight::Overcast => (
                HourOfDay::NOON,
                Weather {
                    clouds: 1.0,
                    water: 0.6,
                    ..fair
                },
            ),
        };
        StageLight {
            hour: Some(hour),
            weather: Some(weather),
            rained: None,
        }
    }
}

/// The sky a liquid's preview lies under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, AsRefStr)]
#[strum(serialize_all = "lowercase")]
pub enum LiquidSky {
    #[default]
    Noon,
    Sunset,
    Storm,
}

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
    /// Whether the weather `falls` of a terrain's stage can show it lying so, and why not where
    /// it can't.
    fn shows_under(self, falls: &WeatherDef) -> Result<(), &'static str> {
        match self {
            TerrainLies::Wet if falls.rain.is_none() => {
                Err("The weather it is shown under has no rain")
            }
            TerrainLies::SnowedOn if falls.rain.is_none() || falls.snow.is_none() => {
                Err("The weather it is shown under has no snow")
            }
            _ => Ok(()),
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
pub struct GroundPreview {
    pub hour: f32,
    pub lies: TerrainLies,
    pub sky: LiquidSky,
    pub walker: Walker,
}

impl Default for GroundPreview {
    fn default() -> GroundPreview {
        GroundPreview {
            hour: HourOfDay::NOON.0,
            lies: TerrainLies::default(),
            sky: LiquidSky::default(),
            walker: Walker::default(),
        }
    }
}

/// Someone walking the ground of a preview, for its size to be told by and its steps heard.
#[derive(Default)]
pub struct Walker {
    /// The stage walked, the content it was read from and the corners of the way round it.
    way: Option<(String, u64, Vec<Pos<Meters>>)>,
    walked: Meters,
    played: Millis,
    pub walking: bool,
}

/// A terrain as the game draws it: forty metres of it with what grows on it at an hour of the
/// day, dry, soaked or under snow, someone walking there. The game in hand knows the terrain at
/// `key` as `loaded`.
pub(super) fn show_terrain(editor: &mut Editor, ui: &mut Ui, key: &str, loaded: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview stands once the content loads"));
        return;
    };
    let Some(terrain) = content.by_path::<TerrainDef>(loaded) else {
        ui.label(theme::muted("the preview stands once the row loads"));
        return;
    };
    let GroundPreview { hour, lies, .. } = editor.views.preview.ground;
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
    let width = ui.available_width();
    let turntable = turntable(
        editor,
        ui,
        view_key.clone(),
        Vec2::new(width, (width * 0.7).min(420.0)),
        (middle, seen),
        Pictured::Terrain(terrain, air),
    );
    let falls = turntable
        .as_ref()
        .map(|turntable| turntable.canvas.area().clone());
    let stood = turntable.map(|turntable| {
        let stops = || {
            (0..LOOP_STOPS)
                .map(|stop| TAU * f64::from(stop) / f64::from(LOOP_STOPS))
                .map(|turned| middle + Offset::new(LOOP.0 * turned.cos(), LOOP.0 * turned.sin()))
                .collect()
        };
        let rect = turntable.rect;
        let area = turntable.canvas.area();
        let lit = StageLight {
            hour: Some(HourOfDay(hour)),
            weather: Some(Weather {
                rain: 0.0,
                ..area.weather.first()
            }),
            rained: Some(lies.rained()),
        };
        (
            rect,
            walk(editor, ui, &content, turntable, &view_key, stops, lit),
        )
    });
    let ways = lying(ui, &mut editor.views.preview.ground.lies, falls.as_deref());
    let said = format!("{} at {:02}:00", lies.as_ref(), hour.round() as u32 % 24);
    plays(editor, ui, stood, ("Walk", &said, ways), |ui, ground| {
        world::hour_of_day(ui, &mut ground.hour);
    });
}

/// The chips that pick how a terrain's preview lies, each only where the weather of its stage,
/// `stage`, can show it so: one that can't says why, and a preview left lying so lies dry. The
/// chips as they were drawn.
fn lying(ui: &mut Ui, lies: &mut TerrainLies, stage: Option<&Area>) -> Vec<ShownWay> {
    let shows = |lies: TerrainLies| stage.map_or(Ok(()), |area| lies.shows_under(&area.weather));
    if shows(*lies).is_err() {
        *lies = TerrainLies::Dry;
    }
    let chips = ui.horizontal(|ui| {
        let chip = |way: &TerrainLies| {
            let shown = shows(*way);
            let picked = *lies == *way;
            let chip = ui
                .add_enabled_ui(shown.is_ok(), |ui| chip::mode(ui, way.as_ref(), picked))
                .inner;
            if chip.clicked() {
                *lies = *way;
            }
            let rect = chip.rect;
            if let Err(why) = shown {
                chip.on_disabled_hover_text(why);
            }
            ShownWay {
                name: way.as_ref().to_owned(),
                picked,
                refused: shown.err().map(str::to_owned),
                rect,
            }
        };
        TerrainLies::VARIANTS.iter().map(chip).collect()
    });
    chips.inner
}

/// A liquid as the game draws it: over each bed it lies on in the areas that lay it, from the
/// shore out to twice its clarity, under a sky picked beside it, someone wading in as far as it
/// lets them. The game in hand knows the liquid at `key` as `loaded`.
pub(super) fn show_liquid(editor: &mut Editor, ui: &mut Ui, key: &str, loaded: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview stands once the content loads"));
        return;
    };
    let Some(liquid) = content.by_path::<LiquidDef>(loaded) else {
        ui.label(theme::muted("the preview stands once the row loads"));
        return;
    };
    let clarity = liquid.get(&content).clarity;
    let beds = area::pictured_beds(&content, liquid);
    let ground = &mut editor.views.preview.ground;
    let skies = ui.horizontal(|ui| {
        let chip = |sky: &LiquidSky| {
            let picked = ground.sky == *sky;
            let chip = chip::mode(ui, sky.as_ref(), picked);
            if chip.clicked() {
                ground.sky = *sky;
            }
            ShownWay {
                name: sky.as_ref().to_owned(),
                picked,
                refused: None,
                rect: chip.rect,
            }
        };
        LiquidSky::VARIANTS.iter().map(chip).collect()
    });
    let sky = ground.sky;
    let view_key = format!("preview:{}/{key}", LiquidDef::TABLE);
    let across = PICTURED_SHORE.0 + PICTURED_REACH.0;
    let down = (beds.len() as f64 * PICTURED_BED.0).max(f64::from(engine::core::ground::MIN_SIDE));
    let width = ui.available_width();
    let turntable = turntable(
        editor,
        ui,
        view_key.clone(),
        Vec2::new(width, (width * 0.7).min(420.0)),
        (Pos::new(across / 2.0, down / 2.0), across),
        Pictured::Liquid(liquid),
    );
    let mut stood = None;
    if let Some(turntable) = turntable {
        let painter = ui.painter_at(turntable.rect);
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
        let stops = || wade_out(&area, beds.len(), across);
        let fair = area.weather.first();
        let lit = match sky {
            LiquidSky::Noon => (HourOfDay::NOON, fair),
            LiquidSky::Sunset => (HourOfDay(17.5), fair),
            LiquidSky::Storm => (
                HourOfDay::NOON,
                Weather {
                    wind: Wind {
                        strength: 1.0,
                        ..fair.wind
                    },
                    clouds: 1.0,
                    water: 1.0,
                    rain: 1.0,
                    ..fair
                },
            ),
        };
        let rect = turntable.rect;
        let lit = StageLight {
            hour: Some(lit.0),
            weather: Some(lit.1),
            rained: None,
        };
        let walks = walk(editor, ui, &content, turntable, &view_key, stops, lit);
        stood = Some((rect, walks));
    }
    plays(
        editor,
        ui,
        stood,
        ("Wade", sky.as_ref(), skies.inner),
        |_, _| {},
    );
}

/// Stands the ground of `turntable` in the light `lit` with the game's player on it, walking the
/// way round `stops` while the preview walks. Whether there is a way to walk.
fn walk(
    editor: &mut Editor,
    ui: &Ui,
    content: &Content,
    turntable: Turntable,
    view_key: &str,
    stops: impl FnOnce() -> Vec<Pos<Meters>>,
    lit: StageLight,
) -> bool {
    let generation = editor
        .project
        .as_ref()
        .map_or(0, |project| project.generation);
    let area = turntable.canvas.area().clone();
    let walker = &mut editor.views.preview.ground.walker;
    let (actor, walks) = walker.stand(ui, content, &area, (view_key, generation), stops);
    turntable.stand(editor, ui, vec![actor], lit);
    walks
}

/// The row under a ground's stage: what starts and stops the walk, by its key too, where there
/// is a way to walk, and `beside` at its far end. Tells the probe what the preview `stood` shows,
/// `said` in words, and the `ways` of showing it drawn beside it.
fn plays(
    editor: &mut Editor,
    ui: &mut Ui,
    stood: Option<(Rect, bool)>,
    (walk, said, ways): (&str, &str, Vec<ShownWay>),
    beside: impl FnOnce(&mut Ui, &mut GroundPreview),
) {
    let ground = &mut editor.views.preview.ground;
    let walks = stood.is_some_and(|(_, walks)| walks);
    let mut button = Rect::NOTHING;
    ui.horizontal(|ui| {
        if walks {
            let word = if ground.walker.walking { "Stop" } else { walk };
            let pressed = ui.input_mut(|input| EditorKey::PlayPreview.consume(input));
            let play = controls::keyed(ui, word, Some(&EditorKey::PlayPreview.cap()), true);
            button = play.rect;
            if play.clicked() || pressed {
                ground.walker.walking = !ground.walker.walking;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            beside(ui, ground);
        });
    });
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
                    running: walks && ground.walker.walking,
                    button,
                    ways,
                }),
            },
        );
    }
}

impl Walker {
    /// The game's player on `area`, the ground of the stage `view_key` as the content of
    /// `generation` has it: on the way round `stops`, walking on along it while the preview
    /// walks, as fast as its walk covers ground and the liquid it wades leaves it. Whether there
    /// is a way to walk.
    fn stand(
        &mut self,
        ui: &Ui,
        content: &Content,
        area: &Area,
        (view_key, generation): (&str, u64),
        stops: impl FnOnce() -> Vec<Pos<Meters>>,
    ) -> (StandingActor, bool) {
        let known = (self.way.as_ref())
            .is_some_and(|(stage, read, _)| stage == view_key && *read == generation);
        if !known {
            self.way = Some((view_key.to_owned(), generation, way_round(area, &stops())));
            self.walked = Meters(0.0);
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
        if let Some(pace) = pace
            && self.walking
        {
            let dt = ui.input(|input| input.stable_dt).min(0.1);
            let kept = area.pace_at(content, at);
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
            rotation: Quat::from_rotation_y(faces.x.atan2(faces.y) as f32),
            ..WorldPlace::at(at, area.stood_at(at))
        };
        (actor, pace.is_some())
    }
}

/// The way into the liquid pictured on `area` over `beds` beds, `across` metres out from the dry
/// end: from the shore out to the last point a body can stand at, along the bed that lets it
/// farthest, the one nearest the middle where several do.
fn wade_out(area: &Area, beds: usize, across: f64) -> Vec<Pos<Meters>> {
    let reach = area.walk();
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
fn way_round(area: &Area, stops: &[Pos<Meters>]) -> Vec<Pos<Meters>> {
    let reach = area.walk();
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

/// The stage `view_key` keeps, `size` large, drawing `pictured`: first looked down on at `at`
/// from far enough to take in `across` of it.
pub(super) fn turntable(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: String,
    size: Vec2,
    (at, across): (Pos<Meters>, f64),
    pictured: Pictured,
) -> Option<Turntable> {
    let mut state = editor
        .views
        .preview
        .stages
        .remove(&view_key)
        .unwrap_or_else(|| StageState::looking(looking_down_on(at, across)));
    let turntable = view_stage::turntable(editor, ui, &view_key, size, &mut state, pictured);
    editor.views.preview.stages.insert(view_key, state);
    turntable
}

/// Stands the ground of `turntable` bare, in the light the previews are set to on a fair day.
pub(super) fn stand(editor: &mut Editor, ui: &Ui, turntable: Turntable) {
    let fair = turntable.canvas.area().weather.first();
    let lit = editor.views.preview.light.lit(fair);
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
/// How far apart a liquid is tried for how far out it lets a wader go.
const WADE_STEP: Meters = Meters(0.25);

/// The chips picking the light the previews are drawn under.
pub(super) fn lights(editor: &mut Editor, ui: &mut Ui) {
    let picked = &mut editor.views.preview.light;
    ui.horizontal(|ui| {
        for light in PreviewLight::VARIANTS {
            if chip::mode(ui, light.as_ref(), picked == light).clicked() {
                *picked = *light;
            }
        }
    });
}

/// A camera looking down at `at` from the editor's pitch, from as far as takes in `across`
/// metres of ground.
fn looking_down_on(at: Pos<Meters>, across: f64) -> OrbitCamera {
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
