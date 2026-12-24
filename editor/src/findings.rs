//! What is wrong with the game, thing by thing, in a designer's words: one sentence a thing, told
//! from what the loader finds, and what would mend it where one thing would.

use std::collections::BTreeMap;

use engine::core::content::files::default_file;
use engine::core::content::needed::DEFAULT;
use engine::core::content::report::{BASED, INVALID_JSON, SAME_IDENTITY};
use engine::core::content::{
    AssetKind, ContentProblem, ErrorPlace, LoadError, MISSING_FILE, NEEDED, PartSpec, RULES_FILE,
    SETTINGS, SETTINGS_FILE, SchemaMark, Weight, fields_file, name_of, table_of,
};
use engine::systems::registry;
use serde_json::Value;
use ui::words;

use crate::app::Editor;
use crate::forms::put_at;
use crate::landing::PagePlace;
use crate::lists::one_of_kind;
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::moves;
use crate::names::title_of_file;
use crate::project::files::content_holding;
use crate::project::{ContentEdit, Project, RowSelection, UNFINISHED};
use crate::rows::shown_name;
use crate::rules;
use crate::schema::{self, SchemaKind};
use crate::tabs::EditorPage;
use crate::templates;
use crate::views::area::problems::{self, Problem};

/// What is wrong with one thing.
#[derive(Clone, Debug)]
pub struct Finding {
    /// The content file or the row of the rules it is about, or another file of the game.
    pub thing: String,
    pub name: String,
    /// The fields it is about, in words.
    pub fields: Vec<String>,
    /// What is wrong, to follow the name: *needs a category and a look*.
    pub said: String,
    pub mend: Option<Mend>,
    first: Problem,
}

/// The one thing that would put a finding right.
#[derive(Clone, Debug, PartialEq)]
pub enum Mend {
    /// Writes the file as it last read.
    PutBack { file: String },
    /// Has the thing name another file instead of the one that isn't there.
    PointTo { thing: String, missing: String },
    /// Has everything that names a file moved outside the editor name it where it is.
    PointThere,
    /// Writes what a kind's default file lacks at `pointers` as the starter's states it.
    TakeStarters {
        table: String,
        pointers: Vec<String>,
    },
    /// Moves the thing of an area where it would be fine.
    MoveThere(Problem),
}

impl Mend {
    pub fn label(&self) -> &'static str {
        match self {
            Mend::PutBack { .. } => "Put back the last good one",
            Mend::PointTo { .. } => "Point to…",
            Mend::PointThere => "Point them there",
            Mend::TakeStarters { .. } => "Take the starter's value",
            Mend::MoveThere(_) => "Move it there",
        }
    }
}

impl Finding {
    /// What is wrong, as a sentence of its own.
    pub fn sentence(&self) -> String {
        format!("{} {}", self.name, self.said)
    }

    /// What is wrong, under the name of the thing.
    pub fn under_its_name(&self) -> String {
        let mut letters = self.said.chars();
        let said = letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        });
        format!("{said}.")
    }
}

/// Every thing that stops the game, by name.
pub fn stopping(editor: &mut Editor) -> Vec<Finding> {
    let found = editor.project.as_ref().map(errors_that_stop);
    findings(editor, found.unwrap_or_default())
}

/// Every thing worth a look that stops nothing, by name.
pub fn to_look_at(editor: &mut Editor) -> Vec<Finding> {
    let found = editor
        .project
        .as_ref()
        .map(|project| worth_a_look(project).cloned().collect());
    findings(editor, found.unwrap_or_default())
}

/// How many things stop the game, and how many are worth a look.
pub fn counts(project: &Project) -> (usize, usize) {
    fn things<'e>(project: &Project, errors: impl Iterator<Item = &'e LoadError>) -> usize {
        let things = errors.map(|error| thing_of(project, error));
        things.collect::<std::collections::BTreeSet<_>>().len()
    }
    let stops = errors_that_stop(project);
    (
        things(project, stops.iter()),
        things(project, worth_a_look(project)),
    )
}

fn worth_a_look(project: &Project) -> impl Iterator<Item = &LoadError> {
    let found = project.flaws.iter().chain(project.hints.iter());
    found.chain(project.unfinished.iter())
}

