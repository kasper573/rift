use std::any::Any;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use schemars::generate::SchemaSettings;

use super::check::RowCheck;
use super::files::{CONFIG_FILE, DATA_PART, FileShape, fields_file, part_file, valid_name};
use super::gltf::GltfInfo;
use super::id::{ContentScope, with_content};
use super::load::{
    ContentFolder, FileHash, FileVersion, FileWriter, ParseError, names_missing_files,
    reference_errors, shape_error,
};
use super::locate::JsonIndex;
use super::named::RowNames;
use super::report::{ContentProblem, ErrorPlace, LoadError};
use super::table::ContentFile;
use crate::core::content::FileSize;
use crate::core::units::Seconds;

/// A type whose files are bundles: a folder of its `config.json` and the parts it declares, read and
/// written with its fields. A part is never named from outside the bundle, so the bundle moves,
/// renames and copies as one.
pub trait Bundle: ContentFile {
    const PARTS: &'static [PartSpec];
    /// The parts `write_parts` writes: one it leaves unwritten is no part of the bundle any more.
    const WRITTEN: &'static [PartSpec] = &[];
    /// The parts play reads only as it comes to them: a client fetches one from the server when it
    /// is first read rather than with the rest of the content.
    const STREAMED: &'static [PartSpec] = &[];

    /// The shape of each part it holds as JSON, by its name in the bundle, which the content
    /// version covers as it covers the config's.
    fn part_shapes(_settings: &SchemaSettings) -> BTreeMap<&'static str, serde_json::Value> {
        BTreeMap::new()
    }

    fn read_parts(&mut self, parts: &mut Parts);

    fn write_parts(&self, bundle: &str, writer: &mut FileWriter) -> std::io::Result<()>;

    /// The code under the comment its fields are written in, for a type kept as code.
    fn code(&self) -> Option<&str> {
        None
    }
}

/// A part a bundle type keeps beside its config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartSpec {
    /// One file, `<name>.<ext>` with one of `exts`: `image.png`, `clip.wav`.
    File {
        name: &'static str,
        exts: &'static [&'static str],
    },
    /// A folder of files each named by its key: `letters/<letter>.wav`.
    Keyed {
        folder: &'static str,
        exts: &'static [&'static str],
    },
}

impl PartSpec {
    pub fn matches(&self, part: &str) -> bool {
        match *self {
            PartSpec::File { name, exts } => part
                .strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('.'))
                .is_some_and(|ext| exts.contains(&ext)),
            PartSpec::Keyed { folder, exts } => part
                .strip_prefix(folder)
                .and_then(|rest| rest.strip_prefix('/'))
                .and_then(|file| file.rsplit_once('.'))
                .is_some_and(|(key, ext)| valid_name(key) && exts.contains(&ext)),
        }
    }

    /// The extensions a file of the part may have.
    pub fn exts(&self) -> &'static [&'static str] {
        match *self {
            PartSpec::File { exts, .. } | PartSpec::Keyed { exts, .. } => exts,
        }
    }

    /// The path in its bundle of the part with the extension `ext`, the file `key` of a keyed
    /// folder.
    pub fn named(&self, key: &str, ext: &str) -> String {
        match self {
            PartSpec::File { name, .. } => format!("{name}.{ext}"),
            PartSpec::Keyed { folder, .. } => format!("{folder}/{key}.{ext}"),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            PartSpec::File { name, exts } => format!("{name}.{}", exts.join("|")),
            PartSpec::Keyed { folder, exts } => format!("{folder}/<name>.{}", exts.join("|")),
        }
    }
}

/// A part of a bundle left in its folder, to read when it is first needed.
#[derive(Clone)]
pub struct StoredPart {
    folder: Arc<dyn ContentFolder>,
    path: String,
}

impl StoredPart {
    pub fn read(&self) -> std::io::Result<Vec<u8>> {
        self.folder.read(&self.path)
    }

    /// Whether it is the very part `other` is, of the same folder.
    pub fn is(&self, other: &StoredPart) -> bool {
        Arc::ptr_eq(&self.folder, &other.folder) && self.path == other.path
    }

    /// The part's path from the game folder.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// What tells this version of the part from every other, as its folder tells it.
    pub fn version(&self) -> Option<FileVersion> {
        self.folder.version(&self.path)
    }

