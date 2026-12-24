//! Deleting things, at once and by one rule: what named a thing goes back to its default where it
//! can, a list's line that named it is taken out, and where neither may be, its place is left
//! empty for its designer to fill. What was based on it stands alone first.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use engine::core::content::files::default_file;
use engine::core::content::locate::unescape;
use engine::core::content::serial::TypeTag;
use engine::core::content::{
    AssetKind, BASED_ON, ContentFile, LoadError, MODULES, ModuleRule, RULES_FILE, SETTINGS_FILE,
    SchemaMark, fields_file, table_of,
};
use engine::systems::area::AreaModule;
use engine::systems::area::scene;
use engine::systems::class::ClassDef;
use engine::systems::item::ItemDef;
use engine::systems::quest::QuestDef;
use engine::systems::registry;
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use serde_json::Value;
use ui::words;

use crate::app::Editor;
use crate::lists::{list_of, list_of_kind, one_of_kind};
use crate::messages::{EditorMessage, MessageAction};
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::moves::{self, fixed_place};
use crate::names::title_of_file;
use crate::project::files::{FolderIndex, content_holding, folder_entry};
use crate::project::{ContentEdit, EditRefusal, FileBytes, Project, scene_kept_in};
use crate::rows::{is_beside, is_scene};
use crate::rules;
use crate::scene_graph;
use crate::schema::{self, SchemaKind};
use crate::tabs::shown_path;
use crate::usages::ContentUsage;
use crate::views::area;

/// What was deleted, or what couldn't be, as the line tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Deletion {
    /// The files and folders picked to delete.
    paths: Vec<String>,
    /// Every content file and media file that goes with them, with what each was called.
    gone: Vec<(String, String)>,
    pub places: Vec<DeletedPlace>,
    /// How many places named what went, each by itself.
    named: usize,
    /// What stands in for it in those places, where something does, as it is called.
    instead: Option<String>,
    /// How many steps stood once it was deleted: none where it couldn't be.
    pub(crate) applied: Option<usize>,
}

/// The kinds a character has, and keeps set aside while the game holds none.
const HAD: [&str; 5] = [
    ItemDef::TABLE,
    SkillDef::TABLE,
    StatusEffectDef::TABLE,
    ClassDef::TABLE,
    QuestDef::TABLE,
];

/// A thing that named what was deleted or was based on it, and what became of that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedPlace {
    /// The file it is in, which a click on it opens.
    pub file: String,
    pub name: String,
    pub left: PlaceLeft,
    /// How many times it named it.
    pub times: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaceLeft {
    /// The line that named it is gone from its list.
    TakenOut,
    /// The value is what its base or its default states, or none.
    WentBack,
    /// The value is left for its designer to state.
    Empty,
    /// It names another thing now.
    Another,
    /// It was based on it, and states itself all it took from it.
    StandsAlone,
}

impl PlaceLeft {
    pub fn words(self) -> &'static str {
        match self {
            PlaceLeft::TakenOut => "taken out of the list",
            PlaceLeft::WentBack => "goes without it now",
            PlaceLeft::Empty => "needs another, and the game doesn't start until it has one",
            PlaceLeft::Another => "names the other one now",
            PlaceLeft::StandsAlone => "stands alone now, every value as it was",
        }
    }
}

/// Deletes what is at `paths`, files and folders with all they hold, at once and as one step, and
/// tells on the line what became of whatever named it.
pub fn delete(editor: &mut Editor, paths: Vec<String>) {
    let stays = paths
        .iter()
        .find_map(|path| Some((path.clone(), fixed_place(path)?)));
    if let Some((path, reason)) = stays {
        let name = editor.name_of(&path);
        editor.warn(format!("{name} stays: {reason}"));
        return;
    }
    if !paths.is_empty() {
        editor.when_settled("Deleting", move |editor| {
            attempt(editor, paths, None, HashSet::new());
        });
    }
}

/// Deletes what `deletion` tells of again, with everything that named it naming `to` instead:
/// one step in the place of the one that deleted it.
pub fn use_another(editor: &mut Editor, deletion: &Deletion, to: &str) {
    if deletion.applied.is_some() {
        editor.undo_quietly();
    }
    let (paths, to) = (deletion.paths.clone(), to.to_owned());
    editor.when_settled("Pointing at another", move |editor| {
        attempt(editor, paths, Some(to), HashSet::new());
    });
}

