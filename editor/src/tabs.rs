//! The pages open in the window: a list of tabs, each showing one page.

use engine::core::audio::playback::SfxDef;
use engine::core::content::{
    ContentFile, FileShape, NOTE_EXTENSION, RULES_FILE, SETTINGS, SETTINGS_FILE, table_of,
};
use engine::systems::actor::body::BodyDef;
use engine::systems::area::AreaDef;
use engine::systems::area::group::GroupDef;
use engine::systems::area::prop::PropDef;
use engine::systems::class::ClassDef;
use engine::systems::messages::Messages;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::registry;
use serde::{Deserialize, Serialize};
use ui::glyph::{Mark, phosphor};
use ui::link::LinkPress;
use ui::words;

use crate::app::Editor;
use crate::icons::{self, KindIcon};
use crate::landing::PageScroll;
use crate::lists::{self, EditorList};
use crate::names::title_of_file;
use crate::project::{ProjectFiles, RowSelection};
use crate::rules;
use crate::user::RememberedGame;
use crate::visited::{Visit, VisitedPlaces};

/// What a tab shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorPage {
    /// A thing being made of the kind `table`, whose file is made once it is named.
    New {
        table: String,
    },
    Row {
        table: String,
        key: String,
    },
    /// Several things edited as one: of the list that goes by the name `table`, or of different ones
    /// where that is empty.
    Rows {
        table: String,
        keys: Vec<String>,
    },
    Area {
        key: String,
    },
    Group {
        key: String,
    },
    Body {
        key: String,
    },
    Prop {
        key: String,
    },
    Spreadsheet {
        table: String,
    },
    Game,
    /// What the game draws its interface with.
    Interface,
    /// The keys and buttons each thing a player does goes by.
    Controls,
    Asset {
        path: String,
    },
    /// The set of letters in a folder.
    Letters {
        folder: String,
    },
    /// What the loader finds wrong with the game.
    Problems,
    /// What the server, the client and the editor said while the game was played.
    PlayLog,
    EditorSettings,
    Help,
}

impl EditorPage {
    /// Whether the keys that act on a thing act on the one the page is about: not where the page
    /// has parts of its own to mark, which they act on.
    pub(crate) fn takes_keys(&self) -> bool {
        match self {
            EditorPage::Area { .. } | EditorPage::Group { .. } | EditorPage::New { .. } => false,
            EditorPage::Row { table, .. } => table != ClassDef::TABLE && self.names_a_thing(),
            page => page.file().is_some(),
        }
    }

    pub fn title(&self) -> String {
        match self {
            EditorPage::Row { table, .. } if table == Messages::TABLE => "Text".to_owned(),
            EditorPage::Row { table, .. } if self.is_default() => {
                let one = lists::list_of_kind(table).map_or(table.as_str(), |list| list.one);
                format!("{} · default", words::capitalised(one))
            }
            EditorPage::Row { key, .. }
            | EditorPage::Area { key }
            | EditorPage::Group { key }
            | EditorPage::Body { key }
            | EditorPage::Prop { key } => title_of_file(key),
            EditorPage::New { table } => format!(
                "New {}",
                lists::list_of_kind(table).map_or(table.as_str(), |list| list.one)
            ),
            EditorPage::Rows { table, keys } => EditorPage::title_of_several(table, keys.len()),
            EditorPage::Spreadsheet { table } if rules::lists(table) => rules::title(table),
            EditorPage::Spreadsheet { table } => lists::list_of_kind(table)
                .map_or_else(|| table.clone(), |list| format!("{} · table", list.title)),
            EditorPage::Game => "Settings".to_owned(),
            EditorPage::Interface => "Interface".to_owned(),
            EditorPage::Controls => "Controls".to_owned(),
            EditorPage::Asset { path } => title_of_file(path),
            EditorPage::Letters { folder } => title_of_file(folder),
            EditorPage::Problems => "Problems".to_owned(),
            EditorPage::PlayLog => "Play log".to_owned(),
            EditorPage::EditorSettings => "Editor settings".to_owned(),
            EditorPage::Help => "Help".to_owned(),
        }
    }

