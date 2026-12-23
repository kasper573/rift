//! The hour the editor shows its areas at: none, as they are authored, or an hour of the game's
//! day, held or played through, under which everything that follows the sky is shown as a player
//! finds it then.

use std::sync::Arc;

use engine::core::content::{Content, ContentScope, FolderReader, Over};
use engine::core::script::Expr;
use engine::core::units::{HourOfDay, Seconds};
use engine::systems::GameSettings;
use engine::systems::area::prop::PropId;
use engine::systems::area::sky::Sky;
use engine::systems::area::sky::SkyCondition;
use engine::systems::area::sky::SkyNow;
use engine::systems::area::{AreaModule, DayCycle, LaidModule, Thing, TimeOfDay, Weather};
use engine::systems::messages;
use engine::systems::npc::{NpcDef, NpcId, absence};
use engine::systems::population::{SpawnShare, Spawns};
use engine::systems::requirement as script_condition;
use strum::VariantArray;
use ui::egui::{self, Align, Layout, Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::input::NumberField;
use ui::{chip, controls, input, theme};

use super::{draw, shapes};
use crate::app::Editor;
use crate::keymap::EditorKey;

/// The hour every area view is shown at, and whether the day plays on from it.
#[derive(Default)]
pub struct DayPreview {
    hour: Option<HourOfDay>,
    playing: bool,
    pace: DayPace,
    pointed: bool,
    answered: Option<(u64, Sky, Arc<SkyNow>)>,
}

/// How fast a played day runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray)]
enum DayPace {
    #[default]
    Game,
    Minute,
    Glance,
}

impl DayPace {
    fn name(self) -> &'static str {
        match self {
            DayPace::Game => "at the game's pace",
            DayPace::Minute => "a day a minute",
            DayPace::Glance => "a day in ten seconds",
        }
    }

    fn day_takes(self, cycle: &DayCycle) -> Seconds {
        match self {
            DayPace::Game => cycle.day_length,
            DayPace::Minute => Seconds(60.0),
            DayPace::Glance => Seconds(10.0),
        }
    }
}

impl DayPreview {
    /// The hour of the game's day the areas are shown at; none in their authored light.
    pub fn hour(&self) -> Option<HourOfDay> {
        self.hour
    }

    /// Whether the pointer is over the sky strip, which then takes the day's keys.
    pub fn pointed(&self) -> bool {
        self.pointed
    }

    /// Says whether the pointer is over the sky strip.
    pub(super) fn point(&mut self, pointed: bool) {
        self.pointed = pointed;
    }

    /// The sky an area under `weather` is shown under, answered for a game of `content` read
    /// as the project's `generation`.
    pub fn shown(&mut self, content: &Content, generation: u64, weather: Weather) -> ShownSky {
        let sky = Sky {
            hour: self.hour,
            weather,
            rain: 0.0,
        };
        let now = match &self.answered {
            Some((answered, under, now)) if (*answered, *under) == (generation, sky) => now.clone(),
            _ => {
                let now = Arc::new(SkyNow::under(content, sky));
                self.answered = Some((generation, sky, now.clone()));
                now
            }
        };
        ShownSky {
            content: content.clone(),
            sky,
            now,
        }
    }

    /// Shows the areas at `hour` o'clock, held there.
    pub fn show_at(&mut self, hour: HourOfDay) {
        self.hour = Some(hour);
        self.playing = false;
    }

    /// Moves the hour shown by `hours`, from noon when the areas stood as authored.
    pub fn step(&mut self, hours: f32) {
        let from = self.hour.unwrap_or(HourOfDay::NOON);
        self.hour = Some(HourOfDay::wrapped(from.0.round() + hours));
    }

    /// Moves the hour shown to where the next time of day begins, or the one before.
    pub fn turn(&mut self, content: &Content, later: bool) {
        let Some(cycle) = cycle(content) else {
            return;
        };
        let from = self.hour.unwrap_or(HourOfDay::NOON).0;
        let apart = |begins: f32| {
            if later {
                (begins - from).rem_euclid(24.0)
            } else {
                (from - begins).rem_euclid(24.0)
            }
        };
        let next = cycle
            .times
            .iter()
            .map(|time| time.from.0)
            .filter(|begins| apart(*begins) > f32::EPSILON)
            .min_by(|a, b| apart(*a).total_cmp(&apart(*b)));
        if let Some(begins) = next {
            self.hour = Some(HourOfDay(begins));
        }
    }