/// Asks for the thing that takes the place of what `deletion` tells of.
pub(crate) fn pick_another(editor: &mut Editor, deletion: Deletion) {
    let options = editor
        .project
        .as_ref()
        .map(|project| deletion.others(project))
        .unwrap_or_default();
    editor.dialogs.push(ModalDialog::PickRow(PickRowDialog {
        title: format!("Use another instead of {}", deletion.title()),
        table: String::new(),
        search: String::new(),
        picked: None,
        options,
        then: PickRowThen::UseInstead(deletion),
    }));
}

impl Deletion {
    /// What went, in words: *Wolf*, *3 creatures*.
    fn title(&self) -> String {
        if let [(_, name)] = self.gone.as_slice() {
            return name.clone();
        }
        let kinds: BTreeSet<Option<&str>> = self
            .gone
            .iter()
            .map(|(path, _)| rules::table_of_thing(path))
            .collect();
        let one = match kinds.into_iter().collect::<Vec<_>>().as_slice() {
            [Some(table)] => one_of_kind(table),
            [None] => "file".to_owned(),
            _ => "thing".to_owned(),
        };
        match (self.gone.len(), self.paths.as_slice()) {
            (0, [group]) => moves::file_name(group).to_owned(),
            (count, _) => words::counted(count, &one),
        }
    }

    /// Whether another thing can stand in for what went: it is all of one kind, and was named.
    pub(crate) fn replaceable(&self) -> bool {
        self.named > 0 && self.sort().is_some()
    }

    /// Everything of the kind of what goes that stays.
    fn others(&self, project: &Project) -> Vec<String> {
        let index = &project.files.index();
        let stays = |path: &&String| !self.gone.iter().any(|(gone, _)| gone == *path);
        match self.sort() {
            Some(FileSort::Kind(table)) if rules::lists(table) => {
                let reader = project.reader();
                let words = reader.scope().paths_named(table).iter();
                let paths = words.map(|word| rules::path_of(table, word));
                paths.filter(|path| stays(&path)).collect()
            }
            Some(FileSort::Kind(table)) => {
                let all = index.content.get(table).into_iter().flatten();
                all.filter(stays).cloned().collect()
            }
            Some(FileSort::Media(kind)) => {
                let alike = |path: &&String| AssetKind::of(path) == Some(kind);
                let all = index.media.iter().filter(alike);
                all.filter(stays).cloned().collect()
            }
            None => Vec::new(),
        }
    }

    fn sort(&self) -> Option<FileSort<'_>> {
        let mut sorts = self.gone.iter().map(|(path, _)| FileSort::of(path));
        let first = sorts.next()??;
        sorts.all(|sort| sort == Some(first)).then_some(first)
    }

    /// The line that tells it.
    fn sentence(&self) -> String {
        let were = if self.gone.len() == 1 || self.gone.is_empty() {
            "was"
        } else {
            "were"
        };
        let mut said = format!("{} {were} deleted", self.title());
        let places: usize = self.places.iter().map(|place| place.times).sum();
        if self.gone.len() == 1 && places > 0 {
            let was_in = words::counted(places, "place");
            said.push_str(&match &self.instead {
                None => format!(". It was in {was_in}"),
                Some(other) if places == 1 => {
                    format!(". It was in {was_in}, which names {other} now")
                }
                Some(other) if self.named == places => {
                    format!(". It was in {was_in}, and all of them name {other} now")
                }
                Some(other) => format!(
                    ". It was in {was_in}, and {} of them {} {other} now",
                    self.named,
                    if self.named == 1 { "names" } else { "name" }
                ),
            });
        }
        let had = |path: &str| table_of(path).is_some_and(|table| HAD.contains(&table));
        if self.gone.iter().any(|(path, _)| had(path)) {
            let (it, comes) = if self.gone.len() == 1 {
                ("it", "it comes")
            } else {
                ("them", "they come")
            };
            said.push_str(&format!(
                ". Characters who have {it} keep {it} set aside until {comes} back"
            ));
        }
        said
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FileSort<'p> {
    Kind(&'p str),
    Media(AssetKind),
}

impl FileSort<'_> {
    fn of(path: &str) -> Option<FileSort<'_>> {
        match rules::table_of_thing(path) {
            Some(table) => Some(FileSort::Kind(table)),
            None => AssetKind::of(path).map(FileSort::Media),
        }
    }
}

