//! The preview beside a weather's page: flat ground under the chosen spell at an hour of the day,
//! and one possible run of the spells from there, drawn as the game draws them.

use std::sync::Arc;

use engine::core::math::Rng;
use engine::core::time::{TimeCourse, UnixMillis};
use engine::core::units::{Degrees, HourOfDay, Meters, Radians, Seconds};
use engine::systems::area::Pictured;
use engine::systems::area::weather::{ClimateRegion, SpellCourse, Weather, WeatherDef, WeatherId};
use ui::egui::{self, Id, Ui};
use ui::timeline::{RunHolds, RunRow, RunSpan, TimelineRun};
use ui::{controls, tab_stop};

use super::weather::chosen_spell;
use crate::app::Editor;
use crate::shown::{self, ShownPreview, ShownRun};
use crate::views::area::camera::OrbitCamera;
use crate::views::not_shown;
use crate::views::options;
use crate::views::rounds::{Round, RoundTakes};
use crate::views::stage::{self as view_stage, StageLight, StageState};

/// How many spells a run shows from the chosen one on.
const SPELLS_SHOWN: usize = 4;
/// How many times faster than the game a run plays, so a quarter of an hour passes in seconds.
const SPEED: f32 = 60.0;
/// How far off the ground under a weather is first seen from, low enough to see the sky over it.
const SEEN_FROM: Meters = Meters(24.0);
const SEEN_PITCH: Degrees = Degrees(12.0);

/// What the preview of the weather at a path keeps between frames.
#[derive(Clone)]
struct RunView {
    round: Round,
    /// How far into the run it stands, in the run's own seconds.
    playhead: f32,
    seed: u64,
    run: Option<Arc<SpellRun>>,
}

impl RunView {
    fn of(ctx: &egui::Context, key: &str) -> RunView {
        ctx.data(|data| data.get_temp(RunView::id(key)))
            .unwrap_or_else(|| RunView {
                round: Round::default(),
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
    fn weather_at(&self, at: f32) -> Weather {
        let now = ORIGIN.after(Seconds(at));
        let region = ClimateRegion::whole();
        let course = TimeCourse::Since(ORIGIN);
        let along = (self.weather).course_at(course, now, Some(self.first), &region);
        self.weather.weather_at(along, now)
    }
}

/// The preview of the weather at `key`: the area it was opened from, or the first that uses it,
/// under its chosen spell, and what plays a run of its spells. All of it is one stop of the Tab key.
pub(crate) fn preview(editor: &mut Editor, ui: &mut Ui, key: &str) {
    tab_stop::group(ui, "a weather's preview", |ui| {
        stage_and_run(editor, ui, key);
    });
}

fn stage_and_run(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        let size = crate::views::options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(id) = content.by_path::<WeatherDef>(key) else {
        let size = crate::views::options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let weather = id.get(&content);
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
        view.round = Round::default();
    }
    let lasts = view.run.as_ref().map_or(0.0, |run| run.lasts);
    let takes = RoundTakes::just(Seconds(lasts / SPEED));
    let dt = Seconds(ui.input(|input| input.stable_dt));
    let was = view.round.number;
    let paused = editor.views.toggles.is_paused(key);
    if !paused {
        view.round.advance(takes, dt);
        ui.ctx().request_repaint();
    }
    if view.round.number != was {
        view.seed = Rng::random_seed();
        view.run = Some(Arc::new(SpellRun::of(weather, chosen, view.seed)));
    }
    view.playhead = view.round.within(takes.lasts).0 * SPEED;
    let spell = &weather.spells[chosen];
    let lit = StageLight {
        hour: Some(editor.views.toggles.lights.hour),
        weather: Some(match &view.run {
            Some(run) => run.weather_at(view.playhead),
            None => weather.held(chosen),
        }),
        rained: None,
    };
    let stage = stand(editor, ui, key, id, lit);
    options::play_or_pause(editor, ui, key, true);
    if let Some(run) = view.run.clone() {
        let hour = &mut editor.views.toggles.lights.hour;
        timeline(ui, key, weather, &run, (&mut view, hour));
    }
    options::hour_of_day(ui, &content, &mut editor.views.toggles.lights.hour);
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
                    said: spell.name.clone(),
                    running: !paused,
                    way: None,
                }),
            },
        );
    }
    view.keep(ui.ctx(), key);
}

/// The run on its strip: which spell holds when, how hard it rains under each, and when lightning
/// strikes. A click moves the playhead; with the keys on it, the arrows step an hour of the day.
fn timeline(
    ui: &mut Ui,
    key: &str,
    weather: &WeatherDef,
    run: &SpellRun,
    (view, hour): (&mut RunView, &mut HourOfDay),
) {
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
        view.round.begin(Seconds(seek / SPEED));
    }
    if drawn.stepped != 0 {
        *hour = HourOfDay::wrapped(hour.0 + drawn.stepped as f32);
    }
    if drawn.focused {
        let hours = format!(
            "steps an hour of the day: {:02}:00 now",
            hour.0.round() as u32 % 24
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

/// Stands `weather` over the ground its page shows it on, in the light `lit`. Where the picture
/// stands.
fn stand(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    weather: WeatherId,
    lit: StageLight,
) -> Option<egui::Rect> {
    let view_key = format!("preview:{key}");
    let stages = &mut editor.views.preview.stages;
    let mut state = stages.remove(&view_key).unwrap_or_else(|| {
        StageState::looking(OrbitCamera {
            target: view_stage::center(),
            yaw: Radians(0.0),
            pitch: SEEN_PITCH.radians(),
            distance: SEEN_FROM,
            ..OrbitCamera::default()
        })
    });
    let size = options::stage_size(ui);
    let pictured = Pictured::Weather(weather);
    let turntable = view_stage::turntable(editor, ui, &view_key, size, &mut state, pictured);
    editor.views.preview.stages.insert(view_key, state);
    let turntable = turntable?;
    let rect = turntable.rect;
    turntable.stand(editor, ui, Vec::new(), lit);
    Some(rect)
}
