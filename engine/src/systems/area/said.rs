//! What the things of an area's scene do and the sky they follow, compiled a module at a time and kept
//! for as long as neither the module nor anything it names is otherwise.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, LazyLock};

use super::group::{Flattened, SceneOf};
use super::laid_scene::{LaidScene, ModuleKey};
use super::prop::{PropDef, PropId};
use super::scene::scene_file;
use super::skies::FollowedSky;
use super::standing::{AreaWork, Areas, standing};
use super::warp::{self, WarpObject};
use super::{AreaDef, AreaId, LaidModule, ObjectDef, StandsOn};
use crate::core::content::{
    BuiltOfRows, Content, ContentFile, ContentProblem, ContentScope, Loading, fields_file,
    with_content,
};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{
    Asking, Laying, PartKinds, PartScene, PartSet, PartsChange, ScenePart, SceneSetting,
};
use crate::core::script::{
    Behaving, Behaviour, Bind, BoundBehaviour, Facts, OwnerRow, ScriptSite, owner_label,
};
use crate::core::units::Meters;
use crate::core::work::OffFrame;
use crate::systems::spawner::LifeOf;

/// The modules of an area by what they do, which stand on no ground.
pub(super) struct AreaScripts;

impl PartScene for AreaScripts {
    type Key = ModuleKey;
    type Node = Flattened;
    /// The area whose scene it is.
    type Given = AreaId;
}

static KINDS: LazyLock<PartKinds<AreaScripts>> = LazyLock::new(|| {
    PartKinds::default()
        .setting::<SaidIn>()
        .part::<BoundScript>()
        .part::<KeptByPlace>()
        .part::<FollowedSky>()
        .part::<RefusedInScene>()
        .part::<StoodWarp>()
});

/// What the scene of each area does, by the area's index.
#[derive(Clone, Default)]
pub(super) struct AreasSaid(Vec<Option<AreaSaid>>);

#[derive(Clone)]
struct AreaSaid {
    laid: Arc<LaidScene>,
    scripts: Arc<PartSet<AreaScripts>>,
}

impl BuiltOfRows for AreasSaid {
    /// The scripts themselves are built into the content besides, and told there.
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let said = content.ids::<AreaDef>().filter_map(|area| {
            let scripts = &self.of(area)?.scripts;
            let bound = scripts.every::<BoundScript>().len();
            let refused = scripts.every::<RefusedInScene>().len();
            let warps = scripts.every::<StoodWarp>().into_iter();
            let warps: Vec<&WarpObject> = warps.map(|(_, warp)| &warp.0).collect();
            let told = format!("{bound} scripts, {refused} faults, {warps:?}");
            Some((area.path(content).to_owned(), told))
        });
        said.collect()
    }
}

impl AreasSaid {
    fn of(&self, area: AreaId) -> Option<&AreaSaid> {
        self.0.get(area.index())?.as_ref()
    }
}

/// What compiling the scene of `area` cost each kind, where it isn't as `was` has it.
pub(super) fn work_since(content: &Content, was: &Content, area: AreaId) -> Option<AreaWork> {
    let said = |content: &Content| content.try_built::<AreasSaid>()?.of(area).cloned();
    let (now, was) = (said(content)?, said(was));
    let again = was.is_none_or(|was| !Arc::ptr_eq(&was.scripts, &now.scripts));
    again.then(|| now.scripts.work().clone())
}

/// What the scene of `area` does, by its modules.
pub(super) fn scripts_of(content: &Content, area: AreaId) -> Option<&Arc<PartSet<AreaScripts>>> {
    Some(&content.try_built::<AreasSaid>()?.of(area)?.scripts)
}

/// The objects of `area` that surely take whoever steps onto them somewhere, in the scene's order.
pub fn warps(content: &Content, area: AreaId) -> Vec<(ModuleKey, &WarpObject)> {
    let warps = scripts_of(content, area).map_or_else(Vec::new, |said| said.every::<StoodWarp>());
    let warps = warps.into_iter();
    warps.map(|(key, warp)| (key.node, &warp.0)).collect()
}

