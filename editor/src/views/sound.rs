use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::channel;
use ui::egui::{self, Vec2};
use ui::face;
use ui::theme;

use bevy::prelude::{Assets, Entity, Time, World};
use engine::core::audio::loader::SoundClip;
use engine::core::audio::mix::AudioCategory;
use engine::core::audio::playback::{
    self, PlayClip, PlaySfx, SfxDef, SfxPlace, SfxScalar, SfxTune, SoundClips,
};
use engine::core::audio::playback::{Hush, Listener};
use engine::core::audio::soundscape::{Soundscape, SoundscapeZone};
use engine::core::babble::{BabbleRank, Babbling, Voice};
use engine::core::content::files::without_extension;
use engine::core::content::{AssetKind, AudioRef, Content, sound};
use engine::core::text::{StyledLine, Typewriter};
use engine::core::units::{Meters, PlaybackRate, Seconds, StoreyPos};
use engine::core::work::{WorkKind, WorkStep};
use engine::systems::GameSettings;
use engine::systems::area::sky::Sky;
use engine::systems::area::soundscape::{self, HeardAround, SoundOver, ZoneSource};
use engine::systems::area::{self, AreaId};
use ui::egui::Ui;

use crate::app::Editor;
use crate::forms::{self, FieldOf, FormChange, FormCx};
use crate::inbox::ChannelInbox;
use crate::keymap::EditorKey;
use crate::project::{
    ContentEdit, FileBytes, FileStamp, Project, ProjectFiles, RowSelection, clip_of,
};
use crate::row_form::tune::{self, SFX_TUNE_FIELDS};
use crate::schema;
use crate::tabs::EditorPage;
use crate::tabs::{file_title, shown_path};
use crate::views::area::hour::ShownSky;
use crate::views::own_row::OwnRow;
use serde_json::Value;
use ui::controls;
use ui::glyph::{self, Mark};

const SPOKEN_SAMPLE: &str = "The quick brown fox jumps over the lazy dog";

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

/// A line to speak aloud, and the voice it is spoken in.
pub struct SpokenLine {
    pub voice: Voice,
    pub text: String,
}

/// A clip asked to play as it is, in the game or only brought to it, by its name.
pub enum AskedClip {
    Held(String),
    Brought(String, FileBytes),
}

/// A sound played at one end of what it is drawn between.
struct AskedEnd {
    key: String,
    end: SoundEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SoundEnd {
    Lowest,
    Highest,
}

/// A sound the editor plays, until when, for one that says itself when it is over.
struct PlayingSound {
    path: String,
    since: Seconds,
    until: Option<Seconds>,
}

pub struct SoundViews {
    pub listening: Option<ListeningPoint>,
    /// Sfx rows asked to play this frame, and to stop.
    pub play: Vec<String>,
    pub stop: Vec<String>,
    ends: Vec<AskedEnd>,
    clips: Vec<AskedClip>,
    playing: Vec<PlayingSound>,
    /// The clock the sounds are played by, as of the last sync.
    now: Seconds,
    waves: Waveforms,
    pub speak: Option<SpokenLine>,
    pub stop_speaking: bool,
    pub line: String,
    /// The voice the creature in front was last seen with, and whose it is.
    pub(super) voice_of: Option<(String, Voice)>,
    babbler: Option<Entity>,
}

impl SoundViews {
    pub fn speaking(&self) -> bool {
        self.babbler.is_some()
    }

    pub(super) fn hear(&mut self, clip: AskedClip) {
        self.clips.push(clip);
    }

    fn sounds(&self, path: &str) -> bool {
        self.playing.iter().any(|sound| sound.path == path)
    }

