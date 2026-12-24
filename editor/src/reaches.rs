//! What scripts may do, as the editor reads it: every heading and line worked out from behaviour
//! asks here.

use engine::core::content::Content;
use engine::core::script::{OwnerRow, Reach, ReachDef, Scripts, owner_site};
use engine::systems::area::{self, OBJECT_RUNNER};
use engine::systems::item::ItemId;
use engine::systems::item::effects::{Drops, Gives, Takes};
use engine::systems::quest::{Accepts, Completes, Decides, Fails, Offers, QuestId, TurnsIn};

use crate::landing::PagePlace;

/// What a script may do to a quest.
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

/// What a script may do with an item.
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

/// Whose scripts do something: the thing they are written on, and what stands in it that runs
/// them, where they are an area's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Doer {
    /// Where they are written.
    pub place: PagePlace,
    /// What stands in the area and runs them.
    pub object: Option<String>,
}

/// Whoever may do what `does` looks for, by the game as it loaded last, with what each says of it.
pub(crate) fn who_does<R: ReachDef + Clone, Said>(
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
    doers.dedup_by(|(_, a, _), (_, b, _)| a == b);
    doers
}

fn doer(content: &Content, row: OwnerRow) -> Doer {
    let site = owner_site(content, row);
    let object = row.object.filter(|_| row.kind == OBJECT_RUNNER);
    let object = object.and_then(|index| {
        let (_, object) =
            area::objects(area::placed(content, row.id())).find(|(at, _)| *at == index)?;
        Some(object.display_name(index))
    });
    Doer {
        place: PagePlace {
            file: site.file,
            pointer: site.pointer,
        },
        object,
    }
}
