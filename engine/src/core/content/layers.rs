//! The files a thing is read from: its own, the one it is based on and its type's default file,
//! read once however many things are laid over them.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Arc;

use serde_json::{Map, Value};

use super::based::{Laid, Layer, Sources};
use super::files::{
    FileShape, Listing, default_file, fields_file, fields_text, may_be_left_out, name_of, shape_of,
    without_extension,
};
use super::id::ContentScope;
use super::identity::{BASED_ON, Header, Heads, apart};
use super::load::{ContentFolder, Laying, TableLoader, parse_json, shape_error};
use super::locate::{IndexedValue, JsonIndex};
use super::needed::Lack;
use super::report::{BASED, ContentProblem, ErrorPlace, LoadError};

/// One file of a thing, read as JSON before any type reads it.
pub(super) struct LayerFile {
    pub file: String,
    pub header: Header,
    /// The type's own fields: none where the file isn't there or doesn't read.
    pub own: Option<Value>,
    pub index: Option<Arc<JsonIndex>>,
    pub errors: Vec<LoadError>,
}

impl LayerFile {
    /// `file` as `folder` holds it, its header parted from its type's own fields.
    pub fn read(folder: &dyn ContentFolder, file: &str, heads: Heads) -> LayerFile {
        let mut read = LayerFile {
            file: file.to_owned(),
            header: Header::default(),
            own: None,
            index: None,
            errors: Vec::new(),
        };
        let text = match folder.read(file).map(String::from_utf8) {
            Ok(Ok(text)) => text,
            Ok(Err(_)) => {
                read.unreadable("not UTF-8", "a UTF-8 JSON file");
                return read;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if states_nothing(folder, file) {
                    read.own = Some(Value::Object(Map::new()));
                }
                return read;
            }
            Err(error) => {
                read.unreadable(error, "a readable file");
                return read;
            }
        };
        read.parse(&text, heads);
        read
    }

    /// `text`, what `file` holds, as [`LayerFile::read`] reads it.
    pub fn of_text(file: &str, text: &str, heads: Heads) -> LayerFile {
        let mut read = LayerFile {
            file: file.to_owned(),
            header: Header::default(),
            own: None,
            index: None,
            errors: Vec::new(),
        };
        read.parse(text, heads);
        read
    }

    fn parse(&mut self, text: &str, heads: Heads) {
        let fields = fields_text(&self.file, text);
        let text = fields.as_ref();
        let index = Arc::new(JsonIndex::of(text));
        // Looked for only where a name is also the order something is laid out in: a JSON file's
        // later value stands for both, as every reader of JSON has it.
        if !self.file.ends_with(".json") {
            let twice = index.repeated().into_iter().map(|key| LoadError {
                file: self.file.clone(),
                at: key.place(),
                problem: ContentProblem::new(
                    "stated twice",
                    key.string.as_deref().unwrap_or_default(),
                    "each name once",
                ),
            });
            self.errors.extend(twice);
        }
        match parse_json(text).and_then(|value| apart(value, heads)) {
            Ok(filed) => {
                self.header = filed.header();
                self.own = Some(filed.own);
            }
            Err(error) => self
                .errors
                .push(shape_error(&self.file, &error, &index, &[])),
        }
        self.index = Some(index);
    }

    fn unreadable(&mut self, found: impl std::fmt::Display, expected: &str) {
        self.errors.push(LoadError {
            file: self.file.clone(),
            at: ErrorPlace::WholeFile,
            problem: ContentProblem::new("unreadable file", found, expected),
        });
    }

    /// The file as it lies under `own`, one of `loader`'s type based on it.
    pub fn lent_to(self: &Arc<LayerFile>, loader: &dyn Laying, own: &LayerFile) -> Arc<LayerFile> {
        let lent = self
            .fields()
            .zip(own.fields())
            .and_then(|(base, own)| loader.lent(base, own));
        lent.map_or_else(
            || self.clone(),
            |fields| {
                Arc::new(LayerFile {
                    file: self.file.clone(),
                    header: self.header.clone(),
                    own: Some(Value::Object(fields)),
                    index: self.index.clone(),
                    errors: Vec::new(),
                })
            },
        )
    }

