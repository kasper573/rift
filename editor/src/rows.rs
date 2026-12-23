use std::collections::{BTreeMap, HashSet};

use engine::core::content::files::{self, FileShape, NAME_RULE, content_path};
use engine::core::content::serial::TypeTag;
use engine::core::content::{
    ContentFile, FolderReader, MODULES, NOTE_EXTENSION, PartSpec, STARTER_DIR, fields_file,
    name_of, parent_of, table_of, valid_name,
};
use engine::core::script::ListedScriptModule;
use engine::core::script::Node;
use engine::core::script::ScriptDef;
use engine::core::script::ScriptId;
use engine::core::script::ScriptModule;
use engine::core::script::{RunnerKind, Vocabulary};
use engine::systems::area::scene::SCENE_FILE;
use engine::systems::registry;
use serde_json::Value;

use crate::app::Editor;
use crate::lists::list_of_kind;
use crate::make;
use crate::moves::{self, PathMove, file_name, fixed_place, free_path, free_path_among};
use crate::names;
use crate::project::files::{FolderIndex, folder_entry};
use crate::project::{ContentEdit, FileBytes, Project, ProjectFiles};
use crate::row_form::DoingList;
use crate::schema;
use crate::tabs::{file_title, shown_path};
use crate::views::script::nodes as script_nodes;

/// Why `name` can't name a file or folder beside the others in `folder`, leaving out the one at
/// `own` that is being renamed. `kind` is what follows a name in the file's name, its type and
/// extension (`.npc.json`), empty for a folder: two files of different kinds may share a name,
/// as an npc and its model often do.
fn name_problem(
    files: &ProjectFiles,
    folder: &str,
    name: &str,
    kind: &str,
    own: Option<&str>,
) -> Option<String> {
    let note = own.is_some_and(|own| own.ends_with(&format!(".{NOTE_EXTENSION}")));
    if note && (name.is_empty() || name.starts_with('.') || name.contains(['/', '\\'])) {
        return Some(
            "a note's name is any name without a slash, not starting with a dot".to_owned(),
        );
    }
    if !note && !valid_name(name) {
        return Some(format!("a name is {NAME_RULE}"));
    }
    let wanted = format!("{name}{kind}").to_lowercase();
    let prefix = match folder {
        "" => String::new(),
        folder => folder_entry(folder),
    };
    files
        .paths_under(&prefix)
        .filter_map(|entry| entry[prefix.len()..].split('/').next())
        .filter(|file| !file.is_empty())
        .find(|file| {
            let path = format!("{prefix}{file}");
            Some(path.as_str()) != own && file.to_lowercase() == wanted
        })
        .map(|taken| format!("{taken} already has that name here (names ignore case)"))
}

/// What follows the name in the file name of `path`: its type and extension, with the dot.
fn name_kind(path: &str) -> &str {
    let file = moves::file_name(path);
    file.find('.').map_or("", |dot| &file[dot..])
}

/// A name for a variable filling the hole at `pointer`, after the field it fills, none of `taken`.
pub(crate) fn hole_name(pointer: &str, taken: &HashSet<String>) -> String {
    free_name(pointer.rsplit('/').next().unwrap_or("value"), taken)
}

/// `name` as a name within a file, such as a node's or a variable's: `name` itself when none of
/// `taken` has it, ignoring case, or else `name_2`, `name_3`, the first that is free.
pub(crate) fn free_name(name: &str, taken: &HashSet<String>) -> String {
    let is_taken = |candidate: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(candidate));
    if !is_taken(name) {
        return name.to_owned();
    }
    let base = match name.rfind('_') {
        Some(cut) if cut > 0 && name[cut + 1..].chars().all(|c| c.is_ascii_digit()) => &name[..cut],
        _ => name,
    };
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|candidate| !is_taken(candidate))
        .expect("a free name")
}

/// A file name made from what someone typed: lower case, and each run of anything else a name can't
/// hold as one underscore.
pub(crate) fn name_from(text: &str) -> String {
    let mut name = String::new();
    for c in text.trim().to_lowercase().chars() {
        if files::name_char(c) {
            name.push(c);
        } else if !name.ends_with('_') {
            name.push('_');
        }
    }
    name.trim_matches('_').to_owned()
}