/// Deletes `paths` once the game is found to load after it. A line whose list can't be without it
/// is left there empty instead, by its file and pointer in `held`, and the deletion tried anew.
fn attempt(
    editor: &mut Editor,
    paths: Vec<String>,
    instead: Option<String>,
    held: HashSet<(String, String)>,
) {
    let names = editor.shown_names();
    let planned = editor
        .project
        .as_ref()
        .ok_or_else(|| Refused::told("no folder is open"))
        .and_then(|project| {
            let plan = plan_deletion(project, &names, &paths, instead.as_deref(), &held)?;
            Ok((plan, project.checker()))
        });
    let (plan, checker) = match planned {
        Ok(planned) => planned,
        Err(refused) => return refuse(editor, paths, refused),
    };
    let DeletionPlan {
        edit,
        deletion,
        lines,
    } = plan;
    editor.run_busy(
        format!("Checking the game without {}", deletion.title()),
        move |_| checker.check(&edit).map(|lacks| (edit, lacks)),
        move |editor, checked| {
            let refusal = match checked {
                Ok((edit, lacks)) => match editor.try_apply(edit) {
                    Ok(()) => return deleted(editor, deletion.lacking(&lacks)),
                    Err(reason) => Refused::told(&reason),
                },
                Err(refusal) => {
                    let mut held = held;
                    let before = held.len();
                    held.extend(lines.into_iter().filter(|(file, _)| *file == refusal.file));
                    if held.len() > before {
                        return attempt(editor, paths, instead, held);
                    }
                    Refused::by(&refusal)
                }
            };
            refuse(editor, paths, refusal);
        },
    );
}

/// Why nothing was deleted: what can't be without it, when one thing can't, and the reason.
struct Refused {
    by: Option<String>,
    reason: String,
}

impl Refused {
    fn told(reason: &str) -> Refused {
        Refused {
            by: None,
            reason: reason.to_owned(),
        }
    }

    fn by(refusal: &EditRefusal) -> Refused {
        Refused {
            by: Some(refusal.file.clone()),
            reason: refusal.sentence(),
        }
    }
}

fn refuse(editor: &mut Editor, paths: Vec<String>, refused: Refused) {
    let names = editor.shown_names();
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let deletion = Deletion::of(project, &names, paths);
    let title = deletion.title();
    let by = refused.by.map(|file| {
        let thing = content_holding(&file).unwrap_or(&file);
        format!(
            "{} can't be without it: ",
            place_name(project, &names, thing)
        )
    });
    let mut actions = Vec::new();
    if deletion.replaceable() {
        actions.push(MessageAction::UseAnother);
    }
    editor.tell_message(EditorMessage {
        text: format!(
            "{title} stays. {}{}",
            by.unwrap_or_default(),
            refused.reason
        ),
        alarming: true,
        actions,
        deletion: Some(deletion),
        changed: Vec::new(),
        unfolded: false,
        standing: false,
    });
}

fn deleted(editor: &mut Editor, deletion: Deletion) {
    // What the deletion leaves lacking is told with it.
    if let Some(acts) = &mut editor.unseen_acts {
        acts.lacking_is_told();
    }
    for (path, _) in &deletion.gone {
        editor.close_pages_of(path);
    }
    let gone = |key: &String| {
        deletion.gone.iter().any(|(path, _)| path == key)
            || (deletion.paths.iter()).any(|path| key.starts_with(&folder_entry(path)))
    };
    editor.selection.keys.retain(|key| !gone(key));
    let applied = editor
        .project
        .as_ref()
        .map_or(0, |project| project.history.applied());
    let mut deletion = deletion;
    deletion.applied = Some(applied);
    let mut actions = Vec::new();
    if !deletion.places.is_empty() {
        actions.push(MessageAction::ShowPlaces);
    }
    let another = deletion
        .places
        .iter()
        .any(|place| place.left == PlaceLeft::Another);
    if deletion.gone.len() == 1 && deletion.replaceable() && !another {
        actions.push(MessageAction::UseAnother);
    }
    actions.push(MessageAction::Undo { applied });
    editor.tell_message(EditorMessage {
        text: deletion.sentence(),
        alarming: false,
        actions,
        deletion: Some(deletion),
        changed: Vec::new(),
        unfolded: false,
        standing: false,
    });
}

