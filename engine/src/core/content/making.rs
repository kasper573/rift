//! Loading a game that is still being made. A thing that lacks a value has no row, and one new
//! creature without a look must not empty the area it stands in: such a thing is read as it last
//! was when whole, or where it never was, the game is read without it and without whatever names
//! it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::Arc;

use serde_json::Value;

use super::files::{Listing, SETTINGS, default_file, fields_file, list_files};
use super::id::{ContentScope, with_content};
use super::identity::{Filed, read_header};
use super::layers::Under;
use super::load::{
    ContentFolder, ContentRegistry, FileHash, FileKey, FileVersion, FolderEntry, KeptFrom,
    LoadPurpose, Reads, Stance, TableLoader, Told, WithoutLines, headed_files, listing_scope,
    load_folder, within,
};
use super::reader::FolderReader;
use super::report::{LoadError, LoadReport, MISSING_FILE, Weight};
use super::table::Content;

/// Loads the game in `folder` for whoever makes it, as [`super::load_again`] does for whoever plays
/// it: what the game still lacks doesn't keep it from loading, and [`Content::gaps`] tells it.
pub fn load_making(
    registry: &'static ContentRegistry,
    folder: Arc<dyn ContentFolder>,
    build: &str,
    outcome: &str,
    purpose: LoadPurpose,
    earlier: Option<Content>,
) -> Result<Content, LoadReport> {
    let told = Told { build, outcome };
    let load =
        |folder, earlier| load_folder(registry, folder, told, purpose, earlier, Stance::Making);
    let first = match load(folder.clone(), earlier.clone()) {
        Ok(content) => return Ok(content),
        Err(kept) if kept.gapped.is_empty() || !kept.report.errors.is_empty() => {
            return Err(held(*kept, &[]));
        }
        Err(kept) => kept,
    };
    let gaps = first.gaps.clone();
    let mut standing = StandingIn::new(registry, folder, earlier.clone(), &first);
    let mut kept = first;
    standing.stand_in(kept.gapped.iter().cloned().collect());
    // Each turn stands in for a file more, so the game's files bound the turns.
    while standing.settle() {
        kept = match load(Arc::new(standing.folder.clone()), earlier.clone()) {
            Ok(content) => return Ok(content.with_gaps(gaps)),
            Err(kept) => kept,
        };
        let mut faulty: Vec<FileKey> = kept.gapped.iter().cloned().collect();
        faulty.extend(kept.report.errors.iter().filter_map(|error| {
            let file = standing.row_of(&error.file)?;
            standing.touched.contains(&file).then_some(file)
        }));
        standing.stand_in(faulty);
    }
    // A file nothing stands in for is there, and lacks only what is told of it.
    let stood_in = |error: &LoadError| {
        let file = standing.row_of(&error.file);
        file.is_some_and(|file| standing.touched.contains(&file))
    };
    kept.report.errors.retain(|error| !stood_in(error));
    Err(held(*kept, &gaps))
}

/// The report of a game nothing could stand in for: all that is wrong, and what it lacks.
fn held(kept: KeptFrom, gaps: &[LoadError]) -> LoadReport {
    let mut report = kept.report;
    let lacking = if gaps.is_empty() { &kept.gaps } else { gaps };
    report.errors.extend(lacking.iter().cloned());
    report
}

/// A game's folder with something else in place of the files that lack a value.
struct StandingIn {
    registry: &'static ContentRegistry,
    folder: PatchedFolder,
    earlier: Option<Content>,
    /// The files that name each file.
    named_by: HashMap<FileKey, Vec<FileKey>>,
    /// The files read as they last were when whole.
    kept: HashSet<FileKey>,
    /// Every file read as anything but what its folder holds.
    touched: HashSet<FileKey>,
    /// What changed since [`StandingIn::settle`] last ran.
    changed: bool,
    /// The files that name a file left out, still to be read without it.
    naming: HashSet<FileKey>,
    /// What the folder as it stands holds, once asked for.
    listed: Option<(Listing, ContentScope)>,
}

impl StandingIn {
    fn new(
        registry: &'static ContentRegistry,
        folder: Arc<dyn ContentFolder>,
        earlier: Option<Content>,
        kept: &KeptFrom,
    ) -> StandingIn {
        let mut named_by: HashMap<FileKey, Vec<FileKey>> = HashMap::new();
        for (file, names) in &kept.names {
            for named in names {
                named_by
                    .entry(named.clone())
                    .or_default()
                    .push(file.clone());
            }
        }
        StandingIn {
            registry,
            folder: PatchedFolder {
                under: folder,
                left_out: HashSet::new(),
                patched: BTreeMap::new(),
            },
            earlier,
            named_by,
            kept: HashSet::new(),
            touched: HashSet::new(),
            changed: false,
            naming: HashSet::new(),
            listed: None,
        }
    }

