use std::collections::{HashMap, HashSet};

use engine::systems::area::scene::SceneNode;

use super::nodes;

/// A row's hide or lock: off, set on the row itself, or set by a folder above it.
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

    fn of(own: bool, above: bool) -> Flag {
        match (own, above) {
            (true, _) => Flag::Own,
            (false, true) => Flag::Inherited,
            (false, false) => Flag::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowFlags {
    pub hidden: Flag,
    pub locked: Flag,
}

/// One scene shown in a tree: the bundle's own at the top, then the scene of each placement being
/// edited in place, under the row of the placement that opens it.
pub struct SceneLevel<'a> {
    /// The row the scene opens under, "" for the bundle's own.
    pub under: String,
    pub scene: &'a [SceneNode],
}

/// Which rows of a scene graph are hidden or locked, through the folders above them and a passing
/// Show only. A row's id is its node's pointer in the bundle's scene, or, inside a placement edited
/// in place, the placement's id, `/in`, and the pointer in its blueprint's scene.
#[derive(Clone, Debug, Default)]
pub struct SceneFlags {
    /// The rows hidden or locked, themselves or through a folder above them: a scene of
    /// thousands of rows is read anew at every edit, and keeps none for the rows left as they are.
    rows: HashMap<String, RowFlags>,
    /// The row shown alone for now, which hides every row but it, those above it and those
    /// under it.
    only: Option<String>,
    /// Hidden and locked counts of the rows that aren't folders, in the bundle's own scene.
    pub hidden: usize,
    pub locked: usize,
}

impl SceneFlags {
    pub fn of(levels: &[SceneLevel], show_only: Option<&str>) -> SceneFlags {
        let mut flags = SceneFlags::default();
        for level in levels {
            let above = flags.rows.get(&level.under).copied().unwrap_or_default();
            let prefix = match level.under.as_str() {
                "" => String::new(),
                under => format!("{under}/in"),
            };
            if above != RowFlags::default() || any_flagged(level.scene) {
                flags.add(level.scene, &prefix, above, level.under.is_empty());
            }
        }
        flags.only = show_only.map(str::to_owned);
        flags
    }

    pub fn row(&self, id: &str) -> RowFlags {
        let mut row = self.rows.get(id).copied().unwrap_or_default();
        if let Some(only) = &self.only
            && row.hidden == Flag::Off
            && !(under(id, only) || under(only, id))
        {
            row.hidden = Flag::Inherited;
        }
        row
    }

    pub fn hidden(&self, id: &str) -> bool {
        self.row(id).hidden.on()
    }

    pub fn locked(&self, id: &str) -> bool {
        self.row(id).locked.on()
    }

    /// Whether the map draws the module a placement brings by `path`: its node's pointer in the
    /// bundle's scene, then its pointer in each blueprint on the way to it. A blueprint's own flags
    /// count only where it is edited in place.
    pub fn keep(&self, path: &[&str]) -> bool {
        let Some((top, inner)) = path.split_first() else {
            return true;
        };
        let mut id = (*top).to_owned();
        if self.hidden(&id) {
            return false;
        }
        for pointer in inner {
            id = format!("{id}/in{pointer}");
            if self.hidden(&id) {
                return false;
            }
        }
        true
    }

    /// The hidden and locked counts as the header says them, when either is set.
    pub fn said(&self) -> Option<String> {
        let said: Vec<String> = [(self.hidden, "hidden"), (self.locked, "locked")]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, what)| format!("{count} {what}"))
            .collect();
        (!said.is_empty()).then(|| said.join(", "))
    }

    /// Whether `other` hides the same rows, so a picture drawn for either draws the other.
    pub(crate) fn hides_alike(&self, other: &SceneFlags) -> bool {
        self.only == other.only && self.hidden_rows() == other.hidden_rows()
    }

    fn hidden_rows(&self) -> HashSet<&str> {
        let hidden = self.rows.iter().filter(|(_, row)| row.hidden.on());
        hidden.map(|(id, _)| id.as_str()).collect()
    }

    pub(crate) fn any_hidden(&self) -> bool {
        self.only.is_some() || self.rows.values().any(|row| row.hidden.on())
    }

    fn add(&mut self, scene: &[SceneNode], prefix: &str, above: RowFlags, own_scene: bool) {
        let mut stack: Vec<(String, RowFlags)> = Vec::new();
        nodes::walk(scene, &mut |pointer, node| {
            while let Some((folder, _)) = stack.last() {
                if under(pointer, folder) && pointer.len() > folder.len() {
                    break;
                }
                stack.pop();
            }
            let inherited = stack.last().map_or(above, |(_, flags)| *flags);
            let row = RowFlags {
                hidden: Flag::of(node.hidden(), inherited.hidden.on()),
                locked: Flag::of(node.locked(), inherited.locked.on()),
            };
            if own_scene && !nodes::is_folder(node) {
                self.hidden += usize::from(row.hidden.on());
                self.locked += usize::from(row.locked.on());
            }
            if nodes::is_folder(node) {
                stack.push((pointer.to_owned(), row));
            }
            if row != RowFlags::default() {
                self.rows.insert(format!("{prefix}{pointer}"), row);
            }
        });
    }
}

/// Whether the row `id` is `folder` or lies under it.
fn under(id: &str, folder: &str) -> bool {
    id.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether any node of `scene` is hidden or locked itself.
fn any_flagged(scene: &[SceneNode]) -> bool {
    scene.iter().any(|node| {
        node.hidden()
            || node.locked()
            || matches!(node, SceneNode::Folder(folder) if any_flagged(&folder.children))
    })
}
