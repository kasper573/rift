use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use engine::core::content::RULES_FILE;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use walkdir::WalkDir;

/// What was renamed between two dumps, for the things of both to be compared under one name.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NameMap {
    /// The new name of each old one: a path, `path#table/word` for a row of a table file, or
    /// `path#field` for a file that became a part of its owner. Whatever else named that file
    /// holds a copy of its own, compared with it alike.
    pub names: BTreeMap<String, String>,
    /// Where the renamed and regrouped fields of a kind stand, old pointer to new, `*` standing
    /// for any index or key. The kind is the one the old name says, here and in the rest of the
    /// map; a whole old name in its place speaks of that one definition, ahead of its kind.
    pub fields: BTreeMap<String, BTreeMap<String, String>>,
    /// What a kind's field is written as now for each word it was written as, by its old pointer.
    pub words: BTreeMap<String, BTreeMap<String, BTreeMap<String, Value>>>,
    /// The fields a kind gained, by their new pointers, with what each holds in a thing that held
    /// nothing of it.
    pub gained: BTreeMap<String, BTreeMap<String, Value>>,
    pub worked_out: Vec<WorkedOutField>,
    /// The areas by their new names, in the order the second dump must have them: the first
    /// dump's order when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub areas: Option<Vec<String>>,
}

/// A field whose form changed by a rule, which the compare counts and doesn't judge.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkedOutField {
    /// The kind the old name says, or the whole old name.
    pub kind: String,
    /// Where the field stood, or where it stands now when it stood nowhere, `*` standing for any
    /// index or key.
    pub field: String,
    /// The rule, for the reader of the report.
    pub rule: String,
}

/// One difference that is meant.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowedDifference {
    /// The definition's new name.
    pub definition: String,
    pub field: String,
    /// The first dump's value, `null` where it has none.
    pub before: Value,
    /// The second dump's value, `null` where it has none.
    pub after: Value,
    pub why: String,
}

/// Prints how the dump in the folder `after` differs from the one in `before`, a line a
/// difference and a count per kind, with the names `map` maps taken for equal: the process's exit
/// code, 0 only when every difference is one the file `allowed` lists. A long value is cut short
/// unless `whole`.
pub fn run(
    (before, after): (&Path, &Path),
    map: Option<&Path>,
    allowed: Option<&Path>,
    whole: bool,
) -> i32 {
    match compare((before, after), map, allowed, whole) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(failure) => {
            eprintln!("{failure}");
            2
        }
    }
}

fn compare(
    (before, after): (&Path, &Path),
    map: Option<&Path>,
    allowed: Option<&Path>,
    whole: bool,
) -> Result<bool, String> {
    let map: NameMap = map.map(read).transpose()?.unwrap_or_default();
    let allowed: Vec<AllowedDifference> = allowed.map(read).transpose()?.unwrap_or_default();
    let (before, after) = (DumpFolder::open(before)?, DumpFolder::open(after)?);
    let rules = Rules::of(&map)?;
    let names = Names::of(&map, &after);

    let mut report = Report::new(&allowed, &map.worked_out, whole);
    compare_areas(&before, &after, &map, &mut report);
    compare_ordered(&before, &after, &names, &mut report);
    for pair in pairs(&before.definitions, &after.definitions, &names, kind_of) {
        compare_pair(&pair, &before, Some(&after), &names, &rules, &mut report)?;
    }
    match (&before.models, &after.models) {
        (Some(before_models), Some(after_models)) => {
            for pair in pairs(before_models, after_models, &names, |_| "models") {
                compare_pair(&pair, &before, None, &names, &Rules::default(), &mut report)?;
            }
        }
        (None, None) => {}
        _ => eprintln!("Only one of the dumps tells of models: theirs are compared by their bytes"),
    }
    for pair in built_pairs(&before, &after, &names) {
        compare_pair(&pair, &before, None, &names, &Rules::default(), &mut report)?;
    }
    Ok(report.finish())
}

/// The product that tells the conditions a definition states by itself, of one character or of the
/// sky, as the trees they are lowered to, by where it states them. It is compared in the
/// definitions, never beside them.
const CONDITIONS: &str = "conditions";

const HEAD_FILE: &str = "dump.json";

/// What the compare reads of a dump's `dump.json`: the rest says which build wrote it.
#[derive(Deserialize)]
struct DumpHead {
    areas: Vec<String>,
    ordered: Option<BTreeMap<String, Vec<String>>>,
}

/// A dump's files by the stems of the names of what they hold.
struct DumpFolder {
    areas: Vec<String>,
    /// The words of the rows of each table whose order means something: none in a dump of a build
    /// that told none.
    ordered: Option<BTreeMap<String, Vec<String>>>,
    definitions: BTreeMap<String, DumpFile>,
    /// None where the dump holds no folder of them, as one of a game without any.
    models: Option<BTreeMap<String, DumpFile>>,
    /// By the product and the stem of the thing it was built from, none for a product built of the
    /// whole game.
    built: BTreeMap<(String, Option<String>), DumpFile>,
}

struct DumpFile {
    name: String,
    path: PathBuf,
}