/// Whether a warp of `area` takes whoever steps to `at`.
pub fn warps_at(content: &Content, area: AreaId, at: Pos<Meters>) -> bool {
    let near = |said: &Arc<PartSet<AreaScripts>>| {
        let near = said.near::<StoodWarp>(Rect::new(at, Size::zero()));
        near.iter().any(|(_, warp)| warp.0.shape.covers(at))
    };
    scripts_of(content, area).is_some_and(near)
}

/// Compiles what the scenes do that may do otherwise than it is compiled in `bind`, and tells what
/// of them can't be.
pub(super) fn bind(loading: &mut Loading, content: &Content, bind: &mut Bind, off: &OffFrame) {
    let unstood = content
        .without_built::<Areas>()
        .without_built::<AreasSaid>();
    let earlier = loading.earlier().cloned();
    let stood = loading.beside().cloned();
    let known = stood
        .as_ref()
        .and_then(|stood| stood.try_built::<AreasSaid>());
    let mut said = known.cloned().unwrap_or_default();
    said.0
        .resize_with(content.table::<AreaDef>().by_id(|_| ()).len(), || None);
    let mut sound = None;
    let mut bound = HashSet::new();
    for (id, _) in loading.rows_to_build::<AreaDef>(content) {
        let Some(laid) = standing(content, id).and_then(|standing| standing.laid.clone()) else {
            continue;
        };
        bound.insert(id.raw());
        let last = earlier.as_ref().and_then(|earlier| {
            let was = earlier.by_path::<AreaDef>(id.path(content))?;
            earlier.try_built::<AreasSaid>()?.of(was).cloned()
        });
        let edits = laid.edits_since(last.as_ref().map(|last| &*last.laid));
        let before = last.as_ref().map(|last| &*last.scripts);
        let scripts = PartSet::standing(&KINDS, before, edits, (&unstood, Arc::new(id)), off);
        let goes_as_before =
            |stood: &Content| stood.by_path::<AreaDef>(id.path(content)) == Some(id);
        let was = said
            .of(id)
            .filter(|_| stood.as_ref().is_some_and(goes_as_before));
        let was = was.map(|was| &*was.scripts);
        if was.is_none() {
            bind.forget_row(AreaDef::TABLE, id.raw());
        }
        keep(bind, id, PartsChange::between(was, &scripts), &scripts);
        for (_, refused) in scripts.every::<RefusedInScene>() {
            // What a prop says wrongly is told of the prop, once.
            let of_unsound = refused.look.is_some_and(|look| {
                let sound = sound.get_or_insert_with(|| -> HashSet<PropId> {
                    let props = loading.standing::<PropDef>(content).into_iter();
                    props.map(|(prop, _)| prop).collect()
                });
                !sound.contains(&look)
            });
            if !of_unsound {
                let area = OwnerRow::of_area(id);
                bind.refuse(area, refused.site.clone(), refused.problem.clone());
            }
        }
        said.0[id.index()] = Some(AreaSaid {
            laid,
            scripts: Arc::new(scripts),
        });
    }
    let gone = loading.over().into_iter().flatten();
    let gone: Vec<u32> = gone
        .filter(|(table, row)| *table == AreaDef::TABLE && !bound.contains(row))
        .map(|(_, row)| row)
        .collect();
    for row in gone {
        bind.forget_row(AreaDef::TABLE, row);
        if let Some(said) = said.0.get_mut(row as usize) {
            *said = None;
        }
    }
    loading.built(said);
}

/// What a save calls `object`, one without a name that `module` is: whatever comes and goes in the
/// scene, it is the same thing where it stands.
fn told_by_place(module: &Flattened, object: &ObjectDef) -> String {
    let at = object.shape.center();
    let StandsOn { storey, lift } = module.stands.unwrap_or_default();
    let over = lift + object.rise;
    format!("{},{},{},{}", at.x, at.y, storey.0, over.0)
}