    /// What the page of `count` things of the list called `name` is titled.
    pub fn title_of_several(name: &str, count: usize) -> String {
        words::counted(
            count,
            lists::list_named(name).map_or("thing", |list| list.one),
        )
    }

    pub fn icon(&self) -> KindIcon {
        match self {
            EditorPage::Game | EditorPage::EditorSettings => Mark::Settings.into(),
            EditorPage::Interface => Mark::Grid.into(),
            EditorPage::Controls => KindIcon::plain(phosphor::KEYBOARD),
            EditorPage::Problems => Mark::Warning.into(),
            EditorPage::PlayLog => Mark::List.into(),
            EditorPage::Help => Mark::Help.into(),
            EditorPage::Spreadsheet { .. } => icons::TABLE,
            EditorPage::New { table } => icons::of_table(table),
            EditorPage::Rows { table, .. } => {
                lists::list_named(table).map_or(icons::FILE, EditorList::icon)
            }
            EditorPage::Asset { path } if path.ends_with(&format!(".{NOTE_EXTENSION}")) => {
                icons::NOTE
            }
            EditorPage::Asset { path } => icons::of_media(path),
            EditorPage::Letters { .. } => icons::of_table(SfxDef::TABLE),
            other => other
                .row()
                .map_or(icons::TABLE, |(table, _)| icons::of_table(&table)),
        }
    }

    pub fn row(&self) -> Option<(String, String)> {
        match self {
            EditorPage::Row { table, key } => Some((table.clone(), key.clone())),
            EditorPage::Area { key } => Some((AreaDef::TABLE.to_owned(), key.clone())),
            EditorPage::Group { key } => Some((GroupDef::TABLE.to_owned(), key.clone())),
            EditorPage::Body { key } => Some((BodyDef::TABLE.to_owned(), key.clone())),
            EditorPage::Prop { key } => Some((PropDef::TABLE.to_owned(), key.clone())),
            EditorPage::New { .. }
            | EditorPage::Rows { .. }
            | EditorPage::Spreadsheet { .. }
            | EditorPage::Game
            | EditorPage::Interface
            | EditorPage::Controls
            | EditorPage::Asset { .. }
            | EditorPage::Letters { .. }
            | EditorPage::Problems
            | EditorPage::PlayLog
            | EditorPage::EditorSettings
            | EditorPage::Help => None,
        }
    }

    /// The one file of the game the page is about: a content file, a media file or a note, or the
    /// folder of a set of letters.
    pub fn file(&self) -> Option<String> {
        match self {
            EditorPage::Asset { path } | EditorPage::Letters { folder: path } => Some(path.clone()),
            other => other.row().map(|(_, key)| key),
        }
    }

    /// The files of the game the page is about, of one thing or of several.
    pub(crate) fn files(&self) -> Vec<String> {
        match self {
            EditorPage::Rows { keys, .. } => keys.clone(),
            other => other.file().into_iter().collect(),
        }
    }

    /// Whether what `file` holds stands on the page: the thing or the other file there, or one of
    /// the kind it is the table of.
    pub(crate) fn shows(&self, file: &str) -> bool {
        match self {
            EditorPage::Spreadsheet { table } if rules::lists(table) => file == RULES_FILE,
            EditorPage::Spreadsheet { table } => table_of(file) == Some(table),
            EditorPage::Rows { keys, .. } => keys.iter().any(|key| key == file),
            other => other.kept_as().as_deref() == Some(file),
        }
    }

    /// Whether the page is about what every thing of a kind starts from.
    pub(crate) fn is_default(&self) -> bool {
        matches!(self, EditorPage::Row { table, key } if registry().default_of(key) == Some(table.as_str()))
    }

    /// The page once what it is about is where `moved` tells it was taken, none where it stayed.
    pub(crate) fn moved(&self, moved: impl Fn(&str) -> Option<String>) -> Option<EditorPage> {
        match self {
            EditorPage::Asset { path } => moved(path).map(|path| EditorPage::Asset { path }),
            EditorPage::Letters { folder } => {
                moved(folder).map(|folder| EditorPage::Letters { folder })
            }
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
        }
    }