impl DumpFolder {
    fn open(folder: &Path) -> Result<Self, String> {
        let head: DumpHead = read(&folder.join(HEAD_FILE))?;
        Ok(Self {
            areas: head.areas,
            ordered: head.ordered,
            definitions: json_files(&folder.join("definitions"))?
                .into_iter()
                .map(|(inside, path)| {
                    let name = definition_name(&inside);
                    (stem(&name).to_owned(), DumpFile { name, path })
                })
                .collect(),
            models: (folder.join("models").is_dir())
                .then(|| json_files(&folder.join("models")))
                .transpose()?
                .map(|files| {
                    let named = files.into_iter().map(|(inside, path)| {
                        let name = stem(&inside).to_owned();
                        (name.clone(), DumpFile { name, path })
                    });
                    named.collect()
                }),
            built: json_files(&folder.join("built"))?
                .into_iter()
                .map(|(inside, path)| match inside.split_once('/') {
                    Some((product, thing)) => {
                        let name = definition_name(thing);
                        let key = (product.to_owned(), Some(stem(&name).to_owned()));
                        (key, DumpFile { name, path })
                    }
                    None => {
                        let name = stem(&inside).to_owned();
                        ((name.clone(), None), DumpFile { name, path })
                    }
                })
                .collect(),
        })
    }

    fn definition(&self, name: &str) -> Option<&DumpFile> {
        self.definitions.get(stem(name))
    }

    /// The definition named `name` that `file` keeps, with each condition it states by itself as
    /// the tree it is lowered to: what the condition is, whatever words state it.
    fn defined(&self, name: &str, file: &Path) -> Result<Value, String> {
        let mut value: Value = read(file)?;
        let trees = (CONDITIONS.to_owned(), Some(stem(name).to_owned()));
        if let Some(trees) = self.built.get(&trees) {
            let trees: BTreeMap<String, Value> = read(&trees.path)?;
            for (pointer, tree) in trees {
                let stated = value.pointer_mut(&pointer).ok_or_else(|| {
                    format!("{}: states no condition at {pointer}", file.display())
                })?;
                *stated = tree;
            }
        }
        Ok(value)
    }
}

/// Every JSON file in `folder`, with its path in it.
fn json_files(folder: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(folder) {
        let path = entry.map_err(|error| error.to_string())?.into_path();
        if let Ok(inside) = path.strip_prefix(folder)
            && path
                .extension()
                .is_some_and(|extension| extension == "json")
            && path.is_file()
        {
            files.push((inside.to_string_lossy().replace('\\', "/"), path));
        }
    }
    Ok(files)
}

/// A row lies in a folder named after the table file that holds it, and is named
/// `path#table/word`.
fn definition_name(file: &str) -> String {
    match file.split_once(".json/") {
        Some((table_file, row)) => format!("{table_file}.json#{}", stem(row)),
        None => file.to_owned(),
    }
}

/// A name without its last `.json`: a dump ends every file in one, and so can't tell a file of the
/// game from a folder, whose name has none.
fn stem(name: &str) -> &str {
    name.trim_end_matches(".json")
}

/// The kind a definition's name says: a row's table, else the last word of its stem.
fn kind_of(definition: &str) -> &str {
    if let Some((_, row)) = definition.split_once('#') {
        return row.split('/').next().unwrap_or(row);
    }
    let stem = stem(definition);
    let file = stem.rsplit('/').next().unwrap_or(stem);
    file.rsplit_once('.').map_or(file, |(_, kind)| kind)
}

struct Names<'a> {
    map: &'a BTreeMap<String, String>,
    /// The map's new names by the stems of the old ones.
    stems: BTreeMap<&'a str, &'a str>,
    /// The stems of the second dump's definitions.
    after: BTreeSet<&'a str>,
}

/// Where an old definition went.
struct Home {
    name: String,
    /// Where in the definition of that name it stands, when it became a part of it.
    place: Place,
}

impl<'a> Names<'a> {
    fn of(map: &'a NameMap, after: &'a DumpFolder) -> Self {
        Self {
            map: &map.names,
            stems: map
                .names
                .iter()
                .map(|(old, new)| (stem(old), new.as_str()))
                .collect(),
            after: after.definitions.keys().map(String::as_str).collect(),
        }
    }

    fn home(&self, old: &str) -> Home {
        let new = self.new_name(old);
        if !self.after.contains(stem(&new))
            && let Some((owner, field)) = new.split_once('#')
            && self.after.contains(stem(owner))
        {
            return Home {
                name: owner.to_owned(),
                place: field.split('/').map(Key::literal).collect(),
            };
        }
        Home {
            name: new,
            place: Place::new(),
        }
    }

    /// The new name of the definition or the model `old`, which goes along with the thing it is a
    /// part of: one whose folder it lies in, or whose name it bears with an ending of its own.
    fn new_name(&self, old: &str) -> String {
        let old_stem = stem(old);
        if let Some(new) = self.stems.get(old_stem) {
            return (*new).to_owned();
        }
        old_stem
            .rmatch_indices('/')
            .chain(old_stem.rmatch_indices('.').take(1))
            .find_map(|(end, _)| {
                let new = self.stems.get(&old_stem[..end])?;
                Some(format!("{}{}", stem(new), &old[end..]))
            })
            .unwrap_or_else(|| old.to_owned())
    }

    /// How content names today what it named `old`, where that changed: a row by its word.
    fn reference(&self, old: &str) -> Option<&str> {
        let new = self.map.get(old)?;
        match new.split_once('#') {
            Some((_, row)) if self.after.contains(new.as_str()) => {
                Some(row.rsplit('/').next().unwrap_or(row))
            }
            _ => Some(new),
        }
    }