/// Opens where the first of what `finding` tells is.
pub fn go_to(editor: &mut Editor, finding: &Finding) {
    if finding.thing == SETTINGS_FILE {
        editor.open_page(EditorPage::Game);
        return;
    }
    let place = PagePlace {
        file: finding.first.file.clone(),
        pointer: finding.first.pointer.clone(),
    };
    match finding.first.bundle() {
        Some(_) => problems::go_to(editor, &finding.first),
        None => editor.open_at(&place, false),
    }
    let module = crate::scene_graph::module_pointer(&finding.first.pointer);
    if let (Some(table), Some(module), None) =
        (table_of(&finding.thing), module, finding.first.bundle())
    {
        editor.selection = RowSelection::parts(table, &finding.thing, vec![module]);
    }
}

pub fn mend(editor: &mut Editor, mend: &Mend) {
    let done = match mend {
        Mend::PutBack { file } => put_back(editor, file),
        Mend::PointTo { thing, missing } => {
            pick_another(editor, thing, missing);
            Ok(())
        }
        Mend::PointThere => {
            moves::point_there(editor);
            Ok(())
        }
        Mend::TakeStarters { table, pointers } => take_starters(editor, table, pointers),
        Mend::MoveThere(problem) => {
            problems::move_there(editor, problem);
            Ok(())
        }
    };
    if let Err(error) = done {
        editor.warn(error);
    }
}

fn put_back(editor: &mut Editor, file: &str) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let good = project
        .last_loaded(file)
        .ok_or("The editor never read a good one")?;
    let name = editor.name_of(content_holding(file).unwrap_or(file));
    let mut edit = ContentEdit::new(format!("Put back {name}"));
    edit.write_as_is(file.to_owned(), good);
    editor.try_apply(edit)?;
    editor.tell_undoable(format!("{name} is back as it last read"));
    Ok(())
}

/// Has the default file of `table` state at each of `pointers` what the starter's states there,
/// and nothing else: the one way a value is taken from the starter, wherever it is asked for.
pub(crate) fn take_starters(
    editor: &mut Editor,
    table: &str,
    pointers: &[String],
) -> Result<(), String> {
    let starters = templates::starters_default(table).ok_or("The starter has no such default")?;
    let starters: Value =
        serde_json::from_slice(starters).map_err(|_| "The starter's default doesn't read")?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let file = default_file(table);
    let mut states = project
        .files
        .json_owned(&file)
        .ok_or("Its default file doesn't read")?;
    for pointer in pointers {
        let value = starters
            .pointer(pointer)
            .ok_or("The starter states no such value")?;
        put_at(&mut states, pointer, Some(value.clone()));
    }
    let one = one_of_kind(table);
    let fields: Vec<String> = pointers.iter().map(|at| in_words(at)).collect();
    let fields = words::join_and(&fields);
    let mut edit = ContentEdit::new(format!("Take the starter's {fields} for every {one}"));
    edit.write_json(file, &states);
    editor.try_apply(edit)?;
    editor.tell_undoable(format!("Every {one} takes the starter's {fields} now"));
    Ok(())
}

fn pick_another(editor: &mut Editor, thing: &str, missing: &str) {
    let name = editor.name_of(thing);
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let index = project.files.index();
    let listed = errors_that_stop(project)
        .iter()
        .filter(|error| thing_of(project, error) == thing)
        .find_map(|error| table_wanted(error, missing));
    let options: Vec<String> = match (listed, table_of(missing)) {
        (Some(table), _) => {
            let reader = project.reader();
            let words = reader.scope().files_named(table);
            words.map_or_else(Vec::new, |words| words.paths().to_vec())
        }
        (None, Some(table)) => index.paths_of(table).map(str::to_owned).collect(),
        (None, None) => {
            let kind = AssetKind::of(missing);
            let media = index.media.iter();
            media
                .filter(|path| AssetKind::of(path) == kind)
                .cloned()
                .collect()
        }
    };
    if options.is_empty() {
        editor.warn("The game holds nothing to point it to");
        return;
    }
    editor.dialogs.push(ModalDialog::PickRow(PickRowDialog {
        title: format!("What {name} names instead of {}", name_of(missing)),
        table: String::new(),
        search: String::new(),
        picked: None,
        options,
        then: PickRowThen::PointTo {
            thing: thing.to_owned(),
            missing: missing.to_owned(),
        },
    }));
}