/// The path a new content file of `table` named `name` gets in `folder`, numbered when the name is
/// taken there.
pub(crate) fn new_path(files: &ProjectFiles, folder: &str, table: &str, name: &str) -> String {
    free_path(files, folder, &content_file_path("", name, table), &[])
}

fn content_file_path(folder: &str, name: &str, table: &str) -> String {
    let shape = registry().shape_of(table).unwrap_or(FileShape::Json);
    content_path(folder, name, table, shape)
}

/// The folder new things of `table` lie in: the one that holds most of them, and one named after
/// the kind while there are none.
pub(crate) fn home_of(index: &FolderIndex, table: &str) -> String {
    let own = index.paths_of(table).filter(|path| !is_starters(path));
    fullest_folder(own.map(str::to_owned)).unwrap_or_else(|| table.to_owned())
}

/// The folder most of `paths` lie in, leaving out those the engine finds where they are.
pub(crate) fn fullest_folder(paths: impl IntoIterator<Item = String>) -> Option<String> {
    let mut held: BTreeMap<String, usize> = BTreeMap::new();
    for path in paths {
        if fixed_place(&path).is_none() {
            *held.entry(parent_of(&path).to_owned()).or_default() += 1;
        }
    }
    let most = held.values().copied().max()?;
    let (folder, _) = held.into_iter().find(|(_, count)| *count == most)?;
    Some(folder)
}

/// Whether `path` is one of the few things every game starts with, which lie beside its default
/// files.
pub(crate) fn is_starters(path: &str) -> bool {
    path.strip_prefix(STARTER_DIR)
        .is_some_and(|inside| inside.starts_with('/'))
}

/// Whether `folder` holds what every game starts with.
pub(crate) fn is_starters_folder(folder: &str) -> bool {
    folder == STARTER_DIR || is_starters(folder)
}

/// The path a new content file of `table` called `name` gets while nobody types another: nothing
/// where no file can go by what the name leaves.
pub(crate) fn place_for(project: &Project, table: &str, name: &str) -> Option<String> {
    let stem = name_from(name);
    let folder = home_of(&project.files.index(), table);
    valid_name(&stem).then(|| new_path(&project.files, &folder, table, &stem))
}

/// The path of the content file of `table` that `typed` asks for, its type's ending typed or not.
fn typed_place(project: &Project, table: &str, typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    let stem = shown_path(typed);
    let stem = stem.strip_suffix(&format!(".{table}")).unwrap_or(stem);
    if !stem.split('/').all(valid_name) {
        return Err(format!("Each part of a path is {NAME_RULE}"));
    }
    let path = content_file_path(parent_of(stem), file_name(stem), table);
    let index = project.files.index();
    let taken = index
        .paths_of(table)
        .any(|known| known.eq_ignore_ascii_case(&path));
    if taken {
        return Err(format!("{} is another thing's already", shown_path(&path)));
    }
    Ok(path)
}

/// Makes a content file of `table` called `name`, at `at` when a path was typed for it and else
/// where its kind lies. It holds its name and nothing more. Gives its path.
pub fn new_file(
    editor: &mut Editor,
    table: &str,
    name: &str,
    at: Option<&str>,
) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let name = name.trim();
    let path = match at {
        Some(typed) => typed_place(project, table, typed)?,
        None => place_for(project, table, name)
            .ok_or_else(|| format!("A file can't go by that name: it takes {NAME_RULE}"))?,
    };
    let mut edit = ContentEdit::new(format!("New {name}"));
    make::content_file(&mut edit, project, table, &path, name)?;
    editor.try_apply(edit)?;
    Ok(path)
}

/// What a thing of `table` is called while its maker hasn't said.
pub(crate) fn unnamed(table: &str) -> String {
    names::in_words(list_of_kind(table).map_or(table, |list| list.one))
}

