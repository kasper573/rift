//! The hour the editor shows its areas at: none, by daylight, or an hour of the game's
//! day, held or played through, under which everything that follows the sky is shown as a player
//! finds it then.

use std::sync::Arc;

use bevy::prelude::World;
use engine::core::content::{Content, ContentScope, FolderReader, Over};
use engine::core::script::condition::{self, CompiledCondition};
use engine::core::script::{Expr, Formula};
use engine::core::units::{HourOfDay, Seconds};
use engine::systems::GameSettings;
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::sky::Sky;
use engine::systems::area::sky::SkyCondition;
use engine::systems::area::sky::SkyNow;
use engine::systems::area::{AreaModule, DayCycle, LaidModule, Thing, TimeOfDay, Weather};
use engine::systems::messages;
use engine::systems::npc::{NpcDef, NpcId, absence};
use engine::systems::population::{SpawnShare, Spawns};
use engine::systems::requirement as script_condition;
use strum::VariantArray;
use ui::egui::{self, Ui, Vec2};
use ui::field::{self, Choice};
use ui::glyph::{self, Mark};
use ui::input::NumberField;
use ui::{controls, menu, theme};

use super::{draw, shapes};
use crate::app::Editor;
use crate::doc::HeldPlace;
use crate::keymap::EditorKey;
use crate::project::IdPaths;

/// The hour every area view is shown at, and whether the day plays on from it.
#[derive(Default)]
pub struct DayPreview {
    hour: Option<HourOfDay>,
    playing: bool,
    pace: DayPace,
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
    /// The hour of the game's day chosen to show the areas at.
    pub fn hour(&self) -> Option<HourOfDay> {
        self.hour
    }

    /// The hour the pictures are lit at: noon while none is chosen, in a game whose day turns.
    pub fn lit(&self, content: &Content) -> Option<HourOfDay> {
        self.hour
            .or_else(|| cycle(content).map(|_| HourOfDay::NOON))
    }

