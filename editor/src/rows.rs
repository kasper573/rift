use std::collections::{BTreeMap, HashSet};

use engine::core::content::files::{FileShape, content_path};
use engine::core::content::locate;
use engine::core::content::serial::TypeTag;
use engine::core::content::{
    AssetKind, NOTE_EXTENSION, STARTER_DIR, fields_file, name_of, parent_of, table_of, valid_name,
};
use engine::systems::registry;
use serde_json::Value;

use crate::app::Editor;
use crate::forms::put_at;
use crate::lists;
use crate::make;
use crate::mentions;
use crate::moves::{self, PathMove, file_name, fixed_place, free_path, free_path_among};
use crate::names::{self, title_of_file};
use crate::project::files::{FolderIndex, folder_entry, holds_fields};
use crate::project::{ContentEdit, FileBytes, Project, ProjectFiles, scene_kept_in};
use crate::rules::{self, ListHome};
use crate::schema::{self, Nearby, SchemaKind};
use crate::tabs::EditorPage;
use crate::usages::is_model;

/// What follows the name in the file name of `path`: its type and extension, with the dot.
fn name_kind(path: &str) -> &str {
    let file = moves::file_name(path);
    file.find('.').map_or("", |dot| &file[dot..])
}

/// `name` as a name within a file, such as a node's or a variable's: `name` itself when none of
/// `taken` has it, ignoring case, or else `name_2`, `name_3`, the first that is free.
pub(crate) fn free_name(name: &str, taken: &HashSet<String>) -> String {
    first_free(name, |candidate| {
        taken.iter().any(|t| t.eq_ignore_ascii_case(candidate))
    })
}

/// `name`, or else `name_2`, `name_3`, the first that isn't taken.
pub(crate) fn first_free(name: &str, is_taken: impl Fn(&str) -> bool) -> String {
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

/// A file name made from what someone typed: its letters and digits in lower case, and each run of
/// anything between them as one underscore, so that it reads as what was typed.
pub(crate) fn name_from(text: &str) -> String {
    part_of_name(text).trim_matches('_').to_owned()
}

/// What `text` is within a name made of it and more.
pub(crate) fn part_of_name(text: &str) -> String {
    let mut name = String::new();
    let spoken = text.chars().filter(|c| !matches!(c, '\'' | '’'));
    for c in spoken.flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else if !name.ends_with('_') {
            name.push('_');
        }
    }
    name
}

/// The path a new content file of `table` named `name` gets in `folder`, numbered when the name is
/// taken there.
pub(crate) fn new_path(files: &ProjectFiles, folder: &str, table: &str, name: &str) -> String {
    free_path(files, folder, &content_file_path("", name, table), &[])
}

pub(crate) fn content_file_path(folder: &str, name: &str, table: &str) -> String {
    let shape = registry().shape_of(table).unwrap_or(FileShape::Json);
    content_path(folder, name, table, shape)
}

/// The folder new things of `table` lie in: the one most of them lie in, and one named after
/// the kind while there are none.
pub(crate) fn home_of(index: &FolderIndex, table: &str) -> String {
    let own = index.paths_of(table).filter(|path| !is_starters(path));
    fullest_folder(own.map(str::to_owned)).unwrap_or_else(|| table.to_owned())
}

