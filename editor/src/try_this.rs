//! *Try this*: a thing played with at once, as whoever *Play* plays as, made ready for it in
//! memory alone. No file is written: the character is handed to the game as any test character is.

use std::sync::Arc;

use engine::core::content::{Content, ContentFile, table_of};
use engine::core::math::Pos;
use engine::core::script::OwnerRow;
use engine::core::units::{Meters, StoreyPos};
use engine::systems::GameSettings;
use engine::systems::actor::ActorModel;
use engine::systems::area::{
    self, AreaDef, AreaId, LaidModule, OBJECT_RUNNER, Place, character_select,
};
use engine::systems::class::{ClassDef, ClassId};
use engine::systems::crafting::{Crafts, RecipeBookDef};
use engine::systems::equipment;
use engine::systems::item::{ITEM_RUNNER, ItemDef, ItemId, ItemStack};
use engine::systems::npc::{NPC_RUNNER, NpcDef, NpcId};
use engine::systems::player::test_character::{OnBar, StartsUnder, TestCharacterDef};
use engine::systems::quest::{Accepts, Offers, QuestDef};
use engine::systems::shop::{OpensShop, ShopDef};
use engine::systems::skill::{Rank, SkillDef, SkillId};
use engine::systems::status::{StatusEffectDef, StatusEffectId};
use ui::egui::Ui;
use ui::{controls, face};

use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::play;
use crate::reaches::{Doer, who_does};
use crate::shown::{self, ShownTry};
use crate::tabs::{EditorPage, page_in_front};
use crate::usages::ContentUsages;
use crate::views::{self, area::view_key};

/// The kinds that can be tried.
const KINDS: [&str; 9] = [
    ItemDef::TABLE,
    SkillDef::TABLE,
    StatusEffectDef::TABLE,
    ClassDef::TABLE,
    NpcDef::TABLE,
    QuestDef::TABLE,
    ShopDef::TABLE,
    RecipeBookDef::TABLE,
    AreaDef::TABLE,
];

/// Whoever plays, ready to try a thing: where they start is their own start without a place.
#[derive(Clone, Debug, PartialEq)]
pub struct Trying {
    pub character: TestCharacterDef,
    pub start: Option<Place>,
}

/// Why a thing can't be tried, as its page says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CantTry(pub &'static str);

const STANDS_NOWHERE: CantTry = CantTry("It stands nowhere yet");
const NOBODY_OFFERS: CantTry = CantTry("Nobody offers it yet");
const OFFERED_NOWHERE: CantTry = CantTry("Whoever offers it stands nowhere yet");
const NOTHING_TEACHES: CantTry = CantTry("Nothing teaches it yet");
const OUT_OF_REACH: CantTry = CantTry("No level of its class can learn it");
const GONE: CantTry = CantTry("The game doesn't have it yet");
const OWN_COPY: CantTry = CantTry("It is only ever entered as a party's own copy");
const NO_GROUND: CantTry = CantTry("It has no ground to stand on yet");
const NOT_HELD: CantTry = CantTry("Whoever you play as can't have it");

/// Whether the page of the thing at `path` was found to be one that can be tried, worked out once
/// for the game as it loaded last.
pub(crate) struct KnownTry {
    path: String,
    usages: Arc<ContentUsages>,
    played: Option<String>,
    refused: Option<CantTry>,
}

/// Why the thing at `path` can't be tried, by the game as it loaded last: nothing for one that can.
fn refused(editor: &mut Editor, path: &str) -> Option<CantTry> {
    let played = play::current_character(editor);
    let project = editor.project.as_ref()?;
    if let Some(known) = &editor.play.known_try
        && known.path == path
        && known.played == played
        && Arc::ptr_eq(&known.usages, &project.usages)
    {
        return known.refused.clone();
    }
    // A game that doesn't load has what stops it told as it is tried.
    let refused = project.content.as_ref().and_then(|content| {
        let path = project.loaded_as(path);
        let character = play::picked(content, played.as_deref()).ok()?;
        tried(content, &path, character).err()
    });
    editor.play.known_try = Some(KnownTry {
        path: path.to_owned(),
        usages: project.usages.clone(),
        played,
        refused: refused.clone(),
    });
    refused
}

fn is_tried(path: &str) -> bool {
    table_of(path).is_some_and(|table| KINDS.contains(&table))
}

/// Why the thing at `path` can't be tried, on the page of a kind that can.
pub(crate) fn why_not(editor: &mut Editor, ui: &mut Ui, path: &str) {
    if !is_tried(path) {
        return;
    }
    if let Some(CantTry(said)) = refused(editor, path) {
        ui.label(face::small_faint(said));
    }
}

