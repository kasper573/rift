//! Each saved group of a game laid by itself, and what is wrong with it so. Each asks for just what it
//! lays, so whatever is loaded or follows its files after an edit lays those alone that something is
//! otherwise for.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::broken::check_made;
use super::group::{self, FlattenError, Flattening, SceneOf};
use super::skies::FollowedSky;
use super::sky::SkyTable;
use super::told::told_module;
use super::{AreaWork, Areas, GroupDef, GroupId, LaidModule, PlacedModules};
use crate::core::content::{BuiltOfRows, Content, ContentFile, Loading, RowCheck, RowError};
use crate::core::math::Pos;
use crate::core::parts::{
    Asking, NodeEdits, PartScene, PartSet, PartsChange, ScenePart, SceneRank,
};
use crate::core::work::OffFrame;
use crate::part_kinds;
use crate::systems::build::Climb;
use crate::systems::npc::NpcDef;

/// Every saved group of a game, laid by itself.
#[derive(Clone)]
pub(super) struct SavedGroups(Arc<PartSet<GameGroups>>);

impl SavedGroups {
    /// The groups of `content` that can be laid, from how they were laid in what `loading` loads again or
    /// follows.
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
        let over: Vec<GroupId> = match loading.over() {
            Some(over) => over
                .filter(|(table, _)| *table == GroupDef::TABLE)
                .map(|(_, row)| GroupId::new(row))
                .collect(),
            None => before.map_or_else(Vec::new, |before| {
                before.nodes().into_iter().map(|(id, _)| id).collect()
            }),
        };
        let edits = NodeEdits {
            gone: over
                .into_iter()
                .filter(|id| !laid.contains_key(id))
                .collect(),
            stand: (laid.into_iter())
                .map(|(id, group)| (id, rank_of(id), group))
                .collect(),
        };
        let unstood = unstood(content);
        let laid = PartSet::standing(&LAID, before, edits, (&unstood, Arc::new(())), off);
        SavedGroups(Arc::new(laid))
    }

    pub fn laid(&self) -> impl Iterator<Item = (GroupId, &GroupLaid)> {
        let laid = self.0.every::<LaidAlone>().into_iter();
        laid.map(|(key, laid)| (key.node, &*laid.0))
    }
}

impl BuiltOfRows for SavedGroups {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let laid = self.laid().map(|(id, laid)| {
            let modules: Vec<String> = (laid.modules.iter())
                .map(|placed| told_module(&laid.modules, placed))
                .collect();
            let told = format!("{modules:?} {:?} {:?}", laid.errors, laid.refused);
            (id.path(content).to_owned(), told)
        });
        laid.collect()
    }
}

/// What the things of the saved groups follow, and what is wrong with them where they were judged.
#[derive(Clone)]
pub(super) struct GroupsHeld {
    laid: SavedGroups,
    held: Arc<PartSet<LaidGroups>>,
}

impl GroupsHeld {
    /// Those of `content`, held to their rules where it is a load that holds it to them.
    pub fn of(loading: &Loading, content: &Content, off: &OffFrame) -> GroupsHeld {
        let laid = content.built::<SavedGroups>().clone();
        let earlier = loading.earlier();
        let before = earlier.and_then(|earlier| earlier.try_built::<GroupsHeld>());
        let change = PartsChange::between(before.map(|before| &*before.laid.0), &laid.0);
        let went = change.went::<LaidAlone>().into_iter();
        let edits = NodeEdits {
            gone: went
                .map(|(key, _)| key.node)
                .filter(|id| laid.0.node(*id).is_none())
                .collect(),
            stand: (change.came::<LaidAlone>().into_iter())
                .map(|(key, laid)| (key.node, rank_of(key.node), laid.0.clone()))
                .collect(),
        };
        let stands_as = match loading.followed() {
            Some(_) => PartSet::standing,
            None => PartSet::judged,
        };
        let before = before.map(|before| &*before.held);
        let handed = (&unstood(content), Arc::new(()));
        let held = stands_as(&HELD, before, edits, handed, off);
        GroupsHeld {
            laid,
            held: Arc::new(held),
        }
    }

    /// Has `sky` hold what answers the sky conditions the groups follow, and follow otherwise than in
    /// what `loading` follows.
    pub fn follow(&self, loading: &Loading, sky: &mut SkyTable) {
        let was = loading.followed();
        let was = was.and_then(|was| was.try_built::<GroupsHeld>());
        let change = PartsChange::between(was.map(|was| &*was.held), &self.held);
        for (_, followed) in change.came::<FollowedAlone>() {
            if let Ok(answer) = &followed.sky.answer {
                sky.take_in(&followed.sky.when, answer.clone());
            }
        }
    }

    /// What is wrong with what the groups lay, each in the file it is written in: of each group what
    /// can't be answered, and then what is made as no such thing is.
    pub fn wrong(&self, content: &Content) -> Vec<(String, RowError)> {
        let mut wrong = Vec::new();
        for (id, laid) in self.held.nodes() {
            let mut tell = |of: usize, field: &str, problem| {
                let (file, pointer) =
                    laid.modules
                        .site_of(&laid.modules[of], content, SceneOf::Group(id));
                let pointer = format!("{pointer}{field}");
                wrong.push((file, RowError { pointer, problem }));
            };
            for FollowedAlone { of, sky } in self.held.brought::<FollowedAlone>(id) {
                if let Some((field, problem)) = sky.refused(content, &laid.modules[*of]) {
                    tell(*of, field, problem);
                }
            }
            for WrongAlone { of, error } in self.held.brought::<WrongAlone>(id) {
                tell(*of, &error.pointer, error.problem.clone());
            }
        }
        wrong
    }
}

