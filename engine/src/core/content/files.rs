use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{PoisonError, RwLock};

use crate::core::content::AssetKind;

use super::bundle::PartSpec;
use super::id::nearest;
use super::load::{ContentFolder, FolderEntry};
use super::report::{ContentProblem, ErrorPlace, LoadError, MISSING_FILE};

/// The game's own settings, laid over what the starter's settings state.
pub const SETTINGS_FILE: &str = "game.settings.json";

/// The game's rules: every table too small for files of its own, each a list of rows.
pub const RULES_FILE: &str = "rules.json";

/// The type the settings are read and named as.
pub const SETTINGS: &str = "settings";

/// Where every default file is.
pub const STARTER_DIR: &str = "starter";

/// The path of the default file of the type `table`: what every file of the type starts from.
pub fn default_file(table: &str) -> String {
    format!("{STARTER_DIR}/default.{table}.json")
}

/// A bundle's own fields, beside the parts it keeps.
pub const CONFIG_FILE: &str = "config.json";

pub const NOTE_EXTENSION: &str = "md";

pub const NAME_RULE: &str = "1 to 64 of a to z, 0 to 9, _ and -, not starting with -, maybe \
                             numbered as \" (1)\", never a Windows device name";

/// How a content file of a type is kept: one `<name>.<type>.json`, or a bundle folder
/// `<name>.<type>/` of its `config.json` and the parts its type declares. A type too small for that
/// keeps each as a row of a list, whose name is the row's word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileShape {
    Json,
    Bundle,
    /// A row of the list the game's rules keep of the type.
    Row,
    /// A row of the list that a file of this other type keeps, whichever of its files that is.
    RowOf(&'static str),
    /// One media file `<name>.<type>.<ext>`, and beside it `<name>.<type>.json` where it states
    /// anything. Its path is `<name>.<type>`, whichever its extension.
    Media(AssetKind),
    /// One file of code `<name>.<type>.<ext>`, with one of these extensions, whose fields are the
    /// JSON of the comment that opens it. Its path is `<name>.<type>`.
    Source(&'static [&'static str]),
}

impl FileShape {
    /// The extensions of the file a thing of the shape is, where its path leaves one out.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            FileShape::Media(kind) => kind.extensions(),
            FileShape::Source(extensions) => extensions,
            FileShape::Json | FileShape::Bundle | FileShape::Row | FileShape::RowOf(_) => &[],
        }
    }

    /// Whether a thing of the shape is a row of a list rather than files of its own.
    pub fn is_row(self) -> bool {
        matches!(self, FileShape::Row | FileShape::RowOf(_))
    }

    /// Whether the path of a thing of the shape leaves out the extension of its files.
    pub fn leaves_extension_out(self) -> bool {
        matches!(self, FileShape::Media(_) | FileShape::Source(_))
    }
}

/// How every type a registry holds is kept, by its table: a path alone tells its table, and what
/// file holds its fields follows from how the table is kept.
static SHAPES: RwLock<BTreeMap<&'static str, FileShape>> = RwLock::new(BTreeMap::new());

pub(super) fn keeps(table: &'static str, shape: FileShape) {
    let mut shapes = SHAPES.write().unwrap_or_else(PoisonError::into_inner);
    shapes.insert(table, shape);
}

/// How the type of the thing at `path` is kept, where a registry holds it.
pub fn shape_of(path: &str) -> Option<FileShape> {
    table_of(path).and_then(kept_as)
}

fn kept_as(table: &str) -> Option<FileShape> {
    let shapes = SHAPES.read().unwrap_or_else(PoisonError::into_inner);
    shapes.get(table).copied()
}

/// The part of a thing that holds its media file's or its code's fields, or the file itself, named
/// by its extension.
fn extension_part(ext: &str) -> String {
    format!(".{ext}")
}

/// The part of a media file that holds what it states.
pub const DATA_PART: &str = ".json";