    pub fn fields(&self) -> Option<&Map<String, Value>> {
        self.own.as_ref().and_then(Value::as_object)
    }

    /// Where `pointer`, or the nearest around it, is in the file.
    pub fn place(&self, pointer: &str) -> ErrorPlace {
        let position = self
            .index
            .as_ref()
            .and_then(|index| index.position(pointer));
        position.map_or(ErrorPlace::WholeFile, |(line, column)| ErrorPlace::Json {
            line,
            column,
            pointer: pointer.to_owned(),
        })
    }
}

/// Whether `file` isn't there because the media it would state something of states nothing.
fn states_nothing(folder: &dyn ContentFolder, file: &str) -> bool {
    let there = |path: &str, shape: FileShape| {
        let mut files = shape.extensions().iter();
        files.any(|ext| folder.version(&format!("{path}.{ext}")).is_some())
    };
    may_be_left_out(file)
        && without_extension(file)
            .is_some_and(|path| shape_of(path).is_some_and(|shape| there(path, shape)))
}

/// The files things are laid over.
#[derive(Default)]
pub(super) struct Under {
    defaults: HashMap<&'static str, Arc<LayerFile>>,
    /// By the path of the thing each is.
    bases: HashMap<String, Arc<LayerFile>>,
}

impl Under {
    /// What the things at `paths`, each beside its type's loader, are laid over.
    pub fn of<'p>(
        folder: &dyn ContentFolder,
        listing: &Listing,
        scope: &ContentScope,
        things: impl IntoIterator<Item = (&'p dyn TableLoader, &'p str)>,
    ) -> Under {
        let mut under = Under::default();
        for (loader, path) in things {
            let table = loader.name();
            if listing.defaults.contains(table) && !under.defaults.contains_key(table) {
                let file = LayerFile::read(folder, &default_file(table), loader.heads());
                under.defaults.insert(table, Arc::new(file));
            }
            let files = scope.files_of_type(loader.row_type());
            let Some(base) = files.and_then(|files| files.base_of(path)) else {
                continue;
            };
            if loader.heads().based_on && !under.bases.contains_key(base) {
                let file = LayerFile::read(folder, &fields_file(base), loader.heads());
                under.bases.insert(base.to_owned(), Arc::new(file));
            }
        }
        under
    }

    /// `own`, the file of the thing at `path`, laid over what is under it. What keeps it from
    /// being laid, where it is based on what nothing can be based on.
    pub fn lay(
        &self,
        loader: &dyn TableLoader,
        scope: &ContentScope,
        path: &str,
        own: Arc<LayerFile>,
    ) -> Result<Layers, Option<Box<LoadError>>> {
        let default = self.defaults.get(loader.name());
        // A default file is a file of its own type too, and lies over nothing.
        let default = default.filter(|default| default.file != path).cloned();
        let base = match &own.header.based_on {
            Some(base) => {
                if let Some(problem) = unfit_base(loader, scope, path, base) {
                    return Err(Some(Box::new(LoadError {
                        file: own.file.clone(),
                        at: own.place(&format!("/{BASED_ON}")),
                        problem,
                    })));
                }
                match self.bases.get(base) {
                    Some(file) if file.fields().is_some() => Some(file.lent_to(loader, &own)),
                    // The base's own file tells what is wrong with it.
                    _ => return Err(None),
                }
            }
            None => None,
        };
        Ok(Layers::of(loader, default, base, own))
    }
}