/// Makes a content file of `table` and writes its path into `file` at `pointer`, as one step.
pub(crate) fn new_file_into(
    editor: &mut Editor,
    table: &str,
    file: &str,
    pointer: &str,
) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let name = unnamed(table);
    let path = place_for(project, table, &name).ok_or("no file can go by its kind's name")?;
    let mut edit = ContentEdit::new(format!("New {name}"));
    make::content_file(&mut edit, project, table, &path, &name)?;
    edit.update_at::<Option<String>>(project, file, pointer, |target| {
        *target = Some(path.clone())
    })?;
    editor.try_apply(edit)?;
    editor.open_row(table, &path);
    Ok(path)
}

/// Gives the row `key` of `table` a script module naming a new script beside it, run by rows of
/// its kind, as one step: what adding a script module takes when no script runs on its kind yet.
pub fn new_script_module(editor: &mut Editor, table: &str, key: &str) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let runs_on = Vocabulary::get()
        .runner_named(table)
        .ok_or_else(|| format!("a {table} runs no scripts"))?;
    let row = project
        .laid_json(key)
        .ok_or_else(|| format!("{} doesn't read", shown_path(key)))?;
    let reader = project.reader();
    let does = DoingList::of(project.shapes, table)
        .ok_or_else(|| format!("a {table} lists no scripts"))?;
    let mut listed = does.held(&reader, table, &row)?;
    let answered = answered_by(project, &listed);
    let mut edit = ContentEdit::new(String::new());
    let answering = answering_first(project, key, runs_on, &answered)?;
    let (path, reader, script) =
        new_script(&mut edit, project, key, name_of(key), runs_on, answering)?;
    edit.label = format!("New {} run by {}", shown_path(&path), shown_path(key));
    let module = ListedScriptModule::Script(ScriptModule {
        script,
        values: BTreeMap::new(),
    });
    listed.push(reader.to_json(&module)?);
    let row = does.with(&reader, table, &row, &listed)?;
    edit.write_laid(project, key, &row);
    editor.try_apply(edit)?;
    Ok(path)
}

/// The nodes of a new script run by owners of `runs_on`, made for the file `key`: one starting a
/// flow at the first event they answer that none in `answered` is, as every script a row runs
/// needs one and an owner answers each event once.
pub(crate) fn answering_first(
    project: &Project,
    key: &str,
    runs_on: RunnerKind,
    answered: &HashSet<&str>,
) -> Result<BTreeMap<String, Node>, String> {
    let nearby = schema::Nearby::of(project, Some(key));
    let event = script_nodes::free_event(
        &project.reader(),
        &project.catalogue,
        runs_on,
        answered,
        nearby,
    )
    .ok_or_else(|| {
        format!(
            "every event a {} answers already starts a script of {}",
            runs_on.name(),
            shown_path(key)
        )
    })?;
    let name = script_nodes::event_name(&event).unwrap_or("on").to_owned();
    Ok(BTreeMap::from([(name, event)]))
}

/// Writes into `edit` a script of `nodes`, run by owners of `runs_on`, named `name` beside the file
/// `beside`. Gives its path, what reads the files with it, and its id there.
pub(crate) fn new_script(
    edit: &mut ContentEdit,
    project: &Project,
    beside: &str,
    name: &str,
    runs_on: RunnerKind,
    nodes: BTreeMap<String, Node>,
) -> Result<(String, FolderReader, ScriptId), String> {
    let path = new_path(
        &project.files.with(&edit.changes),
        parent_of(beside),
        ScriptDef::TABLE,
        name,
    );
    let script = ScriptDef {
        nodes,
        ..ScriptDef::running_on(runs_on)
    };
    edit.write_content(project, &path, &script)?;
    let reader = project.reader_after(edit);
    let script = reader
        .id_of(&path)
        .ok_or_else(|| format!("{} doesn't read", shown_path(&path)))?;
    Ok((path, reader, script))
}

/// Makes a folder named "folder", numbered when that is taken, in `parent`. Gives its path.
pub fn new_folder(editor: &mut Editor, parent: &str) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let path = free_path(&project.files, parent, "folder", &[]);
    let mut edit = ContentEdit::new(match parent {
        "" => "New folder".to_owned(),
        parent => format!("New folder in {}", shown_path(parent)),
    });
    edit.write(folder_entry(&path), FileBytes::from([]));
    editor.try_apply(edit)?;
    Ok(path)
}

