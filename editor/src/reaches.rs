//! What things may do, as the editor reads it: every heading and line worked out from behaviour
//! asks here.

use std::collections::HashSet;

use engine::core::content::Content;
use engine::core::script::{OwnerRow, Reach, ReachDef, Scripts, owner_site};
use engine::systems::area::{self, LaidModule, OBJECT_RUNNER};
use engine::systems::item::ItemId;
use engine::systems::item::effects::{Drops, Gives, Takes};
use engine::systems::quest::{
    Accepts, Completes, Decides, Fails, Offers, QuestDef, QuestId, TurnsIn,
};

use crate::does::row::{HANDS_IN, OFFERS};
use crate::landing::PagePlace;
use crate::names::called;
use crate::project::Project;
use crate::project::files::content_holding;

/// What a thing may do to a quest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestVerb {
    Offers,
    Accepts,
    TurnsIn,
    Fails,
    Completes,
    Decides,
}

/// The quest a reach is about and what it may do to it, when it is about one.
pub fn quest_reach(reach: &Reach) -> Option<(QuestVerb, QuestId)> {
    if let Some(Offers(quest)) = reach.downcast_ref() {
        return Some((QuestVerb::Offers, *quest));
    }
    if let Some(Accepts(quest)) = reach.downcast_ref() {
        return Some((QuestVerb::Accepts, *quest));
    }
    if let Some(TurnsIn(quest)) = reach.downcast_ref() {
        return Some((QuestVerb::TurnsIn, *quest));
    }
    if let Some(Fails(quest)) = reach.downcast_ref() {
        return Some((QuestVerb::Fails, *quest));
    }
    if let Some(Completes(quest)) = reach.downcast_ref() {
        return Some((QuestVerb::Completes, *quest));
    }
    if let Some(Decides(quest)) = reach.downcast_ref() {
        return Some((QuestVerb::Decides, *quest));
    }
    None
}

/// Whether the reach is the one verb of the quest `id`.
pub fn does(reach: &Reach, verbs: &[QuestVerb], id: QuestId) -> bool {
    quest_reach(reach).is_some_and(|(verb, quest)| quest == id && verbs.contains(&verb))
}

/// What a thing may do with an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemVerb {
    Takes,
    Gives,
    Drops,
}

/// The item a reach is about and what it may do with it, when it is about one.
pub fn item_reach(reach: &Reach) -> Option<(ItemVerb, ItemId)> {
    if let Some(Takes(item)) = reach.downcast_ref() {
        return Some((ItemVerb::Takes, *item));
    }
    if let Some(Gives(item)) = reach.downcast_ref() {
        return Some((ItemVerb::Gives, *item));
    }
    if let Some(Drops(item)) = reach.downcast_ref() {
        return Some((ItemVerb::Drops, *item));
    }
    None
}

/// Whose steps do something: the thing they are written on, and what stands in it that runs
/// them, where they are an area's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Doer {
    /// Where they are written.
    pub place: PagePlace,
    /// What stands in the area and runs them.
    pub object: Option<String>,
}

/// Who offers the quest at `path` and who takes it back, by their names. The game reads a thing that
/// still lacks something as it last was whole, so what such a thing does is told by its file.
pub(crate) fn quest_parties(project: &Project, path: &str) -> [Vec<String>; 2] {
    let Some(content) = &project.content else {
        return Default::default();
    };
    let id = content.by_path::<QuestDef>(path);
    let is_it = |quest: QuestId| (Some(quest) == id).then_some(());
    let mut offers = who_does(content, |Offers(quest): &Offers| is_it(*quest));
    offers.extend(who_does(content, |Accepts(quest): &Accepts| is_it(*quest)));
    let takes_back = who_does(content, |TurnsIn(quest): &TurnsIn| is_it(*quest));
    let gaps = content.gaps().iter();
    let unfinished: HashSet<&str> = gaps.filter_map(|gap| content_holding(&gap.file)).collect();
    [(offers, OFFERS), (takes_back, HANDS_IN)].map(|(doers, step)| {
        let whole = doers.into_iter().filter_map(|(_, doer, ())| {
            let thing = content_holding(&doer.place.file).unwrap_or(&doer.place.file);
            let stands = !unfinished.contains(thing);
            stands.then(|| doer.object.unwrap_or_else(|| called(project, thing)))
        });
        let within = format!("/{step}/");
        let written = project
            .places_naming(path)
            .into_iter()
            .filter(|usage| usage.pointer.contains(&within))
            .filter_map(|usage| {
                let thing = content_holding(&usage.file)?;
                let is_unfinished = unfinished.contains(thing);
                is_unfinished.then(|| called(project, thing))
            });
        let mut parties: Vec<String> = whole.chain(written).collect();
        let mut seen = HashSet::new();
        parties.retain(|party| seen.insert(party.clone()));
        parties
    })
}

/// Whoever may do what `does` looks for, by the game as it loaded last, with what each says of it.
pub(crate) fn who_does<R: ReachDef + Clone, Said: PartialEq>(
    content: &Content,
    does: impl Fn(&R) -> Option<Said>,
) -> Vec<(OwnerRow, Doer, Said)> {
    let Some(scripts) = content.try_built::<Scripts>() else {
        return Vec::new();
    };
    let mut doers: Vec<_> = scripts
        .reaching::<R>()
        .into_iter()
        .filter_map(|reached| {
            let said = does(&reached.reach)?;
            Some((reached.row, doer(content, reached.row), said))
        })
        .collect();
    let order = |doer: &Doer| (doer.place.file.clone(), doer.place.pointer.clone());
    doers.sort_by_key(|(_, doer, _)| order(doer));
    doers.dedup_by(|(_, a, said), (_, b, known)| a == b && said == known);
    doers
}

fn doer(content: &Content, row: OwnerRow) -> Doer {
    let site = owner_site(content, row);
    let object = row.object.filter(|_| row.kind == OBJECT_RUNNER);
    let object = object.and_then(|_| {
        let (index, placed) = area::owned(content, row)?;
        match &placed.module {
            LaidModule::Object(object) => Some(object.display_name(index as u32)),
            _ => None,
        }
    });
    Doer {
        place: PagePlace {
            pointer: site.pointer(content),
            file: site.file,
        },
        object,
    }
}