/// The deepest folder more than half of `paths` lie in, itself or its folders, leaving out those the
/// engine finds where they are: where one more of them is looked for, however they are divided.
pub(crate) fn fullest_folder(paths: impl IntoIterator<Item = String>) -> Option<String> {
    let paths: Vec<String> = paths
        .into_iter()
        .filter(|path| fixed_place(path).is_none())
        .collect();
    let mut within: BTreeMap<&str, usize> = BTreeMap::new();
    for path in &paths {
        let mut folder = parent_of(path);
        while !folder.is_empty() {
            *within.entry(folder).or_default() += 1;
            folder = parent_of(folder);
        }
    }
    let holding = within
        .into_iter()
        .filter(|(_, held)| held * 2 > paths.len());
    let deepest = holding.max_by_key(|(folder, _)| folder.len());
    let folder = deepest.map_or("", |(folder, _)| folder);
    (!paths.is_empty()).then(|| folder.to_owned())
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

/// The path a new content file of `table` called `name` gets.
pub(crate) fn place_for(project: &Project, table: &str, name: &str) -> String {
    let folder = home_of(&project.files.index(), table);
    new_path(&project.files, &folder, table, &stem_for(name, table))
}

/// The name of the file of a thing called `name`: what a file name can hold of it, and `otherwise`
/// where that is nothing.
pub(crate) fn stem_for(name: &str, otherwise: &str) -> String {
    Some(name_from(name))
        .filter(|stem| valid_name(stem))
        .unwrap_or_else(|| otherwise.to_owned())
}

/// Refuses a `name` that only a file's name can say, for a thing of `table` whose kind holds none or
/// for anything else, where it has letters no file is named with.
fn said_by_its_file(table: Option<&str>, name: &str) -> Result<(), String> {
    if table.is_some_and(|table| registry().name_field(table).is_some()) {
        return Ok(());
    }
    match name.chars().find(|c| c.is_alphabetic() && !c.is_ascii()) {
        Some(letter) => Err(format!(
            "Only the letters a to z can name it, and {letter} is none"
        )),
        None => Ok(()),
    }
}

/// Makes a content file of `table` called `name` where its kind lies. It holds its name and nothing
/// more. Gives its path.
pub fn new_file(editor: &mut Editor, table: &str, name: &str) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let name = name.trim();
    let called = mentions::read(project, name);
    said_by_its_file(Some(table), &called)?;
    let path = place_for(project, table, &called);
    let mut edit = ContentEdit::new(format!("New {called}"));
    make::content_file(&mut edit, project, table, &path, name)?;
    editor.try_apply(edit)?;
    editor.form.begins(&path);
    Ok(path)
}

/// What a thing of `table` is called while its maker hasn't said.
pub(crate) fn unnamed(table: &str) -> String {
    names::in_words(&lists::one_of_kind(table))
}

/// Makes a thing of `table` called `name`, a content file or a row of the rules or of the list
/// `home`, and has each of `places`, a thing by its path and a pointer into it, name it, as one
/// step. Its page opens in the next tab, the one in front staying there.
pub(crate) fn new_thing_into(
    editor: &mut Editor,
    table: &str,
    name: &str,
    home: Option<&ListHome>,
    places: &[(String, String)],
) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut edit = ContentEdit::new(format!("New {}", mentions::read(project, name)));
    let made = make_thing_in(&mut edit, project, (table, name), home)?;
    link(&mut edit, project, places, &made)?;
    editor.try_apply(edit)?;
    show_made(editor, table, &made);
    Ok(made)
}

/// Writes into `edit` a new thing of `table` called `name`, a content file or a row of the
/// rules. Gives what references name it by.
pub(crate) fn make_thing(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    name: &str,
) -> Result<String, String> {
    make_thing_in(edit, project, (table, name), None)
}

/// The same in the list `home`, for a row of one of the lists a designer makes.
pub(crate) fn make_thing_in(
    edit: &mut ContentEdit,
    project: &Project,
    (table, name): (&str, &str),
    home: Option<&ListHome>,
) -> Result<String, String> {
    if rules::lists(table) {
        return rules::new_row(edit, project, table, name, home);
    }
    let path = place_for(project, table, &mentions::read(project, name));
    make::content_file(edit, project, table, &path, name)?;
    Ok(path)
}

/// Opens the page of the thing `made` of `table` in the next tab, now the one used last. A row of a
/// list a designer makes has no page of its own, and what makes it a whole one is asked where it
/// was made.
pub(crate) fn show_made(editor: &mut Editor, table: &str, made: &str) {
    editor.form.last_used.used(table, made);
    if rules::kept_by(table).is_some() {
        return;
    }
    editor.form.begins(made);
    editor.open_page_behind(EditorPage::for_row(table, made));
}

