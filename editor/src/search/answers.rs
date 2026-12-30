//! What answers a search, in groups, the best of each first.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use engine::core::content::{ContentFile, SETTINGS_FILE, parent_of};
use engine::core::work::OffFrame;
use engine::systems::messages::Messages;
use ui::find::{Nearness, Sought, SoughtWord, folded};
use ui::glyph::phosphor;

use super::commands::SearchCommand;
use super::entries::{FileEntries, Held, HeldRow};
use super::fields::{SearchedField, every_field};
use super::index::{GameIndex, ShownName, ThingKind};
use crate::app::Editor;
use crate::icons::{self, KindIcon};
use crate::landing::PagePlace;
use crate::lists;
use crate::names::title_of_file;
use crate::project::ProjectFiles;
use crate::project::files::FolderIndex;
use crate::rules;
use crate::schema::SchemaShapes;
use crate::tabs::EditorPage;

/// The groups answers stand in, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerSort {
    Things,
    Fields,
    Words,
    Rows,
    Commands,
}

impl AnswerSort {
    pub fn title(self) -> &'static str {
        match self {
            AnswerSort::Things => "Things",
            AnswerSort::Fields => "Settings and fields",
            AnswerSort::Words => "Words",
            AnswerSort::Rows => "Rows and steps",
            AnswerSort::Commands => "Commands",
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
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank<'r> {
    /// Which of the answers of its sort it is among, whatever it is called.
    among: u8,
    near: Reverse<Nearness>,
    /// The shorter of two names as near is the more of what was typed.
    length: usize,
    name: Cow<'r, str>,
}

impl<'r> Rank<'r> {
    fn of(among: u8, near: Nearness, name: Cow<'r, str>) -> Rank<'r> {
        Rank {
            among,
            near: Reverse(near),
            length: name.chars().count(),
            name,
        }
    }
}

/// The answers of a sort as they are ranked, each made only once it is asked for.
struct Ranked<'r, T> {
    sort: AnswerSort,
    /// Each with how many were found before it, which orders those that answer as well.
    found: Vec<(Rank<'r>, usize, T)>,
}

impl<'r, T> Ranked<'r, T> {
    fn new(sort: AnswerSort) -> Ranked<'r, T> {
        Ranked {
            sort,
            found: Vec::new(),
        }
    }

    fn push(&mut self, rank: Rank<'r>, found: T) {
        self.found.push((rank, self.found.len(), found));
    }

    fn group(
        mut self,
        most: usize,
        answer: impl Fn(T) -> Option<SearchAnswer>,
    ) -> Option<SearchGroup> {
        let best = self.found.iter().map(|(rank, ..)| rank.near.0).max()?;
        self.found
            .retain(|(rank, ..)| rank.near.0.compares_to(best));
        let count = self.found.len();
        let best_first = |(a, a_at, _): &(Rank, usize, T), (b, b_at, _): &(Rank, usize, T)| {
            (a, a_at).cmp(&(b, b_at))
        };
        if most < count {
            self.found.select_nth_unstable_by(most, best_first);
            self.found.truncate(most);
        }
        self.found.sort_unstable_by(best_first);
        let answers: Vec<SearchAnswer> = self
            .found
            .into_iter()
            .filter_map(|(_, _, found)| answer(found))
            .collect();
        (count > 0).then_some(SearchGroup {
            sort: self.sort,
            answers,
            count,
        })
    }
}

/// What a search is answered from: the open game and the commands, as they stood when it was asked.
pub(super) struct SearchedGame {
    files: ProjectFiles,
    index: Option<Arc<GameIndex>>,
    /// What the things of the game were called as it loaded, which they are found by until it is
    /// read.
    loaded: Arc<HashMap<String, String>>,
    shapes: &'static SchemaShapes,
    commands: Vec<(String, SearchCommand)>,
}

impl SearchedGame {
    pub fn of(editor: &Editor) -> Option<SearchedGame> {
        let project = editor.project.as_ref()?;
        Some(SearchedGame {
            files: project.files.clone(),
            index: editor.search.index.get().cloned(),
            loaded: project.overview().names.clone(),
            shapes: editor.shapes,
            commands: SearchCommand::every(editor),
        })
    }

