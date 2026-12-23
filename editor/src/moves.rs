use std::collections::{BTreeMap, BTreeSet, HashSet};

use engine::core::content::files::without_extension;
use engine::core::content::{
    ContentScope, RULES_FILE, SETTINGS_FILE, STARTER_DIR, fields_file, gltf, identified, media,
    name_of, parent_of, table_of,
};
use engine::systems::registry;
use serde::{Deserialize, Serialize};

use crate::app::Editor;
use crate::names::title_of_file;
use crate::project::files::{FolderIndex, content_of, folder_entry, is_folder};
use crate::project::{ContentEdit, FileBytes, MovedOutside, Project, ProjectFiles};
use crate::tabs::EditorPage;
use crate::usages::{ContentUsage, ContentUsages, is_model};
use ui::words;

/// A file, bundle, media file or folder going from one path to another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathMove {
    pub from: String,
    pub to: String,
}

impl PathMove {
    pub fn new(from: impl Into<String>, to: impl Into<String>) -> PathMove {
        PathMove {
            from: from.into(),
            to: to.into(),
        }
    }

    /// Where `path` lands when this moves: itself if it is what moves, the same place inside it if
    /// it is inside, or beside it if it is one of the files that make it.
    pub fn moved(&self, path: &str) -> Option<String> {
        if path == self.from {
            return Some(self.to.clone());
        }
        let rest = path.strip_prefix(&self.from)?;
        let inside = rest.starts_with('/') || without_extension(path) == Some(&self.from);
        inside.then(|| format!("{}{rest}", self.to))
    }
}

/// What a move does to the folder: the edit, and in how many places it follows what moved.
pub struct PlannedMove {
    pub edit: ContentEdit,
    pub rewritten: usize,
}

/// Why `path` stays where it is, if the engine finds it there.
pub(crate) fn fixed_place(path: &str) -> Option<&'static str> {
    if path == STARTER_DIR {
        return Some("the engine reads the game's default files from this folder");
    }
    if path == SETTINGS_FILE {
        return Some("it is the game's settings, which the engine reads at this path");
    }
    if path == RULES_FILE {
        return Some("it is the game's rules, which the engine reads at this path");
    }
    if registry().default_of(path).is_some() {
        return Some("it is a default file, which the engine reads at this path");
    }
    None
}

/// The path a file or folder named `file` gets in `folder`: `file` itself when no neighbour has
/// its name, ignoring case, or else its name numbered `_2`, `_3`, the first that is free.
/// `leaving` names entries that move away in the same step, whose names are free.
pub(crate) fn free_path(
    files: &ProjectFiles,
    folder: &str,
    file: &str,
    leaving: &[String],
) -> String {
    free_path_among(files, folder, file, leaving, &[])
}

/// `free_path`, with the paths `arriving` in the same step taken as well.
pub(crate) fn free_path_among(
    files: &ProjectFiles,
    folder: &str,
    file: &str,
    leaving: &[String],
    arriving: &[String],
) -> String {
    let mut taken = names_in(files, folder, leaving);
    taken.extend(
        arriving
            .iter()
            .filter(|path| parent_of(path) == folder)
            .map(|path| file_name(path).to_lowercase()),
    );
    let at = |file: &str| match folder {
        "" => file.to_owned(),
        folder => format!("{folder}/{file}"),
    };
    if !taken.contains(&file.to_lowercase()) {
        return at(file);
    }
    let (stem, rest) = file
        .split_once('.')
        .map_or((file, ""), |(stem, rest)| (stem, rest));
    let base = unnumbered(stem, '_');
    let dot = if rest.is_empty() { "" } else { "." };
    (2..)
        .map(|n| format!("{base}_{n}{dot}{rest}"))
        .find(|candidate| !taken.contains(&candidate.to_lowercase()))
        .map(|candidate| at(&candidate))
        .expect("a free name")
}