    /// Whether the values are equal, a name being equal to its new one. An old name that names
    /// nothing any more may stand unchanged: it is an identity, which no rename touches.
    fn same(&self, before: &Value, after: &Value) -> bool {
        match (before, after) {
            // As text, since numbers of different text can be equal, as 0.0 and -0.0 are.
            (Value::Number(before), Value::Number(after)) => {
                before.to_string() == after.to_string()
            }
            (Value::String(before), Value::String(after)) => match self.reference(before) {
                Some(new) => {
                    after == new || (after == before && !self.after.contains(stem(before)))
                }
                None => before == after,
            },
            _ => before == after,
        }
    }

    /// The name `value` is, where that file became a part of what named it.
    fn part_named<'v>(&self, value: &'v Value) -> Option<&'v str> {
        let name = value.as_str()?;
        (self.map.contains_key(name) && !self.home(name).place.is_empty()).then_some(name)
    }

    /// Whether `place` in the definition of the stem `definition` is where `old` went.
    fn is_at_home(&self, old: &str, definition: &str, place: &Place) -> bool {
        let home = self.home(old);
        stem(&home.name) == definition && home.place == *place
    }

    fn same_tree(&self, before: &Tree, after: &Tree) -> bool {
        match (before, after) {
            (Tree::Leaf(before), Tree::Leaf(after)) => self.same(&before.value, &after.value),
            (Tree::Branch(before), Tree::Branch(after)) => {
                before.len() == after.len()
                    && before
                        .iter()
                        .zip(after)
                        .all(|((b, before), (a, after))| b == a && self.same_tree(before, after))
            }
            _ => false,
        }
    }
}

/// What `*` stands for in a pointer of the map.
const ANY: &str = "*";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    /// A place in a list, or the key of a map by numbers, so a list and the map that numbers its
    /// entries hold them at the same places.
    Index(usize),
    Name(String),
}

impl Key {
    fn literal(text: &str) -> Self {
        match text.parse::<usize>() {
            Ok(index) if index.to_string() == text => Self::Index(index),
            _ => Self::Name(text.to_owned()),
        }
    }

    fn is(&self, text: &str) -> bool {
        match self {
            Self::Index(index) => index.to_string() == text,
            Self::Name(name) => name == text,
        }
    }
}

type Place = Vec<Key>;

fn pointer(place: &[Key]) -> String {
    place
        .iter()
        .map(|key| match key {
            Key::Index(index) => format!("/{index}"),
            Key::Name(name) => format!("/{}", name.replace('~', "~0").replace('/', "~1")),
        })
        .collect()
}

struct Pattern(Vec<String>);

impl Pattern {
    fn parse(pointer: &str) -> Result<Self, String> {
        if pointer.is_empty() {
            return Ok(Self(Vec::new()));
        }
        let keys = pointer
            .strip_prefix('/')
            .ok_or_else(|| format!("the name map's pointer {pointer:?} doesn't start with /"))?;
        Ok(Self(
            keys.split('/')
                .map(|key| key.replace("~1", "/").replace("~0", "~"))
                .collect(),
        ))
    }

    fn holds(&self, place: &[Key]) -> bool {
        self.0.len() <= place.len() && self.agrees(place)
    }

    /// Whether the keys that both have agree.
    fn agrees(&self, place: &[Key]) -> bool {
        self.0
            .iter()
            .zip(place)
            .all(|(own, key)| own == ANY || key.is(own))
    }

    fn stars(&self) -> usize {
        self.0.iter().filter(|key| *key == ANY).count()
    }
}

struct Move {
    from: Pattern,
    to: Pattern,
}

impl Move {
    fn apply(&self, place: &[Key]) -> Option<Place> {
        self.from.holds(place).then(|| {
            let mut moved = self.target(place);
            moved.extend_from_slice(&place[self.from.0.len()..]);
            moved
        })
    }

    /// Where the empty list or map at `place` went, when this moves what its entries would hold.
    fn apply_to_entries(&self, place: &[Key]) -> Option<Place> {
        let entries = self.from.0.get(place.len())? == ANY && self.from.agrees(place);
        entries.then(|| self.target(place))
    }

    /// The new place, as far as `place` has keys for its stars.
    fn target(&self, place: &[Key]) -> Place {
        let mut any = self
            .from
            .0
            .iter()
            .zip(place)
            .filter(|(own, _)| *own == ANY)
            .map(|(_, key)| key.clone());
        self.to
            .0
            .iter()
            .map_while(|own| {
                if own == ANY {
                    any.next()
                } else {
                    Some(Key::literal(own))
                }
            })
            .collect()
    }
}

/// The words a field was written with, each with the one it is written with now.
type FieldWords = BTreeMap<String, Value>;

/// The map's fields by kind.
#[derive(Default)]
struct Rules {
    /// The most telling pattern first.
    moves: BTreeMap<String, Vec<Move>>,
    words: BTreeMap<String, Vec<(Pattern, FieldWords)>>,
    /// With each field's value as a tree writes it.
    gained: BTreeMap<String, Vec<(Pattern, String)>>,
    /// With each field's place in the map's list.
    worked_out: BTreeMap<String, Vec<(usize, Pattern)>>,
}

