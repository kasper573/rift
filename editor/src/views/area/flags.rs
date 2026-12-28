use std::collections::{BTreeSet, HashMap};

use engine::systems::area::scene::SceneNode;

use super::nodes;
use crate::doc::{node_at, path_of};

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
    /// Only the rows hidden, so a scene of thousands of rows none of which is costs nothing at an
    /// edit.
    rows: HashMap<String, Flag>,
    /// How many rows that aren't folders are hidden.
    pub hidden: usize,
}

impl SceneFlags {
    /// The flags of `scene` with the rows at `hidden` closed.
    pub fn of(scene: &[SceneNode], hidden: &BTreeSet<String>) -> SceneFlags {
        let mut flags = SceneFlags::default();
        // A folder comes before what it holds, so what lies under a hidden one is flagged by then.
        for row in hidden {
            let Some(node) = path_of(row).and_then(|path| node_at(scene, &path)) else {
                continue;
            };
            if flags.rows.insert(row.clone(), Flag::Own).is_some() {
                continue;
            }
            flags.hidden += usize::from(!nodes::is_group(node));
            nodes::walk(node.children(), &mut |pointer, node| {
                let pointer = format!("{row}/children{pointer}");
                flags.rows.insert(pointer, Flag::Inherited);
                flags.hidden += usize::from(!nodes::is_group(node));
            });
        }
        flags
    }

    pub fn hides_none(&self) -> bool {
        self.rows.is_empty()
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
}
