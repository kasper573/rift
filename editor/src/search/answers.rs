//! What answers a search, in groups, the best of each first.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use engine::core::content::{ContentFile, SETTINGS_FILE, name_of, parent_of};
use engine::systems::messages::Messages;
use ui::glyph::phosphor;

use super::commands::SearchCommand;
use super::entries::{FileEntries, Held, HeldRow};
use super::fields::{SearchedField, every_field};
use super::index::{GameIndex, ShownName};
use super::matching::{Found, Typed, find, folded, narrows};
use crate::app::Editor;
use crate::icons::{self, KindIcon};
use crate::landing::PagePlace;
use crate::lists::{self, EditorList};
use crate::names::title_of_file;
use crate::project::Project;
use crate::project::files::FolderIndex;
use crate::rules;
use crate::schema;
use crate::tabs::{EditorPage, shown_path};

/// The groups answers stand in, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerSort {
    Things,
    Fields,
    Words,
    Rows,
    Commands,
    /// The names nearest what was typed, where nothing answers it.
    Nearest,
}

impl AnswerSort {
    pub fn title(self) -> &'static str {
        match self {
            AnswerSort::Things => "Things",
            AnswerSort::Fields => "Settings and fields",
            AnswerSort::Words => "Words",
            AnswerSort::Rows => "Rows and steps",
            AnswerSort::Commands => "Commands",
            AnswerSort::Nearest => "Nearest names",
        }
    }
}

/// The answers of one sort, the best first: as many as were asked for of all there are.
#[derive(Clone, Debug)]
pub struct SearchGroup {
    pub sort: AnswerSort,
    pub answers: Vec<SearchAnswer>,
    pub count: usize,
}

#[derive(Clone, Debug)]
pub struct SearchAnswer {
    pub name: String,
    /// What it answers with, where its name alone doesn't: the text, or the row in words.
    pub said: Option<String>,
    /// What it is and where it stands.
    pub detail: String,
    /// The kind of the thing it is or is in, by the word for one.
    pub kind: Option<String>,
    pub icon: KindIcon,
    /// The file whose picture stands for it.
    pub pictured: Option<String>,
    pub leads: SearchLead,
}

/// What an answer opens or does.
#[derive(Clone, Debug, PartialEq)]
pub enum SearchLead {
    Page(EditorPage),
    At(PagePlace),
    Field(SearchedField),
    Command(SearchCommand),
}

/// How well something answers: the less, the better.
type Rank = (u8, String);

/// The answers of a sort as they are ranked, each made only once it is asked for.
struct Ranked<T> {
    sort: AnswerSort,
    found: Vec<(Rank, T)>,
}

impl<T> Ranked<T> {
    fn new(sort: AnswerSort) -> Ranked<T> {
        Ranked {
            sort,
            found: Vec::new(),
        }
    }

    fn group(
        mut self,
        most: usize,
        answer: impl Fn(T) -> Option<SearchAnswer>,
    ) -> Option<SearchGroup> {
        self.found.sort_by(|(a, _), (b, _)| a.cmp(b));
        let count = self.found.len();
        let answers: Vec<SearchAnswer> = self
            .found
            .into_iter()
            .take(most)
            .filter_map(|(_, found)| answer(found))
            .collect();
        (count > 0).then_some(SearchGroup {
            sort: self.sort,
            answers,
            count,
        })
    }
}

/// What answers `text` in the open game as its files stand, at most `most` of each sort.
pub(super) fn all(
    editor: &mut Editor,
    text: &str,
    most: impl Fn(AnswerSort) -> usize,
) -> Vec<SearchGroup> {
    let Some(typed) = Typed::of(text) else {
        return Vec::new();
    };
    let commands = commands(editor, &typed, most(AnswerSort::Commands));
    let loaded = editor
        .project
        .as_ref()
        .map(|project| editor.names.of(project));
    let Some(project) = &editor.project else {
        return commands.into_iter().collect();
    };
    let folder = project.files.index();
    let index = editor.search.index.get().map(|index| &**index);
    // Until the game is read, its things are found by the names it loaded with.
    let names = match index {
        Some(index) => Names::Read(index),
        None => Names::Loaded(loaded.unwrap_or_default()),
    };
    let asked = Asked {
        project,
        folder: &folder,
        names: &names,
        typed: &typed,
        outrun: index.map_or_default(|index| index.outrun(&project.files)),
    };
    let mut groups = Vec::new();
    groups.extend(asked.things(most(AnswerSort::Things)));
    groups.extend(asked.fields(editor, most(AnswerSort::Fields)));
    if let Some(index) = index {
        groups.extend(asked.words(index, most(AnswerSort::Words)));
        groups.extend(asked.rows(index, most(AnswerSort::Rows)));
    }
    groups.extend(commands);
    if groups.is_empty() {
        groups.extend(asked.nearest());
    }
    groups
}

