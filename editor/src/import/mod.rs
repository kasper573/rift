//! Bringing files from anywhere on disk into a folder of the game as they come: folders whole,
//! archives unpacked, FBX files converted to glTF binaries. They are read in the background, then
//! listed to pick from before anything is written: a file already in the game is replaced only
//! when picked, and one the game would read as content or settings is never imported. A model of a
//! thing that moves by no joints comes in as a prop, and one alone without being asked about.

pub mod elsewhere;
mod fbx;
mod gather;
mod masks;
pub mod model;
pub mod programs;
pub mod repair;
pub mod returning;
pub mod rig;
pub mod sheet;
pub(crate) mod taking;

use std::path::{Path, PathBuf};

use engine::core::audio::playback::SfxDef;
use engine::core::content::files::{FileType, GameFile, classify, part_file, without_extension};
use engine::core::content::media;
use engine::core::content::{AssetKind, ContentFile, fields_file, table_of};
use engine::systems::area::prop::PropDef;
use engine::systems::registry;
use ui::egui::{self, Context, Ui};
use ui::{controls, dialog, form, theme, words};

pub use fbx::glb_of_fbx;
pub use gather::{Came, GatherFailure, Gathered, GatheredFile, gather};

use self::model::Model;
use self::sheet::SheetPlace;
use self::taking::{make_prop, not_a_prop, prop_path};
use crate::app::Editor;
use crate::forms;
use crate::lists::{self, LISTS, ListedThings};
use crate::messages::MessageAction;
use crate::modal::ModalDialog;
use crate::moves::file_name;
use crate::names::title_of_file;
use crate::project::{ContentEdit, FileBytes, Project, ProjectFiles, clip_of, files};
use crate::rows::name_from;
use crate::schema;
use crate::tabs::{EditorPage, page_in_front};
use crate::views::area::{self, kinds::Armed};
use crate::views::prop;
use crate::views::sound::put_clip;

pub struct ImportDialog {
    pub folder: String,
    pub files: Vec<Incoming>,
    pub failed: Vec<GatherFailure>,
    search: String,
    error: Option<String>,
}

/// A file found to import, by its path in the game.
pub struct Incoming {
    pub path: String,
    pub bytes: Vec<u8>,
    pub came: Came,
    pub take: bool,
    pub replaces: bool,
    pub refused: Option<String>,
    /// The model it holds, where it comes in as a prop.
    prop: Option<Model>,
}

/// Files read off the disk to come into the game, and what they come in as.
pub struct Arrival {
    sorted: Sorted,
    comes_as: ComesAs,
}

/// What files brought into the game come in as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComesAs {
    /// A body, or the part of one, all of them together.
    Body,
    /// A prop each.
    Props,
    /// Files of the game as they are, or props among such files.
    Files,
    /// This many of them don't come in, the first of them called `name`.
    Refused {
        count: usize,
        name: String,
        why: String,
    },
}

impl Arrival {
    /// Reads `sources`, let go of over the page of a body where `on_a_body`, `reading` told the
    /// path of each file before it is read.
    pub fn read(sources: &[impl AsRef<Path>], on_a_body: bool, reading: &dyn Fn(&str)) -> Arrival {
        Arrival::of(gather(sources, reading), on_a_body)
    }

    fn of(gathered: Gathered, on_a_body: bool) -> Arrival {
        let sorted = sorted(on_a_body, gathered);
        let comes_as = match &sorted {
            Sorted::Rigged { .. } => ComesAs::Body,
            Sorted::Apart(gathered) => come_apart(gathered),
        };
        Arrival { sorted, comes_as }
    }

    pub fn comes_as(&self) -> &ComesAs {
        &self.comes_as
    }

    /// The bytes of the one file it is, where it is one.
    pub(crate) fn into_only_file(self) -> Option<Vec<u8>> {
        match self.sorted {
            Sorted::Apart(mut gathered) if gathered.files.len() == 1 => {
                gathered.files.pop().map(|file| file.bytes)
            }
            _ => None,
        }
    }
}

