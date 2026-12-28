//! What is wrong with the game, thing by thing, in a designer's words: one sentence a thing, told
//! from what the loader finds, and what would mend it where one thing would.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use engine::core::content::files::{FileShape, default_file};
use engine::core::content::needed::DEFAULT;
use engine::core::content::report::{BASED, INVALID_JSON, SAME_IDENTITY};
use engine::core::content::{
    AssetKind, ContentProblem, ErrorPlace, FolderReader, LoadError, LoadReport, MISSING_FILE,
    NEEDED, PartSpec, RULES_FILE, SETTINGS, SETTINGS_FILE, SchemaMark, Weight, name_of, table_of,
};
use engine::core::script::{Behaviour, WrittenNode};
use engine::core::work::OffFrame;
use engine::field;
use engine::systems::area::scene;
use engine::systems::{crafting, quest, registry, shop};
use serde_json::Value;
use ui::words;

use crate::app::Editor;
use crate::does;
use crate::forms::put_at;
use crate::landing::PagePlace;
use crate::lists::one_of_kind;
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::moves;
use crate::names::{self, title_of_file};
use crate::overview::{FoundInGame, GameState};
use crate::project::files::content_holding;
use crate::project::{ContentEdit, Project, UNFINISHED, clip_of, scene_kept_in};
use crate::reaches::quest_parties;
use crate::rows::shown_name;
use crate::rules;
use crate::schema::{self, SchemaKind};
use crate::templates;
use crate::usages::ContentUsages;
use crate::views::area::problems::{self, Problem};
use crate::views::area::{nodes, shapes};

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
    /// What is wrong as a sentence that names the thing itself, where `said` doesn't read after
    /// its name, begun as it reads within another sentence.
    alone: Option<String>,
    pub mend: Option<Mend>,
    pub(crate) first: Problem,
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
            Mend::PointThere => "Point the references there",
            Mend::TakeStarters { .. } => "Take the starter's value",
            Mend::MoveThere(_) => "Move it there",
        }
    }
}

impl Finding {
    /// What is wrong, as a sentence of its own.
    pub fn sentence(&self) -> String {
        match &self.alone {
            Some(alone) => words::capitalised(alone),
            None => format!("{} {}", self.name, self.said),
        }
    }

    /// What is wrong, told of an act that brought it.
    pub(crate) fn brought(&self) -> String {
        match &self.alone {
            Some(alone) => format!("After this change {alone}"),
            None => format!("After this change {}", self.sentence()),
        }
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

/// Every thing with problems, by name: what a server refuses the game for.
pub fn problems(editor: &mut Editor) -> Vec<Finding> {
    let found = editor
        .project
        .as_ref()
        .map(|project| problems_weighed(&FoundInGame::of(project)));
    findings(editor, found.unwrap_or_default())
}

/// Every thing the game starts with that is warned of, by name: what is wrong in the world the
/// game's files make, and what the loader warns of.
pub fn warnings(editor: &mut Editor) -> Vec<Finding> {
    let found = editor
        .project
        .as_ref()
        .map(|project| warned_of(&FoundInGame::of(project)));
    findings(editor, found.unwrap_or_default())
}

/// The problems of the thing at `path`, where it has any.
pub fn of_thing(editor: &mut Editor, path: &str) -> Option<Finding> {
    let project = editor.project.as_ref()?;
    let mut errors = problems_told(&FoundInGame::of(project));
    errors.retain(|error| thing_of(project, error, Weighs::Problem) == path);
    finding(editor, path.to_owned(), &errors, Weighs::Problem)
}

/// How many things have problems, and how many are warned of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CountedFindings {
    pub problems: usize,
    pub warnings: usize,
}

/// What the lists of the game's things mark as wrong.
#[derive(Default)]
pub(crate) struct ListedProblems {
    /// What is wrong first with what a list shows at a path.
    pub said: HashMap<String, String>,
    /// Every thing with problems.
    pub things: BTreeSet<String>,
}

pub(crate) fn counted(game: &GameState, _: &OffFrame) -> CountedFindings {
    let things = |found: &[(LoadError, Weighs)]| {
        let things = found.iter();
        let things =
            things.map(|(error, weighs)| thing_among(&game.reader, &game.usages, error, *weighs));
        things.collect::<BTreeSet<_>>().len()
    };
    CountedFindings {
        problems: things(&problems_weighed(&game.found)),
        warnings: things(&warned_of(&game.found)),
    }
}

/// Whether anything of the game has a problem.
pub(crate) fn any_problem(project: &Project) -> bool {
    let refused = |report: &LoadReport| !report.errors.is_empty();
    project.report.as_deref().is_some_and(refused) || !project.gaps.is_empty()
}

/// What a finding does to the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Weighs {
    /// A server refuses the game for it.
    Problem,
    /// The game starts with it: something is wrong in the world its files make.
    Flaw,
    /// The game starts with it: the loader, or the editor, warns of it.
    Hint,
}