struct DeletionPlan {
    edit: ContentEdit,
    deletion: Deletion,
    /// Every line taken out of a list that could stay there empty, by its file and pointer.
    lines: Vec<(String, String)>,
}

type Names = std::collections::HashMap<String, String>;

impl Deletion {
    /// What goes with `paths`, before anything is done about what names it.
    fn of(project: &Project, names: &Names, paths: Vec<String>) -> Deletion {
        let gone = gone_with(&project.files.index(), &paths);
        let named = named_from_outside(project, &gone).len();
        let called = |path: String| {
            let name = thing_name(project, names, &path);
            (path, name)
        };
        Deletion {
            gone: gone.into_iter().map(called).collect(),
            paths,
            places: Vec::new(),
            named,
            instead: None,
            applied: None,
        }
    }

    /// Has every place that went without what it named, and stops the game for it, say so.
    fn lacking(mut self, lacks: &[LoadError]) -> Deletion {
        let stops = |place: &DeletedPlace| {
            lacks
                .iter()
                .any(|gap| content_holding(&gap.file).unwrap_or(&gap.file) == place.file)
        };
        for place in &mut self.places {
            if place.left == PlaceLeft::WentBack && stops(place) {
                place.left = PlaceLeft::Empty;
            }
        }
        self
    }

    fn holds(&self, path: &str) -> bool {
        self.gone.iter().any(|(gone, _)| gone == path)
    }
}

/// The step that deletes `paths`, and what becomes of each place that names what goes: it names
/// `instead` where that is given.
fn plan_deletion(
    project: &Project,
    names: &Names,
    paths: &[String],
    instead: Option<&str>,
    held: &HashSet<(String, String)>,
) -> Result<DeletionPlan, Refused> {
    let mut deletion = Deletion::of(project, names, paths.to_vec());
    let mut edit = ContentEdit::new(format!("Delete {}", deletion.title()));
    let gone: Vec<String> = deletion.gone.iter().map(|(path, _)| path.clone()).collect();
    let mut places = Places::default();
    let mut lines = Vec::new();
    let mut by_file: BTreeMap<&str, Vec<&ContentUsage>> = BTreeMap::new();
    let usages = named_from_outside(project, &gone);
    for usage in &usages {
        by_file.entry(&usage.file).or_default().push(usage);
    }
    match instead {
        Some(to)
            if let [row] = gone.as_slice()
                && let Some((_, word)) = rules::row_of(to) =>
        {
            rules::repoint(&mut edit, project, row, word)
                .map_err(|reason| Refused::told(&reason))?;
            for (file, usages) in &by_file {
                places.add(file, PlaceLeft::Another, usages.len());
            }
            deletion.instead = Some(thing_name(project, names, to));
        }
        Some(to) => {
            let renames = gone.iter().map(|gone| (gone.clone(), to.to_owned()));
            let files = by_file.keys().copied();
            moves::rewrite_renamed(project, &mut edit, files, &renames.collect())
                .map_err(|reason| Refused::told(&reason))?;
            for (file, usages) in &by_file {
                places.add(file, PlaceLeft::Another, usages.len());
            }
            deletion.instead = Some(thing_name(project, names, to));
        }
        None => {
            for (file, usages) in &by_file {
                let taken = without(project, &deletion, file, usages, held)?;
                for (left, line) in taken.left {
                    places.add(file, left, 1);
                    lines.extend(line.map(|line| ((*file).to_owned(), line)));
                }
                edit.write_fields(&project.files, file, &taken.value);
            }
        }
    }
    for follower in stand_alone(project, &mut edit, &gone) {
        places.add(&follower, PlaceLeft::StandsAlone, 1);
    }
    for path in paths {
        if rules::row_of(path).is_some() {
            rules::remove(&mut edit, project, path)
                .ok_or_else(|| Refused::told("the rules don't read"))?;
            continue;
        }
        for entry in files_at(project, path) {
            edit.remove(entry);
        }
    }
    deletion.places = places.named(project, names);
    Ok(DeletionPlan {
        edit,
        deletion,
        lines,
    })
}

