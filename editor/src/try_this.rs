//! *Try this*: a thing played with at once, as whoever *Play* plays as, made ready for it in
//! memory alone. No file is written: the character is handed to the game as any test character is.

use bevy::tasks::futures::check_ready;
use engine::core::content::{Content, ContentFile, table_of};
use engine::core::math::Pos;
use engine::core::script::{OwnerRow, Scripts};
use engine::core::units::{HourOfDay, Meters, StoreyPos};
use engine::core::work::{OffFrame, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::GameSettings;
use engine::systems::actor::ActorModel;
use engine::systems::area::sky::{Sky, SkyCondition};
use engine::systems::area::{
    self, AreaDef, AreaId, LaidModule, OBJECT_RUNNER, Place, character_select,
};
use engine::systems::class::{ClassDef, ClassId};
use engine::systems::crafting::{Crafts, RecipeBookDef};
use engine::systems::equipment;
use engine::systems::item::{ITEM_RUNNER, ItemDef, ItemId, ItemStack};
use engine::systems::npc::{self, NPC_RUNNER, NpcDef, NpcId};
use engine::systems::player::test_character::{OnBar, StartsUnder, TestCharacterDef};
use engine::systems::population::{SpawnShare, Spawns};
use engine::systems::quest::{Accepts, Offers, QuestDef};
use engine::systems::shop::{OpensShop, ShopDef};
use engine::systems::skill::{Rank, SkillDef, SkillId};
use engine::systems::status::{StatusEffectDef, StatusEffectId};
use ui::egui::Ui;
use ui::{controls, face};

use crate::app::Editor;
use crate::does;
use crate::expression::Itself;
use crate::keymap::EditorKey;
use crate::messages::MessageAction;
use crate::play;
use crate::project::Project;
use crate::reaches::{Doer, who_does};
use crate::shown::{self, ShownTry};
use crate::tabs::{EditorPage, page_in_front};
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

/// Whoever plays, ready to try a thing: where they start is their own start without a place, and
/// the day begins as the game's does without an hour.
#[derive(Clone, Debug, PartialEq)]
pub struct Trying {
    pub character: TestCharacterDef,
    pub start: Option<Place>,
    pub hour: Option<HourOfDay>,
}

/// Why a thing can't be tried, as its page says it.
#[derive(Clone, Debug, PartialEq)]
pub enum CantTry {
    Because(&'static str),
    /// Who is to be met is away at every time of day.
    Away {
        who: &'static str,
    },
    /// Who is to be met is out only under a sky no hour of a calm day brings.
    Awaits {
        who: &'static str,
        when: SkyCondition,
    },
}

impl CantTry {
    pub(crate) fn said(&self, project: &Project) -> String {
        match self {
            CantTry::Because(said) => (*said).to_owned(),
            CantTry::Away { who } => format!("{who} is away at every time of day"),
            CantTry::Awaits { who, when } => {
                let written = project.reader().to_json(when).ok();
                let typed =
                    written.and_then(|written| does::typed_as(project, &written, Itself::Unsaid));
                let when = typed.unwrap_or_else(|| "a sky that doesn't read".to_owned());
                format!("{who} waits for {when}")
            }
        }
    }
}

const STANDS_NOWHERE: CantTry = CantTry::Because("It stands nowhere yet");
const NOBODY_OFFERS: CantTry = CantTry::Because("Nobody offers it yet");
const OFFERED_NOWHERE: CantTry = CantTry::Because("Whoever offers it stands nowhere yet");
const NOTHING_TEACHES: CantTry = CantTry::Because("Nothing teaches it yet");
const OUT_OF_REACH: CantTry = CantTry::Because("No level of its class can learn it");
const GONE: CantTry = CantTry::Because("The game doesn't have it yet");
const OWN_COPY: CantTry = CantTry::Because("It is only ever entered as a party's own copy");
const SELECT: CantTry =
    CantTry::Because("Players see it behind character select and never enter it");
const NO_GROUND: CantTry = CantTry::Because("It has no ground to stand on yet");
const NOT_HELD: CantTry = CantTry::Because("The character played as can't have it");

/// Whether the page of the thing at `path` was found to be one that can be tried, worked out once
/// for the game in hand.
pub(crate) struct KnownTry {
    path: String,
    of: Content,
    played: Option<String>,
    /// As it was last found: by the game before while this one is asked.
    refused: Option<String>,
    asking: Option<WorkTask<Option<CantTry>>>,
}

static ASKING: WorkKind = WorkKind::new("Asking what can be tried", WorkStep::Refining);

/// Why the thing at `path` can't be tried, by the game in hand: nothing for one that can.
fn refused(editor: &mut Editor, path: &str) -> Option<String> {
    let played = play::current_character(editor);
    let project = editor.project.as_ref()?;
    let content = project.content.as_ref()?;
    let known = &mut editor.play.known_try;
    let asked = known
        .as_ref()
        .is_some_and(|known| known.path == path && known.played == played && known.of.is(content));
    if !asked {
        let (of, asks, who) = (content.clone(), path.to_owned(), played.clone());
        let asking = off_frame(move |off| {
            let character = play::picked(&of, who.as_deref()).ok()?;
            // A thing the last load came without is no reason: to play waits for a load that has it.
            tried(&of, off, &asks, character)
                .err()
                .filter(|why| *why != GONE)
        });
        *known = Some(KnownTry {
            path: path.to_owned(),
            of: content.clone(),
            played,
            refused: (known.take().filter(|known| known.path == path))
                .and_then(|known| known.refused),
            asking: Some(editor.work.spawn(&ASKING, asking)),
        });
    }
    let known = known.as_mut()?;
    if let Some(task) = &mut known.asking
        && let Some(refused) = check_ready(task)
    {
        known.refused = refused.map(|why| why.said(project));
        known.asking = None;
    }
    known.refused.clone()
}

/// [`refused`] as a page shows it, drawn again until the answer is in.
fn refused_on_page(editor: &mut Editor, ui: &Ui, path: &str) -> Option<String> {
    let refused = refused(editor, path);
    let known = editor.play.known_try.as_ref();
    if known.is_some_and(|known| known.asking.is_some()) {
        ui.ctx().request_repaint();
    }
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
    if let Some(said) = refused_on_page(editor, ui, path) {
        ui.label(face::small_faint(said));
    }
}

/// The button that tries the thing at `path`, on the page of a kind that can.
pub(crate) fn button(editor: &mut Editor, ui: &mut Ui, path: &str) {
    if !is_tried(path) {
        return;
    }
    let refused =
        (play::refused(editor).map(str::to_owned)).or_else(|| refused_on_page(editor, ui, path));
    let in_front = page_in_front(editor).and_then(|page| page.file());
    let keyed = refused.is_none()
        && in_front.as_deref() == Some(path)
        && editor.dialogs.is_empty()
        && editor.views.area.hover.is_none();
    let cap = EditorKey::PlayHere.cap();
    let button = play::plays(editor, ui, |ui| {
        controls::keyed(ui, "Try this", keyed.then_some(&cap), refused.is_none())
    });
    shown::thing(ui.ctx(), |thing| {
        thing.tries = Some(ShownTry {
            rect: button.rect,
            refused: refused.clone(),
        });
    });
    if button.clicked() {
        try_thing(editor, path);
    }
}

/// Tries what the pointer is over in an area's view, or else what the page in front is about.
pub(crate) fn act(editor: &mut Editor) {
    if let Some(why) = play::refused(editor) {
        editor.warn_with(why, vec![MessageAction::ShowProblems]);
        return;
    }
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
    if let Some(said) = refused(editor, path) {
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
    off: &OffFrame,
    path: &str,
    character: TestCharacterDef,
) -> Result<Trying, CantTry> {
    let table = table_of(path).ok_or(GONE)?;
    let standing = |character| Trying {
        character,
        start: None,
        hour: None,
    };
    let trying = match table {
        ItemDef::TABLE => {
            let item = content.by_path::<ItemDef>(path).ok_or(GONE)?;
            let ready = with_item(content, off, character, item)?;
            let of_combat = item.get(content);
            if of_combat.wear(content).is_some() || of_combat.uses_skill.is_some() {
                by_monsters(content, off, ready)
            } else {
                standing(ready)
            }
        }
        SkillDef::TABLE => {
            let skill = content.by_path::<SkillDef>(path).ok_or(GONE)?;
            by_monsters(content, off, with_skill(content, off, character, skill)?)
        }
        StatusEffectDef::TABLE => {
            let status = content.by_path::<StatusEffectDef>(path).ok_or(GONE)?;
            by_monsters(content, off, under(character, status))
        }
        ClassDef::TABLE => {
            let class = content.by_path::<ClassDef>(path).ok_or(GONE)?;
            standing(TestCharacterDef::beginning(content, class))
        }
        NpcDef::TABLE => {
            let npc = content.by_path::<NpcDef>(path).ok_or(GONE)?;
            if lives_of(content, npc).is_empty() {
                return Err(STANDS_NOWHERE);
            }
            let (place, hour) = met(content, |when| home_of(content, off, npc, when))
                .ok_or_else(|| never_met(content, npc, "It"))?;
            Trying {
                character,
                start: Some(stand_beside(content, off, place).ok_or(NO_GROUND)?),
                hour,
            }
        }
        QuestDef::TABLE => {
            let quest = content.by_path::<QuestDef>(path).ok_or(GONE)?;
            let mut offers = who_does(content, |Offers(offered)| (*offered == quest).then_some(()));
            offers.extend(who_does(content, |Accepts(taken)| {
                (*taken == quest).then_some(())
            }));
            offered(content, off, character, &offers)?
        }
        ShopDef::TABLE => {
            let shop = content.by_path::<ShopDef>(path).ok_or(GONE)?;
            let opens = who_does(content, |OpensShop(opened)| (*opened == shop).then_some(()));
            offered(content, off, character, &opens)?
        }
        RecipeBookDef::TABLE => {
            let book = content.by_path::<RecipeBookDef>(path).ok_or(GONE)?;
            let opens = who_does(content, |Crafts(opened)| (*opened == book).then_some(()));
            offered(content, off, character, &opens)?
        }
        AreaDef::TABLE => {
            let area = content.by_path::<AreaDef>(path).ok_or(GONE)?;
            let settings = content.built::<GameSettings>();
            if settings.interface.character_select_area == Some(area) {
                return Err(SELECT);
            }
            if !shared(content, area) {
                return Err(OWN_COPY);
            }
            let start = if settings.start.area == area {
                settings.start
            } else {
                let ground = area.get(content).size.bounds();
                stand_near(content, off, Place::ground(area, ground.center())).ok_or(NO_GROUND)?
            };
            Trying {
                character,
                start: Some(start),
                hour: None,
            }
        }
        _ => return Err(GONE),
    };
    Ok(trying)
}

/// What a play that tries something says of its day, where that begins at another hour than the
/// game's own.
pub(crate) fn said_of_hour(content: &Content, trying: &Trying) -> Option<String> {
    let daylight = content.built::<GameSettings>().daylight.as_ref()?;
    let away = &daylight.time_at(daylight.start)?.name.0;
    let begins = &daylight.time_at(trying.hour?)?.name.0;
    Some(format!(
        "Nobody to meet at {away}, so the day begins at {begins}"
    ))
}

/// `character` with `item` on where it can wear it, first in the bag where it can't.
fn with_item(
    content: &Content,
    off: &OffFrame,
    character: TestCharacterDef,
    item: ItemId,
) -> Result<TestCharacterDef, CantTry> {
    if let Some(wearing) = wearing(content, off, &character, item) {
        return Ok(wearing);
    }
    let mut carrying = character;
    carrying.bag.retain(|stack| stack.item != item);
    carry(content, &mut carrying, item);
    whole(content, off, carrying, |kept| {
        kept.bag.iter().any(|stack| stack.item == item)
    })
}

fn wearing(
    content: &Content,
    off: &OffFrame,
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
    whole(content, off, wearing, worn).ok()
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
    off: &OffFrame,
    mut character: TestCharacterDef,
    has: impl Fn(&TestCharacterDef) -> bool,
) -> Result<TestCharacterDef, CantTry> {
    character
        .leave_out_refused(content, off)
        .map_err(|_| NOT_HELD)?;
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
    off: &OffFrame,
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
        return whole(content, off, learned, |kept| {
            kept.skills.contains_key(&skill)
        });
    }
    let items = || content.ids::<ItemDef>();
    if let Some(item) = items().find(|item| item.get(content).grants(content).contains(&skill))
        && let Some(mut wearing) = wearing(content, off, &character, item)
    {
        first_on_bar(content, &mut wearing, OnBar::Skill(skill));
        return whole(content, off, wearing, |kept| {
            kept.worn(content).contains(&item)
        });
    }
    let using = items().find(|item| item.get(content).uses_skill == Some(skill));
    let item = using.ok_or(NOTHING_TEACHES)?;
    let mut carrying = with_item(content, off, character, item)?;
    first_on_bar(content, &mut carrying, OnBar::Item(item));
    whole(content, off, carrying, |kept| {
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
        level = level.max(node.level().unwrap_or(1));
        let known = learned.skills.entry(skill).or_insert(Rank::NONE);
        let more = *known < rank;
        *known = (*known).max(rank);
        // What was looked at once at this rank asks for no more a second time, so a tree that
        // asks round in a ring comes to an end.
        if more {
            needed.extend(node.first().map(|first| (first.skill, first.rank)));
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
    let problems = learned.problems(content, None).into_errors();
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
    off: &OffFrame,
    character: TestCharacterDef,
    offers: &[(OwnerRow, Doer, ())],
) -> Result<Trying, CantTry> {
    if offers.is_empty() {
        return Err(NOBODY_OFFERS);
    }
    let stands = |when: When| {
        offers.iter().find_map(|(row, ..)| {
            let place = match (row.kind, row.object) {
                (NPC_RUNNER, _) => home_of(content, off, row.id(), when)?,
                (OBJECT_RUNNER, Some(_)) => {
                    let (_, placed) = area::owned(content, *row)?;
                    Place::ground(row.id(), placed.module.anchor()?)
                }
                _ => return None,
            };
            shared(content, place.area)
                .then(|| stand_beside(content, off, place))
                .flatten()
        })
    };
    if let Some((start, hour)) = met(content, stands) {
        return Ok(Trying {
            character,
            start: Some(start),
            hour,
        });
    }
    let item = offers.iter().find(|(row, ..)| row.kind == ITEM_RUNNER);
    let item = item.map(|(row, ..)| row.id()).ok_or_else(|| {
        let npcs = offers.iter().filter(|(row, ..)| row.kind == NPC_RUNNER);
        let mut npcs = npcs.map(|(row, ..)| row.id());
        let lives = npcs.find(|npc| !lives_of(content, *npc).is_empty());
        lives.map_or(OFFERED_NOWHERE, |npc| {
            never_met(content, npc, "Whoever offers it")
        })
    })?;
    let mut carrying = character;
    carrying.bag.retain(|stack| stack.item != item);
    carry(content, &mut carrying, item);
    let has = |kept: &TestCharacterDef| kept.bag.iter().any(|stack| stack.item == item);
    Ok(Trying {
        character: whole(content, off, carrying, has)?,
        start: None,
        hour: None,
    })
}

fn by_monsters(content: &Content, off: &OffFrame, character: TestCharacterDef) -> Trying {
    let scripts = content
        .has_built::<Scripts>()
        .then(|| content.built::<Scripts>());
    let is_monster =
        move |npc: NpcId| scripts.is_some_and(|scripts| npc::can_be_fought(scripts, npc));
    let start = content.built::<GameSettings>().start.area;
    let monsters: Vec<(AreaId, &LaidModule, NpcId)> = lived_in(content, start)
        .flat_map(|(area, module)| {
            let lives = living_in(module).filter(move |npc| is_monster(*npc));
            lives.map(move |npc| (area, module, npc))
        })
        .collect();
    let beside = |when| {
        let out = monsters.iter();
        let out = out.filter(|(_, module, npc)| is_out(content, *npc, module, when));
        let homes: Vec<_> = out.map(|(area, module, _)| (*area, *module)).collect();
        stand_beside(content, off, nearest_home(content, off, &homes)?)
    };
    let (start, hour) = met(content, beside).unzip();
    Trying {
        character,
        start,
        hour: hour.flatten(),
    }
}

/// Whether players enter `area` as it stands, rather than as a copy of their own or not at all.
fn shared(content: &Content, area: AreaId) -> bool {
    area.get(content).private.is_none() && !character_select::is_select(content, area)
}

/// A time something may be met at: an hour of the day, where the game has one, and how much of what
/// follows the sky must be out by then.
#[derive(Clone, Copy)]
struct When {
    hour: Option<HourOfDay>,
    out: f32,
}

/// What `at` finds as the game starts, or else as the first of the day's times after that has come
/// at which it finds any, and the hour the day begins at for that where it isn't the game's own.
/// What is mostly out at one of them goes before what is hardly out at an earlier one.
fn met<T>(content: &Content, at: impl Fn(When) -> Option<T>) -> Option<(T, Option<HourOfDay>)> {
    let daylight = content.built::<GameSettings>().daylight.as_ref();
    let start = daylight.map(|day| day.start);
    let mut later: Vec<HourOfDay> = daylight
        .iter()
        .flat_map(|day| &day.times)
        .map(|time| HourOfDay::wrapped(time.from.0 + time.eases.0 / 2.0))
        .collect();
    if let Some(start) = start {
        later.sort_by(|a, b| a.since(start).0.total_cmp(&b.since(start).0));
    }
    [0.5, 0.0].into_iter().find_map(|out| {
        let begins = at(When { hour: start, out }).map(|found| (found, None));
        begins.or_else(|| {
            later.iter().find_map(|hour| {
                let hour = Some(*hour);
                Some((at(When { hour, out })?, hour))
            })
        })
    })
}

/// Where the `npc` that lives nearest the game's start of those out at `when` lives: one with a home
/// of its own before one that roams an area.
fn home_of(content: &Content, off: &OffFrame, npc: NpcId, when: When) -> Option<Place> {
    let mut lives = lives_of(content, npc);
    lives.retain(|(_, module)| is_out(content, npc, module, when));
    nearest_home(content, off, &lives)
}

fn nearest_home(
    content: &Content,
    off: &OffFrame,
    lives: &[(AreaId, &LaidModule)],
) -> Option<Place> {
    let start = content.built::<GameSettings>().start;
    let away = |place: &Place| {
        let here = (place.area == start.area).then(|| place.at.distance_to(start.at));
        here.unwrap_or(f64::INFINITY)
    };
    let homes = lives.iter().filter_map(|(area, module)| match module {
        LaidModule::Resident(resident) => Some(Place::on(*area, resident.stands())),
        module => Some(Place::ground(*area, module.anchor()?)),
    });
    homes
        .min_by(|a, b| away(a).total_cmp(&away(b)))
        .or_else(|| {
            let roams = lives
                .iter()
                .map(|(area, module)| roamed(content, off, *area, module));
            roams.min_by(|a, b| away(a).total_cmp(&away(b)))
        })
}

/// Everywhere the `npc` lives where players come, in the area the game starts in first.
fn lives_of(content: &Content, npc: NpcId) -> Vec<(AreaId, &LaidModule)> {
    let start = content.built::<GameSettings>().start.area;
    lived_in(content, start)
        .filter(|(_, module)| living_in(module).any(|lives| lives == npc))
        .collect()
}

fn lived_in(content: &Content, start: AreaId) -> impl Iterator<Item = (AreaId, &LaidModule)> {
    let areas = std::iter::once(start)
        .chain(content.ids::<AreaDef>().filter(move |area| *area != start))
        .filter(|area| shared(content, *area));
    areas.flat_map(|area| {
        let placed = area::laid(content, area).iter();
        placed.map(move |placed| (area, &placed.module))
    })
}

fn living_in(module: &LaidModule) -> impl Iterator<Item = NpcId> {
    let resident = match module {
        LaidModule::Resident(resident) => Some(resident.npc),
        _ => None,
    };
    let kept = shares_in(module).filter_map(|share| match share.what {
        Spawns::Npc { npc } => Some(npc),
        _ => None,
    });
    resident.into_iter().chain(kept)
}

/// The shares the `npc` has of what `module` keeps on its ground.
fn shares_of(module: &LaidModule, npc: NpcId) -> impl Iterator<Item = &SpawnShare> {
    shares_in(module)
        .filter(move |share| matches!(share.what, Spawns::Npc { npc: lives } if lives == npc))
}

fn shares_in(module: &LaidModule) -> impl Iterator<Item = &SpawnShare> {
    let shares: Vec<&SpawnShare> = match module {
        LaidModule::Spawner(spawner) => spawner.shares().collect(),
        LaidModule::Population(lives) => lives.population.spawns.iter().collect(),
        _ => Vec::new(),
    };
    shares.into_iter()
}

/// Whether the `npc` that lives in `module` is there at `when`, under a calm sky.
fn is_out(content: &Content, npc: NpcId, module: &LaidModule, when: When) -> bool {
    !is_away(content, npc, when)
        && (matches!(module, LaidModule::Resident(_))
            || shares_of(module, npc).any(|share| holds(content, share, when)))
}

fn is_away(content: &Content, npc: NpcId, when: When) -> bool {
    let daylight = content.built::<GameSettings>().daylight.as_ref();
    let time = daylight
        .zip(when.hour)
        .and_then(|(day, hour)| day.time_at(hour));
    time.is_some_and(|time| npc.get(content).away_during(&time.name).is_some())
}

/// Whether the sky has `share` out at `when`, while it is calm.
fn holds(content: &Content, share: &SpawnShare, when: When) -> bool {
    let sky = Sky {
        hour: when.hour,
        ..Sky::default()
    };
    share.when.as_ref().is_none_or(|follows| {
        let out = follows.through(content, [sky]);
        out.is_ok_and(|out| out.iter().any(|out| *out > when.out))
    })
}

/// Why the `npc`, which lives somewhere, is met at no hour, told of `who` it is.
fn never_met(content: &Content, npc: NpcId, who: &'static str) -> CantTry {
    let lives = lives_of(content, npc);
    let shares: Vec<&SpawnShare> = lives
        .iter()
        .flat_map(|(_, module)| shares_of(module, npc))
        .collect();
    let ever = |share: &&SpawnShare| {
        met(content, |when| holds(content, share, when).then_some(())).is_some()
    };
    let awaited = (!shares.iter().any(ever))
        .then(|| shares.iter().find_map(|share| share.when.clone()))
        .flatten();
    match awaited {
        Some(when) => CantTry::Awaits { who, when },
        None => CantTry::Away { who },
    }
}

/// The nearest found of the ground that what `module` has living all over `area` lives on, looked
/// for outward from where the game starts, or from the middle of an area it doesn't start in:
/// there, where none is found.
fn roamed(content: &Content, off: &OffFrame, area: AreaId, module: &LaidModule) -> Place {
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
    let ground = lives.within.ground(|| bounds);
    let on = laid.whole(off);
    let walk = on.walk();
    let lived_on = |at: &Pos<Meters>| {
        bounds.contains(*at) && lives.population.suits(&on, &ground, *at) && walk.walkable(*at)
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
pub(crate) fn stand_beside(content: &Content, off: &OffFrame, place: Place) -> Option<Place> {
    round(place, 1).find(|place| stands(content, off, *place))
}

/// Ground to stand on at `place`, or the nearest to it.
pub(crate) fn stand_near(content: &Content, off: &OffFrame, place: Place) -> Option<Place> {
    round(place, 0).find(|place| stands(content, off, *place))
}

fn stands(content: &Content, off: &OffFrame, place: Place) -> bool {
    // What is wrong with a place is found with the nearest that is right, which costs a search.
    let walkable = area::loaded(content, place.area).is_none_or(|laid| {
        laid.whole(off)
            .walk_on(place.storey, false)
            .walkable(place.at)
    });
    walkable && area::check_place(content, place, Some(off)).is_ok()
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
