//! The options under a preview, the same and in the same order on every page: what plays and
//! pauses it, a row for each thing its page asks, and then the weather and the hour it is shown in.
//! A preview plays round after round until it is paused.

use engine::core::content::Content;
use engine::core::units::HourOfDay;
use engine::systems::GameSettings;
use engine::systems::area::Area;
use engine::systems::area::weather::{Weather, Wind};
use strum::{AsRefStr, VariantArray};
use ui::egui::{Rect, Ui, Vec2};
use ui::{controls, form};

use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::shown::ShownWay;
use crate::views::stage::StageLight;

const LEAST: f32 = 80.0;
/// What asks which of what a preview can show it shows.
pub(crate) const SHOWS: &str = "Shows";
/// The tallest a stage is.
const TALLEST: f32 = 480.0;

/// How large the stage of a preview is in `ui`, the same on every page.
pub(crate) fn stage_size(ui: &Ui) -> Vec2 {
    let width = ui.available_width();
    Vec2::new(width, width.min(TALLEST))
}

/// The sky previews are shown under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, AsRefStr)]
#[strum(serialize_all = "lowercase")]
pub enum PreviewSky {
    #[default]
    Fair,
    Overcast,
    Storm,
}

impl PreviewSky {
    /// The weather it is, `fair` being the one its stage begins with.
    fn over(self, fair: Weather) -> Weather {
        match self {
            PreviewSky::Fair => fair,
            PreviewSky::Overcast => Weather {
                clouds: 1.0,
                water: 0.6,
                ..fair
            },
            PreviewSky::Storm => Weather {
                wind: Wind {
                    strength: 1.0,
                    ..fair.wind
                },
                clouds: 1.0,
                water: 1.0,
                rain: 1.0,
                ..fair
            },
        }
    }
}

/// Pauses the preview of the thing at `key` while it plays, and has it play on while it is paused, by
/// the one button that says which or by its key. The button stays, unavailable, while what is shown
/// has nothing that `plays`.
pub(crate) fn play_or_pause(editor: &mut Editor, ui: &mut Ui, key: &str, plays: bool) {
    let toggles = &mut editor.views.toggles;
    let paused = toggles.is_paused(key);
    let word = if paused { "Play" } else { "Pause" };
    if !plays {
        controls::keyed(ui, word, None, false);
        return;
    }
    let cap = EditorKey::PlayPreview.cap();
    let pressed = ui.input_mut(|input| EditorKey::PlayPreview.consume(input));
    if controls::keyed(ui, word, Some(&cap), true).clicked() || pressed {
        if paused {
            toggles.play();
        } else {
            toggles.pause(key);
        }
    }
}

/// The weather and the hour previews are shown in, the same for all of them.
#[derive(Clone, Copy)]
pub struct PreviewLights {
    pub sky: PreviewSky,
    /// The hour of the game's day.
    pub hour: HourOfDay,
}

impl Default for PreviewLights {
    fn default() -> PreviewLights {
        PreviewLights {
            sky: PreviewSky::default(),
            hour: HourOfDay::NOON,
        }
    }
}

impl PreviewLights {
    /// The light a stage on `area` is drawn in.
    pub(crate) fn light(self, area: &Area) -> StageLight {
        StageLight {
            hour: Some(self.hour),
            weather: Some(self.sky.over(area.weather.first())),
            rained: None,
        }
    }
}

pub(crate) fn light(editor: &Editor, area: &Area) -> StageLight {
    editor.views.toggles.lights.light(area)
}

/// Picks the weather and the hour previews are shown in.
pub(crate) fn lights(editor: &mut Editor, ui: &mut Ui) -> Option<ShownWay> {
    let content = editor.loaded()?;
    let skies: Vec<(PreviewSky, String)> = (PreviewSky::VARIANTS.iter())
        .map(|sky| (*sky, sky.as_ref().to_owned()))
        .collect();
    let lights = &mut editor.views.toggles.lights;
    let rect = pick(ui, "Weather", &skies, &mut lights.sky);
    hour_of_day(ui, &content, &mut lights.hour);
    Some(ShownWay {
        name: lights.sky.as_ref().to_owned(),
        rect,
    })
}

/// A row that says whether what it asks for `is` so.
pub(crate) fn tick(ui: &mut Ui, asked: &str, is: &mut bool) {
    form::kv(ui, asked, |ui| {
        controls::check(ui, is, "");
    });
}

/// How wide what answers a row stands: all that what it asks leaves of the panel.
pub(crate) fn rest(ui: &Ui) -> f32 {
    (ui.available_width() - ui.spacing().item_spacing.x).max(LEAST)
}

/// Picks which of `offered` it `is`, each with what it is called, in a row that asks for `asked`.
/// Where the dropdown stands.
pub(crate) fn pick<T: Clone + PartialEq>(
    ui: &mut Ui,
    asked: &str,
    offered: &[(T, String)],
    is: &mut T,
) -> Rect {
    let named = offered.iter().find(|(known, _)| known == is);
    let named = named.map_or("", |(_, name)| name.as_str());
    let mut stands = Rect::NOTHING;
    form::kv(ui, asked, |ui| {
        let shown = controls::combo(("preview option", asked))
            .selected_text(named)
            .width(rest(ui))
            .truncate()
            .show_ui(ui, |ui| {
                for (known, name) in offered {
                    ui.selectable_value(is, known.clone(), name);
                }
            });
        stands = shown.response.rect;
    });
    stands
}

/// Picks the hour of the game's day previews show things at, among the times that day has: nothing
/// for a game without days.
pub(crate) fn hour_of_day(ui: &mut Ui, content: &Content, hour: &mut HourOfDay) {
    let Some(cycle) = content.built::<GameSettings>().daylight.as_ref() else {
        return;
    };
    let times: Vec<(HourOfDay, String)> = if cycle.times.is_empty() {
        let hours = (0..24_u8).map(f32::from);
        hours
            .map(|at| (HourOfDay(at), format!("{at} o'clock")))
            .collect()
    } else {
        let times = cycle.times.iter();
        times
            .map(|time| (cycle.middle_of(time), time.name.0.clone()))
            .collect()
    };
    let holds = match cycle.time_at(*hour) {
        Some(time) => cycle.middle_of(time),
        None => HourOfDay(hour.0.floor()),
    };
    let mut picked = holds;
    pick(ui, "Hour", &times, &mut picked);
    if picked != holds {
        *hour = picked;
    }
}
