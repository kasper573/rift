//! The regions an area's scene names, as the one tree they make: worked out again only when one of
//! them is otherwise.

use std::sync::Arc;

use super::LaidModule;
use super::group::Flattened;
use super::laid_scene::{AreaModules, ModuleKey};
use crate::core::content::ContentProblem;
use crate::core::math::Rect;
use crate::core::parts::{
    Asking, HeldParts, Laying, PlacesAsked, ReadByPlace, SceneField, ScenePart,
};
use crate::core::units::Meters;
use crate::systems::region::{RegionDef, Regions};

/// A region the scene names.
#[derive(PartialEq)]
pub(super) struct NamedRegion(RegionDef);

impl ScenePart<AreaModules> for NamedRegion {
    fn of(module: &Arc<Flattened>, _: &Asking<AreaModules, Self>) -> Vec<NamedRegion> {
        match &module.module {
            LaidModule::Region(region) => vec![NamedRegion(region.clone())],
            _ => Vec::new(),
        }
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.0.bounds())
    }
}

#[derive(Clone)]
pub(super) struct StoodRegions {
    named: HeldParts<AreaModules, NamedRegion>,
    pub regions: Arc<Regions>,
    faults: Arc<[RegionFaulty]>,
}

#[derive(PartialEq)]
struct RegionFaulty {
    of: ModuleKey,
    field: String,
    problem: ContentProblem,
}

impl StoodRegions {
    /// What is wrong with the region `of` names, each at its field.
    pub fn faults_of(
        &self,
        of: Option<ModuleKey>,
    ) -> impl Iterator<Item = (&str, &ContentProblem)> {
        let faults = self.faults.iter().filter(move |fault| Some(fault.of) == of);
        faults.map(|fault| (fault.field.as_str(), &fault.problem))
    }
}

impl SceneField<AreaModules> for StoodRegions {
    fn after(before: Option<&StoodRegions>, laying: &Laying<AreaModules, Self>) -> StoodRegions {
        let named = laying.held::<NamedRegion>();
        if let Some(before) = before
            && named.apart(&before.named).is_empty()
        {
            return StoodRegions {
                named,
                ..before.clone()
            };
        }
        let (keys, defs): (Vec<ModuleKey>, Vec<&RegionDef>) =
            (laying.every::<NamedRegion>().into_iter())
                .map(|(key, named)| (key.node, &named.0))
                .unzip();
        let (regions, faults) = Regions::of(&defs);
        let faults = faults.into_iter().map(|fault| RegionFaulty {
            of: keys[fault.region],
            field: fault.field,
            problem: fault.problem,
        });
        let faults = faults.collect();
        StoodRegions {
            regions: Arc::new(regions),
            faults,
            named,
        }
    }
}

/// One region decides what is wrong with another anywhere.
impl ReadByPlace for StoodRegions {
    fn apart(&self, was: &StoodRegions) -> Vec<Rect<Meters>> {
        if Arc::ptr_eq(&self.regions, &was.regions) {
            return Vec::new();
        }
        let named = [&self.named, &was.named];
        named.into_iter().flat_map(HeldParts::places).collect()
    }

    fn held_to(&self, asked: &PlacesAsked) -> StoodRegions {
        StoodRegions {
            named: self.named.held_to(asked),
            ..self.clone()
        }
    }
}
