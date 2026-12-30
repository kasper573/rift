//! What a game is made of, as the main menu has it: a few sections, each with its lists, every kind
//! of thing a game holds in exactly one of them, and the pages about the game as a whole. The list
//! panel beside the menu shows one list, or the things in the area whose page is in front, and
//! gives its room to a page about the game.

mod panel;
mod source;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use engine::core::audio::playback::SfxDef;
use engine::core::content::{
    AssetKind, ContentFile, STARTER_DIR, default_file, parent_of, table_of,
};
use engine::systems::area::prop::PropDef;
use engine::systems::messages::Messages;
use imbl::OrdSet;
use serde::{Deserialize, Serialize};
use strum::VariantArray;
use ui::glyph::{Mark, phosphor};

use crate::app::Editor;
use crate::icons::{self, KindIcon};
use crate::mentions;
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::moves::fixed_place;
use crate::naming;
use crate::project::Project;
use crate::project::files::FolderIndex;
use crate::rows;
use crate::rules;
use crate::tabs::{EditorPage, page_in_front};
use crate::tree::{TreeRow, TreeSource, TreeState};

pub(crate) use panel::{
    close_over_page, main_menu, narrow, new_by_key, new_in_open_list, show, told, tree_id,
};
pub use panel::{is_shown, press_list};
use source::{ListRows, Listing};
pub(crate) use source::{group_name, group_names, group_titles, new_name};

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    VariantArray,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EditorSection {
    #[default]
    World,
    Characters,
    Goods,
    QuestsAndScripts,
    LookAndSound,
    System,
}

impl EditorSection {
    pub fn title(self) -> &'static str {
        match self {
            EditorSection::World => "World",
            EditorSection::Characters => "Characters",
            EditorSection::Goods => "Goods",
            EditorSection::QuestsAndScripts => "Quests & scripts",
            EditorSection::LookAndSound => "Look & sound",
            EditorSection::System => "System",
        }
    }

    pub(crate) fn icon(self) -> KindIcon {
        KindIcon::plain(match self {
            EditorSection::World => phosphor::MAP_TRIFOLD,
            EditorSection::Characters => phosphor::PAW_PRINT,
            EditorSection::Goods => phosphor::SWORD,
            EditorSection::QuestsAndScripts => phosphor::SCROLL,
            EditorSection::LookAndSound => phosphor::PALETTE,
            EditorSection::System => phosphor::GEAR_SIX,
        })
    }

    pub fn lists(self) -> impl Iterator<Item = &'static EditorList> {
        LISTS.iter().filter(move |list| list.section == self)
    }
}