/// How often each outcome came to each thing, in the order they were met.
#[derive(Default)]
struct Places(Vec<(String, PlaceLeft, usize)>);

impl Places {
    fn add(&mut self, file: &str, left: PlaceLeft, times: usize) {
        let thing = content_holding(file).unwrap_or(file);
        let met = (self.0.iter_mut()).find(|(known, how, _)| known == thing && *how == left);
        match met {
            Some((.., count)) => *count += times,
            None => self.0.push((thing.to_owned(), left, times)),
        }
    }

    fn named(self, project: &Project, names: &Names) -> Vec<DeletedPlace> {
        let mut places: Vec<DeletedPlace> = self
            .0
            .into_iter()
            .map(|(file, left, times)| DeletedPlace {
                name: place_name(project, names, &file),
                file,
                left,
                times,
            })
            .collect();
        places.sort_by(|a, b| (a.left, &a.name).cmp(&(b.left, &b.name)));
        places
    }
}

/// Every place outside `gone` that names one of them, but for what is based on one.
fn named_from_outside<'p>(project: &'p Project, gone: &[String]) -> Vec<&'p ContentUsage> {
    let own: HashSet<String> = gone
        .iter()
        .flat_map(|path| project.files.files_of(path))
        .collect();
    gone.iter()
        .flat_map(|path| project.places_naming(path))
        .filter(|usage| !own.contains(&usage.file) && !bases(usage))
        .collect()
}

/// Whether `usage` is a file naming the one it is based on, which holds all it took from that one
/// itself once it goes.
fn bases(usage: &ContentUsage) -> bool {
    usage.pointer.strip_prefix('/') == Some(BASED_ON)
}

/// Every file that goes when `paths` do: each one itself, and what the folders among them hold.
fn gone_with(index: &FolderIndex, paths: &[String]) -> Vec<String> {
    let mut gone = BTreeSet::new();
    for path in paths {
        if index.folders.contains(path) {
            let inside = folder_entry(path);
            let content = index.content.values().flatten();
            let held = content.chain(&index.media).chain(&index.notes);
            gone.extend(held.filter(|file| file.starts_with(&inside)).cloned());
        } else {
            gone.insert(path.clone());
        }
    }
    gone.into_iter().collect()
}

fn files_at(project: &Project, path: &str) -> Vec<String> {
    if project.files.index().folders.contains(path) {
        let inside = folder_entry(path);
        return project.files.paths_under(&inside).cloned().collect();
    }
    project.files.files_of(path)
}

/// What a file holds once nothing in it names what goes, and what each place that did became,
/// with the line of a list it was taken out with.
struct Taken {
    value: Value,
    left: Vec<(PlaceLeft, Option<String>)>,
}