impl BuiltOfRows for GroupsHeld {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let followed = self.held.nodes().into_iter().map(|(id, _)| {
            let followed = self.held.brought::<FollowedAlone>(id).iter();
            let followed: Vec<String> = followed
                .map(|FollowedAlone { of, sky }| format!("{of}: {:?}", sky.when))
                .collect();
            (id.path(content).to_owned(), format!("{followed:?}"))
        });
        followed.collect()
    }
}

/// What it took to lay the saved groups of `content` by themselves and to hold them to their rules, where
/// they aren't as `was` has them.
pub(super) fn work_since(content: &Content, was: &Content) -> AreaWork {
    let mut work = AreaWork::new();
    let laid = |content: &Content| Some(content.try_built::<SavedGroups>()?.0.clone());
    if let Some(now) = laid(content)
        && laid(was).is_none_or(|was| !Arc::ptr_eq(&was, &now))
    {
        work.extend(now.work());
    }
    let held = |content: &Content| Some(content.try_built::<GroupsHeld>()?.held.clone());
    if let Some(now) = held(content)
        && held(was).is_none_or(|was| !Arc::ptr_eq(&was, &now))
    {
        work.extend(now.work());
    }
    work
}

/// The kinds of what the saved groups lay and are held to that would be otherwise had all of it been made
/// just now.
pub(super) fn stale(content: &Content, off: &OffFrame) -> Vec<&'static str> {
    let laid = content.try_built::<SavedGroups>();
    let mut stale = laid.map_or_else(Vec::new, |laid| laid.0.stale(off));
    let held = content.try_built::<GroupsHeld>();
    stale.extend(held.map_or_else(Vec::new, |held| held.held.stale(off)));
    stale
}

/// What a group is laid of, which holds nothing of how the game's groups and areas were laid before.
fn unstood(content: &Content) -> Content {
    let unstood = content.without_built::<Areas>();
    let unstood = unstood.without_built::<SavedGroups>();
    unstood.without_built::<GroupsHeld>()
}

fn rank_of(group: GroupId) -> SceneRank {
    SceneRank(u64::from(group.raw()), 0)
}

/// The saved groups of a game, as their files say them.
struct GameGroups;

impl PartScene for GameGroups {
    type Key = GroupId;
    type Node = GroupDef;
    type Given = ();
}

part_kinds! {
    static LAID: GameGroups {
        part LaidAlone,
    }
}

#[derive(PartialEq)]
struct LaidAlone(Arc<GroupLaid>);

/// What a group lays by itself, on flat ground.
#[derive(PartialEq)]
pub(super) struct GroupLaid {
    modules: PlacedModules,
    /// What keeps it from being laid.
    pub errors: Vec<FlattenError>,
    /// What of its things breaks a rule each keeps alone.
    pub refused: Vec<FlattenError>,
}

impl ScenePart<GameGroups> for LaidAlone {
    fn of(_: &Arc<GroupDef>, asking: &Asking<GameGroups, Self>) -> Vec<LaidAlone> {
        let group = asking.node().expect("a group is laid by itself");
        let (foot, mut errors) = (Pos::origin(), Vec::new());
        let Flattening {
            modules, refused, ..
        } = group::flatten_group(asking.content(), group, foot, &|_| true, &mut errors);
        vec![LaidAlone(Arc::new(GroupLaid {
            modules,
            errors,
            refused,
        }))]
    }
}

/// The saved groups of a game, as they are laid.
struct LaidGroups;

impl PartScene for LaidGroups {
    type Key = GroupId;
    type Node = GroupLaid;
    type Given = ();
}

part_kinds! {
    static HELD: LaidGroups {
        part FollowedAlone,
    }
    judged {
        part WrongAlone,
    }
}

/// A sky condition that the module at the place `of` among those a group lays follows.
#[derive(PartialEq)]
struct FollowedAlone {
    of: usize,
    sky: FollowedSky,
}

impl ScenePart<LaidGroups> for FollowedAlone {
    fn of(laid: &Arc<GroupLaid>, asking: &Asking<LaidGroups, Self>) -> Vec<FollowedAlone> {
        let modules = laid.modules.iter().enumerate();
        let followed = modules.flat_map(|(of, module)| {
            let followed = FollowedSky::all_of(module, asking.content());
            followed.map(move |sky| FollowedAlone { of, sky })
        });
        followed.collect()
    }
}

/// What of the module at the place `of` among those a group lays is made as no such thing is.
#[derive(PartialEq)]
struct WrongAlone {
    of: usize,
    error: RowError,
}

impl ScenePart<LaidGroups> for WrongAlone {
    fn of(laid: &Arc<GroupLaid>, asking: &Asking<LaidGroups, Self>) -> Vec<WrongAlone> {
        let modules = laid.modules.iter();
        let climbs = modules.filter_map(|placed| match &placed.module {
            LaidModule::Climb(climb) => Some(climb),
            _ => None,
        });
        let climbs: Vec<&Climb> = climbs.collect();
        let mut wrong = Vec::new();
        for (of, module) in laid.modules.iter().enumerate() {
            let mut check = RowCheck::default();
            check_made(asking.content(), module, |_| climbs.clone(), &mut check);
            let errors = check.into_errors().into_iter();
            wrong.extend(errors.map(|error| WrongAlone { of, error }));
        }
        wrong
    }
}