/// Has `thing` name `to` wherever it names `missing`, which isn't there, as one step.
pub fn point_to(editor: &mut Editor, thing: &str, missing: &str, to: &str) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let mut places: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for error in errors_that_stop(project) {
        if thing_of(project, &error) == thing && names_missing(&error).as_deref() == Some(missing) {
            let pointers = places.entry(error.file.clone()).or_default();
            pointers.push(error.at.pointer().to_owned());
        }
    }
    let mut edit = ContentEdit::new(format!("Point {} to {}", name_of(thing), name_of(to)));
    for (file, pointers) in places {
        edit.update_json(&project.files, &file, |json| {
            for pointer in &pointers {
                if let Some(named) = json.pointer_mut(pointer).filter(|value| value.is_string()) {
                    *named = Value::String(to.to_owned());
                }
            }
            Some(())
        });
    }
    editor.try_apply(edit)
}

fn errors_that_stop(project: &Project) -> Vec<LoadError> {
    let mut found: Vec<LoadError> = Vec::new();
    let refused = project.report.iter().flat_map(|report| &report.errors);
    for error in refused.chain(project.gaps.iter()) {
        if !found.contains(error) {
            found.push(error.clone());
        }
    }
    found
}

/// What `error` is about: the content or the row of the rules it is in, or its file itself.
fn thing_of(project: &Project, error: &LoadError) -> String {
    if error.file == RULES_FILE
        && let Some((row, _)) = rules::split(project, error.at.pointer())
    {
        return row;
    }
    let file = error.file.as_str();
    let named_by = || {
        let naming = project.usages.of_media(file).first();
        naming.filter(|_| error.problem.rule == UNFINISHED)
    };
    match content_holding(file) {
        Some(thing) => thing.to_owned(),
        None => match named_by() {
            Some(usage) => content_holding(&usage.file)
                .unwrap_or(&usage.file)
                .to_owned(),
            None => file.to_owned(),
        },
    }
}

/// Where in the thing it is about `error` is.
fn place_in_thing<'e>(project: &Project, error: &'e LoadError) -> &'e str {
    let pointer = error.at.pointer();
    let row = (error.file == RULES_FILE).then(|| rules::split(project, pointer));
    row.flatten().map_or(pointer, |(_, within)| within)
}

fn findings(editor: &mut Editor, errors: Vec<LoadError>) -> Vec<Finding> {
    let Some(project) = &editor.project else {
        return Vec::new();
    };
    let mut things: BTreeMap<String, Vec<LoadError>> = BTreeMap::new();
    for error in errors {
        let thing = thing_of(project, &error);
        things.entry(thing).or_default().push(error);
    }
    let mut found: Vec<Finding> = things
        .into_iter()
        .filter_map(|(thing, errors)| finding(editor, thing, &errors))
        .collect();
    found.sort_by_cached_key(|finding| finding.name.to_lowercase());
    found
}

