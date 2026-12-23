use std::collections::HashSet;
use std::path::Path;
use ui::egui;
use ui::face;
use ui::theme;

use bevy::prelude::{Entity, World};
use engine::core::audio::playback::{self, PlaySfx, SfxDef, SfxPlace};
use engine::core::audio::playback::{Hush, Listener};
use engine::core::audio::soundscape::{Soundscape, SoundscapeZone};
use engine::core::babble::{BabbleDef, BabbleRank, Babbling};
use engine::core::content::Content;
use engine::core::text::{StyledLine, Typewriter};
use engine::core::units::Meters;
use engine::core::units::StoreyPos;
use engine::systems::GameSettings;
use engine::systems::area::sky::Sky;
use engine::systems::area::soundscape::{self, HeardAround, SoundOver, ZoneSource};
use engine::systems::area::{self, AreaId};
use ui::egui::Ui;

use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::project::RowSelection;
use crate::tabs::EditorPage;
use crate::tabs::file_title;
use crate::views::area::hour::ShownSky;
use ui::controls;

const BABBLE_SAMPLE: &str = "The quick brown fox jumps over the lazy dog";

pub struct ListeningPoint {
    pub area: String,
    pub at: StoreyPos,
    /// The sky the point was heard under.
    pub sky: Sky,
    /// What the building the point lies inside hushes of what sounds outside it.
    pub hush: Hush,
    pub heard: Vec<HeardZone>,
    /// The layer played alone, by its zone among those heard and its place in the zone.
    pub solo: Option<(usize, usize)>,
}

/// A zone as heard from a listening point, with what makes it sound.
pub struct HeardZone {
    pub zone: SoundscapeZone,
    pub source: HeardSource,
    /// How loud it is heard there, for its nearness and its hush, 0 to 1.
    pub heard: f32,
    pub hushed: bool,
}

/// What makes a zone sound, as a designer is told it.
pub struct HeardSource {
    pub name: String,
    /// What kind of thing it is and how it is heard: "a prop, 4 m off".
    pub said: String,
    pub pick: Option<SourcePick>,
}

/// What a click on the name of what makes a sound picks.
#[derive(Clone)]
pub enum SourcePick {
    /// The node of the area's scene that lays it.
    Node(String),
    /// The content file that sounds, as a terrain's.
    File(String),
}

/// Hears the area `area_id` from `at` under the sky `sky` shows it under, each zone's source
/// picked by `pick`.
pub fn listen(
    editor: &mut Editor,
    content: &Content,
    area_id: AreaId,
    at: StoreyPos,
    sky: &ShownSky,
    pick: impl Fn(&ZoneSource) -> Option<SourcePick>,
) {
    let area = area::load(content, area_id);
    let hearing = content.built::<GameSettings>().hearing;
    let hush = area.hush(content, area.seen_inside(at));
    let around = HeardAround::of(area, content, at.pos);
    let heard = soundscape::sourced_zones(area, content, &around, |when| sky.share(when))
        .into_iter()
        .filter_map(|(source, zone)| {
            let near = zone.heard_from(at.pos, &hearing)?;
            let hushed = hush.heard_over(zone.shape.bounds());
            let off = Meters((at.pos - zone.shape.nearest(at.pos)).length());
            Some(HeardZone {
                heard: near.hushed(hushed).proximity,
                hushed: hushed < 1.0,
                source: HeardSource {
                    name: source_name(content, &source),
                    said: source_said(&source, off),
                    pick: pick(&source),
                },
                zone,
            })
        })
        .filter(|heard| heard.heard > 0.0)
        .collect();
    editor.views.sound.listening = Some(ListeningPoint {
        area: area_id.path(content).to_owned(),
        at,
        sky: sky.sky(),
        hush,
        heard,
        solo: None,
    });
}

/// What a babble preview says, for the engine to speak in a babble's voice.
pub struct BabbleRequest {
    pub babble: String,
    pub text: String,
}

pub struct SoundViews {
    pub listening: Option<ListeningPoint>,
    /// Sfx rows asked to play this frame, and to stop.
    pub play: Vec<String>,
    pub stop: Vec<String>,
    /// Sfx rows still sounding, as of the last sync.
    pub sounding: HashSet<String>,
    pub babble: Option<BabbleRequest>,
    pub stop_babble: bool,
    pub babble_text: String,
    babbler: Option<Entity>,
}

impl SoundViews {
    pub fn babbling(&self) -> bool {
        self.babbler.is_some()
    }
}

