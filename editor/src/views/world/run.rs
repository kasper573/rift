//! The preview beside a weather's page: an area under the chosen spell at an hour of the day,
//! and one possible run of the spells from there, drawn as the game draws them.

use std::sync::Arc;

use engine::core::content::{Content, ContentFile};
use engine::core::math::Rng;
use engine::core::time::{TimeCourse, UnixMillis};
use engine::core::units::{HourOfDay, MeterSize, Meters, Radians, Seconds};
use engine::systems::GameSettings;
use engine::systems::area::weather::{ClimateRegion, SpellCourse, WeatherDef};
use engine::systems::area::{self, AreaDef, AreaId, Pictured};
use ui::egui::{self, Id, Ui, Vec2};
use ui::timeline::{RunHolds, RunRow, RunSpan, TimelineRun};
use ui::{controls, face, tab_stop, theme};

use super::areas;
use super::weather::chosen_spell;
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::shown::{self, ShownPreview, ShownRun};
use crate::views::area::camera::{OrbitCamera, PITCH};
use crate::views::stage::{self as view_stage, StageLight, StageState};

/// How many spells a run shows from the chosen one on.
const SPELLS_SHOWN: usize = 4;
/// How many times faster than the game a run plays, so a quarter of an hour passes in seconds.
const SPEED: f32 = 60.0;
/// How far off an area that no view has looked at yet is first seen from at most: a small one is
/// seen from as far off as it is wide.
const FIRST_SEEN_FROM: Meters = Meters(70.0);

/// What the preview of the weather at a path keeps between frames.
#[derive(Clone)]
struct RunView {
    hour: f32,
    /// When it began to play, in the interface's time, while it plays.
    began: Option<f64>,
    /// How far into the run it stands, in the run's own seconds.
    playhead: f32,
    seed: u64,
    run: Option<Arc<SpellRun>>,
}

impl RunView {
    fn of(ctx: &egui::Context, key: &str) -> RunView {
        ctx.data(|data| data.get_temp(RunView::id(key)))
            .unwrap_or_else(|| RunView {
                hour: HourOfDay::NOON.0,
                began: None,
                playhead: 0.0,
                seed: Rng::random_seed(),
                run: None,
            })
    }

    fn keep(self, ctx: &egui::Context, key: &str) {
        ctx.data_mut(|data| data.insert_temp(RunView::id(key), self));
    }

    fn id(key: &str) -> Id {
        Id::new(("weather run", key))
    }
}

/// One possible run of a weather's spells from one of them on.
struct SpellRun {
    /// The weather it is a run of, on the seed the run was drawn with.
    weather: WeatherDef,
    from: usize,
    first: SpellCourse,
    spells: Vec<RunSpell>,
    /// The moments lightning strikes at.
    strikes: Vec<f32>,
    lasts: f32,
}

struct RunSpell {
    from: f32,
    to: f32,
    spell: usize,
}

const ORIGIN: UnixMillis = UnixMillis(0);

impl SpellRun {
    fn of(weather: &WeatherDef, from: usize, seed: u64) -> SpellRun {
        let weather = WeatherDef {
            seed,
            patches: None,
            ..weather.clone()
        };
        let region = ClimateRegion::whole();
        let first = weather.course_from(from, ORIGIN, &region);
        let mut at = first;
        let mut spells = Vec::new();
        loop {
            spells.push(RunSpell {
                from: at.began().since(ORIGIN).0,
                to: at.ends().since(ORIGIN).0,
                spell: at.spell(),
            });
            if spells.len() >= SPELLS_SHOWN {
                break;
            }
            let walked = weather.course_at(TimeCourse::Since(ORIGIN), at.ends(), Some(at), &region);
            match walked.filter(|walked| *walked != at) {
                Some(walked) => at = walked,
                None => break,
            }
        }
        let mut rng = Rng::new(seed);
        let mut strikes = Vec::new();
        for held in &spells {
            let a_second = weather.spells[held.spell].lightning / 60.0;
            if a_second <= 0.0 {
                continue;
            }
            let mut at = held.from;
            loop {
                at += -(1.0 - rng.rand_float()).max(f32::EPSILON).ln() / a_second;
                if at >= held.to {
                    break;
                }
                strikes.push(at);
            }
        }
        let lasts = spells.last().map_or(0.0, |last| last.to);
        SpellRun {
            weather,
            from,
            first,
            spells,
            strikes,
            lasts,
        }
    }