fn finding(editor: &mut Editor, thing: String, errors: &[LoadError]) -> Option<Finding> {
    let default_of = registry().default_of(&thing);
    let name = match default_of {
        Some(SETTINGS) => "What every game's settings start from".to_owned(),
        Some(table) => format!("Every {}", one_of_kind(table)),
        None if thing == SETTINGS_FILE => "The game".to_owned(),
        None if thing == RULES_FILE => "The game's rules".to_owned(),
        None => match rules::row_of(&thing) {
            Some((table, word)) => row_name(editor.project.as_ref()?, table, word),
            None => editor.name_of(&thing),
        },
    };
    let first = errors.first()?;
    let of_rule = |rule: &str| errors.iter().find(|error| error.problem.rule == rule);
    let told = |fields: Vec<String>, said: String, mend: Option<Mend>, error: &LoadError| Finding {
        thing: thing.clone(),
        name: name.clone(),
        fields,
        said,
        mend,
        first: Problem::of(error),
    };
    if let Some(broken) = of_rule(INVALID_JSON) {
        let good = editor.project.as_ref()?.last_loaded(&broken.file).is_some();
        let why = unreadable(editor.project.as_ref()?, broken);
        let file = match thing.as_str() {
            RULES_FILE => "The file of the game's rules".to_owned(),
            _ => format!("{name}'s file"),
        };
        return Some(Finding {
            name: file,
            ..told(
                vec!["the whole file".to_owned()],
                format!("can't be read: {why}"),
                good.then(|| Mend::PutBack {
                    file: broken.file.clone(),
                }),
                broken,
            )
        });
    }
    if let Some(shared) = of_rule(SAME_IDENTITY) {
        let project = editor.project.as_ref()?;
        let reader = project.reader();
        let names = reader.scope().files_named(table_of(&thing)?)?;
        let sharing: Vec<String> = names
            .sharing(&thing)
            .iter()
            .map(ToString::to_string)
            .collect();
        let sharing: Vec<String> = sharing.iter().map(|path| editor.name_of(path)).collect();
        let said = format!(
            "and {} say they are the same thing",
            words::join_and(&sharing)
        );
        return Some(told(Vec::new(), said, None, shared));
    }
    if let Some(based) = of_rule(BASED) {
        let base = base_of(editor.project.as_ref()?, &thing);
        let further = base
            .as_deref()
            .and_then(|base| base_of(editor.project.as_ref()?, base));
        let said = match (base, further) {
            (Some(base), Some(further)) => {
                let (base, further) = (editor.name_of(&base), editor.name_of(&further));
                format!(
                    "can't be based on {base}: {base} is based on {further}, so nothing can be based on it"
                )
            }
            _ => format!("is based on what it can't be: {}", based.problem.found),
        };
        return Some(told(vec!["based on".to_owned()], said, None, based));
    }
    let project = editor.project.as_ref()?;
    if let Some(table) = default_of
        && let Some(lacking) = of_rule(DEFAULT).filter(|error| error.problem.weight.is_lacking())
    {
        let lacks = errors
            .iter()
            .filter(|error| error.problem.rule == DEFAULT && error.problem.weight.is_lacking());
        let pointers: Vec<&str> = lacks.map(|error| error.at.pointer()).collect();
        let fields: Vec<String> = pointers.iter().map(|at| in_words(at)).collect();
        let wants: Vec<String> = fields.iter().map(|field| with_article(field)).collect();
        let says = starters_say(project, table, &pointers);
        let said = format!("needs {}{says}", words::join_and(&wants));
        let mend = Mend::TakeStarters {
            table: table.to_owned(),
            pointers: pointers.iter().map(|at| (*at).to_owned()).collect(),
        };
        return Some(told(fields, said, Some(mend), lacking));
    }
    let gaps: Vec<&LoadError> = errors
        .iter()
        .filter(|error| error.problem.weight.is_lacking())
        .collect();
    if let Some(lacking) = gaps.first() {
        let lacks: Vec<(String, String)> = gaps
            .iter()
            .flat_map(|error| lacks_of(project, &thing, error))
            .collect();
        let (fields, wants): (Vec<String>, Vec<String>) = lacks.into_iter().unzip();
        return Some(told(
            fields,
            format!("needs {}", words::join_and(&wants)),
            None,
            lacking,
        ));
    }
    if errors.iter().all(|error| error.problem.rule == UNFINISHED) {
        let said = match errors.len() {
            1 => "has a model another program saved: its page asks what to make of it".to_owned(),
            more => format!(
                "has {more} models another program saved: its page asks what to make of them"
            ),
        };
        return Some(told(vec!["the model".to_owned()], said, None, first));
    }
    if let Some((error, missing)) = errors
        .iter()
        .find_map(|error| Some((error, names_missing(error)?)))
    {
        let moved = &project.moved_outside;
        let mend = if moved.iter().any(|step| step.from == missing) {
            Mend::PointThere
        } else {
            Mend::PointTo {
                thing: thing.clone(),
                missing: missing.clone(),
            }
        };
        let said = format!("names {}, which isn't there", file_words(&missing));
        let fields = vec![in_words(place_in_thing(project, error))];
        return Some(told(fields, said, Some(mend), error));
    }
    let others = match errors.len() - 1 {
        0 => String::new(),
        1 => ". One more thing is wrong with it".to_owned(),
        more => format!(". {more} more things are wrong with it"),
    };
    if let Some(hint) = of_rule(problems::DOOR_HINT) {
        let said = format!("{}{others}", hint.problem.found);
        return Some(told(Vec::new(), said, None, hint));
    }
    let problem = Problem::of(first);
    let mut fields: Vec<String> = errors
        .iter()
        .map(|error| Problem::of(error).field())
        .filter(|field| !field.is_empty())
        .collect();
    fields.dedup();
    let expected = &first.problem.expected;
    let found = in_names(project, &first.problem.found);
    let said = format!("has {found}, where there must be {expected}{others}");
    let mend = problem.movable().then_some(Mend::MoveThere(problem));
    Some(told(fields, said, mend, first))
}

