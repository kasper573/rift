//! Where the modules of a scene lie, each kind filed once something asks what of it lies near a
//! place. An edit that moves no node leaves what is filed as it is and tells which nodes to look at
//! by themselves, so asking after an edit goes over what changed and not over the scene.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use engine::core::math::Rect;
use engine::core::units::Meters;
use engine::systems::area::{AreaModule, AreaModuleKind};

use super::index::meets;
use super::{NodeGrid, NodeId, SceneDoc};
use crate::views::area::shapes;

/// How many nodes changed since the scene was filed are looked at by themselves before it is filed
/// anew.
const MOST_CHANGED: usize = 64;

#[derive(Default)]
pub(super) struct NearBy {
    filed: Mutex<HashMap<AreaModuleKind, Arc<Filed>>>,
    /// The nodes changed since they were filed.
    changed: Vec<NodeId>,
}

struct Filed {
    grid: NodeGrid<()>,
    extent: Option<Rect<Meters>>,
}

impl NearBy {
    /// Where the modules lie of a scene whose nodes at `ids` alone changed from this one's.
    pub fn but_for(&self, ids: &[NodeId]) -> NearBy {
        let mut changed = self.changed.clone();
        changed.extend(ids);
        changed.sort_unstable();
        changed.dedup();
        let filed = self.filed.lock().unwrap_or_else(PoisonError::into_inner);
        if filed.is_empty() || changed.len() > MOST_CHANGED {
            return NearBy::default();
        }
        NearBy {
            filed: Mutex::new(filed.clone()),
            changed,
        }
    }

    /// The modules of `kind` of `doc`, whose places these are, that meet `reach`, in tree order.
    pub fn within(&self, doc: &SceneDoc, kind: AreaModuleKind, reach: Rect<Meters>) -> Vec<NodeId> {
        let filed = self.filed(doc, kind);
        let mut near: Vec<NodeId> = (filed.grid.within(reach))
            .map(|(id, ..)| *id)
            .filter(|id| self.changed.binary_search(id).is_err())
            .collect();
        let changed = self.changed_of(doc, kind);
        near.extend(
            changed
                .filter(|(_, bounds)| meets(*bounds, reach))
                .map(|(id, _)| id),
        );
        near.sort_unstable();
        near
    }

    /// The box round all the modules of `kind` of `doc`: none where it holds none.
    pub fn extent(&self, doc: &SceneDoc, kind: AreaModuleKind) -> Option<Rect<Meters>> {
        let filed = self.filed(doc, kind).extent;
        let changed = self.changed_of(doc, kind).map(|(_, bounds)| bounds);
        box_round(filed.into_iter().chain(changed))
    }

    /// The changed nodes of `doc` that are modules of `kind`, with the ground each takes.
    fn changed_of<'a>(
        &'a self,
        doc: &'a SceneDoc,
        kind: AreaModuleKind,
    ) -> impl Iterator<Item = (NodeId, Rect<Meters>)> + 'a {
        self.changed.iter().filter_map(move |&id| {
            let module = doc.module(id).filter(|module| module.kind() == kind)?;
            Some((id, ground_of(module)?))
        })
    }

    fn filed(&self, doc: &SceneDoc, kind: AreaModuleKind) -> Arc<Filed> {
        let mut filed = self.filed.lock().unwrap_or_else(PoisonError::into_inner);
        let of_kind = filed.entry(kind).or_insert_with(|| {
            let placed: Vec<(NodeId, Rect<Meters>, ())> = (doc.of_kind(kind))
                .filter_map(|module| Some((module.id, ground_of(module.module)?, ())))
                .collect();
            let bounds = placed.iter().map(|(_, bounds, ())| *bounds);
            Arc::new(Filed {
                extent: box_round(bounds),
                grid: NodeGrid::new(placed),
            })
        });
        of_kind.clone()
    }
}

/// The ground `module` takes by what it says itself: a way that says no width of its own takes its
/// line alone.
fn ground_of(module: &AreaModule) -> Option<Rect<Meters>> {
    let bounds = shapes::bounds(module, None)?;
    let half = match module {
        AreaModule::Way(way) => way.width.map_or(0.0, |width| width.0 / 2.0),
        _ => 0.0,
    };
    Some(bounds.inflate(half, half))
}

/// Whether all of `inner`, however thin, lies in `outer`.
pub(super) fn holds(outer: Rect<Meters>, inner: Rect<Meters>) -> bool {
    box_round([outer, inner].into_iter()) == Some(outer)
}

/// The box round `held`, those of no width or no height too.
fn box_round(held: impl Iterator<Item = Rect<Meters>>) -> Option<Rect<Meters>> {
    held.reduce(|one, other| Rect::from_points([one.min(), one.max(), other.min(), other.max()]))
}