/// `name` without the number `before` sets off at its end, when it has one of ours: from 2, with no
/// zero before it.
pub(crate) fn unnumbered(name: &str, before: char) -> &str {
    match name.rsplit_once(before) {
        Some((base, number))
            if !base.is_empty()
                && !number.starts_with('0')
                && number.parse::<u32>().is_ok_and(|number| number >= 2) =>
        {
            base
        }
        _ => name,
    }
}

/// Plans each move with every reference to what moves rewritten, as one edit labelled `label`.
pub fn plan(project: &Project, moves: &[PathMove], label: String) -> Result<PlannedMove, String> {
    for step in moves {
        if let Some(reason) = fixed_place(&step.from) {
            return Err(format!("{} stays: {reason}", title_of_file(&step.from)));
        }
        if step.to.starts_with(&format!("{}/", step.from)) {
            return Err(format!(
                "{} can't go inside itself",
                title_of_file(&step.from)
            ));
        }
    }
    let files = &project.files;
    let mut edit = ContentEdit::new(label);
    edit.moves = moves.to_vec();
    let named = named_inside(&project.usages, moves);
    rewrite_named(project, &mut edit, &named)?;
    rewrite_models(project, &mut edit, &named, moves);
    let reader = project.reader();
    for step in moves {
        let entries: Vec<String> = files
            .entries()
            .filter(|entry| step.moved(entry.trim_end_matches('/')).is_some())
            .cloned()
            .collect();
        for entry in entries {
            let Some(bytes) = edit.pending_bytes(files, &entry) else {
                continue;
            };
            let moved = if is_folder(&entry) {
                folder_entry(&step.moved(entry.trim_end_matches('/')).expect("inside"))
            } else {
                step.moved(&entry).expect("inside")
            };
            let bytes = match content_of(&entry).zip(content_of(&moved)) {
                Some(((_, from), (_, to))) if fields_file(from) == entry => {
                    known_as(&bytes, to, reader.scope().identity_at(from))
                }
                _ => bytes,
            };
            edit.remove(entry);
            edit.write(moved, bytes);
        }
    }
    Ok(PlannedMove {
        edit,
        rewritten: named.len(),
    })
}

/// `fields`, those of the content that moves to `path`, stating the `identity` it had where it was.
fn known_as(fields: &FileBytes, path: &str, identity: Option<&str>) -> FileBytes {
    let saved = table_of(path).is_some_and(|table| registry().saved(table));
    identity
        .filter(|_| saved)
        .and_then(|identity| identified(fields, path, identity))
        .map_or_else(|| fields.clone(), FileBytes::from)
}

/// Points every reference to a path that moved on disk at where its file is now, as one step,
/// once the folder's loads are in, saying how many references were rewritten.
pub fn repoint(editor: &mut Editor, moved: &[MovedOutside]) -> Result<(), String> {
    let moved = moved.to_vec();
    editor.act_when_settled("Pointing references where their files are", move |editor| {
        let count = repoint_settled(editor, &moved)?;
        editor.tell_undoable(format!(
            "{count} reference{} now name where their files are",
            words::plural(count)
        ));
        Ok(())
    })
}

/// Points everything that names a file moved on disk at where it is now.
pub(crate) fn point_there(editor: &mut Editor) {
    let moved = editor
        .project
        .as_ref()
        .map(|project| project.moved_outside.clone())
        .unwrap_or_default();
    if let Err(error) = repoint(editor, &moved) {
        editor.warn(error);
    }
}

fn repoint_settled(editor: &mut Editor, moved: &[MovedOutside]) -> Result<usize, String> {
    let project = settled(editor)?;
    let named: Vec<(&ContentUsage, String, String)> = moved
        .iter()
        .flat_map(|step| {
            let usages = &project.usages;
            usages
                .of_content(&step.from)
                .iter()
                .chain(usages.of_media(&step.from))
                .map(|usage| (usage, step.from.clone(), step.to.clone()))
        })
        .collect();
    let label = match moved {
        [one] => format!("What names {} follows it", title_of_file(&one.to)),
        many => format!("What names {} moved files follows them", many.len()),
    };
    let mut edit = ContentEdit::new(label);
    rewrite_named(project, &mut edit, &named)?;
    rewrite_models_outside(project, &mut edit, moved);
    for step in moved {
        keep_identity(project, &mut edit, step);
    }
    let count = named.len();
    editor.try_apply(edit)?;
    Ok(count)
}

