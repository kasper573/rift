//! The memories of the game in the lists their designer keeps them in, and what the steps of a page
//! do with them.

use std::cmp::Reverse;
use std::collections::HashMap;

use engine::core::content::id::LeafKind;
use engine::core::content::{ContentFile, ThingRef, table_of};
use engine::systems::memory::{Forgets, MemoryDef, MemoryListDef, Remembered};
use engine::systems::player::test_character::TestCharacterDef;
use engine::{field, field_name};
use serde_json::Value;

use crate::does;
use crate::forms::name_of_thing;
use crate::mentions;
use crate::project::Project;
use crate::project::files::content_holding;
use crate::rules::ListHome;
use crate::schema::{self, SchemaShapes};

/// A list as its file stands, with the memories the page it is shown for uses first.
pub(crate) struct MemoryList {
    pub path: String,
    pub name: String,
    pub memories: Vec<MemoryDef>,
}

/// What a page does with a memory: how many of its steps set it, how many of its conditions read it,
/// and how many characters on it hold it from the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MemoryUse {
    pub sets: usize,
    pub reads: usize,
    pub held: usize,
}

impl MemoryUse {
    /// Whether something the page does uses it.
    pub fn is_done(self) -> bool {
        self.sets + self.reads > 0
    }

    fn places(self) -> usize {
        self.sets + self.reads + self.held
    }

    /// It in words, as a cell of the page's table has it.
    pub fn said(self) -> &'static str {
        match (self.sets > 0, self.reads > 0) {
            (true, true) => "set and read",
            (true, false) => "set",
            (false, true) => "read",
            (false, false) => "–",
        }
    }
}

/// Which memories a thing's page uses, each by its word.
#[derive(Default)]
pub(crate) struct UsedMemories(HashMap<String, MemoryUse>);

impl UsedMemories {
    /// Those the thing at `page` uses, as the game last loaded it.
    pub fn of(project: &Project, page: &str) -> UsedMemories {
        let mut used: HashMap<String, MemoryUse> = HashMap::new();
        for file in project.files.files_of(page) {
            for reference in project.usages.of_file(&project.loaded_as(&file)) {
                if !matches!(reference.kind, LeafKind::Row(MemoryDef::TABLE)) {
                    continue;
                }
                let found = used.entry(reference.value.clone()).or_default();
                if is_set_at(&reference.pointer) {
                    found.sets += 1;
                } else {
                    found.reads += 1;
                }
            }
        }
        for word in held_by(project, page) {
            used.entry(word).or_default().held += 1;
        }
        UsedMemories(used)
    }

    pub fn of_word(&self, word: &str) -> MemoryUse {
        self.0.get(word).copied().unwrap_or_default()
    }

    fn places_in(&self, list: &MemoryList) -> usize {
        let memories = list.memories.iter();
        memories
            .map(|memory| self.of_word(&memory.word).places())
            .sum()
    }

    pub fn uses(&self, list: &MemoryList) -> bool {
        self.places_in(list) > 0
    }

    /// Whether something the page does uses a memory of `list`.
    pub fn is_done_with(&self, list: &MemoryList) -> bool {
        let mut memories = list.memories.iter();
        memories.any(|memory| self.of_word(&memory.word).is_done())
    }

    /// Every list of the game: those the page uses first, the one it uses most at their head, then
    /// the others by name.
    pub fn lists_first(&self, project: &Project) -> Vec<MemoryList> {
        let paths = project.names_of(MemoryListDef::TABLE).into_iter();
        let mut lists: Vec<MemoryList> = paths
            .filter_map(|path| {
                let list = project.read_so_far::<MemoryListDef>(&path)?;
                let mut memories = list.memories.clone();
                memories.sort_by_key(|memory| self.of_word(&memory.word).places() == 0);
                Some(MemoryList {
                    name: name_of_thing(project, &path),
                    path,
                    memories,
                })
            })
            .collect();
        lists.sort_by_cached_key(|list| (Reverse(self.places_in(list)), list.name.to_lowercase()));
        lists
    }
}