    /// What answers `text`, at most `most` of each sort.
    pub fn answers(
        self,
        text: &str,
        most: impl Fn(AnswerSort) -> usize,
        _: &OffFrame,
    ) -> Vec<SearchGroup> {
        let typed = Sought::of(text);
        if typed.is_nothing() {
            return Vec::new();
        }
        let folder = self.files.index();
        let index = self.index.as_deref();
        let names = index.map_or(Names::Loaded(self.loaded), Names::Read);
        let asked = Asked {
            files: &self.files,
            folder: &folder,
            names: &names,
            typed: &typed,
            outrun: index.map_or_default(|index| index.outrun(&self.files)),
        };
        let mut groups = Vec::new();
        groups.extend(asked.things(most(AnswerSort::Things)));
        groups.extend(asked.fields(self.shapes, most(AnswerSort::Fields)));
        if let Some(index) = index {
            groups.extend(asked.words(index, most(AnswerSort::Words)));
            groups.extend(asked.rows(index, most(AnswerSort::Rows)));
        }
        groups.extend(answering(self.commands, &typed, most(AnswerSort::Commands)));
        groups
    }
}

/// Whether `command` is called `text`, typed whole.
pub(super) fn called(answer: &SearchAnswer, text: &str) -> bool {
    matches!(answer.leads, SearchLead::Command(_)) && folded(&answer.name) == folded(text.trim())
}

fn answering(
    commands: Vec<(String, SearchCommand)>,
    typed: &Sought,
    most: usize,
) -> Option<SearchGroup> {
    let mut ranked = Ranked::new(AnswerSort::Commands);
    for (name, command) in commands {
        if let Some(near) = typed.near(&name) {
            ranked.push(Rank::of(0, near, Cow::default()), (name, command));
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
    Loaded(Arc<HashMap<String, String>>),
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

    fn place_listed(&self, path: &str) -> Option<PagePlace> {
        match self {
            Names::Read(index) => index.place_listed(path),
            Names::Loaded(_) => None,
        }
    }

    fn shown(&self, folder: &FolderIndex, path: &str) -> Option<Cow<'_, ShownName>> {
        match self {
            Names::Read(index) => index.names().get(path).map(Cow::Borrowed),
            Names::Loaded(_) => Some(Cow::Owned(ShownName::of(folder, path, self.of(path)))),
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
    files: &'a ProjectFiles,
    folder: &'a FolderIndex,
    names: &'a Names<'a>,
    typed: &'a Sought,
    /// The things that may go by another name than the one they were read by.
    outrun: HashSet<&'a str>,
}

/// What things that answer as well as each other are put in order by.
fn order_of<'n>(named: &Cow<'n, ShownName>) -> Cow<'n, str> {
    match named {
        Cow::Borrowed(named) => Cow::Borrowed(&named.folded),
        Cow::Owned(named) => Cow::Owned(named.folded.clone()),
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
            let named = self.names.shown(self.folder, path);
            let Some(named) = named.filter(|_| !self.outrun.contains(path)) else {
                continue;
            };
            if let Some((of_kind, near)) = self.near(&named) {
                let among = u8::from(of_kind) + 2 * u8::from(media);
                ranked.push(Rank::of(among, near, order_of(&named)), path);
            }
        }
        ranked.group(most, |path| self.thing(path))
    }

    /// How near the thing `named` tells of is to what was typed, by its name and its kind, and
    /// whether it is by its kind alone.
    fn near(&self, named: &ShownName) -> Option<(bool, Nearness)> {
        let kind = named.kind.as_ref().map_or("", |kind| &kind.words);
        let mut called = false;
        let mut near = Vec::new();
        for word in &self.typed.words {
            match named.near(word) {
                Some(by_name) => {
                    called = true;
                    near.push(by_name);
                }
                None if narrows(kind, word) => near.push(Nearness::WHOLE),
                None => return None,
            }
        }
        Some((!called, Nearness::all_of(&near)))
    }

    fn thing(&self, path: &str) -> Option<SearchAnswer> {
        let kind = ThingKind::of(self.folder, path).map(|kind| kind.one);
        let said = capital(kind.as_deref().unwrap_or("file"));
        let listed = self.names.place_listed(path);
        let folder = parent_of(path);
        let list = lists::list_of(self.folder, path);
        let detail = match list.filter(|_| listed.is_none() && !folder.is_empty()) {
            Some(list) => {
                let group = lists::group_name(self.folder, list, folder);
                format!("{said} · {group}")
            }
            None => said,
        };
        let leads = match listed {
            Some(place) => SearchLead::At(place),
            None => SearchLead::Page(EditorPage::of_file(self.files, path)?),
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

    fn fields(&self, shapes: &'static SchemaShapes, most: usize) -> Option<SearchGroup> {
        let mut ranked = Ranked::new(AnswerSort::Fields);
        for (at, entry) in every_field(shapes).iter().enumerate() {
            let mut own = false;
            let near: Option<Vec<Nearness>> = (self.typed.words.iter())
                .map(|word| {
                    let found = word.near(&entry.folded);
                    own |= found.is_some();
                    found.or(narrows(&entry.within_folded, word).then_some(Nearness::WHOLE))
                })
                .collect();
            let Some(near) = near.filter(|_| own) else {
                continue;
            };
            let place = Cow::Owned(format!("{at:06}"));
            ranked.push(Rank::of(0, Nearness::all_of(&near), place), entry);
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

    /// What the thing whose words or rows `entries` holds is called.
    fn named<'i>(&self, index: &'i GameIndex, entries: &FileEntries) -> Cow<'i, ShownName> {
        let thing = entries.thing.as_str();
        let shown = |name| Cow::Owned(ShownName::of(self.folder, thing, name));
        match (page_name(thing), index.names().get(thing)) {
            (Some(name), _) => shown(name.to_owned()),
            (None, Some(named)) => Cow::Borrowed(named),
            (None, None) => shown(index.name_of(thing)),
        }
    }

    fn words(&self, index: &GameIndex, most: usize) -> Option<SearchGroup> {
        let mut ranked = Ranked::new(AnswerSort::Words);
        for (file, entries) in self.standing(index) {
            let mut named = None;
            for text in &entries.texts {
                let words = self.typed.words.iter();
                let own: Vec<Option<Nearness>> =
                    words.map(|word| word.near_in_text(&text.folded)).collect();
                if own.iter().all(Option::is_none) {
                    continue;
                }
                let named = named.get_or_insert_with(|| self.named(index, entries));
                let labels = [Some(&text.field), text.under.as_ref()];
                let Some(near) = self.near_with(&own, named, &labels) else {
                    continue;
                };
                let rank = Rank::of(0, near, order_of(named));
                ranked.push(rank, (file, entries, text));
            }
        }
        ranked.group(most, |(file, entries, text)| {
            let named = self.named(index, entries);
            let place = PagePlace {
                file: file.to_owned(),
                pointer: text.pointer.clone(),
            };
            let under = text.under.as_ref().unwrap_or(&text.field);
            let said = Some(text.text.clone());
            Some(self.stands(entries, (&named, QUOTE), said, Some(under), place))
        })
    }

    fn rows(&self, index: &GameIndex, most: usize) -> Option<SearchGroup> {
        let called: Vec<HashMap<&str, (Nearness, bool)>> = self
            .typed
            .words
            .iter()
            .map(|word| self.called(index, word))
            .collect();
        let mut ranked = Ranked::new(AnswerSort::Rows);
        let mut own: Vec<Option<Nearness>> = Vec::new();
        for (file, entries) in self.standing(index) {
            let mut named = None;
            for row in entries.rows.iter().filter(|row| self.stands_by_name(row)) {
                own.clear();
                let words = self.typed.words.iter().zip(&called);
                own.extend(words.map(|(word, called)| best_of(row, word, called)));
                if own.iter().all(Option::is_none) {
                    continue;
                }
                let named = named.get_or_insert_with(|| self.named(index, entries));
                let labels = [Some(&row.verb), row.under.as_ref()];
                let Some(near) = self.near_with(&own, named, &labels) else {
                    continue;
                };
                let exact = row.holds.iter().any(|held| match held {
                    Held::Thing(path) => called[0].get(path.as_str()).is_some_and(|(_, is)| *is),
                    Held::Named { folded, .. } => *folded == self.typed.whole,
                    Held::Media(_) | Held::Number(_) => false,
                });
                let picture = |held: &Held| matches!(held, Held::Media(_) | Held::Number(_));
                let among = if row.holds.iter().all(picture) {
                    4
                } else if entries.scene {
                    2
                } else {
                    0
                };
                let rank = Rank::of(among + u8::from(!exact), near, order_of(named));
                ranked.push(rank, (file, entries, row));
            }
        }
        ranked.group(most, |(file, entries, row)| {
            let named = self.named(index, entries);
            let icon = icon_of(self.folder, &entries.thing);
            let place = PagePlace {
                file: file.to_owned(),
                pointer: row.pointer.clone(),
            };
            let said = Some(in_words(index, row));
            Some(self.stands(entries, (&named, icon), said, row.under.as_ref(), place))
        })
    }

    /// What the files that stand as they were read hold, but for those told by the name of a thing
    /// that may have lost it.
    fn standing<'i>(
        &'i self,
        index: &'i GameIndex,
    ) -> impl Iterator<Item = (&'i str, &'i FileEntries)> {
        index
            .standing(self.files)
            .filter(|(_, entries)| !self.outrun.contains(entries.thing.as_str()))
    }

    fn stands_by_name(&self, row: &HeldRow) -> bool {
        self.outrun.is_empty()
            || row.holds.iter().all(|held| match held {
                Held::Thing(path) => !self.outrun.contains(path.as_str()),
                Held::Media(_) | Held::Named { .. } | Held::Number(_) => true,
            })
    }

    /// The things called by `word`, each with how, and whether it is called just what was typed.
    fn called<'i>(
        &self,
        index: &'i GameIndex,
        word: &SoughtWord,
    ) -> HashMap<&'i str, (Nearness, bool)> {
        index
            .names()
            .iter()
            .filter_map(|(path, named)| {
                let found = named.near(word)?;
                Some((path.as_str(), (found, named.folded == self.typed.whole)))
            })
            .collect()
    }

