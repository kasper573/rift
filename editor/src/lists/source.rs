//! The rows of a list: what it holds under the groups its folders make, narrowed by the filter.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use engine::core::content::{AssetKind, ContentFile, STARTER_DIR, parent_of, table_of};
use engine::systems::memory::MemoryListDef;
use engine::systems::registry;
use ui::egui::{self, Ui, Vec2};
use ui::menu;
use ui::theme;
use ui::words;

use super::{EditorList, ListPanel, ListedThings, PAGES, list_of_kind};
use crate::findings::ListedProblems;
use crate::icons::{self, PictureTexture};
use crate::keymap::EditorKey;
use crate::moves::fixed_place;
use crate::names::title_of_file;
use crate::picker::Dragged;
use crate::project::Project;
use crate::project::files::{FilesHeld, FolderIndex};
use crate::rows::shown_name;
use crate::rules;
use crate::thing_menu::{MenuOn, ThingAction, ThingMenu};
use crate::thumbs::{self, Renders, Thumbnails};
use crate::tree::{self, TreeDrop, TreeLook, TreeRow, TreeSource};
use crate::unused::UnusedContent;
use crate::views::world;
use crate::widgets;

#[derive(Clone, Debug)]
pub(super) enum ListAction {
    New { folder: String },
    NewGroup,
    ImportFiles { folder: String },
    ImportFolder { folder: String },
    Thing(String, ThingAction),
    MoveTo(Vec<String>),
    Delete(Vec<String>),
    Rename(String),
    ShowFolder(String),
    Duplicate(Vec<String>),
    Copy(Vec<String>),
    Paste { folder: String },
    FoldAll(bool),
}

/// Where the groups themselves stand, as every tree's outermost rows do.
const TOP: &str = "";

/// What a list shows, kept until what it was found from changes.
pub(super) struct Listing {
    from: ListedFrom,
    /// Another for every time the rows were found anew.
    nth: u64,
    /// What stands in each group, in order; the groups themselves, and what stands in none, under
    /// [`TOP`].
    rows: HashMap<String, Vec<Arc<str>>>,
    /// How many things each group shows: all it holds, or what the filter leaves of them.
    held: HashMap<String, usize>,
    titles: HashMap<String, String>,
    above: String,
    /// What each thing the list holds is called, by its path: kept from one finding to the next
    /// while it is called so.
    called: HashMap<Arc<str>, Arc<CalledRow>>,
}

/// What a thing listed is called.
struct CalledRow {
    name: String,
    /// The name as the filter and the order take it.
    lower: String,
    /// Whether its path alone says so, neither the names told of the game nor its file.
    by_path: bool,
}

/// What the rows of a list are found from: they stay as they are while it does.
#[derive(Clone)]
struct ListedFrom {
    paths_revision: u64,
    names: Arc<HashMap<String, String>>,
    nameless: Arc<HashSet<String>>,
    unused: Option<Arc<UnusedContent>>,
    only: Option<Arc<ListedProblems>>,
    needle: String,
    made_groups: BTreeSet<String>,
    /// The things called what their own files state, with what those hold.
    stated: Vec<(String, FilesHeld)>,
}

/// The things of one list as its rows.
pub(super) struct ListRows<'a> {
    project: &'a Project,
    list: &'static EditorList,
    index: Arc<FolderIndex>,
    names: Arc<HashMap<String, String>>,
    nameless: Arc<HashSet<String>>,
    listing: Arc<Mutex<Option<Listing>>>,
    needle: String,
    only_unused: bool,
    only_with_problems: bool,
    made_groups: BTreeSet<String>,
    problems: Arc<ListedProblems>,
    copied: usize,
    pub(super) look: TreeLook,
    pictures: Option<RefCell<Pictures<'a>>>,
}

/// What the rows' pictures are drawn from, a few decoded each frame.
struct Pictures<'a> {
    ctx: egui::Context,
    thumbnails: &'a mut Thumbnails,
    renders: &'a mut Renders,
    budget: u32,
}