/// Makes a content file of `table` called `name` and bases the thing at `key` on it, as one step. Its
/// page opens in the next tab.
pub(crate) fn new_base(
    editor: &mut Editor,
    table: &str,
    key: &str,
    name: &str,
) -> Result<(), String> {
    let called = editor.name_of(key);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let read = mentions::read(project, name);
    let path = place_for(project, table, &read);
    let mut edit = ContentEdit::new(format!("Base {called} on the new {read}"));
    make::content_file(&mut edit, project, table, &path, name)?;
    let based = project.reader_after(&edit).based_on(key, &path);
    let based = based.ok_or_else(|| format!("{called} can't be based on a new one"))?;
    edit.write(fields_file(key), FileBytes::from(based));
    editor.try_apply(edit)?;
    editor.form.last_used.used(table, &path);
    editor.form.begins(&path);
    editor.open_page_behind(EditorPage::for_row(table, &path));
    Ok(())
}

/// Brings the file `source`, of `kind`, into the game beside most of its kind and has each of
/// `places`, a thing by its path and a pointer into it, name it, as one step.
pub fn take_file_into(
    editor: &mut Editor,
    kind: AssetKind,
    source: &std::path::Path,
    places: &[(String, String)],
) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let (mut edit, path) = take_file(project, kind, source)?;
    link(&mut edit, project, places, &path)?;
    editor.try_apply(edit)?;
    editor.form.last_used.used(kind.into(), &path);
    Ok(path)
}

/// The edit that brings the file `source`, of `kind`, into the game beside most of its kind, and the
/// path it lands at.
pub(crate) fn take_file(
    project: &Project,
    kind: AssetKind,
    source: &std::path::Path,
) -> Result<(ContentEdit, String), String> {
    let name = import_name(source);
    if AssetKind::of(&name) != Some(kind) {
        let takes = kind.extensions().join(" or ");
        return Err(format!("{name} isn't a {takes} file"));
    }
    let bytes = std::fs::read(source).map_err(|error| format!("{name}: {error}"))?;
    let index = project.files.index();
    let alike = index
        .media
        .iter()
        .filter(|path| AssetKind::of(path) == Some(kind));
    let folder = fullest_folder(alike.cloned()).unwrap_or_default();
    let path = free_path(&project.files, &folder, &name, &[]);
    let mut edit = ContentEdit::new(format!("Take {}", title_of_file(&path)));
    edit.write(path.clone(), FileBytes::from(bytes));
    Ok((edit, path))
}

/// Has each of `places` name the file at `path` in `edit`: the value there, or one more of a list.
fn link(
    edit: &mut ContentEdit,
    project: &Project,
    places: &[(String, String)],
    path: &str,
) -> Result<(), String> {
    for (thing, pointer) in places {
        let laid = project
            .laid_json(thing)
            .ok_or_else(|| format!("{} doesn't read", title_of_file(thing)))?;
        let mut fields = (*laid).clone();
        match entry_at(project, thing, &fields, pointer) {
            Some(entry) => put_at(
                &mut fields,
                &format!("{pointer}/{}", locate::escape(path)),
                Some(entry),
            ),
            None => name_at(&mut fields, pointer, path),
        }
        if registry().default_of(thing).is_some() {
            edit.write_json(thing.clone(), &fields);
        } else {
            edit.write_laid(project, thing, &fields);
        }
    }
    Ok(())
}

/// What a thing newly named by the map at `pointer` of the `fields` of `thing` has there: none where
/// no map is.
fn entry_at(project: &Project, thing: &str, fields: &Value, pointer: &str) -> Option<Value> {
    let table = table_of(thing).or_else(|| registry().default_of(thing))?;
    let root = project.shapes.shape_of(table);
    let map = schema::field_at(root, fields, pointer)?;
    match schema::kind(root, schema::non_null(root, map)) {
        SchemaKind::Map(entries) => {
            let nearby = Nearby::of(project, Some(thing)).leaving_choices();
            Some(schema::template(root, entries, nearby))
        }
        _ => None,
    }
}