    /// The path the page is opened again by, for one a file of the game has.
    fn kept_as(&self) -> Option<String> {
        match self {
            EditorPage::Game => Some(SETTINGS_FILE.to_owned()),
            EditorPage::Spreadsheet { table } if rules::lists(table) => {
                Some(rules::table_path(table))
            }
            other => other.file(),
        }
    }

    /// Whether the page is about one thing, which it goes by the name of.
    fn names_a_thing(&self) -> bool {
        match self {
            EditorPage::Row { table, .. } => table != Messages::TABLE && !self.is_default(),
            EditorPage::Asset { .. } => false,
            other => other.row().is_some(),
        }
    }

    /// Whether the page is there only until the thing it makes is made.
    pub(crate) fn makes_a_thing(&self) -> bool {
        matches!(self, EditorPage::New { .. })
    }

    /// Whether the page is about the open game rather than about the editor.
    pub fn needs_game(&self) -> bool {
        !matches!(self, EditorPage::EditorSettings | EditorPage::Help)
    }

    /// The bundle whose scene the page lets a designer work in.
    pub fn scene(&self) -> Option<&str> {
        match self {
            EditorPage::Area { key } | EditorPage::Group { key } => Some(key),
            _ => None,
        }
    }

    pub fn for_row(table: &str, key: &str) -> EditorPage {
        if registry().shape_of(table) == Some(FileShape::Row) {
            return EditorPage::Spreadsheet {
                table: table.to_owned(),
            };
        }
        match table {
            AreaDef::TABLE => EditorPage::Area {
                key: key.to_owned(),
            },
            GroupDef::TABLE => EditorPage::Group {
                key: key.to_owned(),
            },
            BodyDef::TABLE => EditorPage::Body {
                key: key.to_owned(),
            },
            PropDef::TABLE => EditorPage::Prop {
                key: key.to_owned(),
            },
            _ => EditorPage::Row {
                table: table.to_owned(),
                key: key.to_owned(),
            },
        }
    }

    /// The page of the file at `path` of the game folder, for one that has a page.
    pub fn of_file(files: &ProjectFiles, path: &str) -> Option<EditorPage> {
        let index = files.index();
        let default = registry()
            .default_of(path)
            .filter(|table| *table != SETTINGS && files.contains(path));
        if let Some(table) = default {
            Some(EditorPage::Row {
                table: table.to_owned(),
                key: path.to_owned(),
            })
        } else if path == SETTINGS_FILE {
            Some(EditorPage::Game)
        } else if let Some(table) = rules::table_at(path) {
            Some(EditorPage::Spreadsheet {
                table: table.to_owned(),
            })
        } else if path == RULES_FILE {
            Some(EditorPage::Spreadsheet {
                table: rules::TABLES[0].to_owned(),
            })
        } else if index.is_content(path) {
            Some(EditorPage::for_row(table_of(path)?, path))
        } else if index.media.contains(path) || index.notes.contains(path) {
            Some(EditorPage::Asset {
                path: path.to_owned(),
            })
        } else if index.is_letters(path) {
            Some(EditorPage::Letters {
                folder: path.to_owned(),
            })
        } else {
            None
        }
    }

    /// What is selected as the page opens: the thing it is about.
    pub(crate) fn selection(&self) -> RowSelection {
        match self {
            EditorPage::Rows { table, keys } => RowSelection::rows(table, keys.clone()),
            EditorPage::Asset { path } => RowSelection::row("asset", path),
            EditorPage::Game => RowSelection::game(),
            other => other
                .row()
                .map(|(table, key)| RowSelection::row(&table, &key))
                .unwrap_or_default(),
        }
    }

    pub(crate) fn stands(&self, files: &ProjectFiles) -> bool {
        match self {
            EditorPage::Rows { keys, .. } => keys.iter().all(|key| files.index().holds_thing(key)),
            EditorPage::Letters { folder } => files.index().folders.contains(folder),
            other => other.file().is_none_or(|path| {
                files.index().holds_thing(&path) || (self.is_default() && files.contains(&path))
            }),
        }
    }
}