/// The words of the memories the character at `page` has from the start: none for any other thing.
fn held_by(project: &Project, page: &str) -> Vec<String> {
    let laid = (table_of(page) == Some(TestCharacterDef::TABLE))
        .then(|| project.laid_json(page))
        .flatten();
    let held = laid.as_deref().and_then(|laid| {
        let held = laid.pointer(field!(TestCharacterDef, memories));
        held.and_then(Value::as_object)
    });
    held.map_or_else(Vec::new, |held| held.keys().cloned().collect())
}

/// Whether a step sets or clears the memory named at `pointer`: it does where a field of its own
/// names it, and reads it where a condition within it does.
fn is_set_at(pointer: &str) -> bool {
    let within = does::node_of(pointer).and_then(|(thing, key)| {
        let node = does::node_at(thing, &key);
        pointer.strip_prefix(&node)
    });
    let Some(within) = within else {
        return false;
    };
    within.split('/').skip(1).count() == 2
}

/// What a memory that `holds` so holds: *Yes or no*.
pub(crate) fn holds(holds: Remembered) -> String {
    said(field_name!(MemoryDef, holds), holds.into())
}

/// When a memory that `forgets` so is lost: *Every day*.
pub(crate) fn forgets(forgets: Forgets) -> String {
    said(field_name!(MemoryDef, forgets), forgets.into())
}

fn said(field: &str, word: &str) -> String {
    let shape = SchemaShapes::load().shape_of(MemoryDef::TABLE);
    schema::called(shape, schema::property(shape, field), word)
}

/// A list a new memory may go into, and what it is called where that is picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HomeOffer {
    pub home: ListHome,
    pub title: String,
}

impl HomeOffer {
    /// One made for it and called `name`, as a box shows it.
    pub fn new_list(project: &Project, name: &str) -> HomeOffer {
        HomeOffer {
            home: ListHome::New(name.to_owned()),
            title: format!("a new list, {}", mentions::read(project, name)),
        }
    }
}

/// What asks for a list of a name yet to be typed, where a list is picked.
pub(crate) const NEW_LIST: &str = "a new list…";

/// What a list made from the thing at `page` is called, as a box shows it: after the thing itself
/// where a text can name it, so that it goes on being called as the thing is.
fn list_name(project: &Project, page: Option<&str>, named: String) -> String {
    let thing = page.map(ThingRef::to);
    let label = thing.and_then(|thing| mentions::braced_label(project, &thing));
    label.unwrap_or(named)
}

/// The lists a memory made on the page of the thing at `page` may go into, the one it goes into
/// unless another is picked first: the one the page uses most, or for a page that uses none the
/// one called as the page is, there already or made with it.
pub(crate) fn homes(project: &Project, page: Option<&str>) -> Vec<HomeOffer> {
    let page = page.map(|page| content_holding(page).unwrap_or(page));
    let used = page.map_or_else(UsedMemories::default, |page| {
        UsedMemories::of(project, page)
    });
    let lists = used.lists_first(project);
    let uses_any = lists.first().is_some_and(|list| used.uses(list));
    let mut homes: Vec<HomeOffer> = lists
        .into_iter()
        .map(|list| HomeOffer {
            home: ListHome::Known(list.path),
            title: list.name,
        })
        .collect();
    let named = page.map_or_else(
        || (homes.is_empty()).then(|| "Memories".to_owned()),
        |page| Some(name_of_thing(project, page)),
    );
    let Some(named) = named else {
        return homes;
    };
    let same = |offer: &HomeOffer| offer.title.to_lowercase() == named.to_lowercase();
    let own = match homes.iter().position(same) {
        Some(_) if uses_any => return homes,
        Some(there) => homes.remove(there),
        None => HomeOffer::new_list(project, &list_name(project, page, named)),
    };
    homes.insert(if uses_any { homes.len() } else { 0 }, own);
    homes
}