/// The button that tries the thing at `path`, on the page of a kind that can.
pub(crate) fn button(editor: &mut Editor, ui: &mut Ui, path: &str) {
    if !is_tried(path) {
        return;
    }
    let refused = refused(editor, path);
    let in_front = page_in_front(editor).and_then(|page| page.file());
    let keyed = refused.is_none()
        && in_front.as_deref() == Some(path)
        && editor.dialogs.is_empty()
        && editor.views.area.hover.is_none();
    let cap = EditorKey::PlayHere.cap();
    let button = controls::keyed(ui, "Try this", keyed.then_some(&cap), refused.is_none());
    shown::thing(ui.ctx(), |thing| {
        thing.tries = Some(ShownTry {
            rect: button.rect,
            refused: refused.as_ref().map(|CantTry(said)| (*said).to_owned()),
        });
    });
    if button.clicked() {
        try_thing(editor, path);
    }
}

/// Tries what the pointer is over in an area's view, or else what the page in front is about.
pub(crate) fn act(editor: &mut Editor) {
    if editor.views.area.hover.is_some() {
        views::play_here(editor);
        return;
    }
    let page = page_in_front(editor).filter(|page| !page.is_default());
    let thing = page.as_ref().and_then(EditorPage::file);
    let tried = thing.filter(|path| is_tried(path));
    match tried {
        Some(path) => try_thing(editor, &path),
        None => editor.warn("There is nothing to try on this page"),
    }
}

fn try_thing(editor: &mut Editor, path: &str) {
    if let Some(CantTry(said)) = refused(editor, path) {
        let name = editor.name_of(path);
        editor.warn(format!("{name} can't be tried: {said}"));
        return;
    }
    match looked_at(editor, path) {
        Some(place) => play::try_near(editor, place),
        None => play::try_out(editor, path),
    }
}

/// What the camera over the area at `path` looks at: none for anything else.
fn looked_at(editor: &Editor, path: &str) -> Option<Place> {
    let camera = editor.views.area.views.get(&view_key(path))?.camera;
    let area = editor.loaded()?.by_path::<AreaDef>(path)?;
    Some(Place::ground(area, camera.target))
}

/// `character`, made ready in memory to try the thing at `path` of the game `content` holds.
pub fn tried(
    content: &Content,
    path: &str,
    character: TestCharacterDef,
) -> Result<Trying, CantTry> {
    let table = table_of(path).ok_or(GONE)?;
    let standing = |character| Trying {
        character,
        start: None,
    };
    let beside = |character, place: Place| {
        let start = Some(stand_beside(content, place).ok_or(NO_GROUND)?);
        Ok(Trying { character, start })
    };
    let trying = match table {
        ItemDef::TABLE => {
            let item = content.by_path::<ItemDef>(path).ok_or(GONE)?;
            standing(with_item(content, character, item)?)
        }
        SkillDef::TABLE => {
            let skill = content.by_path::<SkillDef>(path).ok_or(GONE)?;
            standing(with_skill(content, character, skill)?)
        }
        StatusEffectDef::TABLE => {
            let status = content.by_path::<StatusEffectDef>(path).ok_or(GONE)?;
            standing(under(character, status))
        }
        ClassDef::TABLE => {
            let class = content.by_path::<ClassDef>(path).ok_or(GONE)?;
            standing(TestCharacterDef::beginning(content, class))
        }
        NpcDef::TABLE => {
            let npc = content.by_path::<NpcDef>(path).ok_or(GONE)?;
            let place = home_of(content, npc).ok_or(STANDS_NOWHERE)?;
            beside(character, place)?
        }
        QuestDef::TABLE => {
            let quest = content.by_path::<QuestDef>(path).ok_or(GONE)?;
            let mut offers = who_does(content, |Offers(offered)| (*offered == quest).then_some(()));
            offers.extend(who_does(content, |Accepts(taken)| {
                (*taken == quest).then_some(())
            }));
            offered(content, character, &offers)?
        }
        ShopDef::TABLE => {
            let shop = content.by_path::<ShopDef>(path).ok_or(GONE)?;
            let opens = who_does(content, |OpensShop(opened)| (*opened == shop).then_some(()));
            offered(content, character, &opens)?
        }
        RecipeBookDef::TABLE => {
            let book = content.by_path::<RecipeBookDef>(path).ok_or(GONE)?;
            let opens = who_does(content, |Crafts(opened)| (*opened == book).then_some(()));
            offered(content, character, &opens)?
        }
        AreaDef::TABLE => {
            let area = content.by_path::<AreaDef>(path).ok_or(GONE)?;
            if !shared(content, area) {
                return Err(OWN_COPY);
            }
            let settings = content.built::<GameSettings>();
            let start = if settings.start.area == area {
                settings.start
            } else {
                let ground = area.get(content).size.bounds();
                stand_near(content, Place::ground(area, ground.center())).ok_or(NO_GROUND)?
            };
            Trying {
                character,
                start: Some(start),
            }
        }
        _ => return Err(GONE),
    };
    Ok(trying)
}