/// The open tabs in their order, and which is in front.
#[derive(Clone, Debug, Default)]
pub struct PageTabs {
    tabs: Vec<PageTab>,
    front: usize,
    /// Whether the page opened next gets a tab of its own.
    next_apart: bool,
    made: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TabId(u64);

/// A tab: the page it shows, and the one before that.
#[derive(Clone, Debug)]
pub struct PageTab {
    id: TabId,
    shown: PageStop,
    /// The page the one shown was opened from, which it gives its place back to once what it is
    /// about is gone.
    before: Option<PageStop>,
}

/// A page as a tab left it, with what was selected on it.
#[derive(Clone, Debug)]
struct PageStop {
    page: EditorPage,
    selection: RowSelection,
}

impl PageStop {
    fn at(page: EditorPage) -> PageStop {
        PageStop {
            selection: page.selection(),
            page,
        }
    }
}

impl PageTab {
    fn showing(id: TabId, page: EditorPage) -> PageTab {
        PageTab {
            id,
            shown: PageStop::at(page),
            before: None,
        }
    }

    pub fn page(&self) -> &EditorPage {
        &self.shown.page
    }
}

impl PageTabs {
    /// A tab for each of `files`, the pages they have, the first in front.
    fn of_files(files: &ProjectFiles, paths: &[String]) -> PageTabs {
        let pages = paths
            .iter()
            .filter_map(|path| EditorPage::of_file(files, path));
        let mut tabs = PageTabs::default();
        for page in pages {
            let id = tabs.new_id();
            tabs.tabs.push(PageTab::showing(id, page));
        }
        tabs
    }

    fn new_id(&mut self) -> TabId {
        self.made += 1;
        TabId(self.made)
    }

    pub(crate) fn front_tab(&self) -> Option<TabId> {
        self.tabs.get(self.front).map(|tab| tab.id)
    }

    /// The files the pages shown are about, in the tabs' order.
    fn files(&self) -> Vec<String> {
        self.pages().filter_map(EditorPage::kept_as).collect()
    }

    /// The page each tab shows, in the tabs' order.
    pub fn pages(&self) -> impl Iterator<Item = &EditorPage> {
        self.tabs.iter().map(PageTab::page)
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn front(&self) -> usize {
        self.front
    }

    pub fn in_front(&self) -> Option<&EditorPage> {
        self.tabs.get(self.front).map(PageTab::page)
    }

    /// The page of the scene at `bundle` that a tab shows, or showed before the one it shows, with
    /// what was selected on it last.
    pub(crate) fn showing_scene(&self, bundle: &str) -> Option<(&EditorPage, &RowSelection)> {
        let shown = self.tabs.iter().map(|tab| &tab.shown);
        let left = self.tabs.iter().filter_map(|tab| tab.before.as_ref());
        let stop = (shown.chain(left)).find(|stop| stop.page.scene() == Some(bundle))?;
        Some((&stop.page, &stop.selection))
    }

    /// The page the tab in front showed before the one it shows, which that one was opened from.
    pub(crate) fn came_from(&self) -> Option<&EditorPage> {
        let tab = self.tabs.get(self.front)?;
        Some(&tab.before.as_ref()?.page)
    }

    /// Shows `page` in the tab in front, or in a first one when none is open.
    fn open(&mut self, page: EditorPage) {
        let apart = std::mem::take(&mut self.next_apart);
        let Some(tab) = self.tabs.get_mut(self.front).filter(|_| !apart) else {
            self.open_apart(page);
            return;
        };
        if *tab.page() == page {
            return;
        }
        tab.before = Some(std::mem::replace(&mut tab.shown, PageStop::at(page)));
    }

    /// Shows `page` in a tab of its own, after the one in front and brought before it.
    fn open_apart(&mut self, page: EditorPage) {
        let id = self.new_id();
        self.open_as(id, page);
    }

    fn open_as(&mut self, id: TabId, page: EditorPage) {
        let at = (self.front + 1).min(self.tabs.len());
        self.tabs.insert(at, PageTab::showing(id, page));
        self.front = at;
    }

    fn show_in(&mut self, id: TabId, page: EditorPage) {
        let is_its = |tab: &PageTab| tab.id == id;
        let shows = |tab: &PageTab| *tab.page() == page;
        let open = (self.tabs.iter().position(|tab| is_its(tab) && shows(tab)))
            .or_else(|| self.tabs.iter().position(shows));
        if let Some(open) = open {
            self.front = open;
        } else if let Some(its) = self.tabs.iter().position(is_its) {
            self.front = its;
            self.tabs[its].shown = PageStop::at(page);
        } else {
            self.open_as(id, page);
        }
    }

    fn close(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.front > index || self.front >= self.tabs.len() {
            self.front = self.front.saturating_sub(1);
        }
    }

    /// Takes every page `gone` answers for off every tab, closing the tabs left with none.
    fn drop_pages(&mut self, gone: impl Fn(&EditorPage) -> bool) {
        for index in (0..self.tabs.len()).rev() {
            let tab = &mut self.tabs[index];
            let before = tab.before.take().filter(|stop| !gone(&stop.page));
            if !gone(&tab.shown.page) {
                tab.before = before;
            } else if let Some(before) = before {
                tab.shown = before;
            } else {
                self.close(index);
            }
        }
    }
}

/// What closing tabs from one of them reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabsClosed {
    One(usize),
    Others(usize),
    ToTheRight(usize),
    All,
}

impl Editor {
    /// Shows `page` in the tab in front, with the thing it is about selected.
    pub fn open_page(&mut self, page: EditorPage) {
        self.leave_page();
        self.tabs.open(page);
        self.arrive();
    }