impl Rules {
    fn of(map: &NameMap) -> Result<Self, String> {
        let mut rules = Self::default();
        for (kind, fields) in &map.fields {
            let mut moves = Vec::new();
            for (from, to) in fields {
                let one = Move {
                    from: Pattern::parse(from)?,
                    to: Pattern::parse(to)?,
                };
                if one.from.stars() != one.to.stars() {
                    return Err(format!(
                        "the name map moves {kind} {from} to {to}, which has another number of {ANY}"
                    ));
                }
                moves.push(one);
            }
            moves.sort_by_key(|one| (usize::MAX - one.from.0.len(), one.from.stars()));
            rules.moves.insert(stem(kind).to_owned(), moves);
        }
        for (kind, fields) in &map.words {
            let words = fields
                .iter()
                .map(|(field, words)| Ok((Pattern::parse(field)?, words.clone())))
                .collect::<Result<_, String>>()?;
            rules.words.insert(stem(kind).to_owned(), words);
        }
        for (kind, fields) in &map.gained {
            let gained = fields
                .iter()
                .map(|(field, value)| Ok((Pattern::parse(field)?, Tree::of(value).written())))
                .collect::<Result<_, String>>()?;
            rules.gained.insert(stem(kind).to_owned(), gained);
        }
        for (index, field) in map.worked_out.iter().enumerate() {
            rules
                .worked_out
                .entry(stem(&field.kind).to_owned())
                .or_default()
                .push((index, Pattern::parse(&field.field)?));
        }
        Ok(rules)
    }

    /// What the map says of the definition `old`: what it says of it alone, then of its kind.
    fn of_definition(&self, old: &str) -> DefinitionRules<'_> {
        fn told<'a, T>(by_name: &'a BTreeMap<String, Vec<T>>, old: &str) -> Vec<&'a T> {
            [stem(old), kind_of(old)]
                .into_iter()
                .filter_map(|name| by_name.get(name))
                .flatten()
                .collect()
        }
        DefinitionRules {
            moves: told(&self.moves, old),
            words: told(&self.words, old),
            gained: told(&self.gained, old),
            worked_out: told(&self.worked_out, old),
        }
    }
}

struct DefinitionRules<'a> {
    moves: Vec<&'a Move>,
    words: Vec<&'a (Pattern, BTreeMap<String, Value>)>,
    gained: Vec<&'a (Pattern, String)>,
    worked_out: Vec<&'a (usize, Pattern)>,
}

/// What one name of the second dump holds, and the old things that went there.
struct Pair<'a> {
    name: String,
    /// The stem of the definition it is of, empty for what is built of the whole game.
    definition: String,
    kind: String,
    sources: Vec<(&'a str, Place, &'a Path)>,
    after: Option<&'a Path>,
}

fn pairs<'a>(
    before: &'a BTreeMap<String, DumpFile>,
    after: &'a BTreeMap<String, DumpFile>,
    names: &Names,
    kind_of: impl Fn(&str) -> &str,
) -> Vec<Pair<'a>> {
    let pair = |name: &str, after: Option<&'a Path>| Pair {
        name: name.to_owned(),
        definition: stem(name).to_owned(),
        kind: kind_of(name).to_owned(),
        sources: Vec::new(),
        after,
    };
    let mut pairs: BTreeMap<String, Pair> = after
        .iter()
        .map(|(stem, file)| (stem.clone(), pair(&file.name, Some(&file.path))))
        .collect();
    for file in before.values() {
        let home = names.home(&file.name);
        pairs
            .entry(stem(&home.name).to_owned())
            .or_insert_with(|| pair(&home.name, None))
            .sources
            .push((&file.name, home.place, &file.path));
    }
    pairs.into_values().collect()
}

fn built_pairs<'a>(before: &'a DumpFolder, after: &'a DumpFolder, names: &Names) -> Vec<Pair<'a>> {
    let pair = |product: &str, thing: Option<&str>, after: Option<&'a Path>| {
        let kind = format!("built/{product}");
        Pair {
            name: thing.map_or_else(|| kind.clone(), |thing| format!("{kind}/{thing}")),
            definition: thing.map(stem).unwrap_or_default().to_owned(),
            kind,
            sources: Vec::new(),
            after,
        }
    };
    let mut pairs: BTreeMap<(String, Option<String>), Pair> = after
        .built
        .iter()
        .filter(|((product, _), _)| product != CONDITIONS)
        .map(|((product, thing), file)| {
            let named = thing.as_ref().map(|_| file.name.as_str());
            let key = (product.clone(), thing.clone());
            (key, pair(product, named, Some(&file.path)))
        })
        .collect();
    for ((product, thing), file) in &before.built {
        if product == CONDITIONS {
            continue;
        }
        let home = thing.as_ref().map(|_| names.home(&file.name).name);
        let key = (
            product.clone(),
            home.as_deref().map(|home| stem(home).to_owned()),
        );
        pairs
            .entry(key)
            .or_insert_with(|| pair(product, home.as_deref(), None))
            .sources
            .push((&file.name, Place::new(), &file.path));
    }
    pairs.into_values().collect()
}

fn compare_areas(before: &DumpFolder, after: &DumpFolder, map: &NameMap, report: &mut Report) {
    let expected: Vec<String> = match &map.areas {
        Some(areas) => areas.clone(),
        None => before
            .areas
            .iter()
            .map(|area| map.names.get(area).unwrap_or(area).clone())
            .collect(),
    };
    compare_places((HEAD_FILE, "areas"), &expected, &after.areas, report);
}