/// `said`, of the loader, with each thing it tells by its path called by its name.
pub(crate) fn in_names(project: &Project, said: &str) -> String {
    let index = project.files.index();
    let words = said.split(' ').map(|word| {
        let path = word.trim_end_matches([';', ',', '.', ':']);
        let table = table_of(path).filter(|_| index.is_content(path));
        table.map_or_else(
            || word.to_owned(),
            |table| {
                let name = shown_name(project, table, path).unwrap_or_else(|| title_of_file(path));
                format!("{name}{}", &word[path.len()..])
            },
        )
    });
    words.collect::<Vec<_>>().join(" ")
}

/// What `error` tells `thing` lacks: each field in words, beside what fills it.
fn lacks_of(project: &Project, thing: &str, error: &LoadError) -> Vec<(String, String)> {
    let pointer = place_in_thing(project, error);
    if pointer.is_empty() || ![NEEDED, MISSING_FILE].contains(&error.problem.rule) {
        return parts_lacking(project, thing);
    }
    if error.problem.weight == Weight::Short {
        return vec![(in_words(pointer), error.problem.wanted().to_owned())];
    }
    let (holder, key) = pointer.rsplit_once('/').unwrap_or(("", pointer));
    let laid = project.laid_json(thing);
    let names = laid
        .as_ref()
        .and_then(|laid| kind_named(project, thing, laid, holder, key))
        .or_else(|| kind_called(key));
    let wanted = match &names {
        Some(one) => with_article(one),
        None => error.problem.wanted().to_owned(),
    };
    if holder.is_empty() {
        return vec![(in_words(pointer), wanted)];
    }
    let field = names.unwrap_or_else(|| key.replace('_', " "));
    match laid.and_then(|laid| line_title(&laid, holder)) {
        Some(line) if line.to_lowercase() == field => {
            vec![(field, format!("{wanted} where it names none"))]
        }
        Some(line) => vec![(format!("{line} · {field}"), format!("{wanted} for {line}"))],
        None => vec![(in_words(pointer), wanted)],
    }
}

/// What the field `key` of what stands at `holder` of `thing`, `laid` as it is, names or lists, for
/// one that names things of the game.
fn kind_named(
    project: &Project,
    thing: &str,
    laid: &Value,
    holder: &str,
    key: &str,
) -> Option<String> {
    let root = project.shapes.shape_of(table_of(thing)?);
    let object = schema::at_pointer(root, root, laid, holder)?;
    let field = schema::non_null(root, schema::property(object, key));
    let named = schema::table_of(field).or_else(|| match schema::kind(root, field) {
        SchemaKind::Array(items) => schema::table_of(schema::non_null(root, items)),
        _ => None,
    })?;
    Some(one_of_kind(named).to_owned())
}

/// What the page calls the innermost line of a list around `holder`.
fn line_title(laid: &Value, holder: &str) -> Option<String> {
    let mut at = holder;
    loop {
        let tag = laid
            .pointer(at)
            .and_then(engine::core::content::serial::TypeTag::of_json);
        if let Some(tag) = tag {
            return Some(line_kind(&tag));
        }
        at = &at[..at.rfind('/').filter(|cut| *cut > 0)?];
    }
}

