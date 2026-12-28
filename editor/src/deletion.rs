//! Deleting things, at once and by one rule: what named a thing goes back to its default where it
//! can, a list's line that named it is taken out, and where neither may be, its place is left
//! empty for its designer to fill. What was based on it stands alone first.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use engine::core::content::locate::unescape;
use engine::core::content::serial::TypeTag;
use engine::core::content::{
    AssetKind, BASED_ON, LoadError, RULES_FILE, SETTINGS_FILE, SchemaMark, fields_file, table_of,
};
use engine::field;
use engine::systems::area::AreaModule;
use engine::systems::area::life::{LifeRound, LifeShare};
use engine::systems::registry;
use serde_json::Value;
use ui::words;

use crate::app::Editor;
use crate::doc::ops::NodePath;
use crate::doc::{node_at, pointer_of};
use crate::does;
use crate::does::wiring::{self, Wiring};
use crate::forms::{name_of_thing, node_and_field};
use crate::lists::{list_of, list_of_kind, one_of_kind};
use crate::messages::{EditorMessage, MessageAction};
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::moves::{self, fixed_place};
use crate::names::title_of_file;
use crate::project::files::{FolderIndex, content_holding, folder_entry};
use crate::project::{
    AppliedStep, ContentEdit, EditRefusal, EditStep, EditViewpoint, FileBytes, Project,
    RefusedEdit, StatedFile, UnfitSteps, scene_kept_in,
};
use crate::rows::{is_beside, is_scene};
use crate::rules;
use crate::scene_graph;
use crate::schema::{self, SchemaKind};
use crate::usages::{ContentUsage, ContentUsages};
use crate::views::area;
use crate::views::area::life::Emptied;

/// What was deleted, or what couldn't be.
#[derive(Clone, Debug, PartialEq)]
pub struct Deletion {
    /// The files and folders picked to delete.
    paths: Vec<String>,
    /// Every content file and media file that goes with them, with what each was called.
    gone: Vec<(String, String)>,
    /// Every row of the lists that files among those keep, by its path.
    rows: Vec<String>,
    /// How many places named what went, each by itself.
    named: usize,
    /// How many steps stood once it was deleted: none where it couldn't be.
    pub(crate) applied: Option<usize>,
}

/// Deletes what is at `paths`, files and folders with all they hold, at once and as one step.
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
        editor.when_idle("Deleting", move |editor| {
            let from = editor.viewpoint();
            if let Err(refused) = attempt(editor, &paths, None, None, from) {
                refuse(editor, paths, refused);
            }
        });
    }
}