    /// Every sound the editor plays and how long ago it began, the first begun first.
    pub(crate) fn told(&self) -> Vec<(String, Seconds)> {
        let playing = self.playing.iter();
        playing
            .map(|sound| (sound.path.clone(), self.now - sound.since))
            .collect()
    }
}

impl Default for SoundViews {
    fn default() -> SoundViews {
        SoundViews {
            listening: None,
            play: Vec::new(),
            stop: Vec::new(),
            ends: Vec::new(),
            clips: Vec::new(),
            playing: Vec::new(),
            now: Seconds(0.0),
            waves: Waveforms::default(),
            speak: None,
            stop_speaking: false,
            line: SPOKEN_SAMPLE.to_owned(),
            voice_of: None,
            babbler: None,
        }
    }
}

/// Plays what the windows asked for through the engine's audio: sfx rows as the game plays them,
/// and a voice speaking a line through the game's own typewriter.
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
    views.now = Seconds(world.resource::<Time>().elapsed_secs());
    let now = views.now;
    for key in std::mem::take(&mut views.play) {
        if let Some(id) = content.by_path::<SfxDef>(&key) {
            let place = SfxPlace::Interface;
            playback::play(world, PlaySfx { id, place });
            views.playing.push(PlayingSound {
                path: key,
                since: now,
                until: None,
            });
        }
    }
    for AskedEnd { key, end } in std::mem::take(&mut views.ends) {
        let Some(sound) = content.by_path::<SfxDef>(&key).map(|id| id.get(content)) else {
            continue;
        };
        let tune = SfxTune {
            pitch: PlaybackRate(end.of(sound.pitch)),
            volume: end.of(sound.volume),
        };
        play_clip(world, sound.file.clone(), tune);
        views.playing.push(PlayingSound {
            path: key,
            since: now,
            until: Some(now + Seconds(sound.lasts.0 / tune.pitch.0.max(f32::EPSILON))),
        });
    }
    for clip in std::mem::take(&mut views.clips) {
        let plain = SfxTune {
            pitch: PlaybackRate(1.0),
            volume: 1.0,
        };
        let (path, bytes) = match clip {
            AskedClip::Held(path) => {
                play_clip(world, AudioRef::new(path.clone()), plain);
                let bytes = project.files.get(&path);
                (path, bytes)
            }
            AskedClip::Brought(name, bytes) => {
                play_brought(world, &bytes);
                (name, Some(bytes))
            }
        };
        let lasts = bytes.and_then(|bytes| sound::length(bytes).ok());
        views.playing.push(PlayingSound {
            path,
            since: now,
            until: Some(now + lasts.unwrap_or_default()),
        });
    }
    for key in std::mem::take(&mut views.stop) {
        if let Some(id) = content.by_path::<SfxDef>(&key) {
            playback::stop(world, id);
        }
        views.playing.retain(|sound| sound.path != key);
    }
    views.playing.retain(|sound| match sound.until {
        Some(until) => now < until,
        None => content
            .by_path::<SfxDef>(&sound.path)
            .is_some_and(|id| playback::is_sounding(world, id)),
    });
    if std::mem::take(&mut views.stop_speaking)
        && let Some(previous) = views.babbler.take()
    {
        world.despawn(previous);
    }
    if let Some(line) = views.speak.take() {
        if let Some(previous) = views.babbler.take() {
            world.despawn(previous);
        }
        let speaker = world
            .spawn((
                Typewriter::default(),
                StyledLine::plain_text(line.text),
                Babbling {
                    voice: line.voice,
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

/// The page of a sound: its clip, how it plays, and what puts another in its place.
pub(crate) fn fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    key: &str,
    views: &mut SoundViews,
    value: &mut Value,
) -> (FormChange, Option<SoundAct>) {
    let project = cx.project;
    let clip = clip_of(&project.files, key);
    let since = views.playing.iter().find(|sound| sound.path == key);
    let since = since.map(|sound| views.now - sound.since);
    if let Some(clip) = &clip {
        views.waves.show(ui, project, clip, since);
        if since.is_some() {
            ui.ctx().request_repaint();
        }
    }
    let mut asked = None;
    let sound = project.read::<SfxDef>(key).ok();
    ui.horizontal_wrapped(|ui| {
        let plays = ui.input(|input| EditorKey::PlayPreview.pressed(input));
        let cap = EditorKey::PlayPreview.cap();
        if views.sounds(key) {
            if controls::keyed(ui, "Stop", Some(&cap), true).clicked() || plays {
                views.stop.push(key.to_owned());
            }
        } else if controls::keyed(ui, "Play", Some(&cap), true).clicked() || plays {
            views.play.push(key.to_owned());
        }
        let varies = sound.as_ref().is_some_and(|sound| {
            [sound.volume, sound.pitch]
                .iter()
                .any(|scalar| matches!(scalar, SfxScalar::Random(_)))
        });
        for (label, end) in [("Lowest", SoundEnd::Lowest), ("Highest", SoundEnd::Highest)] {
            let button = controls::button_if(ui, varies, label);
            let why = "It always plays the same";
            if button.on_disabled_hover_text(why).clicked() {
                views.ends.push(AskedEnd {
                    key: key.to_owned(),
                    end,
                });
            }
        }
        if controls::marked(ui, Mark::Folder, "Replace the clip…").clicked() {
            asked = Some(SoundAct::Replace);
        }
    });
    ui.add_space(6.0);
    let mut changed = FormChange::default();
    if let Value::Object(object) = value {
        for tuned in &SFX_TUNE_FIELDS {
            let path = format!("/{}", tuned.name);
            let schema = schema::property(cx.root, tuned.name);
            let row = OwnRow {
                label: &schema::title(tuned.name),
                about: forms::about(cx.root, schema),
                field: FieldOf {
                    name: tuned.name,
                    schema,
                    required: true,
                },
                path: &path,
                width: None,
                back: None,
            };
            changed |= row.show(ui, cx, object, |ui, cx, held| {
                forms::as_type::<SfxScalar>(ui, cx, held, &path, |ui, _, scalar| {
                    if tune::scalar(ui, scalar, &tuned.range) {
                        FormChange::at(&path)
                    } else {
                        FormChange::default()
                    }
                })
            });
        }
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if controls::marked(ui, Mark::Edit, "Edit in your audio program").clicked() {
            asked = Some(SoundAct::Edit);
        }
        let more = glyph::button(ui, Mark::More, 14.0, theme::TEXT, "Which program");
        egui::Popup::menu(&more).show(|ui| {
            if ui.button("Another program…").clicked() {
                asked = Some(SoundAct::EditWithAnother);
            }
        });
    });
    (changed, asked)
}

/// What the page of a sound was asked to do with its clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SoundAct {
    Replace,
    Edit,
    EditWithAnother,
}

/// Does what the page of the sound at `key` was asked to.
pub(crate) fn act(editor: &mut Editor, key: &str, asked: SoundAct) {
    let done = match asked {
        SoundAct::Replace => rfd::FileDialog::new()
            .set_title(format!("The clip of {}", shown_path(key)))
            .add_filter("sound", AssetKind::Audio.extensions())
            .pick_file()
            .map_or(Ok(()), |source| replace_clip(editor, key, &source)),
        SoundAct::Edit => open_clip(editor, key),
        SoundAct::EditWithAnother => {
            let picked = rfd::FileDialog::new()
                .set_title("The program sounds are edited in")
                .pick_file();
            let Some(program) = picked else {
                return;
            };
            editor.settings.audio_program = Some(program);
            editor.save_settings();
            open_clip(editor, key)
        }
    };
    if let Err(why) = done {
        editor.warn(why);
    }
}

/// Opens the clip of the sound at `key` in the program its designer picked, else in the one the
/// system opens sounds with.
fn open_clip(editor: &Editor, key: &str) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let clip = clip_of(&project.files, key).ok_or("it has no clip")?;
    let file = project.root.join(clip);
    let opened = match &editor.settings.audio_program {
        Some(program) => std::process::Command::new(program)
            .arg(&file)
            .spawn()
            .map(drop)
            .map_err(|error| format!("{}: {error}", program.display())),
        None => opener::open(&file).map_err(|error| error.to_string()),
    };
    opened.map_err(|why| format!("The clip can't be opened: {why}"))
}

/// Puts the clip in the file `source` in place of the one of the sound at `key`, whichever kind of
/// file either is.
pub fn replace_clip(editor: &mut Editor, key: &str, source: &Path) -> Result<(), String> {
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase());
    let known = AssetKind::Audio.extensions();
    let Some(ext) = ext.filter(|ext| known.contains(&ext.as_str())) else {
        return Err(format!("{name}: a sound is a WAV or a FLAC"));
    };
    let bytes = std::fs::read(source).map_err(|error| format!("{name}: {error}"))?;
    let called = editor.name_of(key);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut edit = ContentEdit::new(format!("Replace the clip of {called} with {name}"));
    put_clip(
        &mut edit,
        &project.files,
        &format!("{key}.{ext}"),
        FileBytes::from(bytes),
    );
    editor.try_apply(edit)
}