impl<'a> ListRows<'a> {
    pub(super) fn new(
        project: &'a Project,
        panel: &ListPanel,
        list: &'static EditorList,
    ) -> ListRows<'a> {
        let index = project.files.index();
        let told = project.overview();
        let state = panel.lists.get(list.title);
        ListRows {
            project,
            list,
            names: told.names.clone(),
            nameless: told.nameless.clone(),
            listing: state.map(|state| state.listing.clone()).unwrap_or_default(),
            needle: panel.filter.trim().to_lowercase(),
            only_unused: panel.only_unused,
            only_with_problems: panel.only_with_problems,
            made_groups: state
                .map(|state| {
                    (state.made_groups.iter())
                        .filter(|group| index.folders.contains(*group))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            index,
            problems: told.listed.clone(),
            copied: panel.copied.len(),
            look: TreeLook::List {
                columns: None,
                told: match list.holds {
                    ListedThings::Rules => true,
                    ListedThings::Kind(table) => world::tells_in_lists(table),
                    _ => false,
                },
            },
            pictures: None,
        }
    }

    /// Draws the pictures of the things the rows stand for.
    pub(super) fn with_pictures(
        mut self,
        ctx: &egui::Context,
        thumbnails: &'a mut Thumbnails,
        renders: &'a mut Renders,
    ) -> Self {
        self.pictures = Some(RefCell::new(Pictures {
            ctx: ctx.clone(),
            thumbnails,
            renders,
            budget: icons::DECODES_PER_FRAME,
        }));
        self
    }

    /// Whether `from` is what the rows are found from still.
    fn stands(&self, from: &ListedFrom) -> bool {
        let unused = |unused: &Arc<_>| Arc::ptr_eq(unused, &self.project.unused);
        let only = |only: &Arc<_>| Arc::ptr_eq(only, &self.problems);
        from.paths_revision == self.project.files.paths_revision()
            && Arc::ptr_eq(&from.names, &self.names)
            && Arc::ptr_eq(&from.nameless, &self.nameless)
            && from.unused.is_some() == self.only_unused
            && from.unused.iter().all(unused)
            && from.only.is_some() == self.only_with_problems
            && from.only.iter().all(only)
            && from.needle == self.needle
            && from.made_groups == self.made_groups
            && (from.stated.iter()).all(|(path, held)| self.project.files_held(path) == *held)
    }

    pub(super) fn holds_none(&self) -> bool {
        self.list.count(&self.index) == 0 && self.made_groups.is_empty()
    }

    pub(super) fn finds_none(&self) -> bool {
        self.with_listing(|listing| listing.rows.get(TOP).is_none_or(Vec::is_empty))
    }

    pub(super) fn groups(&self) -> BTreeSet<String> {
        self.with_listing(|listing| listing.held.keys().cloned().collect())
    }

    /// The first thing listed, which confirming the filter opens.
    pub(super) fn first(&self) -> Option<String> {
        self.with_listing(|listing| {
            let top = listing.rows.get(TOP)?;
            let first = top.iter().find_map(|id| match listing.rows.get(&**id) {
                Some(held) => held.first(),
                None => Some(id),
            });
            first.map(|id| id.to_string())
        })
    }

    pub(super) fn things(&self) -> Vec<String> {
        self.with_listing(|listing| {
            let top = listing.rows.get(TOP).into_iter().flatten();
            let things = top.flat_map(|id| match listing.rows.get(&**id) {
                Some(held) => held.as_slice(),
                None => std::slice::from_ref(id),
            });
            things.map(|id| id.to_string()).collect()
        })
    }

    pub(super) fn folder_above_groups(&self) -> String {
        self.with_listing(|listing| listing.above.clone())
    }

    fn with_listing<R>(&self, read: impl FnOnce(&Listing) -> R) -> R {
        let mut kept = self.listing.lock().unwrap_or_else(PoisonError::into_inner);
        let listing = match kept.take() {
            Some(last) if self.stands(&last.from) => last,
            last => self.find(last),
        };
        read(kept.insert(listing))
    }

    /// Sorts everything the list holds into its groups, one a folder, or into none when all of it
    /// lies in one folder. What was listed `last` is asked for its name again only where that may be
    /// another.
    fn find(&self, last: Option<Listing>) -> Listing {
        let nth = last.as_ref().map_or(0, |last| last.nth + 1);
        let mut were = last.map_or_else(HashMap::new, |last| last.called);
        let paths = self.list.paths(&self.index).map(|path| {
            let (path, was) = match were.remove_entry(&*path) {
                Some((path, was)) => (path, Some(was)),
                None => (Arc::from(&*path), None),
            };
            let called = was.filter(|was| self.is_called_still(&path, was));
            let called = called.unwrap_or_else(|| Arc::new(self.called(&path)));
            (path, called)
        });
        let called: HashMap<Arc<str>, Arc<CalledRow>> = paths.collect();
        let paths = || called.keys().map(|path| &**path);
        let stated = paths().filter(|path| self.states_its_name(path));
        let stated = stated.map(|path| (path.to_owned(), self.project.files_held(path)));
        let from = ListedFrom {
            paths_revision: self.project.files.paths_revision(),
            names: self.names.clone(),
            nameless: self.nameless.clone(),
            unused: self.only_unused.then(|| self.project.unused.clone()),
            only: self.only_with_problems.then(|| self.problems.clone()),
            needle: self.needle.clone(),
            made_groups: self.made_groups.clone(),
            stated: stated.collect(),
        };
        let mut held: HashMap<String, usize> = HashMap::new();
        for folder in paths().map(parent_of) {
            match held.get_mut(folder) {
                Some(count) => *count += 1,
                None => {
                    held.insert(folder.to_owned(), 1);
                }
            }
        }
        let standing = |made: &&String| self.index.folders.contains(*made);
        for made in self.made_groups.iter().filter(standing) {
            held.entry(made.clone()).or_default();
        }
        let above = common_folder(held.keys());
        if held.len() <= 1 {
            held.clear();
        }
        held.remove(TOP);
        let mut kept: Vec<(&str, &Arc<str>)> = if self.list.is_fixed() {
            let paths = self.list.paths(&self.index);
            let listed = paths.filter_map(|path| called.get_key_value(&*path));
            listed.map(|(path, row)| (&*row.lower, path)).collect()
        } else {
            let listed = called.iter();
            listed.map(|(path, row)| (&*row.lower, path)).collect()
        };
        kept.retain(|(name, path)| self.passes(name, path));
        if !self.list.is_fixed() {
            kept.sort_unstable();
        }
        let mut rows: HashMap<String, Vec<Arc<str>>> = HashMap::new();
        for (_, path) in kept {
            let folder = Some(parent_of(path)).filter(|folder| held.contains_key(*folder));
            let folder = folder.unwrap_or_default();
            match rows.get_mut(folder) {
                Some(rows) => rows.push(path.clone()),
                None => {
                    rows.insert(folder.to_owned(), vec![path.clone()]);
                }
            }
        }
        if self.narrowed() {
            for (group, count) in &mut held {
                *count = rows.get(group).map_or(0, Vec::len);
            }
        }
        let titles = group_titles(held.keys());
        let mut groups: Vec<String> = held
            .keys()
            .filter(|group| !self.narrowed() || rows.contains_key(*group))
            .cloned()
            .collect();
        groups.sort_by_cached_key(|group| (group == STARTER_DIR, titles[group].to_lowercase()));
        for group in &groups {
            rows.entry(group.clone()).or_default();
        }
        let groups = groups.into_iter().map(Arc::from);
        rows.entry(TOP.to_owned()).or_default().extend(groups);
        Listing {
            from,
            nth,
            rows,
            held,
            titles,
            above,
            called,
        }
    }

    fn called(&self, path: &str) -> CalledRow {
        let name = self.name(path);
        CalledRow {
            lower: name.to_lowercase(),
            name,
            by_path: self.is_called_by_path(path),
        }
    }

    /// Whether the thing at `path` is called what it `was`: what its own file states may be another
    /// at any time.
    fn is_called_still(&self, path: &str, was: &CalledRow) -> bool {
        if self.is_called_by_path(path) {
            was.by_path
        } else {
            self.names.get(path).is_some_and(|name| *name == was.name)
        }
    }

    fn is_called_by_path(&self, path: &str) -> bool {
        matches!(self.list.holds, ListedThings::Pages | ListedThings::Rules)
            || !self.names.contains_key(path) && !self.states_its_name(path)
    }

    fn passes(&self, name: &str, path: &str) -> bool {
        let unused = &self.project.unused;
        name.contains(&self.needle)
            && (!self.only_unused || unused.row(path).is_some() || unused.has_asset(path))
            && (!self.only_with_problems || self.problems.things.contains(path))
    }

    /// Whether the row `id` is one of a group.
    fn is_group(&self, id: &str) -> bool {
        self.with_listing(|listing| listing.held.contains_key(id))
    }

    /// Whether the thing at `id` goes by what its own file states, as the names told of the game
    /// don't hold it.
    fn states_its_name(&self, id: &str) -> bool {
        let ListedThings::Kind(table) = self.list.holds else {
            return false;
        };
        table_of(id) == Some(table)
            && registry().name_field(table).is_some()
            && !self.names.contains_key(id)
            && !self.nameless.contains(id)
    }

    /// What the row of `id` is called: the name players read, or its file's.
    fn name(&self, id: &str) -> String {
        if let Some((_, title)) = PAGES
            .iter()
            .find(|(page, _)| *page == id && self.list.holds == ListedThings::Pages)
        {
            return (*title).to_owned();
        }
        if self.list.holds == ListedThings::Rules {
            return rules::title(id);
        }
        if let Some(name) = self.names.get(id) {
            return name.clone();
        }
        if let Some(list) = self.defaulted(id) {
            return words::capitalised(list.one);
        }
        // What the game in hand could not take in is unknown to it: such a thing is called what its
        // file states.
        let stated = table_of(id).filter(|_| self.states_its_name(id));
        let stated = stated.and_then(|table| shown_name(self.project, table, id));
        stated.unwrap_or_else(|| title_of_file(id))
    }

    /// The type of the rows each thing listed keeps a list of, where they do.
    fn rows_kept(&self) -> Option<&'static str> {
        match self.list.holds {
            ListedThings::Kind(table) => rules::kept_in(table),
            _ => None,
        }
    }