    /// The sky an area under `weather` is shown under, answered for a game of `content` read
    /// as the project's `generation`.
    pub fn shown(&mut self, content: &Content, generation: u64, weather: Weather) -> ShownSky {
        let sky = Sky {
            hour: self.lit(content),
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

    /// Drops the hour chosen: the areas are shown as the game plays them.
    pub fn as_in_play(&mut self) {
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
#[derive(Clone)]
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
    /// The game it is the sky of.
    pub fn content(&self) -> &Content {
        &self.content
    }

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
                .is_some_and(|time| npc.get(&self.content).away_during(&time.name).is_some()),
            Spawns::Resource { .. } => false,
        };
        !away && self.share(share.when.as_ref()) > 0.0
    }

    /// What the sky makes of `module`, its ids among those of `ids`; none when it follows no sky.
    pub fn following(&self, ids: &impl IdPaths, module: &AreaModule) -> Option<SkyFollowing> {
        match module {
            AreaModule::Life(life) if let Some((npc, _)) = shapes::standing(life) => {
                let shown = life.when.as_ref();
                let shown = shown.and_then(|when| self.asked(when));
                self.resident(ids, npc, shown.as_ref())
            }
            AreaModule::Thing(thing) if let Some(when) = &thing.when => {
                self.object(&self.asked(when)?)
            }
            AreaModule::Thing(thing) => self.light(ids, thing),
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
        ids: &impl IdPaths,
        npc: NpcId,
        shown: Option<&Expr>,
    ) -> Option<SkyFollowing> {
        let npc = ids
            .path_of(npc)
            .and_then(|npc| self.content.by_path::<NpcDef>(npc));
        let def = npc.map(|npc| npc.get(&self.content));
        let spans = def.map_or(&[][..], |def| &def.away[..]);
        let span = def
            .zip(self.time())
            .and_then(|(def, time)| def.away_during(&time.name));
        let shown = shown.and_then(|shown| Some((shown, self.holds(shown)?)));
        if spans.is_empty() && shown.is_none() {
            return None;
        }
        let away_during = (!spans.is_empty()).then(|| {
            let times: Vec<&str> = spans.iter().map(|span| span.time.0.as_str()).collect();
            format!("away during {}", times.join(", "))
        });
        let there_when = shown.map(|(shown, _)| self.there_when(shown));
        Some(SkyFollowing {
            away: span.is_some() || shown.is_some_and(|(_, holds)| !holds),
            words: away_during
                .into_iter()
                .chain(there_when)
                .collect::<Vec<_>>()
                .join("; "),
            sign: npc
                .zip(span)
                .and_then(|(npc, span)| absence::sign_of(&self.content, npc, span)),
        })
    }

    /// What the sky makes of a thing whose prop is only a light: away while it is out.
    fn light(&self, ids: &impl IdPaths, thing: &Thing) -> Option<SkyFollowing> {
        let prop = draw::loaded(&self.content, ids, thing.prop?)?;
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
            words: self.there_when(shown),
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
            .filter_map(|when| when.lowered(&self.content).ok())
            .map(|tree| describe(&self.content, &tree))
            .collect();
        words.dedup();
        Some(SkyFollowing {
            away: goes && whens.iter().all(|when| self.share(Some(when)) <= 0.0),
            words: format!("when {}", words.join("; when ")),
            sign: None,
        })
    }

    /// The tree of `when`, as its file states it now: none while it is no condition, which the
    /// load that follows refuses.
    fn asked(&self, when: &Formula) -> Option<Expr> {
        let tree = condition::lower(&self.content, when).ok()?;
        condition::check(&self.content, &tree).ok()?;
        Some(tree)
    }

    /// Whether `shown`, a condition of who sees something, holds under the sky shown; none when
    /// it reads who asks, so no hour answers it.
    fn holds(&self, shown: &Expr) -> Option<bool> {
        let mut world = World::new();
        world.insert_resource(self.content.clone());
        world.insert_resource(self.sky);
        CompiledCondition::new(&self.content, shown).shared(&world)
    }

    fn there_when(&self, shown: &Expr) -> String {
        format!("there when {}", describe(&self.content, shown))
    }
}

/// Whether a sky may make anything of `module`, its ids those of `content`, whichever sky that is.
pub(super) fn may_follow_sky(content: &Content, module: &AreaModule) -> bool {
    match module {
        AreaModule::Life(life) if let Some((npc, _)) = shapes::standing(life) => {
            let npc = content.table::<NpcDef>().get(npc);
            life.when.is_some() || npc.is_some_and(|npc| !npc.away.is_empty())
        }
        AreaModule::Life(life) => life.shares().any(|(_, share)| share.when.is_some()),
        AreaModule::Thing(thing) => {
            let prop = || content.table::<PropDef>().get(thing.prop?);
            thing.when.is_some() || prop().is_some_and(|prop| prop.model.is_none())
        }
        AreaModule::Place(place) => {
            let fog = place.fog.as_ref().and_then(|fog| fog.when.as_ref());
            fog.is_some() || place.sounds.iter().any(|sound| sound.when.is_some())
        }
        AreaModule::Building(building) => {
            let mut openings = building.storeys.iter().flat_map(|storey| &storey.openings);
            openings.any(|opening| opening.when.is_some())
        }
        _ => false,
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

/// What *Seen at* says on its button for the view at `view_key`: *As in play*, or the time of
/// day and the spell chosen, which are a preview.
pub(super) fn seen_at_said(editor: &Editor, view_key: &str, spells: &[String]) -> String {
    let content = (editor.project.as_ref()).and_then(|project| project.content.as_ref());
    let hour = editor.views.area.day.hour.map(|hour| {
        (content.and_then(cycle))
            .and_then(|cycle| cycle.time_at(hour))
            .map_or_else(|| clock(hour), |time| time.name.0.clone())
    });
    let spell = (editor.views.area.view(view_key).shown_spell)
        .and_then(|spell| spells.get(spell.place()).cloned());
    let seen: Vec<String> = [hour, spell].into_iter().flatten().collect();
    if seen.is_empty() {
        "Seen at: As in play".to_owned()
    } else {
        format!("Seen at: {} (preview)", seen.join(", "))
    }
}

/// An hour as a clock shows it.
fn clock(hour: HourOfDay) -> String {
    let minutes = (hour.0 * 60.0).round() as u32 % (24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// What *Seen at* opens: the hour with the game's named times under it and the button that runs
/// the day, in a game whose day turns; the area's spells of weather, where it has more than one;
/// and *As in play*, which drops what was chosen here.
pub(super) fn seen_at_menu(editor: &mut Editor, ui: &mut Ui, view_key: &str, spells: &[String]) {
    let content = (editor.project.as_ref()).and_then(|project| project.content.clone());
    ui.set_width(MENU_WIDTH);
    if let Some(cycle) = content.as_ref().and_then(cycle) {
        let day = &mut editor.views.area.day;
        hour_row(ui, day, cycle);
        ui.horizontal(|ui| {
            let (mark, does) = if day.playing {
                (Mark::Pause, "Stop the day")
            } else {
                (Mark::Play, "Run the day")
            };
            let said = format!("{does} ({})", EditorKey::PlayDay.name());
            let play = glyph::button(ui, mark, 13.0, theme::TEXT, &said);
            crate::shown::stage_strip(ui.ctx(), |strip| {
                strip.controls.push(crate::shown::ShownControl {
                    name: "Run the day".to_owned(),
                    rect: play.rect,
                    on: day.playing,
                });
            });
            if play.clicked() {
                day.toggle_play();
            }
            ui.label("Run the day");
        });
        let paces = DayPace::VARIANTS;
        field::kind_of(
            ui,
            "How fast the day runs",
            paces,
            DayPace::name,
            &mut day.pace,
        );
        ui.separator();
    }
    let view = editor.views.area.view_mut(view_key);
    if spells.len() > 1 {
        ui.label(theme::muted("Weather").size(11.5));
        let choices: Vec<Choice> = spells
            .iter()
            .map(|title| Choice { title, about: None })
            .collect();
        let shown = view.shown_spell.map(HeldPlace::place);
        if let (_, Some(picked)) = field::kinds(ui, "Weather", &choices, shown) {
            view.shown_spell = Some(HeldPlace::new(picked));
        }
        ui.separator();
    }
    let chosen = view.shown_spell.is_some() || editor.views.area.day.hour.is_some();
    if menu::entry_if(ui, chosen, "As in play").clicked() {
        editor.views.area.view_mut(view_key).shown_spell = None;
        editor.views.area.day.as_in_play();
        ui.close();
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

/// The hour as a slider, with the game's named times under it, each where it begins: a click on
/// one shows the areas as it begins.
fn hour_row(ui: &mut Ui, day: &mut DayPreview, cycle: &DayCycle) {
    let width = ui.available_width().max(MIN_SLIDER);
    ui.spacing_mut().slider_width = width - HOUR_WIDTH - ui.spacing().item_spacing.x;
    let mut typed = day.hour.unwrap_or(HourOfDay::NOON).0;
    let slider = ui
        .horizontal(|ui| {
            let slider = controls::slider(ui, &mut typed, 0.0..=24.0);
            let changed = slider.changed()
                | NumberField::new("hour", &mut typed)
                    .range(0.0..=24.0)
                    .unit("h")
                    .width(HOUR_WIDTH)
                    .show(ui);
            if changed {
                day.show_at(HourOfDay::wrapped(typed));
            }
            slider.rect
        })
        .inner;
    let (names, _) = ui.allocate_exact_size(Vec2::new(width, 16.0), egui::Sense::hover());
    let painter = ui.painter_at(names.expand2(Vec2::new(24.0, 0.0)));
    let mut free = f32::NEG_INFINITY;
    for (nth, time) in cycle.times.iter().enumerate() {
        let begins = slider.left() + slider.width() * time.from.0 / 24.0;
        let rect = painter.text(
            egui::pos2(begins.max(free), names.center().y),
            egui::Align2::LEFT_CENTER,
            time.name.0.as_str(),
            egui::FontId::proportional(10.5),
            theme::TEXT,
        );
        free = rect.right() + 5.0;
        painter.line_segment(
            [
                egui::pos2(begins, names.top() - 3.0),
                egui::pos2(begins, names.top() + 2.0),
            ],
            egui::Stroke::new(2.0, time.color),
        );
        let named = ui.interact(
            rect,
            ui.id().with(("time of day", nth)),
            egui::Sense::click(),
        );
        if named
            .on_hover_text(format!("As {} begins", time.name.0))
            .clicked()
        {
            day.show_at(time.from);
        }
    }
}

fn cycle(content: &Content) -> Option<&DayCycle> {
    content.try_built::<GameSettings>()?.daylight.as_ref()
}

/// How wide the list is: the picture it changes stays in sight beside it.
pub(super) const MENU_WIDTH: f32 = 300.0;
const HOUR_WIDTH: f32 = 64.0;
const MIN_SLIDER: f32 = 60.0;

fn describe(content: &Content, condition: &Expr) -> String {
    script_condition::describe(content, messages::of(content), condition).plain_words(content)
}