fn compare_ordered(before: &DumpFolder, after: &DumpFolder, names: &Names, report: &mut Report) {
    let (before, after) = match (&before.ordered, &after.ordered) {
        (Some(before), Some(after)) => (before, after),
        (None, None) => return,
        _ => {
            eprintln!("Only one of the dumps tells the order of rows: it isn't compared");
            return;
        }
    };
    let tables: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for table in tables {
        let words = |ordered: &BTreeMap<String, Vec<String>>| {
            ordered.get(table).cloned().unwrap_or_default()
        };
        let expected = words(before).into_iter().map(|word| {
            let new = names.new_name(&format!("{RULES_FILE}#{table}/{word}"));
            new.rsplit('/').next().map_or(word, str::to_owned)
        });
        let expected: Vec<String> = expected.collect();
        compare_places((RULES_FILE, table), &expected, &words(after), report);
    }
}

/// Reports each place of the list `list` of `file` that something else stands at.
fn compare_places(
    (file, list): (&str, &str),
    before: &[String],
    after: &[String],
    report: &mut Report,
) {
    let told = |names: &[String], index: usize| {
        let name = names.get(index)?;
        Some(Value::from(name.as_str()).to_string())
    };
    for index in 0..before.len().max(after.len()) {
        let (before, after) = (told(before, index), told(after, index));
        if before != after {
            report.difference(Difference {
                definition: file.to_owned(),
                kind: list.to_owned(),
                field: format!("/{list}/{index}"),
                before,
                after,
            });
        }
    }
}

/// Compares what `old` held with the new thing `pair` pairs it with: a definition of the dump
/// `defined`, or something built where there is none.
fn compare_pair(
    pair: &Pair,
    old: &DumpFolder,
    defined: Option<&DumpFolder>,
    names: &Names,
    rules: &Rules,
    report: &mut Report,
) -> Result<(), String> {
    let after = match (pair.after, defined) {
        (Some(file), Some(new)) => Some(Tree::of(&new.defined(&pair.name, file)?)),
        (Some(file), None) => Some(Tree::of(&read(file)?)),
        (None, _) => None,
    };
    let mut sources = pair
        .sources
        .iter()
        .map(|(name, at, file)| {
            let value = match defined {
                Some(_) => old.defined(name, file)?,
                None => read(file)?,
            };
            Ok(Source::of(name, at.clone(), value, rules))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut taken = 0;
    while let Some(source) = sources.get(taken) {
        let copies = source.copies(pair, old, names, rules, after.as_ref())?;
        sources.extend(copies);
        taken += 1;
    }

    let mut walk = Walk {
        pair,
        names,
        worked_out: BTreeMap::new(),
        report,
    };
    let before = walk.moved(&sources, after.as_ref());
    if let (Some(before), Some(after)) = (&before, &after) {
        walk.find_new_worked_out(&sources, before, after);
    }
    walk.differences(&sources, &mut Place::new(), before.as_ref(), after.as_ref());
    Ok(())
}

/// An old definition that went into the new one being compared.
struct Source<'a> {
    name: &'a str,
    at: Place,
    value: Value,
    rules: DefinitionRules<'a>,
}

impl<'a> Source<'a> {
    fn of(name: &'a str, at: Place, value: Value, rules: &'a Rules) -> Self {
        Self {
            name,
            at,
            value,
            rules: rules.of_definition(name),
        }
    }

    /// The old definitions this one names that became a part of whatever named them, where the
    /// new definition holds something in place of the name. The one at its own home is there
    /// already.
    fn copies(
        &self,
        pair: &Pair,
        old: &'a DumpFolder,
        names: &Names,
        rules: &'a Rules,
        after: Option<&Tree>,
    ) -> Result<Vec<Source<'a>>, String> {
        let mut copied = Vec::new();
        each_leaf(&self.value, &mut Place::new(), &mut |place, value| {
            if let Some(file) = names
                .part_named(value)
                .and_then(|name| old.definition(name))
            {
                let places = self.places(place, value, names, after);
                copied.extend(places.into_iter().map(|place| (file, place)));
            }
        });
        copied
            .into_iter()
            .filter(|(file, place)| {
                !names.is_at_home(&file.name, &pair.definition, place)
                    && after.is_some_and(|after| after.holds_more_at(place))
            })
            .map(|(file, place)| {
                let value = old.defined(&file.name, &file.path)?;
                Ok(Source::of(&file.name, place, value, rules))
            })
            .collect()
    }

    /// Whether the map says anything of where this kind's fields went.
    fn is_mapped(&self) -> bool {
        !self.rules.moves.is_empty() || !self.rules.worked_out.is_empty()
    }

    /// The value at the old `place` as it is written now.
    fn reworded(&self, place: &[Key], value: &Value) -> Value {
        value
            .as_str()
            .and_then(|word| {
                let mut words = self.rules.words.iter();
                let (_, words) =
                    words.find(|(field, _)| field.0.len() == place.len() && field.holds(place))?;
                words.get(word)
            })
            .unwrap_or(value)
            .clone()
    }

    /// Where the value at the old `place` stands in the new definition. An empty list or map
    /// stands wherever the map sends what it would hold.
    fn places(
        &self,
        place: &[Key],
        value: &Value,
        names: &Names,
        after: Option<&Tree>,
    ) -> Vec<Place> {
        let stays = || {
            self.rules
                .moves
                .iter()
                .find_map(|one| one.apply(place))
                .unwrap_or_else(|| place.to_vec())
        };
        let mut places: BTreeSet<Place> = if is_empty(value) {
            self.rules
                .moves
                .iter()
                .filter_map(|one| one.apply_to_entries(place))
                .collect()
        } else {
            BTreeSet::new()
        };
        if places.is_empty() {
            return vec![self.within(stays(), names)];
        }
        let own = self.within(stays(), names);
        places = places
            .into_iter()
            .map(|place| self.within(place, names))
            .collect();
        if after.is_some_and(|after| after.at(&own).is_some()) {
            places.insert(own);
        }
        places.into_iter().collect()
    }

    fn within(&self, place: Place, names: &Names) -> Place {
        let renamed = place.into_iter().map(|key| match key {
            Key::Name(name) => {
                Key::Name(names.reference(&name).map_or(name.clone(), str::to_owned))
            }
            index => index,
        });
        self.at.iter().cloned().chain(renamed).collect()
    }
}

