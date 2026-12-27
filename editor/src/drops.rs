//! Files dragged over the window from another program, and what letting go of them does.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use engine::core::audio::playback::SfxDef;
use engine::core::content::{AssetKind, ContentFile, table_of};
use engine::core::work::{WorkKind, WorkStep};
use engine::systems::actor::BodyDef;
use engine::systems::class::ClassDef;
use engine::systems::npc::NpcDef;
use ui::egui::{self, Context};
use ui::{face, sheet, theme, words};

use crate::app::Editor;
use crate::busy;
use crate::forms;
use crate::import::{self, Arrival, ComesAs, sheet::SheetPlace};
use crate::lists;
use crate::names::title_of_file;
use crate::rows::shown_name;
use crate::tabs::{EditorPage, page_in_front};
use crate::views::{letters, prop, sound};

/// What files dropped now are taken as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDrop {
    /// Nobody knows yet: the models among them are being read.
    Reading,
    /// The model of the prop whose page is in front.
    Model { prop: String },
    /// What the body whose page is in front is made of: its model, its clips, its pieces.
    Body { body: String },
    /// The body of the creature or the class whose page is in front.
    BodyOf { creature: String },
    /// The clips of the set of letters in front, or of the one the creature in front speaks with.
    Letters { folder: String },
    /// The clip of the sound whose page is in front, which has none.
    Clip { sound: String },
    /// A new body.
    NewBody,
    /// A new prop each.
    NewProps,
    /// Files of the game, in the folder where most of their kind lie, whatever the window shows.
    Import { folder: String },
    /// This many of them don't come in, the first of them called `name`.
    Refused {
        count: usize,
        name: String,
        why: String,
    },
}

impl FileDrop {
    /// What the files called `names`, held over the window, are taken as.
    pub fn on(editor: &Editor, names: &[String]) -> FileDrop {
        let read = editor.held.as_ref().and_then(HeldFiles::comes_as);
        FileDrop::of(editor, names, read)
    }

    /// What the files called `names` are taken as, `read` what the models among them come in as
    /// once they are read.
    fn of(editor: &Editor, names: &[String], read: Option<&ComesAs>) -> FileDrop {
        let ends = |name: &String, among: &[&str]| {
            let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase());
            ext.is_some_and(|ext| among.contains(&ext.as_str()))
        };
        let clips = !names.is_empty()
            && (names.iter()).all(|name| ends(name, AssetKind::Audio.extensions()));
        let page = page_in_front(editor);
        if names.iter().any(|name| lists::is_model_name(name)) {
            let Some(read) = read else {
                return FileDrop::Reading;
            };
            return match (page, read) {
                (Some(EditorPage::Prop { key }), ComesAs::Props) if names.len() == 1 => {
                    FileDrop::Model { prop: key }
                }
                (Some(EditorPage::Body { key }), ComesAs::Body) => FileDrop::Body { body: key },
                (Some(EditorPage::Row { table, key }), ComesAs::Body)
                    if [NpcDef::TABLE, ClassDef::TABLE].contains(&table.as_str()) =>
                {
                    FileDrop::BodyOf { creature: key }
                }
                (_, ComesAs::Body) => FileDrop::NewBody,
                (_, ComesAs::Props) => FileDrop::NewProps,
                (_, ComesAs::Files) => FileDrop::into_game(editor, names),
                (_, ComesAs::Refused { count, name, why }) => FileDrop::Refused {
                    count: *count,
                    name: name.clone(),
                    why: why.clone(),
                },
            };
        }
        let masks = names.iter().all(|name| ends(name, &["png"]));
        match page {
            Some(EditorPage::Body { key }) if masks || !lists::is_of_a_kind(names) => {
                FileDrop::Body { body: key }
            }
            Some(EditorPage::Letters { folder }) => FileDrop::Letters { folder },
            Some(EditorPage::Row { key, .. })
                if clips && let Some(folder) = letters::spoken_by(editor, &key) =>
            {
                FileDrop::Letters { folder }
            }
            Some(EditorPage::Row { table, key })
                if clips
                    && names.len() == 1
                    && table == SfxDef::TABLE
                    && (editor.project.as_ref())
                        .is_some_and(|project| sound::lacks_clip(project, &key)) =>
            {
                FileDrop::Clip { sound: key }
            }
            _ => FileDrop::into_game(editor, names),
        }
    }

    fn into_game(editor: &Editor, names: &[String]) -> FileDrop {
        FileDrop::Import {
            folder: lists::folder_joined(editor, names),
        }
    }

    /// What letting go of the files called `names` does, in words.
    pub fn said(&self, editor: &Editor, names: &[String]) -> String {
        let files = match names {
            [one] => one.clone(),
            several => words::counted(several.len(), "file"),
        };
        let does = |one: &'static str, several: &'static str| match names {
            [_] => one,
            _ => several,
        };
        let (comes, becomes) = (does("comes", "come"), does("becomes", "become"));
        match self {
            FileDrop::Reading => format!("{files} {comes} in"),
            FileDrop::Model { .. } => format!("{files} {becomes} the model of this thing"),
            FileDrop::Body { body } => {
                format!(
                    "{files} {comes} into {}",
                    named(editor, BodyDef::TABLE, body)
                )
            }
            FileDrop::BodyOf { creature } => {
                let table = table_of(creature).unwrap_or_default();
                let creature = named(editor, table, creature);
                format!("{files} {becomes} the body of {creature}")
            }
            FileDrop::Letters { folder } => {
                let fills = does("fills", "fill");
                format!("{files} {fills} the letters {}", title_of_file(folder))
            }
            FileDrop::Clip { sound } => {
                let sound = (editor.project.as_ref())
                    .map_or_default(|project| forms::name_of_thing(project, sound));
                format!("{files} {becomes} the clip of {sound}")
            }
            FileDrop::NewBody => format!("{files} {comes} in as a body"),
            FileDrop::NewProps => match names {
                [_] => format!("{files} comes in as a prop"),
                _ => format!("{files} come in as props"),
            },
            FileDrop::Import { folder } => {
                let into = lists::group_joined(editor, names, folder);
                format!("{files} {comes} into {into}")
            }
            FileDrop::Refused { count, name, why } => match names {
                [_] => format!("{name} can't come in: {why}"),
                _ => format!("{count} of {files} can't come in, such as {name}: {why}"),
            },
        }
    }
}