    /// The weather `at` seconds into the run: each spell turning into the next as the game turns
    /// them.
    fn weather_at(&self, at: f32) -> area::Weather {
        let now = ORIGIN.after(Seconds(at));
        let region = ClimateRegion::whole();
        let course = TimeCourse::Since(ORIGIN);
        let along = (self.weather).course_at(course, now, Some(self.first), &region);
        self.weather.weather_at(along, now)
    }
}

/// The preview of the weather at `key`, which the game in hand knows as `loaded`: the area it was
/// opened from, or the first that uses it, under its chosen spell, and what plays a run of its
/// spells. All of it is one stop of the Tab key.
pub(crate) fn preview(editor: &mut Editor, ui: &mut Ui, key: &str, loaded: &str) {
    tab_stop::group(ui, "a weather's preview", |ui| {
        stage_and_run(editor, ui, key, loaded);
    });
}

fn stage_and_run(editor: &mut Editor, ui: &mut Ui, key: &str, loaded: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview stands once the content loads"));
        return;
    };
    let Some(weather) = content.by_path::<WeatherDef>(loaded) else {
        ui.label(theme::muted("the preview stands once the weather loads"));
        return;
    };
    let weather = weather.get(&content);
    let chosen = chosen_spell(ui.ctx(), key).min(weather.spells.len().saturating_sub(1));
    let mut view = RunView::of(ui.ctx(), key);
    let stale = view.run.as_ref().is_none_or(|run| {
        run.from != chosen
            || run.weather.spells != weather.spells
            || run.weather.turns != weather.turns
    });
    if stale {
        view.run = Some(Arc::new(SpellRun::of(weather, chosen, view.seed)));
        view.playhead = 0.0;
        view.began = view.began.map(|_| ui.input(|input| input.time));
    }
    if ui.input_mut(|input| EditorKey::PlayPreview.consume(input)) {
        turn(&mut view, ui, weather, chosen);
    }
    let lasts = view.run.as_ref().map_or(0.0, |run| run.lasts);
    if let Some(began) = view.began {
        let played = (ui.input(|input| input.time) - began) as f32 * SPEED;
        view.playhead = played.rem_euclid(lasts.max(1.0));
        ui.ctx().request_repaint();
    }
    let spell = &weather.spells[chosen];
    let area = shown_area(editor, &content, key);
    let said = match area {
        Some(area) => format!(
            "{} under {}",
            editor.name_of(area.path(&content)),
            spell.name
        ),
        None => "No area to show it over yet".to_owned(),
    };
    ui.label(face::small_faint(&said));
    let lit = StageLight {
        hour: Some(HourOfDay(view.hour)),
        weather: Some(match (&view.run, view.began) {
            (Some(run), Some(_)) => run.weather_at(view.playhead),
            _ => weather.held(chosen),
        }),
        rained: None,
    };
    let stage = area.and_then(|area| stand(editor, ui, &content, area, lit));
    let mut button = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        let word = match view.began {
            Some(_) => "Stop",
            None => "Play",
        };
        let play = controls::keyed(ui, word, Some(&EditorKey::PlayPreview.cap()), true);
        button = play.rect;
        if play.clicked() {
            turn(&mut view, ui, weather, chosen);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            super::hour_of_day(ui, &mut view.hour);
        });
    });
    if let Some(run) = view.run.clone() {
        timeline(ui, key, weather, &run, &mut view);
    }
    if let Some(rect) = stage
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
                    said,
                    running: view.began.is_some(),
                    button,
                    ways: Vec::new(),
                }),
            },
        );
    }
    view.keep(ui.ctx(), key);
}

/// Starts a new run playing, or stops the one that plays where it stands.
fn turn(view: &mut RunView, ui: &Ui, weather: &WeatherDef, chosen: usize) {
    if view.began.take().is_some() {
        return;
    }
    view.seed = Rng::random_seed();
    view.run = Some(Arc::new(SpellRun::of(weather, chosen, view.seed)));
    view.playhead = 0.0;
    view.began = Some(ui.input(|input| input.time));
}