/// What is wrong with the thing at `path` being based on the one at `base`.
fn unfit_base(
    loader: &dyn TableLoader,
    scope: &ContentScope,
    path: &str,
    base: &str,
) -> Option<ContentProblem> {
    let table = loader.name();
    if base == path {
        let kind = table.replace('_', " ");
        return Some(ContentProblem::new(
            BASED,
            "itself",
            format!("another {kind}"),
        ));
    }
    let files = scope.files_of_type(loader.row_type())?;
    if files.id_at(base).is_none() {
        let nearest = super::id::nearest_path(files.paths(), base);
        return Some(ContentProblem::unknown_row(table, base, nearest.as_deref()));
    }
    let further = files.base_of(base)?;
    Some(ContentProblem::new(
        BASED,
        format!(
            "{:?} is itself based on {:?}",
            name_of(base),
            name_of(further)
        ),
        "one that stands alone",
    ))
}

/// A thing's files laid over one another.
pub(super) struct Layers {
    pub default: Option<Arc<LayerFile>>,
    pub base: Option<Arc<LayerFile>>,
    pub own: Arc<LayerFile>,
    pub value: Value,
    pub from: Sources,
}

impl Layers {
    pub fn of(
        loader: &dyn Laying,
        default: Option<Arc<LayerFile>>,
        base: Option<Arc<LayerFile>>,
        own: Arc<LayerFile>,
    ) -> Layers {
        let laid = match (own.fields(), loader.laid()) {
            (Some(fields), true) => {
                let mut layers = lower(default.as_deref(), base.as_deref());
                layers.push((Layer::Own, fields));
                let Laid { value, from } = loader.lay(layers);
                (Value::Object(value), from)
            }
            _ => (own.own.clone().unwrap_or_default(), Sources::default()),
        };
        Layers {
            default,
            base,
            own,
            value: laid.0,
            from: laid.1,
        }
    }

    fn file(&self, layer: Layer) -> &LayerFile {
        let lower = match layer {
            Layer::Default => &self.default,
            Layer::Base => &self.base,
            Layer::Own => &None,
        };
        lower.as_deref().unwrap_or(&self.own)
    }

    /// The file that states the value at `pointer`, and where in it.
    pub fn place(&self, pointer: &str) -> (&str, ErrorPlace) {
        let file = self.file(self.from.of(pointer));
        (&file.file, file.place(pointer))
    }

    /// Every string the laid thing holds as the file stating it has it, those of its header left
    /// out.
    pub fn strings(&self) -> Vec<(Layer, &IndexedValue)> {
        [Layer::Own, Layer::Base, Layer::Default]
            .into_iter()
            .filter_map(|layer| {
                let file = match layer {
                    Layer::Own => Some(&self.own),
                    Layer::Base => self.base.as_ref(),
                    Layer::Default => self.default.as_ref(),
                };
                Some((layer, file?))
            })
            .flat_map(|(layer, file)| {
                let strings = file.index.as_ref().map_or(&[][..], |index| index.strings());
                strings.iter().map(move |value| (layer, value))
            })
            .filter(|(layer, value)| {
                self.from.of(&value.pointer) == *layer
                    && self.value.pointer(&value.pointer).is_some()
            })
            .collect()
    }

    pub fn placed_in(&self, layer: Layer) -> &str {
        &self.file(layer).file
    }

    /// What the thing lacks that nothing under it is at fault for, and whether it lacks anything.
    pub fn lacks(&self, loader: &dyn Laying) -> (Vec<Lack>, bool) {
        let Value::Object(laid) = &self.value else {
            return (Vec::new(), false);
        };
        let nothing = Map::new();
        let default = loader.defaulted().then(|| {
            self.default
                .as_ref()
                .and_then(|default| default.fields())
                .unwrap_or(&nothing)
        });
        let lays = loader.lays();
        let mut lacks = lays.lacks(laid, default);
        let lacking = !lacks.is_empty();
        if self.base.is_some() {
            let under = loader.lay(lower(self.default.as_deref(), self.base.as_deref()));
            let of_base: HashSet<String> = lays
                .lacks(&under.value, default)
                .into_iter()
                .map(|lack| lack.pointer)
                .collect();
            lacks.retain(|lack| !of_base.contains(&lack.pointer));
        }
        (lacks, lacking)
    }