/// Writes `bytes` as the clip at `file`, in place of whichever its sound has now.
pub(crate) fn put_clip(edit: &mut ContentEdit, files: &ProjectFiles, file: &str, bytes: FileBytes) {
    let held = without_extension(file).and_then(|sound| clip_of(files, sound));
    if let Some(held) = held.filter(|held| held != file) {
        edit.remove(held);
    }
    edit.write(file, bytes);
}

/// The waveform of each clip shown, worked out once for the clip as it stands.
#[derive(Default)]
struct Waveforms(HashMap<String, (Option<FileStamp>, Waveform)>);

enum Waveform {
    Coming(ChannelInbox<Option<ClipShape>>),
    Drawn(Option<ClipShape>),
}

/// How loud a clip is from its start to its end, as evenly spaced peaks from 0 to 1.
struct ClipShape {
    peaks: Vec<f32>,
    lasts: Seconds,
}

const PEAKS: usize = 100;
const WAVE_HEIGHT: f32 = 84.0;

impl Waveforms {
    fn show(&mut self, ui: &mut Ui, project: &Project, clip: &str, since: Option<Seconds>) {
        let stamp = project.files.stamp_of(clip);
        let held = self.0.get(clip).is_some_and(|(at, _)| *at == stamp);
        if !held && let Some(bytes) = project.files.get(clip) {
            let (sender, receiver) = channel();
            project.work.thread(&SHAPING, move || {
                let _ = sender.send(ClipShape::of(&bytes));
            });
            let coming = Waveform::Coming(ChannelInbox::new(receiver));
            self.0.insert(clip.to_owned(), (stamp, coming));
        }
        let size = Vec2::new(ui.available_width(), WAVE_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Image, true, "The clip as a wave")
        });
        ui::sheet::sunk(ui.painter(), rect, 4.0);
        let Some((_, wave)) = self.0.get_mut(clip) else {
            return;
        };
        if let Waveform::Coming(coming) = wave {
            match coming.try_recv() {
                Ok(shape) => *wave = Waveform::Drawn(shape),
                Err(_) => ui.ctx().request_repaint(),
            }
        }
        match wave {
            Waveform::Coming(_) => {}
            Waveform::Drawn(None) => {
                let mut within = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(10.0)));
                ui::field::refusal(
                    &mut within,
                    "The clip can't be read; the last one that could still plays",
                );
            }
            Waveform::Drawn(Some(shape)) => {
                shape.paint(ui, rect.shrink2(Vec2::new(4.0, 6.0)), since)
            }
        }
    }
}