    /// Shows `page` in the tab after the one in front, which stays there.
    pub(crate) fn open_page_behind(&mut self, page: EditorPage) {
        let at = (self.tabs.front + 1).min(self.tabs.len());
        let id = self.tabs.new_id();
        self.tabs.tabs.insert(at, PageTab::showing(id, page));
    }

    /// Shows `page` in place of the one in front, which it goes on from.
    pub(crate) fn turn_page_into(&mut self, page: EditorPage) {
        self.leave_page();
        let visit = match self.tabs.in_front() {
            Some(EditorPage::Rows { .. }) => Visit::InPlaceOfTheLast,
            _ => Visit::Anew,
        };
        let front = self.tabs.front;
        match self.tabs.tabs.get_mut(front) {
            Some(tab) => tab.shown = PageStop::at(page),
            None => self.tabs.open_apart(page),
        }
        self.arrive_by(visit);
    }

    pub(crate) fn show_page_in(&mut self, tab: TabId, page: EditorPage) {
        self.leave_page();
        self.tabs.show_in(tab, page);
        self.arrive_by(Visit::Again);
    }

    pub fn open_page_apart(&mut self, page: EditorPage) {
        self.follow(LinkPress { apart: true }, |editor| editor.open_page(page));
    }

    /// Goes where a link leads with `go`, which opens a page: in the tab in front, or in a tab of its
    /// own where the link was pressed so.
    pub(crate) fn follow<R>(&mut self, press: LinkPress, go: impl FnOnce(&mut Editor) -> R) -> R {
        self.tabs.next_apart |= press.apart;
        let gone = go(self);
        self.tabs.next_apart = false;
        gone
    }

    pub fn show_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.tabs.front {
            return;
        }
        self.leave_page();
        self.tabs.front = index;
        self.arrive();
    }

    pub fn next_tab(&mut self) {
        if !self.tabs.is_empty() {
            self.show_tab((self.tabs.front + 1) % self.tabs.len());
        }
    }

    pub fn close_tabs(&mut self, closed: TabsClosed) {
        self.leave_page();
        match closed {
            TabsClosed::One(index) => self.tabs.close(index),
            TabsClosed::Others(index) if index < self.tabs.len() => {
                self.tabs.tabs = vec![self.tabs.tabs.swap_remove(index)];
                self.tabs.front = 0;
            }
            TabsClosed::ToTheRight(index) => {
                self.tabs.tabs.truncate(index + 1);
                self.tabs.front = self.tabs.front.min(index);
            }
            TabsClosed::Others(_) => {}
            TabsClosed::All => {
                self.tabs.tabs.clear();
                self.tabs.front = 0;
            }
        }
        self.arrive();
    }

