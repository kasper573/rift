use std::sync::LazyLock;

use engine::core::babble::LETTERS;
use engine::core::content::files::{self, FileType, GameFile};
use engine::core::content::{AssetKind, table_of};
use engine::systems::registry;
use imbl::{HashMap, OrdMap, OrdSet};

use super::files::bundle_of;

/// What the files of the game folder are, as the loader sorts them by name and place, kept up to
/// date path by path as files come and go, so no change costs more than the paths it touches.
#[derive(Clone, Default)]
pub struct FolderIndex {
    /// Every content file's path, by its type.
    pub content: OrdMap<String, OrdSet<String>>,
    /// Every folder that isn't a bundle, at any depth, empty or not.
    pub folders: OrdSet<String>,
    pub media: OrdSet<String>,
    pub notes: OrdSet<String>,
    /// Files the game never reads, such as a seller's readme or the archive a pack came in.
    pub other: OrdSet<String>,
    /// The files the things of a kind start from, the settings' own among them.
    pub defaults: OrdSet<String>,
    /// Files and folders whose names say something the game can't hold.
    pub unknown: OrdSet<String>,
    /// What each folder holds directly, its folders, files and bundles, by path; the game folder
    /// is "".
    pub children: OrdMap<String, OrdSet<String>>,
    /// How many files each folder holds at any depth, a bundle counting as one.
    pub counts: OrdMap<String, usize>,
    /// How many media files of each kind there are.
    media_counts: HashMap<AssetKind, usize>,
    /// Every folder of letters: one that holds nothing but clips named by one letter, what a voice
    /// speaks with.
    letters: OrdSet<String>,
    /// How many of what each folder holds directly are no such clip.
    other_than_letters: OrdMap<String, usize>,
    /// How many entries each file, bundle and folder stands for: itself, every part of a bundle,
    /// everything a folder holds. A node is there while it stands for any.
    held: OrdMap<String, usize>,
}