/// A list of a section: what it is called, what one of its things is, and what it holds.
#[derive(Debug, PartialEq)]
pub struct EditorList {
    pub section: EditorSection,
    pub title: &'static str,
    pub one: &'static str,
    pub holds: ListedThings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedThings {
    Kind(&'static str),
    /// Files of a sort that content names, whether or not any does.
    Media(AssetKind),
    /// Notes, and the files the game never reads.
    Notes,
    /// A page about the game as a whole, which opens at once, with no list beside it.
    Page(GamePage),
    /// The tables of the game's rules.
    Rules,
    /// What every thing of a kind starts from, a file for each kind that has one.
    Defaults,
}

/// A page about the game as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePage {
    Settings,
    Interface,
    Controls,
    Text,
}

impl GamePage {
    /// The page itself: none for the text of a game that has no messages.
    fn page(self, project: &Project) -> Option<EditorPage> {
        Some(match self {
            GamePage::Settings => EditorPage::Game,
            GamePage::Interface => EditorPage::Interface,
            GamePage::Controls => EditorPage::Controls,
            GamePage::Text => {
                let messages = project.files.paths_of(Messages::TABLE);
                return EditorPage::of_file(&project.files, messages.first()?);
            }
        })
    }
}

const fn list(
    section: EditorSection,
    title: &'static str,
    one: &'static str,
    holds: ListedThings,
) -> EditorList {
    EditorList {
        section,
        title,
        one,
        holds,
    }
}

/// Everything the main menu leads to, each section's in the order it shows them.
#[rustfmt::skip]
pub const LISTS: &[EditorList] = {
    use EditorSection::*;
    use ListedThings::*;
    &[
        list(World, "Areas", "area", Kind("area")),
        list(World, "Terrain", "terrain", Kind("terrain")),
        list(World, "Liquids", "liquid", Kind("liquid")),
        list(World, "Weather", "weather", Kind("weather")),
        list(World, "Walls", "wall", Kind("wall")),
        list(World, "Floors", "floor", Kind("floor")),
        list(World, "Ways", "way", Kind("way")),
        list(World, "Buildings", "building", Kind("building")),
        list(World, "Props", "prop", Kind("prop")),
        list(World, "Materials", "material", Kind("material")),
        list(World, "Saved groups", "saved group", Kind("group")),

        list(Characters, "Creatures", "creature", Kind("npc")),
        list(Characters, "Bodies", "body", Kind("body")),
        list(Characters, "Classes", "class", Kind("class")),
        list(Characters, "Skills", "skill", Kind("skill")),
        list(Characters, "Statuses", "status", Kind("status_effect")),

        list(Goods, "Items", "item", Kind("item")),
        list(Goods, "Shops", "shop", Kind("shop")),
        list(Goods, "Recipe books", "recipe book", Kind("recipe_book")),

        list(QuestsAndScripts, "Quests", "quest", Kind("quest")),
        list(QuestsAndScripts, "Memories", "memory list", Kind("memory_list")),
        list(QuestsAndScripts, "Routines", "routine", Kind("routine")),
        list(QuestsAndScripts, "Commands", "command", Kind("command")),

        list(LookAndSound, "Effects", "effect", Kind("effect")),
        list(LookAndSound, "Shaders", "shader", Kind("shader")),
        list(LookAndSound, "Sounds", "sound", Kind("sound")),
        list(LookAndSound, "Pictures", "picture", Media(AssetKind::Image)),
        list(LookAndSound, "Model files", "model file", Media(AssetKind::Model)),
        list(LookAndSound, "Sound files", "sound file", Media(AssetKind::Audio)),

        list(System, "Settings", "page", Page(GamePage::Settings)),
        list(System, "Interface", "page", Page(GamePage::Interface)),
        list(System, "Controls", "page", Page(GamePage::Controls)),
        list(System, "Text", "page", Page(GamePage::Text)),
        list(System, "Rules", "table", Rules),
        list(System, "Defaults", "default", Defaults),
        list(System, "Test characters", "test character", Kind("test_character")),
        list(System, "Notes and other files", "note", Notes),
    ]
};

const TEXT_KINDS: &[&str] = &[Messages::TABLE];

impl EditorList {
    pub fn kinds(&self) -> &[&'static str] {
        match &self.holds {
            ListedThings::Kind(table) => std::slice::from_ref(table),
            ListedThings::Page(GamePage::Text) => TEXT_KINDS,
            ListedThings::Rules => &rules::TABLES,
            ListedThings::Media(_)
            | ListedThings::Notes
            | ListedThings::Page(_)
            | ListedThings::Defaults => &[],
        }
    }

    /// The word the list goes by where a tree is named: its kind.
    pub fn name(&self) -> &'static str {
        match self.holds {
            ListedThings::Kind(table) => table,
            ListedThings::Media(AssetKind::Image) => "picture",
            ListedThings::Media(AssetKind::Audio) => "sound_file",
            ListedThings::Media(AssetKind::Model) => "model_file",
            ListedThings::Notes => "note",
            ListedThings::Page(_) => "page",
            ListedThings::Rules => "rule",
            ListedThings::Defaults => "default",
        }
    }

    pub(crate) fn icon(&self) -> KindIcon {
        match self.holds {
            ListedThings::Kind(table) => icons::of_table(table),
            ListedThings::Media(kind) => icons::of_media_kind(kind),
            ListedThings::Notes => icons::NOTE,
            ListedThings::Page(_) => Mark::Settings.into(),
            ListedThings::Rules => icons::TABLE,
            ListedThings::Defaults => Mark::File.into(),
        }
    }

    /// Whether what it holds is neither added to nor taken from, moved or renamed.
    pub(crate) fn is_fixed(&self) -> bool {
        matches!(
            self.holds,
            ListedThings::Page(_) | ListedThings::Rules | ListedThings::Defaults
        )
    }

    /// The page it is, where it is one rather than a list of things.
    pub(crate) fn page(&self) -> Option<GamePage> {
        match self.holds {
            ListedThings::Page(page) => Some(page),
            _ => None,
        }
    }

