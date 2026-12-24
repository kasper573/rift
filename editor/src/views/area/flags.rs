use std::collections::{BTreeSet, HashMap};

use engine::systems::area::scene::SceneNode;

use super::nodes;

/// A row's eye: open, closed on the row itself, or closed by a folder above it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flag {
    #[default]
    Off,
    Own,
    Inherited,
}

impl Flag {
    pub fn on(self) -> bool {
        self != Flag::Off
    }
}

/// Which rows of a scene graph are hidden, themselves or through the folders above them, each by
/// its node's pointer in the scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneFlags {
    /// Only the rows hidden: a scene of thousands of rows is read anew at every edit, and keeps
    /// none for the rows left as they are.
    rows: HashMap<String, Flag>,
    /// How many rows that aren't folders are hidden.
    pub hidden: usize,
}

impl SceneFlags {
    /// The flags of `scene` with the rows at `hidden` closed.
    pub fn of(scene: &[SceneNode], hidden: &BTreeSet<String>) -> SceneFlags {
        let mut flags = SceneFlags::default();
        if hidden.is_empty() {
            return flags;
        }
        let mut folders: Vec<(String, bool)> = Vec::new();
        nodes::walk(scene, &mut |pointer, node| {
            while let Some((folder, _)) = folders.last() {
                if under(pointer, folder) && pointer.len() > folder.len() {
                    break;
                }
                folders.pop();
            }
            let inherited = folders.last().is_some_and(|(_, hidden)| *hidden);
            let flag = match (hidden.contains(pointer), inherited) {
                (true, _) => Flag::Own,
                (false, true) => Flag::Inherited,
                (false, false) => Flag::Off,
            };
            if nodes::is_group(node) {
                folders.push((pointer.to_owned(), flag.on()));
            } else {
                flags.hidden += usize::from(flag.on());
            }
            if flag.on() {
                flags.rows.insert(pointer.to_owned(), flag);
            }
        });
        flags
    }

    pub fn row(&self, id: &str) -> Flag {
        self.rows.get(id).copied().unwrap_or_default()
    }

    pub fn hidden(&self, id: &str) -> bool {
        self.row(id).on()
    }

    /// Whether the map draws the module a placement brings by `path`: its node's pointer in the
    /// scene, then its pointer in each saved group on the way to it.
    pub fn keep(&self, path: &[&str]) -> bool {
        path.first().is_none_or(|top| !self.hidden(top))
    }

    /// Whether `other` hides the same rows, so a picture drawn for either draws the other.
    pub(crate) fn hides_alike(&self, other: &SceneFlags) -> bool {
        self.rows.len() == other.rows.len() && self.rows.keys().all(|id| other.hidden(id))
    }

    pub(crate) fn any_hidden(&self) -> bool {
        !self.rows.is_empty()
    }
}

/// Whether the row `id` is `folder` or lies under it.
fn under(id: &str, folder: &str) -> bool {
    id.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