    pub fn as_authored(&mut self) {
        self.hour = None;
        self.playing = false;
    }

    pub fn toggle_play(&mut self) {
        self.playing = !self.playing;
        if self.playing && self.hour.is_none() {
            self.hour = Some(HourOfDay::NOON);
        }
    }

    /// Runs a played day on by `seconds`; whether it plays.
    pub fn advance(&mut self, content: &Content, seconds: f32) -> bool {
        let (true, Some(hour), Some(cycle)) = (self.playing, self.hour, cycle(content)) else {
            return false;
        };
        let day = self.pace.day_takes(cycle).0.max(1.0);
        self.hour = Some(HourOfDay::wrapped(hour.0 + seconds / day * 24.0));
        true
    }
}

/// The sky an area is shown under, for what follows it to ask what holds.
pub struct ShownSky {
    content: Content,
    sky: Sky,
    now: Arc<SkyNow>,
}

/// What the sky shown makes of a module that follows it.
pub struct SkyFollowing {
    /// Whether the module is not there under the sky shown.
    pub away: bool,
    /// What it follows, in words.
    pub words: String,
    /// The sign that stands for an npc away now.
    pub sign: Option<PropId>,
}

impl ShownSky {
    pub fn sky(&self) -> Sky {
        self.sky
    }

    /// How much of what follows `when` is there under the sky shown.
    pub fn share(&self, when: Option<&SkyCondition>) -> f32 {
        self.now.share(when)
    }

    /// The time of day that holds, in a game with any.
    pub fn time(&self) -> Option<&TimeOfDay> {
        cycle(&self.content)?.time_at(self.sky.hour.unwrap_or(HourOfDay::NOON))
    }

    /// Whether a population of the game shown draws `share` under the sky shown: not an npc
    /// that is away, nor a share none of which is there.
    pub fn spawns(&self, share: &SpawnShare) -> bool {
        let away = match share.what {
            Spawns::Npc { npc } => self
                .time()
                .zip(npc.get(&self.content).absence())
                .is_some_and(|(time, absence)| absence.span_during(&time.name).is_some()),
            Spawns::Resource { .. } => false,
        };
        !away && self.share(share.when.as_ref()) > 0.0
    }

    /// What the sky makes of `module`, its ids among `reader`'s; none when it follows no sky.
    pub fn following(&self, reader: &FolderReader, module: &AreaModule) -> Option<SkyFollowing> {
        match module {
            AreaModule::Life(life) if let Some((npc, _)) = shapes::standing(life) => {
                self.resident(reader, npc, life.when.as_ref())
            }
            AreaModule::Thing(thing) if let Some(when) = &thing.when => self.object(when),
            AreaModule::Thing(thing) => self.light(reader, thing),
            AreaModule::Life(life) => self.whens(
                life.shares().filter_map(|(_, share)| share.when.as_ref()),
                false,
            ),
            AreaModule::Place(place) => {
                let fog = place.fog.as_ref().and_then(|fog| fog.when.as_ref());
                let sounds = place.sounds.iter().filter_map(|sound| sound.when.as_ref());
                self.whens(fog.into_iter().chain(sounds), place.fog.is_some())
            }
            AreaModule::Building(building) => {
                let openings = building.storeys.iter().flat_map(|storey| &storey.openings);
                self.whens(openings.filter_map(|opening| opening.when.as_ref()), false)
            }
            _ => None,
        }
    }

    /// What the sky makes of who or what stands by itself as `module` of an area as it is played;
    /// none for what stands nowhere by itself, or follows no sky.
    pub fn standing(&self, reader: &FolderReader, module: &LaidModule) -> Option<SkyFollowing> {
        match module {
            LaidModule::Resident(resident) => {
                self.resident(reader, resident.npc, resident.shown.as_ref())
            }
            LaidModule::Object(object) => self.object(object.shown.as_ref()?),
            _ => None,
        }
    }