/// Makes an empty note named "note" in `folder`. Gives its path.
pub(crate) fn new_note(editor: &mut Editor, folder: &str) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let path = free_path(
        &project.files,
        folder,
        &format!("note.{NOTE_EXTENSION}"),
        &[],
    );
    let mut edit = ContentEdit::new(format!("New note {path}"));
    edit.write(path.clone(), FileBytes::from([]));
    editor.try_apply(edit)?;
    Ok(path)
}

/// Copies the file or bundle at `path` beside it. A thing's copy goes by its name with the next
/// free number, and its page opens. Gives where the copy landed.
pub fn duplicate(editor: &mut Editor, path: &str) -> Result<String, String> {
    let label = format!("Duplicate {}", editor.name_of(path));
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let index = project.files.index();
    let Some(table) = table_of(path).filter(|_| index.is_content(path)) else {
        let copies = copy_into(editor, &[path.to_owned()], parent_of(path), label)?;
        return copies
            .into_iter()
            .next()
            .ok_or_else(|| "nothing was copied".to_owned());
    };
    let name = shown_name(project, table, path).map(|name| {
        let taken: HashSet<String> = index
            .paths_of(table)
            .filter_map(|known| shown_name(project, table, known))
            .map(|name| name.to_lowercase())
            .collect();
        next_free(&name, &taken)
    });
    let stem = name.as_deref().map(name_from);
    let stem = stem.filter(|stem| valid_name(stem));
    let stem = stem.unwrap_or_else(|| name_of(path).to_owned());
    let copy = new_path(&project.files, parent_of(path), table, &stem);
    let mut edit = ContentEdit::new(label);
    write_copy(&mut edit, project, path, &copy)?;
    if let Some(name) = &name {
        write_name(&mut edit, project, table, &copy, name);
    }
    let table = table.to_owned();
    editor.try_apply(edit)?;
    editor.open_row(&table, &copy);
    Ok(copy)
}

/// The name players read of the thing at `path`, a file of `table`, as the files stand now.
pub(crate) fn shown_name(project: &Project, table: &str, path: &str) -> Option<String> {
    let name = registry().shown_name(table, &*project.laid_json(path)?)?;
    Some(name).filter(|name| !name.trim().is_empty())
}

/// `name` with the next number none of `taken`, names in lower case, has: *Wolf 2* after *Wolf*.
fn next_free(name: &str, taken: &HashSet<String>) -> String {
    let base = moves::unnumbered(name, ' ');
    (2..)
        .map(|number| format!("{base} {number}"))
        .find(|candidate| !taken.contains(&candidate.to_lowercase()))
        .expect("a free name")
}

/// Has the thing at `path`, a file of `table`, called `name` once `edit` is applied, where its kind
/// goes by a name players read.
fn write_name(edit: &mut ContentEdit, project: &Project, table: &str, path: &str, name: &str) {
    let Some(field) = registry().name_field(table) else {
        return;
    };
    edit.update_json(&project.files, &fields_file(path), |fields| {
        let named = Value::String(name.to_owned());
        fields.as_object_mut()?.insert(field.to_owned(), named);
        Some(())
    });
}

/// Writes into `edit` a copy at `copy` of what is at `path`, a file, a bundle or a folder with all
/// it holds.
fn write_copy(
    edit: &mut ContentEdit,
    project: &Project,
    path: &str,
    copy: &str,
) -> Result<(), String> {
    let held = if project.files.index().folders.contains(path) {
        let inside = folder_entry(path);
        project.files.paths_under(&inside).cloned().collect()
    } else {
        project.files.files_of(path)
    };
    if let Some(reason) = held.iter().find_map(|file| moves::uncopyable(file)) {
        return Err(format!("{} can't be copied: {reason}", shown_path(path)));
    }
    let step = PathMove::new(path, copy);
    for file in held {
        if let (Some(to), Some(bytes)) = (step.moved(&file), project.files.get(&file)) {
            edit.write(to, bytes.clone());
        }
    }
    Ok(())
}