/// Reads `sources`, the editor waiting for it, then takes them in where they were let go of: models
/// with joints, files of clips and masks as the body, or the part of one, they become, and anything
/// else from a list of what they hold.
pub fn begin(editor: &mut Editor, place: SheetPlace, sources: Vec<PathBuf>) {
    if editor.project.is_none() {
        editor.warn("Open a game folder to import files into it");
        return;
    }
    let on_a_body = place.is_a_body();
    editor.run_busy(
        READING,
        move |progress| {
            progress.doing("Reading files", None);
            Arrival::read(&sources, on_a_body, &|_| progress.one_more())
        },
        move |editor, arrival| take_in(editor, place, arrival),
    );
}

/// What the editor says it waits on while it reads the files let go of.
pub(crate) const READING: &str = "Reading the files to import";

/// Takes in what was read of the files let go of at `place`.
pub fn take(editor: &mut Editor, place: SheetPlace, gathered: Gathered) {
    let arrival = Arrival::of(gathered, place.is_a_body());
    take_in(editor, place, arrival);
}

/// Takes in the files let go of at `place`.
pub(crate) fn take_in(editor: &mut Editor, place: SheetPlace, arrival: Arrival) {
    let gathered = match arrival.sorted {
        Sorted::Rigged { models, pictures } => {
            if let Err(reason) = sheet::begin(editor, place, models, pictures) {
                editor.warn(format!("It can't come in: {reason}"));
            }
            return;
        }
        Sorted::Apart(gathered) => gathered,
    };
    let Some(project) = &editor.project else {
        return;
    };
    let folder = match &place {
        SheetPlace::Folder(folder) => folder.clone(),
        SheetPlace::Game | SheetPlace::Body { .. } | SheetPlace::Wearer(_) => {
            let names: Vec<String> = (gathered.files.iter())
                .map(|file| file.path.clone())
                .collect();
            lists::folder_joined(editor, &names)
        }
    };
    let (files, failed) = review(&project.files, &folder, gathered);
    let plain = |file: &Incoming| file.take && without_extension(&file.path).is_some();
    let plain = failed.is_empty() && !files.is_empty() && files.iter().all(plain);
    let one_or_sounds = files.len() == 1 || files.iter().all(|file| file.prop.is_none());
    if plain && one_or_sounds {
        match import(editor, files) {
            Ok(made) => came_in(editor, &made),
            Err(error) => editor.warn(error),
        }
        return;
    }
    editor.dialogs.push(ModalDialog::Import(ImportDialog {
        folder,
        files,
        failed,
        search: String::new(),
        error: None,
    }));
}

/// What was gathered, by whether all of it goes into one body.
enum Sorted {
    Rigged {
        models: Vec<(String, Model)>,
        pictures: Vec<(String, Vec<u8>)>,
    },
    Apart(Gathered),
}

fn sorted(on_a_body: bool, gathered: Gathered) -> Sorted {
    let is_picture = |file: &GatheredFile| {
        let name = file.path.to_lowercase();
        on_a_body && name.ends_with(".png")
    };
    let models: Vec<&Model> = (gathered.files.iter())
        .filter_map(|file| file.model.as_ref()?.as_ref().ok())
        .collect();
    let pictures = gathered.files.iter().filter(|file| is_picture(file));
    let only_those = models.len() + pictures.count() == gathered.files.len();
    let jointed = |model: &&Model| model.has_joints() || model.shows_nothing();
    let drawn = || models.iter().filter(|model| !model.shows_nothing());
    // Several bodies at once are each their own, told apart by nobody but whoever brings them.
    let moving = drawn().filter(|model| !model.clips().is_empty()).count();
    let known = drawn()
        .next()
        .map(|model| model.names())
        .unwrap_or_default();
    let apart = drawn().filter(|model| {
        let top = model.top_joint();
        top.is_some_and(|(top, _)| known.contains(&top))
    });
    let one_body = moving <= 1 && apart.count() <= 1;
    let drawn_first = on_a_body || models.iter().any(|model| model.has_joints());
    let rigged = gathered.failed.is_empty()
        && !gathered.files.is_empty()
        && only_those
        && models.iter().all(jointed)
        && drawn_first
        && (one_body || on_a_body);
    if !rigged {
        return Sorted::Apart(gathered);
    }
    let (mut models, mut pictures) = (Vec::new(), Vec::new());
    for file in gathered.files {
        let name = file_name(&file.path);
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let stem = stem.to_owned();
        match file.model {
            Some(Ok(model)) => models.push((stem, model)),
            _ => pictures.push((stem, file.bytes)),
        }
    }
    Sorted::Rigged { models, pictures }
}