    /// The list of the things that start from the file at `id`, in the list of those files.
    fn defaulted(&self, id: &str) -> Option<&'static EditorList> {
        if self.list.holds != ListedThings::Defaults {
            return None;
        }
        list_of_kind(registry().default_of(id)?)
    }

    fn picture(&self, id: &str) -> Option<PictureTexture> {
        let mut pictures = self.pictures.as_ref()?.borrow_mut();
        let Pictures {
            ctx,
            thumbnails,
            renders,
            budget,
        } = &mut *pictures;
        if table_of(id).is_some_and(Renders::picture) {
            return renders.of(ctx, id).map(|texture| PictureTexture::Image {
                texture,
                uv: thumbs::FULL_UV,
                size: Vec2::splat(1.0),
            });
        }
        let large = matches!(
            self.look,
            TreeLook::List {
                columns: Some(_),
                ..
            }
        );
        icons::listed(ctx, thumbnails, self.project, id, large, budget)
    }

    fn group_menu(&self, ui: &mut Ui, group: &str) -> Option<ListAction> {
        let fixed = fixed_place(group);
        let mut picked = self.new_entry(ui, group);
        if menu::entry(ui, "Import files here…").clicked() {
            picked = Some(ListAction::ImportFiles {
                folder: group.to_owned(),
            });
        }
        if self.copied > 0
            && ui
                .add(widgets::shortcut_button("Paste", EditorKey::Paste))
                .clicked()
        {
            picked = Some(ListAction::Paste {
                folder: group.to_owned(),
            });
        }
        ui.separator();
        let rename = ui.add_enabled(
            fixed.is_none(),
            widgets::shortcut_button("Rename", EditorKey::Rename),
        );
        let rename = menu::refused(rename, fixed);
        if rename.clicked() {
            picked = Some(ListAction::Rename(group.to_owned()));
        }
        let move_to = menu::entry_if(ui, fixed.is_none(), "Move to a group…");
        let move_to = menu::refused(move_to, fixed);
        if move_to.clicked() {
            picked = Some(ListAction::MoveTo(vec![group.to_owned()]));
        }
        if menu::entry(ui, "Show folder").clicked() {
            picked = Some(ListAction::ShowFolder(group.to_owned()));
        }
        ui.separator();
        let count = self.index.count_of(group);
        let said = match count {
            0 => "Delete the empty group".to_owned(),
            count => format!("Delete the group and its {}", words::counted(count, "file")),
        };
        let delete = ui.add_enabled(
            fixed.is_none(),
            widgets::shortcut_button(said, EditorKey::Delete),
        );
        let delete = menu::refused(delete, fixed);
        if delete.clicked() {
            picked = Some(ListAction::Delete(vec![group.to_owned()]));
        }
        picked
    }

    fn new_entry(&self, ui: &mut Ui, folder: &str) -> Option<ListAction> {
        self.list
            .makes_new()
            .then(|| {
                ui.add(widgets::shortcut_button(
                    new_label(self.list),
                    EditorKey::New,
                ))
                .clicked()
                .then(|| ListAction::New {
                    folder: folder.to_owned(),
                })
            })
            .flatten()
    }

    fn list_menu(&self, ui: &mut Ui) -> Option<ListAction> {
        let folder = self.folder_above_groups();
        let mut picked = self.new_entry(ui, &folder);
        if !self.list.is_fixed() {
            if menu::entry(ui, "New group").clicked() {
                picked = Some(ListAction::NewGroup);
            }
            if menu::entry(ui, "Import files…").clicked() {
                picked = Some(ListAction::ImportFiles {
                    folder: folder.clone(),
                });
            }
            if menu::entry(ui, "Import a folder…").clicked() {
                picked = Some(ListAction::ImportFolder {
                    folder: folder.clone(),
                });
            }
            let paste = ui.add_enabled(
                self.copied > 0,
                widgets::shortcut_button("Paste", EditorKey::Paste),
            );
            if paste.clicked() {
                picked = Some(ListAction::Paste { folder });
            }
        }
        ui.separator();
        for (label, fold) in [("Fold every group", true), ("Unfold every group", false)] {
            if menu::entry_if(ui, !self.groups().is_empty(), label).clicked() {
                picked = Some(ListAction::FoldAll(fold));
            }
        }
        if menu::entry(ui, "Show the game's folder").clicked() {
            picked = Some(ListAction::ShowFolder(String::new()));
        }
        picked
    }

    fn many_menu(&self, ui: &mut Ui, paths: &[String]) -> Option<ListAction> {
        let fixed = paths.iter().find_map(|path| fixed_place(path));
        let mut picked = None;
        if ui
            .add(widgets::shortcut_button("Copy", EditorKey::Copy))
            .clicked()
        {
            picked = Some(ListAction::Copy(paths.to_vec()));
        }
        let groups = paths.iter().any(|path| self.is_group(path));
        let duplicate = ui.add_enabled(
            !groups,
            widgets::shortcut_button(
                format!("Duplicate {}", words::counted(paths.len(), self.list.one)),
                EditorKey::Duplicate,
            ),
        );
        let duplicate = menu::refused(duplicate, groups.then_some("a group is copied by itself"));
        if duplicate.clicked() {
            picked = Some(ListAction::Duplicate(paths.to_vec()));
        }
        let move_to = menu::entry_if(ui, fixed.is_none(), "Move to a group…");
        let move_to = menu::refused(move_to, fixed);
        if move_to.clicked() {
            picked = Some(ListAction::MoveTo(paths.to_vec()));
        }
        ui.separator();
        let delete = ui.add_enabled(
            fixed.is_none(),
            widgets::shortcut_button(
                format!("Delete {}", words::counted(paths.len(), "file")),
                EditorKey::Delete,
            ),
        );
        let delete = menu::refused(delete, fixed);
        if delete.clicked() {
            picked = Some(ListAction::Delete(paths.to_vec()));
        }
        picked
    }
}