/// `character` with `item` on where it can wear it, first in the bag where it can't.
fn with_item(
    content: &Content,
    character: TestCharacterDef,
    item: ItemId,
) -> Result<TestCharacterDef, CantTry> {
    if let Some(wearing) = wearing(content, &character, item) {
        return Ok(wearing);
    }
    let mut carrying = character;
    carrying.bag.retain(|stack| stack.item != item);
    carry(content, &mut carrying, item);
    whole(content, carrying, |kept| {
        kept.bag.iter().any(|stack| stack.item == item)
    })
}

fn wearing(
    content: &Content,
    character: &TestCharacterDef,
    item: ItemId,
) -> Option<TestCharacterDef> {
    item.get(content).wear(content)?;
    let body = ActorModel::loaded(content, character.look(content).resolve(content).body)?;
    let mut order = character.worn(content).to_vec();
    if !order.contains(&item) {
        order.push(item);
    }
    let put = equipment::put_on(content, body, &order);
    let on: Vec<ItemId> = put.slots.into_values().collect();
    let mut wearing = character.clone();
    order.retain(|worn| on.contains(worn));
    wearing.wears = Some(order);
    for (displaced, _) in put.displaced {
        carry(content, &mut wearing, displaced);
    }
    let worn = |kept: &TestCharacterDef| kept.worn(content).contains(&item);
    whole(content, wearing, worn).ok()
}

/// Puts one `item` first in the bag, whose last stack goes where there is no room for it.
fn carry(content: &Content, character: &mut TestCharacterDef, item: ItemId) {
    character.bag.insert(0, ItemStack::new(item, 1));
    let slots = content.built::<GameSettings>().slots.bag as usize;
    character.bag.truncate(slots);
}

/// `character` without what the game refuses of it, while that leaves what it is to try.
fn whole(
    content: &Content,
    mut character: TestCharacterDef,
    has: impl Fn(&TestCharacterDef) -> bool,
) -> Result<TestCharacterDef, CantTry> {
    character.leave_out_refused(content).map_err(|_| NOT_HELD)?;
    if has(&character) {
        Ok(character)
    } else {
        Err(NOT_HELD)
    }
}

/// `character` with `skill` learned, by a tree or by what it wears or carries, and first on its
/// bar.
fn with_skill(
    content: &Content,
    character: TestCharacterDef,
    skill: SkillId,
) -> Result<TestCharacterDef, CantTry> {
    let teaches = |class: &ClassId| class.get(content).tree.node_of(skill).is_some();
    let own = character.class(content);
    let class = std::iter::once(own).chain(content.ids::<ClassDef>());
    if let Some(class) = class.into_iter().find(teaches) {
        let character = if class == own {
            character
        } else {
            TestCharacterDef::beginning(content, class)
        };
        let mut learned = learned(content, &character, skill, true)
            .or_else(|| learned(content, &character, skill, false))
            .ok_or(OUT_OF_REACH)?;
        first_on_bar(content, &mut learned, OnBar::Skill(skill));
        return whole(content, learned, |kept| kept.skills.contains_key(&skill));
    }
    let items = || content.ids::<ItemDef>();
    if let Some(item) = items().find(|item| item.get(content).grants(content).contains(&skill))
        && let Some(mut wearing) = wearing(content, &character, item)
    {
        first_on_bar(content, &mut wearing, OnBar::Skill(skill));
        return whole(content, wearing, |kept| kept.worn(content).contains(&item));
    }
    let casts = items().find(|item| item.get(content).casts == Some(skill));
    let item = casts.ok_or(NOTHING_TEACHES)?;
    let mut carrying = with_item(content, character, item)?;
    first_on_bar(content, &mut carrying, OnBar::Item(item));
    whole(content, carrying, |kept| {
        kept.bag.iter().any(|stack| stack.item == item)
    })
}