/// The file `part` of the thing at `path` is: inside its folder, or beside its other files where
/// the part is only an extension.
pub fn part_file(path: &str, part: &str) -> String {
    if part.starts_with('.') {
        format!("{path}{part}")
    } else {
        format!("{path}/{part}")
    }
}

/// What a file is, told from its name and where it sits alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameFile {
    Settings,
    Rules,
    /// The default file of a type, or of the game's settings.
    Default(&'static str),
    Content {
        table: &'static str,
        shape: FileShape,
    },
    Media(AssetKind),
    Note,
    /// A file the game never reads, such as a seller's readme or an archive it came in.
    Other,
}

/// A type the folder may hold content of: its table, how its files are kept and, for a bundle, the
/// parts it keeps.
#[derive(Clone, Copy, Debug)]
pub struct FileType {
    pub table: &'static str,
    pub shape: FileShape,
    pub parts: &'static [PartSpec],
    /// Whether it has a default file.
    pub defaulted: bool,
}

/// The path of every content file and media file of a folder, from the game folder: a bundle by
/// its folder, a media file outside every bundle by its file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameFiles {
    pub content: BTreeSet<String>,
    pub media: BTreeSet<String>,
}

/// Everything a walk of the folder found, sorted by kind.
#[derive(Clone, Default)]
pub struct Listing {
    pub settings: bool,
    pub rules: bool,
    /// The types whose default file is there, the settings among them.
    pub defaults: BTreeSet<&'static str>,
    /// Every content file's path, by table, sorted bytewise.
    pub content: BTreeMap<&'static str, Vec<String>>,
    /// Every part of every bundle, by the bundle's path, each path from inside the bundle.
    pub parts: HashMap<String, Vec<String>>,
    pub media: Vec<String>,
    pub notes: Vec<String>,
    pub other: Vec<String>,
}

impl Listing {
    pub fn files(&self) -> GameFiles {
        GameFiles {
            content: self.content.values().flatten().cloned().collect(),
            media: self.media.iter().cloned().collect(),
        }
    }

    pub fn paths_of(&self, table: &str) -> Vec<String> {
        self.content.get(table).cloned().unwrap_or_default()
    }

    /// The thing the listing holds that `file` is a part of, when it is one.
    pub fn bundle_holding(&self, file: &str) -> Option<&str> {
        let beside = file.rsplit_once('.').map(|(path, _)| path);
        file.match_indices('/')
            .map(|(end, _)| &file[..end])
            .chain(beside)
            .find_map(|path| {
                self.parts
                    .get_key_value(path)
                    .map(|(path, _)| path.as_str())
            })
    }

    /// Every file the content file at `path` is kept in.
    pub fn files_of(&self, path: &str) -> Vec<String> {
        match self.parts.get(path) {
            Some(parts) => parts.iter().map(|part| part_file(path, part)).collect(),
            None => vec![path.to_owned()],
        }
    }
}