pub(super) fn new_label(list: &EditorList) -> String {
    format!("+ {}", new_name(list))
}

/// What the way to make one more thing of `list` is called.
pub(crate) fn new_name(list: &EditorList) -> String {
    match list.holds {
        ListedThings::Media(_) => format!("Import {}…", with_article(list.one)),
        // The title over it says of what.
        ListedThings::Kind(MemoryListDef::TABLE) => "New list".to_owned(),
        _ => format!("New {}", list.one),
    }
}

fn with_article(one: &str) -> String {
    format!("{} {one}", words::article(one))
}

impl TreeSource for ListRows<'_> {
    type Action = ListAction;
    type Row = Arc<str>;

    fn look(&self) -> TreeLook {
        self.look
    }

    fn listing(&self) -> u64 {
        self.with_listing(|listing| listing.nth)
    }

    fn children(&self, id: &str) -> Vec<Arc<str>> {
        self.with_listing(|listing| listing.rows.get(id).cloned().unwrap_or_default())
    }

    fn parent(&self, id: &str) -> String {
        if self.is_group(id) {
            return String::new();
        }
        let folder = parent_of(id);
        if self.is_group(folder) {
            folder.to_owned()
        } else {
            String::new()
        }
    }

    fn is_folder(&self, id: &Arc<str>) -> bool {
        self.is_group(id)
    }

    fn row(&self, id: &str) -> TreeRow {
        let group = self.with_listing(|listing| {
            listing
                .held
                .get(id)
                .map(|held| (*held, listing.titles[id].clone()))
        });
        if let Some((held, title)) = group {
            return TreeRow {
                folder: true,
                spoken: Some(format!("{title}, a group of {held}")),
                name: title,
                detail: words::thousands(held),
                count: Some(held),
                locked: fixed_place(id).map(str::to_owned),
                ..TreeRow::default()
            };
        }
        let name = self.name(id);
        let mut row = TreeRow {
            icon: Some(self.list.icon()),
            preview: self.picture(id),
            matched: tree::matched(&name, &self.needle),
            spoken: Some(format!("{name}, {}", self.list.one)),
            problem: self.problems.said.get(id).cloned(),
            name,
            ..TreeRow::default()
        };
        if self.index.other.contains(id) {
            row.dim = true;
            row.icon = Some(icons::FILE);
        }
        if self.index.is_letters(id) {
            row.detail = "voice".to_owned();
        }
        if self.list.holds == ListedThings::Rules {
            let rows = self.project.reader().scope().paths_named(id).len();
            row.icon = Some(icons::of_table(id));
            row.detail = words::thousands(rows);
            row.count = Some(rows);
        }
        if self.rows_kept().is_some() {
            let rows = rules::rows_of(self.project, id).len();
            row.detail = words::thousands(rows);
            row.count = Some(rows);
        }
        if let ListedThings::Kind(table) = self.list.holds {
            row.under = world::told_in_lists(self.project, table, id);
        }
        if let Some(list) = self.defaulted(id) {
            let things = list.count(&self.index);
            row.icon = Some(list.icon());
            row.detail = words::thousands(things);
            row.count = Some(things);
            row.spoken = Some(format!(
                "What every {} starts from, {}",
                list.one,
                words::counted(things, list.one)
            ));
        }
        row
    }

    fn menu(&self, ui: &mut Ui, ids: &[String]) -> Option<ListAction> {
        let picked = match ids {
            [] => self.list_menu(ui),
            [one] if self.is_group(one) => self.group_menu(ui, one),
            [one] if self.list.is_fixed() => [
                ("Open", EditorKey::Confirm, ThingAction::Open),
                (
                    "Open in a new tab",
                    EditorKey::OpenInNewTab,
                    ThingAction::OpenApart,
                ),
            ]
            .into_iter()
            .filter(|(label, key, _)| ui.add(widgets::shortcut_button(*label, *key)).clicked())
            .map(|(_, _, action)| ListAction::Thing(one.clone(), action))
            .last(),
            [one] => ThingMenu::of(&self.index, one)
                .show(ui, MenuOn::List)
                .map(|action| ListAction::Thing(one.clone(), action)),
            many => self.many_menu(ui, many),
        };
        if picked.is_some() {
            ui.close();
        }
        picked
    }

    fn drop_tip(&self, dragged: &[String], drop: &TreeDrop) -> Result<String, String> {
        if self.list.is_fixed() {
            return Err("these stay where they are".to_owned());
        }
        for path in dragged {
            if let Some(reason) = fixed_place(path) {
                return Err(format!("{} stays: {reason}", self.name(path)));
            }
            if drop.folder == *path || drop.folder.starts_with(&format!("{path}/")) {
                return Err("a group can't go inside itself".to_owned());
            }
        }
        let loose = self.with_listing(|listing| {
            (listing.rows.get(TOP).into_iter().flatten())
                .any(|id| !listing.held.contains_key(&**id) && parent_of(id).is_empty())
        });
        if drop.folder.is_empty() && !loose {
            return Err("drop it on a group".to_owned());
        }
        let into = group_name(&self.index, self.list, &drop.folder);
        let moving: Vec<String> = dragged
            .iter()
            .filter(|path| parent_of(path) != drop.folder)
            .cloned()
            .collect();
        let what = match moving.as_slice() {
            [] => return Err(format!("already in {into}")),
            [one] if self.is_group(one) => group_name(&self.index, self.list, one),
            [one] => self.name(one),
            many => format!("{} things", many.len()),
        };
        Ok(format!("Move {what} into {into}"))
    }

    fn takes(&self, carried: &Dragged, id: &str) -> Option<Result<String, String>> {
        let Dragged::Row { table, key } = carried else {
            return None;
        };
        let rows = self.rows_kept().filter(|rows| rows == table)?;
        if self.is_group(id) {
            return None;
        }
        let row = rules::path_of(rows, key);
        let (name, into) = (rules::name_of(self.project, rows, key), self.name(id));
        Some(match rules::list_of(self.project, &row) {
            Some(list) if list == id => Err(format!("already in {into}")),
            _ => Ok(format!("Move {name} to {into}")),
        })
    }

    fn ordered(&self) -> bool {
        false
    }

    fn narrowed(&self) -> bool {
        !self.needle.is_empty() || self.only_unused || self.only_with_problems
    }

    fn carried(&self, ids: &[String]) -> Option<Dragged> {
        let [one] = ids else {
            return None;
        };
        if self.index.is_content(one) {
            Some(Dragged::Row {
                table: table_of(one)?.to_owned(),
                key: one.clone(),
            })
        } else if self.index.media.contains(one) {
            Some(Dragged::Asset(one.clone()))
        } else {
            None
        }
    }
}