    /// The content file that `file` is or is a part of.
    fn row_of(&self, file: &str) -> Option<FileKey> {
        let path = self.registry.bundle_of(file).map_or(file, |(path, _)| path);
        let table = super::files::table_of(path)?;
        let loader = self.registry.loader_named(table)?;
        Some((loader.name(), path.to_owned()))
    }

    /// Has each of the things `files` read as it last was when whole, or the game read without it.
    fn stand_in(&mut self, mut files: Vec<FileKey>) {
        files.retain(|file| !self.folder.left_out.contains(&file.1));
        self.pin_followers(&files);
        self.listed = None;
        for file in files {
            let earlier = if self.kept.contains(&file) {
                None
            } else {
                self.earlier_fields(&file)
            };
            match earlier {
                Some(bytes) => {
                    let fields = fields_file(&file.1);
                    self.folder.patched.insert(fields, bytes.into());
                    self.kept.insert(file.clone());
                }
                None if file.0 == SETTINGS => continue,
                None => {
                    self.folder.left_out.insert(file.1.clone());
                    self.naming
                        .extend(self.named_by.get(&file).into_iter().flatten().cloned());
                }
            }
            self.changed = true;
            self.touched.insert(file);
        }
    }

    /// Has each thing based on one of `files` read as it is laid now, whatever stands in for that.
    fn pin_followers(&mut self, files: &[FileKey]) {
        let reader = FolderReader::new(self.registry, Arc::new(self.folder.clone()));
        for (table, path) in files {
            let Some(names) = reader.scope().files_named(table) else {
                continue;
            };
            for follower in names.based_on(path) {
                if let Some(bytes) = reader.alone(follower) {
                    let fields = fields_file(follower);
                    self.folder.patched.insert(fields, bytes.into());
                    self.touched.insert((table, follower.to_owned()));
                }
            }
        }
    }

    /// The fields of `file` as the game had it when it last loaded.
    fn earlier_fields(&self, (table, path): &FileKey) -> Option<Vec<u8>> {
        let earlier = self.earlier.as_ref()?;
        let (row, _) = with_content(ContentScope::of(earlier), || {
            if *table == SETTINGS {
                return self.registry.settings_loader()?.earlier(earlier);
            }
            let loader = self.registry.loader_named(table)?;
            let row = earlier.read_row(loader.row_type(), path)?;
            loader.to_json(row.as_ref()).ok()
        });
        let row = row?;
        // What the type leaves out of its row is a statement over a default file that has it.
        let default = self.folder.read(&default_file(table)).ok();
        let default = default.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let own = match (row, default) {
            (Value::Object(row), Some(Value::Object(default))) => {
                let lays = self.registry.lays(table)?;
                Value::Object(lays.own_after(&Default::default(), &default, None, &row))
            }
            (row, _) => row,
        };
        if *table == SETTINGS {
            return serde_json::to_vec(&own).ok();
        }
        let identity = read_header(self.folder.under.as_ref(), path).id;
        let identity = identity.unwrap_or_else(|| path.clone());
        serde_json::to_vec(&Filed::of(path, &identity, None, own)).ok()
    }

    /// Reads every file that names one left out without what names it, or leaves it out too, and
    /// tells whether anything changed since this last ran.
    fn settle(&mut self) -> bool {
        while !self.naming.is_empty() {
            let mut naming = std::mem::take(&mut self.naming);
            naming.retain(|file| !self.folder.left_out.contains(&file.1) && !self.prune(file));
            self.stand_in(naming.into_iter().collect());
        }
        std::mem::take(&mut self.changed)
    }

    /// Takes out of `file` whatever names a file left out: the least that leaves a file its type
    /// reads, though what lies alike in it goes alike. Fails where there is nothing less than the
    /// whole of it.
    fn prune(&mut self, file: &FileKey) -> bool {
        let Some(loader) = self.registry.loader_named(file.0) else {
            return false;
        };
        loop {
            let errors = self.errors_of(loader, &file.1);
            let naming: Vec<&LoadError> = errors
                .iter()
                .filter(|error| self.names_left_out(error))
                .collect();
            let Some(first) = naming.first() else {
                return true;
            };
            let part = first.file.clone();
            let there = naming.iter().filter(|error| error.file == part);
            let cuts = there.map(|error| error.at.pointer().to_owned()).collect();
            if !self.take_out(loader, file, &part, cuts, &errors) {
                return false;
            }
        }
    }