impl Default for SoundViews {
    fn default() -> SoundViews {
        SoundViews {
            listening: None,
            play: Vec::new(),
            stop: Vec::new(),
            sounding: HashSet::new(),
            babble: None,
            stop_babble: false,
            babble_text: BABBLE_SAMPLE.to_owned(),
            babbler: None,
        }
    }
}

/// Plays what the windows asked for through the engine's audio: sfx rows as the game plays them,
/// and a babble speaking a line through the game's own typewriter.
pub fn sync(editor: &mut Editor, world: &mut World) {
    play_listening(
        &editor.views.sound,
        crate::tabs::page_in_front(editor).as_ref(),
        world,
    );
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let views = &mut editor.views.sound;
    let Some(content) = &project.content else {
        return;
    };
    for key in std::mem::take(&mut views.play) {
        if let Some(id) = content.by_path::<SfxDef>(&key) {
            playback::play(
                world,
                PlaySfx {
                    id,
                    place: SfxPlace::Interface,
                },
            );
            views.sounding.insert(key);
        }
    }
    for key in std::mem::take(&mut views.stop) {
        if let Some(id) = content.by_path::<SfxDef>(&key) {
            playback::stop(world, id);
            views.sounding.remove(&key);
        }
    }
    let still: Vec<String> = views
        .sounding
        .iter()
        .filter(|key| {
            content
                .by_path::<SfxDef>(key)
                .is_some_and(|id| playback::is_sounding(world, id))
        })
        .cloned()
        .collect();
    views.sounding = still.into_iter().collect();
    if std::mem::take(&mut views.stop_babble)
        && let Some(previous) = views.babbler.take()
    {
        world.despawn(previous);
    }
    if let Some(request) = views.babble.take()
        && let Some(babble) = content.by_path::<BabbleDef>(&request.babble)
    {
        if let Some(previous) = views.babbler.take() {
            world.despawn(previous);
        }
        let speaker = world
            .spawn((
                Typewriter::default(),
                StyledLine::plain_text(request.text),
                Babbling {
                    babble,
                    place: SfxPlace::Interface,
                    rank: BabbleRank::Foremost,
                },
            ))
            .id();
        views.babbler = Some(speaker);
    }
    if let Some(speaker) = views.babbler
        && world
            .get::<Typewriter>(speaker)
            .is_none_or(Typewriter::is_finished)
    {
        world.despawn(speaker);
        views.babbler = None;
    }
}

pub fn panel(editor: &mut Editor, ui: &mut Ui) {
    let Some(listening) = &editor.views.sound.listening else {
        return;
    };
    let (pos, storey) = (listening.at.pos, listening.at.storey);
    let indoors = if listening.hush.0.is_some() {
        format!(" · indoors, storey {}", storey.0)
    } else {
        String::new()
    };
    let mut stop = false;
    let mut solo = listening.solo;
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.label(theme::muted(format!(
            "Heard at {:.1}, {:.1} in {}{indoors} · what a player there hears at the default settings · {} click moves the listener",
            pos.x,
            pos.y,
            listening.area,
            EditorKey::Listen.name()
        )));
        stop = controls::button(ui, "Stop").clicked();
    });
    ui.add_space(6.0);
    if listening.heard.is_empty() {
        ui.label(theme::muted(
            "Silence: nothing sounds that reaches this spot.",
        ));
    }
    let rows = heard_rows(listening);
    let total: f32 = rows.iter().map(|row| row.power).sum();
    egui::Grid::new("listen")
        .num_columns(3)
        .spacing([28.0, 8.0])
        .striped(true)
        .show(ui, |ui| {
            for row in &rows {
                let heard = &listening.heard[row.zone];
                let layer = &heard.zone.layers[row.layer];
                let share = if total > 0.0 { row.power / total } else { 0.0 };
                ui.vertical(|ui| {
                    ui.label(face::mono(stem(layer.src.as_str())));
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(180.0, 6.0), egui::Sense::hover());
                        ui::paint::ticked_bar(ui.painter(), rect, share, theme::ACCENT, 1);
                        ui.label(theme::muted(format!("{:.0}%", share * 100.0)));
                    });
                });
                ui.vertical(|ui| {
                    let name = &heard.source.name;
                    match &heard.source.pick {
                        Some(pick) => {
                            if ui.link(name).clicked() {
                                picked = Some(pick.clone());
                            }
                        }
                        None => {
                            ui.label(name);
                        }
                    }
                    let said = if heard.hushed {
                        format!("{} · hushed by the building's style", heard.source.said)
                    } else {
                        heard.source.said.clone()
                    };
                    ui.label(theme::muted(said));
                });
                let mut alone = solo == Some((row.zone, row.layer));
                if controls::toggle(ui, "Solo", &mut alone).changed() {
                    solo = alone.then_some((row.zone, row.layer));
                }
                ui.end_row();
            }
        });
    if stop {
        editor.views.sound.listening = None;
        return;
    }
    if let Some(listening) = &mut editor.views.sound.listening {
        listening.solo = solo;
    }
    match picked {
        Some(SourcePick::Node(node)) => {
            if let Some(EditorPage::Area { key } | EditorPage::Blueprint { key }) =
                crate::tabs::page_in_front(editor)
            {
                let table = engine::core::content::table_of(&key)
                    .unwrap_or_default()
                    .to_owned();
                editor.select(RowSelection::parts(&table, &key, vec![node]));
            }
        }
        Some(SourcePick::File(path)) => editor.open_path(&path),
        None => {}
    }
}