/// Whether `command` is called `text`, typed whole.
pub(super) fn called(answer: &SearchAnswer, text: &str) -> bool {
    matches!(answer.leads, SearchLead::Command(_)) && folded(&answer.name) == folded(text.trim())
}

fn commands(editor: &Editor, typed: &Typed, most: usize) -> Option<SearchGroup> {
    let mut ranked = Ranked::new(AnswerSort::Commands);
    for (name, command) in SearchCommand::every(editor) {
        let plain = folded(&name);
        let starts = |word: &String| find(&plain, word) == Some(Found::Start);
        if typed.words.iter().all(starts) {
            let tier = u8::from(!plain.starts_with(&typed.whole)) + u8::from(plain != typed.whole);
            ranked.found.push(((tier, String::new()), (name, command)));
        }
    }
    ranked.group(most, |(name, command)| {
        Some(SearchAnswer {
            name,
            said: None,
            detail: command.leads().to_owned(),
            kind: None,
            icon: command.icon(),
            pictured: None,
            leads: SearchLead::Command(command),
        })
    })
}

/// What the things of the game are called: as their files say, once those are read.
enum Names<'a> {
    Read(&'a GameIndex),
    Loaded(std::sync::Arc<HashMap<String, String>>),
}

impl Names<'_> {
    /// The rows of the rules, which are told apart only once their file is read.
    fn listed(&self) -> impl Iterator<Item = &str> {
        let index = match self {
            Names::Read(index) => Some(index),
            Names::Loaded(_) => None,
        };
        index.into_iter().flat_map(|index| index.listed())
    }

    fn place_in_rules(&self, path: &str) -> Option<PagePlace> {
        match self {
            Names::Read(index) => index.place_in_rules(path),
            Names::Loaded(_) => None,
        }
    }

    fn shown(&self, path: &str) -> Option<Cow<'_, ShownName>> {
        match self {
            Names::Read(index) => index.names().get(path).map(Cow::Borrowed),
            Names::Loaded(_) => Some(Cow::Owned(ShownName::of(path, self.of(path)))),
        }
    }

    fn of(&self, path: &str) -> String {
        match self {
            Names::Read(index) => index.name_of(path),
            Names::Loaded(names) => names
                .get(path)
                .cloned()
                .unwrap_or_else(|| title_of_file(path)),
        }
    }
}

/// A search under way over the files as they stand.
struct Asked<'a> {
    project: &'a Project,
    folder: &'a FolderIndex,
    names: &'a Names<'a>,
    typed: &'a Typed,
    /// The things that may go by another name than the one they were read by.
    outrun: HashSet<&'a str>,
}

/// What a thing whose words or rows answer is told by.
struct Told {
    name: String,
    folded: String,
    kind: Option<ThingKind>,
    icon: KindIcon,
}

/// What the things of a kind are called: one of them, and the words they narrow by.
struct ThingKind {
    one: String,
    words: String,
}

impl ThingKind {
    fn of(folder: &FolderIndex, path: &str) -> Option<ThingKind> {
        if let Some((table, _)) = rules::row_of(path) {
            return Some(ThingKind::listed(table));
        }
        let EditorList { one, title, .. } = lists::list_of(folder, path)?;
        Some(ThingKind::new((*one).to_owned(), title))
    }

    /// The kind of the rows of `table` in the rules.
    fn listed(table: &str) -> ThingKind {
        ThingKind::new(rules::one(table), &schema::title(table))
    }

    fn new(one: String, title: &str) -> ThingKind {
        ThingKind {
            words: folded(&format!("{one} {title}")),
            one,
        }
    }
}

fn icon_of(folder: &FolderIndex, path: &str) -> KindIcon {
    match rules::row_of(path) {
        Some((table, _)) => icons::of_table(table),
        None => icons::of_file(folder, path),
    }
}

