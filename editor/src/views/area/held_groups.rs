//! What the groups in hand hold, each read from its file once for as long as a snapshot's files are
//! the same: a card held still asks for it several times a frame.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use engine::core::content::FolderReader;
use engine::systems::area::AreaDef;
use engine::systems::area::group::{GroupDef, GroupId};
use engine::systems::area::scene::SceneNode;

use super::nodes;

#[derive(Clone, Default)]
pub struct HeldGroups(Arc<Mutex<Groups>>);

/// What a group of an area holds, or why there is none.
type OfArea = Result<Arc<[SceneNode]>, String>;

#[derive(Default)]
struct Groups {
    saved: HashMap<GroupId, Option<Arc<GroupDef>>>,
    /// By the path of the area and the name of the group.
    of_areas: HashMap<(String, String), OfArea>,
}

impl HeldGroups {
    /// The saved group `id` as `reader` reads it.
    pub(super) fn saved(&self, reader: &FolderReader, id: GroupId) -> Option<Arc<GroupDef>> {
        let mut groups = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let read = || reader.read(reader.path_of(id)?).ok();
        groups.saved.entry(id).or_insert_with(read).clone()
    }

    /// What the group called `name` of the area at `area` holds as `reader` reads it.
    pub(super) fn of_area(&self, reader: &FolderReader, area: &str, name: &str) -> OfArea {
        let mut groups = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let read = || -> OfArea {
            let def = (reader.read_so_far::<AreaDef>(area))
                .ok_or("The area this group lies in doesn't load")?
                .row;
            let group = named_group(&def.scene, name)
                .ok_or_else(|| format!("{name} is gone from its area"))?;
            Ok(group.children().into())
        };
        let key = (area.to_owned(), name.to_owned());
        groups.of_areas.entry(key).or_insert_with(read).clone()
    }
}

/// The group named `name` among `nodes`, however deep.
fn named_group<'a>(nodes: &'a [SceneNode], name: &str) -> Option<&'a SceneNode> {
    let mut found = None;
    nodes::walk(nodes, &mut |_, node| {
        if found.is_none() && nodes::is_group(node) && node.name() == Some(name) {
            found = Some(node);
        }
    });
    found
}