    /// Takes the pages about the file at `path`, which is gone, off every tab.
    pub fn close_pages_of(&mut self, path: &str) {
        self.close_pages(|page| page.file().is_some_and(|file| file == path));
    }

    /// Takes the pages about what the game no longer holds off every tab.
    pub(crate) fn close_gone_pages(&mut self) {
        let Some(files) = self.project.as_ref().map(|project| project.files.clone()) else {
            return;
        };
        self.close_pages(|page| !page.stands(&files));
    }

    pub(crate) fn close_pages(&mut self, gone: impl Fn(&EditorPage) -> bool) {
        self.visited.drop_pages(&gone);
        let shown = self.tabs.in_front().cloned();
        self.tabs.drop_pages(gone);
        if self.tabs.in_front() != shown.as_ref() {
            self.arrive();
        }
    }

    /// Gives every page of every tab the new identity `renamed` answers for it, if any.
    pub fn rename_pages(&mut self, renamed: impl Fn(&EditorPage) -> Option<EditorPage>) {
        self.visited.rename_pages(&renamed);
        let tabs = self.tabs.tabs.iter_mut();
        for stop in tabs.flat_map(|tab| std::iter::once(&mut tab.shown).chain(&mut tab.before)) {
            if let Some(fresh) = renamed(&stop.page) {
                *stop = PageStop::at(fresh);
            }
        }
    }

    pub(crate) fn reopen_pages(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        let made = self.start.made.take_if(|made| *made == project.root);
        let begins = made
            .and_then(|_| project.settings().ok())
            .and_then(|settings| {
                let area = project.reader().path_of(settings.start.area)?.to_owned();
                Some(EditorPage::Area { key: area })
            });
        self.tabs = self
            .remembered()
            .map(|game| PageTabs::of_files(&project.files, &game.tabs))
            .unwrap_or_default();
        self.visited = VisitedPlaces::default();
        if let Some(area) = begins {
            self.tabs.open(area);
        }
        self.form.last_used = self
            .remembered()
            .map(|game| game.last_used.clone())
            .unwrap_or_default();
        self.arrive();
        lists::open_at_page(self);
    }

    /// Remembers the pages open and what was picked last on them, for the next time the game opens.
    pub(crate) fn keep_open_pages(&mut self) {
        let open = self.tabs.files();
        let kept =
            |game: &RememberedGame| game.tabs == open && game.last_used == self.form.last_used;
        if !self.remembered().is_some_and(kept) {
            let used = self.form.last_used.clone();
            self.remember(|game| {
                game.tabs = open;
                game.last_used = used;
            });
        }
    }

    /// Keeps what is selected on the page in front, for when its tab is in front again.
    fn leave_page(&mut self) {
        self.note_where_it_stands();
        if let Some(tab) = self.tabs.tabs.get_mut(self.tabs.front) {
            tab.shown.selection = RowSelection::clone(&self.selection);
        }
    }

    /// Selects what was selected on the page now in front, and has the list panel follow it.
    pub(crate) fn arrive(&mut self) {
        self.arrive_by(Visit::Anew);
    }

    fn arrive_by(&mut self, visit: Visit) {
        self.form.landing.leave();
        self.form.scroll = PageScroll::default();
        let front = self.tabs.tabs.get(self.tabs.front);
        let selected = front.map(|tab| tab.shown.selection.clone());
        self.select(selected.unwrap_or_default());
        lists::follow_page(self);
        self.visit(None, visit);
    }
}

impl Editor {
    pub fn page_title(&mut self, page: &EditorPage) -> String {
        match (page.file(), page) {
            (Some(file), EditorPage::Row { table, .. })
                if table == TestCharacterDef::TABLE && !page.is_default() =>
            {
                let told_apart = self.shown_names().get(&file).cloned();
                told_apart.unwrap_or_else(|| self.name_of(&file))
            }
            (Some(file), _) if page.names_a_thing() => self.name_of(&file),
            _ => page.title(),
        }
    }
}

pub fn page_in_front(editor: &Editor) -> Option<EditorPage> {
    editor.tabs.in_front().cloned()
}