fn without(
    project: &Project,
    deletion: &Deletion,
    file: &str,
    usages: &[&ContentUsage],
    held: &HashSet<(String, String)>,
) -> Result<Taken, Refused> {
    let needs = |reason: &str| Refused {
        by: Some(file.to_owned()),
        reason: reason.to_owned(),
    };
    let json = (!is_beside(file)).then(|| project.files.json_owned(file));
    let mut value = json
        .flatten()
        .ok_or_else(|| needs("what names it there can't be taken out by itself"))?;
    let still_named = |usage: &&ContentUsage| {
        let named = usage.named_in(&value);
        named.is_some_and(|named| deletion.holds(&named))
    };
    if !usages.iter().all(still_named) {
        return Err(needs(
            "its file changed since it was read; delete again once the game has loaded",
        ));
    }
    let shape = Shape::of(project, file);
    let mut left = Vec::new();
    let mut cuts: BTreeSet<String> = BTreeSet::new();
    for usage in usages {
        let line = shape.line_of(&value, &usage.pointer);
        let empty = line
            .as_ref()
            .is_some_and(|line| held.contains(&(file.to_owned(), line.clone())));
        let cut = shape.cut(&value, &usage.pointer, empty);
        let line = line.filter(|line| cut.left == PlaceLeft::TakenOut && *line != usage.pointer);
        left.push((cut.left, line));
        cuts.insert(cut.pointer);
    }
    cuts.extend(emptied_nodes(project, file, &cuts));
    let cuts: BTreeSet<Vec<PointerStep>> = cuts.iter().map(|cut| steps_of(cut)).collect();
    // The last first, so that taking one out never moves another still to go.
    for cut in cuts.iter().rev() {
        take(&mut value, cut);
    }
    Ok(Taken { value, left })
}

/// The entries of the scene file `file` that nobody is left in once `taken` go: the lives and the
/// rounds of lives.
fn emptied_nodes(project: &Project, file: &str, taken: &BTreeSet<String>) -> Vec<String> {
    let Some(read) = scene_kept_in(file).and_then(|bundle| area::nodes::bundle_in(project, bundle))
    else {
        return Vec::new();
    };
    let mut emptied = Vec::new();
    scene::walk(read.nodes(), &mut |pointer, node, _| {
        if let Some(AreaModule::Life(life)) = node.as_module() {
            emptied.extend(area::life::emptied(life, pointer, &|entry| {
                taken.contains(entry)
            }));
        }
    });
    emptied
}

/// What goes from a file for want of what it named there.
struct Cut {
    pointer: String,
    left: PlaceLeft,
}

/// What a file's type says of the values it holds.
struct Shape<'p> {
    root: &'p Value,
    table: Option<&'p str>,
    scene: bool,
    /// Whether it is the game's rules, each row of which is a thing.
    rules: bool,
    /// What the file's thing takes from what is under it, by which a value it states can go.
    under: Option<Value>,
}