/// Opens where the first of what `finding` tells is.
pub fn go_to(editor: &mut Editor, finding: &Finding) {
    let place = PagePlace {
        file: finding.first.file.clone(),
        pointer: finding.first.pointer.clone(),
    };
    if finding.thing == SETTINGS_FILE {
        editor.open_at(&place, false);
        return;
    }
    match finding.first.bundle() {
        Some(_) => problems::go_to(editor, &finding.first),
        None => editor.open_at(&place, false),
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
    editor.try_apply(edit)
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
    editor.try_apply(edit)
}

fn pick_another(editor: &mut Editor, thing: &str, missing: &str) {
    let name = editor.name_of(thing);
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let index = project.files.index();
    let listed = problems_told(&FoundInGame::of(project))
        .iter()
        .filter(|error| thing_of(project, error, Weighs::Problem) == thing)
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
    for error in problems_told(&FoundInGame::of(project)) {
        let within = thing_of(project, &error, Weighs::Problem) == thing;
        if within && names_missing(&error).as_deref() == Some(missing) {
            let pointers = places.entry(error.file.clone()).or_default();
            pointers.push(error.at.pointer().to_owned());
        }
    }
    let mut edit = ContentEdit::new(format!("Point {} to {}", name_of(thing), name_of(to)));
    for (file, pointers) in places {
        let places = pointers.iter().map(String::as_str);
        edit.update_at_places(project, &file, places, |json| {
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

/// What the game is refused for and what its things lack.
fn problems_told(found: &FoundInGame) -> Vec<LoadError> {
    let mut told: Vec<LoadError> = Vec::new();
    let refused = found.report.iter().flat_map(|report| &report.errors);
    for error in refused.chain(found.gaps.iter()) {
        if !told.contains(error) {
            told.push(error.clone());
        }
    }
    told
}

fn problems_weighed(found: &FoundInGame) -> Vec<(LoadError, Weighs)> {
    let problems = problems_told(found).into_iter();
    problems.map(|error| (error, Weighs::Problem)).collect()
}

/// What the game starts with that is warned of: what is wrong in the world its files make, then
/// what the loader warns of.
fn warned_of(found: &FoundInGame) -> Vec<(LoadError, Weighs)> {
    let mut warned = flawed(found);
    warned.extend((found.warnings.iter()).map(|hint| (hint.clone(), Weighs::Hint)));
    warned
}

/// What is wrong in the world the game's files make, which players would run into.
pub(crate) fn wrong_in_the_world(project: &Project) -> Vec<(LoadError, Weighs)> {
    flawed(&FoundInGame::of(project))
}

fn flawed(found: &FoundInGame) -> Vec<(LoadError, Weighs)> {
    let flaws = (found.flaws.iter()).map(|flaw| (flaw.clone(), Weighs::Flaw));
    let hints = (found.hints.iter()).map(|hint| (hint.clone(), Weighs::Hint));
    flaws.chain(hints).collect()
}

/// What `error` is about: the content or the row of the rules it is in, or its file itself. A hint
/// about a media file is about the thing that names the file, where one does.
pub(crate) fn thing_of(project: &Project, error: &LoadError, weighs: Weighs) -> String {
    thing_among(&project.reader(), &project.usages, error, weighs)
}

fn thing_among(
    reader: &FolderReader,
    usages: &ContentUsages,
    error: &LoadError,
    weighs: Weighs,
) -> String {
    if error.file == RULES_FILE
        && let Some((row, _)) = rules::split_among(reader, &error.file, error.at.pointer())
    {
        return row;
    }
    let file = error.file.as_str();
    let named_by = || {
        let naming = usages.of_media(file).files().next();
        naming.filter(|_| weighs == Weighs::Hint)
    };
    match content_holding(file) {
        Some(thing) => thing.to_owned(),
        None => match named_by() {
            Some(naming) => content_holding(naming).unwrap_or(naming).to_owned(),
            None => file.to_owned(),
        },
    }
}

/// Where in the thing it is about `error` is.
fn place_in_thing<'e>(project: &Project, error: &'e LoadError) -> &'e str {
    let pointer = error.at.pointer();
    let row = (error.file == RULES_FILE).then(|| rules::split(project, &error.file, pointer));
    row.flatten().map_or(pointer, |(_, within)| within)
}

/// One finding a thing of what was `found`, told as the first found of the thing weighs.
pub(crate) fn findings(editor: &mut Editor, found: Vec<(LoadError, Weighs)>) -> Vec<Finding> {
    let Some(project) = &editor.project else {
        return Vec::new();
    };
    let mut things: BTreeMap<String, (Weighs, Vec<LoadError>)> = BTreeMap::new();
    for (error, weighs) in found {
        let thing = thing_of(project, &error, weighs);
        let (_, errors) = things.entry(thing).or_insert((weighs, Vec::new()));
        errors.push(error);
    }
    let mut found: Vec<Finding> = things
        .into_iter()
        .filter_map(|(thing, (weighs, errors))| finding(editor, thing, &errors, weighs))
        .collect();
    found.sort_by_cached_key(|finding| finding.name.to_lowercase());
    found
}

fn finding(
    editor: &mut Editor,
    thing: String,
    errors: &[LoadError],
    weighs: Weighs,
) -> Option<Finding> {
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
        alone: None,
        mend,
        first: Problem::of(error),
    };
    if weighs == Weighs::Hint {
        let project = editor.project.as_ref()?;
        let said = hinted(project, &thing, errors);
        if first.problem.rule == problems::WARP_HINT {
            return Some(Finding {
                alone: Some(said.clone()),
                ..told(Vec::new(), said, None, first)
            });
        }
        return Some(told(fields_of(errors), said, None, first));
    }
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
    let unreached: Vec<Unreached> = errors.iter().filter_map(Unreached::of).collect();
    if unreached.len() == errors.len() {
        let kind = table_of(&thing).map(one_of_kind).unwrap_or_default();
        let lives_nowhere = [Unreached::OfferedNowhere, Unreached::TakenBackNowhere];
        let [offer, take_back] = if unreached.iter().any(|how| lives_nowhere.contains(how)) {
            quest_parties(project, &thing)
        } else {
            Default::default()
        };
        let says = unreached.iter().map(|unreached| {
            let who = match unreached {
                Unreached::OfferedNowhere => offer.as_slice(),
                _ => take_back.as_slice(),
            };
            unreached.says(&kind, &name, who)
        });
        let (under, alone): (Vec<String>, Vec<String>) = says.unzip();
        let alone = alone.first().map(|first| {
            let rest = under.iter().skip(1);
            let said: Vec<&str> = [first]
                .into_iter()
                .chain(rest)
                .map(String::as_str)
                .collect();
            said.join(", and ")
        });
        return Some(Finding {
            alone,
            ..told(Vec::new(), under.join(", and "), None, first)
        });
    }
    let gaps: Vec<&LoadError> = errors
        .iter()
        .filter(|error| error.problem.weight.is_lacking() && Unreached::of(error).is_none())
        .collect();
    if let Some(lacking) = gaps.first() {
        let lacks: Vec<(String, String)> = gaps
            .iter()
            .flat_map(|error| lacks_of(project, &thing, error))
            .collect();
        let (fields, wants): (Vec<String>, Vec<String>) = lacks.into_iter().unzip();
        return Some(told(
            fields,
            format!("needs {}", each_once(wants)),
            None,
            lacking,
        ));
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
    let placed = placed_wrong(project, errors);
    let problem = Problem::of(first);
    let fields = fields_of(errors);
    let mend = problem.movable().then_some(Mend::MoveThere(problem));
    if let Some((said, alike)) = placed {
        let said = format!("{said}{}", and_more(errors.len() - alike, "wrong with it"));
        return Some(told(fields, said, mend, first));
    }
    let said = in_names(project, &first.problem.to_string());
    let said = format!("{said}{}", and_more(errors.len() - 1, "wrong with it"));
    Some(told(fields, said, mend, first))
}

/// How no player comes to a thing the game holds: a quest, a shop or a recipe book.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unreached {
    NeverOffered,
    NeverTakenBack,
    OfferedNowhere,
    TakenBackNowhere,
    NeverOpened,
}

impl Unreached {
    fn of(error: &LoadError) -> Option<Unreached> {
        Some(match error.problem.rule {
            quest::NEVER_OFFERED => Unreached::NeverOffered,
            quest::NEVER_TURNED_IN => Unreached::NeverTakenBack,
            quest::OFFERED_NOWHERE => Unreached::OfferedNowhere,
            quest::TURNED_IN_NOWHERE => Unreached::TakenBackNowhere,
            rule if rule == shop::NEVER_OPENED || rule == crafting::NEVER_OPENED => {
                Unreached::NeverOpened
            }
            _ => return None,
        })
    }

    /// What it says under the name of the thing, one of `kind`, and in a sentence that says the
    /// `name`: `who` are those that do it and live nowhere.
    fn says(self, kind: &str, name: &str, who: &[String]) -> (String, String) {
        let nowhere = |does: &str, back: &str| {
            let (who, s, and) = match who {
                [] => ("whoever".to_owned(), "s", ""),
                [one] => (one.clone(), "s", " and"),
                who => (words::join_and(who), "", " and"),
            };
            let said = |what: &str| format!("{who} {does}{s} {what}{back}{and} live{s} nowhere");
            (said("it"), said(name))
        };
        match self {
            Unreached::NeverOffered => (
                format!("nobody offers this {kind}"),
                format!("nobody offers {name}"),
            ),
            Unreached::NeverTakenBack => (
                "nobody takes it back".to_owned(),
                format!("nobody takes {name} back"),
            ),
            Unreached::OfferedNowhere => nowhere("offer", ""),
            Unreached::TakenBackNowhere => nowhere("take", " back"),
            Unreached::NeverOpened => (
                format!("nobody opens this {kind}"),
                format!("nobody opens {name}"),
            ),
        }
    }
}

/// Whether all that `gaps` tell is that no player comes to a thing the game holds whole.
pub(crate) fn all_unreached(gaps: &[&LoadError]) -> bool {
    gaps.iter().all(|gap| Unreached::of(gap).is_some())
}

/// The fields `errors` are about, in words.
fn fields_of(errors: &[LoadError]) -> Vec<String> {
    let mut fields: Vec<String> = errors
        .iter()
        .map(|error| Problem::of(error).field())
        .filter(|field| !field.is_empty())
        .collect();
    fields.dedup();
    fields
}

/// What the first of the hints `errors` says of `thing`, to follow its name.
fn hinted(project: &Project, thing: &str, errors: &[LoadError]) -> String {
    let Some(first) = errors.first().map(|error| &error.problem) else {
        return String::new();
    };
    let placed = placed_wrong(project, errors);
    let alike = placed.as_ref().map_or(1, |(_, alike)| *alike);
    let found = in_names(project, &first.found);
    let said = placed
        .map(|(said, _)| said)
        .unwrap_or_else(|| match first.rule {
            problems::WARP_HINT | "nothing drawn" | "almost a sound" => found,
            "worn by nobody" => "is worn by nobody: no creature, class or item names it".to_owned(),
            "attack without a hit" => format!("has an attack without a hit: {found}"),
            "step without a pace" => format!("has a step without a pace: {found}"),
            "not taken in" | UNFINISHED => {
                "was saved by another program and isn't taken in yet".to_owned()
            }
            "held as nothing" => format!("is held as nothing: {found}"),
            "never used" => {
                "has steps for its use that never run: using something worn or held puts it on"
                    .to_owned()
            }
            "never shown" => "has no hands to show what it is given".to_owned(),
            "never spawned" => "can be harvested, but no life of any area brings it".to_owned(),
            "no such tool" => format!("is harvested by {found}, which no item is the tool of"),
            "never needed" => format!("is the tool of {found}, which nothing is harvested by"),
            "does nothing" => {
                "does nothing: it has no steps when it is used, and none while it is known"
                    .to_owned()
            }
            "skills nothing uses" if found.contains(", ") => {
                format!("has skills nothing uses: {found}")
            }
            "skills nothing uses" => format!("has a skill nothing uses: {found}"),
            "too loud" => format!("has a sound {found}"),
            _ if first.found == thing => format!("wants {}", first.expected),
            _ => format!("is warned of: {found}"),
        });
    format!(
        "{said}{}",
        and_more(errors.len() - alike, "warned of in it")
    )
}

/// Tells that `more` things than those told of are as `so`.
fn and_more(more: usize, so: &str) -> String {
    match more {
        0 => String::new(),
        1 => format!(". One more thing is {so}"),
        more => format!(". {more} more things are {so}"),
    }
}

/// `said`, of the loader, with each thing it tells by its path called by its name.
pub(crate) fn in_names(project: &Project, said: &str) -> String {
    let words = said.split(' ').map(|word| {
        let path = word.trim_matches(|c: char| "`\"'();,.:".contains(c));
        let table = table_of(path).filter(|table| registry().shape_of(table).is_some());
        let is_path = table.is_some() || AssetKind::of(path).is_some();
        if !is_path {
            return word.to_owned();
        }
        let named = table.and_then(|table| shown_name(project, table, path));
        word.replace(path, &named.unwrap_or_else(|| title_of_file(path)))
    });
    words.collect::<Vec<_>>().join(" ")
}

/// What is wrong with what stands in a scene, in a designer's words: every thing the first of
/// `errors` is as wrong of, by what the scene's list calls it, and how many of `errors` that tells.
/// None where a rule of another kind is broken.
fn placed_wrong(project: &Project, errors: &[LoadError]) -> Option<(String, usize)> {
    let rule = errors.first()?.problem.rule;
    let says: fn(&str) -> String = match rule {
        "unreachable" => |what| format!("has no way to walk to {what}"),
        "not walkable" => |what| format!("has {what} where nobody can walk"),
        "no ground it lives on" | "no ground to spawn on" => {
            |what| format!("has no ground for {what}")
        }
        "no liquid to spawn on" => |what| format!("has no liquid for {what}"),
        "a floor under liquid" => |what| format!("has {what} under liquid"),
        "a way something closes" => |what| format!("has something standing across {what}"),
        "warp object has no ground" => |what| format!("has no ground to walk on under {what}"),
        "a room no door leads to" => |what| format!("has a room no door leads to in {what}"),
        "fog without light" => {
            |what| format!("has fog without light in {what}, which only dims what is behind it")
        }
        _ => return None,
    };
    let alike: Vec<&LoadError> = (errors.iter())
        .filter(|error| error.problem.rule == rule)
        .collect();
    let reader = project.reader();
    let mut wrong: Vec<String> = Vec::new();
    for error in &alike {
        let problem = Problem::of(error);
        let called = if error.file == SETTINGS_FILE {
            "where players start".to_owned()
        } else {
            let scene = nodes::bundle_in(project, problem.bundle()?)?;
            let node = nodes::node(scene.nodes(), problem.node.as_deref()?)?;
            shapes::node_label(node, reader.as_ref(), project)
        };
        if !wrong.contains(&called) {
            wrong.push(called);
        }
    }
    if wrong.len() > NAMED {
        let more = wrong.len() - (NAMED - 1);
        wrong.truncate(NAMED - 1);
        wrong.push(format!("{more} more"));
    }
    Some((says(&words::join_and(&wrong)), alike.len()))
}

/// The most things of a scene a finding names.
const NAMED: usize = 3;

/// What `error` tells `thing` lacks: each field in words, beside what fills it.
fn lacks_of(project: &Project, thing: &str, error: &LoadError) -> Vec<(String, String)> {
    let pointer = place_in_thing(project, error);
    if pointer.is_empty() || ![NEEDED, MISSING_FILE].contains(&error.problem.rule) {
        let parts = parts_lacking(project, thing);
        if parts.is_empty() {
            return vec![(in_words(pointer), error.problem.wanted().to_owned())];
        }
        return parts;
    }
    if error.problem.weight == Weight::Short {
        return vec![(in_words(pointer), error.problem.wanted().to_owned())];
    }
    let (holder, key) = pointer.rsplit_once('/').unwrap_or(("", pointer));
    let laid = project.laid_json(thing);
    // What is told at a step itself, not at a value of it, says in its own words what it lacks.
    let itself = |laid: &Value| laid.pointer(pointer).is_some_and(Value::is_object);
    if laid.as_deref().is_some_and(itself) {
        return vec![(in_words(pointer), error.problem.wanted().to_owned())];
    }
    let names = laid
        .as_ref()
        .and_then(|laid| kind_named(project, thing, laid, holder, key))
        .or_else(|| kind_called(key));
    let wanted = match &names {
        Some(one) => with_article(one),
        None => error.problem.wanted().to_owned(),
    };
    if holder.is_empty() {
        let wanted = match names {
            Some(_) => wanted,
            None => called_on_page(project, thing, key).unwrap_or(wanted),
        };
        return vec![(in_words(pointer), wanted)];
    }
    let field = names.unwrap_or_else(|| key.replace('_', " "));
    let line = laid.and_then(|laid| {
        let root = project.shapes.shape_of(table_of(thing)?);
        line_title(root, &laid, holder)
    });
    match line {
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

/// What the page calls the innermost line of a list around `holder`, in a thing `root` describes:
/// a line says what it is by its tag, or by the one key it is written with.
fn line_title(root: &Value, laid: &Value, holder: &str) -> Option<String> {
    let mut at = holder;
    loop {
        let above = at.rfind('/').filter(|cut| *cut > 0).map(|cut| &at[..cut]);
        if let Some(line) = laid.pointer(at) {
            if let Some(tag) = engine::core::content::serial::TypeTag::of_json(line) {
                return Some(line_kind(&tag));
            }
            if does::is_node(at) {
                return WrittenNode::of(line).map(|node| line_kind(node.word));
            }
            let list = above.and_then(|above| schema::at_pointer(root, root, laid, above));
            if let Some(SchemaKind::Array(rows)) = list.map(|list| schema::kind(root, list))
                && let Some((word, _)) = schema::keyed_row(root, rows, line)
            {
                return Some(line_kind(word));
            }
        }
        at = above?;
    }
}

fn line_kind(tag: &str) -> String {
    kind_called(tag).map_or_else(|| schema::title(tag), |one| words::capitalised(&one))
}

/// What the page of `thing` calls what its field `key` holds, one of them where it holds
/// several: *a goal* of *Goals*.
fn called_on_page(project: &Project, thing: &str, key: &str) -> Option<String> {
    let root = project.shapes.shape_of(table_of(thing)?);
    let field = schema::property(root, key);
    if field.is_null() {
        return None;
    }
    if let Some(lacked) = SchemaMark::Lacked.text_on(field) {
        return Some(lacked.to_owned());
    }
    let title = schema::label(key, field).to_lowercase();
    let several = matches!(
        schema::kind(root, schema::non_null(root, field)),
        SchemaKind::Array(_)
    );
    Some(with_article(&if several {
        words::singular(&title)
    } else {
        title
    }))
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
    let Some(kind) = kinds.iter().find(|kind| kind.table == table) else {
        return Vec::new();
    };
    if kind.shape == FileShape::Media(AssetKind::Audio) && clip_of(&project.files, thing).is_none()
    {
        return vec![("clip".to_owned(), "a clip".to_owned())];
    }
    let parts = kind.parts;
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

/// The table `error` tells has no row called `missing`.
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
    let row = rules::row_in(project, table, word);
    let name = row.and_then(|row| registry().shown_name(project.reader().scope(), table, &row));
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
                    (None, Some(unit)) => format!("{} {unit}", words::figure(number)),
                    (None, None) => words::figure(number),
                },
            )
        }
        Value::Bool(yes) => Some(if *yes { "yes" } else { "no" }.to_owned()),
        Value::String(text) => Some(file_words(text)),
        _ => None,
    }
}