/// `character` with `skill` and all that must be learned before it, at the first level from its
/// own on that grants as much: with what it learned already, where it `keeps` that.
fn learned(
    content: &Content,
    character: &TestCharacterDef,
    skill: SkillId,
    keeps: bool,
) -> Option<TestCharacterDef> {
    let class = character.class(content).get(content);
    let mut learned = character.clone();
    if !keeps {
        learned.skills.clear();
    }
    let mut level = class.level_at(character.xp).max(1);
    let mut needed = vec![(skill, Rank::first())];
    while let Some((skill, rank)) = needed.pop() {
        let node = class.tree.node_of(skill)?;
        level = level.max(node.level.unwrap_or(1));
        let known = learned.skills.entry(skill).or_insert(Rank::NONE);
        let more = *known < rank;
        *known = (*known).max(rank);
        // What was looked at once at this rank asks for no more a second time, so a tree that
        // asks round in a ring comes to an end.
        if more {
            needed.extend(node.after.iter().map(|first| (first.skill, first.rank)));
        }
    }
    let ranks = learned.skills.iter();
    let cost: u32 = ranks
        .map(|(skill, rank)| skill.get(content).cost_to(*rank).0)
        .sum();
    let reached = class.xp.iter().skip(level.checked_sub(1)? as usize);
    let xp = reached
        .map(|reached| character.xp.max(*reached))
        .find(|xp| class.granted_points(*xp).0 >= cost)?;
    learned.xp = xp;
    let problems = learned.problems(content, false).into_errors();
    let refused = |pointer: &str| pointer.starts_with("/skills");
    (!problems.iter().any(|problem| refused(&problem.pointer))).then_some(learned)
}

fn first_on_bar(content: &Content, character: &mut TestCharacterDef, on: OnBar) {
    if let OnBar::Skill(skill) = on
        && skill.is_passive(content)
    {
        return;
    }
    character.bar.retain(|known| *known != on);
    character.bar.insert(0, on);
    let slots = content.built::<GameSettings>().slots.hotbar as usize;
    character.bar.truncate(slots);
}

fn under(mut character: TestCharacterDef, status: StatusEffectId) -> TestCharacterDef {
    character.statuses.retain(|held| held.status != status);
    character.statuses.push(StartsUnder {
        status,
        power: 1.0,
        left: None,
    });
    character
}

/// `character` beside the first of `offers` that stands in the world, or with the item in the bag
/// that offers it.
fn offered(
    content: &Content,
    character: TestCharacterDef,
    offers: &[(OwnerRow, Doer, ())],
) -> Result<Trying, CantTry> {
    if offers.is_empty() {
        return Err(NOBODY_OFFERS);
    }
    let stands = offers.iter().find_map(|(row, ..)| {
        let place = match (row.kind, row.object) {
            (NPC_RUNNER, _) => home_of(content, row.id())?,
            (OBJECT_RUNNER, Some(index)) => {
                let area: AreaId = row.id();
                let placed = area::placed(content, area).get(index as usize)?;
                Place::ground(area, placed.module.anchor()?)
            }
            _ => return None,
        };
        shared(content, place.area)
            .then(|| stand_beside(content, place))
            .flatten()
    });
    if let Some(start) = stands {
        return Ok(Trying {
            character,
            start: Some(start),
        });
    }
    let item = offers.iter().find(|(row, ..)| row.kind == ITEM_RUNNER);
    let item = item.map(|(row, ..)| row.id()).ok_or(OFFERED_NOWHERE)?;
    let mut carrying = character;
    carrying.bag.retain(|stack| stack.item != item);
    carry(content, &mut carrying, item);
    let has = |kept: &TestCharacterDef| kept.bag.iter().any(|stack| stack.item == item);
    Ok(Trying {
        character: whole(content, carrying, has)?,
        start: None,
    })
}

/// Whether players enter `area` as it stands, rather than as a copy of their own or not at all.
fn shared(content: &Content, area: AreaId) -> bool {
    area.get(content).private.is_none() && !character_select::is_select(content, area)
}