/// Has `bind` hold what `scripts` do, where `change` leads to them from what it holds.
fn keep(
    bind: &mut Bind,
    area: AreaId,
    change: PartsChange<AreaScripts>,
    scripts: &PartSet<AreaScripts>,
) {
    let (went, came) = (change.went::<BoundScript>(), change.came::<BoundScript>());
    let mut of_area = false;
    for (_, script) in &went {
        match script.owner {
            ScriptOf::Area => of_area = true,
            ScriptOf::Thing(key) => bind.forget(OwnerRow::of_object(area, key)),
        }
    }
    for (_, script) in &came {
        match script.owner {
            ScriptOf::Area => of_area = true,
            ScriptOf::Thing(key) => {
                bind.keep(OwnerRow::of_object(area, key), script.bound.does.iter());
            }
        }
    }
    if of_area {
        let all = scripts.every::<BoundScript>().into_iter();
        let own = all.filter(|(_, script)| script.owner == ScriptOf::Area);
        bind.keep(
            OwnerRow::of_area(area),
            own.filter_map(|(_, script)| script.bound.does.as_ref()),
        );
    }
}

/// The area whose scene it is.
#[derive(PartialEq)]
struct SaidIn(AreaId);

impl SceneSetting<AreaScripts> for SaidIn {
    fn of(laying: &Laying<AreaScripts>) -> SaidIn {
        SaidIn(*laying.given())
    }
}

/// Where the scene of `area` tells of `module`, which `key` is of.
fn site_of(module: &Flattened, key: ModuleKey, area: AreaId, content: &Content) -> ScriptSite {
    let (file, pointer) = module.site("", content, SceneOf::Area(area));
    if file == scene_file(area.path(content)) {
        ScriptSite::of_laid(file, OwnerRow::of_module(area, key))
    } else {
        ScriptSite::at(file, pointer)
    }
}

/// Whose script it is: the area's own, or that of a thing in it.
#[derive(Clone, Copy, PartialEq)]
enum ScriptOf {
    Area,
    Thing(ModuleKey),
}

/// What a module with a script does, and whose doing it is.
#[derive(PartialEq)]
struct BoundScript {
    owner: ScriptOf,
    /// The prop it does as, where it does nothing of its own.
    look: Option<PropId>,
    bound: Arc<BoundBehaviour>,
}

impl BoundScript {
    /// Whether a save holds anything of it: what it keeps for good, or what was heard of it.
    fn keeps_anything(&self) -> bool {
        let does = self.bound.does.iter();
        does.flat_map(|does| &does.procedures)
            .any(|procedure| !procedure.state.is_empty() || !procedure.may_do.dialogue.is_empty())
    }
}

impl ScenePart<AreaScripts> for BoundScript {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaScripts>) -> Vec<BoundScript> {
        let key = asking.node().expect("a part of a module");
        let content = asking.content();
        let area = asking.setting::<SaidIn>().0;
        let path = area.path(content);
        let site = || site_of(module, key, area, content);
        let of_area = |facts| Behaving {
            content,
            row: OwnerRow::of_area(area),
            site: site(),
            label: owner_label(path, None),
            identity: area.identity(content).to_owned(),
            inputs: BTreeMap::new(),
            facts,
        };
        let bound = |owner, look, behaving: &Behaving, behaviour: &Behaviour| {
            let (bound, _) = with_content(ContentScope::of(content), || {
                BoundBehaviour::of(behaving, behaviour)
            });
            vec![BoundScript {
                owner,
                look,
                bound: Arc::new(bound),
            }]
        };
        match &module.module {
            LaidModule::Does(behaviour) => {
                bound(ScriptOf::Area, None, &of_area(Facts::default()), behaviour)
            }
            LaidModule::Rounds(script) => {
                // The life the rounds are of is laid right before them, by the same node.
                let life = ModuleKey {
                    nth: key.nth - 1,
                    ..key
                };
                let behaving = of_area(Facts::default().with(LifeOf(life.as_laid())));
                let behaviour = Behaviour {
                    script: Some(script.clone()),
                    ..Behaviour::default()
                };
                bound(ScriptOf::Area, None, &behaving, &behaviour)
            }
            LaidModule::Object(object) => {
                let named = object.name.as_deref();
                let name = named.or(object.title()).unwrap_or("object");
                let look = object.look.filter(|_| !object.does_its_own);
                let called = named.map_or_else(|| told_by_place(module, object), str::to_owned);
                let behaving = Behaving {
                    row: OwnerRow::of_object(area, key),
                    site: match look {
                        Some(prop) => ScriptSite::of_file(fields_file(prop.path(content))),
                        None => site(),
                    },
                    label: owner_label(path, Some(name)),
                    identity: format!("{}#{called}", area.identity(content)),
                    ..of_area(Facts::default())
                };
                bound(ScriptOf::Thing(key), look, &behaving, &object.behaviour)
            }
            _ => Vec::new(),
        }
    }
}