    /// Whether its version tells it apart only while what the program holds in memory stays as
    /// it is.
    pub fn held_in_memory(&self) -> bool {
        self.folder.held_in_memory(&self.path)
    }
}

impl std::fmt::Debug for StoredPart {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.path)
    }
}

/// A bundle's row as content holds it, for its type to take from it what its files hold still.
pub(super) struct StoodRow<'a> {
    pub row: Arc<dyn Any + Send + Sync>,
    pub names: Arc<RowNames>,
    /// The files that changed since it was read.
    pub changed: Cow<'a, BTreeSet<String>>,
}

/// The parts of one bundle as the loader found them, for its type to read with its fields.
pub struct Parts<'a> {
    bundle: &'a str,
    files: &'a [String],
    folder: &'a Arc<dyn ContentFolder>,
    scope: &'a ContentScope,
    thorough: bool,
    base: Option<(&'a str, &'a [String])>,
    stood: Option<StoodRow<'a>>,
    errors: Vec<LoadError>,
    indexes: Vec<(String, Arc<JsonIndex>)>,
    names: RowNames,
    hashes: Vec<(String, FileHash)>,
    whole: bool,
}

impl<'a> Parts<'a> {
    pub fn new(
        bundle: &'a str,
        files: &'a [String],
        folder: &'a Arc<dyn ContentFolder>,
        scope: &'a ContentScope,
        thorough: bool,
    ) -> Parts<'a> {
        Parts {
            bundle,
            files,
            folder,
            scope,
            thorough,
            base: None,
            stood: None,
            errors: Vec::new(),
            indexes: Vec::new(),
            names: RowNames::default(),
            hashes: Vec::new(),
            whole: true,
        }
    }

    /// The parts of a thing based on the one at `base`, which keeps the parts `files`.
    pub fn based_on(self, base: &'a str, files: &'a [String]) -> Parts<'a> {
        Parts {
            base: Some((base, files)),
            ..self
        }
    }

    /// The parts of the bundle content holds as `stood`.
    pub(super) fn once_stood(self, stood: Option<StoodRow<'a>>) -> Parts<'a> {
        Parts { stood, ..self }
    }

    /// The bundle as content holds it, where the JSON part at `part` is the file it was read from:
    /// what that part holds, and all it names, is then as it was.
    pub fn stood<Row: ContentFile>(&mut self, part: &str) -> Option<Arc<Row>> {
        let file = self.path(part);
        let stood = self.stood.as_ref().filter(|_| self.stands(&file))?;
        let row = stood.row.clone().downcast::<Row>().ok()?;
        self.names.take_part_of(&stood.names, &file).then_some(row)
    }

    /// The bundle as content holds it, whichever of its files changed since: [`Parts::stands`]
    /// tells it of each.
    pub fn standing<Row: ContentFile>(&self) -> Option<Arc<Row>> {
        self.stood.as_ref()?.row.clone().downcast::<Row>().ok()
    }

    /// Whether the file at `path` from the game folder is the one the bundle as content holds it
    /// was read from.
    pub fn stands(&self, path: &str) -> bool {
        (self.stood.as_ref()).is_some_and(|stood| !stood.changed.contains(path))
    }

    /// The parts of what the thing is based on, where it is based on another: what is wrong with
    /// them is told at that thing alone.
    pub fn of_base(&self) -> Option<Parts<'a>> {
        let (base, files) = self.base?;
        Some(Parts::new(
            base,
            files,
            self.folder,
            self.scope,
            self.thorough,
        ))
    }

    pub fn bundle(&self) -> &str {
        self.bundle
    }

    /// Whether the bundle is held to the thorough checks, as [`super::Loading::rechecks`] tells:
    /// otherwise a type reads only the parts play needs at once, and leaves the rest stored to
    /// read when they are first needed.
    pub fn thorough(&self) -> bool {
        self.thorough
    }

    /// The part at `part` left in the folder, to read later.
    pub fn stored(&self, part: &str) -> StoredPart {
        StoredPart {
            folder: self.folder.clone(),
            path: self.path(part),
        }
    }

    /// The path from the game folder of the part at `part` in the bundle.
    pub fn path(&self, part: &str) -> String {
        part_file(self.bundle, part)
    }

    /// Whether the folder vouches for the part at `part` as it stands
    /// ([`ContentFolder::checked`]).
    pub fn vouched(&self, part: &str) -> bool {
        self.folder.checked(&self.path(part)).is_some()
    }

    /// The size in pixels of the image at `part`, when it decodes.
    pub fn image_size(&self, part: &str) -> Option<(u32, u32)> {
        let path = self.path(part);
        let bytes = self.folder.read(&path).ok()?;
        let checked = self.folder.checked(&path);
        super::media::image_size(
            &path,
            checked.as_ref().map(|file| file.hash.as_str()),
            &bytes,
        )
    }

    /// What the model at `part` holds and how much its file weighs, when it reads.
    pub fn gltf_info(&mut self, part: &str) -> Option<(GltfInfo, FileSize)> {
        let path = self.path(part);
        let (bytes, hash) = self.hashed(&path)?;
        let info = super::media::gltf_info(&path, Some(&hash.hash), &bytes)?;
        Some((info, FileSize(bytes.len())))
    }

    /// How long the sound at `part` plays, when it reads.
    pub fn sound_length(&mut self, part: &str) -> Option<Seconds> {
        let path = self.path(part);
        let (bytes, hash) = self.hashed(&path)?;
        super::media::sound_length(&path, Some(&hash.hash), &bytes)
    }

    /// The file at `path` and its hash, which the load then needs not read it again for.
    fn hashed(&mut self, path: &str) -> Option<(Vec<u8>, FileHash)> {
        let bytes = self.folder.read(path).ok()?;
        let hash = self.folder.checked(path).unwrap_or_else(|| {
            let hash = self.folder.hash_at_hand(path);
            let hash = hash.unwrap_or_else(|| FileHash::of(&bytes));
            self.hashes.push((path.to_owned(), hash.clone()));
            hash
        });
        Some((bytes, hash))
    }

    /// The problems `check` found in the bundle's config, each at its place there.
    pub fn config_errors(&mut self, check: RowCheck) {
        let beside = self.path(DATA_PART) == fields_file(self.bundle);
        let own = if beside { DATA_PART } else { CONFIG_FILE };
        for error in check.into_errors() {
            self.json_error(own, &error.pointer, error.problem);
        }
    }

    /// The media file a thing kept as one is, telling that it has none where only what it states
    /// is there.
    pub fn media(&mut self, shape: FileShape) -> Option<String> {
        let found = shape
            .extensions()
            .iter()
            .map(|ext| format!(".{ext}"))
            .find(|part| self.has(part));
        if found.is_none() {
            let known: Vec<String> = shape
                .extensions()
                .iter()
                .map(|ext| format!(".{ext}"))
                .collect();
            let data = fields_file(self.bundle);
            let name = data.rsplit('/').next().unwrap_or(&data);
            self.errors.push(LoadError {
                file: data.clone(),
                at: ErrorPlace::WholeFile,
                problem: ContentProblem::new(
                    "missing file",
                    format!("{name} has nothing beside it that plays"),
                    format!("a {} file of its name beside it", known.join(" or a ")),
                )
                .gap(),
            });
        }
        found
    }

    pub fn has(&self, part: &str) -> bool {
        self.files.iter().any(|file| file == part)
    }

    /// The part a `PartSpec::File` names, as its path inside the bundle, when the bundle keeps it.
    pub fn file(&self, spec: PartSpec) -> Option<&'a str> {
        let files: &'a [String] = self.files;
        files
            .iter()
            .find(|file| *file != CONFIG_FILE && spec.matches(file))
            .map(String::as_str)
    }

    /// The part a `PartSpec::File` names, telling the bundle lacks it when it has none.
    pub fn required(&mut self, spec: PartSpec) -> Option<&'a str> {
        let found = self.file(spec);
        if found.is_none() {
            self.error(
                "",
                ErrorPlace::WholeFile,
                ContentProblem::new(
                    "missing file",
                    format!("no {} in {}/", spec.describe(), self.bundle),
                    format!("{} in the bundle", spec.describe()),
                )
                .gap(),
            );
        }
        found
    }

    /// Every part of a keyed folder, by key, as paths inside the bundle.
    pub fn keyed(&self, spec: PartSpec) -> Vec<(&'a str, &'a str)> {
        let PartSpec::Keyed { folder, .. } = spec else {
            return Vec::new();
        };
        let files: &'a [String] = self.files;
        files
            .iter()
            .filter(|file| spec.matches(file))
            .filter_map(|file| {
                let name = file.strip_prefix(folder)?.strip_prefix('/')?;
                Some((name.rsplit_once('.')?.0, file.as_str()))
            })
            .collect()
    }

    pub fn text(&mut self, part: &str) -> Option<String> {
        let bytes = self.bytes(part)?;
        match String::from_utf8(bytes) {
            Ok(text) => Some(text),
            Err(_) => {
                self.error(
                    part,
                    ErrorPlace::WholeFile,
                    ContentProblem::new("unreadable file", "not UTF-8", "a readable UTF-8 file"),
                );
                None
            }
        }
    }

    pub fn bytes(&mut self, part: &str) -> Option<Vec<u8>> {
        match self.folder.read(&self.path(part)) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                self.error(
                    part,
                    ErrorPlace::WholeFile,
                    ContentProblem::new("unreadable file", error, "a readable file"),
                );
                None
            }
        }
    }

    /// What `read` makes of the text of the JSON part at `part`, in the content scope the bundle was
    /// read in, reporting its shape and every dangling reference in it at its own file.
    pub fn json<T>(
        &mut self,
        part: &str,
        read: impl FnOnce(&str) -> Result<T, ParseError>,
    ) -> Option<T> {
        let text = self.text(part)?;
        let file = self.path(part);
        let index = Arc::new(JsonIndex::of(&text));
        self.indexes.push((file.clone(), index.clone()));
        let (parsed, scope) = with_content(self.scope.clone(), || read(&text));
        match parsed {
            Ok(value) => {
                self.errors.extend(reference_errors(
                    &file,
                    scope.leaves(),
                    &index,
                    |pointers| {
                        pointers
                            .iter()
                            .map(|pointer| (*pointer).to_owned())
                            .collect()
                    },
                ));
                self.names.take_part(file.clone(), scope.leaves());
                self.whole &= !names_missing_files(scope.leaves());
                Some(value)
            }
            Err(error) => {
                self.errors.push(shape_error(&file, &error, &index));
                self.whole = false;
                None
            }
        }
    }

    pub fn error(&mut self, part: &str, at: ErrorPlace, problem: ContentProblem) {
        let file = if part.is_empty() {
            self.bundle.to_owned()
        } else {
            self.path(part)
        };
        self.errors.push(LoadError { file, at, problem });
    }

    /// A problem at `pointer` in the JSON part at `part`.
    pub fn json_error(&mut self, part: &str, pointer: &str, problem: ContentProblem) {
        let file = self.path(part);
        let index = match self.indexes.iter().find(|(known, _)| *known == file) {
            Some((_, index)) => Some(index.clone()),
            None => self
                .folder
                .read(&file)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .map(|text| Arc::new(JsonIndex::of(&text))),
        };
        let at = match index.and_then(|index| index.position(pointer)) {
            Some((line, column)) => ErrorPlace::Json {
                line,
                column,
                pointer: pointer.to_owned(),
            },
            None => ErrorPlace::WholeFile,
        };
        self.errors.push(LoadError { file, at, problem });
    }

    pub fn errors(&mut self) -> &mut Vec<LoadError> {
        &mut self.errors
    }

    pub(super) fn finish(self) -> PartsRead {
        PartsRead {
            errors: self.errors,
            indexes: self.indexes,
            names: self.names,
            hashes: self.hashes,
            whole: self.whole,
        }
    }
}

/// What reading a bundle's parts found: its problems, the index of each JSON part, what the parts
/// name, the hash of each part read whole that nothing vouched for, and
/// whether every JSON part parsed naming only files there are.
pub(super) struct PartsRead {
    pub errors: Vec<LoadError>,
    pub indexes: Vec<(String, Arc<JsonIndex>)>,
    pub names: RowNames,
    pub hashes: Vec<(String, FileHash)>,
    pub whole: bool,
}
