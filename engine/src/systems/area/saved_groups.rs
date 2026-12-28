//! What is wrong with each saved group of a game by itself. Each asks for just what it lays, so a load
//! that has an earlier one's flattens those alone that something is otherwise for.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use super::group::{self, FlattenError, Flattening};
use super::{AreaWork, Areas, GroupDef, GroupId};
use crate::core::content::{Content, Loading};
use crate::core::math::Pos;
use crate::core::parts::{Asking, NodeEdits, PartKinds, PartScene, PartSet, ScenePart, SceneRank};
use crate::core::work::OffFrame;
use crate::systems::npc::NpcDef;

struct GameGroups;

impl PartScene for GameGroups {
    type Key = GroupId;
    type Node = GroupDef;
    type Given = ();
}

static KINDS: LazyLock<PartKinds<GameGroups>> =
    LazyLock::new(|| PartKinds::default().part::<LaidAlone>());

#[derive(PartialEq)]
pub(super) struct LaidAlone {
    /// What keeps the group from being laid.
    pub errors: Vec<FlattenError>,
    /// What of its things breaks a rule each keeps alone.
    pub refused: Vec<FlattenError>,
}

impl ScenePart<GameGroups> for LaidAlone {
    fn of(_: &Arc<GroupDef>, asking: &Asking<GameGroups>) -> Vec<LaidAlone> {
        let group = asking.node().expect("a group is laid by itself");
        let (foot, mut errors) = (Pos::origin(), Vec::new());
        let Flattening { refused, .. } =
            group::flatten_group(asking.content(), group, foot, &|_| true, &mut errors);
        vec![LaidAlone { errors, refused }]
    }
}

pub(super) struct SavedGroups(Arc<PartSet<GameGroups>>);

impl SavedGroups {
    /// Every group of `content` that can be laid.
    pub fn of(loading: &Loading, content: &Content, off: &OffFrame) -> SavedGroups {
        let table = content.table::<GroupDef>();
        let ids = loading.rows::<GroupDef>(content).into_iter();
        let ids = ids.map(|(id, _)| id);
        let laid = ids.filter(|id| !loading.lays_unruly::<GroupDef, NpcDef>(content, *id));
        let laid = laid.filter_map(|id| Some((id, table.shared(id)?.clone())));
        let laid: BTreeMap<GroupId, Arc<GroupDef>> = laid.collect();
        let earlier = loading.earlier();
        let before = earlier.and_then(|earlier| earlier.try_built::<SavedGroups>());
        let before = before.map(|before| &*before.0);
        let had = before.map_or_else(Vec::new, PartSet::nodes).into_iter();
        let gone = had.map(|(id, _)| id).filter(|id| !laid.contains_key(id));
        let edits = NodeEdits {
            gone: gone.collect(),
            stand: (laid.into_iter())
                .map(|(id, group)| (id, SceneRank(u64::from(id.raw()), 0), group))
                .collect(),
        };
        let unstood = content.without_built::<Areas>();
        let laid = PartSet::standing(&KINDS, before, edits, (&unstood, Arc::new(())), off);
        SavedGroups(Arc::new(laid))
    }

    pub fn laid(&self) -> impl Iterator<Item = (GroupId, &LaidAlone)> {
        let laid = self.0.every::<LaidAlone>().into_iter();
        laid.map(|(key, laid)| (key.node, laid))
    }
}

/// What it took to lay the saved groups of `content` by themselves, where a load since `was` did.
pub(super) fn work_since(content: &Content, was: &Content) -> AreaWork {
    let laid = |content: &Content| {
        let groups = content.try_built::<SavedGroups>()?;
        Some(groups.0.clone())
    };
    let (now, had) = (laid(content), laid(was));
    let again = now.filter(|now| had.is_none_or(|had| !Arc::ptr_eq(&had, now)));
    again.map_or_else(AreaWork::new, |groups| groups.work().clone())
}