struct Walk<'a, 'r> {
    pair: &'a Pair<'a>,
    names: &'a Names<'a>,
    /// The new places whose form changed by a rule, with the rule's place in the map's list.
    worked_out: BTreeMap<Place, usize>,
    report: &'a mut Report<'r>,
}

impl Walk<'_, '_> {
    /// The old definitions as the one new definition they should have become.
    fn moved(&mut self, sources: &[Source], after: Option<&Tree>) -> Option<Tree> {
        let mut whole: Option<Tree> = None;
        let mut clashes = BTreeSet::new();
        for (index, source) in sources.iter().enumerate() {
            let twin = sources[..index].iter().position(|other| {
                other.at == source.at && !other.is_mapped() && !source.is_mapped()
            });
            if let Some(other) = twin
                && clashes.insert((other, index))
            {
                self.clash(&sources[other], source, &source.at);
            }
            each_leaf(&source.value, &mut Place::new(), &mut |old, value| {
                let places = source.places(old, value, self.names, after);
                if let Some((rule, pattern)) = source
                    .rules
                    .worked_out
                    .iter()
                    .find(|(_, pattern)| pattern.holds(old))
                {
                    let root = &old[..pattern.0.len()];
                    let roots = source.places(root, &Value::Null, self.names, after);
                    for place in &places {
                        let whole = roots.iter().find(|root| place.starts_with(root));
                        self.worked_out
                            .insert(whole.unwrap_or(place).clone(), *rule);
                    }
                }
                for place in places {
                    if self.is_written_out_at(value, &place, after) {
                        continue;
                    }
                    let leaf = Leaf {
                        value: source.reworded(old, value),
                        source: index,
                    };
                    let clash = whole.get_or_insert_default().insert(&place, leaf);
                    if let Err(other) = clash
                        && !self.is_worked_out(&place)
                        && clashes.insert((other, index))
                    {
                        self.clash(&sources[other], source, &place);
                    }
                }
            });
        }
        whole
    }

    fn clash(&mut self, one: &Source, other: &Source, place: &[Key]) {
        self.report.problem(format!(
            "{} and {} both went to {}, and no fields of the map keep them apart",
            one.name,
            other.name,
            spot(&self.pair.name, &pointer(place))
        ));
    }

    /// Whether `value` names a file that became a part of what named it, and is written out at
    /// `place`: the part itself is compared there.
    fn is_written_out_at(&self, value: &Value, place: &Place, after: Option<&Tree>) -> bool {
        self.names.part_named(value).is_some_and(|name| {
            self.names.is_at_home(name, &self.pair.definition, place)
                || after.is_some_and(|after| after.holds_more_at(place))
        })
    }

    fn is_worked_out(&self, place: &[Key]) -> bool {
        (0..=place.len()).any(|length| self.worked_out.contains_key(&place[..length]))
    }

    /// A field that stood nowhere before is worked out where its rule names its new place.
    fn find_new_worked_out(&mut self, sources: &[Source], before: &Tree, after: &Tree) {
        after.each_leaf(&mut Place::new(), &mut |place| {
            for source in sources {
                let Some(inside) = place.strip_prefix(source.at.as_slice()) else {
                    continue;
                };
                for (rule, pattern) in &source.rules.worked_out {
                    let root = &place[..source.at.len() + pattern.0.len().min(inside.len())];
                    if pattern.holds(inside) && before.at(root).is_none() {
                        self.worked_out.entry(root.to_vec()).or_insert(*rule);
                    }
                }
            }
        });
    }

