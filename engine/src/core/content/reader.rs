use std::any::Any;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::sync::{Arc, OnceLock};

use imbl::OrdSet;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::based::{Laid, Layer, Sources};
use super::files::{
    DATA_PART, FileShape, Listing, RULES_FILE, SETTINGS, SETTINGS_FILE, default_file, fields_file,
    list_files, may_be_left_out, part_file, table_of, with_fields, without_extension,
};
use super::held::HeldRows;
use super::id::{ContentId, ContentScope, with_content};
use super::identity::{Filed, Header, Heads, apart, read_header};
use super::layers::{LayerFile, Layers, Under};
use super::load::{
    CheckedFiles, ContentFolder, ContentRegistry, FileWriter, Followed, Laying, ParsedFile,
    ParsedRow, Reads, Reference, SettingsFile, Stated, States, TableLoader, Unvouched, WholeRow,
    check_files, contents_of, follow_files, headed_files, listing_scope, parse_laid,
    parse_settings, parse_value,
};
use super::making::SpareDefault;
use super::named::RowNames;
use super::report::{ContentProblem, ErrorPlace, LoadError, MISSING_FILE, Weight};
use super::rows::{
    ListedNames, ReadRules, RulesBefore, arranged_rules, read_rule, read_rules, rules_to_read,
};
use super::rule_lists::RuleLists;
use super::table::{Content, ContentFile, ReadRow};
use super::text::with_references;
use crate::core::work::OffFrame;

/// A game folder read one content file at a time, each exactly as the loader reads it, against
/// every path the folder holds: how a tool that edits a file reads it, and writes it back as the
/// loader would read it again.
pub struct FolderReader {
    pub(super) registry: &'static ContentRegistry,
    pub(super) folder: Arc<dyn ContentFolder>,
    listed: Arc<Listed>,
    unvouched: Arc<OnceLock<Unvouched>>,
    rules: Arc<OnceLock<Arc<ReadRules>>>,
    /// The rules as the reader this one goes on from read them.
    rules_before: Option<RulesBefore>,
    held: HeldRows,
}

/// What the folder's paths say it holds: worked out once for every reader of the same paths.
struct Listed {
    listing: Arc<Listing>,
    errors: Arc<[LoadError]>,
    scope: ContentScope,
}

/// What writing a content file makes of the folder: the files written, by their path from the
/// game folder, and the parts of its bundle no longer written.
#[derive(Debug, Default)]
pub struct WrittenFiles {
    pub files: BTreeMap<String, Vec<u8>>,
    pub removed: Vec<String>,
}

/// A thing as its files are laid over one another, whether or not it has every value it needs.
#[derive(Clone, Debug)]
pub struct LaidThing {
    pub header: Header,
    /// Its type's own fields.
    pub fields: Value,
    /// Which of its files states each.
    pub from: Sources,
    /// What lies under its own file: the others laid over one another, without what the default
    /// says for things of another sort, and which of them states each.
    pub under: Value,
    pub under_from: Sources,
    /// Every value of `fields` a file states whole, by pointer.
    pub values: Vec<String>,
    /// Every group of `fields`, by pointer: what is laid key by key.
    pub groups: Vec<String>,
    /// Every line of its lists that is laid key by key over something, by pointer.
    pub lines: Vec<String>,
    /// What it still lacks, told once at the file it is missing in.
    pub gaps: Vec<LoadError>,
}

/// How a value of a default file is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DefaultUse {
    /// How many files of the type take it.
    pub taken: usize,
    /// How many state their own, or take one from what they are based on.
    pub own: usize,
}

/// A file that can't be read as its type: its errors, as loading the folder would report them.
pub type Unreadable = Vec<LoadError>;

impl FolderReader {
    // The files are read in turn on this thread: a reader may be made behind a lock the workers
    // of a parallel load wait on, where work handed to those workers would never run.
    pub fn new(registry: &'static ContentRegistry, folder: Arc<dyn ContentFolder>) -> FolderReader {
        let (listing, errors) = list_files(folder.as_ref(), &registry.file_types());
        let headers = headed_files(registry, &listing)
            .into_iter()
            .map(|path| {
                let header = read_header(folder.as_ref(), &path);
                (path, header)
            })
            .collect();
        let named = ListedNames::read(registry, folder.as_ref(), &listing);
        let scope = listing_scope(registry, &folder, &listing, headers, &named);
        let listed = Listed {
            listing: Arc::new(listing),
            errors: errors.into(),
            scope,
        };
        FolderReader::of_listed(registry, folder, Arc::new(listed))
    }

    /// What reads `folder`, which holds this reader's folder's files but for those at `changed`:
    /// only what came or went is listed again, and only what changed is read for what it goes by.
    /// Each file goes by the id it has here, and what this reader holds of the files that stand is
    /// held still.
    pub fn reading(&self, folder: Arc<dyn ContentFolder>, changed: &[String]) -> FolderReader {
        let was = &self.listed;
        let types = self.registry.file_types();
        let folders = (self.folder.as_ref(), folder.as_ref());
        let relisted = (was.listing).relisted(&was.errors, folders, changed, &types);
        let (listing, errors) = match relisted {
            Some((listing, errors)) => (Arc::new(listing), errors.into()),
            None => (was.listing.clone(), was.errors.clone()),
        };
        let listed = Listed {
            scope: self.scope_among(&listing, &folder, changed),
            listing,
            errors,
        };
        let reader = FolderReader {
            rules_before: self.rules_left(folder.as_ref(), changed),
            ..FolderReader::of_listed(self.registry, folder, Arc::new(listed))
        };
        let held = self.held.following(self, &reader, changed);
        reader.holding(held)
    }

    fn of_listed(
        registry: &'static ContentRegistry,
        folder: Arc<dyn ContentFolder>,
        listed: Arc<Listed>,
    ) -> FolderReader {
        FolderReader {
            registry,
            folder,
            listed,
            unvouched: Arc::default(),
            rules: Arc::default(),
            rules_before: None,
            held: HeldRows::default(),
        }
    }

    /// This reader, taking what its files hold still from `held`, rows read of them.
    pub fn holding(&self, held: HeldRows) -> FolderReader {
        FolderReader {
            registry: self.registry,
            folder: self.folder.clone(),
            listed: self.listed.clone(),
            unvouched: self.unvouched.clone(),
            rules: self.rules.clone(),
            rules_before: self.rules_before.clone(),
            held,
        }
    }

