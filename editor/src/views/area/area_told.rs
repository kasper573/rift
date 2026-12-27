//! What the area's panel finds by reading a whole scene, kept while what it was found in stays: a
//! panel that is drawn every frame walks the scene once an edit.

use std::sync::{Arc, Weak};

use engine::systems::area::AreaPlace;

use super::area_parts::{self, RulesSoFar};
use super::area_places::{self, AreaWarp};
use super::{AreaSnapshot, area_fields, area_start, view_key};
use crate::app::Editor;
use crate::project::Project;
use crate::usages::ContentUsages;

/// What the files of an area say of it.
pub(super) struct AreaTold {
    /// The place that is the whole area, and its node.
    pub whole: Option<(String, AreaPlace)>,
    pub private: Option<RulesSoFar>,
    pub untouched: bool,
}

/// The warps that lead into an area, and those out of it.
pub(super) struct AreaWarps {
    pub inward: Vec<AreaWarp>,
    pub outward: Vec<AreaWarp>,
}

#[derive(Default)]
pub(super) struct KeptTold {
    told: Option<((u64, u64), Arc<AreaTold>)>,
    warps: Option<(WarpsFrom, Arc<AreaWarps>)>,
}

/// What the warps of an area are found in. The usages come of a load of their own, and the snapshot
/// may be behind the files.
struct WarpsFrom {
    files: (u64, u64),
    snapshot: Option<u64>,
    usages: Weak<ContentUsages>,
}

impl WarpsFrom {
    fn same(&self, other: &WarpsFrom) -> bool {
        (self.files, self.snapshot) == (other.files, other.snapshot)
            && Weak::ptr_eq(&self.usages, &other.usages)
    }
}

/// Which files the project holds, and which load of them.
fn as_of(project: &Project) -> (u64, u64) {
    (project.files.revision(), project.generation)
}

pub(super) fn told(editor: &mut Editor, bundle: &str) -> Option<Arc<AreaTold>> {
    let from = as_of(editor.project.as_ref()?);
    editor.views.area.ensure_view(bundle);
    let key = view_key(bundle);
    let kept = &editor.views.area.view(&key).panel.kept.told;
    if let Some((_, told)) = kept.as_ref().filter(|(of, _)| *of == from) {
        return Some(told.clone());
    }
    let area = area_fields::read(editor, bundle)?;
    let told = Arc::new(AreaTold {
        whole: area_places::whole_place(editor, bundle),
        private: area_parts::private_so_far(editor, bundle),
        untouched: area_start::untouched(&area),
    });
    let panel = &mut editor.views.area.view_mut(&key).panel;
    panel.kept.told = Some((from, told.clone()));
    Some(told)
}

pub(super) fn warps(editor: &mut Editor, bundle: &str) -> Option<Arc<AreaWarps>> {
    let snapshot = AreaSnapshot::for_bundle(editor, bundle);
    let project = editor.project.as_ref()?;
    let from = WarpsFrom {
        files: as_of(project),
        snapshot: snapshot.as_ref().map(|snapshot| snapshot.made),
        usages: Arc::downgrade(&project.usages),
    };
    editor.views.area.ensure_view(bundle);
    let key = view_key(bundle);
    let kept = &editor.views.area.view(&key).panel.kept.warps;
    if let Some((_, warps)) = kept.as_ref().filter(|(of, _)| of.same(&from)) {
        return Some(warps.clone());
    }
    let warps = Arc::new(AreaWarps {
        inward: area_places::warps_in(editor, bundle),
        outward: snapshot
            .as_ref()
            .map(area_places::warps_out)
            .unwrap_or_default(),
    });
    let panel = &mut editor.views.area.view_mut(&key).panel;
    panel.kept.warps = Some((from, warps.clone()));
    Some(warps)
}