/// What the files `gathered` come in as, each by itself.
fn come_apart(gathered: &Gathered) -> ComesAs {
    let types = registry().file_types();
    let mut props = 0;
    let mut refused: Vec<(&str, String)> = (gathered.failed.iter())
        .map(|failure| (failure.path.as_str(), failure.why.clone()))
        .collect();
    for file in &gathered.files {
        match verdict(&file.path, file.model.as_ref(), &types) {
            Verdict::Prop => props += 1,
            Verdict::File => {}
            Verdict::Refused(why) => refused.push((&file.path, why)),
        }
    }
    let count = refused.len();
    match refused.into_iter().next() {
        Some((name, why)) => ComesAs::Refused {
            count,
            name: file_name(name).to_owned(),
            why,
        },
        None if props > 0 && props == gathered.files.len() => ComesAs::Props,
        None => ComesAs::Files,
    }
}

/// What a file comes in as by itself.
enum Verdict {
    Prop,
    File,
    Refused(String),
}

/// What the file at `path` comes in as, `model` what it holds where it is one.
fn verdict(path: &str, model: Option<&Result<Model, String>>, types: &[FileType]) -> Verdict {
    match model {
        Some(Err(why)) => Verdict::Refused(format!("the model doesn't read: {why}")),
        Some(Ok(model)) if is_prop(model) => {
            not_a_prop(model).map_or(Verdict::Prop, Verdict::Refused)
        }
        _ => refusal(path, types).map_or(Verdict::File, Verdict::Refused),
    }
}

/// What `gathered` would bring into `folder` of `files`: every file picked but those already there,
/// and those refused.
pub fn review(
    files: &ProjectFiles,
    folder: &str,
    gathered: Gathered,
) -> (Vec<Incoming>, Vec<GatherFailure>) {
    let types = registry().file_types();
    let incoming = gathered
        .files
        .into_iter()
        .map(|found| {
            let named = as_sound(&found.path).unwrap_or(found.path);
            let path = if folder.is_empty() {
                named
            } else {
                format!("{folder}/{named}")
            };
            let verdict = verdict(&path, found.model.as_ref(), &types);
            let prop = found.model.and_then(Result::ok).filter(is_prop);
            let path = match &prop {
                Some(_) => part_file(&prop_path(&path), ".glb"),
                None => path,
            };
            let refused = match verdict {
                Verdict::Refused(why) => Some(why),
                Verdict::Prop | Verdict::File => None,
            };
            let sound = without_extension(&path);
            let replaces =
                files.contains(&path) || sound.is_some_and(|sound| clip_of(files, sound).is_some());
            Incoming {
                take: refused.is_none() && !replaces,
                path,
                bytes: found.bytes,
                came: found.came,
                replaces,
                refused,
                prop,
            }
        })
        .collect();
    (incoming, gathered.failed)
}

/// Writes every picked file of `incoming` into the game as one step. Gives their paths.
pub fn import(editor: &mut Editor, incoming: Vec<Incoming>) -> Result<Vec<String>, String> {
    let taken: Vec<Incoming> = incoming
        .into_iter()
        .filter(|file| file.take && file.refused.is_none())
        .collect();
    if taken.is_empty() {
        return Err("no file is picked to import".to_owned());
    }
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let tall = prop::walker(editor);
    let mut edit = ContentEdit::new(match &taken[..] {
        [one] => format!("Import {}", title_of_file(&one.path)),
        many => format!("Import {}", words::counted(many.len(), "file")),
    });
    let mut made = Vec::with_capacity(taken.len());
    for file in taken {
        match file.prop {
            Some(model) => {
                let prop = files::content_holding(&file.path).unwrap_or(&file.path);
                make_prop(&mut edit, project, prop, model, tall)
                    .map_err(|why| format!("{}: {why}", title_of_file(prop)))?;
            }
            None => {
                let bytes = FileBytes::from(file.bytes);
                put_clip(&mut edit, &project.files, &file.path, bytes);
            }
        }
        made.push(file.path);
    }
    editor.try_apply(edit)?;
    Ok(made)
}