/// A thing without a name whose script keeps something of its own, which a save knows by its place.
#[derive(PartialEq)]
struct KeptByPlace {
    at: Pos<Meters>,
    told: String,
}

impl ScenePart<AreaScripts> for KeptByPlace {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaScripts>) -> Vec<KeptByPlace> {
        let LaidModule::Object(object) = &module.module else {
            return Vec::new();
        };
        let mut own = asking.own::<BoundScript>().iter();
        if object.name.is_some() || !own.any(BoundScript::keeps_anything) {
            return Vec::new();
        }
        vec![KeptByPlace {
            at: object.shape.center(),
            told: told_by_place(module, object),
        }]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::new(self.at, Size::zero()))
    }
}

/// Something a script of the scene says that can't be.
#[derive(PartialEq)]
struct RefusedInScene {
    look: Option<PropId>,
    site: ScriptSite,
    problem: ContentProblem,
}

impl ScenePart<AreaScripts> for RefusedInScene {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaScripts>) -> Vec<RefusedInScene> {
        let bound = asking.own::<BoundScript>().iter();
        let refused = bound.flat_map(|script| {
            let refused = script.bound.refused.iter();
            refused.map(|(site, problem)| RefusedInScene {
                look: script.look,
                site: site.clone(),
                problem: problem.clone(),
            })
        });
        let kept = asking.own::<KeptByPlace>().iter();
        let alike = kept.filter_map(|kept| kept_as_another(module, kept, asking));
        let followed = asking.own::<FollowedSky>().iter();
        let skies = followed.filter_map(|followed| {
            let (field, problem) = followed.refused(asking.content(), module)?;
            let (key, area) = (asking.node()?, asking.setting::<SaidIn>().0);
            Some(RefusedInScene {
                look: None,
                site: site_of(module, key, area, asking.content()).beneath(field),
                problem,
            })
        });
        refused.chain(alike).chain(skies).collect()
    }
}

/// Refuses `kept` where a thing before it in the scene goes by the same place in a save, as the two
/// would be one there.
fn kept_as_another(
    module: &Flattened,
    kept: &KeptByPlace,
    asking: &Asking<AreaScripts>,
) -> Option<RefusedInScene> {
    let key = asking.node()?;
    let near = asking.near::<KeptByPlace>(kept.covers()?);
    let (first, _) = near.iter().find(|(_, other)| other.told == kept.told)?;
    let LaidModule::Object(object) = &module.module else {
        return None;
    };
    (first.node != key).then(|| RefusedInScene {
        look: None,
        site: site_of(module, key, asking.setting::<SaidIn>().0, asking.content()),
        problem: ContentProblem::new(
            "told apart by nothing",
            format!(
                "{} right where another stands, at {}, {}",
                object.title().unwrap_or("a thing without a name"),
                kept.at.x,
                kept.at.y
            ),
            "a name for one of them: what each keeps of its players is saved by its name, or by where \
             it stands",
        ),
    })
}

/// An object whose script surely takes whoever steps onto it somewhere.
#[derive(PartialEq)]
pub(super) struct StoodWarp(pub WarpObject);

impl ScenePart<AreaScripts> for StoodWarp {
    fn of(module: &Arc<Flattened>, asking: &Asking<AreaScripts>) -> Vec<StoodWarp> {
        let LaidModule::Object(object) = &module.module else {
            return Vec::new();
        };
        let bound = asking.own::<BoundScript>().iter();
        let warps = bound.filter_map(|script| {
            Some(StoodWarp(WarpObject {
                name: object.name.clone(),
                title: object.title().map(str::to_owned),
                shape: object.shape.clone(),
                to: warp::warp_of(&script.bound.does.as_ref()?.procedures)?,
            }))
        });
        warps.collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.0.shape.bounds())
    }
}