    /// What the sky makes of `npc`, who stands somewhere for whom `shown` holds.
    fn resident(
        &self,
        reader: &FolderReader,
        npc: NpcId,
        shown: Option<&Expr>,
    ) -> Option<SkyFollowing> {
        let npc = reader
            .path_of(npc)
            .and_then(|npc| self.content.by_path::<NpcDef>(npc));
        let absence = npc
            .and_then(|npc| npc.get(&self.content).absence())
            .filter(|absence| !absence.spans.is_empty());
        let span = absence
            .zip(self.time())
            .and_then(|(absence, time)| absence.span_during(&time.name));
        let shown = shown.and_then(|shown| Some((shown, self.holds(shown)?)));
        if absence.is_none() && shown.is_none() {
            return None;
        }
        let away_during = absence.map(|absence| {
            let times: Vec<&str> = absence
                .spans
                .iter()
                .map(|span| span.time.0.as_str())
                .collect();
            format!("away during {}", times.join(", "))
        });
        let shown_when = shown.map(|(shown, _)| self.shown_when(shown));
        Some(SkyFollowing {
            away: span.is_some() || shown.is_some_and(|(_, holds)| !holds),
            words: away_during
                .into_iter()
                .chain(shown_when)
                .collect::<Vec<_>>()
                .join("; "),
            sign: npc
                .zip(span)
                .and_then(|(npc, span)| absence::sign_of(&self.content, npc, span)),
        })
    }

    /// What the sky makes of a thing whose prop is only a light: away while it is out.
    fn light(&self, reader: &FolderReader, thing: &Thing) -> Option<SkyFollowing> {
        let prop = draw::loaded(&self.content, reader, thing.prop?)?;
        if prop.model.is_some() {
            return None;
        }
        let scope = ContentScope::of(&self.content);
        let light = Over::laid(
            &scope,
            thing.light.as_ref(),
            prop.light.as_ref(),
            "the light",
        );
        self.whens(light.ok()??.when.iter(), true)
    }

    fn object(&self, shown: &Expr) -> Option<SkyFollowing> {
        let holds = self.holds(shown)?;
        Some(SkyFollowing {
            away: !holds,
            words: self.shown_when(shown),
            sign: None,
        })
    }

    /// What the sky makes of something with parts that each follow one of `whens`: away while none
    /// of them holds, for what `goes` with them.
    fn whens<'w>(
        &self,
        whens: impl Iterator<Item = &'w SkyCondition>,
        goes: bool,
    ) -> Option<SkyFollowing> {
        let whens: Vec<&SkyCondition> = whens.collect();
        if whens.is_empty() {
            return None;
        }
        let mut words: Vec<String> = whens
            .iter()
            .map(|when| describe(&self.content, when.condition()))
            .collect();
        words.dedup();
        Some(SkyFollowing {
            away: goes && whens.iter().all(|when| self.share(Some(when)) <= 0.0),
            words: format!("when {}", words.join("; when ")),
            sign: None,
        })
    }

    /// Whether `shown`, a condition of who sees something, holds under the sky shown; none when
    /// it reads who asks, so no hour answers it.
    fn holds(&self, shown: &Expr) -> Option<bool> {
        if engine::core::script::condition::unshared_read(shown).is_some() {
            return None;
        }
        let shares = SkyCondition::from(shown.clone())
            .through(&self.content, [self.sky])
            .ok()?;
        Some(shares.first().is_some_and(|share| *share > 0.0))
    }

    fn shown_when(&self, shown: &Expr) -> String {
        format!("shown when {}", describe(&self.content, shown))
    }
}

/// Plays the day on by the frame's time, when it plays.
pub(super) fn advance(editor: &mut Editor, ui: &Ui) {
    let Some(content) = editor
        .project
        .as_ref()
        .and_then(|project| project.content.clone())
    else {
        return;
    };
    let seconds = ui.input(|input| input.stable_dt).min(0.1);
    if editor.views.area.day.advance(&content, seconds) {
        ui.ctx().request_repaint();
    }
}

/// The hour the areas are shown at, as the sky strip names it.
pub(super) fn said(day: &DayPreview) -> String {
    match day.hour {
        Some(hour) => {
            let minutes = (hour.0 * 60.0).round() as u32 % (24 * 60);
            format!("Hour · {:02}:{:02}", minutes / 60, minutes % 60)
        }
        None => "Hour · as authored".to_owned(),
    }
}