/// Copies what is at each path, a file, bundle or folder with all it holds, into `folder`,
/// numbering a name taken there, as one step labelled `label`. Gives where each copy landed.
pub fn copy_into(
    editor: &mut Editor,
    paths: &[String],
    folder: &str,
    label: String,
) -> Result<Vec<String>, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut edit = ContentEdit::new(label);
    let mut copies: Vec<String> = Vec::new();
    for path in paths {
        if folder == path || folder.starts_with(&format!("{path}/")) {
            return Err(format!(
                "{} can't be copied inside itself",
                shown_path(path)
            ));
        }
        let copy = free_path_among(&project.files, folder, moves::file_name(path), &[], &copies);
        write_copy(&mut edit, project, path, &copy)?;
        copies.push(copy);
    }
    editor.try_apply(edit)?;
    Ok(copies)
}

/// Puts the bytes of `source` in place of the media file at `path`, which keeps its name.
pub(crate) fn replace_media(
    editor: &mut Editor,
    path: &str,
    source: &std::path::Path,
) -> Result<(), String> {
    let name = import_name(source);
    let extension = |file: &str| file.rsplit_once('.').map(|(_, ext)| ext.to_lowercase());
    if extension(&name) != extension(path) {
        return Err(format!(
            "{name} isn't the same kind of file as {}",
            shown_path(path)
        ));
    }
    let bytes = std::fs::read(source).map_err(|error| format!("{name}: {error}"))?;
    let mut edit = ContentEdit::new(format!("Replace {} with {name}", shown_path(path)));
    edit.write(path.to_owned(), FileBytes::from(bytes));
    editor.try_apply(edit)
}

/// Puts the files `sources` into the part `spec` of the bundle at `bundle`: the one file of a file
/// part, in place of what it held, or each file of a keyed part under the name it comes with.
pub fn put_parts(
    editor: &mut Editor,
    bundle: &str,
    spec: PartSpec,
    sources: &[std::path::PathBuf],
) -> Result<usize, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let part = match spec {
        PartSpec::File { name, .. } if sources.len() != 1 => {
            return Err(format!("the {name} of {} is one file", shown_path(bundle)));
        }
        PartSpec::File { name, .. } => name,
        PartSpec::Keyed { folder, .. } => folder,
    };
    let exts = spec.exts();
    let title = file_title(bundle);
    let mut edit = ContentEdit::new(match (spec, sources) {
        (PartSpec::File { .. }, [one]) => {
            format!("Replace the {part} of {title} with {}", import_name(one))
        }
        (_, [one]) => format!("Import {} into the {part} of {title}", import_name(one)),
        (_, many) => format!("Import {} {part} into {title}", many.len()),
    });
    for source in sources {
        let name = import_name(source);
        let Some((stem, ext)) = name.rsplit_once('.').filter(|(_, ext)| exts.contains(ext)) else {
            return Err(format!("{name} isn't a {} file", exts.join(" or ")));
        };
        let key = name_from(stem);
        if matches!(spec, PartSpec::Keyed { .. }) && !valid_name(&key) {
            return Err(format!("{name} names no {part}: {NAME_RULE}"));
        }
        let bytes = std::fs::read(source).map_err(|error| format!("{name}: {error}"))?;
        for other in exts.iter().filter(|other| **other != ext) {
            let stale = format!("{bundle}/{}", spec.named(&key, other));
            if project.files.contains(&stale) {
                edit.remove(stale);
            }
        }
        edit.write(
            format!("{bundle}/{}", spec.named(&key, ext)),
            FileBytes::from(bytes),
        );
    }
    editor.try_apply(edit)?;
    Ok(sources.len())
}

/// Writes the default content of the fixture at `path`, which the engine looks for there.
pub fn make_fixture(editor: &mut Editor, path: &str) -> Result<(), String> {
    let table = table_of(path).ok_or("no type in its name")?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut edit = ContentEdit::new(format!("Make {}", shown_path(path)));
    make::content_file(
        &mut edit,
        project,
        table,
        path,
        &names::in_words(name_of(path)),
    )?;
    editor.try_apply(edit)?;
    let table = table.to_owned();
    editor.open_row(&table, path);
    Ok(())
}

/// The files picked in the system's dialog, when any were.
pub(crate) fn picked_files(dialog: rfd::FileDialog) -> Option<Vec<std::path::PathBuf>> {
    // The desktop portal answers a cancelled pick with no files rather than with none.
    dialog.pick_files().filter(|files| !files.is_empty())
}