/// Shows the prop at `prop`, just brought in, and offers to have its model alone: on the stage
/// of an area or a saved group its card is picked up, ready to lay; elsewhere its page opens.
fn prop_came_in(editor: &mut Editor, prop: &str) {
    match page_in_front(editor) {
        Some(EditorPage::Area { key } | EditorPage::Group { key }) => {
            let view = editor.views.area.view_mut(&area::view_key(&key));
            view.drawing.arm(Armed::File(prop.to_owned()));
        }
        _ => editor.open_row(PropDef::TABLE, prop),
    }
    let Some(project) = &editor.project else {
        return;
    };
    let applied = project.history.applied();
    let step = applied.checked_sub(1);
    let step = step.and_then(|last| project.history.steps().get(last));
    let brought: Vec<&str> = step
        .iter()
        .flat_map(|step| &step.after)
        .map(|made| made.file.as_str())
        .collect();
    let pictures = pictures_told(project, &part_file(prop, ".glb"), &brought);
    let text = format!("Imported {} as a prop{pictures}", editor.name_of(prop));
    editor.tell_with(
        text,
        false,
        vec![
            MessageAction::OnlyTheModel { applied },
            MessageAction::Undo { applied },
        ],
    );
}

/// What is told of the pictures the model at `model` draws with, `brought` those that came in with
/// it: the game's own aren't copied, and that is said.
fn pictures_told(project: &Project, model: &str, brought: &[&str]) -> String {
    let bytes = project.files.get(model);
    let named = bytes.map_or_else(Vec::new, |bytes| media::images_named(model, &bytes));
    let (new, there): (Vec<String>, Vec<String>) = named
        .into_iter()
        .map(|(_, path)| path)
        .partition(|path| brought.contains(&path.as_str()));
    let names = |paths: &[String]| {
        let names: Vec<String> = paths.iter().map(|path| title_of_file(path)).collect();
        words::join_and(&names)
    };
    let mut told = String::new();
    if !new.is_empty() {
        told.push_str(&format!(" · {} came with it", names(&new)));
    }
    if !there.is_empty() {
        let it = if there.len() == 1 { "it" } else { "them" };
        told.push_str(&format!(
            " · the game had {} already, so {it} is not copied",
            names(&there)
        ));
    }
    told
}

/// Has the prop the last import made be a model file alone, beside where it was: a step of its
/// own, so taking it back leaves the prop as it came in.
pub(crate) fn only_the_model(editor: &mut Editor) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let step = project.history.steps().get(project.history.applied() - 1);
    let step = step.ok_or("the import is gone")?;
    let made = step.after.iter().find(|after| after.file.ends_with(".glb"));
    let model = &made.ok_or("the import made no model")?.file;
    let prop = files::content_holding(model).unwrap_or(model).to_owned();
    let alone = format!("{}.glb", prop.trim_end_matches(".prop"));
    if project.files.contains(&alone) {
        return Err(format!("{alone} is there already"));
    }
    let bytes = project.files.get(model).ok_or("the model is gone")?;
    let name = forms::name_of_thing(project, &prop);
    let went = stated_by(project, &prop);
    let mut edit = ContentEdit::new(format!("Have {name} be a model file alone"));
    edit.write(alone.clone(), bytes);
    edit.remove(model.clone());
    edit.remove(fields_file(&prop));
    editor.try_apply(edit)?;
    match page_in_front(editor) {
        Some(EditorPage::Area { key } | EditorPage::Group { key }) => {
            let view = editor.views.area.view_mut(&area::view_key(&key));
            view.drawing.disarm();
        }
        _ => editor.open_page(EditorPage::Asset {
            path: alone.clone(),
        }),
    }
    editor.close_pages_of(&prop);
    lists::reveal(editor, &alone);
    let with = match went.as_slice() {
        [] => String::new(),
        went => format!(" with its {}", words::join_and(went)),
    };
    editor.tell_undoable(format!(
        "The prop {name} went{with}: it is a model alone now, and nothing of the game yet"
    ));
    Ok(())
}