    /// The rows read of its files that this reader takes from.
    pub fn held(&self) -> &HeldRows {
        &self.held
    }

    /// What reads the very folder this reader does.
    pub(super) fn again(&self) -> FolderReader {
        FolderReader::of_listed(self.registry, self.folder.clone(), self.listed.clone())
    }

    /// The scope of the paths `listing` holds of `folder`, whose files are this reader's folder's but
    /// for those at `changed`.
    fn scope_among(
        &self,
        listing: &Listing,
        folder: &Arc<dyn ContentFolder>,
        changed: &[String],
    ) -> ContentScope {
        let was = &self.listed.scope;
        let things: BTreeSet<&str> = (changed.iter())
            .map(|file| {
                let holding = listing.bundle_holding(file);
                let holding = holding.or_else(|| self.listed.listing.bundle_holding(file));
                holding.unwrap_or(file)
            })
            .collect();
        let mut gone = HashSet::new();
        let mut stated = Vec::new();
        for path in things {
            let loader = table_of(path).and_then(|table| self.registry.loader_named(table));
            let Some(loader) = loader.filter(|loader| !loader.shape().is_row()) else {
                continue;
            };
            let known = was.identity_at(path).and_then(|_| was.header_at(path));
            if !listing.holds(loader.name(), path) {
                gone.extend(known.map(|_| (loader.name(), path.to_owned())));
                continue;
            }
            if known.is_some() && !changed.contains(&fields_file(path)) {
                continue;
            }
            let header = if loader.heads().any() {
                read_header(folder.as_ref(), path)
            } else {
                Header::default()
            };
            if known != Some(header.clone()) {
                stated.push((path.to_owned(), header));
            }
        }
        // Those that never were here are given ids in the order a load of them alone gives them.
        stated.sort_by(|(one, header), (other, others)| {
            let identity =
                |path: &str, header: &Header| header.id.clone().unwrap_or(path.to_owned());
            (identity(one, header), one).cmp(&(identity(other, others), other))
        });
        let named = ListedNames::read_again(
            self.registry,
            (Some((was, self.folder.as_ref())), folder.as_ref()),
            listing,
            changed,
        );
        let mut scope = was.without(&gone).followed_by(&stated).listing_rows(&named);
        scope.media(listing.media.clone());
        scope.calling_as_in(folder.clone(), changed)
    }

    /// The problems the files at `files` have on their own, as a load reports them: what their
    /// names say, the shape and references of the content each belongs to, that content's parts
    /// and the rules of its type, and whether the media they name and the bundle parts among them
    /// decode. Only what the rest of the game
    /// says of them is left to a whole load, so whatever writes content can ask before it writes.
    pub fn check(&self, files: &[String]) -> CheckedFiles {
        check_files(
            self.registry,
            self.folder.clone(),
            (self.listed.listing.clone(), &self.listed.scope),
            &self.listed.errors,
            files,
            &|loader, path| self.held.stood(self, loader, path),
            || self.rules().clone(),
        )
    }

    /// The content file at `path`, its fields and the parts of its bundle, when it reads whole:
    /// parsed, with every reference naming a file the folder holds.
    pub fn read<Row: ContentFile>(&self, path: &str) -> Result<Arc<Row>, Unreadable> {
        let row = self.read_named::<Row>(path)?.read.row;
        Ok(row
            .downcast::<Row>()
            .expect("a file read by its own loader"))
    }

    /// The content file at `path` as [`FolderReader::read`] reads it, with what it names.
    pub fn read_named<Row: ContentFile>(&self, path: &str) -> Result<WholeRow, Unreadable> {
        let loader = self.loader_in::<Row>(path, &self.listed.scope)?;
        if let Some(held) = self.held.whole(self, loader, path) {
            return Ok(held);
        }
        let (row, names) = match loader.shape() {
            FileShape::Row => {
                let rules = self.rules();
                let listed = rules.row(Row::TABLE, path).filter(|row| !row.is_faulty());
                let read = listed.and_then(|listed| Some((listed.row.clone()?, &listed.named)));
                let Some((row, names)) = read else {
                    return Err(unread(rules.errors(), RULES_FILE));
                };
                (row, (**names).clone())
            }
            FileShape::RowOf(lists) => {
                let (row, names) =
                    self.listed_in_file(lists, Row::TABLE, path, &self.listed.scope)?;
                (Arc::from(row), names)
            }
            _ => {
                let parsed = self.parse_own(loader, path, &self.listed.scope);
                let names = parsed.names;
                (
                    Arc::from(read_whole(parsed.row, parsed.errors, path)?),
                    names,
                )
            }
        };
        Ok(WholeRow {
            read: ReadRow {
                path: path.to_owned(),
                row_type: loader.row_type(),
                row,
            },
            names: Arc::new(names),
        })
    }

    /// The content file at `path` read as `read` reads it, its references resolved among the
    /// paths of `scope` instead: a file read to run against content loaded apart from this folder,
    /// which may hold other paths.
    pub fn read_in<Row: ContentFile>(
        &self,
        path: &str,
        scope: &ContentScope,
    ) -> Result<Row, Unreadable> {
        let loader = self.loader_in::<Row>(path, scope)?;
        let row = match loader.shape() {
            FileShape::Row => return self.read_listed(path, scope),
            FileShape::RowOf(lists) => {
                let (row, _) = self.listed_in_file(lists, Row::TABLE, path, scope)?;
                return whole(Some(row), Vec::new(), path);
            }
            _ => self.parse_own(loader, path, scope),
        };
        whole(row.row, row.errors, path)
    }

    fn loader_in<Row: ContentFile>(
        &self,
        path: &str,
        scope: &ContentScope,
    ) -> Result<&dyn TableLoader, Unreadable> {
        let Some(loader) = self.registry.loader_of::<Row>() else {
            return Err(vec![unknown_type(path, Row::TABLE)]);
        };
        if self.listed.scope.id_of::<Row>(path).is_none() || scope.id_of::<Row>(path).is_none() {
            return Err(vec![missing(path, Row::TABLE)]);
        }
        Ok(loader)
    }

    /// The content file at `path` parsed, where what it and its base both lack is told at the base
    /// alone.
    fn parse_own(&self, loader: &dyn TableLoader, path: &str, scope: &ContentScope) -> ParsedFile {
        let mut parsed = self.parse_in(loader, path, scope);
        if parsed.gapped
            && parsed.errors.is_empty()
            && let Some(base) = scope
                .files_named(loader.name())
                .and_then(|named| named.base_of(path))
        {
            parsed.errors = self.parse_in(loader, base, scope).errors;
        }
        parsed
    }