    /// Has `part`, a file of the thing `file`, read without what is at `cuts`, or the least around
    /// each that brings nothing new among the `errors` it has.
    fn take_out(
        &mut self,
        loader: &dyn TableLoader,
        file: &FileKey,
        part: &str,
        mut cuts: BTreeSet<String>,
        errors: &[LoadError],
    ) -> bool {
        let Some(whole) = self.json(part) else {
            return false;
        };
        let before = self.folder.patched.get(part).cloned();
        while !cuts.contains("") {
            let without = WithoutLines::of(&whole, cuts.iter().map(String::as_str));
            self.patch(part, &without.value);
            let left = self.errors_of(loader, &file.1);
            let brought: Vec<&LoadError> = left
                .iter()
                .filter(|left| !errors.iter().any(|error| error.problem == left.problem))
                .collect();
            if brought.is_empty() && left.len() < errors.len() {
                self.touched.insert(file.clone());
                self.changed = true;
                return true;
            }
            let at: Vec<String> = brought
                .iter()
                .filter(|error| error.file == part)
                .map(|error| without.was_at(error.at.pointer()))
                .collect();
            let missed: BTreeSet<Vec<&str>> = cuts
                .iter()
                .filter(|cut| at.iter().any(|at| within(cut, at)))
                .map(|cut| likeness(cut))
                .collect();
            cuts = cuts
                .iter()
                .map(|cut| {
                    let stays = !missed.is_empty() && !missed.contains(&likeness(cut));
                    let up = cut.rfind('/').filter(|_| !stays);
                    cut[..up.unwrap_or(if stays { cut.len() } else { 0 })].to_owned()
                })
                .collect();
        }
        match before {
            Some(bytes) => self.folder.patched.insert(part.to_owned(), bytes),
            None => self.folder.patched.remove(part),
        };
        false
    }

    fn names_left_out(&self, error: &LoadError) -> bool {
        error.problem.rule == MISSING_FILE
            && self
                .folder
                .left_out
                .iter()
                .any(|path| error.problem.found == format!("{path:?}"))
    }

    /// What is wrong with the thing at `path` by itself, among the files as they stand now.
    fn errors_of(&mut self, loader: &dyn TableLoader, path: &str) -> Vec<LoadError> {
        let root: Arc<dyn ContentFolder> = Arc::new(self.folder.clone());
        let registry = self.registry;
        let (listing, scope) = self.listed.get_or_insert_with(|| {
            let (listing, _) = list_files(root.as_ref(), &registry.file_types());
            let headers = headed_files(registry, &listing)
                .into_iter()
                .map(|path| {
                    let header = read_header(root.as_ref(), &path);
                    (path, header)
                })
                .collect();
            let scope = listing_scope(registry, &listing, headers);
            (listing, scope)
        });
        let under = Under::of(root.as_ref(), listing, scope, [(loader, path)]);
        let reads = Reads {
            registry,
            root: &root,
            listing,
            scope,
            under: &under,
        };
        let mut errors = reads.file(loader, false, path).errors;
        errors.retain(|error| error.problem.weight != Weight::Flaw);
        errors
    }

    fn json(&self, file: &str) -> Option<Value> {
        serde_json::from_slice(&self.folder.read(file).ok()?).ok()
    }

    fn patch(&mut self, file: &str, value: &Value) {
        let bytes = serde_json::to_vec(value).unwrap_or_default();
        self.folder.patched.insert(file.to_owned(), bytes.into());
    }
}

/// Where in a file `pointer` leads, whichever line of a list it goes through.
fn likeness(pointer: &str) -> Vec<&str> {
    let steps = pointer.split('/');
    steps
        .map(|step| match step.parse::<usize>() {
            Ok(_) => "",
            Err(_) => step,
        })
        .collect()
}

/// A folder without some of its content, and with other bytes in some of its files.
#[derive(Clone)]
struct PatchedFolder {
    under: Arc<dyn ContentFolder>,
    left_out: HashSet<String>,
    patched: BTreeMap<String, Arc<[u8]>>,
}

impl ContentFolder for PatchedFolder {
    fn name(&self) -> String {
        self.under.name()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        let mut entries = self.under.entries(dir);
        entries.retain(|entry| {
            let path = match dir {
                "" => entry.name.clone(),
                dir => format!("{dir}/{}", entry.name),
            };
            !self.left_out.contains(&path)
        });
        entries
    }

    fn read(&self, file: &str) -> io::Result<Vec<u8>> {
        match self.patched.get(file) {
            Some(bytes) => Ok(bytes.to_vec()),
            None => self.under.read(file),
        }
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        if self.patched.contains_key(file) {
            return None;
        }
        self.under.checked(file)
    }

    fn checked_parts(&self, bundle: &str, parts: &FileHash) -> bool {
        self.under.checked_parts(bundle, parts)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        match self.patched.get(file) {
            Some(bytes) => Some(FileVersion::of_bytes(bytes)),
            None => self.under.version(file),
        }
    }

    fn held_in_memory(&self, file: &str) -> bool {
        self.patched.contains_key(file) || self.under.held_in_memory(file)
    }
}