/// A layer of a zone heard, by its place, and its power in the mix.
struct HeardRow {
    zone: usize,
    layer: usize,
    power: f32,
}

/// Every layer heard at the point, loudest first, each with its power as the soundscape mixes
/// it: the square of how near it is heard, times its share now.
fn heard_rows(listening: &ListeningPoint) -> Vec<HeardRow> {
    let mut rows: Vec<HeardRow> = listening
        .heard
        .iter()
        .enumerate()
        .flat_map(|(zone, heard)| {
            heard
                .zone
                .layers
                .iter()
                .enumerate()
                .map(move |(layer, sound)| HeardRow {
                    zone,
                    layer,
                    power: heard.heard * heard.heard * sound.share,
                })
        })
        .collect();
    rows.sort_by(|a, b| b.power.total_cmp(&a.power));
    rows
}

/// Plays what the listening point hears through the engine's soundscape, as a player there hears
/// it, while the area it lies in is the tab in front: the layer played alone, if any, alone.
fn play_listening(views: &SoundViews, front: Option<&EditorPage>, world: &mut World) {
    let shown = views.listening.as_ref().filter(
        |listening| matches!(front, Some(EditorPage::Area { key }) if *key == listening.area),
    );
    let (zones, listener, hush) = match shown {
        Some(listening) => {
            let zones = listening
                .heard
                .iter()
                .enumerate()
                .filter_map(|(index, heard)| match listening.solo {
                    None => Some(heard.zone.clone()),
                    Some((zone, layer)) if zone == index => Some(SoundscapeZone {
                        layers: heard.zone.layers.get(layer).cloned().into_iter().collect(),
                        ..heard.zone.clone()
                    }),
                    Some(_) => None,
                })
                .collect();
            (zones, Some(listening.at.pos), listening.hush)
        }
        None => (Vec::new(), None, Hush::default()),
    };
    if world.resource::<Soundscape>().0 != zones {
        world.resource_mut::<Soundscape>().0 = zones;
    }
    if world.resource::<Listener>().0 != listener {
        world.resource_mut::<Listener>().0 = listener;
    }
    if *world.resource::<Hush>() != hush {
        *world.resource_mut::<Hush>() = hush;
    }
}

fn source_name(content: &Content, source: &ZoneSource) -> String {
    let path = match source {
        ZoneSource::Place(heard) => {
            let sounds: Vec<String> = (heard.sounds.iter())
                .map(|(_, sound)| stem(sound.sound.as_str()))
                .collect();
            return sounds.join(" · ");
        }
        ZoneSource::Prop { prop, .. } => prop.path(content),
        ZoneSource::Liquid(heard) => heard.liquid.path(content),
        ZoneSource::Ground { terrain, .. } => terrain.path(content),
    };
    file_title(path).to_owned()
}

fn source_said(source: &ZoneSource, off: Meters) -> String {
    match source {
        ZoneSource::Place(heard) if heard.over == SoundOver::WholeArea => {
            "a place that is the whole area".to_owned()
        }
        ZoneSource::Place(_) => "a place".to_owned(),
        ZoneSource::Prop { .. } => format!("a prop, {:.0} m off", off.0),
        ZoneSource::Liquid(heard) if heard.running => {
            format!("the liquid's run, {:.0} m off", off.0)
        }
        ZoneSource::Liquid(_) => format!("the liquid's shore, {:.0} m off", off.0),
        ZoneSource::Ground { share, .. } => {
            format!("a terrain, {:.0}% of the ground around", share * 100.0)
        }
    }
}

fn stem(src: &str) -> String {
    Path::new(src)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}