impl Asked<'_> {
    fn things(&self, most: usize) -> Option<SearchGroup> {
        let mut ranked = Ranked::new(AnswerSort::Things);
        let content = self.folder.content.values().flatten();
        let media = self.folder.media.iter().chain(&self.folder.notes);
        let every = content
            .map(|path| (path.as_str(), false))
            .chain(self.names.listed().map(|path| (path, false)))
            .chain(media.map(|path| (path.as_str(), true)));
        for (path, media) in every {
            let named = self.names.shown(path);
            let Some(named) = named.filter(|_| !self.outrun.contains(path)) else {
                continue;
            };
            if let Some(tier) = self.thing_tier(path, &named) {
                let after = if media && tier > 0 { FILES_AFTER } else { 0 };
                let order = named.folded.clone();
                ranked.found.push(((tier + after, order), path));
            }
        }
        ranked.group(most, |path| self.thing(path))
    }

    /// How well the thing at `path`, called `name`, answers: by its whole path, by its name, by
    /// its file's, or by its kind.
    fn thing_tier(&self, path: &str, named: &ShownName) -> Option<u8> {
        let Typed { words, whole } = self.typed;
        if named.path == *whole || shown_path(&named.path) == whole {
            return Some(0);
        }
        let name = &named.folded;
        let kind = || {
            let kind = ThingKind::of(self.folder, path);
            kind.map_or_else(String::new, |kind| kind.words)
        };
        let mut kind_of = None;
        let mut worst = 0;
        for word in words {
            let tier = match (find(name, word), find(&named.file, word)) {
                (Some(Found::Start), _) => 0,
                (Some(Found::Inside), _) => 1,
                (None, Some(_)) => 2,
                (None, None) if word.contains('/') && named.path.contains(word.as_str()) => 2,
                (None, None) if narrows(kind_of.get_or_insert_with(kind), word) => continue,
                (None, None) => return None,
            };
            worst = worst.max(tier);
        }
        let called = words.iter().any(|word| named.holds(word).is_some());
        Some(match worst {
            _ if name == whole => 1,
            _ if name.starts_with(whole.as_str()) => 2,
            _ if !called => 6,
            tier => 3 + tier,
        })
    }

    fn thing(&self, path: &str) -> Option<SearchAnswer> {
        let kind = ThingKind::of(self.folder, path).map(|kind| kind.one);
        let said = capital(kind.as_deref().unwrap_or("file"));
        let listed = self.names.place_in_rules(path);
        let detail = match name_of(parent_of(path)) {
            "" => said,
            _ if listed.is_some() => said,
            group => format!("{said} · {group}"),
        };
        let leads = match listed {
            Some(place) => SearchLead::At(place),
            None => SearchLead::Page(EditorPage::of_file(&self.project.files, path)?),
        };
        Some(SearchAnswer {
            name: self.names.of(path),
            said: None,
            detail,
            kind,
            icon: icon_of(self.folder, path),
            pictured: Some(path.to_owned()),
            leads,
        })
    }

    fn fields(&self, editor: &Editor, most: usize) -> Option<SearchGroup> {
        let mut ranked = Ranked::new(AnswerSort::Fields);
        for (at, entry) in every_field(editor.shapes).iter().enumerate() {
            let mut own = None;
            let answered = self.typed.words.iter().all(|word| {
                let found = find(&entry.folded, word);
                own = own.max(found);
                found.is_some() || narrows(&entry.within_folded, word)
            });
            let Some(own) = own.filter(|_| answered) else {
                continue;
            };
            let tier = if entry.folded == self.typed.whole {
                0
            } else {
                1 + own as u8
            };
            // Those of the settings stand before those of a kind, and a kind's own before those
            // of its modules.
            let order = format!("{}{at:06}", u8::from(entry.field.module.is_some()));
            ranked.found.push(((tier, order), entry));
        }
        ranked.group(most, |entry| {
            let table = entry.field.table;
            let icon = table.map_or(EditorPage::Game.icon(), icons::of_table);
            Some(SearchAnswer {
                name: entry.label.clone(),
                said: Some(entry.within.clone()),
                detail: "Opens at its field".to_owned(),
                kind: table.and_then(kind_of_table),
                icon,
                pictured: None,
                leads: SearchLead::Field(entry.field.clone()),
            })
        })
    }

    fn told(&self, index: &GameIndex, entries: &FileEntries) -> Told {
        let thing = index.owner_of(&entries.thing);
        let name = page_name(thing).map_or_else(|| index.name_of(thing), str::to_owned);
        Told {
            folded: folded(&name),
            kind: ThingKind::of(self.folder, thing),
            icon: icon_of(self.folder, thing),
            name,
        }
    }

    fn words(&self, index: &GameIndex, most: usize) -> Option<SearchGroup> {
        let mut ranked = Ranked::new(AnswerSort::Words);
        for (file, entries) in self.standing(index) {
            let mut told = None;
            for text in &entries.texts {
                let own: Vec<Option<Found>> = self
                    .typed
                    .words
                    .iter()
                    .map(|word| find(&text.folded, word))
                    .collect();
                if own.iter().all(Option::is_none) {
                    continue;
                }
                let told = told.get_or_insert_with(|| self.told(index, entries));
                let labels = [Some(&text.field), text.under.as_ref()];
                let Some(worst) = self.worst(&own, told, &labels) else {
                    continue;
                };
                let rank = (worst, told.folded.clone());
                ranked.found.push((rank, (file, entries, text)));
            }
        }
        ranked.group(most, |(file, entries, text)| {
            let mut told = self.told(index, entries);
            told.icon = QUOTE;
            let place = PagePlace {
                file: file.to_owned(),
                pointer: text.pointer.clone(),
            };
            let under = text.under.as_ref().unwrap_or(&text.field);
            let said = Some(text.text.clone());
            Some(self.stands(index, entries, told, said, Some(under), place))
        })
    }

    fn rows(&self, index: &GameIndex, most: usize) -> Option<SearchGroup> {
        let called: Vec<HashMap<&str, (Found, bool)>> = self
            .typed
            .words
            .iter()
            .map(|word| self.called(index, word))
            .collect();
        let mut ranked = Ranked::new(AnswerSort::Rows);
        for (file, entries) in self.standing(index) {
            let mut told = None;
            for row in entries.rows.iter().filter(|row| self.stands_by_name(row)) {
                let own: Vec<Option<Found>> = self
                    .typed
                    .words
                    .iter()
                    .zip(&called)
                    .map(|(word, called)| best_of(row, word, called))
                    .collect();
                if own.iter().all(Option::is_none) {
                    continue;
                }
                let told = told.get_or_insert_with(|| self.told(index, entries));
                let labels = [Some(&row.verb), row.under.as_ref()];
                let Some(worst) = self.worst(&own, told, &labels) else {
                    continue;
                };
                let exact = row.holds.iter().any(|held| match held {
                    Held::Thing(path) => called[0].get(path.as_str()).is_some_and(|(_, is)| *is),
                    Held::Named { folded, .. } => *folded == self.typed.whole,
                    Held::Media(_) | Held::Number(_) => false,
                });
                let picture = |held: &Held| matches!(held, Held::Media(_) | Held::Number(_));
                let tier = if exact { 0 } else { 1 + worst };
                let tier = if row.holds.iter().all(picture) {
                    tier + 8
                } else if entries.scene {
                    tier + 4
                } else {
                    tier
                };
                let rank = (tier, told.folded.clone());
                ranked.found.push((rank, (file, entries, row)));
            }
        }
        ranked.group(most, |(file, entries, row)| {
            let told = self.told(index, entries);
            let place = PagePlace {
                file: file.to_owned(),
                pointer: row.pointer.clone(),
            };
            let said = Some(in_words(index, row));
            Some(self.stands(index, entries, told, said, row.under.as_ref(), place))
        })
    }

    /// What the files that stand as they were read hold, but for those told by the name of a thing
    /// that may have lost it.
    fn standing<'i>(
        &'i self,
        index: &'i GameIndex,
    ) -> impl Iterator<Item = (&'i str, &'i FileEntries)> {
        index
            .standing(&self.project.files)
            .filter(|(_, entries)| !self.outrun.contains(index.owner_of(&entries.thing)))
    }

    fn stands_by_name(&self, row: &HeldRow) -> bool {
        self.outrun.is_empty()
            || row.holds.iter().all(|held| match held {
                Held::Thing(path) => !self.outrun.contains(path.as_str()),
                Held::Media(_) | Held::Named { .. } | Held::Number(_) => true,
            })
    }

    /// The things called by `word`, each with how, and whether it is called just what was typed.
    fn called<'i>(&self, index: &'i GameIndex, word: &str) -> HashMap<&'i str, (Found, bool)> {
        index
            .names()
            .iter()
            .filter_map(|(path, named)| {
                let found = named.holds(word)?;
                Some((path.as_str(), (found, named.folded == self.typed.whole)))
            })
            .collect()
    }

    /// How the worst found of the typed words stands, each in what answers or, where it isn't
    /// `own`ed there, in what tells where it stands: none where a word is found in neither.
    fn worst(&self, own: &[Option<Found>], told: &Told, labels: &[Option<&String>]) -> Option<u8> {
        let mut worst = 0;
        for (word, own) in self.typed.words.iter().zip(own) {
            let tier = match own {
                Some(Found::Start) => 0,
                Some(Found::Inside) => 1,
                None => {
                    let labelled = labels
                        .iter()
                        .flatten()
                        .any(|label| narrows(&folded(label), word));
                    let of_kind = told.kind.as_ref();
                    let stands = labelled
                        || of_kind.is_some_and(|kind| narrows(&kind.words, word))
                        || find(&told.folded, word).is_some();
                    if !stands {
                        return None;
                    }
                    2
                }
            };
            worst = worst.max(tier);
        }
        Some(worst)
    }

    fn stands(
        &self,
        index: &GameIndex,
        entries: &FileEntries,
        told: Told,
        said: Option<String>,
        under: Option<&String>,
        place: PagePlace,
    ) -> SearchAnswer {
        let thing = index.owner_of(&entries.thing).to_owned();
        let kind = told.kind.map(|kind| kind.one);
        let of = match thing.as_str() {
            SETTINGS_FILE => "Game".to_owned(),
            _ => capital(kind.as_deref().unwrap_or("file")),
        };
        SearchAnswer {
            name: told.name,
            said,
            detail: match under {
                Some(under) => format!("{of} · {under}"),
                None => of,
            },
            kind,
            icon: told.icon,
            pictured: Some(thing),
            leads: SearchLead::At(place),
        }
    }

    /// The things whose names are nearest what was typed, where a slip of the hand may have made
    /// the difference.
    fn nearest(&self) -> Option<SearchGroup> {
        let typed = &self.typed.whole;
        let slips = (typed.chars().count() / 3).clamp(1, 3);
        let mut ranked = Ranked::new(AnswerSort::Nearest);
        let mut names = HashSet::new();
        let mut near: BTreeMap<(usize, String), &str> = BTreeMap::new();
        let content = self.folder.content.values().flatten().map(String::as_str);
        for path in content.chain(self.names.listed()) {
            let name = folded(&self.names.of(path));
            let far = std::iter::once(name.as_str())
                .chain(name.split_whitespace())
                .map(|part| strsim::osa_distance(part, typed))
                .min();
            if let Some(far) = far.filter(|far| *far <= slips) {
                near.entry((far, name)).or_insert(path);
            }
        }
        for ((far, name), path) in near {
            if names.insert(name.clone()) && names.len() <= NEAREST {
                ranked.found.push(((far as u8, name), path));
            }
        }
        ranked.group(NEAREST, |path| self.thing(path))
    }
}