    /// Whether *New* makes one.
    pub(crate) fn makes_new(&self) -> bool {
        !self.is_fixed()
    }

    pub fn holds(&self, index: &FolderIndex, path: &str) -> bool {
        match self.holds {
            ListedThings::Kind(table) => {
                table_of(path) == Some(table) && index.is_content(path)
                    || table == SfxDef::TABLE && index.is_letters(path)
            }
            ListedThings::Media(kind) => {
                index.media.contains(path) && AssetKind::of(path) == Some(kind)
            }
            ListedThings::Notes => {
                index.notes.contains(path)
                    || index.other.contains(path)
                    || index.unknown.contains(path)
            }
            ListedThings::Page(_) | ListedThings::Rules => false,
            ListedThings::Defaults => defaults(index).any(|default| default == path),
        }
    }

    /// The rows of everything the list holds: each by its path, a page about the game by its own
    /// name.
    pub(crate) fn rows(&self, index: &FolderIndex) -> Vec<String> {
        self.paths(index).map(Cow::into_owned).collect()
    }

    /// What [`EditorList::rows`] gives, one after another.
    fn paths<'i>(&'i self, index: &'i FolderIndex) -> Box<dyn Iterator<Item = Cow<'i, str>> + 'i> {
        let held = |paths: &'i OrdSet<String>| paths.iter().map(|path| Cow::from(path.as_str()));
        match self.holds {
            ListedThings::Kind(SfxDef::TABLE) => Box::new(
                (index.paths_of(SfxDef::TABLE))
                    .chain(index.letters())
                    .map(Cow::from),
            ),
            ListedThings::Kind(table) => Box::new(index.paths_of(table).map(Cow::from)),
            ListedThings::Media(kind) => {
                Box::new(held(&index.media).filter(move |path| AssetKind::of(path) == Some(kind)))
            }
            ListedThings::Notes => Box::new(
                held(&index.notes)
                    .chain(held(&index.other))
                    .chain(held(&index.unknown)),
            ),
            ListedThings::Rules => Box::new(rules::TABLES.into_iter().map(Cow::from)),
            ListedThings::Page(_) => Box::new(std::iter::empty()),
            ListedThings::Defaults => Box::new(defaults(index).map(Cow::from)),
        }
    }

    pub fn count(&self, index: &FolderIndex) -> usize {
        match self.holds {
            ListedThings::Kind(table) => {
                let letters = match table {
                    SfxDef::TABLE => index.letters().len(),
                    _ => 0,
                };
                index.content.get(table).map_or(0, |paths| paths.len()) + letters
            }
            ListedThings::Media(kind) => index.media_count(kind),
            ListedThings::Notes => index.notes.len() + index.other.len() + index.unknown.len(),
            ListedThings::Page(_) => 0,
            ListedThings::Rules => rules::TABLES.len(),
            ListedThings::Defaults => defaults(index).count(),
        }
    }
}

/// The default file of each kind that has one and a list of its own, in the order of the lists.
fn defaults(index: &FolderIndex) -> impl Iterator<Item = String> + '_ {
    let kinds = LISTS.iter().filter_map(|list| match list.holds {
        ListedThings::Kind(table) => Some(default_file(table)),
        _ => None,
    });
    kinds.filter(|file| index.defaults.contains(file))
}

pub fn list_of(index: &FolderIndex, path: &str) -> Option<&'static EditorList> {
    LISTS.iter().find(|list| list.holds(index, path))
}

/// The list that goes by `name`.
pub(crate) fn list_named(name: &str) -> Option<&'static EditorList> {
    LISTS.iter().find(|list| list.name() == name)
}

/// The list the things of `table` stand in: for rows, that of the files that keep them.
pub fn list_of_kind(table: &str) -> Option<&'static EditorList> {
    let table = rules::kept_by(table).unwrap_or(table);
    LISTS.iter().find(|list| list.kinds().contains(&table))
}

/// The word for one thing of the kind `table`: a row of the rules has one of its own, though a page
/// lists it.
pub(crate) fn one_of_kind(table: &str) -> String {
    match list_of_kind(table) {
        Some(list) if !rules::lists(table) => list.one.to_owned(),
        _ => rules::one(table),
    }
}

