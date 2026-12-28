use std::collections::{BTreeMap, BTreeSet, HashSet};

use engine::core::content::files::without_extension;
use engine::core::content::{
    ContentScope, RULES_FILE, SETTINGS_FILE, STARTER_DIR, fields_file, gltf, identified, media,
    name_of, parent_of, table_of,
};
use engine::systems::messages::MESSAGES_FILE;
use engine::systems::registry;
use serde::{Deserialize, Serialize};

use crate::app::Editor;
use crate::names::title_of_file;
use crate::project::files::{FolderIndex, content_holding, content_of, folder_entry, is_folder};
use crate::project::{
    ContentEdit, FileBytes, MovedOutside, Project, ProjectFiles, keeps_area_scene, scene_file,
};
use crate::usages::{ContentUsage, ContentUsages, deepest_first, is_model};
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

/// Why `path` stays where it is, if the engine finds it there.
pub(crate) fn fixed_place(path: &str) -> Option<&'static str> {
    if path == STARTER_DIR {
        return Some("what every kind starts from is always there");
    }
    if path == SETTINGS_FILE {
        return Some("every game has its settings");
    }
    if path == RULES_FILE {
        return Some("every game has its rules");
    }
    if path == MESSAGES_FILE {
        return Some("every game has its words");
    }
    if registry().default_of(path).is_some() {
        return Some("every kind has its default");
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
    let (stem, rest) = file
        .split_once('.')
        .map_or((file, ""), |(stem, rest)| (stem, rest));
    let base = unnumbered(stem, '_');
    let mut taken = names_beginning(files, folder, base, leaving);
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
pub fn plan(project: &Project, moves: &[PathMove], label: String) -> Result<ContentEdit, String> {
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
    let usages = project.usages_now();
    let named = named_inside(&usages, moves);
    rewrite_named(project, &mut edit, &named)?;
    rewrite_models(project, &mut edit, &named, moves);
    let reader = project.reader();
    for step in moves {
        for entry in entries_of(files, step).cloned() {
            let Some(bytes) = edit.bytes_after(project, &entry) else {
                continue;
            };
            let stands = edit.leaves(&entry);
            let moved = if is_folder(&entry) {
                folder_entry(&step.moved(entry.trim_end_matches('/')).expect("inside"))
            } else {
                step.moved(&entry).expect("inside")
            };
            let both = content_of(&entry).zip(content_of(&moved));
            let known = both
                .filter(|((_, from), _)| fields_file(from) == entry)
                .map(|((_, from), (_, to))| known_as(&bytes, to, reader.scope().identity_at(from)));
            edit.remove(entry);
            match known {
                Some(fields) => edit.write(moved, fields),
                None if stands => edit.write_as_is(moved, bytes),
                None => edit.write(moved, bytes),
            };
        }
    }
    Ok(edit)
}

/// Whether `file` is a part of a bundle, other than its fields.
pub(crate) fn is_bundle_part(file: &str) -> bool {
    content_of(file).is_some_and(|(_, path)| fields_file(path) != file)
}

/// `fields`, those of the content that moves to `path`, stating the `identity` it had where it was.
fn known_as(fields: &FileBytes, path: &str, identity: Option<&str>) -> FileBytes {
    let saved = table_of(path).is_some_and(|table| registry().saved(table));
    identity
        .filter(|_| saved)
        .and_then(|identity| identified(fields, path, identity))
        .map_or_else(|| fields.clone(), FileBytes::from)
}

/// Points every reference to a path that moved on disk at where its file is now, as one step.
pub fn repoint(editor: &mut Editor, moved: &[MovedOutside]) -> Result<(), String> {
    let moved = moved.to_vec();
    editor.act_when_idle("Pointing references where their files are", move |editor| {
        repoint_named(editor, &moved)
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

fn repoint_named(editor: &mut Editor, moved: &[MovedOutside]) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let usages = project.usages_now();
    let named: Vec<(ContentUsage, String, String)> = moved
        .iter()
        .flat_map(|step| {
            usages
                .of_content(&step.from)
                .iter()
                .chain(usages.of_media(&step.from).iter())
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
    editor.try_apply(edit)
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
        ([one], Some(None)) => {
            let name = title_of_file(&one.to);
            format!("Another program moved {name}, and {broken}")
        }
        (_, Some(Some((from, to)))) if folders.iter().all(|folder| *folder == folders[0]) => {
            let (was, now) = (title_of_file(from), title_of_file(to));
            let went = match parent_of(to) {
                _ if was != now => format!("to {now}"),
                "" => "out of its group".to_owned(),
                group => format!("into {}", title_of_file(group)),
            };
            format!("Another program moved {was} {went}, and {broken}")
        }
        (many, _) => format!("Another program moved {} files, and {broken}", many.len()),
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
/// back by its type.
fn rewrite_named(
    project: &Project,
    edit: &mut ContentEdit,
    named: &[(ContentUsage, String, String)],
) -> Result<(), String> {
    let renames: BTreeMap<String, String> = named
        .iter()
        .map(|(_, from, to)| (from.clone(), to.clone()))
        .collect();
    let usages = named.iter().map(|(usage, ..)| usage);
    rewrite_renamed(project, edit, usages, &renames)
}

/// Writes every path `renames` names as a key as its value in the files of `usages`, each read as its
/// type and written back as the game writes it, as the folder stands once `edit` is applied: in the
/// scene of an area only the nodes that name one.
pub(crate) fn rewrite_renamed<'u>(
    project: &Project,
    edit: &mut ContentEdit,
    usages: impl IntoIterator<Item = &'u ContentUsage>,
    renames: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut scenes: BTreeMap<&str, Vec<&ContentUsage>> = BTreeMap::new();
    let mut holders: BTreeSet<&str> = BTreeSet::new();
    for usage in usages {
        match usage.file.as_str() {
            file if keeps_area_scene(file) => scenes.entry(file).or_default().push(usage),
            file if file == SETTINGS_FILE || is_whole(file) || is_of_an_area(file) => {
                holders.insert(file);
            }
            file => holders.extend(content_of(file).map(|(_, path)| path)),
        }
    }
    for (file, usages) in &mut scenes {
        deepest_first(usages);
        let pointers = usages.iter().map(|usage| usage.pointer.as_str());
        edit.update_at_places(project, file, pointers, |json| {
            for usage in usages.iter() {
                let named = usage.named_in(json)?;
                if let Some(to) = renames.get(&named) {
                    usage.point_to(json, (&named, to))?;
                }
            }
            Some(())
        })
        .ok_or_else(|| format!("{} changed since it was read", title_of_file(file)))?;
    }
    if holders.is_empty() {
        return Ok(());
    }
    let reader = project.reader_after(edit);
    for holder in &holders {
        if let Some(area) = content_holding(holder).filter(|_| is_of_an_area(holder)) {
            let fields = reader.rewritten_fields(area, renames)?;
            edit.write_as_is((*holder).to_owned(), FileBytes::from(fields));
            continue;
        }
        if *holder == SETTINGS_FILE {
            edit.take_written_settings(reader.rewritten_settings(renames)?);
            continue;
        }
        if is_whole(holder) {
            for (file, bytes) in reader.rewritten_whole(holder, renames) {
                edit.write(file, FileBytes::from(bytes));
            }
            continue;
        }
        edit.take_written(reader.rewritten(holder, renames)?);
    }
    Ok(())
}

/// Has every model that `moves` takes elsewhere, or that names a picture they do, name its pictures
/// by their paths from where it lands.
fn rewrite_models(
    project: &Project,
    edit: &mut ContentEdit,
    named: &[(ContentUsage, String, String)],
    moves: &[PathMove],
) {
    let lands = |path: &str| {
        let moved = moves.iter().find_map(|step| step.moved(path));
        moved.unwrap_or_else(|| path.to_owned())
    };
    let naming = named.iter().map(|(usage, ..)| usage.file.as_str());
    let moving = (moves.iter())
        .flat_map(|step| entries_of(&project.files, step))
        .map(String::as_str);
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

/// Whether `file` is one of an area's, whose scene is kept beside its fields.
fn is_of_an_area(file: &str) -> bool {
    content_holding(file).is_some_and(|thing| keeps_area_scene(&scene_file(thing)))
}

/// Whether `file` is read as no type's own, so its names are rewritten where they stand.
fn is_whole(file: &str) -> bool {
    file == RULES_FILE || registry().default_of(file).is_some()
}

/// Moves and renames as one step, and points every open tab and the selection at where things
/// went.
pub fn apply(editor: &mut Editor, moves: &[PathMove], label: String) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let edit = plan(project, moves, label)?;
    editor.try_apply(edit)?;
    follow(editor, moves);
    Ok(())
}

/// Points open tabs, the selection, open folders and the cards at hand at where `moves` took what
/// they show.
pub fn follow(editor: &mut Editor, moves: &[PathMove]) {
    let moved = |path: &str| moves.iter().find_map(|step| step.moved(path));
    editor.rename_pages(|page| page.moved(moved));
    editor.views.area.moved(&moved);
    editor.move_scenes(&moved);
    editor.remember(|game| {
        game.outlines.follow(&moved);
        game.hotbar.follow(&moved);
    });
    editor.views.letters.follow(moved);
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

/// Every file and kept folder of `files` that goes with what `step` moves.
fn entries_of<'f>(files: &'f ProjectFiles, step: &PathMove) -> impl Iterator<Item = &'f String> {
    let entries = files.paths_under(&step.from);
    entries.filter(|entry| step.moved(entry.trim_end_matches('/')).is_some())
}

/// Every reference to a path that moves, with that path and where it lands.
fn named_inside(usages: &ContentUsages, moves: &[PathMove]) -> Vec<(ContentUsage, String, String)> {
    let mut named = Vec::new();
    let mut found: HashSet<&str> = HashSet::new();
    for step in moves {
        for (path, uses) in usages.of_all_under(&step.from) {
            if let Some(to) = step.moved(path)
                && found.insert(path)
            {
                named.extend(
                    uses.iter()
                        .map(|usage| (usage, path.to_owned(), to.clone())),
                );
            }
        }
    }
    named
}

/// The names in `folder` that begin with `begins`, ignoring case, in lower case.
fn names_beginning(
    files: &ProjectFiles,
    folder: &str,
    begins: &str,
    leaving: &[String],
) -> HashSet<String> {
    let prefix = match folder {
        "" => String::new(),
        folder => folder_entry(folder),
    };
    let index = files.index();
    let there = index.children.get(folder).into_iter().flatten();
    there
        .filter(|path| begins_alike(file_name(path), begins))
        .flat_map(|path| files.paths_under(path))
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

fn begins_alike(name: &str, begins: &str) -> bool {
    let mut name = name.chars().flat_map(char::to_lowercase);
    let mut begins = begins.chars().flat_map(char::to_lowercase);
    begins.all(|letter| name.next() == Some(letter))
}