/// What the file of the thing at `path` states, as its page calls each.
fn stated_by(project: &Project, path: &str) -> Vec<String> {
    let shape = table_of(path).map(|table| project.shapes.shape_of(table));
    let held = project.files.json(&fields_file(path));
    let fields = held.as_ref().and_then(|held| held.as_object());
    let fields = shape.zip(fields).into_iter().flat_map(|(shape, fields)| {
        fields
            .keys()
            .map(move |name| schema::label(name, schema::property(shape, name)).to_lowercase())
    });
    fields.collect()
}

pub fn dialog(editor: &mut Editor, ctx: &Context, mut dialog: ImportDialog) -> Option<ModalDialog> {
    let mut outcome = None;
    let names: Vec<String> = dialog.files.iter().map(|file| file.path.clone()).collect();
    let into = lists::group_joined(editor, &names, &dialog.folder);
    dialog::card(ctx, "import", 760.0, |ui| {
        dialog::title(ui, &format!("Import into {into}"));
        ui.add_space(4.0);
        listing(ui, &mut dialog);
        if let Some(error) = &dialog.error {
            ui.colored_label(theme::DANGER, error);
        }
        ui.add_space(8.0);
        let picked = dialog.files.iter().filter(|file| file.take).count();
        let label = format!("Import {}", words::counted(picked, "file"));
        match dialog::AnswerRow::new(&label, crate::modal::CANCEL)
            .enabled(picked > 0)
            .confirm_key(false)
            .show(ui)
        {
            Some(dialog::Answer::Confirm) => outcome = Some(true),
            Some(dialog::Answer::Cancel) => outcome = Some(false),
            None => {}
        }
    });
    match outcome {
        Some(true) => match import(editor, std::mem::take(&mut dialog.files)) {
            Ok(made) => {
                came_in(editor, &made);
                editor.tell(format!(
                    "Imported {} into {into}",
                    words::counted(made.len(), "file")
                ));
                None
            }
            Err(error) => {
                editor.warn(error);
                None
            }
        },
        Some(false) => None,
        None => Some(ModalDialog::Import(dialog)),
    }
}

/// Shows the first of the files `made`, the page of a sound for its clip.
fn came_in(editor: &mut Editor, made: &[String]) {
    let Some(first) = made.first() else {
        return;
    };
    match without_extension(first) {
        Some(prop) if table_of(prop) == Some(PropDef::TABLE) => prop_came_in(editor, prop),
        Some(sound) => {
            lists::reveal(editor, sound);
            editor.open_path(sound);
        }
        None => lists::reveal(editor, first),
    }
}

/// The name a clip brought in goes by as a sound of the game: `hit.wav` is `hit.sound.wav`.
fn as_sound(path: &str) -> Option<String> {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let (stem, ext) = name.rsplit_once('.')?;
    let ext = ext.to_lowercase();
    if !AssetKind::Audio.extensions().contains(&ext.as_str()) || without_extension(name).is_some() {
        return None;
    }
    let named = format!("{}.{}.{ext}", name_from(stem), SfxDef::TABLE);
    Some(match folders {
        "" => named,
        folders => format!("{folders}/{named}"),
    })
}