/// What `name`, the last part of `path`, says it is. A name that says nothing the game reads is
/// another file: it stays in the folder, and the game never looks at it.
pub fn classify(
    path: &str,
    dir: bool,
    types: &[FileType],
) -> Result<Option<GameFile>, ContentProblem> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.starts_with('.') {
        return Ok(None);
    }
    let (stem, rest) = name
        .split_once('.')
        .map_or((name, None), |(stem, rest)| (stem, Some(rest)));
    if dir {
        let bundle = rest.and_then(|table| {
            types
                .iter()
                .find(|ty| ty.table == table && ty.shape == FileShape::Bundle)
        });
        return match bundle {
            Some(ty) => content_named(stem, name, ty, FileShape::Bundle),
            None => Ok(None),
        };
    }
    if path == SETTINGS_FILE {
        return Ok(Some(GameFile::Settings));
    }
    if path == RULES_FILE {
        return Ok(Some(GameFile::Rules));
    }
    if name == SETTINGS_FILE {
        return Err(misplaced(name, "settings"));
    }
    if name == RULES_FILE {
        return Err(misplaced(name, "rules"));
    }
    if let Some(table) = default_of(path, types) {
        return Ok(Some(GameFile::Default(table)));
    }
    if let Some((ty, ext)) = rest.and_then(|rest| extension_left_out(rest, types)) {
        let known = ty.shape.extensions();
        let data = matches!(ty.shape, FileShape::Media(_)) && ext == "json";
        if !data && !known.contains(&ext) {
            let known: Vec<String> = known.iter().map(|ext| ext.to_uppercase()).collect();
            return Err(ContentProblem::new(
                "another container",
                name,
                format!("a {} is a {}", ty.table, known.join(" or a ")),
            ));
        }
        return content_named(stem, name, ty, ty.shape);
    }
    // Nothing names a note or fetches it by URL, so its name is free, as README.md is.
    if rest == Some(NOTE_EXTENSION) {
        return Ok(Some(GameFile::Note));
    }
    if let Some(table) = rest
        .and_then(|rest| rest.strip_suffix(".json"))
        .filter(|table| !table.is_empty() && !table.contains('.'))
    {
        return match types.iter().find(|ty| ty.table == table) {
            Some(ty) if ty.shape == FileShape::Json => {
                content_named(stem, name, ty, FileShape::Json)
            }
            Some(ty) if ty.shape == FileShape::Row => Err(ContentProblem::new(
                "row kept as a file",
                format!("file {name}"),
                format!("a row of {table} in {RULES_FILE}"),
            )),
            Some(FileType {
                shape: FileShape::RowOf(list),
                ..
            }) => Err(ContentProblem::new(
                "row kept as a file",
                format!("file {name}"),
                format!("a row of {table} in a file of the type {list}"),
            )),
            Some(ty) if ty.shape.leaves_extension_out() => content_named(stem, name, ty, ty.shape),
            Some(ty) => Err(ContentProblem::new(
                "bundle kept as one file",
                format!("file {name}"),
                format!(
                    "a folder {stem}.{}/ holding {CONFIG_FILE}: {} files are bundles",
                    ty.table, ty.table
                ),
            )),
            None => Err(unknown_type(name, table, types, FileShape::Json)),
        };
    }
    match AssetKind::of(name) {
        Some(_) if name.contains('#') => Err(ContentProblem::new(
            "invalid name",
            format!("{name:?}"),
            "a media file named without #, which a path to it reads as where its name ends",
        )),
        Some(kind) => Ok(Some(GameFile::Media(kind))),
        None => Ok(Some(GameFile::Other)),
    }
}

/// The type whose default file is at `path`.
pub fn default_of(path: &str, types: &[FileType]) -> Option<&'static str> {
    let named = default_named(path)?;
    let defaulted = types.iter().filter(|ty| ty.defaulted).map(|ty| ty.table);
    defaulted.chain([SETTINGS]).find(|table| *table == named)
}

/// The type `path` names, where it is that of a [`default_file`].
pub(super) fn default_named(path: &str) -> Option<&str> {
    let file = path.strip_prefix(STARTER_DIR)?;
    file.strip_prefix("/default.")?.strip_suffix(".json")
}

fn content_named(
    stem: &str,
    name: &str,
    ty: &FileType,
    shape: FileShape,
) -> Result<Option<GameFile>, ContentProblem> {
    if !valid_name(stem) {
        return Err(ContentProblem::new(
            "invalid name",
            format!("{name:?}"),
            NAME_RULE,
        ));
    }
    Ok(Some(GameFile::Content {
        table: ty.table,
        shape,
    }))
}

fn misplaced(name: &str, what: &str) -> ContentProblem {
    ContentProblem::new(
        "unknown file",
        format!("file {name}"),
        format!("the game's {what} at {name}"),
    )
}

fn unknown_type(name: &str, table: &str, types: &[FileType], shape: FileShape) -> ContentProblem {
    let known: Vec<String> = types
        .iter()
        .filter(|ty| ty.shape == shape)
        .map(|ty| ty.table.to_owned())
        .collect();
    ContentProblem::new(
        "unknown type",
        format!("{name}: {table:?}"),
        "a type the game has content of",
    )
    .near(nearest(&known, table).map(|near| format!("{near:?}")))
}