    fn differences(
        &mut self,
        sources: &[Source],
        place: &mut Place,
        before: Option<&Tree>,
        after: Option<&Tree>,
    ) {
        if let Some(rule) = self.worked_out.get(place) {
            let same = match (before, after) {
                (Some(before), Some(after)) => self.names.same_tree(before, after),
                _ => before.is_none() && after.is_none(),
            };
            if !same {
                self.report.worked_out(*rule);
            }
            return;
        }
        if let Some(after) = after
            && before.is_none_or(Tree::is_nothing)
            && self.is_gained(sources, place, after)
        {
            return;
        }
        let nothing = BTreeMap::new();
        let (old, new) = match (before, after) {
            (Some(Tree::Leaf(old)), Some(Tree::Leaf(new)))
                if self.names.same(&old.value, &new.value) =>
            {
                return;
            }
            (Some(Tree::Branch(old)), Some(Tree::Branch(new))) => (old, new),
            (Some(Tree::Branch(old)), None) if self.works_out_below(place) => (old, &nothing),
            (None, Some(Tree::Branch(new))) if self.works_out_below(place) => (&nothing, new),
            _ => {
                self.report.difference(Difference {
                    definition: self.pair.name.clone(),
                    kind: self.pair.kind.clone(),
                    field: pointer(place),
                    before: before.map(Tree::written),
                    after: after.map(Tree::written),
                });
                return;
            }
        };
        for key in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
            place.push(key.clone());
            self.differences(sources, place, old.get(key), new.get(key));
            place.pop();
        }
    }

    /// Whether what the new definition holds at `place` is what the map says a thing that held
    /// nothing of it holds there.
    fn is_gained(&mut self, sources: &[Source], place: &Place, after: &Tree) -> bool {
        let written = after.written();
        let gained = sources.iter().any(|source| {
            place
                .strip_prefix(source.at.as_slice())
                .is_some_and(|inside| {
                    source.rules.gained.iter().any(|(field, value)| {
                        field.0.len() == inside.len() && field.holds(inside) && *value == written
                    })
                })
        });
        self.report.gained += usize::from(gained);
        gained
    }

    fn works_out_below(&self, place: &Place) -> bool {
        self.worked_out
            .range(place.clone()..)
            .next()
            .is_some_and(|(below, _)| below.starts_with(place))
    }
}

/// A JSON value by its places, so values can be put together from several.
enum Tree {
    Branch(BTreeMap<Key, Tree>),
    Leaf(Leaf),
}

/// A value that holds no other: a text, a number, a yes or no, null, or an empty list or map.
struct Leaf {
    value: Value,
    /// Which of the definitions put together it came from.
    source: usize,
}

impl Default for Tree {
    fn default() -> Self {
        Self::Branch(BTreeMap::new())
    }
}

impl Tree {
    fn of(value: &Value) -> Self {
        match value {
            Value::Array(items) if !items.is_empty() => Self::Branch(
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| (Key::Index(index), Self::of(item)))
                    .collect(),
            ),
            Value::Object(fields) if !fields.is_empty() => Self::Branch(
                fields
                    .iter()
                    .map(|(name, field)| (Key::literal(name), Self::of(field)))
                    .collect(),
            ),
            value => Self::Leaf(Leaf {
                value: value.clone(),
                source: 0,
            }),
        }
    }

    fn at(&self, place: &[Key]) -> Option<&Self> {
        place.iter().try_fold(self, |tree, key| match tree {
            Self::Branch(children) => children.get(key),
            Self::Leaf(_) => None,
        })
    }

    /// Whether it holds a list or a map at `place`.
    fn holds_more_at(&self, place: &[Key]) -> bool {
        matches!(self.at(place), Some(Self::Branch(_)))
    }

    fn is_nothing(&self) -> bool {
        matches!(self, Self::Leaf(leaf) if leaf.value.is_null() || is_empty(&leaf.value))
    }

    /// Puts `leaf` at `place`, or says which source already has a value there. Things of one source
    /// that became one are no clash where they hold the same. An empty list or map
    /// gives way to what another source puts in it.
    fn insert(&mut self, place: &[Key], leaf: Leaf) -> Result<(), usize> {
        let mut tree = self;
        for key in place {
            tree = tree.child(key)?;
        }
        match tree {
            Self::Leaf(held) if held.source == leaf.source && held.value == leaf.value => {}
            Self::Leaf(held) if !is_empty(&held.value) && !is_empty(&leaf.value) => {
                return Err(held.source);
            }
            Self::Branch(children) if !children.is_empty() && !is_empty(&leaf.value) => {
                return Err(tree.first_source());
            }
            Self::Leaf(held) if is_empty(&held.value) => *tree = Self::Leaf(leaf),
            Self::Branch(children) if children.is_empty() => *tree = Self::Leaf(leaf),
            Self::Leaf(_) | Self::Branch(_) => {}
        }
        Ok(())
    }

    fn child(&mut self, key: &Key) -> Result<&mut Self, usize> {
        if let Self::Leaf(held) = self {
            if !is_empty(&held.value) {
                return Err(held.source);
            }
            *self = Self::default();
        }
        match self {
            Self::Branch(children) => Ok(children.entry(key.clone()).or_default()),
            Self::Leaf(held) => Err(held.source),
        }
    }

    fn first_source(&self) -> usize {
        match self {
            Self::Leaf(leaf) => leaf.source,
            Self::Branch(children) => children.values().next().map_or(0, Self::first_source),
        }
    }

    fn each_leaf(&self, place: &mut Place, each: &mut impl FnMut(&Place)) {
        match self {
            Self::Leaf(_) => each(place),
            Self::Branch(children) => {
                for (key, child) in children {
                    place.push(key.clone());
                    child.each_leaf(place, each);
                    place.pop();
                }
            }
        }
    }

    fn written(&self) -> String {
        self.value().to_string()
    }

    fn value(&self) -> Value {
        match self {
            Self::Leaf(leaf) => leaf.value.clone(),
            Self::Branch(children) if children.keys().all(|key| matches!(key, Key::Index(_))) => {
                children.values().map(Self::value).collect()
            }
            Self::Branch(children) => Value::Object(
                children
                    .iter()
                    .map(|(key, child)| {
                        let name = match key {
                            Key::Index(index) => index.to_string(),
                            Key::Name(name) => name.clone(),
                        };
                        (name, child.value())
                    })
                    .collect::<Map<_, _>>(),
            ),
        }
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

fn each_leaf(value: &Value, place: &mut Place, each: &mut impl FnMut(&Place, &Value)) {
    match value {
        Value::Array(items) if !items.is_empty() => {
            for (index, item) in items.iter().enumerate() {
                place.push(Key::Index(index));
                each_leaf(item, place, each);
                place.pop();
            }
        }
        Value::Object(fields) if !fields.is_empty() => {
            for (name, field) in fields {
                place.push(Key::literal(name));
                each_leaf(field, place, each);
                place.pop();
            }
        }
        leaf => each(place, leaf),
    }
}

struct Difference {
    definition: String,
    kind: String,
    field: String,
    before: Option<String>,
    after: Option<String>,
}

impl Difference {
    fn said(&self, text: impl Fn(&str) -> String) -> String {
        let text = |value: &Option<String>| value.as_deref().map_or("nothing".to_owned(), &text);
        format!(
            "{}: {} → {}",
            spot(&self.definition, &self.field),
            text(&self.before),
            text(&self.after)
        )
    }
}

/// A field of a definition, or the definition itself where `field` is empty.
fn spot(definition: &str, field: &str) -> String {
    format!("{definition} {field}").trim_end().to_owned()
}

/// The longest value a line shows whole unless all are to be.
const SHOWN: usize = 200;

fn short(value: &str) -> String {
    match value.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}… ({} bytes)", &value[..end], value.len()),
        None => value.to_owned(),
    }
}