    /// `content`, made of this reader's folder as it stood before the files at `changed` did,
    /// brought to how they stand now: the things they belong to and those laid over them read
    /// again, and what a load builds of those and of what names them built again, each held to the
    /// rules of its own type alone: a load still judges the game they make. Every id stands for what
    /// it stood for in `content`. What lacks a value is read as [`super::load_making`] reads it,
    /// `spare` stating what a default file lacks. A thing something else is wrong with stands as it
    /// did, as does one whose files are gone, which nothing names any more. `read` holds the rows
    /// read of this folder already, which aren't read again. What an edit reaches can be the whole
    /// game, so no frame brings content there.
    pub fn following(
        &self,
        content: &Content,
        changed: &[String],
        read: Vec<WholeRow>,
        spare: SpareDefault,
        off: &OffFrame,
    ) -> Followed {
        follow_files(self, content, changed, read, spare, off)
    }

    pub(super) fn listing(&self) -> &Arc<Listing> {
        &self.listed.listing
    }

    /// The row of the rules whose word is `word`.
    fn read_listed<Row: ContentFile>(
        &self,
        word: &str,
        scope: &ContentScope,
    ) -> Result<Row, Unreadable> {
        let read = read_rule(
            self.registry,
            self.folder.as_ref(),
            scope,
            (Row::TABLE, word),
        );
        let row = read.and_then(|row| Arc::into_inner(row.downcast::<Row>().ok()?));
        row.ok_or_else(|| unread(self.rules().errors(), RULES_FILE))
    }

    /// The row of `table` whose word is `word`, of the list a file of the type `lists` keeps, read
    /// among the paths of `scope`, and what the whole list names.
    fn listed_in_file(
        &self,
        lists: &str,
        table: &str,
        word: &str,
        scope: &ContentScope,
    ) -> Result<(ParsedRow, RowNames), Unreadable> {
        let place = self.listed.scope.files_named(table).and_then(|names| {
            let place = names.listed_at(names.id_at(word)?)?;
            Some((self.registry.loader_named(lists)?, place))
        });
        let Some((loader, place)) = place else {
            return Err(vec![missing(word, table)]);
        };
        let parsed = self.parse_in(loader, &place.file, scope);
        let list = read_whole(parsed.row, parsed.errors, &place.file)?;
        let row = loader.rows_of(list.as_ref()).into_iter().nth(place.index);
        let row = row.ok_or_else(|| unread(Vec::new(), &place.file))?;
        Ok((row.1, parsed.names))
    }

    /// `json` read as a `T`, its references resolved among the folder's paths: the fields of a file
    /// about to be made, or a value kept apart from the files.
    pub fn from_json<T: DeserializeOwned>(&self, json: &serde_json::Value) -> Result<T, String> {
        self.within(|| parse_value::<T>(json).map_err(|error| error.to_string()))
    }

    /// `json`, the fields of a content file laid whole, read as its row.
    pub fn row_from_json<Row: ContentFile>(&self, json: &Value) -> Result<Row, String> {
        let heads = Heads {
            id: Row::SAVED,
            based_on: Row::BASED,
        };
        self.within(|| {
            let own = apart(json.clone(), heads)
                .map_err(|error| error.to_string())?
                .own;
            parse_value::<Row>(&own).map_err(|error| error.to_string())
        })
    }