/// Whether `name`, a file's name before its first dot or a folder's whole name, is one a disk and
/// a URL both keep as it is.
pub fn valid_name(name: &str) -> bool {
    let base = numbered(name).map_or(name, |(base, _)| base);
    (1..=64).contains(&name.len())
        && !base.is_empty()
        && !base.starts_with('-')
        && base.chars().all(name_char)
        && !is_device(base)
}

/// Whether `c` may stand in a file's or a folder's name.
pub fn name_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'
}

/// Whether `name` is one Windows keeps for a device, which no file can be named.
pub fn is_device(name: &str) -> bool {
    const DEVICES: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    DEVICES
        .iter()
        .any(|device| device.eq_ignore_ascii_case(name))
}

/// `name` split into what it numbers and its number, when it ends in " (n)".
pub fn numbered(name: &str) -> Option<(&str, u32)> {
    let (base, number) = name.strip_suffix(')')?.rsplit_once(" (")?;
    let valid = !number.starts_with('0') && number.bytes().all(|b| b.is_ascii_digit());
    valid.then(|| number.parse().ok().map(|number| (base, number)))?
}

/// The name a content file or media file goes by: its file name before the first dot.
pub fn name_of(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.split_once('.').map_or(file, |(name, _)| name)
}

/// The folder holding `path`, empty at the top of the game folder.
pub fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// The file a content file's own fields are read from: the file itself, a bundle's config, what
/// states anything beside a media file, or the code whose opening comment holds them.
pub fn fields_file(path: &str) -> String {
    if path.ends_with(".json") {
        return path.to_owned();
    }
    match shape_of(path) {
        Some(FileShape::Media(_)) => part_file(path, DATA_PART),
        Some(FileShape::Source([ext, ..])) => part_file(path, &extension_part(ext)),
        _ => format!("{path}/{CONFIG_FILE}"),
    }
}

/// The path of the thing `file` is the media, the data or the code of, where the paths of its type
/// leave the extension out: none for the file every thing of a type starts from, which is no thing.
pub fn without_extension(file: &str) -> Option<&str> {
    let (path, ext) = file.rsplit_once('.')?;
    let shape = shape_of(path)?;
    if table_of(path).is_some_and(|table| default_file(table) == file) {
        return None;
    }
    let known =
        shape.extensions().contains(&ext) || matches!(shape, FileShape::Media(_)) && ext == "json";
    known.then_some(path)
}

/// Whether `file` holds what a media file states, which one that states nothing goes without.
pub fn may_be_left_out(file: &str) -> bool {
    file.strip_suffix(DATA_PART)
        .and_then(shape_of)
        .is_some_and(|shape| matches!(shape, FileShape::Media(_)))
}

/// The fields `text`, what `file` holds, states as JSON, each where it is in the file: all of it, or
/// of code the comment that opens it, everything else blanked out.
pub fn fields_text<'t>(file: &str, text: &'t str) -> Cow<'t, str> {
    if file.ends_with(".json") {
        return Cow::Borrowed(text);
    }
    match opening_comment(text) {
        Some((comment, _)) => Cow::Owned(format!("  {comment}")),
        None => Cow::Borrowed("{}"),
    }
}

/// What the comment that opens `code` says, and the code after it.
pub fn opening_comment(code: &str) -> Option<(&str, &str)> {
    code.strip_prefix("/*")?.split_once("*/")
}

/// `file` as it holds `fields`, a thing's own fields as JSON, where it holds `text` now: nothing
/// where it goes without stating anything.
pub fn with_fields(file: &str, text: &str, fields: &[u8]) -> Option<Vec<u8>> {
    let states = |fields: &[u8]| {
        let read = serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(fields);
        read.map_or(true, |fields| !fields.is_empty())
    };
    if file.ends_with(".json") {
        return (states(fields) || !may_be_left_out(file)).then(|| fields.to_vec());
    }
    let (apart, code) = match opening_comment(text) {
        Some((_, code)) => ("", code),
        None => ("\n", text),
    };
    if !states(fields) {
        return Some(code.strip_prefix('\n').unwrap_or(code).as_bytes().to_vec());
    }
    // Only a string of the fields can hold what would end the comment, and JSON writes it another
    // way too.
    let fields = String::from_utf8_lossy(fields).replace("*/", "*\\/");
    Some(format!("/*{}*/{apart}{code}", fields.trim_end()).into_bytes())
}

