use engine::core::content::locate::unescape;
use engine::core::content::{ContentFile, parent_of};
use engine::core::script::{RoutineDef, Scripts};
use engine::field;
use engine::systems::area::group::GroupDef;
use engine::systems::area::prop::PropDef;
use engine::systems::build::{BuildingDef, BuildingStorey, SpacedWindows, WallDef};
use engine::systems::class::ClassDef;
use engine::systems::memory::{MemoryDef, Remembered};
use engine::systems::npc::{self, NpcDef};
use engine::systems::quest::QuestDef;
use engine::systems::skill::SkillDef;
use serde_json::Value;
use ui::words;

use super::{
    Chosen, Dragged, PickSource, PickedKey, PickedLists, PickerCandidate, PickerCategory, PickerNew,
};
use crate::forms::{FormAction, FormCx, NEW_ENTRY, name_in, plain_pointer};
use crate::icons::{self, KindIcon};
use crate::memories::{self, UsedMemories};
use crate::schema::{self, SchemaKind};
use crate::views::area::placement;
use crate::{does, lists, make, rows};

/// The things of one or more kinds.
pub struct RowSource {
    tables: Vec<String>,
    path: String,
    adds: bool,
    makes: bool,
    /// What may be picked besides things, each with what it is called.
    words: Vec<(String, String)>,
    /// What those are listed under.
    words_under: String,
    /// The names of the inputs that may be picked besides.
    inputs: Vec<String>,
}

impl RowSource {
    pub fn table(table: &str, path: &str) -> RowSource {
        RowSource::tables(&[table], path)
    }

    pub fn tables(tables: &[&str], path: &str) -> RowSource {
        RowSource {
            tables: tables.iter().map(|table| (*table).to_string()).collect(),
            path: path.to_owned(),
            adds: false,
            makes: true,
            words: Vec::new(),
            words_under: String::new(),
            inputs: Vec::new(),
        }
    }

    /// The source of a field that holds nothing itself, each pick being one more of a list.
    pub fn adding(self) -> RowSource {
        RowSource { adds: true, ..self }
    }

    /// The source of a list that asks which of the things there are its next entry is of: no new
    /// one is made from it.
    pub fn asking(self) -> RowSource {
        RowSource {
            adds: true,
            ..self.known()
        }
    }

    /// The source of a field that picks among the things there are and makes none.
    pub fn known(self) -> RowSource {
        RowSource {
            makes: false,
            ..self
        }
    }

    /// The source of a field one of a few `words` may stand in too.
    pub(crate) fn or_words(self, words: Vec<(String, String)>) -> RowSource {
        RowSource { words, ..self }
    }

    /// The source of a list whose next entry may be of one of a few `words` rather than of a thing,
    /// listed together under what those are.
    pub(crate) fn or_words_under(self, under: String, words: Vec<(String, String)>) -> RowSource {
        RowSource {
            words,
            words_under: under,
            ..self
        }
    }

    /// The source of a field an input may stand in: `inputs` are the names of those that fit.
    pub(crate) fn or_inputs(self, inputs: Vec<String>) -> RowSource {
        RowSource { inputs, ..self }
    }

    fn word(&self, pick: &PickedKey) -> Option<&str> {
        let called = self.words.iter().find(|(word, _)| *word == pick.key);
        let input = self.inputs.iter().find(|input| **input == pick.key);
        let called = called.map(|(_, called)| called);
        called.or(input).map(String::as_str)
    }

    /// The words and the inputs that may be picked besides things, as what the list offers.
    fn or_words_listed(&self, cx: &FormCx) -> Vec<PickerCandidate> {
        let fit = (self.words.iter()).filter(|(word, _)| does::fits_now(cx, &self.path, word));
        let words = fit.map(|(word, called)| (word, called, self.words_under.as_str()));
        let inputs = self.inputs.iter().map(|input| (input, input, INPUTS));
        let listed = words.chain(inputs);
        listed
            .map(|(key, called, under)| PickerCandidate {
                pick: PickedKey::new(self.kind(), key.as_str()),
                name: called.clone(),
                folder: under.to_owned(),
                note: None,
            })
            .collect()
    }