impl<'p> Shape<'p> {
    fn of(project: &'p Project, file: &'p str) -> Shape<'p> {
        let scene = is_scene(file);
        let table = content_holding(file).and_then(table_of);
        let default = registry().default_of(file);
        let root = match table.or(default) {
            _ if scene => &project.shapes.scene_module,
            _ if file == RULES_FILE => &project.shapes.rules,
            Some(table) if project.shapes.tables.contains_key(table) => {
                project.shapes.shape_of(table)
            }
            _ => &project.shapes.settings,
        };
        let thing = content_holding(file).filter(|_| !scene);
        let under = thing.zip(table).and_then(|(path, table)| {
            let reader = project.reader();
            let names = reader.scope().files_named(table)?;
            match names.base_of(path) {
                Some(base) => project.laid_json(base).map(|laid| (*laid).clone()),
                None => project.files.json_owned(&default_file(table)),
            }
        });
        Shape {
            root,
            table,
            scene,
            rules: file == RULES_FILE,
            under,
        }
    }

    /// The line of a list, or the entry of a map, the value at `pointer` is in: the innermost.
    fn line_of(&self, value: &Value, pointer: &str) -> Option<String> {
        let mut at = pointer.to_owned();
        loop {
            if self.is_line(value, &at) {
                return Some(at);
            }
            at.truncate(at.rfind('/').filter(|cut| *cut > 0)?);
        }
    }

    /// Whether what is at `pointer` is a thing, whose own fields stay to be stated.
    fn is_thing(&self, pointer: &str) -> bool {
        pointer.is_empty() || self.rules && rules::is_row(pointer)
    }

    fn is_line(&self, value: &Value, pointer: &str) -> bool {
        if self.is_thing(pointer) {
            return false;
        }
        let Some((holder, key)) = pointer.rsplit_once('/') else {
            return false;
        };
        match value.pointer(holder) {
            Some(Value::Array(_)) => true,
            Some(Value::Object(_)) => self.field(value, holder, key).is_none(),
            _ => false,
        }
    }

    /// The schema of the object at `holder`, and of its field `key`: none where the type has no
    /// field of the name, as in a map.
    fn field(&self, value: &Value, holder: &str, key: &str) -> Option<(&'p Value, &'p Value)> {
        let object = self.object(value, holder)?;
        let key = unescape(key);
        let held = value.pointer(holder)?;
        let variant = schema::flattened_variants(self.root, object)
            .into_iter()
            .find(|variant| {
                let tag = held.get(variant.field.as_str()).and_then(Value::as_str);
                tag == Some(variant.tag.as_str())
            });
        [Some(object), variant.map(|variant| variant.schema)]
            .into_iter()
            .flatten()
            .find_map(|of| {
                let fields = schema::properties(of).into_iter();
                let mut named = fields.filter(|(name, _)| **name == key);
                named.next_back().map(|(_, field)| (of, field))
            })
    }

    fn object(&self, value: &Value, holder: &str) -> Option<&'p Value> {
        if !self.scene {
            return schema::at_pointer(self.root, self.root, value, holder);
        }
        let node = scene_graph::written_node(holder);
        let module = value.pointer(&node)?;
        schema::at_pointer(self.root, self.root, module, holder.strip_prefix(&node)?)
    }

    /// What goes for the value at `pointer` to name nothing: the value alone where it may, or its
    /// line stays without it when `empty`; else the least around it that may.
    fn cut(&self, value: &Value, pointer: &str, empty: bool) -> Cut {
        let mut at = pointer.to_owned();
        loop {
            let holder = at.rsplit_once('/').map_or("", |(holder, _)| holder);
            let key = at.rsplit_once('/').map_or("", |(_, key)| key);
            let left = if self.is_line(value, &at) {
                Some(PlaceLeft::TakenOut)
            } else {
                match self.field(value, holder, key) {
                    Some((object, field))
                        if self.needs(value.pointer(holder), (object, field), key) =>
                    {
                        let line = self.line_said_in(value, holder);
                        let stays = empty || line.is_some_and(|line| self.is_step(value, line));
                        let under = self.under.as_ref();
                        if holder.is_empty() && under.is_some_and(|under| holds(under, &at)) {
                            Some(PlaceLeft::WentBack)
                        } else {
                            (self.is_thing(holder) || stays && line.is_some())
                                .then_some(PlaceLeft::Empty)
                        }
                    }
                    _ => Some(PlaceLeft::WentBack),
                }
            };
            if let Some(left) = left {
                return Cut { pointer: at, left };
            }
            at = holder.to_owned();
        }
    }

    /// The line the object at `holder` is, or is what a row says under its one key.
    fn line_said_in<'h>(&self, value: &Value, holder: &'h str) -> Option<&'h str> {
        if self.is_line(value, holder) {
            return Some(holder);
        }
        let (row, _) = holder.rsplit_once('/')?;
        (self.is_line(value, row) && self.is_row(value, row)).then_some(row)
    }

    /// Whether the line at `pointer` is a row of a list whose rows each say what they are by
    /// their one key.
    fn is_row(&self, value: &Value, pointer: &str) -> bool {
        let list = pointer.rsplit_once('/').map_or("", |(list, _)| list);
        let Some(SchemaKind::Array(rows)) = self
            .object(value, list)
            .map(|list| schema::kind(self.root, list))
        else {
            return false;
        };
        let line = value.pointer(pointer);
        line.is_some_and(|line| schema::keyed_row(self.root, rows, line).is_some())
    }

    /// Whether `held`, of the schema `object`, can't do without its field `key`, which is of the
    /// schema `field`.
    fn needs(&self, held: Option<&Value>, (object, field): (&Value, &Value), key: &str) -> bool {
        let either: Vec<&str> = (SchemaMark::EitherOf.on(object).and_then(Value::as_array))
            .map_or_else(Vec::new, |any| {
                any.iter().filter_map(Value::as_str).collect()
            });
        let last_of_them = either.contains(&key)
            && !(either.iter().filter(|other| **other != key))
                .any(|other| held.is_some_and(|held| holds(held, &format!("/{other}"))));
        schema::required(object).contains(&key)
            || SchemaMark::Essential.is_on(field)
            || last_of_them
    }

    /// Whether the line at `pointer` says something the thing does, asks for or gives, which its
    /// designer fills in again rather than loses: any but a part a thing has one of at most.
    fn is_step(&self, value: &Value, pointer: &str) -> bool {
        let Some(line) = value.pointer(pointer) else {
            return false;
        };
        if self.scene || TypeTag::of_json(line).is_none() && !self.is_row(value, pointer) {
            return false;
        }
        let part = pointer
            .strip_prefix('/')
            .and_then(|pointer| pointer.strip_prefix(MODULES))
            .is_some_and(|rest| rest.matches('/').count() == 1);
        let rule = self
            .table
            .filter(|_| part)
            .and_then(|table| registry().module_rule(table, line));
        rule != Some(ModuleRule::AtMostOne)
    }
}