/// What the group `folder` is called among those of `list`.
pub(crate) fn group_name(index: &FolderIndex, list: &EditorList, folder: &str) -> String {
    if folder.is_empty() {
        return "the top of the game".to_owned();
    }
    let mut folders = BTreeSet::from([folder.to_owned()]);
    for row in list.paths(index) {
        let parent = parent_of(&row);
        if parent != TOP && !folders.contains(parent) {
            folders.insert(parent.to_owned());
        }
    }
    let mut titles = group_titles(folders.iter());
    titles.remove(folder).unwrap_or_default()
}

/// How the group of each folder reads: the folder's name in words, after as many of those it lies in
/// as have no other group read the same.
pub(crate) fn group_titles<'f>(
    folders: impl Iterator<Item = &'f String>,
) -> HashMap<String, String> {
    let folders: Vec<(&String, Vec<String>)> = folders
        .map(|folder| (folder, folder.split('/').map(folder_words).collect()))
        .collect();
    folders
        .iter()
        .map(|(folder, words)| {
            let alone = |tail: &&[String]| {
                let same = folders.iter().filter(|(_, other)| other.ends_with(tail));
                same.count() == 1
            };
            let mut tails = (0..words.len()).rev().map(|start| &words[start..]);
            let tail = tails.find(alone).unwrap_or(words);
            ((*folder).clone(), words::capitalised(&tail.join(" / ")))
        })
        .collect()
}