impl ClipShape {
    fn of(bytes: &[u8]) -> Option<ClipShape> {
        let sound = sound::decode(bytes).ok()?;
        let every = sound.frames.len().div_ceil(PEAKS).max(1);
        let loud = |frame: &[f32; 2]| frame[0].abs().max(frame[1].abs());
        let peaks: Vec<f32> = sound
            .frames
            .chunks(every)
            .map(|some| {
                let louds = some.iter().map(|frame| loud(&[frame.left, frame.right]));
                louds.fold(0.0, f32::max).min(1.0)
            })
            .collect();
        Some(ClipShape {
            peaks,
            lasts: Seconds(sound.frames.len() as f32 / sound.sample_rate as f32),
        })
    }

    fn paint(&self, ui: &Ui, rect: egui::Rect, since: Option<Seconds>) {
        let painter = ui.painter();
        let step = rect.width() / self.peaks.len().max(1) as f32;
        for (index, peak) in self.peaks.iter().enumerate() {
            let x = rect.left() + (index as f32 + 0.5) * step;
            let half = (peak * rect.height() / 2.0).max(0.5);
            let stroke = egui::Stroke::new((step * 0.7).max(1.0), theme::ACCENT);
            painter.vline(x, rect.center().y - half..=rect.center().y + half, stroke);
        }
        if let Some(since) = since.filter(|_| self.lasts.0 > 0.0) {
            let through = (since.0 / self.lasts.0).min(1.0);
            let x = rect.left() + through * rect.width();
            painter.vline(x, rect.y_range(), egui::Stroke::new(1.5, theme::TEXT));
        }
    }
}

static SHAPING: WorkKind = WorkKind::new("Drawing sounds as waves", WorkStep::Preparing);

impl SoundEnd {
    fn of(self, scalar: SfxScalar) -> f32 {
        match (scalar, self) {
            (SfxScalar::Fixed(value), _) => value,
            (SfxScalar::Random([least, _]), SoundEnd::Lowest) => least,
            (SfxScalar::Random([_, most]), SoundEnd::Highest) => most,
        }
    }
}

/// Plays a clip the game doesn't hold.
fn play_brought(world: &mut World, bytes: &FileBytes) {
    let Ok(decoded) = sound::decode(bytes) else {
        return;
    };
    let file = AudioRef::new(blake3::hash(bytes).to_hex().to_string());
    let clip = SoundClip(decoded);
    let handle = world.resource_mut::<Assets<SoundClip>>().add(clip);
    let mut clips = world.resource_mut::<SoundClips>();
    clips.hold(file.clone(), handle);
    let plain = SfxTune {
        pitch: PlaybackRate(1.0),
        volume: 1.0,
    };
    play_clip(world, file, plain);
}

fn play_clip(world: &mut World, clip: AudioRef, tune: SfxTune) {
    let due = world.resource::<Time>().elapsed();
    world.write_message(PlayClip {
        clip,
        category: AudioCategory::Effects,
        place: SfxPlace::Interface,
        tune,
        due,
    });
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