    /// The id of type `T` that the file at `path` stands for among the folder's paths.
    pub fn id_at<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        self.from_json(&serde_json::Value::String(path.to_owned()))
    }

    /// `value` as JSON, its ids written as the paths they stand for among the folder's.
    pub fn to_json<T: serde::Serialize>(&self, value: &T) -> Result<serde_json::Value, String> {
        with_content(self.listed.scope.clone(), || super::serial::json_of(value))
            .0
            .map_err(|error| error.to_string())
    }

    /// The game's settings, when they read whole.
    pub fn settings<G: SettingsFile>(&self) -> Result<G, Unreadable> {
        let parsed = parse_settings(self.registry, self.folder.as_ref(), &self.listed.scope);
        whole(parsed.row, parsed.errors, SETTINGS_FILE)
    }

    /// Every file `row` is kept in as the content file at `path`, by its path from the game
    /// folder: its fields, and the parts its type writes. The parts of the type the folder holds
    /// for it that it no longer writes are in `removed`.
    pub fn write<Row: ContentFile>(&self, path: &str, row: &Row) -> io::Result<WrittenFiles> {
        let loader = self.registry.loader_of::<Row>().ok_or_else(|| {
            io::Error::other(format!("no {} files in this game's registry", Row::TABLE))
        })?;
        let files = self.write_own(loader, FileWriter::in_memory(), |states, writer| {
            loader.write_row(row, path, states, writer)
        })?;
        Ok(self.all_of(loader, path, files))
    }

    /// The files of [`Self::write`] that `wanted` takes, by their paths from the game folder,
    /// each written as `write` writes it and the rest never made, and those of them the folder
    /// holds that the row no longer writes (a tile of the ground gone blank) in `removed`: all
    /// that changes when only those of `row`'s files do.
    pub fn write_only<Row: ContentFile>(
        &self,
        path: &str,
        row: &Row,
        wanted: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> io::Result<WrittenFiles> {
        let loader = self.registry.loader_of::<Row>().ok_or_else(|| {
            io::Error::other(format!("no {} files in this game's registry", Row::TABLE))
        })?;
        let wanted = Arc::new(wanted);
        let taken = wanted.clone();
        let writer = FileWriter::in_memory().only(move |file| taken(file));
        let files = self.write_own(loader, writer, |states, writer| {
            loader.write_row(row, path, states, writer)
        })?;
        let removed = self
            .parts_left(loader, path, &files)
            .into_iter()
            .filter(|file| wanted(file))
            .collect();
        Ok(WrittenFiles { files, removed })
    }

    /// The file `row`'s fields are kept in as the content file at `path`, by its path from the
    /// game folder, and what it holds: all that changes when a bundle's fields do and its parts
    /// stay as they stand.
    pub fn write_fields<Row: ContentFile>(
        &self,
        path: &str,
        row: &Row,
    ) -> io::Result<(String, Vec<u8>)> {
        let loader = self.registry.loader_of::<Row>().ok_or_else(|| {
            io::Error::other(format!("no {} files in this game's registry", Row::TABLE))
        })?;
        let file = fields_file(path);
        let writer = FileWriter::in_memory();
        let mut files = self.write_own(loader, writer, |states, writer| {
            loader.write_fields(row, path, states, writer)
        })?;
        let bytes = files
            .remove(&file)
            .ok_or_else(|| io::Error::other(format!("{file} was not written")))?;
        Ok((file, bytes))
    }

    /// The files of the content file at `path` once every path `renames` names as a key is
    /// written as its value: the file read as its type reads it, each of those paths still read
    /// where it was, and written back as the game writes it. Refused for a bundle with a part that
    /// names things, which can be too large to read and write whole for the few places that change.
    pub fn rewritten(
        &self,
        path: &str,
        renames: &BTreeMap<String, String>,
    ) -> Result<WrittenFiles, String> {
        let loader = table_of(path)
            .and_then(|table| self.registry.loader_named(table))
            .ok_or_else(|| format!("{path} is no content file this game registers"))?;
        if self.registry.names_in_parts(loader.name()) {
            return Err(format!(
                "{path} has parts that name things, each to be changed where it is held"
            ));
        }
        let scope = self.listed.scope.renaming(renames);
        let parsed = self.parse_in(loader, path, &scope);
        if parsed.gapped {
            return Ok(self.repointed(path, renames));
        }
        let row = read_whole(parsed.row, parsed.errors, path).map_err(|errors| told(&errors))?;
        let stated = |laying: &dyn Laying, path: &str| self.stated(loader, laying, path, &scope);
        let files = write_in(&scope, FileWriter::in_memory(), |writer| {
            loader.write_row(row.as_ref(), path, &States::Own(&stated), writer)
        })
        .map_err(|error| error.to_string())?;
        Ok(self.all_of(loader, path, files))
    }

    /// [`FolderReader::rewritten`] of the file that keeps the fields of the thing at `path` alone,
    /// none of its parts read.
    pub fn rewritten_fields(
        &self,
        path: &str,
        renames: &BTreeMap<String, String>,
    ) -> Result<Vec<u8>, String> {
        let loader = table_of(path)
            .and_then(|table| self.registry.loader_named(table))
            .ok_or_else(|| format!("{path} is no content file this game registers"))?;
        let scope = self.listed.scope.renaming(renames);
        let file = fields_file(path);
        let unread = || format!("{path} doesn't read");
        let own = Arc::new(LayerFile::read(self.folder.as_ref(), &file, loader.heads()));
        let layers = self.layers_in(loader, path, own, &scope);
        let parsed = parse_laid(&layers.map_err(|_| unread())?, loader, path, &scope);
        if parsed.gapped {
            return self.repointed_file(&file, renames).ok_or_else(unread);
        }
        let row = read_whole(parsed.row, parsed.errors, path).map_err(|errors| told(&errors))?;
        let stated = |laying: &dyn Laying, path: &str| self.stated(loader, laying, path, &scope);
        let written = write_in(&scope, FileWriter::in_memory(), |writer| {
            loader.write_fields(row.as_ref(), path, &States::Own(&stated), writer)
        });
        let mut written = written.map_err(|error| error.to_string())?;
        written.remove(&file).ok_or_else(unread)
    }

    /// [`FolderReader::rewritten`] of what no type reads whole, a default file or a thing that
    /// lacks a value: each reference written anew where it stands.
    fn repointed(&self, path: &str, renames: &BTreeMap<String, String>) -> WrittenFiles {
        let parts = self.listed.listing.parts.get(path);
        let files = match parts {
            Some(parts) => parts.iter().map(|part| part_file(path, part)).collect(),
            None => vec![fields_file(path)],
        };
        let written = files.into_iter().filter_map(|file| {
            let bytes = self.repointed_file(&file, renames)?;
            Some((file, bytes))
        });
        WrittenFiles {
            files: written.collect(),
            removed: Vec::new(),
        }
    }

    fn repointed_file(&self, file: &str, renames: &BTreeMap<String, String>) -> Option<Vec<u8>> {
        if !self.registry.names_content(file) {
            return None;
        }
        let text = String::from_utf8(self.folder.read(file).ok()?).ok()?;
        let mut value: Value = serde_json::from_str(&text).ok()?;
        let mut references = self.registry.references(self, file, &text);
        // A key renamed moves all it holds, so what lies deepest is rewritten first.
        references.sort_by_key(|reference| Reverse(reference.pointer.matches('/').count()));
        for reference in &references {
            if let Some(to) = renames.get(&reference.value) {
                renamed_at(&mut value, reference, to);
            }
        }
        json_bytes(&value)
    }

    /// The rules as the game writes them, a row that doesn't read whole left as it is: nothing where
    /// their file holds none.
    pub fn rules_as_written(&self) -> Option<RuleLists> {
        arranged_rules(self.registry, self.folder.as_ref(), &self.listed.scope)
    }

    /// Reads the rules ahead of whoever asks for a row of them, and lays each out as the game writes
    /// it, so that what goes on from this reader has only what changes in them left to read.
    pub fn read_rules_ahead(&self) {
        self.rules();
        self.rules_as_written();
    }

    /// About how much text a check of the rules reads.
    pub fn rules_to_read(&self) -> usize {
        match self.rules.get() {
            Some(_) => 0,
            None => rules_to_read(self.folder.as_ref(), self.rules_before.as_ref()),
        }
    }

    pub(super) fn rules(&self) -> &Arc<ReadRules> {
        self.rules.get_or_init(|| {
            let folder = self.folder.as_ref();
            let before = self.rules_before.as_ref();
            Arc::new(read_rules(self.registry, folder, self.scope(), before))
        })
    }

    /// The rules as they were read last, for a reader of `folder`, which holds this one's files but
    /// for those at `changed`.
    fn rules_left(&self, folder: &dyn ContentFolder, changed: &[String]) -> Option<RulesBefore> {
        let read = self.rules.get().map(|read| RulesBefore {
            read: read.clone(),
            moved: OrdSet::new(),
        });
        let mut before = read.or_else(|| self.rules_before.clone())?;
        let moved = changed.iter();
        let moved = moved.filter(|file| self.folder.holds(file) != folder.holds(file));
        before.moved.extend(moved.cloned());
        Some(before)
    }

    /// What becomes of `file` once it is written as the game writes it, all it holds in the order its
    /// type has it: the fields of a content file, a part of a bundle kept as JSON, the settings, the
    /// rules or a default file. None where it is none of them or doesn't read whole.
    pub fn as_written(&self, file: &str) -> Option<FieldsFile> {
        if file == SETTINGS_FILE {
            let written = self.rewritten_settings(&BTreeMap::new()).ok()?.remove(file);
            return written.map(FieldsFile::Holds);
        }
        let scope = &self.listed.scope;
        if file == RULES_FILE {
            let rules = self.rules_as_written()?;
            return Some(FieldsFile::Holds(rules.to_bytes()));
        }
        if let Some(table) = self.registry.default_of(file) {
            let default = LayerFile::read(self.folder.as_ref(), file, Heads::default());
            let lays = self.registry.laying(table)?.lays();
            let ordered = Value::Object(lays.in_order(default.fields()?.clone()));
            return json_bytes(&ordered).map(FieldsFile::Holds);
        }
        let whole = table_of(file).is_some_and(|table| self.registry.loader_named(table).is_some());
        let (path, part) = match without_extension(file) {
            Some(path) => (path, None),
            None if whole => (file, None),
            None => {
                let (bundle, part) = self.registry.bundle_of(file)?;
                (bundle, Some(part))
            }
        };
        let loader = self.registry.loader_named(table_of(path)?)?;
        let fields = fields_file(path) == file;
        let kept = file.ends_with(".json")
            && part.is_some_and(|part| {
                let parts = loader.written_parts();
                parts.iter().any(|spec| spec.matches(part))
            });
        if !fields && !kept {
            return None;
        }
        // A file that is JSON holds the fields whole: they read whatever its bundle's parts hold.
        let parsed = if fields && file.ends_with(".json") {
            self.reads(scope, &self.under(loader, path, scope))
                .fields(loader, path)
        } else {
            self.parse_in(loader, path, scope)
        };
        if parsed.gapped {
            return None;
        }
        let row = read_whole(parsed.row, parsed.errors, path).ok()?;
        let stated = |laying: &dyn Laying, path: &str| self.stated(loader, laying, path, scope);
        let wanted = file.to_owned();
        let writer = FileWriter::in_memory().only(move |written| written == wanted);
        let states = States::Own(&stated);
        let written = write_in(scope, writer, |writer| {
            if fields {
                loader.write_fields(row.as_ref(), path, &states, writer)
            } else {
                loader.write_row(row.as_ref(), path, &states, writer)
            }
        });
        match written.ok()?.remove(file) {
            Some(bytes) => Some(FieldsFile::Holds(bytes)),
            None if !fields => None,
            None if self.is_fields_alone(path) => Some(FieldsFile::Holds(NO_FIELDS.to_vec())),
            None => Some(FieldsFile::Gone),
        }
    }

    /// The default file at `path`, or the rules, once every path `renames` names as a key is written
    /// as its value.
    pub fn rewritten_whole(
        &self,
        path: &str,
        renames: &BTreeMap<String, String>,
    ) -> BTreeMap<String, Vec<u8>> {
        self.repointed(path, renames).files
    }

    /// The game's settings file once every path `renames` names as a key is written as its
    /// value, as `rewritten` does a content file.
    pub fn rewritten_settings(
        &self,
        renames: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, Vec<u8>>, String> {
        let loader = self
            .registry
            .settings_loader()
            .ok_or("no settings in this game's registry")?;
        let scope = self.listed.scope.renaming(renames);
        let parsed = parse_settings(self.registry, self.folder.as_ref(), &scope);
        let settings =
            read_whole(parsed.row, parsed.errors, SETTINGS_FILE).map_err(|errors| told(&errors))?;
        let stated =
            |laying: &dyn Laying, _: &str| Stated::of(&self.settings_layers(laying), laying);
        write_in(&scope, FileWriter::in_memory(), |writer| {
            loader.write_value(settings.as_ref(), &States::Own(&stated), writer)
        })
        .map_err(|error| error.to_string())
    }

    pub fn write_settings<G: SettingsFile>(
        &self,
        settings: &G,
    ) -> io::Result<BTreeMap<String, Vec<u8>>> {
        let loader = self
            .registry
            .settings_loader()
            .ok_or_else(|| io::Error::other("no settings in this game's registry"))?;
        let scope = &self.listed.scope;
        let stated = |laying: &dyn Laying, _: &str| {
            let read = parse_settings(self.registry, self.folder.as_ref(), scope).row;
            let before = read.and_then(|read| loader.to_json(read.as_ref()).ok());
            self.changing(&self.settings_layers(laying), laying, before)
        };
        write_in(scope, FileWriter::in_memory(), |writer| {
            loader.write_value(settings, &States::Own(&stated), writer)
        })
    }

    /// What `read` makes of JSON with its references resolved among the folder's paths, refused
    /// when one names no file the folder holds.
    /// Runs `f` with the references it reads resolved among the folder's paths.
    pub fn within<T>(&self, read: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let (read, scope) = with_content(self.listed.scope.clone(), read);
        let read = read?;
        match scope.leaves().iter().find_map(|leaf| leaf.reported()) {
            Some(problem) => Err(problem.to_string()),
            None => Ok(read),
        }
    }

    /// Every content file, and the settings, that is read from `file`: the one it is, or is a part
    /// of, and all laid over it.
    pub fn read_from(&self, file: &str) -> Vec<String> {
        contents_of(
            self.registry,
            &self.listed.listing,
            &self.listed.scope,
            file,
        )
    }

    /// Whether this reader's folder calls everything what it was called in `was`, its scope before
    /// its files at `changed` held what they do: every text then reads as it read.
    pub fn calls_alike(&self, was: &ContentScope, changed: &[String]) -> bool {
        let things: BTreeSet<String> = (changed.iter())
            .flat_map(|file| self.read_from(file))
            .collect();
        was.calls_alike(&self.listed.scope, things.iter())
    }

    /// The paths every reference read here resolves among.
    pub fn scope(&self) -> &ContentScope {
        &self.listed.scope
    }

    pub fn path_of<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&str> {
        self.listed.scope.path_of(id)
    }

    pub fn id_of<Row: ContentFile>(&self, path: &str) -> Option<ContentId<Row>> {
        self.listed.scope.id_of(path)
    }

    pub fn paths_of<Row: ContentFile>(&self) -> &[String] {
        self.listed.scope.paths_of::<Row>()
    }

    /// The pixels of the image at `path`, when the folder holds one that decodes.
    pub fn image_size(&self, path: &str) -> Option<(u32, u32)> {
        let bytes = self.folder.read(path).ok()?;
        super::media::image_size(path, None, &bytes)
    }

    /// Every type that has a default file, the game's settings among them.
    pub fn defaulted(&self) -> Vec<&'static str> {
        self.registry.defaulted()
    }

    /// The thing at `path`, or the game's settings, laid whole or not: none where its file, or what
    /// it is based on, doesn't read.
    pub fn laid(&self, path: &str) -> Option<LaidThing> {
        let (laying, layers) = self.layers_at(path)?;
        let name = match laying.name() {
            SETTINGS => "The game".to_owned(),
            table => self
                .registry
                .called(&self.listed.scope, table, path, &layers.value),
        };
        let (mut lacks, _) = layers.lacks(laying);
        lacks.extend(layers.lacks_in_lines(laying));
        let gaps = layers
            .own_lacks(&lacks)
            .filter_map(|lack| {
                let problem = lack.problem(&name, laying.heads().based_on)?;
                let (file, at) = layers.place(&lack.pointer);
                (problem.weight == Weight::Gap).then(|| LoadError {
                    file: file.to_owned(),
                    at,
                    problem,
                })
            })
            .collect();
        let (lower, lines) = layers.lower_with_lines(laying);
        let (values, groups, under) = match (&layers.value, laying.laid()) {
            (Value::Object(laid), true) => {
                let lays = laying.lays();
                let under = lays.reaching(lower, laid);
                (lays.values(laid), lays.groups_in(laid), under)
            }
            _ => (Vec::new(), Vec::new(), lower),
        };
        Some(LaidThing {
            under: Value::Object(under.value),
            under_from: under.from,
            values,
            groups,
            lines,
            header: layers.own.header.clone(),
            fields: layers.value,
            from: layers.from,
            gaps,
        })
    }

    /// The fields of the thing at `path`, or of the game's settings, laid whole or not, as a file
    /// that stated each of them would hold them.
    pub fn laid_json(&self, path: &str) -> Option<Value> {
        let (_, layers) = self.layers_at(path)?;
        let header = layers.own.header.clone();
        if header == Header::default() {
            return Some(layers.value);
        }
        serde_json::to_value(Filed::headed(header, layers.value)).ok()
    }

    /// What the file of the thing at `path`, or of the game's settings, states once the thing is
    /// laid as `after`, its type's own fields: what it stated, and what changed.
    pub fn stating(&self, path: &str, after: &Value) -> Option<FieldsFile> {
        let (laying, layers) = self.layers_at(path)?;
        let own = match (&layers.value, after) {
            (Value::Object(before), Value::Object(after)) if laying.laid() => {
                let own = layers.own.fields()?;
                let lower = layers.lower(laying);
                let lays = laying.lays();
                let stated = lays.own_after(own, &lower, Some(before), after);
                Value::Object(layers.unlaid(laying, stated))
            }
            _ => after.clone(),
        };
        self.fields_file(path, layers.own.header.based_on.clone(), own)
    }

    /// What the file of the thing at `path`, or of the game's settings, states once it no longer
    /// states the value at `pointer`: what is laid under it shows there again.
    pub fn without(&self, path: &str, pointer: &str) -> Option<FieldsFile> {
        let (laying, layers) = self.layers_at(path)?;
        let lower = layers.lower(laying);
        let own = laying
            .lays()
            .without(layers.own.fields()?, &lower.value, pointer);
        self.fields_file(path, layers.own.header.based_on.clone(), Value::Object(own))
    }

    /// The file of the thing at `path` once it is based on the thing at `base`, laid as it is now:
    /// none where the base holds what no file may take away and the thing lacks it.
    pub fn based_on(&self, path: &str, base: &str) -> Option<Vec<u8>> {
        let (laying, layers) = self.layers_at(path)?;
        let under = LayerFile::read(self.folder.as_ref(), &fields_file(base), laying.heads());
        let under = Arc::new(under).lent_to(laying, &layers.own);
        let base_layers = Layers::of(laying, layers.default.clone(), None, under);
        let laid = laid_of(&layers)?;
        let own = laying.lays().based_on(&laid, &laid_of(&base_layers)?)?;
        let own = layers.unlaid(laying, own);
        self.headed(path, Some(base.to_owned()), Value::Object(own))
    }

    /// The file of the thing at `path` once it is based on nothing, laid as it is now.
    pub fn alone(&self, path: &str) -> Option<Vec<u8>> {
        let (laying, layers) = self.layers_at(path)?;
        let nothing = Map::new();
        let default = layers.default.as_ref().and_then(|file| file.fields());
        let laid = laid_of(&layers)?;
        let own = laying.lays().alone(&laid, default.unwrap_or(&nothing));
        let own = layers.unlaid(laying, own);
        self.headed(path, None, Value::Object(own))
    }

    /// The default file of the type `table` with each value it lacks as `other`, the bytes of
    /// another default file of the type, states it.
    pub fn completed_default(&self, table: &str, other: &[u8]) -> Option<Vec<u8>> {
        let laying = self.registry.laying(table)?;
        let mine = LayerFile::read(self.folder.as_ref(), &default_file(table), Heads::default());
        let other: Map<String, Value> = serde_json::from_slice(other).ok()?;
        let nothing = Map::new();
        let whole = laying
            .lays()
            .completed(mine.fields().unwrap_or(&nothing), &other);
        json_bytes(&Value::Object(whole))
    }

    /// How many files of the type `table` take the value at each of `pointers` of its default file,
    /// and how many state another.
    pub fn default_uses(&self, table: &str, pointers: &[String]) -> Vec<DefaultUse> {
        let mut uses = vec![DefaultUse::default(); pointers.len()];
        let paths: Vec<&str> = match table {
            SETTINGS => vec![SETTINGS_FILE],
            _ => self.listed.listing.paths_of(table).collect(),
        };
        for (_, layers) in paths.into_iter().filter_map(|path| self.layers_at(path)) {
            for (pointer, uses) in pointers.iter().zip(&mut uses) {
                let taken = layers.from.taken_off(pointer).is_none()
                    && layers.from.of(pointer) == Layer::Default;
                if taken {
                    uses.taken += 1;
                } else {
                    uses.own += 1;
                }
            }
        }
        uses
    }

    /// The file of a new thing at `path` of the type `table` called `name`: its name and nothing
    /// else, in the field its type keeps one in.
    pub fn new_thing(&self, table: &str, path: &str, name: &str) -> Option<Vec<u8>> {
        let mut own = Map::new();
        if let Some(field) = self.registry.name_field(table) {
            own.insert(field.to_owned(), Value::String(name.to_owned()));
        }
        self.new_file(table, path, None, own)
    }

    /// The file of a new thing at `path` of the type `table` based on the one at `base`: all of it
    /// as it is there.
    pub fn new_based_on(&self, table: &str, path: &str, base: &str) -> Option<Vec<u8>> {
        self.new_file(table, path, Some(base.to_owned()), Map::new())
    }

    fn new_file(
        &self,
        table: &str,
        path: &str,
        based_on: Option<String>,
        own: Map<String, Value>,
    ) -> Option<Vec<u8>> {
        let identity = self.listed.scope.files_named(table)?.free_identity(path);
        json_of_filed(&Filed::of(path, &identity, based_on, Value::Object(own)))
    }

    /// The files under the settings or the thing at `path`, laid with it.
    fn layers_at(&self, path: &str) -> Option<(&dyn Laying, Layers)> {
        if path == SETTINGS_FILE {
            let laying = self.registry.laying(SETTINGS)?;
            let layers = self.settings_layers(laying);
            return layers.own.own.is_some().then_some((laying, layers));
        }
        let loader = self.registry.loader_named(table_of(path)?)?;
        let own = LayerFile::read(self.folder.as_ref(), &fields_file(path), loader.heads());
        own.own.as_ref()?;
        let layers = self.layers(loader, path, Arc::new(own))?;
        Some((loader as &dyn Laying, layers))
    }

    fn settings_layers(&self, laying: &dyn Laying) -> Layers {
        let own = LayerFile::read(self.folder.as_ref(), SETTINGS_FILE, laying.heads());
        Layers::of(laying, self.default_layer(laying), None, Arc::new(own))
    }

    /// The default file of the type `laying` reads.
    pub(super) fn default_layer(&self, laying: &dyn Laying) -> Option<Arc<LayerFile>> {
        let file = default_file(laying.name());
        let there = laying.defaulted() && self.listed.listing.defaults.contains(laying.name());
        there.then(|| {
            Arc::new(LayerFile::read(
                self.folder.as_ref(),
                &file,
                Heads::default(),
            ))
        })
    }

    /// `own`, the file of the thing at `path`, laid over what is under it.
    pub(super) fn layers(
        &self,
        loader: &dyn TableLoader,
        path: &str,
        own: Arc<LayerFile>,
    ) -> Option<Layers> {
        self.layers_in(loader, path, own, &self.listed.scope).ok()
    }

    fn layers_in(
        &self,
        loader: &dyn TableLoader,
        path: &str,
        own: Arc<LayerFile>,
        scope: &ContentScope,
    ) -> Result<Layers, Option<Box<LoadError>>> {
        self.under(loader, path, scope)
            .lay(loader, scope, path, own)
    }

    fn under(&self, loader: &dyn TableLoader, path: &str, scope: &ContentScope) -> Under {
        Under::of(
            self.folder.as_ref(),
            &self.listed.listing,
            scope,
            [(loader, path)],
        )
    }

    fn reads<'r>(&'r self, scope: &'r ContentScope, under: &'r Under) -> Reads<'r> {
        Reads {
            registry: self.registry,
            root: &self.folder,
            listing: &self.listed.listing,
            scope,
            under,
        }
    }

    pub(super) fn parse_in(
        &self,
        loader: &dyn TableLoader,
        path: &str,
        scope: &ContentScope,
    ) -> ParsedFile {
        let under = self.under(loader, path, scope);
        let reads = self.reads(scope, &under);
        let own_scope = std::ptr::eq(scope, &self.listed.scope);
        let stood = own_scope.then(|| self.held.stood(self, loader, path));
        let thorough = self.rechecks(loader.name(), path);
        reads.file(loader, thorough, path, stood.flatten())
    }

    /// What `layers` state, for a file about to be written with other fields than those it reads
    /// as, `before`.
    fn changing(
        &self,
        layers: &Layers,
        laying: &dyn Laying,
        before: Option<Value>,
    ) -> Option<Stated> {
        let nothing = Map::new();
        Some(Stated {
            header: layers.own.header.clone(),
            own: layers.own.fields().unwrap_or(&nothing).clone(),
            lower: layers.lower(laying),
            default: layers.default.clone(),
            before: before.and_then(|before| match before {
                Value::Object(before) => Some(before),
                _ => None,
            }),
            unchanged: false,
        })
    }

    /// The file `own`, the type's own fields of the thing at `path`, is kept in, once it states
    /// them.
    pub(super) fn fields_file(
        &self,
        path: &str,
        base: Option<String>,
        own: Value,
    ) -> Option<FieldsFile> {
        let fields = self.headed(path, base, own)?;
        let file = fields_file(path);
        let text = self.folder.read(&file).ok().map(String::from_utf8);
        let text = text.and_then(Result::ok).unwrap_or_default();
        Some(match with_fields(&file, &text, &fields) {
            Some(bytes) => FieldsFile::Holds(bytes),
            None if self.is_fields_alone(path) => FieldsFile::Holds(fields),
            None => FieldsFile::Gone,
        })
    }

    /// `own`, the type's own fields of the thing at `path`, as the bytes of its file, based on the
    /// thing at `base` and going by the identity it goes by.
    fn headed(&self, path: &str, base: Option<String>, own: Value) -> Option<Vec<u8>> {
        let table = match path {
            SETTINGS_FILE => SETTINGS,
            path => table_of(path)?,
        };
        let laying = self.registry.laying(table);
        let own = match (own, laying) {
            (Value::Object(own), Some(laying)) => Value::Object(laying.lays().in_order(own)),
            (own, _) => own,
        };
        if table == SETTINGS || !laying.is_some_and(|laying| laying.heads().any()) {
            return json_bytes(&own);
        }
        let identity = self.listed.scope.identity_at(path)?;
        json_of_filed(&Filed::of(path, identity, base, own))
    }

    /// What the content file at `path` states, for it to be written with what it is read as.
    fn stated(
        &self,
        loader: &dyn TableLoader,
        laying: &dyn Laying,
        path: &str,
        scope: &ContentScope,
    ) -> Option<Stated> {
        let own = LayerFile::read(self.folder.as_ref(), &fields_file(path), laying.heads());
        let layers = self.layers_in(loader, path, Arc::new(own), scope).ok()?;
        Stated::of(&layers, laying)
    }

    /// The files `write` writes of a content file, its fields stating what they stated and what
    /// changed.
    fn write_own(
        &self,
        loader: &dyn TableLoader,
        writer: FileWriter,
        write: impl FnOnce(&States, &mut FileWriter) -> io::Result<()>,
    ) -> io::Result<BTreeMap<String, Vec<u8>>> {
        let scope = &self.listed.scope;
        let stated = |laying: &dyn Laying, path: &str| {
            let file = LayerFile::read(self.folder.as_ref(), &fields_file(path), laying.heads());
            let layers = self.layers(loader, path, Arc::new(file))?;
            // What the thing holds beside its fields is written nowhere among them.
            let row = parse_laid(&layers, laying, path, scope).row;
            let before = row.and_then(|row| {
                with_content(scope.clone(), || loader.to_json(row.as_ref()).ok()).0
            });
            self.changing(&layers, laying, before)
        };
        write_in(scope, writer, |writer| write(&States::Own(&stated), writer))
    }

    /// `files`, all that is written of the thing at `path`, and what the folder holds for it that
    /// is written no more.
    fn all_of(
        &self,
        loader: &dyn TableLoader,
        path: &str,
        mut files: BTreeMap<String, Vec<u8>>,
    ) -> WrittenFiles {
        if self.is_fields_alone(path) {
            files
                .entry(fields_file(path))
                .or_insert_with(|| NO_FIELDS.to_vec());
        }
        let removed = self.parts_left(loader, path, &files);
        WrittenFiles { files, removed }
    }

    /// Whether the thing at `path` is its fields and no other file, so without theirs it would be
    /// gone.
    fn is_fields_alone(&self, path: &str) -> bool {
        let parts = self.listed.listing.parts.get(path);
        parts.is_some_and(|parts| parts.iter().all(|part| part == DATA_PART))
    }

    /// The parts the folder holds for the content file at `path` that `files` no longer writes.
    fn parts_left(
        &self,
        loader: &dyn TableLoader,
        path: &str,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Vec<String> {
        let written = loader.written_parts();
        (self.listed.listing.parts_of(path).iter())
            .filter(|part| {
                written.iter().any(|spec| spec.matches(part))
                    || may_be_left_out(&part_file(path, part))
            })
            .map(|part| part_file(path, part))
            .filter(|file| !files.contains_key(file))
            .collect()
    }
}

