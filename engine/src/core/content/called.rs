//! What the things of a game folder are called, read from the few files texts name.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Map, Value};

use super::files::{RULES_FILE, fields_file, fields_text};
use super::load::ContentFolder;
use super::rows::NamedRow;

/// The places in the thing at a path of a folder that players read the names of, by those names.
pub type PlacesOf = fn(&dyn ContentFolder, &str) -> Vec<String>;

/// How the things of a type players read the name of are named.
#[derive(Clone, Copy)]
pub(super) struct NamedKind {
    /// Where among the fields of one its name and the forms of it stand.
    pub holder: &'static str,
    /// The field there that holds the name.
    pub field: &'static str,
    /// What tells the places in one, where it has any.
    pub places: Option<PlacesOf>,
}

/// What a thing states it is called, references unread.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Called {
    pub name: Option<String>,
    pub forms: BTreeMap<String, String>,
}

/// The names of the things of a folder as its files state them, each read once it is asked for.
pub(super) struct ThingNames {
    folder: Arc<dyn ContentFolder>,
    kinds: Arc<HashMap<&'static str, NamedKind>>,
    read: Mutex<HashMap<String, Arc<Called>>>,
    places: Mutex<HashMap<String, Arc<Vec<String>>>>,
    rules: Mutex<Option<Arc<Map<String, Value>>>>,
}

impl ThingNames {
    pub fn new(
        folder: Arc<dyn ContentFolder>,
        kinds: Arc<HashMap<&'static str, NamedKind>>,
    ) -> ThingNames {
        ThingNames {
            folder,
            kinds,
            read: Mutex::default(),
            places: Mutex::default(),
            rules: Mutex::default(),
        }
    }

    /// The names of the things of `folder`, which holds this one's files but for those at `changed`.
    pub fn of_folder(&self, folder: Arc<dyn ContentFolder>, changed: &[String]) -> ThingNames {
        let names = ThingNames::new(folder, self.kinds.clone());
        let stands = |path: &str| !changed.contains(&fields_file(path));
        let mut read = lock(&self.read).clone();
        read.retain(|path, _| stands(path));
        let mut places = lock(&self.places).clone();
        places.retain(|path, _| {
            let mut changed = changed.iter();
            !changed.any(|file| file.strip_prefix(path.as_str()).is_some())
        });
        let rules = lock(&self.rules).clone().filter(|_| stands(RULES_FILE));
        ThingNames {
            read: Mutex::new(read),
            places: Mutex::new(places),
            rules: Mutex::new(rules),
            ..names
        }
    }

    /// Whether the thing at `path` states the same names in `other`'s folder as in this one. The
    /// places in it are none of them: a text reads a place by the very words that name it.
    pub fn alike(&self, other: &ThingNames, kind: NamedKind, path: &str) -> bool {
        self.of_file(kind, path) == other.of_file(kind, path)
    }

    pub fn kind(&self, table: &str) -> Option<NamedKind> {
        self.kinds.get(table).copied()
    }

    /// Whether the folder holds the file of the thing at `path`.
    pub fn holds(&self, path: &str) -> bool {
        self.folder.version(&fields_file(path)).is_some()
    }

    /// The places in the thing at `path` that players read the names of.
    pub fn places_in(&self, kind: NamedKind, path: &str) -> Arc<Vec<String>> {
        let Some(places) = kind.places else {
            return Arc::default();
        };
        let known = lock(&self.places).get(path).cloned();
        known.unwrap_or_else(|| {
            let held = Arc::new(places(self.folder.as_ref(), path));
            lock(&self.places).insert(path.to_owned(), held.clone());
            held
        })
    }

    /// What the file at `path` states its thing is called.
    pub fn of_file(&self, kind: NamedKind, path: &str) -> Arc<Called> {
        let known = lock(&self.read).get(path).cloned();
        known.unwrap_or_else(|| {
            let called = Arc::new(self.stated_in(kind, path).unwrap_or_default());
            lock(&self.read).insert(path.to_owned(), called.clone());
            called
        })
    }

    /// What the row of `table` in the rules that goes by `word` states it is called.
    pub fn of_row(&self, kind: NamedKind, table: &str, word: &str) -> Called {
        let rules = self.rules();
        let rows = rules.get(table).and_then(Value::as_array);
        let row = rows
            .into_iter()
            .flatten()
            .find(|row| NamedRow::deserialize(*row).is_ok_and(|named| named.word == word));
        row.map_or_else(Called::default, |row| called(kind, row))
    }

    fn stated_in(&self, kind: NamedKind, path: &str) -> Option<Called> {
        let file = fields_file(path);
        let text = String::from_utf8(self.folder.read(&file).ok()?).ok()?;
        let fields: Value = serde_json::from_str(&fields_text(&file, &text)).ok()?;
        Some(called(kind, &fields))
    }

    fn rules(&self) -> Arc<Map<String, Value>> {
        let mut held = lock(&self.rules);
        let read = || {
            let bytes = self.folder.read(RULES_FILE).ok()?;
            serde_json::from_slice(&bytes).ok()
        };
        held.get_or_insert_with(|| Arc::new(read().unwrap_or_default()))
            .clone()
    }
}

#[derive(Default, Deserialize)]
struct StatedForms {
    #[serde(default)]
    forms: BTreeMap<String, String>,
}

fn called(kind: NamedKind, fields: &Value) -> Called {
    let Some(holder) = fields.pointer(kind.holder) else {
        return Called::default();
    };
    let name = holder.get(kind.field).and_then(Value::as_str);
    Called {
        name: name
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned),
        forms: StatedForms::deserialize(holder).unwrap_or_default().forms,
    }
}

fn lock<T>(held: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}