impl FolderIndex {
    pub fn paths_of(&self, table: &str) -> impl Iterator<Item = &str> {
        self.content
            .get(table)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    pub(crate) fn count_of(&self, folder: &str) -> usize {
        self.counts.get(folder).copied().unwrap_or(0)
    }

    pub fn is_content(&self, path: &str) -> bool {
        table_of(path).is_some_and(|table| {
            self.content
                .get(table)
                .is_some_and(|paths| paths.contains(path))
        })
    }

    /// Whether `path` is a thing of the game: a content file, a media file or a note.
    pub(crate) fn holds_thing(&self, path: &str) -> bool {
        self.is_content(path) || self.media.contains(path) || self.notes.contains(path)
    }

    /// Whether `folder` holds nothing but clips named by one letter: what a voice speaks with.
    pub(crate) fn is_letters(&self, folder: &str) -> bool {
        self.letters.contains(folder)
    }

    /// Every folder of letters.
    pub(crate) fn letters(&self) -> impl ExactSizeIterator<Item = &str> {
        self.letters.iter().map(String::as_str)
    }

    /// How many media files of `kind` there are.
    pub(crate) fn media_count(&self, kind: AssetKind) -> usize {
        self.media_counts.get(&kind).copied().unwrap_or(0)
    }

    /// Takes in `entry`, a file or a kept folder's entry, as one more of the files.
    pub(super) fn add(&mut self, entry: &str) {
        let Some(node) = node_of(entry) else {
            return;
        };
        for at in node.lineage() {
            let held = self.held.entry(at.path.to_owned()).or_insert(0);
            *held += 1;
            if *held == 1 {
                self.appear(&at);
            }
        }
    }

    /// Lets go of `entry`, a file or a kept folder's entry, as one of the files no more.
    pub(super) fn remove(&mut self, entry: &str) {
        let Some(node) = node_of(entry) else {
            return;
        };
        for at in node.lineage() {
            let Some(held) = self.held.get_mut(at.path) else {
                return;
            };
            *held -= 1;
            if *held == 0 {
                self.held.remove(at.path);
                self.disappear(&at);
            }
        }
    }

    fn appear(&mut self, node: &Node) {
        if !node.path.is_empty() {
            let parent = files::parent_of(node.path);
            self.children
                .entry(parent.to_owned())
                .or_default()
                .insert(node.path.to_owned());
            if !is_letter_clip(node.path) {
                count_in(&mut self.other_than_letters, parent);
            }
            self.sort_letters(parent);
        }
        match node.kind {
            NodeKind::Folder => {
                if !node.path.is_empty() {
                    self.folders.insert(node.path.to_owned());
                }
            }
            NodeKind::File { dir } => {
                for folder in ancestors(node.path) {
                    count_in(&mut self.counts, folder);
                }
                if let Some(class) = class_of(node.path, dir) {
                    if let (Class::Media, Some(kind)) = (class, AssetKind::of(node.path)) {
                        *self.media_counts.entry(kind).or_insert(0) += 1;
                    }
                    self.set_of(class).insert(node.path.to_owned());
                }
            }
        }
    }

    fn disappear(&mut self, node: &Node) {
        if !node.path.is_empty() {
            let parent = files::parent_of(node.path);
            if let Some(children) = self.children.get_mut(parent) {
                children.remove(node.path);
                if children.is_empty() {
                    self.children.remove(parent);
                }
            }
            if !is_letter_clip(node.path) {
                count_out(&mut self.other_than_letters, parent);
            }
            self.sort_letters(parent);
        }
        match node.kind {
            NodeKind::Folder => {
                self.folders.remove(node.path);
            }
            NodeKind::File { dir } => {
                for folder in ancestors(node.path) {
                    count_out(&mut self.counts, folder);
                }
                if let Some(class) = class_of(node.path, dir) {
                    if let (Class::Media, Some(kind)) = (class, AssetKind::of(node.path))
                        && let Some(count) = self.media_counts.get_mut(&kind)
                    {
                        *count -= 1;
                    }
                    self.set_of(class).remove(node.path);
                    if let Class::Content(table) = class
                        && self.content.get(table).is_some_and(OrdSet::is_empty)
                    {
                        self.content.remove(table);
                    }
                }
            }
        }
    }

    /// Has `folder` among the folders of letters while it is one.
    fn sort_letters(&mut self, folder: &str) {
        if self.children.contains_key(folder) && !self.other_than_letters.contains_key(folder) {
            self.letters.insert(folder.to_owned());
        } else {
            self.letters.remove(folder);
        }
    }

    fn set_of(&mut self, class: Class) -> &mut OrdSet<String> {
        match class {
            Class::Content(table) => self.content.entry(table.to_owned()).or_default(),
            Class::Media => &mut self.media,
            Class::Note => &mut self.notes,
            Class::Other => &mut self.other,
            Class::Default => &mut self.defaults,
            Class::Unknown => &mut self.unknown,
        }
    }
}

fn count_in(counts: &mut OrdMap<String, usize>, path: &str) {
    *counts.entry(path.to_owned()).or_insert(0) += 1;
}

fn count_out(counts: &mut OrdMap<String, usize>, path: &str) {
    if let Some(count) = counts.get_mut(path) {
        *count -= 1;
        if *count == 0 {
            counts.remove(path);
        }
    }
}

fn is_letter_clip(path: &str) -> bool {
    AssetKind::of(path) == Some(AssetKind::Audio) && letter_named(path).is_some()
}

/// The letter the file at `path` is named by, where one letter is all its name.
fn letter_named(path: &str) -> Option<char> {
    let mut name = files::name_of(path).chars();
    let first = name.next().filter(|letter| LETTERS.contains(*letter))?;
    name.next().is_none().then_some(first)
}

/// Which set of the index a file or bundle is sorted into.
#[derive(Clone, Copy)]
enum Class {
    Content(&'static str),
    Media,
    Note,
    Other,
    Default,
    Unknown,
}

/// The set a file or bundle at `path` is sorted into, none for the settings and the rules.
fn class_of(path: &str, dir: bool) -> Option<Class> {
    static TYPES: LazyLock<Vec<FileType>> = LazyLock::new(|| registry().file_types());
    let beside =
        |ty: &&FileType| ty.shape.leaves_extension_out() && files::table_of(path) == Some(ty.table);
    if let Some(ty) = TYPES.iter().filter(|_| dir).find(beside) {
        let named = files::valid_name(files::name_of(path));
        return Some(if named {
            Class::Content(ty.table)
        } else {
            Class::Unknown
        });
    }
    match files::classify(path, dir, &TYPES) {
        Ok(Some(GameFile::Content { table, .. })) => Some(Class::Content(table)),
        Ok(Some(GameFile::Media(_))) => Some(Class::Media),
        Ok(Some(GameFile::Note)) => Some(Class::Note),
        Ok(Some(GameFile::Other)) => Some(Class::Other),
        Ok(Some(GameFile::Default(_))) => Some(Class::Default),
        Ok(Some(GameFile::Settings | GameFile::Rules) | None) => None,
        Err(_) => Some(Class::Unknown),
    }
}

/// A file, bundle or folder of the index.
struct Node<'a> {
    path: &'a str,
    kind: NodeKind,
}

#[derive(Clone, Copy)]
enum NodeKind {
    /// A file, or when `dir` what is kept in several: a bundle, or a model, a clip or code by the path that
    /// leaves out the extension of its files.
    File {
        dir: bool,
    },
    Folder,
}

impl<'a> Node<'a> {
    /// The node itself, then every folder above it up to the game folder's own.
    fn lineage(self) -> impl Iterator<Item = Node<'a>> {
        let above = ancestors(self.path).map(|path| Node {
            path,
            kind: NodeKind::Folder,
        });
        std::iter::once(self).chain(above)
    }
}

/// The node `entry` stands for: a file, the bundle it is a part of, or the folder a kept folder's
/// entry keeps; none for a kept folder inside a bundle.
fn node_of(entry: &str) -> Option<Node<'_>> {
    if let Some(folder) = entry.strip_suffix('/') {
        return bundle_of(entry).is_none().then_some(Node {
            path: folder,
            kind: NodeKind::Folder,
        });
    }
    Some(match bundle_of(entry) {
        Some((bundle, _)) => Node {
            path: bundle,
            kind: NodeKind::File { dir: true },
        },
        None => Node {
            path: entry,
            kind: NodeKind::File { dir: false },
        },
    })
}

/// Every folder above `path`, nearest first, ending with the game folder's own, "".
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    let mut at = Some(path);
    std::iter::from_fn(move || {
        let parent = files::parent_of(at?);
        at = (!parent.is_empty()).then_some(parent);
        Some(parent)
    })
}