/// Has every model that names a picture `moved` on disk, or was itself moved there, name its pictures
/// where they are.
fn rewrite_models_outside(project: &Project, edit: &mut ContentEdit, moved: &[MovedOutside]) {
    let steps = |from: fn(&MovedOutside) -> &String, to: fn(&MovedOutside) -> &String| {
        let steps = moved.iter().map(|step| PathMove::new(from(step), to(step)));
        steps.collect::<Vec<PathMove>>()
    };
    let (there, back) = (
        steps(|step| &step.from, |step| &step.to),
        steps(|step| &step.to, |step| &step.from),
    );
    let through = |steps: &[PathMove], path: &str| {
        let moved = steps.iter().find_map(|step| step.moved(path));
        moved.unwrap_or_else(|| path.to_owned())
    };
    for model in project.files.paths().filter(|path| is_model(path)) {
        let Some(bytes) = project.files.get(model) else {
            continue;
        };
        let was = through(&back, model);
        let moved = model_moved(&bytes, (&was, model), |picture| through(&there, picture));
        if let Some(moved) = moved {
            edit.write(model.clone(), moved.into());
        }
    }
}

/// Writes into the content `step` moved on disk what saves know it by, as the content loaded last
/// tells, where the file came along stating nothing.
fn keep_identity(project: &Project, edit: &mut ContentEdit, step: &MovedOutside) {
    let to = step.to.as_str();
    if project.reader().scope().identity_at(to) != Some(to) {
        return;
    }
    let loaded = project.content.as_ref().map(ContentScope::of);
    let identity = loaded
        .as_ref()
        .and_then(|loaded| loaded.identity_at(&step.from))
        .unwrap_or(&step.from);
    let file = fields_file(to);
    if let Some(fields) = edit.pending_bytes(&project.files, &file) {
        let known = known_as(&fields, to, Some(identity));
        if known[..] != fields[..] {
            edit.write(file, known);
        }
    }
}

/// The open folder with every pending load taken in, so its usages name what the files name now
/// unless that load failed.
pub fn settled(editor: &mut Editor) -> Result<&Project, String> {
    let project = editor.project.as_mut().ok_or("no folder is open")?;
    project.settle();
    Ok(project)
}

/// What the line says of files moved on disk away from what names them: one file, a folder of
/// them, or several files.
pub fn moved_outside_summary(moved: &[MovedOutside], index: &FolderIndex) -> String {
    let references: usize = moved.iter().map(|step| step.references).sum();
    let broken = format!(
        "{references} reference{} to {} {} broken",
        words::plural(references),
        if moved.len() == 1 { "it" } else { "them" },
        if references == 1 { "is" } else { "are" }
    );
    let folders: Vec<Option<(String, String)>> =
        moved.iter().map(|step| moved_folder(step, index)).collect();
    match (moved, folders.first()) {
        ([], _) => String::new(),
        ([_], Some(None)) => format!("A file moved on disk and {broken}"),
        (_, Some(Some((from, to)))) if folders.iter().all(|folder| *folder == folders[0]) => {
            format!("A folder moved on disk, {from} to {to}, and {broken}")
        }
        (many, _) => format!("{} files moved on disk and {broken}", many.len()),
    }
}