/// The run on its strip: which spell holds when, how hard it rains under each, and when lightning
/// strikes. A click moves the playhead; with the keys on it, the arrows step an hour of the day.
fn timeline(ui: &mut Ui, key: &str, weather: &WeatherDef, run: &SpellRun, view: &mut RunView) {
    let spells: Vec<RunSpan> = (run.spells.iter())
        .map(|held| RunSpan {
            from: held.from,
            to: held.to,
            said: weather.spells[held.spell].name.clone(),
            lit: held.spell == run.from,
        })
        .collect();
    let rain: Vec<RunSpan> = (run.spells.iter())
        .filter(|held| weather.spells[held.spell].rain > 0.0)
        .map(|held| RunSpan {
            from: held.from,
            to: held.to,
            said: weather.spells[held.spell].rain.to_string(),
            lit: false,
        })
        .collect();
    let rows = [
        RunRow {
            name: "Spell",
            holds: RunHolds::Spans(&spells),
        },
        RunRow {
            name: "Rain",
            holds: RunHolds::Spans(&rain),
        },
        RunRow {
            name: "Lightning",
            holds: RunHolds::Marks(&run.strikes),
        },
    ];
    let drawn = TimelineRun {
        id: Id::new(("weather run strip", key)),
        lasts: run.lasts,
        playhead: view.playhead,
        rows: &rows,
        said: "One possible run of the spells",
    }
    .show(ui);
    if let Some(seek) = drawn.seek {
        view.playhead = seek;
        if view.began.is_some() {
            let now = ui.input(|input| input.time);
            view.began = Some(now - f64::from(seek / SPEED));
        }
    }
    if drawn.stepped != 0 {
        view.hour = HourOfDay::wrapped(view.hour + drawn.stepped as f32).0;
    }
    if drawn.focused {
        let hours = format!(
            "steps an hour of the day: {:02}:00 now",
            view.hour.round() as u32 % 24
        );
        controls::key_hint_text(ui, &ui::keys::KeyCap::text("← →"), &hours);
    }
    shown::run(
        ui.ctx(),
        engine::field!(WeatherDef, spells),
        (run.lasts, view.playhead),
        (&rows, &drawn),
    );
}

/// The area the weather at `key` is shown over: the one its page was opened from, else the first
/// that uses it, else the one the game starts in.
fn shown_area(editor: &Editor, content: &Content, key: &str) -> Option<AreaId> {
    let project = editor.project.as_ref()?;
    let using = areas::using(project, key);
    let from = areas::opened_from(editor).filter(|from| using.contains(from));
    let shown = from.or_else(|| using.first().cloned());
    match shown {
        Some(area) => content.by_path::<AreaDef>(&area),
        None => Some(content.built::<GameSettings>().start.area),
    }
}

/// Stands the area `area` in the light `lit`, looked at as its own view last looked at it. Where
/// the picture stands.
fn stand(
    editor: &mut Editor,
    ui: &mut Ui,
    content: &Content,
    area: AreaId,
    lit: StageLight,
) -> Option<egui::Rect> {
    let path = area.path(content).to_owned();
    let view_key = format!("preview:{}/{path}", WeatherDef::TABLE);
    let mut state = editor.views.preview.stages.remove(&view_key);
    if state.is_none() {
        let seen = editor.views.area.views.get(&path).map(|view| view.camera);
        let start = content.built::<GameSettings>().start;
        let camera = seen.unwrap_or_else(|| {
            let size = area::loaded(content, area).map(|area| area.size);
            let across = size.map_or(FIRST_SEEN_FROM.0, |size| size.width.max(size.height));
            OrbitCamera {
                target: match size {
                    _ if start.area == area => start.at,
                    Some(size) => size.bounds().center(),
                    None => engine::core::math::Pos::new(0.0, 0.0),
                },
                yaw: Radians(0.0),
                pitch: PITCH.radians(),
                distance: Meters(across.min(FIRST_SEEN_FROM.0)),
                ..OrbitCamera::default()
            }
        });
        state = Some(StageState::looking(camera));
    }
    let mut state = state?;
    let width = ui.available_width();
    let size = Vec2::new(width, (width * 0.62).min(420.0));
    let turntable = view_stage::turntable(
        editor,
        ui,
        &view_key,
        size,
        &mut state,
        Pictured::Area(area),
    );
    editor.views.preview.stages.insert(view_key, state);
    let turntable = turntable?;
    let rect = turntable.rect;
    turntable.stand(editor, ui, Vec::new(), lit);
    Some(rect)
}