/// The files held over the window that need reading to know what they come in as, read beside the
/// frames as the drag comes over it. Letting go of them takes in what was read then.
pub struct HeldFiles {
    paths: Vec<PathBuf>,
    /// Whether they are held over the page of a body, which takes what nothing else does.
    on_a_body: bool,
    reading: HeldReading,
}

enum HeldReading {
    Under(JoinHandle<Arrival>),
    Read(Arrival),
}

impl HeldFiles {
    fn comes_as(&self) -> Option<&ComesAs> {
        match &self.reading {
            HeldReading::Under(_) => None,
            HeldReading::Read(arrival) => Some(arrival.comes_as()),
        }
    }

    /// What was read, once it all is.
    fn finished(self) -> Arrival {
        match self.reading {
            HeldReading::Under(running) => busy::joined(running),
            HeldReading::Read(arrival) => arrival,
        }
    }
}

/// Has the files held over the window read where their names don't say what they come in as.
fn read_held(editor: &mut Editor, ctx: &Context) {
    let (held, let_go) = ctx.input(|input| {
        let held = input.raw.hovered_files.iter();
        let held = held.filter_map(|file| file.path.clone()).collect();
        (held, !input.raw.dropped_files.is_empty())
    });
    // What is let go of now is taken in from what was read of it.
    if let_go {
        return;
    }
    let paths = each_once(held);
    if !paths
        .iter()
        .any(|path| lists::is_model_name(&name_of(path)))
    {
        editor.held = None;
        return;
    }
    let on_a_body = is_on_a_body(editor);
    let known = editor.held.take();
    let known = known.filter(|held| held.paths == paths && held.on_a_body == on_a_body);
    let reading = match known.map(|held| held.reading) {
        Some(HeldReading::Under(running)) if running.is_finished() => {
            HeldReading::Read(busy::joined(running))
        }
        Some(reading) => reading,
        None => {
            let sources = paths.clone();
            let read = move || Arrival::read(&sources, on_a_body, &|_| {});
            HeldReading::Under(editor.work.thread(&READING_HELD, move |_| read()))
        }
    };
    editor.held = Some(HeldFiles {
        paths,
        on_a_body,
        reading,
    });
}

static READING_HELD: WorkKind = WorkKind::new("Reading files", WorkStep::Loading);

impl Editor {
    /// Waits until the files held over the window are read, blocking.
    pub(crate) fn finish_held(&mut self) {
        self.held = self.held.take().map(|held| HeldFiles {
            paths: held.paths.clone(),
            on_a_body: held.on_a_body,
            reading: HeldReading::Read(held.finished()),
        });
    }
}

fn is_on_a_body(editor: &Editor) -> bool {
    matches!(page_in_front(editor), Some(EditorPage::Body { .. }))
}

/// `paths` without those told before: on X11 a drag that moves on before its files are known tells
/// each of them once more.
fn each_once(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut told = HashSet::new();
    paths.retain(|path| told.insert(path.clone()));
    paths
}