fn import_name(source: &std::path::Path) -> String {
    source
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase().replace(' ', "_"))
        .unwrap_or_default()
}

/// Renames what is at `path` to `name`, and has everything that names it, or what is inside it,
/// follow, as one step. A thing is called `name`, and its file named after that; any other file or
/// folder has `name` itself for its name. What the last step made is made so named instead, in that
/// step. Gives where it lands.
pub fn rename(editor: &mut Editor, path: &str, name: &str) -> Result<String, String> {
    let old = editor.name_of(path);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let name = name.trim();
    let table = table_of(path).filter(|_| project.files.index().is_content(path));
    let to = match table {
        Some(table) => renamed_thing(project, table, path, name)?,
        None => renamed_file(project, path, name)?,
    };
    let called = table.and_then(|table| shown_name(project, table, path));
    if to == path && called.is_none_or(|called| called == name) {
        return Ok(to);
    }
    let (table, step) = (table.map(str::to_owned), PathMove::new(path, to.clone()));
    let name = name.to_owned();
    editor.act_when_settled(format!("Renaming {old}"), move |editor| {
        rename_settled(editor, step, table.as_deref(), (&old, &name))
    })?;
    Ok(to)
}

/// Where the thing at `path`, a file of `table`, lands once it is called `name`: where it is, for
/// one the engine finds there.
fn renamed_thing(project: &Project, table: &str, path: &str, name: &str) -> Result<String, String> {
    if let Some(reason) = fixed_place(path) {
        return match registry().name_field(table) {
            Some(_) => Ok(path.to_owned()),
            None => Err(format!("{} stays: {reason}", shown_path(path))),
        };
    }
    let stem = name_from(name);
    if !valid_name(&stem) {
        return Err(format!(
            "A file can't go by that name: it takes {NAME_RULE}"
        ));
    }
    if stem == name_of(path) {
        return Ok(path.to_owned());
    }
    let file = moves::renamed(file_name(path), &stem);
    let leaving = [path.to_owned()];
    Ok(free_path(&project.files, parent_of(path), &file, &leaving))
}

fn renamed_file(project: &Project, path: &str, name: &str) -> Result<String, String> {
    if let Some(reason) = fixed_place(path) {
        return Err(format!("{} stays: {reason}", shown_path(path)));
    }
    let (folder, kind) = (parent_of(path), name_kind(path));
    let as_folder = name_from(name);
    let name = if project.files.index().folders.contains(path) {
        &as_folder
    } else {
        name
    };
    match name_problem(&project.files, folder, name, kind, Some(path)) {
        Some(problem) => Err(problem),
        None => Ok(moves::renamed(path, name)),
    }
}

fn rename_settled(
    editor: &mut Editor,
    step: PathMove,
    table: Option<&str>,
    (old, name): (&str, &str),
) -> Result<(), String> {
    let project = moves::settled(editor)?;
    let made = table.and_then(|_| making_step(project, &step.from));
    let made = made.map(|made| (made.to_owned(), made.replace(old, name)));
    let label = match &made {
        Some((_, label)) => label.clone(),
        None => format!("Rename {old} to {name}"),
    };
    let moved = step.from != step.to;
    let steps: &[PathMove] = if moved {
        std::slice::from_ref(&step)
    } else {
        &[]
    };
    let mut planned = moves::plan(project, steps, label)?;
    if let Some(table) = table {
        if made.is_some() && moved {
            unidentified(&mut planned.edit, project, &step);
        }
        write_name(&mut planned.edit, project, table, &step.to, name);
    }
    let edit = match &made {
        Some((made, _)) => planned.edit.amending(made),
        None => planned.edit,
    };
    editor.try_apply(edit)?;
    moves::follow(editor, steps);
    if made.is_none() {
        editor.tell_undoable(match planned.rewritten {
            0 => format!("{old} is now called {name}"),
            1 => format!("{old} is now called {name}, also in the one place that names it"),
            places => {
                format!("{old} is now called {name}, also in the {places} places that name it")
            }
        });
    }
    Ok(())
}