/// The file of a thing that states nothing.
const NO_FIELDS: &[u8] = b"{}\n";

/// What becomes of the file that holds a thing's fields once they change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldsFile {
    Holds(Vec<u8>),
    /// It states nothing any more, so it isn't there.
    Gone,
}

/// Writes `to` where `value` holds `reference`: the string there, or the key it is.
fn renamed_at(value: &mut Value, reference: &Reference, to: &str) {
    if !reference.key {
        if let Some(named) = value.pointer_mut(&reference.pointer) {
            let now = match (&reference.in_text, &*named) {
                (Some(_), Value::String(text)) => {
                    with_references(text, |thing| thing.renamed(&reference.value, to))
                }
                _ => to.to_owned(),
            };
            *named = Value::String(now);
        }
        return;
    }
    let Some((map, _)) = reference.pointer.rsplit_once('/') else {
        return;
    };
    if let Some(Value::Object(entries)) = value.pointer_mut(map) {
        *entries = std::mem::take(entries)
            .into_iter()
            .map(|(key, held)| {
                let named = key == reference.value;
                (if named { to.to_owned() } else { key }, held)
            })
            .collect();
    }
}

fn json_bytes(value: &Value) -> Option<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

fn json_of_filed(filed: &Filed<Value>) -> Option<Vec<u8>> {
    json_bytes(&serde_json::to_value(filed).ok()?)
}

