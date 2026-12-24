//! The lists of what a game is made of: seven sections, each with its lists, every kind of thing
//! a game holds in exactly one of them. The list panel shows one, or the things in the area whose
//! page is in front.

mod panel;
mod source;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use engine::core::audio::playback::SfxDef;
use engine::core::content::{
    AssetKind, ContentFile, STARTER_DIR, default_file, parent_of, table_of,
};
use engine::systems::area::prop::PropDef;
use engine::systems::messages::Messages;
use serde::{Deserialize, Serialize};
use strum::VariantArray;
use ui::glyph::{Mark, phosphor};

use crate::app::Editor;
use crate::icons::{self, KindIcon};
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
    close_over_page, narrow, new_by_key, new_in_open_list, rail, show, told, tree_id,
};
pub use panel::{is_shown, press_section};
use source::{ListRows, Listing};
pub(crate) use source::{group_name, group_titles, new_name};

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
    Creatures,
    Items,
    Abilities,
    Story,
    LookAndSound,
    Game,
}

impl EditorSection {
    pub fn title(self) -> &'static str {
        match self {
            EditorSection::World => "World",
            EditorSection::Creatures => "Creatures",
            EditorSection::Items => "Items",
            EditorSection::Abilities => "Abilities",
            EditorSection::Story => "Story",
            EditorSection::LookAndSound => "Look & sound",
            EditorSection::Game => "Game",
        }
    }

    pub(crate) fn icon(self) -> KindIcon {
        KindIcon::plain(match self {
            EditorSection::World => phosphor::MAP_TRIFOLD,
            EditorSection::Creatures => phosphor::PAW_PRINT,
            EditorSection::Items => phosphor::SWORD,
            EditorSection::Abilities => phosphor::LIGHTNING,
            EditorSection::Story => phosphor::SCROLL,
            EditorSection::LookAndSound => phosphor::PALETTE,
            EditorSection::Game => phosphor::GEAR_SIX,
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
    /// What its things are, said while there are none.
    pub about: &'static str,
    pub holds: ListedThings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedThings {
    Kind(&'static str),
    /// Files of a sort that content names, whether or not any does.
    Media(AssetKind),
    /// Notes, and the files the game never reads.
    Notes,
    /// The pages about the game as a whole.
    Pages,
    /// The tables of the game's rules.
    Rules,
    /// What every thing of a kind starts from, a file for each kind that has one.
    Defaults,
}

const fn list(
    section: EditorSection,
    title: &'static str,
    one: &'static str,
    holds: ListedThings,
    about: &'static str,
) -> EditorList {
    EditorList {
        section,
        title,
        one,
        about,
        holds,
    }
}

/// Every list of the editor, each section's in the order its dropdown offers them.
#[rustfmt::skip]
pub const LISTS: &[EditorList] = {
    use EditorSection::*;
    use ListedThings::*;
    &[
        list(World, "Areas", "area", Kind("area"), "An area is a place players walk in."),
        list(World, "Terrain", "terrain", Kind("terrain"), "A terrain is what the ground is painted with."),
        list(World, "Liquids", "liquid", Kind("liquid"), "A liquid lies in a lake or runs in a river."),
        list(World, "Weather", "weather", Kind("weather"), "A weather is what an area's sky turns through."),
        list(World, "Walls", "wall", Kind("wall"), "A wall stands between two places."),
        list(World, "Floors", "floor", Kind("floor"), "A floor is laid over the ground or in a building."),
        list(World, "Ways", "way", Kind("way"), "A way is a road or a path over the ground."),
        list(World, "Buildings", "building", Kind("building"), "A building is walls, floors, a roof and a door drawn as one."),
        list(World, "Props", "prop", Kind("prop"), "A prop is a thing that stands in the world."),
        list(World, "Materials", "material", Kind("material"), "A material is what a prop's surface is drawn with."),
        list(World, "Saved groups", "saved group", Kind("group"), "A saved group is a piece of an area to place again elsewhere."),

        list(Creatures, "Creatures and people", "creature", Kind("npc"), "A creature is anyone who lives in the world, a villager or a wolf."),
        list(Creatures, "Bodies", "body", Kind("body"), "A body is what a creature, a player or a mount looks like and how it moves."),

        list(Items, "Items", "item", Kind("item"), "An item is a thing a player carries, wears or uses."),

        list(Abilities, "Skills", "skill", Kind("skill"), "A skill is something a player or a creature can do."),
        list(Abilities, "Statuses", "status", Kind("status_effect"), "A status is a state someone carries for a while, such as poison."),
        list(Abilities, "Classes", "class", Kind("class"), "A class is what a player grows in: its levels and its skills."),

        list(Story, "Quests", "quest", Kind("quest"), "A quest asks a player for something and rewards it."),
        list(Story, "Shops", "shop", Kind("shop"), "A shop is what somebody sells and buys."),
        list(Story, "Recipe books", "recipe book", Kind("recipe_book"), "A recipe book is what can be made in one place."),
        list(Story, "Routines", "routine", Kind("routine"), "A routine is a list of steps several things share."),
        list(Story, "Commands", "command", Kind("command"), "A command is a word a player types to make something happen."),

        list(LookAndSound, "Effects", "effect", Kind("effect"), "An effect is light, smoke or sparks played on something."),
        list(LookAndSound, "Shaders", "shader", Kind("shader"), "A shader is how a layer of an effect is drawn."),
        list(LookAndSound, "Sounds", "sound", Kind("sound"), "A sound is what is heard when something happens."),
        list(LookAndSound, "Pictures", "picture", Media(AssetKind::Image), "A picture is an icon, an art or a texture other things show."),
        list(LookAndSound, "Model files", "model file", Media(AssetKind::Model), "A model file is a shape made in a 3D program."),
        list(LookAndSound, "Sound files", "sound file", Media(AssetKind::Audio), "A sound file is a recording sounds are made from."),

        list(Game, "Pages", "page", Pages, "Here are the pages about the game as a whole."),
        list(Game, "Rules", "table", Rules, "Here are the small tables the game is ruled by."),
        list(Game, "Defaults", "default", Defaults, "A default is what every thing of a kind starts from."),
        list(Game, "Test characters", "test character", Kind("test_character"), "A test character is who you play as to try the game."),
        list(Game, "Notes and other files", "note", Notes, "A note is written for whoever makes the game."),
    ]
};

/// The pages about the game as a whole, each by its row in their list.
const PAGES: [(&str, &str); 4] = [
    ("settings", "Settings"),
    ("interface", "Interface"),
    ("controls", "Controls"),
    ("text", "Text"),
];

const PAGE_KINDS: &[&str] = &[Messages::TABLE];

impl EditorList {
    pub fn kinds(&self) -> &[&'static str] {
        match &self.holds {
            ListedThings::Kind(table) => std::slice::from_ref(table),
            ListedThings::Pages => PAGE_KINDS,
            ListedThings::Rules => &rules::TABLES,
            ListedThings::Media(_) | ListedThings::Notes | ListedThings::Defaults => &[],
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
            ListedThings::Pages => "page",
            ListedThings::Rules => "rule",
            ListedThings::Defaults => "default",
        }
    }

    pub(crate) fn icon(&self) -> KindIcon {
        match self.holds {
            ListedThings::Kind(table) => icons::of_table(table),
            ListedThings::Media(kind) => icons::of_media_kind(kind),
            ListedThings::Notes => icons::NOTE,
            ListedThings::Pages => Mark::Settings.into(),
            ListedThings::Rules => icons::TABLE,
            ListedThings::Defaults => Mark::File.into(),
        }
    }

    /// Whether what it holds is neither added to nor taken from, moved or renamed.
    pub(crate) fn is_fixed(&self) -> bool {
        matches!(
            self.holds,
            ListedThings::Pages | ListedThings::Rules | ListedThings::Defaults
        )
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
            ListedThings::Pages | ListedThings::Rules => false,
            ListedThings::Defaults => defaults(index).any(|default| default == path),
        }
    }

    /// The rows of everything the list holds: each by its path, a page about the game by its own
    /// name.
    pub(crate) fn rows(&self, index: &FolderIndex) -> Vec<String> {
        match self.holds {
            ListedThings::Kind(SfxDef::TABLE) => (index.paths_of(SfxDef::TABLE))
                .chain(index.letters())
                .map(str::to_owned)
                .collect(),
            ListedThings::Kind(table) => index.paths_of(table).map(str::to_owned).collect(),
            ListedThings::Media(kind) => index
                .media
                .iter()
                .filter(|path| AssetKind::of(path) == Some(kind))
                .cloned()
                .collect(),
            ListedThings::Notes => (index.notes.iter())
                .chain(&index.other)
                .chain(&index.unknown)
                .cloned()
                .collect(),
            ListedThings::Rules => rules::TABLES.map(str::to_owned).to_vec(),
            ListedThings::Pages => PAGES.iter().map(|(id, _)| (*id).to_owned()).collect(),
            ListedThings::Defaults => defaults(index).collect(),
        }
    }

    pub fn count(&self, index: &FolderIndex) -> usize {
        match self.holds {
            ListedThings::Kind(table) => {
                let letters = match table {
                    SfxDef::TABLE => index.letters().count(),
                    _ => 0,
                };
                index.content.get(table).map_or(0, |paths| paths.len()) + letters
            }
            ListedThings::Media(kind) => (index.media.iter())
                .filter(|path| AssetKind::of(path) == Some(kind))
                .count(),
            ListedThings::Notes => index.notes.len() + index.other.len() + index.unknown.len(),
            ListedThings::Pages => PAGES.len(),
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

pub fn list_of_kind(table: &str) -> Option<&'static EditorList> {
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
    section: EditorSection,
    /// Whether the panel is folded away beside the page.
    folded: bool,
    /// Whether the panel stands open over the page, in a window too narrow for both.
    over_page: bool,
    /// Whether the things in the area in front stand where the list does.
    scene: bool,
    pub filter: String,
    pub only_unused: bool,
    pub only_lacking: bool,
    /// The list last open in each section, by its title.
    last_open: HashMap<EditorSection, &'static str>,
    lists: HashMap<&'static str, ListState>,
    /// What was copied, which pasting copies into a group.
    copied: Vec<String>,
    /// Why the name typed last over a row's can't be, as the line says it while the row is renamed.
    refused: Option<String>,
}

struct ListState {
    tree: TreeState,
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
        self.scene
    }

    /// The section lit on the rail: an area's things are the world's.
    pub fn section(&self) -> EditorSection {
        if self.scene {
            EditorSection::World
        } else {
            self.section
        }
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
    list_open_in(editor, editor.lists.section)
}

/// The list of `section` last open, its first until one was.
fn list_open_in(editor: &Editor, section: EditorSection) -> &'static EditorList {
    let last = editor.lists.last_open.get(&section);
    section
        .lists()
        .find(|list| Some(&list.title) == last)
        .or_else(|| section.lists().next())
        .unwrap_or(&LISTS[0])
}

/// Shows `list` in the panel, which opens for it.
pub fn show_list(editor: &mut Editor, list: &'static EditorList) {
    let before = open_list(editor);
    let panel = &mut editor.lists;
    panel.scene = false;
    panel.folded = false;
    panel.over_page = true;
    panel.section = list.section;
    if before != list {
        panel.filter.clear();
        panel.only_unused = false;
        panel.only_lacking = false;
    }
    panel.last_open.insert(list.section, list.title);
}

/// Makes one more thing of `list`, which the panel shows, as its *New* does.
pub(crate) fn make_new(editor: &mut Editor, list: &'static EditorList) {
    show_list(editor, list);
    new_in_open_list(editor);
}

pub fn show_section(editor: &mut Editor, section: EditorSection) {
    show_list(editor, list_open_in(editor, section));
}

/// Shows the things in the area in front where the list stands, when an area is.
pub fn show_scene(editor: &mut Editor) {
    if page_in_front(editor).is_some_and(|page| page.scene().is_some()) {
        editor.lists.scene = true;
        editor.lists.folded = false;
    }
}

/// Has the panel follow the page that came to the front: an area's things stand where the list
/// does, and what the page is about is marked in its list.
pub(crate) fn follow_page(editor: &mut Editor) {
    let page = page_in_front(editor);
    editor.lists.scene = page.as_ref().is_some_and(|page| page.scene().is_some());
    let (Some(page), Some(project)) = (page, &editor.project) else {
        return;
    };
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
        editor.lists.section = list.section;
        editor.lists.last_open.insert(list.section, list.title);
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
    editor.lists.only_lacking = false;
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
    let named = editor.name_of(path);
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
        let rows = ListRows::new(project, &editor.lists, list, Default::default());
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
    if list.holds != ListedThings::Pages {
        return EditorPage::of_file(&project.files, id);
    }
    match id {
        "settings" => Some(EditorPage::Game),
        "interface" => Some(EditorPage::Interface),
        "controls" => Some(EditorPage::Controls),
        "text" => {
            let messages = project.files.paths_of(Messages::TABLE);
            EditorPage::of_file(&project.files, messages.first()?)
        }
        _ => None,
    }
}

/// The rows the open list shows inside `group`, "" for its groups and what stands in none, with
/// the filter applied.
pub fn listed(editor: &mut Editor, group: &str) -> Vec<(String, TreeRow)> {
    let list = open_list(editor);
    let Editor {
        project,
        lists,
        names,
        ..
    } = editor;
    let Some(project) = project.as_ref() else {
        return Vec::new();
    };
    let named = names.of(project);
    lists.state(list);
    let rows = ListRows::new(project, lists, list, named);
    rows.children(group)
        .into_iter()
        .map(|id| {
            let row = rows.row(&id);
            (id, row)
        })
        .collect()
}