/// How far the files things are made of stand after the things themselves.
const FILES_AFTER: u8 = 10;

/// How many of the names nearest what was typed are offered.
const NEAREST: usize = 3;

fn best_of(row: &HeldRow, word: &str, called: &HashMap<&str, (Found, bool)>) -> Option<Found> {
    let found = row.holds.iter().filter_map(|held| match held {
        Held::Thing(path) | Held::Media(path) => called.get(path.as_str()).map(|(found, _)| *found),
        Held::Named { folded, .. } => find(folded, word),
        Held::Number(_) => None,
    });
    found.min()
}

/// What `row` does, in words: what it is, then what it names, its numbers last.
fn in_words(index: &GameIndex, row: &HeldRow) -> String {
    let said = |held: &Held| match held {
        Held::Thing(path) | Held::Media(path) => index.name_of(path),
        Held::Named { name, .. } => name.clone(),
        Held::Number(number) => number.clone(),
    };
    let order = |held: &&Held| match held {
        Held::Thing(_) => 0,
        Held::Named { .. } => 1,
        Held::Number(_) => 2,
        Held::Media(_) => 3,
    };
    let mut held: Vec<&Held> = row.holds.iter().collect();
    held.sort_by_key(order);
    let held: Vec<String> = held.into_iter().map(said).collect();
    let mut words = held.join(" · ");
    if !row.verb.is_empty() {
        words = format!("{}: {words}", row.verb);
    }
    if row.alike > 1 {
        words = format!("{words} × {}", row.alike);
    }
    words
}

/// What the page of a file that is no thing goes by.
fn page_name(file: &str) -> Option<&'static str> {
    if file == SETTINGS_FILE {
        return Some("Settings");
    }
    (engine::core::content::table_of(file) == Some(Messages::TABLE)).then_some("Text")
}

fn kind_of_table(table: &str) -> Option<String> {
    if rules::lists(table) {
        return Some(rules::one(table));
    }
    lists::list_of_kind(table).map(|list| list.one.to_owned())
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// The icon of words somebody reads, where what holds them has no picture.
const QUOTE: KindIcon = KindIcon::plain(phosphor::QUOTES);