/// The hour's controls, in the menu the sky strip opens: dragged or typed, played, and put back
/// to the light the areas are authored in. None in a game whose day has no cycle.
pub(super) fn menu(editor: &mut Editor, ui: &mut Ui) {
    let Some(content) = editor
        .project
        .as_ref()
        .and_then(|project| project.content.clone())
    else {
        return;
    };
    let Some(cycle) = cycle(&content) else {
        ui.label(theme::muted("This game's day has no cycle to show an hour of.").size(12.5));
        return;
    };
    let day = &mut editor.views.area.day;
    ui.set_min_width(260.0);
    let boxed = input::ROW_HEIGHT + input::frame().total_margin().sum().y;
    let row = Vec2::new(ui.available_width(), boxed);
    let across = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(row, across, |ui| hour_row(ui, day));
    if let Some(hour) = day.hour {
        ui.allocate_ui_with_layout(row, across, |ui| pace_row(ui, day, cycle, hour));
    }
}

/// Whether the game at hand has a day to show an hour of.
pub(super) fn has_cycle(editor: &Editor) -> bool {
    editor
        .project
        .as_ref()
        .and_then(|project| project.content.as_ref())
        .is_some_and(|content| cycle(content).is_some())
}

/// The keys that move the hour the areas are shown at.
pub(super) fn keys(editor: &mut Editor, input: &egui::InputState) {
    let Some(content) = editor
        .project
        .as_ref()
        .and_then(|project| project.content.clone())
    else {
        return;
    };
    let day = &mut editor.views.area.day;
    if EditorKey::TurnEarlier.pressed(input) {
        day.turn(&content, false);
    } else if EditorKey::HourEarlier.pressed(input) {
        day.step(-1.0);
    }
    if EditorKey::TurnLater.pressed(input) {
        day.turn(&content, true);
    } else if EditorKey::HourLater.pressed(input) {
        day.step(1.0);
    }
    if EditorKey::AsAuthored.pressed(input) {
        day.as_authored();
    }
}

/// The hour itself: back to the authored light, played, dragged or typed.
fn hour_row(ui: &mut Ui, day: &mut DayPreview) {
    let authored = match day.hour {
        Some(_) => format!(
            "The light the area is authored in ({})",
            EditorKey::AsAuthored.name()
        ),
        None => format!(
            "Shown in its authored light. Pick an hour of the game's day to see what follows it \
             ({} and {})",
            EditorKey::HourEarlier.name(),
            EditorKey::HourLater.name()
        ),
    };
    if controls::button(ui, "As authored")
        .on_hover_text(authored)
        .clicked()
    {
        match day.hour {
            Some(_) => day.as_authored(),
            None => day.step(0.0),
        }
    }
    let (mark, does) = if day.playing {
        (Mark::Pause, "Pause the day")
    } else {
        (Mark::Play, "Play the day")
    };
    if glyph::button(ui, mark, 13.0, theme::TEXT, does)
        .on_hover_text(does)
        .clicked()
    {
        day.toggle_play();
    }
    let Some(hour) = day.hour else {
        return;
    };
    let beside = HOUR_WIDTH + ui.spacing().item_spacing.x;
    ui.spacing_mut().slider_width =
        (ui.available_width() - beside).clamp(MIN_SLIDER, ui.spacing().slider_width);
    let mut typed = hour.0;
    if controls::slider(ui, &mut typed, 0.0..=24.0).changed()
        | NumberField::new(&mut typed)
            .range(0.0..=24.0)
            .unit("h")
            .width(HOUR_WIDTH)
            .show(ui)
    {
        day.hour = Some(HourOfDay::wrapped(typed));
    }
}

/// How fast a played day runs, and the time of day `hour` falls in.
fn pace_row(ui: &mut Ui, day: &mut DayPreview, cycle: &DayCycle, hour: HourOfDay) {
    controls::combo("day-pace")
        .selected_text(day.pace.name())
        .show_ui(ui, |ui| {
            for &pace in DayPace::VARIANTS {
                ui.selectable_value(&mut day.pace, pace, pace.name());
            }
        });
    if let Some(time) = cycle.time_at(hour) {
        chip::swatch(ui, time.name.0.as_str(), time.color.into());
    }
}

fn cycle(content: &Content) -> Option<&DayCycle> {
    content.try_built::<GameSettings>()?.daylight.as_ref()
}

const HOUR_WIDTH: f32 = 64.0;
const MIN_SLIDER: f32 = 60.0;

fn describe(content: &Content, condition: &Expr) -> String {
    script_condition::describe(content, messages::of(content), condition).plain_words(content)
}