/// The label of the last step, when it made the thing at `path` and nothing was done since.
fn making_step<'p>(project: &'p Project, path: &str) -> Option<&'p str> {
    let history = &project.history;
    let last = history.steps().last()?;
    let file = fields_file(path);
    let made = last.after.iter().any(|after| after.file == file)
        && !last
            .before
            .iter()
            .any(|before| before.file == file && before.bytes.is_some())
        && last.after.iter().all(|after| after.bytes().is_some());
    (made && history.applied() == history.steps().len()).then_some(last.label.as_str())
}

/// Writes the thing `step` moves as its file stood, for one no save can know by where it was yet.
fn unidentified(edit: &mut ContentEdit, project: &Project, step: &PathMove) {
    if let Some(bytes) = project.files.get(&fields_file(&step.from)) {
        edit.write(fields_file(&step.to), bytes.clone());
    }
}

/// Moves what is at each path into the group `folder`, a new one where there is none, numbering a
/// name taken there, once the folder's loads are in.
pub fn move_into(editor: &mut Editor, paths: &[String], folder: &str) -> Result<(), String> {
    let (paths, folder) = (paths.to_vec(), folder.to_owned());
    editor.act_when_settled("Moving files", move |editor| {
        move_into_settled(editor, &paths, &folder)
    })
}

fn move_into_settled(editor: &mut Editor, paths: &[String], folder: &str) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut steps: Vec<PathMove> = Vec::new();
    for path in paths {
        if parent_of(path) == folder {
            continue;
        }
        if folder == path || folder.starts_with(&format!("{path}/")) {
            return Err(format!("{} can't go inside itself", shown_path(path)));
        }
        let arriving: Vec<String> = steps.iter().map(|step| step.to.clone()).collect();
        let to = free_path_among(
            &project.files,
            folder,
            moves::file_name(path),
            paths,
            &arriving,
        );
        steps.push(PathMove::new(path, to));
    }
    if steps.is_empty() {
        return Ok(());
    }
    let into = if folder.is_empty() {
        "the game folder"
    } else {
        folder
    };
    let label = match steps.as_slice() {
        [one] => format!("Move {} into {into}", shown_path(file_name(&one.from))),
        many => format!("Move {} files into {into}", many.len()),
    };
    moves::apply(editor, &steps, label)
}

pub(crate) fn field_of(project: &Project, file: &str, pointer: &str) -> String {
    if is_beside(file) {
        let name = moves::file_name(file);
        return name
            .split_once('.')
            .map_or(name, |(stem, _)| stem)
            .to_owned();
    }
    let segments: Vec<&str> = pointer.split('/').skip(1).collect();
    if is_scene(file)
        && let Some(row) = project.files.json(file)
        && let Some(kind) = row
            .pointer(&crate::scene_graph::node_pointer(pointer))
            .and_then(TypeTag::of_json)
    {
        return kind;
    }
    if segments.first() == Some(&MODULES)
        && let Some(index) = segments.get(1)
        && let Some(row) = project.files.json(file)
        && let Some(kind) = row
            .pointer(&format!("/{MODULES}/{index}"))
            .and_then(TypeTag::of_json)
    {
        return kind;
    }
    segments
        .first()
        .map(|s| (*s).to_owned())
        .unwrap_or_default()
}

/// Whether `file` is a scene graph, whose nodes nest in folders' children.
pub(crate) fn is_scene(file: &str) -> bool {
    moves::file_name(file) == SCENE_FILE
}

/// Whether `file` is a part of a bundle that names content in a format of its own, not JSON.
pub(crate) fn is_beside(file: &str) -> bool {
    !file.ends_with(".json")
}

/// The events the scripts among `modules`, a row's modules as its file lists them, answer.
fn answered_by(project: &Project, modules: &[Value]) -> HashSet<&'static str> {
    let reader = project.reader();
    modules
        .iter()
        .filter_map(|module| reader.from_json::<ListedScriptModule>(module).ok())
        .filter_map(|ListedScriptModule::Script(module)| reader.path_of(module.script))
        .filter_map(|path| project.read::<ScriptDef>(path).ok())
        .flat_map(|script| {
            script
                .nodes
                .values()
                .filter_map(script_nodes::event_name)
                .collect::<Vec<_>>()
        })
        .collect()
}