    fn spoken(&self) -> String {
        let ones = self.tables.iter().map(|table| lists::one_of_kind(table));
        ones.collect::<Vec<_>>().join(" or ")
    }
}

/// What the inputs a field takes are listed under.
const INPUTS: &str = "Inputs";

impl PickSource for RowSource {
    fn kind(&self) -> &str {
        self.tables.first().map_or("", String::as_str)
    }

    fn one(&self) -> String {
        match self.tables.as_slice() {
            [table] => lists::one_of_kind(table),
            _ => "thing".to_owned(),
        }
    }

    fn invites(&self) -> String {
        if self.adds {
            let spoken = self.spoken();
            format!("Add {} {spoken}…", words::article(&spoken))
        } else {
            ui::field::CHOOSE.to_owned()
        }
    }

    fn categories(&self) -> Vec<PickerCategory> {
        if self.tables.len() < 2 {
            return Vec::new();
        }
        let category = |table: &String| PickerCategory {
            id: table.clone(),
            label: words::capitalised(&words::several(&lists::one_of_kind(table))),
        };
        self.tables.iter().map(category).collect()
    }

    fn candidates(&self, cx: &FormCx) -> Vec<PickerCandidate> {
        let mut listed = self.or_words_listed(cx);
        for table in &self.tables {
            let keys = cx.project.names_of(table).into_iter();
            for key in keys.filter(|key| fits(cx, table, &self.path, key)) {
                listed.push(PickerCandidate {
                    name: name_in(cx.project, table, &key),
                    folder: parent_of(&key).to_owned(),
                    note: None,
                    pick: PickedKey::new(table.as_str(), key),
                });
            }
        }
        listed
    }

    fn comes_first(&self, pick: &PickedKey) -> bool {
        self.word(pick).is_some()
    }

    fn lists(&self, cx: &FormCx) -> Option<PickedLists> {
        let [table] = self.tables.as_slice() else {
            return None;
        };
        (table == MemoryDef::TABLE).then(|| memory_lists(self, cx))
    }

    fn news(&self, cx: &FormCx, typed: &str) -> Option<PickerNew> {
        let table = self.tables.first()?;
        let takes = |shape: &Value, at: &Value| {
            let of = |at: &Value| {
                let either = schema::row_or_word(shape, at).map(|(table, _)| table);
                either.or_else(|| schema::table_of(schema::non_null(shape, at))) == Some(table)
            };
            match schema::kind(shape, schema::non_null(shape, at)) {
                SchemaKind::Array(items) => of(items),
                SchemaKind::Map(_) => {
                    schema::keyed_table(schema::non_null(shape, at)) == Some(table)
                }
                _ => of(at),
            }
        };
        // One more of a map goes by its own name there, so the map is what takes it.
        let path = self.path.strip_suffix(NEW_ENTRY).unwrap_or(&self.path);
        if !self.makes || !named_in_a_file(cx, path, takes) {
            return None;
        }
        let one = lists::one_of_kind(table);
        Some(PickerNew {
            label: new_label(&one, typed),
            gives: Some(Chosen::New(FormAction::NewRow {
                table: table.clone(),
                path: path.to_owned(),
                name: called(table, typed),
                home: None,
            })),
        })
    }

    fn accepts(&self, cx: &FormCx, dragged: &Dragged) -> Result<PickedKey, String> {
        let spoken = self.spoken();
        let takes = format!("this takes {} {spoken}", words::article(&spoken));
        let Dragged::Row { table, key } = dragged else {
            return Err(format!("{takes}, not a file"));
        };
        if !self.tables.iter().any(|listed| listed == table) {
            let one = lists::one_of_kind(table);
            return Err(format!("{takes}, not {} {one}", words::article(&one)));
        }
        if !fits(cx, table, &self.path, key) {
            return Err(misfit(&name_in(cx.project, table, key)));
        }
        Ok(PickedKey::new(table.as_str(), key.as_str()))
    }

    fn named(&self, cx: &FormCx, pick: &PickedKey) -> String {
        match self.word(pick) {
            Some(called) => called.to_owned(),
            None => name_in(cx.project, &pick.category, &pick.key),
        }
    }

    fn icon(&self, pick: &PickedKey) -> KindIcon {
        icons::of_table(&pick.category)
    }