/// One folder's name in words: one named by the word files write a kind with reads as the things of
/// that kind.
fn folder_words(folder: &str) -> String {
    match list_of_kind(folder) {
        Some(list) => words::several(list.one),
        None => folder.replace(['_', '-'], " "),
    }
}

/// The deepest folder every one of `folders` lies in or is.
fn common_folder<'f>(folders: impl IntoIterator<Item = &'f String>) -> String {
    folders
        .into_iter()
        .map(|folder| folder.split('/').collect::<Vec<_>>())
        .reduce(|shared, folder| {
            let same = shared.iter().zip(&folder).take_while(|(a, b)| a == b);
            let count = same.count();
            shared[..count].to_vec()
        })
        .unwrap_or_default()
        .join("/")
}

/// Whether the things of `list` have pictures worth showing larger, side by side.
pub(super) fn pictured(list: &EditorList) -> bool {
    match list.holds {
        ListedThings::Kind(table) => Renders::picture(table) || icons::has_pictures(table),
        ListedThings::Media(kind) => kind == AssetKind::Image,
        _ => false,
    }
}

/// The room a list's own words take the place of its rows in.
pub(super) fn said_in_place(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    ui.vertical(|ui| {
        ui.visuals_mut().override_text_color = Some(theme::MUTED);
        add(ui);
    });
}