/// What the list panel shows and how each list was left.
#[derive(Default)]
pub struct ListPanel {
    /// The list last picked, by its title.
    open: Option<&'static str>,
    /// Whether the panel is folded away beside the page.
    folded: bool,
    /// Whether the panel stands open over the page, in a window too narrow for both.
    over_page: bool,
    /// What the page in front has stand where the list does.
    beside: BesidePage,
    pub filter: String,
    pub only_unused: bool,
    pub only_with_problems: bool,
    lists: HashMap<&'static str, ListState>,
    /// What was copied, which pasting copies into a group.
    copied: Vec<String>,
    /// Why the name typed last over a row's can't be, as the line says it while the row is renamed.
    refused: Option<String>,
}

/// What stands in the list panel for the page in front.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum BesidePage {
    /// The open list.
    #[default]
    List,
    /// The things in the area or the saved group in front.
    Scene,
    /// Nothing: the page has the room to itself.
    Nothing(&'static EditorList),
}

struct ListState {
    tree: TreeState<Arc<str>>,
    folded: BTreeSet<String>,
    /// Folders made in the list to group things in, listed while they hold nothing yet.
    made_groups: BTreeSet<String>,
    listing: Arc<Mutex<Option<Listing>>>,
}

impl Default for ListState {
    /// What every game starts with stands folded until it is asked for.
    fn default() -> ListState {
        ListState {
            tree: TreeState::default(),
            folded: BTreeSet::from([STARTER_DIR.to_owned()]),
            made_groups: BTreeSet::new(),
            listing: Arc::default(),
        }
    }
}

impl ListPanel {
    /// Whether the panel shows the things in the area in front.
    pub fn shows_scene(&self) -> bool {
        self.beside == BesidePage::Scene
    }

    pub fn marked(&self, list: &EditorList) -> &[String] {
        self.lists
            .get(list.title)
            .map_or(&[], |state| state.tree.selected())
    }

    fn state(&mut self, list: &EditorList) -> &mut ListState {
        self.lists.entry(list.title).or_default()
    }
}

/// The list the panel shows, or would once it shows a list again.
pub fn open_list(editor: &Editor) -> &'static EditorList {
    let open = editor.lists.open;
    (LISTS.iter())
        .find(|list| Some(list.title) == open)
        .unwrap_or(&LISTS[0])
}

/// What of the main menu is open: the page about the game in front, else the list the panel shows,
/// or the one the area or the saved group in front stands in.
pub fn open_entry(editor: &Editor) -> &'static EditorList {
    match editor.lists.beside {
        BesidePage::List => open_list(editor),
        BesidePage::Nothing(page) => page,
        BesidePage::Scene => scene_list(editor).unwrap_or_else(|| open_list(editor)),
    }
}

/// The list the area or the saved group in front stands in.
fn scene_list(editor: &Editor) -> Option<&'static EditorList> {
    let page = page_in_front(editor)?;
    table_of(page.scene()?).and_then(list_of_kind)
}

/// Shows `list` in the panel, which opens for it, or the page it is.
pub fn show_list(editor: &mut Editor, list: &'static EditorList) {
    if let Some(page) = list.page() {
        let page = (editor.project.as_ref()).and_then(|project| page.page(project));
        if let Some(page) = page {
            editor.open_page(page);
        }
        return;
    }
    editor.leave_whole_script();
    let before = open_list(editor);
    let panel = &mut editor.lists;
    panel.beside = BesidePage::List;
    panel.folded = false;
    panel.over_page = true;
    if before != list {
        panel.filter.clear();
        panel.only_unused = false;
        panel.only_with_problems = false;
    }
    panel.open = Some(list.title);
}

/// Makes one more thing of `list`, which the panel shows, as its *New* does.
pub(crate) fn make_new(editor: &mut Editor, list: &'static EditorList) {
    show_list(editor, list);
    new_in_open_list(editor);
}

/// Has the panel follow the page that came to the front: an area's things stand where the list
/// does, a page about the game has the room to itself, and what any other is about is marked in its
/// list.
pub(crate) fn follow_page(editor: &mut Editor) {
    let page = page_in_front(editor);
    editor.lists.beside = BesidePage::List;
    let (Some(page), Some(project)) = (page, &editor.project) else {
        return;
    };
    let itself = (LISTS.iter())
        .find(|list| (list.page()).is_some_and(|own| own.page(project).as_ref() == Some(&page)));
    if let Some(itself) = itself {
        editor.lists.beside = BesidePage::Nothing(itself);
        editor.lists.over_page = false;
        return;
    }
    if page.scene().is_some() {
        editor.lists.beside = BesidePage::Scene;
    }
    let files = page.files();
    let list = files
        .first()
        .and_then(|first| list_of(&project.files.index(), first));
    if let Some(list) = list
        && !files
            .iter()
            .all(|path| editor.lists.marked(list).contains(path))
    {
        editor.lists.state(list).tree.show(&files);
    }
}