fn holds(value: &Value, pointer: &str) -> bool {
    value.pointer(pointer).is_some_and(|held| !held.is_null())
}

/// Has every file based on one of `gone` that stays state itself all it took from it, and gives
/// those files.
fn stand_alone(project: &Project, edit: &mut ContentEdit, gone: &[String]) -> Vec<String> {
    let reader = project.reader_after(edit);
    let mut followers: Vec<String> = Vec::new();
    for base in gone {
        let names = table_of(base).and_then(|table| reader.scope().files_named(table));
        let based = names.into_iter().flat_map(|names| names.based_on(base));
        followers.extend(based.map(str::to_owned));
    }
    followers.retain(|path| !gone.contains(path));
    for path in &followers {
        if let Some(alone) = reader.alone(path) {
            edit.write(fields_file(path), FileBytes::from(alone));
        }
    }
    followers
}

/// A step of a JSON pointer, its list indices ordered as numbers.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum PointerStep {
    Key(String),
    Index(usize),
}

fn steps_of(pointer: &str) -> Vec<PointerStep> {
    let steps = pointer.split('/').skip(1);
    steps
        .map(|step| match step.parse() {
            Ok(index) => PointerStep::Index(index),
            Err(_) => PointerStep::Key(unescape(step)),
        })
        .collect()
}

fn take(value: &mut Value, steps: &[PointerStep]) {
    let Some((last, inner)) = steps.split_last() else {
        return;
    };
    let mut at = value;
    for step in inner {
        let next = match step {
            PointerStep::Key(key) => at.get_mut(key.as_str()),
            PointerStep::Index(index) if at.is_array() => at.get_mut(*index),
            PointerStep::Index(index) => at.get_mut(index.to_string().as_str()),
        };
        let Some(next) = next else {
            return;
        };
        at = next;
    }
    match (at, last) {
        (Value::Object(fields), PointerStep::Key(key)) => {
            fields.shift_remove(key);
        }
        (Value::Object(fields), PointerStep::Index(index)) => {
            fields.shift_remove(&index.to_string());
        }
        (Value::Array(items), PointerStep::Index(index)) if *index < items.len() => {
            items.remove(*index);
        }
        _ => {}
    }
}

fn thing_name(project: &Project, names: &Names, path: &str) -> String {
    if let Some((table, word)) = rules::row_of(path) {
        return rules::name_of(project, table, word);
    }
    let index = project.files.index();
    match table_of(path).filter(|_| index.is_content(path)) {
        Some(_) => names
            .get(path)
            .cloned()
            .unwrap_or_else(|| title_of_file(path)),
        None => moves::file_name(path).to_owned(),
    }
}

/// The thing the file at `path` is, with its kind: *Quest Wolves at the Gate*.
pub(crate) fn place_name(project: &Project, names: &Names, path: &str) -> String {
    if path == SETTINGS_FILE {
        return "The game's settings".to_owned();
    }
    if path == RULES_FILE {
        return "The game's rules".to_owned();
    }
    if let Some(table) = registry().default_of(path) {
        let one = list_of_kind(table).map_or(table, |list| list.one);
        return format!("What every {one} starts from");
    }
    let name = thing_name(project, names, path);
    match list_of(&project.files.index(), path) {
        Some(list) => format!("{} {name}", words::capitalised(list.one)),
        None => shown_path(&name).to_owned(),
    }
}