/// The path of the content file of `table` named `name` in `folder`.
pub fn content_path(folder: &str, name: &str, table: &str, shape: FileShape) -> String {
    let file = match shape {
        FileShape::Json => format!("{name}.{table}.json"),
        FileShape::Bundle | FileShape::Media(_) | FileShape::Source(_) => {
            format!("{name}.{table}")
        }
        FileShape::Row | FileShape::RowOf(_) => return name.to_owned(),
    };
    match folder {
        "" => file,
        folder => format!("{folder}/{file}"),
    }
}

/// The type a content path names in its file name.
pub fn table_of(path: &str) -> Option<&str> {
    let file = path.rsplit('/').next()?;
    let rest = file.split_once('.')?.1;
    Some(rest.strip_suffix(".json").unwrap_or(rest))
}

/// The thing `file` is a part of, and what part of it, when it is one: the first folder on its
/// path named as a bundle of a type among `bundles`, the bundle types' tables, or the thing whose
/// path leaves out the file's extension.
pub fn bundle_of<'f>(file: &'f str, bundles: &[&str]) -> Option<(&'f str, &'f str)> {
    let mut at = 0;
    for segment in file.split('/') {
        let end = at + segment.len();
        if end == file.len() {
            return without_extension(file).map(|path| file.split_at(path.len()));
        }
        if segment
            .split_once('.')
            .is_some_and(|(_, table)| bundles.contains(&table))
        {
            return Some((&file[..end], &file[end + 1..]));
        }
        at = end + 1;
    }
    None
}

/// The table of every type among `types` kept as a bundle.
pub fn bundle_tables(types: &[FileType]) -> Vec<&'static str> {
    types
        .iter()
        .filter(|ty| ty.shape == FileShape::Bundle)
        .map(|ty| ty.table)
        .collect()
}

/// Walks the whole folder, sorting every file by what its name says, and reports every file and
/// folder that says nothing it may hold, every case clash, and every bundle's missing or stray
/// parts.
pub fn list_files(folder: &dyn ContentFolder, types: &[FileType]) -> (Listing, Vec<LoadError>) {
    let mut listing = Listing::default();
    let mut errors = Vec::new();
    walk(folder, "", types, &mut listing, &mut errors);
    for paths in listing.content.values_mut() {
        paths.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    }
    listing.media.sort_unstable();
    listing.notes.sort_unstable();
    listing.other.sort_unstable();
    (listing, errors)
}