fn listing(ui: &mut Ui, dialog: &mut ImportDialog) {
    let count =
        |test: &dyn Fn(&Incoming) -> bool| dialog.files.iter().filter(|file| test(file)).count();
    let converted = count(&|file| matches!(file.came, Came::Converted { .. }));
    let unpacked = count(&|file| matches!(file.came, Came::Unpacked { .. }));
    let existing = count(&|file| file.replaces);
    let refused = count(&|file| file.refused.is_some());
    let mut said = vec![words::counted(dialog.files.len(), "file")];
    for (count, what) in [
        (converted, "converted from FBX"),
        (unpacked, "unpacked from archives"),
        (existing, "already in the game"),
        (refused, "refused"),
    ] {
        if count > 0 {
            said.push(format!("{count} {what}"));
        }
    }
    ui.label(theme::muted(said.join(" · ")));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut dialog.search)
                .hint_text("filter")
                .desired_width(220.0),
        );
        let search = dialog.search.to_lowercase();
        let shown = |file: &Incoming| {
            file.refused.is_none() && title_of_file(&file.path).to_lowercase().contains(&search)
        };
        if controls::button(ui, "Pick all").clicked() {
            dialog
                .files
                .iter_mut()
                .filter(|file| shown(file))
                .for_each(|file| file.take = true);
        }
        if controls::button(ui, "Pick none").clicked() {
            dialog
                .files
                .iter_mut()
                .filter(|file| shown(file))
                .for_each(|file| file.take = false);
        }
        if existing > 0 && controls::button(ui, "Skip those already in the game").clicked() {
            dialog
                .files
                .iter_mut()
                .filter(|file| file.replaces)
                .for_each(|file| file.take = false);
        }
    });
    let search = dialog.search.to_lowercase();
    let shown: Vec<usize> = (0..dialog.files.len())
        .filter(|&index| {
            title_of_file(&dialog.files[index].path)
                .to_lowercase()
                .contains(&search)
        })
        .collect();
    let row_height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("import-files")
        .max_height(420.0)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, shown.len(), |ui, rows| {
            for &index in &shown[rows] {
                let file = &mut dialog.files[index];
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(file.refused.is_none(), |ui| {
                        controls::tick(ui, &title_of_file(&file.path), &mut file.take);
                    });
                    ui.label(title_of_file(&file.path));
                    ui.label(theme::faint(becomes(&file.path)));
                    match (&file.refused, &file.came) {
                        (Some(why), _) => {
                            ui.colored_label(theme::DANGER, why);
                        }
                        (None, Came::Converted { from }) => {
                            ui.label(theme::faint(format!("from {}", file_name(from))));
                        }
                        _ => {}
                    }
                    if file.replaces && file.refused.is_none() {
                        ui.label(theme::faint(if file.take {
                            "replaces the game's"
                        } else {
                            "kept as the game has it"
                        }));
                    }
                });
            }
        });
    if !dialog.failed.is_empty() {
        form::section_count(ui, "Could not be read", dialog.failed.len());
        egui::ScrollArea::vertical()
            .id_salt("import-failed")
            .max_height(120.0)
            .show(ui, |ui| {
                for failure in &dialog.failed {
                    ui.horizontal(|ui| {
                        ui.label(&failure.path);
                        ui.colored_label(theme::DANGER, &failure.why);
                    });
                }
            });
    }
}

/// The word for what the file brought in at `path` is in the game.
fn becomes(path: &str) -> &'static str {
    let thing = without_extension(path).and_then(table_of);
    let list = thing.and_then(lists::list_of_kind).or_else(|| {
        let kind = AssetKind::of(path)?;
        LISTS
            .iter()
            .find(|list| list.holds == ListedThings::Media(kind))
    });
    list.map_or("file", |list| list.one)
}

/// Whether `model` is a thing that stands there: a mesh that moves by no joints.
fn is_prop(model: &Model) -> bool {
    !model.has_joints() && !model.faces().is_empty()
}

/// Why the file at `path` is never imported: the game would read it as content or settings, or
/// refuse its name, or never see it.
fn refusal(path: &str, types: &[FileType]) -> Option<String> {
    if path.split('/').any(|part| part.starts_with('.')) {
        return Some("hidden: the game never sees it".to_owned());
    }
    let is_clip = without_extension(path).is_some() && AssetKind::of(path).is_some();
    if files::content_holding(path).is_some() && !is_clip {
        return Some("named as content, which is made in the editor".to_owned());
    }
    match classify(path, false, types) {
        Err(problem) => Some(problem.to_string()),
        Ok(Some(GameFile::Settings)) => Some("the game's settings".to_owned()),
        Ok(Some(GameFile::Rules)) => Some("the game's rules".to_owned()),
        Ok(Some(GameFile::Default(_))) => Some("a default file of the game".to_owned()),
        _ => None,
    }
}