fn line_kind(tag: &str) -> String {
    kind_called(tag).map_or_else(|| schema::title(tag), |one| words::capitalised(&one))
}

/// The word for one of the kind `name` is, where it is one.
fn kind_called(name: &str) -> Option<String> {
    registry().shape_of(name).map(|_| one_of_kind(name))
}

/// The files the bundle `thing` can't be without and hasn't.
fn parts_lacking(project: &Project, thing: &str) -> Vec<(String, String)> {
    let Some(table) = table_of(thing) else {
        return Vec::new();
    };
    let kinds = registry().file_types();
    let parts = kinds
        .iter()
        .find(|kind| kind.table == table)
        .map_or(&[][..], |kind| kind.parts);
    let held = project.files.files_of(thing);
    let inside = format!("{thing}/");
    let lacking = parts.iter().filter(|part| {
        !held
            .iter()
            .filter_map(|file| file.strip_prefix(&inside))
            .any(|file| part.matches(file))
    });
    lacking
        .filter_map(|part| {
            let kind = AssetKind::of(&part.named("a", part.exts().first()?));
            let word = match (kind, part) {
                (Some(AssetKind::Audio), PartSpec::Keyed { .. }) => "sounds",
                (Some(AssetKind::Audio), _) => "a sound",
                (Some(AssetKind::Model), _) => "a model",
                (Some(AssetKind::Image), PartSpec::File { .. }) => "a picture",
                _ => return None,
            };
            let field = word.strip_prefix("a ").unwrap_or(word);
            Some((field.to_owned(), word.to_owned()))
        })
        .collect()
}

/// The path of the file `error` tells isn't there, when it is a reference to one.
fn names_missing(error: &LoadError) -> Option<String> {
    let found = &error.problem.found;
    let named = error.problem.rule == MISSING_FILE && !error.at.pointer().is_empty();
    let missing = found.strip_prefix('"')?.strip_suffix('"')?;
    named.then(|| missing.to_owned())
}

/// The table of the rules `error` tells has no row called `missing`.
fn table_wanted(error: &LoadError, missing: &str) -> Option<&'static str> {
    let kinds = registry().file_types();
    let mut tables = kinds.iter().map(|kind| kind.table);
    tables.find(|table| {
        let unknown = ContentProblem::unknown_row(table, missing, None);
        rules::lists(table)
            && (unknown.found, unknown.expected)
                == (error.problem.found.clone(), error.problem.expected.clone())
    })
}

/// What the row of `table` that goes by `word` is called.
fn row_name(project: &Project, table: &str, word: &str) -> String {
    let rules = project.files.json(RULES_FILE);
    let named = rules.zip(rules::place(project, table, word));
    let name = named
        .and_then(|(rules, place)| registry().shown_name(table, rules.pointer(&place.pointer)?));
    name.filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| word.to_owned())
}

/// What keeps the file of `error` from reading, in words, with the line.
fn unreadable(project: &Project, error: &LoadError) -> String {
    let ErrorPlace::Json { line, column, .. } = error.at else {
        return error.problem.found.clone();
    };
    let found = &error.problem.found;
    if found.starts_with("expected `,`") {
        // The reader notices a missing comma only at what comes after it.
        let text = project.files.text(&error.file).unwrap_or_default();
        let before: Vec<&str> = text.lines().take(line).collect();
        let here = before.last().is_some_and(|last| {
            let until = last.char_indices().nth(column.saturating_sub(1));
            !last[..until.map_or(last.len(), |(at, _)| at)]
                .trim()
                .is_empty()
        });
        let above = before.iter().rposition(|line| !line.trim().is_empty());
        let above = before[..above.unwrap_or(0)]
            .iter()
            .rposition(|line| !line.trim().is_empty());
        let line = if here {
            line
        } else {
            above.map_or(line, |at| at + 1)
        };
        return format!("a comma is missing in line {line}");
    }
    match found.as_str() {
        found if found.starts_with("trailing comma") => {
            format!("a comma is too many before line {line}")
        }
        found if found.starts_with("expected `:`") => format!("a colon is missing in line {line}"),
        found if found.starts_with("EOF") => "it ends too early".to_owned(),
        found => format!("line {line} holds what no such file may, {found}"),
    }
}