fn walk(
    folder: &dyn ContentFolder,
    dir: &str,
    types: &[FileType],
    listing: &mut Listing,
    errors: &mut Vec<LoadError>,
) {
    let entries = entries(folder, dir);
    clashes(dir, &entries, errors);
    let mut beside: BTreeMap<String, (&'static str, Vec<String>)> = BTreeMap::new();
    for entry in entries {
        let path = join(dir, &entry.name);
        match classify(&path, entry.dir, types) {
            Ok(None) if entry.dir => walk(folder, &path, types, listing, errors),
            Ok(None) => {}
            Ok(Some(GameFile::Settings)) => listing.settings = true,
            Ok(Some(GameFile::Rules)) => listing.rules = true,
            Ok(Some(GameFile::Default(table))) => {
                listing.defaults.insert(table);
            }
            Ok(Some(GameFile::Note)) => listing.notes.push(path),
            Ok(Some(GameFile::Other)) => listing.other.push(path),
            Ok(Some(GameFile::Media(_))) => listing.media.push(path),
            Ok(Some(GameFile::Content { table, shape })) if shape.leaves_extension_out() => {
                if let Some((thing, ext)) = path.rsplit_once('.') {
                    let (_, parts) = beside
                        .entry(thing.to_owned())
                        .or_insert((table, Vec::new()));
                    parts.push(extension_part(ext));
                }
            }
            Ok(Some(GameFile::Content { table, shape })) => {
                if shape == FileShape::Bundle {
                    let declared = types
                        .iter()
                        .find(|ty| ty.table == table)
                        .map_or(&[][..], |ty| ty.parts);
                    let parts = bundle_parts(folder, &path, declared, errors);
                    listing.parts.insert(path.clone(), parts);
                }
                listing.content.entry(table).or_default().push(path);
            }
            Err(problem) => errors.push(LoadError {
                file: path,
                at: ErrorPlace::WholeFile,
                problem,
            }),
        }
    }
    for (path, (table, parts)) in beside {
        errors.extend(several_files(&path, &parts));
        listing.content.entry(table).or_default().push(path.clone());
        listing.parts.insert(path, parts);
    }
}

/// What is wrong with the thing at `path` having `parts`, where it is more than one file.
fn several_files(path: &str, parts: &[String]) -> Option<LoadError> {
    let files: Vec<String> = parts
        .iter()
        .filter(|part| *part != DATA_PART)
        .map(|part| {
            let file = part_file(path, part);
            file.rsplit('/').next().unwrap_or(&file).to_owned()
        })
        .collect();
    (files.len() > 1).then(|| LoadError {
        file: path.to_owned(),
        at: ErrorPlace::WholeFile,
        problem: ContentProblem::new(
            SEVERAL_FILES,
            format!("two files for {}: {}", name_of(path), files.join(" and ")),
            "one of them",
        ),
    })
}

/// The rule a thing breaks that is one file, when there are several.
const SEVERAL_FILES: &str = "two files for one";

/// The type among `types` that `rest`, a file's name after its first dot, says its file is of where
/// paths of the type leave the extension out, and the extension.
fn extension_left_out<'t, 'r>(
    rest: &'r str,
    types: &'t [FileType],
) -> Option<(&'t FileType, &'r str)> {
    let (table, ext) = rest.split_once('.')?;
    let ty = types
        .iter()
        .find(|ty| ty.table == table && ty.shape.leaves_extension_out())?;
    (!ext.contains('.')).then_some((ty, ext))
}

/// `listing`, and the `errors` listing a folder found, as listing `folder` again finds them when
/// only the parts of `bundles`, each a bundle the listing holds, changed: those bundles listed
/// again, and the rest as it was.
pub fn relist_bundles(
    listing: &Listing,
    errors: &[LoadError],
    folder: &dyn ContentFolder,
    bundles: &BTreeSet<&str>,
    types: &[FileType],
) -> (Listing, Vec<LoadError>) {
    let mut listing = listing.clone();
    let mut errors: Vec<LoadError> = errors
        .iter()
        .filter(|error| !bundles.iter().any(|bundle| of_bundle(error, bundle)))
        .cloned()
        .collect();
    for &bundle in bundles {
        let declared = listing
            .content
            .iter()
            .find(|(_, paths)| {
                paths
                    .binary_search_by(|path| path.as_bytes().cmp(bundle.as_bytes()))
                    .is_ok()
            })
            .and_then(|(table, _)| types.iter().find(|ty| ty.table == *table))
            .map_or(&[][..], |ty| ty.parts);
        let parts = match types.iter().find(|ty| Some(ty.table) == table_of(bundle)) {
            Some(ty) if ty.shape.leaves_extension_out() => {
                let parts = files_beside(folder, bundle, ty.shape);
                errors.extend(several_files(bundle, &parts));
                parts
            }
            _ => bundle_parts(folder, bundle, declared, &mut errors),
        };
        listing.parts.insert(bundle.to_owned(), parts);
    }
    (listing, errors)
}

/// The files `folder` holds of the thing at `path`, by their extensions.
pub(super) fn files_beside(
    folder: &dyn ContentFolder,
    path: &str,
    shape: FileShape,
) -> Vec<String> {
    let mut parts: Vec<String> = shape
        .extensions()
        .iter()
        .chain(matches!(shape, FileShape::Media(_)).then_some(&"json"))
        .map(|ext| extension_part(ext))
        .filter(|part| folder.version(&part_file(path, part)).is_some())
        .collect();
    parts.sort_unstable();
    parts
}

/// Whether listing the parts of `bundle` reported `error`.
fn of_bundle(error: &LoadError, bundle: &str) -> bool {
    error
        .file
        .strip_prefix(bundle)
        .is_some_and(|rest| rest.starts_with('/'))
        || (error.file == bundle && [MISSING_FILE, SEVERAL_FILES].contains(&error.problem.rule))
}

/// Every file of the bundle at `path`, from inside it, reporting a missing config and every file
/// its type doesn't declare.
fn bundle_parts(
    folder: &dyn ContentFolder,
    path: &str,
    declared: &[PartSpec],
    errors: &mut Vec<LoadError>,
) -> Vec<String> {
    let mut files = Vec::new();
    every_file(folder, path, "", &mut files, errors);
    if !files.iter().any(|file| file == CONFIG_FILE) {
        errors.push(LoadError {
            file: path.to_owned(),
            at: ErrorPlace::WholeFile,
            problem: ContentProblem::new(
                MISSING_FILE,
                format!("no {CONFIG_FILE} in {path}/"),
                format!("{CONFIG_FILE} holding the bundle's fields"),
            ),
        });
    }
    files.retain(|file| {
        let known = file == CONFIG_FILE || declared.iter().any(|spec| spec.matches(file));
        if !known {
            let expected: Vec<String> = std::iter::once(CONFIG_FILE.to_owned())
                .chain(declared.iter().map(PartSpec::describe))
                .collect();
            errors.push(LoadError {
                file: format!("{path}/{file}"),
                at: ErrorPlace::WholeFile,
                problem: ContentProblem::new(
                    "unknown part",
                    format!("file {file}"),
                    format!("only {} in the bundle", expected.join(", ")),
                ),
            });
        }
        known
    });
    files
}

fn every_file(
    folder: &dyn ContentFolder,
    bundle: &str,
    inner: &str,
    out: &mut Vec<String>,
    errors: &mut Vec<LoadError>,
) {
    let entries = entries(folder, &join(bundle, inner));
    clashes(&join(bundle, inner), &entries, errors);
    for entry in entries
        .into_iter()
        .filter(|entry| !entry.name.starts_with('.'))
    {
        let path = join(inner, &entry.name);
        if entry.dir {
            every_file(folder, bundle, &path, out, errors);
        } else {
            out.push(path);
        }
    }
}

fn clashes(dir: &str, entries: &[FolderEntry], errors: &mut Vec<LoadError>) {
    let mut seen: HashMap<String, &FolderEntry> = HashMap::with_capacity(entries.len());
    for entry in entries {
        let first = *seen.entry(entry.name.to_ascii_lowercase()).or_insert(entry);
        if !std::ptr::eq(first, entry) {
            errors.push(LoadError {
                file: join(dir, &entry.name),
                at: ErrorPlace::WholeFile,
                problem: ContentProblem::new(
                    "case clash",
                    format!("{} and {}", join(dir, &first.name), join(dir, &entry.name)),
                    "names unique in their folder ignoring case",
                ),
            });
        }
    }
}

fn entries(folder: &dyn ContentFolder, dir: &str) -> Vec<FolderEntry> {
    let mut entries: Vec<FolderEntry> = folder
        .entries(dir)
        .into_iter()
        .filter(|entry| !entry.name.starts_with('.'))
        .collect();
    entries.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    entries
}

fn join(dir: &str, name: &str) -> String {
    match (dir, name) {
        ("", name) => name.to_owned(),
        (dir, "") => dir.to_owned(),
        (dir, name) => format!("{dir}/{name}"),
    }
}