fn laid_of(layers: &Layers) -> Option<Laid> {
    Some(Laid {
        value: layers.value.as_object()?.clone(),
        from: layers.from.clone(),
    })
}

fn write_in(
    scope: &ContentScope,
    mut writer: FileWriter,
    write: impl FnOnce(&mut FileWriter) -> io::Result<()>,
) -> io::Result<BTreeMap<String, Vec<u8>>> {
    with_content(scope.clone(), || write(&mut writer)).0?;
    Ok(writer.into_files())
}

fn whole<T: Any>(
    row: Option<Box<dyn Any + Send + Sync>>,
    errors: Vec<LoadError>,
    path: &str,
) -> Result<T, Unreadable> {
    Ok(*read_whole(row, errors, path)?
        .downcast::<T>()
        .expect("a file parsed by its own loader"))
}

fn read_whole(
    row: Option<Box<dyn Any + Send + Sync>>,
    errors: Vec<LoadError>,
    path: &str,
) -> Result<Box<dyn Any + Send + Sync>, Unreadable> {
    match row {
        Some(row) if errors.is_empty() => Ok(row),
        _ => Err(unread(errors, path)),
    }
}

fn unread(errors: Vec<LoadError>, path: &str) -> Unreadable {
    if !errors.is_empty() {
        return errors;
    }
    vec![LoadError {
        file: path.to_owned(),
        at: ErrorPlace::WholeFile,
        problem: ContentProblem::new(MISSING_FILE, "no such file", "a file to read"),
    }]
}