/// Has the panel begin at the list that holds what the page in front is about.
pub(crate) fn open_at_page(editor: &mut Editor) {
    let page = page_in_front(editor).and_then(|page| page.file());
    let Some((path, project)) = page.zip(editor.project.as_ref()) else {
        return;
    };
    if let Some(list) = list_of(&project.files.index(), &path) {
        editor.lists.open = Some(list.title);
    }
}

/// Opens the list the file at `path` stands in, or for a folder the list of what the page in
/// front is about, and marks it there.
pub fn reveal(editor: &mut Editor, path: &str) {
    let listed = editor.project.as_ref().and_then(|project| {
        let index = project.files.index();
        list_of(&index, path).or_else(|| {
            let front = page_in_front(editor)?.file()?;
            list_of(&index, &front).filter(|_| index.folders.contains(path))
        })
    });
    let list = listed
        .or_else(|| table_of(path).and_then(list_of_kind))
        .unwrap_or_else(|| open_list(editor));
    show_list(editor, list);
    editor.lists.filter.clear();
    editor.lists.only_unused = false;
    editor.lists.only_with_problems = false;
    editor.lists.state(list).tree.reveal(path);
}

/// What the group `folder` is called in the open list.
pub(crate) fn group_in_open_list(editor: &Editor, folder: &str) -> String {
    let index = editor.project.as_ref().map(|project| project.files.index());
    index.map_or_default(|index| group_name(&index, open_list(editor), folder))
}

/// Marks what stands at `paths` in their list and brings it in sight, as what was just moved
/// there.
pub(crate) fn show_moved(editor: &mut Editor, paths: &[String]) {
    let Some(index) = editor.project.as_ref().map(|project| project.files.index()) else {
        return;
    };
    let open = open_list(editor);
    let list = paths
        .iter()
        .find_map(|path| list_of(&index, path))
        .unwrap_or(open);
    editor.lists.state(list).tree.reveal_all(paths);
}

/// Reveals `path` with its name in an edit box, ready to type over.
pub fn begin_rename(editor: &mut Editor, path: &str) {
    let named = mentions::typed_name(editor, path);
    reveal(editor, path);
    let list = open_list(editor);
    editor.lists.state(list).tree.begin_rename(path, &named);
}

/// What is having its name typed over in the open list.
pub fn renaming(editor: &Editor) -> Option<&str> {
    let state = editor.lists.lists.get(open_list(editor).title)?;
    state.tree.renaming()
}

/// Asks which group of their kind the files at `paths` go to; a name typed that no group has makes
/// one.
pub(crate) fn move_to_dialog(editor: &mut Editor, paths: Vec<String>) {
    let title = match paths.as_slice() {
        [one] => format!("Move {} to a group", editor.name_of(one)),
        many => format!("Move {} files to a group", many.len()),
    };
    let Some(project) = &editor.project else {
        return;
    };
    let fixed = paths
        .iter()
        .find_map(|path| fixed_place(path).map(|reason| (path, reason)));
    if let Some((path, reason)) = fixed {
        let name = editor.name_of(path);
        editor.warn(format!("{name} stays: {reason}"));
        return;
    }
    let index = project.files.index();
    let list = (paths.iter())
        .find_map(|path| list_of(&index, path))
        .unwrap_or_else(|| open_list(editor));
    let (mut options, above) = {
        let rows = ListRows::new(project, &editor.lists, list);
        let groups: Vec<String> = rows.groups().into_iter().collect();
        (groups, rows.folder_above_groups())
    };
    let inside = |folder: &String| {
        (paths.iter()).any(|path| folder == path || folder.starts_with(&format!("{path}/")))
    };
    options.retain(|folder| !inside(folder) && !rows::is_starters_folder(folder));
    editor.dialogs.push(ModalDialog::PickRow(PickRowDialog {
        title,
        table: String::new(),
        search: String::new(),
        picked: None,
        options,
        then: PickRowThen::MoveInto { paths, above },
    }));
}