    /// What the lines of the thing's lists lack, whichever of its files states them. A default file
    /// is held to its lines as they are.
    pub fn lacks_in_lines(&self, loader: &dyn Laying) -> Vec<Lack> {
        let Value::Object(laid) = &self.value else {
            return Vec::new();
        };
        let mut lacks = loader.lays().lacks_in_lines(laid);
        lacks.retain(|lack| self.from.of(&lack.pointer) != Layer::Default);
        lacks
    }

    /// Each of `lacks` that no thing under this one is told of.
    pub fn own_lacks<'k>(&self, lacks: &'k [Lack]) -> impl Iterator<Item = &'k Lack> {
        lacks
            .iter()
            .filter(|lack| lack.line.is_none() || self.from.of(&lack.pointer) == Layer::Own)
    }

    /// Which file states what, without what the files hold.
    pub fn placed(&self) -> Option<Placed> {
        (self.default.is_some() || self.base.is_some()).then(|| Placed {
            default: self.default.as_ref().map(|file| file.file.clone()),
            base: self.base.as_ref().map(|file| file.file.clone()),
            based_on: self.own.header.based_on.clone(),
            from: Arc::new(self.from.clone()),
        })
    }

    /// `own`, what the thing's file is about to state, without what its type lays from the default
    /// file by itself.
    pub fn unlaid(&self, laying: &dyn Laying, mut own: Map<String, Value>) -> Map<String, Value> {
        let nothing = Map::new();
        if let Some(default) = self.default.as_ref().and_then(|default| default.fields()) {
            laying.unlay(default, self.own.fields().unwrap_or(&nothing), &mut own);
        }
        own
    }

    /// What is laid under the thing's own file.
    pub fn lower(&self, loader: &dyn Laying) -> Laid {
        loader.lay(lower(self.default.as_deref(), self.base.as_deref()))
    }

    /// What is laid under the thing's own file with what lies under the lines of its lists, and the
    /// pointer of every such line.
    pub fn lower_with_lines(&self, loader: &dyn Laying) -> (Laid, Vec<String>) {
        let mut under = self.lower(loader);
        let default = self.default.as_ref().and_then(|default| default.fields());
        let lines = match (default, self.value.as_object()) {
            (Some(default), Some(laid)) => loader.lines_under(default, laid, &mut under),
            _ => Vec::new(),
        };
        (under, lines)
    }
}

fn lower<'f>(
    default: Option<&'f LayerFile>,
    base: Option<&'f LayerFile>,
) -> Vec<(Layer, &'f Map<String, Value>)> {
    [(Layer::Default, default), (Layer::Base, base)]
        .into_iter()
        .filter_map(|(layer, file)| Some((layer, file?.fields()?)))
        .collect()
}

/// Which file states each value of a thing laid over others.
#[derive(Clone)]
pub(super) struct Placed {
    default: Option<String>,
    base: Option<String>,
    based_on: Option<String>,
    from: Arc<Sources>,
}

impl Placed {
    /// The path of the thing it is based on.
    pub fn based_on(&self) -> Option<&str> {
        self.based_on.as_deref()
    }

    /// Whether only the default file states the value at `pointer`.
    pub fn by_default(&self, pointer: &str) -> bool {
        self.from.of(pointer) == Layer::Default
    }

    /// The file that states the value at `pointer`, where it isn't the thing's own.
    pub fn file(&self, pointer: &str) -> Option<&str> {
        match self.from.of(pointer) {
            Layer::Default => self.default.as_deref(),
            Layer::Base => self.base.as_deref(),
            Layer::Own => None,
        }
    }
}