    /// How near the typed words are, each in what answers or, where it isn't `own`ed there, in what
    /// tells where it stands: none where a word is found in neither.
    fn near_with(
        &self,
        own: &[Option<Nearness>],
        named: &ShownName,
        labels: &[Option<&String>],
    ) -> Option<Nearness> {
        let words = self.typed.words.iter().zip(own);
        let near: Option<Vec<Nearness>> = words
            .map(|(word, own)| {
                let of_kind = named.kind.as_ref().map(|kind| kind.words.as_str());
                let labels = labels.iter().flatten().map(|label| folded(label));
                let labelled = || {
                    of_kind.is_some_and(|kind| narrows(kind, word))
                        || labels.into_iter().any(|label| narrows(&label, word))
                };
                own.or_else(|| labelled().then_some(Nearness::WHOLE))
                    .or_else(|| named.near(word))
            })
            .collect();
        near.map(|near| Nearness::all_of(&near))
    }

    fn stands(
        &self,
        entries: &FileEntries,
        (named, icon): (&ShownName, KindIcon),
        said: Option<String>,
        under: Option<&String>,
        place: PagePlace,
    ) -> SearchAnswer {
        let thing = entries.thing.clone();
        let kind = named.kind.as_ref().map(|kind| kind.one.clone());
        let of = match thing.as_str() {
            SETTINGS_FILE => "Game".to_owned(),
            _ => capital(kind.as_deref().unwrap_or("file")),
        };
        SearchAnswer {
            name: named.name.clone(),
            said,
            detail: match under {
                Some(under) => format!("{of} · {under}"),
                None => of,
            },
            kind,
            icon,
            pictured: Some(thing),
            leads: SearchLead::At(place),
        }
    }
}

/// The least that is typed of a word that narrows by what a thing is, such as its kind: less
/// would be found in most of what there is.
const NARROWS: usize = 3;

/// Whether `word` begins one of the words of `label`, which tells what a thing is rather than what
/// it is called.
fn narrows(label: &str, word: &SoughtWord) -> bool {
    let word = word.word.as_str();
    let mut words = label.split(|letter: char| !letter.is_alphanumeric());
    word.chars().count() >= NARROWS && words.any(|one| one.starts_with(word))
}

fn best_of(
    row: &HeldRow,
    word: &SoughtWord,
    called: &HashMap<&str, (Nearness, bool)>,
) -> Option<Nearness> {
    let found = row.holds.iter().filter_map(|held| match held {
        Held::Thing(path) | Held::Media(path) => called.get(path.as_str()).map(|(found, _)| *found),
        Held::Named { folded, .. } => word.near(folded),
        Held::Number(_) => None,
    });
    found.max()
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
    lists::list_of_kind(table).map(|_| lists::one_of_kind(table))
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// The icon of words somebody reads, where what holds them has no picture.
const QUOTE: KindIcon = KindIcon::plain(phosphor::QUOTES);