/// Names what is at `path` at `pointer` of `fields`: the value there, or one more of a list.
pub(crate) fn name_at(fields: &mut Value, pointer: &str, path: &str) {
    let named = Value::String(path.to_owned());
    match fields.pointer_mut(pointer) {
        Some(Value::Array(list)) => list.push(named),
        _ => put_at(fields, pointer, Some(named)),
    }
}

/// Makes a folder named "folder", numbered when that is taken, in `parent`. Gives its path.
pub fn new_folder(editor: &mut Editor, parent: &str) -> Result<String, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let path = free_path(&project.files, parent, "folder", &[]);
    let mut edit = ContentEdit::new(match parent {
        "" => "New group".to_owned(),
        parent => format!("New group in {}", title_of_file(parent)),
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
    let mut edit = ContentEdit::new("New note");
    edit.write(path.clone(), FileBytes::from([]));
    editor.try_apply(edit)?;
    Ok(path)
}

/// Copies the file or bundle at `path` as `duplicate_all` does, and opens the page of a thing's
/// copy. Gives where the copy landed.
pub fn duplicate(editor: &mut Editor, path: &str) -> Result<String, String> {
    let copies = duplicate_all(editor, &[path.to_owned()])?;
    let copy = copies.into_iter().next().ok_or("nothing was copied")?;
    if let Some(table) = table_of(&copy) {
        let table = table.to_owned();
        editor.open_row(&table, &copy);
    }
    Ok(copy)
}

/// Copies the file or bundle at each of `paths` beside it, as one step. A thing's copy goes by its
/// name with the next free number. Gives where each copy landed.
pub(crate) fn duplicate_all(editor: &mut Editor, paths: &[String]) -> Result<Vec<String>, String> {
    let label = match paths {
        [one] => format!("Duplicate {}", editor.name_of(one)),
        many => format!("Duplicate {} things", many.len()),
    };
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let index = project.files.index();
    let mut edit = ContentEdit::new(label);
    let mut copies: Vec<String> = Vec::new();
    let mut named = HashSet::new();
    for path in paths {
        let copy = match table_of(path).filter(|_| index.is_content(path)) {
            Some(table) => copy_thing(&mut edit, project, table, path, &mut named)?,
            None => {
                let folder = parent_of(path);
                let copy = free_path_among(&project.files, folder, file_name(path), &[], &copies);
                write_copy(&mut edit, project, path, &copy)?;
                copy
            }
        };
        copies.push(copy);
    }
    editor.try_apply(edit)?;
    Ok(copies)
}

/// Writes into `edit` a copy of the thing at `path`, a file of `table`, beside it, called by none of
/// the names there are, nor of those `named` for the copies before it. Gives where it lands.
fn copy_thing(
    edit: &mut ContentEdit,
    project: &Project,
    table: &str,
    path: &str,
    named: &mut HashSet<String>,
) -> Result<String, String> {
    let index = project.files.index();
    let name = shown_name(project, table, path).map(|name| {
        let taken: HashSet<String> = index
            .paths_of(table)
            .filter_map(|known| shown_name(project, table, known))
            .map(|name| name.to_lowercase())
            .chain(named.iter().cloned())
            .collect();
        next_free(&name, &taken)
    });
    named.extend(name.as_deref().map(str::to_lowercase));
    let stem = stem_for(name.as_deref().unwrap_or_default(), name_of(path));
    let files = project.files.with(&edit.changes);
    let copy = new_path(&files, parent_of(path), table, &stem);
    write_copy(edit, project, path, &copy)?;
    if let Some(name) = &name {
        let own = mentions::written_name(project, path).unwrap_or_default();
        let read = shown_name(project, table, path).unwrap_or_default();
        let name = numbered_as(&own, moves::unnumbered(&read, ' '), name, ' ');
        write_name(edit, project, table, &copy, &name);
    }
    Ok(copy)
}

/// `written`, a name as its file has it whose words before its number read `base`, with the number
/// `copy` has after them: what it names it goes on naming.
pub(crate) fn numbered_as(written: &str, base: &str, copy: &str, before: char) -> String {
    match copy.strip_prefix(base) {
        Some(number) => format!("{}{number}", moves::unnumbered(written, before)),
        None => copy.to_owned(),
    }
}

/// The name players read of the thing at `path`, a file of `table`, as the files stand now.
pub(crate) fn shown_name(project: &Project, table: &str, path: &str) -> Option<String> {
    let name =
        registry().shown_name(project.reader().scope(), table, &*project.laid_json(path)?)?;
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
    let step = PathMove::new(path, copy);
    for file in held {
        if let (Some(to), Some(bytes)) = (step.moved(&file), project.files.get(&file)) {
            let along = |picture: &str| step.moved(picture).unwrap_or_else(|| picture.to_owned());
            let model = is_model(&file)
                .then(|| moves::model_moved(&bytes, (&file, &to), along))
                .flatten();
            let copied = to.clone();
            let is_part = moves::is_bundle_part(&file);
            match model {
                Some(model) => edit.write(to, FileBytes::from(model)),
                None if is_part => edit.write_as_is(to, bytes),
                None => edit.write(to, bytes),
            };
            rules::name_anew(edit, project, &copied);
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
                title_of_file(path)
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
            title_of_file(path)
        ));
    }
    let bytes = std::fs::read(source).map_err(|error| format!("{name}: {error}"))?;
    let mut edit = ContentEdit::new(format!("Replace {} with {name}", editor.name_of(path)));
    edit.write(path.to_owned(), FileBytes::from(bytes));
    editor.try_apply(edit)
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
/// step. A thing's `name` is as a box shows it. Gives where it lands.
pub fn rename(editor: &mut Editor, path: &str, name: &str) -> Result<String, String> {
    let old = editor.name_of(path);
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let name = name.trim();
    let held = mentions::written_name(project, path).unwrap_or_else(|| old.clone());
    let written = mentions::written(project, name, &held);
    if written == held {
        return Ok(path.to_owned());
    }
    let name = &*project.reader().scope().read_text(&written);
    let index = project.files.index();
    let table = table_of(path).filter(|_| index.is_content(path));
    let to = match table {
        Some(table) => renamed_thing(project, table, path, name)?,
        None => renamed_file(project, path, name)?,
    };
    if to == path && table.is_none_or(|table| registry().name_field(table).is_none()) {
        return Ok(to);
    }
    // A group goes by its folder's name as its list words it, before and after.
    let (old, name) = if index.folders.contains(path) {
        let called = |folder: &str| lists::group_in_open_list(editor, folder);
        (called(path), called(&to))
    } else {
        (old, name.to_owned())
    };
    let (table, step) = (table.map(str::to_owned), PathMove::new(path, to.clone()));
    editor.act_when_idle(format!("Renaming {old}"), move |editor| {
        rename_to(editor, step, table.as_deref(), (&old, &name), &written)
    })?;
    Ok(to)
}

/// Where the thing at `path`, a file of `table`, lands once it is called `name`: where it is, for
/// one the engine finds there.
fn renamed_thing(project: &Project, table: &str, path: &str, name: &str) -> Result<String, String> {
    if let Some(reason) = fixed_place(path) {
        return match registry().name_field(table) {
            Some(_) => Ok(path.to_owned()),
            None => Err(format!("{} stays: {reason}", title_of_file(path))),
        };
    }
    said_by_its_file(Some(table), name)?;
    let stem = stem_for(name, name_of(path));
    if stem == name_of(path) {
        return Ok(path.to_owned());
    }
    let file = moves::renamed(file_name(path), &stem);
    let leaving = [path.to_owned()];
    Ok(free_path(&project.files, parent_of(path), &file, &leaving))
}

fn renamed_file(project: &Project, path: &str, name: &str) -> Result<String, String> {
    if let Some(reason) = fixed_place(path) {
        return Err(format!("{} stays: {reason}", title_of_file(path)));
    }
    let folder = parent_of(path);
    let is_group = project.files.index().folders.contains(path);
    let is_note = path.ends_with(&format!(".{NOTE_EXTENSION}"));
    let file = if is_note {
        let named = name.replace(['/', '\\'], " ");
        format!("{}.{NOTE_EXTENSION}", named.trim_start_matches('.'))
    } else {
        said_by_its_file(None, name)?;
        format!("{}{}", stem_for(name, name_of(path)), name_kind(path))
    };
    let free = free_path(&project.files, folder, &file, &[path.to_owned()]);
    if is_group && !file_name(&free).eq_ignore_ascii_case(&file) {
        return Err(format!("There is a group called {name} here already"));
    }
    Ok(free)
}

fn rename_to(
    editor: &mut Editor,
    step: PathMove,
    table: Option<&str>,
    (old, name): (&str, &str),
    written: &str,
) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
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
    let mut edit = moves::plan(project, steps, label)?;
    if let Some(table) = table {
        if made.is_some() && moved {
            unidentified(&mut edit, project, &step);
        }
        write_name(&mut edit, project, table, &step.to, written);
    }
    let edit = match &made {
        Some((made, _)) => edit.amending(made),
        None => edit,
    };
    editor.try_apply(edit)?;
    moves::follow(editor, steps);
    if moved {
        lists::show_moved(editor, std::slice::from_ref(&step.to));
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
/// name taken there.
pub fn move_into(editor: &mut Editor, paths: &[String], folder: &str) -> Result<(), String> {
    let (paths, folder) = (paths.to_vec(), folder.to_owned());
    editor.act_when_idle("Moving files", move |editor| {
        move_each_into(editor, &paths, &folder)
    })
}

fn move_each_into(editor: &mut Editor, paths: &[String], folder: &str) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut steps: Vec<PathMove> = Vec::new();
    for path in paths {
        if parent_of(path) == folder {
            continue;
        }
        if folder == path || folder.starts_with(&format!("{path}/")) {
            return Err(format!("{} can't go inside itself", title_of_file(path)));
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
    let index = project.files.index();
    let named = |path: &str| {
        let list = lists::list_of(&index, path);
        list.unwrap_or_else(|| lists::open_list(editor))
    };
    let into = lists::group_name(&index, named(&steps[0].from), folder);
    let label = match steps.as_slice() {
        [one] if index.folders.contains(&one.from) => {
            let group = lists::group_name(&index, named(&one.from), &one.from);
            format!("{group} moved into {into}")
        }
        [one] => {
            let called = one.from.clone();
            format!("{} moved to {into}", editor.name_of(&called))
        }
        many => format!("{} things moved to {into}", many.len()),
    };
    moves::apply(editor, &steps, label)?;
    let landed: Vec<String> = steps.into_iter().map(|step| step.to).collect();
    lists::show_moved(editor, &landed);
    Ok(())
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
            .pointer(&crate::scene_graph::written_node(pointer))
            .and_then(TypeTag::of_json)
    {
        return kind;
    }
    segments
        .first()
        .map(|s| (*s).to_owned())
        .unwrap_or_default()
}

/// Whether `file` keeps a scene, whose nodes nest in groups' children.
pub(crate) fn is_scene(file: &str) -> bool {
    scene_kept_in(file).is_some()
}

/// Whether `file` is a part of a thing that names content in a format of its own, not JSON.
pub(crate) fn is_beside(file: &str) -> bool {
    !file.ends_with(".json") && !holds_fields(file)
}