pub(crate) fn base_of(project: &Project, path: &str) -> Option<String> {
    let reader = project.reader();
    let names = reader.scope().files_named(table_of(path)?)?;
    names.base_of(path).map(str::to_owned)
}

/// A file as a designer names it: by its name and kind, without where it lies.
fn file_words(path: &str) -> String {
    let name = names::in_words(name_of(path)).to_lowercase();
    match table_of(path) {
        Some(table) => format!("the {} {name}", one_of_kind(table)),
        None => title_of_file(path),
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

/// What the lists mark as wrong with `game`.
pub(crate) fn listed(game: &GameState, _: &OffFrame) -> ListedProblems {
    let refused = game.found.report.iter().flat_map(|report| &report.errors);
    let mut said: HashMap<String, String> = HashMap::new();
    for error in refused.chain(game.found.gaps.iter()) {
        said.entry(path_listed(&error.file))
            .or_insert_with(|| error.problem.to_string());
    }
    for unknown in &game.files.index().unknown {
        said.entry(unknown.clone())
            .or_insert_with(|| "the game holds no kind of file by this name".to_owned());
    }
    let problems = problems_told(&game.found);
    let thing = |error| thing_among(&game.reader, &game.usages, error, Weighs::Problem);
    ListedProblems {
        said,
        things: problems.iter().map(thing).collect(),
    }
}

/// The path a list shows a file of the game folder under: the bundle a part is of, or the file.
fn path_listed(file: &str) -> String {
    match content_holding(file) {
        Some(path) => path.to_owned(),
        None => file.trim_end_matches('/').to_owned(),
    }
}

/// What the thing at `path` needs by what `laid` says it lacks, and by the parts it hasn't.
pub(crate) fn needs_of(project: &Project, path: &str, laid: &[LoadError]) -> Option<String> {
    let lacks: Vec<(String, String)> = laid
        .iter()
        .flat_map(|error| lacks_of(project, path, error))
        .chain(parts_lacking(project, path))
        .collect();
    let wants: Vec<String> = lacks.into_iter().map(|(_, want)| want).collect();
    (!wants.is_empty()).then(|| format!("Needs {}.", each_once(wants)))
}

/// What `gaps` say `thing` lacks, each with the part of it that lacks it.
pub(crate) fn needs_where(project: &Project, thing: &str, gaps: &[&LoadError]) -> String {
    let wants: Vec<String> = gaps
        .iter()
        .flat_map(|gap| {
            let within = place_in_thing(project, gap).trim_start_matches('/');
            // The script is what it does itself, no part of it to name.
            let part = within.split_once('/').map(|(part, _)| part);
            let part = part.filter(|part| field!(Behaviour, script) != format!("/{part}"));
            let part = match Problem::of(gap).node {
                Some(node) => scene_part(project, &gap.file, &node),
                None => part.map(|part| format!("its {}", in_words(&format!("/{part}")))),
            };
            let for_part = part.map_or_else(String::new, |part| format!(" for {part}"));
            let wants = lacks_of(project, thing, gap).into_iter();
            // One that says what it is for already takes no second one.
            wants.map(move |(_, want)| {
                if want.contains(" for ") {
                    want
                } else {
                    format!("{want}{for_part}")
                }
            })
        })
        .collect();
    each_once(wants)
}

/// What the thing at `node` of the scene kept in `file` is called: by its name, or by its kind.
fn scene_part(project: &Project, file: &str, node: &str) -> Option<String> {
    let read = nodes::bundle_in(project, scene_kept_in(file)?)?;
    let mut called = None;
    scene::walk(read.nodes(), &mut |pointer, held, _| {
        if pointer == node {
            called = held.name().map(str::to_owned).or_else(|| {
                let kind = held.as_module()?.kind().tag();
                Some(with_article(kind))
            });
        }
    });
    called
}

/// `wants` as a line lists them, one wanted in several places told once with how many.
fn each_once(wants: Vec<String>) -> String {
    let mut told: Vec<(String, usize)> = Vec::new();
    for want in wants {
        match told.iter_mut().find(|(said, _)| *said == want) {
            Some((_, places)) => *places += 1,
            None => told.push((want, 1)),
        }
    }
    let told = told.into_iter().map(|(want, places)| match places {
        1 => want,
        places => format!("{want} in {places} places"),
    });
    words::join_and(&told.collect::<Vec<_>>())
}