/// Makes a thing of `table`: its page opens with its name still to be typed.
pub fn new_file(editor: &mut Editor, table: &str) {
    naming::begin_new(editor, table);
}

/// The list the files called `names` come to stand in: the props' where any is a model, else the
/// first's. None for files of no kind, as a folder or an archive is.
fn list_joined(names: &[String]) -> Option<&'static EditorList> {
    if names.iter().any(|name| is_model_name(name)) {
        return list_of_kind(PropDef::TABLE);
    }
    let name = names.first()?;
    let holding = |kind: AssetKind| {
        let ext = extension_of(name);
        kind.extensions().contains(&ext.as_str())
    };
    if holding(AssetKind::Audio) {
        return list_of_kind(SfxDef::TABLE);
    }
    if holding(AssetKind::Image) {
        let pictures = ListedThings::Media(AssetKind::Image);
        return LISTS.iter().find(|list| list.holds == pictures);
    }
    list_of_kind(table_of(name)?)
}

/// Whether the names of the files say which list they come to stand in.
pub(crate) fn is_of_a_kind(names: &[String]) -> bool {
    list_joined(names).is_some()
}

/// Whether a file called `name` is a model, or would be if it could be read.
pub(crate) fn is_model_name(name: &str) -> bool {
    matches!(extension_of(name).as_str(), "glb" | "gltf" | "fbx")
}

fn extension_of(name: &str) -> String {
    let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_lowercase());
    ext.unwrap_or_default()
}

/// The folder the files called `names` land in where nobody says which: the one most things of
/// their kind lie in, and the top of the game for files of no kind.
pub(crate) fn folder_joined(editor: &Editor, names: &[String]) -> String {
    let list = list_joined(names).zip(editor.project.as_ref());
    list.map_or_else(String::new, |(list, project)| home_in(project, list))
}

/// What the group `folder` is called in the list the files called `names` come to stand in.
pub(crate) fn group_joined(editor: &Editor, names: &[String], folder: &str) -> String {
    let list = list_joined(names).unwrap_or_else(|| open_list(editor));
    let index = editor.project.as_ref().map(|project| project.files.index());
    index.map_or_default(|index| group_name(&index, list, folder))
}

/// The folder most things of `list` lie in. A media file nothing uses is no thing of the game yet,
/// and a set of them brought in to pick from may outnumber all that are.
fn home_in(project: &Project, list: &EditorList) -> String {
    let index = project.files.index();
    if let ListedThings::Kind(table) = list.holds {
        return rows::home_of(&index, table);
    }
    let rows = list.rows(&index);
    let used: Vec<String> = (rows.iter())
        .filter(|path| !project.unused.has_asset(path))
        .cloned()
        .collect();
    let folder = rows::fullest_folder(used).or_else(|| rows::fullest_folder(rows));
    folder.unwrap_or_default()
}

/// The folder files brought into the open list land in: the group marked, or the one of what is
/// marked, or the one most of the list's things lie in.
pub fn current_folder(editor: &Editor) -> String {
    folder_of_list(editor, open_list(editor))
}

pub(crate) fn folder_of_list(editor: &Editor, list: &EditorList) -> String {
    let Some(project) = &editor.project else {
        return String::new();
    };
    let index = project.files.index();
    match editor.lists.marked(list).first() {
        Some(path) if list.holds(&index, path) => return parent_of(path).to_owned(),
        Some(path) if index.folders.contains(path) => return path.clone(),
        _ => {}
    }
    if list.is_fixed() {
        return String::new();
    }
    home_in(project, list)
}

fn page_of(project: &Project, list: &EditorList, id: &str) -> Option<EditorPage> {
    if list.holds == ListedThings::Rules {
        return Some(EditorPage::Spreadsheet {
            table: id.to_owned(),
        });
    }
    EditorPage::of_file(&project.files, id)
}

/// The rows the open list shows inside `group`, "" for its groups and what stands in none, with
/// the filter applied.
pub fn listed(editor: &mut Editor, group: &str) -> Vec<(String, TreeRow)> {
    let list = open_list(editor);
    let Editor { project, lists, .. } = editor;
    let Some(project) = project.as_ref() else {
        return Vec::new();
    };
    lists.state(list);
    let rows = ListRows::new(project, lists, list);
    rows.children(group)
        .into_iter()
        .map(|id| {
            let row = rows.row(&id);
            (id.to_string(), row)
        })
        .collect()
}