/// Prints what is found as it is found, and keeps the counts.
struct Report<'a> {
    allowed: Vec<Allowed<'a>>,
    rules: &'a [WorkedOutField],
    worked_out: BTreeMap<usize, usize>,
    /// How many fields the kinds that gained them hold as the map says.
    gained: usize,
    kinds: BTreeMap<String, KindCount>,
    problems: Vec<String>,
    /// Whether every value is printed whole, however long.
    whole: bool,
    /// How many differences were printed with a value cut short.
    cut: usize,
}

struct Allowed<'a> {
    entry: &'a AllowedDifference,
    before: String,
    after: String,
    met: bool,
}

#[derive(Default)]
struct KindCount {
    differences: usize,
    allowed: usize,
}

impl<'a> Report<'a> {
    fn new(allowed: &'a [AllowedDifference], rules: &'a [WorkedOutField], whole: bool) -> Self {
        Self {
            allowed: allowed
                .iter()
                .map(|entry| Allowed {
                    entry,
                    before: Tree::of(&entry.before).written(),
                    after: Tree::of(&entry.after).written(),
                    met: false,
                })
                .collect(),
            rules,
            worked_out: BTreeMap::new(),
            gained: 0,
            kinds: BTreeMap::new(),
            problems: Vec::new(),
            whole,
            cut: 0,
        }
    }

    fn difference(&mut self, difference: Difference) {
        let null = Value::Null.to_string();
        let before = difference.before.as_ref().unwrap_or(&null);
        let after = difference.after.as_ref().unwrap_or(&null);
        let allowed = self.allowed.iter_mut().find(|allowed| {
            !allowed.met
                && stem(&allowed.entry.definition) == stem(&difference.definition)
                && allowed.entry.field == difference.field
                && allowed.before == *before
                && allowed.after == *after
        });
        let count = self.kinds.entry(difference.kind.clone()).or_default();
        count.differences += 1;
        let whole = difference.said(str::to_owned);
        let line = if self.whole {
            whole
        } else {
            let line = difference.said(short);
            self.cut += usize::from(line != whole);
            line
        };
        match allowed {
            Some(allowed) => {
                allowed.met = true;
                count.allowed += 1;
                println!("{line} (allowed: {})", allowed.entry.why);
            }
            None => println!("{line}"),
        }
    }

    fn worked_out(&mut self, rule: usize) {
        *self.worked_out.entry(rule).or_default() += 1;
    }

    fn problem(&mut self, problem: String) {
        self.problems.push(problem);
    }

    /// Prints the counts and whatever else is wrong: whether every difference is allowed and
    /// nothing else is wrong.
    fn finish(mut self) -> bool {
        for (kind, count) in &self.kinds {
            println!(
                "{kind}: {} differences, {} of them allowed",
                count.differences, count.allowed
            );
        }
        for (rule, count) in &self.worked_out {
            let WorkedOutField { kind, field, rule } = &self.rules[*rule];
            println!("{kind} {field}: {count} worked out ({rule})");
        }
        if self.gained > 0 {
            println!("{} fields gained as the map says", self.gained);
        }
        for unmet in self.allowed.iter().filter(|allowed| !allowed.met) {
            self.problems.push(format!(
                "the allowed difference {}: {} → {} matches nothing",
                spot(&unmet.entry.definition, &unmet.entry.field),
                short(&unmet.before),
                short(&unmet.after)
            ));
        }
        for problem in &self.problems {
            println!("{problem}");
        }
        if self.cut > 0 {
            eprintln!(
                "{} of the lines are cut short; --whole prints them whole",
                self.cut
            );
        }
        self.problems.is_empty()
            && self
                .kinds
                .values()
                .all(|count| count.differences == count.allowed)
    }
}

fn read<T: DeserializeOwned>(file: &Path) -> Result<T, String> {
    let text = fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    serde_json::from_slice(&text).map_err(|error| format!("{}: {error}", file.display()))
}