/// What keeps a file from reading, in a line: its first problem and where.
fn told(errors: &Unreadable) -> String {
    match errors.first() {
        Some(error) => format!("{} does not read: {}", error.file, error.problem),
        None => "it does not read".to_owned(),
    }
}

fn missing(path: &str, table: &str) -> LoadError {
    LoadError {
        file: path.to_owned(),
        at: ErrorPlace::WholeFile,
        problem: ContentProblem::new(MISSING_FILE, "no such file", format!("a {table} file")),
    }
}

fn unknown_type(path: &str, table: &str) -> LoadError {
    LoadError {
        file: path.to_owned(),
        at: ErrorPlace::WholeFile,
        problem: ContentProblem::new(
            "unknown type",
            format!("a {table} file"),
            "a type this game registers",
        ),
    }
}

impl FolderReader {
    /// Whether a read holds the content file at `path` of `table` to the thorough checks, as a
    /// check load would.
    fn rechecks(&self, table: &str, path: &str) -> bool {
        let files = self.listed.scope.files_named(table);
        let base = files.and_then(|files| files.base_of(path));
        self.unvouched
            .get_or_init(|| Unvouched::of_in_turn(self.folder.as_ref(), &self.listed.listing))
            .reach(&self.listed.listing, table, path, base)
    }
}