    fn opens(&self, pick: &PickedKey) -> Option<FormAction> {
        if self.word(pick).is_some() {
            return None;
        }
        Some(FormAction::OpenRow {
            table: pick.category.clone(),
            key: pick.key.clone(),
        })
    }
}

/// Every memory under the list that keeps it, those the page uses before the others.
fn memory_lists(source: &RowSource, cx: &FormCx) -> PickedLists {
    let page = cx.row_key.as_deref();
    let used = page.map_or_else(UsedMemories::default, |page| {
        UsedMemories::of(cx.project, page)
    });
    let mut picked = PickedLists {
        groups: Vec::new(),
        candidates: source.or_words_listed(cx),
        homes: memories::homes(cx.project, page),
    };
    for listed in &picked.candidates {
        let under = (listed.folder.clone(), listed.folder.clone());
        if !picked.groups.contains(&under) {
            picked.groups.push(under);
        }
    }
    for list in used.lists_first(cx.project) {
        let memories = list.memories.iter();
        let memories =
            memories.filter(|memory| fits(cx, MemoryDef::TABLE, &source.path, &memory.word));
        picked
            .candidates
            .extend(memories.map(|memory| PickerCandidate {
                pick: PickedKey::new(MemoryDef::TABLE, memory.word.as_str()),
                name: memory.name.to_string(),
                folder: list.path.clone(),
                note: Some(memories::holds(memory.holds).to_lowercase()),
            }));
        picked.groups.push((list.path, list.name));
    }
    picked
}

/// What is said of the thing called `name` where it is dragged onto a field it doesn't fit.
pub(crate) fn misfit(name: &str) -> String {
    format!("{name} doesn't fit here")
}

/// What the line that makes a new `one` says, called what was `typed`.
pub(super) fn new_label(one: &str, typed: &str) -> String {
    match typed {
        "" => format!("New {one}…"),
        typed => format!("New {one} “{typed}”"),
    }
}

/// What a new thing of `table` is called: what was `typed`, or its kind while nothing was.
pub(super) fn called(table: &str, typed: &str) -> String {
    match typed {
        "" => rows::unnamed(table),
        typed => typed.to_owned(),
    }
}

/// Whether the value at `path` of the form stands in the file of the thing the form is of, or of
/// each of several, or in a scene, at a place whose type `takes` what is to be named there.
pub(super) fn named_in_a_file(
    cx: &FormCx,
    path: &str,
    takes: impl Fn(&Value, &Value) -> bool,
) -> bool {
    if cx.unwritten {
        return false;
    }
    let pointer = plain_pointer(path);
    if let Some(placed) = cx.placed() {
        let shape = &cx.shapes.scene_module;
        let within = pointer.strip_prefix(placed.at.as_str());
        return within.is_some_and(|within| stands_where(shape, &placed.written, within, takes));
    }
    let Some(table) = cx.row_table.as_deref() else {
        return false;
    };
    let stands = |fields: &Value| stands_where(cx.shapes.shape_of(table), fields, &pointer, takes);
    let stands = match cx.several.as_deref() {
        Some(several) => Some(stands(several.shown())),
        None => cx.holds("", stands),
    };
    stands.unwrap_or(false)
}

/// Whether `pointer` leads into `fields`, of the type `shape`, to a place whose type `takes` it.
fn stands_where(
    shape: &Value,
    fields: &Value,
    pointer: &str,
    takes: impl Fn(&Value, &Value) -> bool,
) -> bool {
    let Some((holder, name)) = pointer.rsplit_once('/') else {
        return false;
    };
    let Some(at) = schema::at_pointer(shape, shape, fields, holder) else {
        return false;
    };
    let place = match schema::kind(shape, at) {
        SchemaKind::Object => schema::property(at, &unescape(name)),
        SchemaKind::Array(items) | SchemaKind::Map(items) => items,
        _ => return false,
    };
    match schema::kind(shape, schema::non_null(shape, place)) {
        SchemaKind::Choice(kinds) => kinds.into_iter().any(|kind| takes(shape, kind)),
        _ => takes(shape, place),
    }
}