/// Takes the files let go of over the window this pass.
pub(crate) fn take(editor: &mut Editor, ctx: &Context) {
    let dropped = ctx.input(|input| {
        let files = input.raw.dropped_files.iter();
        files.map(|file| file.path().to_path_buf()).collect()
    });
    let dropped = each_once(dropped);
    if dropped.is_empty() {
        return;
    }
    let names: Vec<String> = dropped.iter().map(|path| name_of(path)).collect();
    if names.iter().any(|name| lists::is_model_name(name)) {
        let on_a_body = is_on_a_body(editor);
        let held = editor.held.take();
        let held = held.filter(|held| held.paths == dropped && held.on_a_body == on_a_body);
        editor.run_busy(
            import::READING,
            move |progress, _| match held {
                Some(held) => held.finished(),
                None => Arrival::read(&dropped, on_a_body, &|_| progress.one_more()),
            },
            move |editor, arrival| take_models(editor, &names, arrival),
        );
        return;
    }
    match FileDrop::of(editor, &names, None) {
        FileDrop::Letters { folder } => {
            letters::take(editor, &folder, &dropped);
            editor.open_page(EditorPage::Letters { folder });
        }
        FileDrop::Body { body } => {
            let place = on_body(editor, body);
            import::begin(editor, place, dropped);
        }
        FileDrop::Clip { sound } => {
            if let Err(why) = sound::replace_clip(editor, &sound, &dropped[0]) {
                editor.warn(why);
            }
        }
        _ => bring_in(editor, dropped),
    }
}

/// Takes in the files called `names`, models among them, as they were read.
fn take_models(editor: &mut Editor, names: &[String], arrival: Arrival) {
    let place = match FileDrop::of(editor, names, Some(arrival.comes_as())) {
        FileDrop::Model { prop } => {
            if let Some(bytes) = arrival.into_only_file() {
                prop::replace_model(editor, &prop, bytes);
            }
            return;
        }
        FileDrop::Body { body } => on_body(editor, body),
        FileDrop::BodyOf { creature } => SheetPlace::Wearer(creature),
        _ => SheetPlace::Game,
    };
    import::take_in(editor, place, arrival);
}

fn on_body(editor: &Editor, body: String) -> SheetPlace {
    let group = editor.views.body.views.view(&body).group.clone();
    SheetPlace::Body { body, group }
}

/// Brings `sources` into the game, each where most of its kind lie.
pub(crate) fn bring_in(editor: &mut Editor, sources: Vec<PathBuf>) {
    let names: Vec<String> = sources.iter().map(|path| name_of(path)).collect();
    let place = if names.iter().any(|name| lists::is_model_name(name)) {
        SheetPlace::Game
    } else {
        SheetPlace::Folder(lists::folder_joined(editor, &names))
    };
    import::begin(editor, place, sources);
}

/// Says over the window what letting go of the files dragged over it does.
pub(crate) fn show(editor: &mut Editor, ctx: &Context) {
    read_held(editor, ctx);
    let Some(names) = dragged(ctx) else {
        return;
    };
    let drop = FileDrop::on(editor, &names);
    let said = drop.said(editor, &names);
    let comes_in = !matches!(&drop, FileDrop::Refused { count, .. } if *count >= names.len());
    egui::Area::new(egui::Id::new("dragged files"))
        .order(egui::Order::Tooltip)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, BELOW_THE_BAR))
        .interactable(false)
        .show(ctx, |ui| {
            sheet::note(ui, egui::Margin::symmetric(14, 8), |ui| {
                ui.add(egui::Label::new(theme::strong(&said)).extend());
                if comes_in {
                    ui.label(face::small_faint("Let go to bring it in"));
                }
            });
        });
}

/// The names of the files dragged over the window, while any are.
pub fn dragged(ctx: &Context) -> Option<Vec<String>> {
    let (paths, nameless) = ctx.input(|input| {
        let over = &input.raw.hovered_files;
        let paths = over.iter().filter_map(|file| file.path.clone()).collect();
        let nameless = over.iter().filter(|file| file.path.is_none());
        let nameless: Vec<String> = nameless.map(|file| file.mime.clone()).collect();
        (paths, nameless)
    });
    let names = each_once(paths)
        .iter()
        .map(|path| name_of(path))
        .chain(nameless)
        .collect::<Vec<_>>();
    (!names.is_empty()).then_some(names)
}

/// What the thing of `table` at `key` is called.
fn named(editor: &Editor, table: &str, key: &str) -> String {
    let project = editor.project.as_ref();
    let shown = project.and_then(|project| shown_name(project, table, key));
    shown.unwrap_or_else(|| title_of_file(key))
}

const BELOW_THE_BAR: f32 = 56.0;

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}