/// Deletes what `deletion` tells of again, with everything that named it naming `to` instead:
/// one step in the place of the one that deleted it.
pub fn use_another(editor: &mut Editor, deletion: &Deletion, to: &str) {
    if deletion.applied.is_some() {
        editor.undo_for_another();
    }
    let (paths, to) = (deletion.paths.clone(), to.to_owned());
    editor.when_idle("Pointing at another", move |editor| {
        let from = editor.viewpoint();
        if let Err(refused) = attempt(editor, &paths, Some(&to), None, from) {
            refuse(editor, paths, refused);
        }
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
        title: format!("Replace usages of {} with", deletion.title()),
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
        self.named > 0 && self.rows.is_empty() && self.sort().is_some()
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

    /// What it did, within a sentence: *Wolf was deleted*.
    pub(crate) fn sentence(&self) -> String {
        let were = if self.gone.len() > 1 { "were" } else { "was" };
        format!("{} {were} deleted", self.title())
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

/// A deletion the game has yet to load with.
pub(crate) struct UnseenDeletion {
    /// Which step of the history it is.
    step: u64,
    paths: Vec<String>,
    instead: Option<String>,
    lines: NamingLines,
}

/// What becomes of the lines of a list that name what goes.
enum NamingLines {
    /// They are taken out: whether there are any that could stay there empty.
    TakenOut { any: bool },
    /// They are left there empty, for what the game can't be without of what taking them out does.
    LeftEmpty(Box<EditRefusal>),
}

/// Deletes `paths`, on the frame it is asked: the load after it judges it. Where the game can't be
/// without the lines that named them, for the reason `needed` where that is known, they are left
/// there empty. Going back over it leads to `from`.
fn attempt(
    editor: &mut Editor,
    paths: &[String],
    instead: Option<&str>,
    mut needed: Option<Box<EditRefusal>>,
    from: EditViewpoint,
) -> Result<(), Refused> {
    loop {
        let names = editor.shown_names();
        let project =
            (editor.project.as_ref()).ok_or_else(|| Refused::told("no folder is open"))?;
        let DeletionPlan {
            edit,
            deletion,
            lines: any,
        } = plan_deletion(project, &names, paths, instead, needed.is_some())?;
        let lacked = project.gaps.clone();
        match editor.make(edit, from.clone()) {
            Ok(()) => {
                deleted(editor, deletion, lacked);
                let project = editor.project.as_ref();
                let step = project.and_then(|project| project.history.undo_step());
                let unseen = step.map(|step| UnseenDeletion {
                    step: step.version.step,
                    paths: paths.to_vec(),
                    instead: instead.map(str::to_owned),
                    lines: needed.map_or(NamingLines::TakenOut { any }, NamingLines::LeftEmpty),
                });
                editor.unseen_deletions.extend(unseen);
                return Ok(());
            }
            Err(refusal) if needed.is_none() && any => needed = Some(refusal),
            Err(refusal) => return Err(Refused::by(&needed.unwrap_or(refusal))),
        }
    }
}

/// Takes in that a load refused the deletion that is `step`, taken back as `refused` tells: has it
/// done with the lines it took out left there empty, where that may do, or tells why what it
/// deleted stays, back where it was asked. What was done since stands as far as it can, and what
/// can't is told of.
pub(crate) fn refused(editor: &mut Editor, refused: &RefusedEdit, step: &EditStep) {
    let undone = AppliedStep::undone(step);
    let mut unseen = editor.unseen_deletions.iter();
    let unseen = unseen.position(|unseen| unseen.step == step.version.step);
    let unseen = unseen.map(|at| editor.unseen_deletions.remove(at));
    let refusal = Box::new(refused.refusal.clone());
    let stays = match unseen {
        Some(UnseenDeletion {
            paths,
            instead,
            lines: NamingLines::TakenOut { any: true },
            ..
        }) => {
            let from = undone.viewpoint.clone();
            let again = attempt(editor, &paths, instead.as_deref(), Some(refusal), from);
            again.err().map(|because| (paths, because))
        }
        Some(UnseenDeletion { paths, lines, .. }) => {
            let because = match lines {
                NamingLines::LeftEmpty(needed) => needed,
                NamingLines::TakenOut { .. } => refusal,
            };
            Some((paths, Refused::by(&because)))
        }
        None => Some((Vec::new(), Refused::by(&refusal))),
    };
    let Some(project) = &mut editor.project else {
        return;
    };
    let UnfitSteps { went_back, lost } = project.stand_since(refused);
    for moves in refused.moves(project) {
        moves::follow(editor, &moves);
    }
    if stays.is_some() {
        editor.return_to(undone);
    }
    editor.follow_scenes();
    let unfit = [(went_back, "went back"), (lost, "can't be done again")];
    let unfit = unfit.map(|(steps, became)| {
        let what = done_in(&steps)?;
        Some(format!("{what} {became}"))
    });
    let unfit: Vec<String> = unfit.into_iter().flatten().collect();
    if !unfit.is_empty() {
        let since = format!("since the game didn't load with “{}”", step.words);
        let told = format!("{} {since}", words::join_and(&unfit));
        editor.tell_standing(told, Vec::new());
    }
    if let Some((paths, because)) = stays {
        refuse(editor, paths, because);
    }
}

/// What `steps` did, each as the history tells it, and those told alike by how many they are: none
/// where there are none.
fn done_in(steps: &[Arc<EditStep>]) -> Option<String> {
    let mut told: Vec<(&str, usize)> = Vec::new();
    for step in steps {
        match told.iter_mut().find(|(words, _)| *words == step.words) {
            Some((_, times)) => *times += 1,
            None => told.push((&step.words, 1)),
        }
    }
    let quoted = told.into_iter().map(|(words, times)| match times {
        1 => format!("“{words}”"),
        _ => format!("“{words}” ({times} times)"),
    });
    let quoted: Vec<String> = quoted.collect();
    (!quoted.is_empty()).then(|| words::join_and(&quoted))
}

/// Lets go of what is kept of the deletions the game has loaded with by now: not of one undone, which
/// is judged once it is done again.
pub(crate) fn loaded(editor: &mut Editor) {
    let project = editor.project.as_ref();
    let undone = project.map_or_else(Vec::new, |project| project.history.undone_steps());
    let yet_to = |unseen: &UnseenDeletion| {
        let mut undone = undone.iter();
        undone.any(|step| step.version.step == unseen.step)
    };
    editor.unseen_deletions.retain(yet_to);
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
        actions.push(MessageAction::ReplaceUsages);
    }
    editor.tell_message(EditorMessage {
        deletion: Some(deletion),
        ..EditorMessage::new(
            format!(
                "{title} stays. {}{}",
                by.unwrap_or_default(),
                refused.reason
            ),
            actions,
        )
    });
}

fn deleted(editor: &mut Editor, mut deletion: Deletion, lacked: Arc<[LoadError]>) {
    for (path, _) in &deletion.gone {
        editor.close_pages_of(path);
    }
    let gone = |key: &String| {
        deletion.gone.iter().any(|(path, _)| path == key)
            || (deletion.paths.iter()).any(|path| key.starts_with(&folder_entry(path)))
    };
    editor.unselect(gone);
    let project = editor.project.as_ref();
    deletion.applied = project.map(|project| project.history.applied());
    if let Some(acts) = &mut editor.unseen_acts {
        acts.deleted(deletion, lacked);
    }
}

struct DeletionPlan {
    edit: ContentEdit,
    deletion: Deletion,
    /// Whether it takes a line out of a list that could stay there empty.
    lines: bool,
}

type Names = std::collections::HashMap<String, String>;

impl Deletion {
    /// What goes with `paths`, before anything is done about what names it.
    fn of(project: &Project, names: &Names, paths: Vec<String>) -> Deletion {
        let gone = gone_with(&project.files.index(), &paths);
        let rows = gone.iter().flat_map(|path| rules::rows_of(project, path));
        let rows: Vec<String> = rows.collect();
        let every: Vec<String> = gone.iter().chain(&rows).cloned().collect();
        let named = named_from_outside(project, &project.usages_now(), &every).len();
        let called = |path: String| {
            let name = thing_name(project, names, &path);
            (path, name)
        };
        Deletion {
            gone: gone.into_iter().map(called).collect(),
            rows,
            paths,
            named,
            applied: None,
        }
    }

    fn holds(&self, path: &str) -> bool {
        self.every().any(|gone| gone == path)
    }

    /// The paths of all that goes, files and rows.
    fn every(&self) -> impl Iterator<Item = &str> {
        let files = self.gone.iter().map(|(path, _)| path.as_str());
        files.chain(self.rows.iter().map(String::as_str))
    }
}

/// The step that deletes `paths`, each place that names what goes naming `instead` where that is
/// given.
fn plan_deletion(
    project: &Project,
    names: &Names,
    paths: &[String],
    instead: Option<&str>,
    left_empty: bool,
) -> Result<DeletionPlan, Refused> {
    let deletion = Deletion::of(project, names, paths.to_vec());
    let mut edit = ContentEdit::new(format!("Delete {}", deletion.title()));
    edit.leaves_out = true;
    let gone: Vec<String> = deletion.every().map(str::to_owned).collect();
    let mut lines = false;
    let mut by_file: BTreeMap<&str, Vec<&ContentUsage>> = BTreeMap::new();
    let usages = project.usages_now();
    let usages = named_from_outside(project, &usages, &gone);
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
        }
        Some(to) => {
            let renames = gone.iter().map(|gone| (gone.clone(), to.to_owned()));
            let usages = usages.iter();
            moves::rewrite_renamed(project, &mut edit, usages, &renames.collect())
                .map_err(|reason| Refused::told(&reason))?;
        }
        None => {
            for (file, usages) in &by_file {
                let taken = without(project, (&deletion, &edit), file, usages, left_empty)?;
                lines |= taken.lines;
                edit.state(project, file, taken.stated);
            }
        }
    }
    stand_alone(project, &mut edit, &gone);
    for path in paths {
        if rules::row_of(path).is_some() {
            rules::remove(&mut edit, project, path)
                .ok_or_else(|| Refused::told("the list it is in doesn't read"))?;
            continue;
        }
        for entry in files_at(project, path) {
            edit.remove(entry);
        }
    }
    Ok(DeletionPlan {
        edit,
        deletion,
        lines,
    })
}

/// Every place outside `gone` that names one of them, but for what is based on one.
fn named_from_outside<'u>(
    project: &'u Project,
    usages: &'u ContentUsages,
    gone: &'u [String],
) -> Vec<ContentUsage> {
    let own: HashSet<String> = gone
        .iter()
        .flat_map(|path| project.files.files_of(path))
        .collect();
    gone.iter()
        .flat_map(|path| usages.outside_of(path, &project.files))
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

/// What a file holds once nothing in it names what goes, and the lines of its lists taken out for
/// naming it that could stay there empty.
struct Taken {
    stated: StatedFile,
    /// Whether a line went with it that could stay there empty.
    lines: bool,
}

fn without(
    project: &Project,
    (deletion, edit): (&Deletion, &ContentEdit),
    file: &str,
    usages: &[&ContentUsage],
    left_empty: bool,
) -> Result<Taken, Refused> {
    let needs = |reason: &str| Refused {
        by: Some(file.to_owned()),
        reason: reason.to_owned(),
    };
    let pointers = usages.iter().map(|usage| usage.pointer.as_str());
    let stated = (!is_beside(file)).then(|| edit.stated(project, file, pointers));
    let mut stated = stated
        .flatten()
        .ok_or_else(|| needs("what names it there can't be taken out by itself"))?;
    let value = &mut stated.json;
    let still_named = |usage: &&ContentUsage| {
        let named = usage.named_in(value);
        named.is_some_and(|named| deletion.holds(&named))
    };
    if !usages.iter().all(still_named) {
        return Err(needs(
            "its file changed since it was read; delete again once the game has loaded",
        ));
    }
    let reader = project.reader();
    let (in_texts, usages): (Vec<&ContentUsage>, Vec<&ContentUsage>) =
        (usages.iter().copied()).partition(|usage| usage.in_text.is_some());
    // The words stay as players read them, so a text that named what goes still reads whole.
    for usage in in_texts {
        usage.rewrite_in_text(value, |thing| {
            Some(reader.scope().read_text(&thing.written()))
        });
    }
    let shape = Shape::of(project, file);
    let mut lines = false;
    let mut cuts: BTreeSet<String> = BTreeSet::new();
    for usage in usages {
        let line = shape.line_of(value, &usage.pointer);
        let holds_more = line.is_some_and(|line| line != usage.pointer);
        let cut = shape.cut(value, &usage.pointer, left_empty && holds_more);
        lines |= cut.line && holds_more;
        cuts.insert(cut.pointer);
    }
    while let Some((list, formula)) = shape.emptied_formula(value, &cuts) {
        cuts.retain(|cut| !cut.starts_with(&format!("{list}/")));
        cuts.insert(shape.cut(value, &formula, false).pointer);
    }
    for emptied in emptied_nodes(project, file, &cuts) {
        if !emptied.counted {
            cuts.insert(emptied.pointer);
            continue;
        }
        let who = format!("{}{}/", emptied.pointer, field!(LifeRound, who));
        let (lines, others) = cuts.into_iter().partition(|cut| cut.starts_with(&who));
        let lines: BTreeSet<String> = lines;
        cuts = others;
        cuts.extend(
            lines
                .iter()
                .map(|line| format!("{line}{}", field!(LifeShare, what))),
        );
    }
    // What led to a node that goes leads on to what came after it.
    let (nodes, cuts): (BTreeSet<String>, BTreeSet<String>) =
        cuts.into_iter().partition(|cut| does::is_node(cut));
    for node in &nodes {
        let of = does::node_of(node);
        let of = of.and_then(|(thing, key)| Some((value.pointer_mut(thing)?, key)));
        if let Some((thing, key)) = of {
            if let Some(mut script) = Wiring::of(thing) {
                script.take_out(&key);
            }
            wiring::settle(thing);
        }
    }
    let (things, cuts): (BTreeSet<String>, BTreeSet<String>) =
        (cuts.into_iter()).partition(|cut| shape.scene && scene_graph::written_node(cut) == *cut);
    let cuts: BTreeSet<Vec<PointerStep>> = cuts.iter().map(|cut| steps_of(cut)).collect();
    // The last first, so that taking one out never moves another still to go.
    for cut in cuts.iter().rev() {
        take(value, cut);
    }
    for thing in things {
        if let Some(place) = value.pointer_mut(&thing) {
            *place = Value::Null;
        }
    }
    Ok(Taken { stated, lines })
}

/// The entries of the scene file `file` that nobody is left in once `taken` go: the lives and the
/// rounds of lives.
fn emptied_nodes(project: &Project, file: &str, taken: &BTreeSet<String>) -> Vec<Emptied> {
    let Some(read) = scene_kept_in(file).and_then(|bundle| area::nodes::bundle_in(project, bundle))
    else {
        return Vec::new();
    };
    let holders = taken.iter().filter_map(|entry| node_and_field(entry));
    let holders: BTreeSet<NodePath> = holders.map(|(node, _)| node).collect();
    let emptied = holders.iter().filter_map(|path| {
        let Some(AreaModule::Life(life)) = node_at(read.nodes(), path)?.as_module() else {
            return None;
        };
        let gone = |entry: &str| taken.contains(entry);
        Some(area::life::emptied(life, &pointer_of(path), &gone))
    });
    emptied.flatten().collect()
}

/// What goes from a file for want of what it named there.
struct Cut {
    pointer: String,
    /// Whether it is a whole line of a list.
    line: bool,
}

/// What a file's type says of the values it holds.
struct Shape<'p> {
    root: &'p Value,
    scene: bool,
    /// Whether it is the game's rules, each row of which is a thing.
    rules: bool,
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
        Shape {
            root,
            scene,
            rules: file == RULES_FILE,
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
            Some(Value::Object(_)) => {
                !self.is_formula(value, holder) && self.field(value, holder, key).is_none()
            }
            _ => false,
        }
    }

    /// A list of a formula that nothing is left in once `cuts` go, and the formula, which says nothing
    /// without any of it.
    fn emptied_formula(&self, value: &Value, cuts: &BTreeSet<String>) -> Option<(String, String)> {
        cuts.iter().find_map(|cut| {
            let (list, _) = cut.rsplit_once('/')?;
            let (formula, _) = list.rsplit_once('/')?;
            let held = value.pointer(list)?.as_array()?.len();
            let none_left = (0..held).all(|index| cuts.contains(&format!("{list}/{index}")));
            (none_left && self.is_formula(value, formula))
                .then(|| (list.to_owned(), formula.to_owned()))
        })
    }

    /// Whether what is at `pointer` is a word of a formula.
    fn is_formula(&self, value: &Value, pointer: &str) -> bool {
        let is_word = value.pointer(pointer).and_then(TypeTag::of_json).is_some();
        is_word
            && self
                .said_as(value, pointer)
                .is_some_and(|shape| does::holds_formula(self.root, shape))
    }

    /// The schema of what is at `pointer`, as whatever holds it describes it.
    fn said_as(&self, value: &Value, pointer: &str) -> Option<&'p Value> {
        let (holder, key) = pointer.rsplit_once('/')?;
        if let Some((_, field)) = self.field(value, holder, key) {
            return Some(field);
        }
        let holds = schema::non_null(self.root, self.said_as(value, holder)?);
        match schema::kind(self.root, holds) {
            SchemaKind::Array(rows) => Some(rows),
            SchemaKind::Map(values) => Some(values),
            _ => None,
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
            let line = self.is_line(value, &at);
            // A formula is said whole or not at all.
            let goes = line
                || !self.is_formula(value, holder)
                    && match self.field(value, holder, key) {
                        Some((object, field))
                            if self.needs(value.pointer(holder), (object, field), key) =>
                        {
                            let line = self.line_said_in(value, holder);
                            let stays = line.is_some_and(|line| empty || self.is_step(value, line));
                            // Left empty it is for its designer to state, as every value of a thing is.
                            self.is_thing(holder) || stays
                        }
                        _ => true,
                    };
            if goes {
                return Cut { pointer: at, line };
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

    /// Whether the line at `pointer` is a node of a script, or a row of a list whose rows each say
    /// what they are by their one key.
    fn is_row(&self, value: &Value, pointer: &str) -> bool {
        if does::is_node(pointer) {
            return true;
        }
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
            && !(either.iter().filter(|other| **other != key)).any(|other| {
                held.is_some_and(|held| held.get(*other).is_some_and(|held| !held.is_null()))
            });
        schema::required(object).contains(&key)
            || SchemaMark::Essential.is_on(field)
            || last_of_them
    }

    /// Whether the line at `pointer` says something the thing does, asks for or gives, which its
    /// designer fills in again rather than loses.
    fn is_step(&self, value: &Value, pointer: &str) -> bool {
        let Some(line) = value.pointer(pointer) else {
            return false;
        };
        !self.scene && (TypeTag::of_json(line).is_some() || self.is_row(value, pointer))
    }
}

/// Has every file based on one of `gone` that stays state itself all it took from it.
fn stand_alone(project: &Project, edit: &mut ContentEdit, gone: &[String]) {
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
            .unwrap_or_else(|| name_of_thing(project, path)),
        None => title_of_file(path),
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
        None => name,
    }
}