/// Whether what lies at `key` of `table` is what one would look for at `path` of the form: of what
/// can be a window, one that is seen through and not a door.
pub(crate) fn suits(cx: &FormCx, table: &str, path: &str, key: &str) -> bool {
    let is_window = table == PropDef::TABLE && set_in_a_wall(cx, path) == Some(SetInWall::Window);
    if is_window {
        make::is_window(cx.project, key)
    } else {
        fits(cx, table, path, key)
    }
}

fn fits(cx: &FormCx, table: &str, path: &str, key: &str) -> bool {
    let page = cx.row_table.as_deref();
    match table {
        SkillDef::TABLE if page == Some(ClassDef::TABLE) => {
            let class = cx.row_key.as_deref();
            class.is_none_or(|class| crate::views::class::has_place(cx.project, class, path, key))
        }
        MemoryDef::TABLE if page == Some(ClassDef::TABLE) => {
            let memory = cx.project.read::<MemoryDef>(key);
            memory.map_or(true, |memory| memory.holds != Remembered::Text)
        }
        NpcDef::TABLE if page == Some(QuestDef::TABLE) && path.ends_with("/npc") => {
            can_be_fought(cx, key).unwrap_or(true)
        }
        WallDef::TABLE if faces_a_building(cx, path) => {
            let wall = cx.project.read::<WallDef>(key);
            wall.map_or(true, |wall| wall.is_built())
        }
        PropDef::TABLE if set_in_a_wall(cx, path).is_some() => {
            let prop = cx.project.read::<PropDef>(key);
            prop.map_or(true, |prop| prop.goes_into_a_wall())
        }
        RoutineDef::TABLE => does::can_share(cx, path, key),
        GroupDef::TABLE => {
            let bundle = cx.row_key.as_deref();
            !bundle.is_some_and(|bundle| placement::holds_itself(cx.project, bundle, key))
        }
        _ => true,
    }
}

/// Whether anything turns the creature at `key` hostile: none while the game doesn't load.
fn can_be_fought(cx: &FormCx, key: &str) -> Option<bool> {
    let content = cx.content.as_ref()?;
    let scripts = content
        .has_built::<Scripts>()
        .then(|| content.built::<Scripts>())?;
    let id = content.by_path::<NpcDef>(key)?;
    Some(npc::can_be_fought(scripts, id))
}

/// Whether the wall at `path` is one a building is built of.
fn faces_a_building(cx: &FormCx, path: &str) -> bool {
    let pointer = plain_pointer(path);
    if cx.placed().is_some() {
        return is_entry_of(&pointer, field!(BuildingStorey, partitions));
    }
    let faces = [
        field!(BuildingDef, inner),
        field!(BuildingDef, roof.gable),
        field!(BuildingDef, walls),
    ];
    cx.row_table.as_deref() == Some(BuildingDef::TABLE)
        && faces.iter().any(|face| pointer.starts_with(face))
}

/// What a prop set in a wall of a building is there.
#[derive(PartialEq, Eq)]
enum SetInWall {
    Window,
    /// A door, or whatever one opening of a placed building holds.
    Opening,
}

/// What the prop at `path` is in a wall of a building: none for one that stands anywhere else.
fn set_in_a_wall(cx: &FormCx, path: &str) -> Option<SetInWall> {
    let pointer = plain_pointer(path);
    if cx.placed().is_some() {
        let opening = is_entry_of(&pointer, field!(BuildingStorey, openings));
        return opening.then_some(SetInWall::Opening);
    }
    if cx.row_table.as_deref() != Some(BuildingDef::TABLE) {
        return None;
    }
    if pointer == field!(BuildingDef, door) {
        return Some(SetInWall::Opening);
    }
    pointer
        .strip_prefix(field!(BuildingDef, windows))
        .filter(|within| *within == field!(SpacedWindows, prop))
        .map(|_| SetInWall::Window)
}

/// Whether `pointer` leads to a field of an entry of a list named as `list` is.
fn is_entry_of(pointer: &str, list: &str) -> bool {
    let within = pointer.rsplit_once('/').map(|(entry, _)| entry);
    let holder = within.and_then(|entry| entry.rsplit_once('/'));
    holder.is_some_and(|(holder, _)| holder.ends_with(list))
}