/// What the starter's default file for `table` states at each of `pointers`, where each reads in a
/// word.
pub(crate) fn starters_say(project: &Project, table: &str, pointers: &[&str]) -> String {
    let states = templates::starters_default(table)
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok());
    let Some(states) = states else {
        return String::new();
    };
    let root = match table {
        SETTINGS => &project.shapes.settings,
        table => project.shapes.shape_of(table),
    };
    let said: Vec<String> = pointers
        .iter()
        .filter_map(|pointer| {
            let value = states.pointer(pointer)?;
            let holder = pointer.rsplit_once('/').map_or("", |(holder, _)| holder);
            let object = schema::at_pointer(root, root, &states, holder);
            let key = pointer.rsplit('/').next().unwrap_or_default();
            let field = object.map_or(&Value::Null, |object| schema::property(object, key));
            in_a_word(root, field, value)
        })
        .collect();
    if said.len() < pointers.len() {
        return String::new();
    }
    format!(". The starter says {}", words::join_and(&said))
}

fn in_a_word(root: &Value, field: &Value, value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => {
            let number = number.as_f64()?;
            let unit = SchemaMark::Unit.text_on(schema::resolve(root, field));
            Some(
                match (schema::number_shorthand(root, field, number), unit) {
                    (Some(said), _) => said,
                    (None, Some(unit)) => format!("{number} {unit}"),
                    (None, None) => number.to_string(),
                },
            )
        }
        Value::Bool(yes) => Some(if *yes { "yes" } else { "no" }.to_owned()),
        Value::String(text) => Some(file_words(text)),
        _ => None,
    }
}

fn base_of(project: &Project, path: &str) -> Option<String> {
    let reader = project.reader();
    let names = reader.scope().files_named(table_of(path)?)?;
    names.base_of(path).map(str::to_owned)
}

/// A file as a designer names it: by its name and kind, without where it lies.
fn file_words(path: &str) -> String {
    let name = name_of(path).replace('_', " ");
    match table_of(path) {
        Some(table) => format!("the {} {name}", one_of_kind(table)),
        None => moves::file_name(path).to_owned(),
    }
}

fn with_article(word: &str) -> String {
    format!("{} {word}", words::article(word))
}

/// The place `pointer` in words, a line of a list by its number.
fn in_words(pointer: &str) -> String {
    let steps = pointer.split('/').skip(1);
    let steps: Vec<String> = steps
        .map(|step| match step.parse::<usize>() {
            Ok(at) => (at + 1).to_string(),
            Err(_) => step.replace('_', " "),
        })
        .collect();
    steps.join(" ")
}

/// What the thing at `path` still needs, as its page says it: nothing when it is whole.
pub fn needs(editor: &mut Editor, path: &str) -> Option<String> {
    let project = editor.project.as_ref()?;
    let file = fields_file(path);
    let errors: Vec<LoadError> = project
        .gaps
        .iter()
        .chain(project.report.iter().flat_map(|report| &report.errors))
        .filter(|error| error.problem.weight.is_lacking())
        .filter(|error| error.file == file || error.file == path)
        .cloned()
        .collect();
    let found = finding(editor, path.to_owned(), &errors)?;
    Some(needs_line(&found.under_its_name(), found.fields.len()))
}

/// What a new thing of `table` will need, once it is there with its name alone.
pub(crate) fn needs_of_new(project: &Project, path: &str, laid: &[LoadError]) -> Option<String> {
    let lacks: Vec<(String, String)> = laid
        .iter()
        .flat_map(|error| lacks_of(project, path, error))
        .chain(parts_lacking(project, path))
        .collect();
    let wants: Vec<String> = lacks.into_iter().map(|(_, want)| want).collect();
    let said = format!("Needs {}.", words::join_and(&wants));
    (!wants.is_empty()).then(|| needs_line(&said, wants.len()))
}

fn needs_line(said: &str, count: usize) -> String {
    let them = if count == 1 { "it" } else { "them" };
    format!("{said} The game doesn't start until it has {them}.")
}