/// Where the `npc` that lives nearest the game's start lives: one with a home of its own before one
/// that roams an area.
fn home_of(content: &Content, npc: NpcId) -> Option<Place> {
    let start = content.built::<GameSettings>().start;
    let away = |place: &Place| {
        let here = (place.area == start.area).then(|| place.at.distance_to(start.at));
        here.unwrap_or(f64::INFINITY)
    };
    let areas = std::iter::once(start.area)
        .chain(content.ids::<AreaDef>().filter(|area| *area != start.area))
        .filter(|area| shared(content, *area));
    let lives: Vec<(AreaId, &LaidModule)> = areas
        .flat_map(|area| {
            let placed = area::placed(content, area).iter();
            placed.map(move |placed| (area, &placed.module))
        })
        .filter(|(_, module)| lives_in(module, npc))
        .collect();
    let homes = lives.iter().filter_map(|(area, module)| match module {
        LaidModule::Resident(resident) => Some(Place::on(*area, resident.stands())),
        module => Some(Place::ground(*area, module.anchor()?)),
    });
    homes
        .min_by(|a, b| away(a).total_cmp(&away(b)))
        .or_else(|| {
            let roams = lives
                .iter()
                .map(|(area, module)| roamed(content, *area, module));
            roams.min_by(|a, b| away(a).total_cmp(&away(b)))
        })
}

fn lives_in(module: &LaidModule, npc: NpcId) -> bool {
    match module {
        LaidModule::Resident(resident) => resident.npc == npc,
        LaidModule::Spawner(spawner) => spawner.npcs().any(|lives| lives == npc),
        LaidModule::Population(lives) => lives.population.npcs().any(|lives| lives == npc),
        _ => false,
    }
}

/// The nearest found of the ground that what `module` has living all over `area` lives on, looked
/// for outward from where the game starts, or from the middle of an area it doesn't start in:
/// there, where none is found.
fn roamed(content: &Content, area: AreaId, module: &LaidModule) -> Place {
    let start = content.built::<GameSettings>().start;
    let bounds = area.get(content).size.bounds();
    let from = if start.area == area {
        start
    } else {
        Place::ground(area, bounds.center())
    };
    let (LaidModule::Population(lives), Some(laid)) = (module, area::loaded(content, area)) else {
        return from;
    };
    let ground = lives.within.ground(bounds);
    let walk = laid.walk();
    let lived_on = |at: &Pos<Meters>| {
        bounds.contains(*at) && lives.population.suits(laid, &ground, *at) && walk.walkable(*at)
    };
    let found = LOOKS_ACROSS.iter().find_map(|&looks| {
        let apart = bounds.width().max(bounds.height()) / f64::from(looks);
        let sides = |ring: i32| {
            (-ring..=ring).flat_map(move |along| {
                [(along, -ring), (along, ring), (-ring, along), (ring, along)]
            })
        };
        (0..=looks)
            .flat_map(sides)
            .map(|(x, y)| {
                let (x, y) = (f64::from(x) * apart, f64::from(y) * apart);
                Pos::new(from.at.x + x, from.at.y + y)
            })
            .find(lived_on)
    });
    found.map_or(from, |at| Place::ground(area, at))
}

/// How many spots along the longer side of an area are looked at for the ground something roams:
/// fewer first, as ground lived on is mostly wide.
const LOOKS_ACROSS: [i32; 2] = [128, 512];

/// How far from what is tried its player stands at first, near enough to reach it.
const BESIDE: Meters = Meters(2.0);
const STEPS: u32 = 24;
const WAYS: u32 = 16;

/// Ground to stand on beside `place`, not on it.
pub(crate) fn stand_beside(content: &Content, place: Place) -> Option<Place> {
    round(place, 1).find(|place| stands(content, *place))
}

/// Ground to stand on at `place`, or the nearest to it.
pub(crate) fn stand_near(content: &Content, place: Place) -> Option<Place> {
    round(place, 0).find(|place| stands(content, *place))
}

fn stands(content: &Content, place: Place) -> bool {
    // What is wrong with a place is found with the nearest that is right, which costs a search.
    let walkable = area::loaded(content, place.area)
        .is_none_or(|laid| laid.walk_on(place.storey, false).walkable(place.at));
    walkable && area::check_place(content, place).is_ok()
}

/// The places round `place`, from the ring `first` steps out to the farthest looked at, each ring
/// after the one within it.
fn round(place: Place, first: u32) -> impl Iterator<Item = Place> {
    (first..=STEPS).flat_map(move |step| {
        let out = BESIDE.0 * f64::from(step);
        let ways = if step == 0 { 1 } else { WAYS };
        (0..ways).map(move |way| {
            let turn = std::f64::consts::TAU * f64::from(way) / f64::from(WAYS);
            let at = Pos::new(place.at.x + out * turn.sin(), place.at.y + out * turn.cos());
            Place::on(place.area, StoreyPos::new(at, place.storey))
        })
    })
}