/// The folder that took `step`'s file along when it moved, and where it went: the shallowest
/// folder above the file that is gone, matched with where the rest of the file's path now is.
fn moved_folder(step: &MovedOutside, index: &FolderIndex) -> Option<(String, String)> {
    let from: Vec<&str> = step.from.split('/').collect();
    let to: Vec<&str> = step.to.split('/').collect();
    let same = from
        .iter()
        .rev()
        .zip(to.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut folder = from[..from.len() - same].join("/");
    let mut went = to[..to.len() - same].join("/");
    let join = |base: &str, part: &str| match base {
        "" => part.to_owned(),
        base => format!("{base}/{part}"),
    };
    for part in &from[from.len() - same..from.len() - 1] {
        if !folder.is_empty() && !index.folders.contains(&folder) {
            break;
        }
        folder = join(&folder, part);
        went = join(&went, part);
    }
    (!folder.is_empty() && !index.folders.contains(&folder)).then_some((folder, went))
}

/// Writes each reference's new path into the files that hold them, each file read and written
/// back by its type. Gives how many files that touched.
fn rewrite_named(
    project: &Project,
    edit: &mut ContentEdit,
    named: &[(&ContentUsage, String, String)],
) -> Result<usize, String> {
    let renames: BTreeMap<String, String> = named
        .iter()
        .map(|(_, from, to)| (from.clone(), to.clone()))
        .collect();
    rewrite_renamed(
        project,
        edit,
        named.iter().map(|(usage, ..)| usage.file.as_str()),
        &renames,
    )
}

/// Writes every path `renames` names as a key as its value in the content files and settings
/// that `files` belong to, each read as its type and written back as the game writes it, as the
/// folder stands once `edit` is applied. Gives how many files that touched.
pub(crate) fn rewrite_renamed<'f>(
    project: &Project,
    edit: &mut ContentEdit,
    files: impl IntoIterator<Item = &'f str>,
    renames: &BTreeMap<String, String>,
) -> Result<usize, String> {
    let holders: BTreeSet<&str> = files
        .into_iter()
        .filter_map(|file| match file {
            file if file == SETTINGS_FILE || is_whole(file) => Some(file),
            file => content_of(file).map(|(_, path)| path),
        })
        .collect();
    if holders.is_empty() {
        return Ok(0);
    }
    let reader = project.reader_after(edit);
    for holder in &holders {
        if *holder == SETTINGS_FILE {
            for (file, bytes) in reader.rewritten_settings(renames)? {
                edit.write(file, FileBytes::from(bytes));
            }
            continue;
        }
        if is_whole(holder) {
            for (file, bytes) in reader.rewritten_whole(holder, renames) {
                edit.write(file, FileBytes::from(bytes));
            }
            continue;
        }
        let written = reader.rewritten(holder, renames)?;
        for (file, bytes) in written.files {
            edit.write(file, FileBytes::from(bytes));
        }
        for file in written.removed {
            edit.remove(file);
        }
    }
    Ok(holders.len())
}

/// Has every model that `moves` takes elsewhere, or that names a picture they do, name its pictures
/// by their paths from where it lands.
fn rewrite_models(
    project: &Project,
    edit: &mut ContentEdit,
    named: &[(&ContentUsage, String, String)],
    moves: &[PathMove],
) {
    let lands = |path: &str| {
        let moved = moves.iter().find_map(|step| step.moved(path));
        moved.unwrap_or_else(|| path.to_owned())
    };
    let naming = named.iter().map(|(usage, ..)| usage.file.as_str());
    let moving = (project.files.paths().map(String::as_str)).filter(|path| lands(path) != *path);
    let models: BTreeSet<&str> = naming.chain(moving).filter(|path| is_model(path)).collect();
    for model in models {
        let Some(bytes) = edit.pending_bytes(&project.files, model) else {
            continue;
        };
        if let Some(moved) = model_moved(&bytes, (model, &lands(model)), lands) {
            edit.write(model.to_owned(), moved.into());
        }
    }
}

/// The model `bytes` going from one path to another, naming the pictures it draws with where
/// `lands` puts each, and signed if it was: none for one that names them right as it is.
pub(crate) fn model_moved(
    bytes: &[u8],
    (from, to): (&str, &str),
    lands: impl Fn(&str) -> String,
) -> Option<Vec<u8>> {
    let moved = gltf::with_images_renamed(bytes, |uri| {
        let picture = lands(&media::path_from(from, uri)?);
        let named = media::uri_from(to, &picture);
        (named != uri).then_some(named)
    })?;
    let signed = gltf::is_signed(bytes).then(|| gltf::sign(&moved)).flatten();
    Some(signed.unwrap_or(moved))
}

/// Whether `file` is read as no type's own, so its names are rewritten where they stand.
fn is_whole(file: &str) -> bool {
    file == RULES_FILE || registry().default_of(file).is_some()
}

/// Moves and renames as one step, and points every open tab and the selection at where things
/// went. Says how many places follow.
pub fn apply(editor: &mut Editor, moves: &[PathMove], label: String) -> Result<(), String> {
    let project = settled(editor)?;
    let planned = plan(project, moves, label.clone())?;
    let named_in = planned.rewritten;
    editor.try_apply(planned.edit)?;
    follow(editor, moves);
    let mut said = label;
    match named_in {
        0 => {}
        1 => said.push_str(", and the one place that names it follows"),
        places => said.push_str(&format!(", and the {places} places that name it follow")),
    }
    editor.tell_undoable(said);
    Ok(())
}

/// Points open tabs, the selection and open folders at where `moves` took what they show.
pub fn follow(editor: &mut Editor, moves: &[PathMove]) {
    let moved = |path: &str| moves.iter().find_map(|step| step.moved(path));
    editor.rename_pages(|page| match page {
        EditorPage::Script(owner) => moved(&owner.key)
            .map(|to| EditorPage::Script(crate::views::script::ScriptRow::new(&to))),
        EditorPage::Asset { path } => moved(path).map(|path| EditorPage::Asset { path }),
        EditorPage::Rows { table, keys } => {
            keys.iter()
                .any(|key| moved(key).is_some())
                .then(|| EditorPage::Rows {
                    table: table.clone(),
                    keys: keys
                        .iter()
                        .map(|key| moved(key).unwrap_or_else(|| key.clone()))
                        .collect(),
                })
        }
        other => {
            let (table, key) = other.row()?;
            moved(&key).map(|to| EditorPage::for_row(&table, &to))
        }
    });
    for key in &mut editor.selection.keys {
        if let Some(to) = moved(key) {
            *key = to;
        }
    }
    editor.views.area.moved(&moved);
}

/// The last segment of `path`: the name of its file or folder.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `path` renamed to `name`, the name before its first dot, keeping its type.
pub fn renamed(path: &str, name: &str) -> String {
    let file = file_name(path);
    let rest = file.strip_prefix(name_of(path)).unwrap_or("");
    match parent_of(path) {
        "" => format!("{name}{rest}"),
        folder => format!("{folder}/{name}{rest}"),
    }
}

/// Every reference to a path that moves, with that path and where it lands.
fn named_inside<'u>(
    usages: &'u ContentUsages,
    moves: &[PathMove],
) -> Vec<(&'u ContentUsage, String, String)> {
    let mut named = Vec::new();
    for (path, uses) in usages.content().chain(usages.media()) {
        if let Some(to) = moves.iter().find_map(|step| step.moved(path)) {
            named.extend(
                uses.iter()
                    .map(|usage| (usage, path.to_owned(), to.clone())),
            );
        }
    }
    named
}

fn names_in(files: &ProjectFiles, folder: &str, leaving: &[String]) -> HashSet<String> {
    let prefix = match folder {
        "" => String::new(),
        folder => folder_entry(folder),
    };
    files
        .paths_under(&prefix)
        .filter(|entry| {
            !leaving
                .iter()
                .any(|gone| PathMove::new(gone, "").moved(entry).is_some())
        })
        .flat_map(|entry| {
            let beside = content_of(entry).map(|(_, content)| content);
            [Some(entry.as_str()), beside]
        })
        .flatten()
        .filter_map(|path| path.get(prefix.len()..)?.split('/').next())
        .filter(|name| !name.is_empty())
        .map(str::to_lowercase)
        .collect()
}
