pub mod absence;
pub mod body;
pub mod steps;
pub mod summon;

pub use absence::{AbsenceSign, AbsenceSpan, AbsenceSpanAt};
pub use summon::{Despawn, SetAttitude, SpawnNear, SpawnNpcs, Summoned, dismiss, summon};

use crate::core::script::EventDef;
use crate::core::script::RunnerSpec;
use crate::core::script::Stands;
use crate::core::script::Vocabulary;
use crate::core::script::behaviour::behaving;
use crate::systems::area::AREA_RUNNER;
use crate::systems::area::Started;
use crate::systems::area::object::Who;
use crate::systems::area::script::area_owner;
use crate::systems::npc::summon::TurnsHostile;
use bevy_app::App;
use bevy_ecs::lifecycle::HookContext;
use bevy_ecs::message::{MessageCursor, Messages};
use bevy_ecs::prelude::*;
use bevy_ecs::query::QueryState;
use bevy_ecs::world::DeferredWorld;
use bevy_platform::collections::HashMap;
use bevy_replication::Replicated;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;
use ui::words;

use crate::core::babble::Voice;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, GameText, Loading, NameForms, NamedContent,
    RowCheck, SchemaMark, serial, written_id,
};
use crate::core::math::Rect;
use crate::core::script::condition::CompiledCondition;
use crate::core::script::{
    BehavingRow, Behaviour, EventKind, Facts, Instances, Owner, OwnerRow, RunnerKind, Scripts,
    YesNoFormula,
};
use crate::core::tick::Planner;
use crate::core::time;
use crate::core::units::StoreyPos;
use crate::core::units::{MeterPos, Meters, MetersPerSec, PlaybackRate, Radians, Seconds};
use crate::systems::actor::held::{self, Held};
use crate::systems::actor::{self, Action, Actor, ActorModel, Appearance, BodySize, LookDef, Pose};
use crate::systems::area::sky::SkyOver;
use crate::systems::area::{self, Area, AreaId, AreaReads, AreaTag, ReachEnd, Resident};
use crate::systems::combat::{self, Attitude, Dead, Died};
use crate::systems::identity::{GlobalId, Names};
use crate::systems::interact::Interactive;
use crate::systems::item::{DropRow, ItemId, Wear};
use crate::systems::movement::{self, Position, Spot};
use crate::systems::reach;
use crate::systems::reward::Reward;
use crate::systems::roster::{Among, Listed, TickRoster};
use crate::systems::skill::steps::{PreferredSkill, PreferredSkills};
use crate::systems::skill::{self, Rank, SkillId, UsesSkill};
use crate::systems::stat::Stats;
use crate::systems::status::{AspectSource, traits};
use crate::systems::visibility::{self, Presence};
use crate::systems::{GameSettings, messages};
use crate::systems::{dialogue, stat};

pub type NpcId = ContentId<NpcDef>;

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate_once::<Npc>();
}

/// The ranks an npc holds its skills at lie within those skills' ranks, a passive one takes no
/// condition, what it holds its hands can show, and its absences leave signs that can be read.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let scripts = content.built::<Scripts>().clone();
    for (id, def) in loading.rows::<NpcDef>(&content) {
        let mut check = RowCheck::default();
        for (index, listed) in def.skills.iter().enumerate() {
            skill::check_rank(
                &mut check,
                format!("/skills/{index}/rank"),
                &content,
                listed.skill,
                listed.rank,
            );
        }
        def.look.check(&content, "/look", &mut check);
        if let Some(size) = def.size.filter(|size| size.0 <= 0.0) {
            check.error("/size", "out of range", size.0, "a size above 0");
        }
        check_held(&content, loading, id, def, &mut check);
        absence::check(
            &def.away,
            content.try_built::<GameSettings>(),
            Interactive::of(&content, scripts.of(OwnerRow::of_row(id))).is_some(),
            &mut check,
        );
        let used: Vec<SkillId> = scripts
            .may_do(OwnerRow::of_row(id))
            .reaching::<UsesSkill>()
            .map(|uses| uses.0)
            .collect();
        let fights_with = def.basic_attack(&content);
        let mut unused = Vec::new();
        for (index, listed) in def.skills.iter().enumerate() {
            let passive = listed.skill.is_passive(&content);
            if passive && listed.when.is_some() {
                check.error(
                    format!("/skills/{index}/when"),
                    "condition on a passive skill",
                    listed.skill.name(&content),
                    "none: a passive skill is always on",
                );
            }
            if !passive && Some(listed.skill) != fights_with && !used.contains(&listed.skill) {
                unused.push(listed.skill.path(&content));
            }
        }
        loading.row_errors(id, check);
        if !unused.is_empty() {
            let problem = ContentProblem::new(
                "skills nothing uses",
                unused.join(", "),
                "a step that uses its skills, or one for each of them",
            );
            loading.row_warning(id, "/skills", problem);
        }
    }
}

/// What an npc holds is what hands show, all of it shown together as equipping would place it; a
/// list the body cannot show at all loads, and says so.
fn check_held(
    content: &Content,
    loading: &mut Loading,
    id: NpcId,
    def: &NpcDef,
    check: &mut RowCheck,
) {
    for (index, &item) in def.held.iter().enumerate() {
        if item
            .get(content)
            .wear(content)
            .and_then(Wear::grasp)
            .is_none()
        {
            check.error(
                format!("/held/{index}"),
                "not held",
                format!(
                    "{} is given {}, which no hand holds",
                    def.name,
                    item.get(content).shown_name()
                ),
                "items a hand holds, each naming its stance",
            );
        }
    }
    let body = def.look.laid(content).map(|look| look.body);
    let Some(model) = body.and_then(|body| ActorModel::loaded(content, body)) else {
        return;
    };
    let hands = model.hands().len();
    if hands == 0 {
        for (index, &item) in def.held.iter().enumerate() {
            loading.row_warning(
                id,
                &format!("/held/{index}"),
                ContentProblem::new(
                    "never shown",
                    format!(
                        "{} is given {}, but has no hands to show it in",
                        def.name,
                        item.get(content).shown_name(),
                    ),
                    "a body with hands, for the item to show",
                ),
            );
        }
        return;
    }
    let left_out = held::listed(content, hands, &def.held).returned;
    if !left_out.is_empty() {
        let mut shown = def.held.clone();
        for gone in &left_out {
            if let Some(at) = shown.iter().position(|item| item == gone) {
                shown.remove(at);
            }
        }
        let names = |items: &[ItemId]| {
            let names = items.iter().map(|item| item.get(content).shown_name());
            words::join_and(&names.map(str::to_owned).collect::<Vec<_>>())
        };
        check.error(
            "/held",
            "hands full",
            format!(
                "{} has no hand left for {} beside {}",
                def.name,
                names(&left_out),
                names(&shown),
            ),
            format!("no more than its {hands} hands hold at once"),
        );
    }
}

/// What a goal of defeating `npc` reads as.
pub fn defeat_label(content: &Content, npc: NpcId) -> String {
    messages::of(content).quest.defeat(&npc.get(content).name)
}

pub fn can_be_fought(scripts: &Scripts, npc: NpcId) -> bool {
    scripts
        .may_do(OwnerRow::of_row(npc))
        .reaching::<TurnsHostile>()
        .next()
        .is_some()
}

#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Npc {
    pub def: NpcId,
}

/// An npc with a voice. Whoever draws first from the world's chance in a tick follows from what each
/// thing is made of, so a seeded world plays out alike only while this keeps those who speak apart.
#[derive(Component, Clone, Copy, Debug)]
pub struct Voiced;

/// The npcs spawned together, named from their world's pool so no two packs of an area are alike.
/// The world's [`Packs`] follows it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[component(immutable, on_insert = file_pack, on_remove = unfile_pack)]
pub struct Pack(pub GlobalId);

/// Every npc with a pack, by its pack.
#[derive(Resource, Default)]
pub struct Packs(HashMap<Pack, Vec<Entity>>);

impl Packs {
    pub fn members(&self, pack: Pack) -> &[Entity] {
        self.0.get(&pack).map_or(&[], Vec::as_slice)
    }
}

fn file_pack(mut world: DeferredWorld, context: HookContext) {
    let pack = *world
        .get::<Pack>(context.entity)
        .expect("the component being inserted");
    packs(&mut world)
        .0
        .entry(pack)
        .or_default()
        .push(context.entity);
}

fn unfile_pack(mut world: DeferredWorld, context: HookContext) {
    let pack = *world
        .get::<Pack>(context.entity)
        .expect("the component being removed");
    let mut packs = packs(&mut world);
    let Some(members) = packs.0.get_mut(&pack) else {
        return;
    };
    members.retain(|&member| member != context.entity);
    if members.is_empty() {
        packs.0.remove(&pack);
    }
}

fn packs<'w>(world: &'w mut DeferredWorld) -> Mut<'w, Packs> {
    world
        .get_resource_mut::<Packs>()
        .expect("a world spawning npcs holds its packs")
}

#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Home(pub StoreyPos);

#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Roams(pub Rect<Meters>);

#[derive(Component, Default)]
pub struct Near(Vec<Approached>);

/// Someone near a watcher, and whether they were going through the air.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Approached {
    who: Entity,
    aloft: bool,
}

behaving! {
lasts "While alive";
/// A creature or a person: its strength, its look, what it does and what it drops.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpcDef {
    /// What players read over it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// Its body and what it wears.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub look: LookDef,
    /// How many times its body's own size it stands: 1 is as the model was made.
    #[schemars(transform = SchemaMark::Blank.with("the look's"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<BodySize>,
    /// Its numbers. Health and mana are what it starts with, full when left out.
    #[schemars(title = "Strength")]
    pub stats: Stats,
    /// The basic attack is repeated. Of the others, it uses the first one it can.
    ///
    /// The first that is marked as a basic attack is the one it fights with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<NpcSkill>,
    /// Shown in its hands, each placed in turn as equipping places it. Looks alone: no skill,
    /// stat or drop comes of it.
    #[schemars(title = "In its hands")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<ItemId>,
    /// When its name is shown, and what with it.
    #[schemars(transform = SchemaMark::Blank.with("no plate"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nameplate: Option<Nameplate>,
    /// Whether it takes ladders, ropes and vines. It walks up steps either way.
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(true))]
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub climbs: bool,
    /// How it sounds as it speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("silent"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub voice: Option<Voice>,
    /// For whoever is credited with its fall.
    #[schemars(title = "Experience")]
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero")]
    pub xp: u32,
    /// What it leaves when it falls.
    #[schemars(title = "Loot")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub drops: Vec<DropRow>,
    /// The times of day it is gone.
    #[schemars(title = "Away at times")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub away: Vec<AbsenceSpan>,
    /// How far from home it goes, where a wander of its own names no distance.
    pub leash: Meters,
}
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpcSkill {
    /// The skill.
    pub skill: SkillId,
    /// The rank it has the skill at.
    #[schemars(extend("default" = 1))]
    #[serde(default = "Rank::first", skip_serializing_if = "Rank::is_first")]
    pub rank: Rank,
    /// When it may use the skill, where it uses whichever of its skills it can: asked of the
    /// creature, and of the target it would use it on.
    #[schemars(transform = SchemaMark::Blank.with("whenever it can"))]
    pub when: Option<YesNoFormula>,
}

impl ContentFile for NpcDef {
    const TABLE: &'static str = "npc";
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        self.stats.check_base("/stats", check);
        if let Some(voice) = &self.voice {
            voice.check("/voice", check);
        }
        check.at_least("/leash", self.leash.0, 0.0, "metres");
        let mut seen = std::collections::BTreeSet::new();
        for (index, known) in self.skills.iter().enumerate() {
            if !seen.insert(known.skill) {
                check.error(
                    format!("/skills/{index}/skill"),
                    "skill twice",
                    written_id(known.skill),
                    "each skill listed once, at one rank",
                );
            }
            if known.rank == Rank::NONE {
                check.error(
                    format!("/skills/{index}/rank"),
                    "out of range",
                    0,
                    "1 or more",
                );
            }
        }
    }
}

impl NamedContent for NpcDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl BehavingRow for NpcDef {
    const OWNER: RunnerKind = NPC_RUNNER;

    fn behaviour(&self) -> Behaviour {
        NpcDef::behaviour(self)
    }

    fn facts(&self, content: &Content, _: NpcId) -> Facts {
        let fights_with = self.basic_attack(content);
        let preferred = self
            .skills
            .iter()
            .filter(|listed| Some(listed.skill) != fights_with)
            .map(|listed| PreferredSkill {
                skill: listed.skill,
                when: listed.when.clone(),
            });
        Facts::default().with(PreferredSkills(preferred.collect()))
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Nameplate {
    pub shown: NameplateShown,
    /// What of the plate it leaves out, beside its name, which a plate always shows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    pub hides: Vec<PlatePart>,
}

/// A part of an actor's plate besides its name.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatePart {
    Level,
    /// Its health, and the shield laid over it.
    Health,
    Mana,
}

/// When a creature's nameplate shows.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameplateShown {
    Always,
    /// Only while the pointer is on it, or while the player's character is engaged with it.
    SingledOut,
}

impl NpcDef {
    /// What the npc looks like, at the size it stands.
    pub fn appearance(&self, content: &Content) -> Appearance {
        let look = self.look.resolve(content);
        Appearance {
            size: self.size.unwrap_or(look.size),
            ..look
        }
    }

    /// When the npc's nameplate shows, if it wears one.
    pub fn nameplate(&self) -> Option<NameplateShown> {
        self.plate().map(|plate| plate.shown)
    }

    /// The nameplate the npc wears, if it wears one.
    pub fn plate(&self) -> Option<&Nameplate> {
        self.nameplate.as_ref()
    }

    /// The voice the npc speaks with, where it has one.
    pub fn voice(&self) -> Option<&Voice> {
        self.voice.as_ref()
    }

    /// What it leaves whoever is credited with its fall, where it leaves anything.
    pub fn loot(&self) -> Option<Reward> {
        (self.xp > 0 || !self.drops.is_empty()).then(|| Reward {
            xp: self.xp,
            items: self.drops.clone(),
        })
    }

    /// The skill it fights with when it uses no other: the first it lists that is marked as a
    /// basic attack.
    pub fn basic_attack(&self, content: &Content) -> Option<SkillId> {
        let marked = |listed: &&NpcSkill| listed.skill.get(content).basic_attack;
        self.skills.iter().find(marked).map(|listed| listed.skill)
    }
}

pub fn next_pack(world: &mut World) -> Pack {
    Pack(world.resource_mut::<Names>().give())
}

/// Spawns a resident at its spot in the area, facing and posed as it lives there.
pub fn settle(
    world: &mut World,
    content: &Content,
    area: &Area,
    area_id: AreaId,
    resident: &Resident,
    pack: Pack,
) -> Entity {
    let lives = resident.stands();
    let field = AreaReads::in_world(world, area).walk_on(lives.storey, false);
    let at = movement::place_beside(world, area_id, &field, lives);
    let at = StoreyPos::new(at, lives.storey);
    let entity = spawn(world, resident.npc, at, area_id, Some(pack));
    world.entity_mut(entity).insert(Home(lives));
    if let Some(mut actor) = world.get_mut::<Actor>(entity) {
        actor.facing = resident.facing.radians();
        actor.pose = resident.pose;
    }
    if let Some(shown) = &resident.shown {
        let shown = CompiledCondition::new(content, shown);
        world.entity_mut(entity).insert(Presence::When(shown));
    }
    entity
}

/// A bare actor of the definition, with none of an NPC's scripts or standing; `spawn` makes a
/// whole NPC of it.
pub fn spawn_actor(
    world: &mut World,
    def: &NpcDef,
    at: impl Into<StoreyPos>,
    area: AreaId,
) -> Entity {
    let content = world.resource::<Content>().clone();
    world
        .spawn(actor_bundle(&content, def, at.into(), area))
        .id()
}

/// Spawns an npc of `def` at `at`, in `pack` or one of its own.
pub fn spawn(
    world: &mut World,
    def: NpcId,
    at: impl Into<StoreyPos>,
    area: AreaId,
    pack: Option<Pack>,
) -> Entity {
    let at = at.into();
    let pack = pack.unwrap_or_else(|| next_pack(world));
    let content = world.resource::<Content>().clone();
    let row = def.get(&content);
    let mut entity_mut = world.spawn((
        actor_bundle(&content, row, at, area),
        Npc { def },
        pack,
        Attitude::Friendly,
        body::Body::default(),
        actor::Name {
            name: row.name.to_string(),
        },
    ));
    if row.voice.is_some() {
        entity_mut.insert(Voiced);
    }
    let entity = entity_mut.id();
    start_scripts(world, entity, def);
    entity
}

pub fn despawn(world: &mut World, npc: Entity) {
    world
        .resource_mut::<Instances>()
        .remove_owner(Owner::Entity(NPC_RUNNER, npc));
    world.despawn(npc);
}

pub fn attacked(world: &mut World, target: Entity, attacker: Entity) {
    if world.get::<Npc>(target).is_none() {
        return;
    }
    world.resource_mut::<Instances>().raise(
        Owner::Entity(NPC_RUNNER, target),
        EventKind::of::<Attacked>(),
        Some(attacker),
        Vec::new(),
        |_| true,
    );
}

pub fn defeated(world: &mut World, mut deaths: Local<MessageCursor<Died>>) {
    let deaths: Vec<Died> = deaths
        .read(world.resource::<Messages<Died>>())
        .cloned()
        .collect();
    for died in deaths {
        let is_npc = world.get::<Npc>(died.entity).is_some();
        let owner = area_owner(world);
        world.resource_mut::<Instances>().raise(
            owner,
            EventKind::of::<DiedHere>(),
            Some(died.entity),
            Vec::new(),
            move |event| {
                event
                    .downcast_ref::<DiedHere>()
                    .is_some_and(|died| died.by.admits(is_npc))
            },
        );
        if !is_npc {
            continue;
        }
        let credited = combat::credit::credited(world, died.entity);
        world.resource_mut::<Instances>().raise(
            Owner::Entity(NPC_RUNNER, died.entity),
            EventKind::of::<Defeated>(),
            credited,
            Vec::new(),
            |_| true,
        );
    }
}

struct Watcher {
    npc: Entity,
    /// Where its look begins.
    looks: ReachEnd,
    area: AreaId,
    reach: Meters,
}

/// Tells every npc watching for whoever comes near who did: who is near each watcher is found on
/// every core from the tick's roster, then raised in the order the watchers were found. Talking
/// takes no one out of a watcher's notice, so a conversation ending is no coming near, while one
/// who comes near in the middle of a conversation is noticed once it ends.
#[derive(Default)]
pub struct ApproachWatchers {
    approached: Vec<(Watcher, Vec<Approached>)>,
}

impl Planner for ApproachWatchers {
    fn plan(&mut self, world: &World) {
        self.approached.clear();
        let Some(roster) = world.get_resource::<TickRoster>() else {
            return;
        };
        let content = world.resource::<Content>();
        let instances = world.resource::<Instances>();
        let watchers: Vec<Watcher> = instances
            .owners_answering(EventKind::of::<CameNear>())
            .iter()
            .filter_map(|&owner| {
                let Owner::Entity(NPC_RUNNER, npc) = owner else {
                    return None;
                };
                if stat::is_dead(world, npc) {
                    return None;
                }
                let looks = reach::end(world, npc)?;
                let area = world.get::<AreaTag>(npc)?.area;
                let reach = instances
                    .entries(owner, EventKind::of::<CameNear>())
                    .filter_map(|event| event.downcast_ref::<CameNear>().map(|near| near.within))
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap_or(Meters(0.0));
                Some(Watcher {
                    npc,
                    looks,
                    area,
                    reach,
                })
            })
            .collect();
        self.approached = watchers
            .into_par_iter()
            .map(|watcher| {
                let was_near = |who: Entity| {
                    world
                        .get::<Near>(watcher.npc)
                        .is_some_and(|near| near.0.iter().any(|was| was.who == who))
                };
                let at = watcher.looks.at.pos;
                let built = Some(area::load(content, watcher.area))
                    .filter(|area| !area.nothing_over_ground());
                // Whoever comes near is noticed along a clear line, a storey's height counted.
                let near = |listed: &Listed| match built {
                    Some(area) => {
                        let there = ReachEnd {
                            at: listed.stands(),
                            over: movement::top_of(world, listed.entity),
                        };
                        AreaReads::in_world(world, area).reaches(
                            watcher.looks,
                            there,
                            watcher.reach,
                            SkyOver::of(world),
                        )
                    }
                    None => listed.at.distance(at) <= watcher.reach,
                };
                let mut now: Vec<Approached> = roster
                    .near(Among::Anyone, at, watcher.reach)
                    .filter(|listed| {
                        listed.entity != watcher.npc
                            && listed.area == watcher.area
                            && !listed.dead
                            && near(listed)
                            && visibility::coexist(world, watcher.npc, listed.entity)
                            && (!listed.concealed
                                || visibility::sees(world, watcher.npc, listed.entity))
                            && (!dialogue::in_conversation(world, listed.entity)
                                || was_near(listed.entity))
                    })
                    .map(|listed| Approached {
                        who: listed.entity,
                        aloft: movement::aloft(content, world, listed.entity),
                    })
                    .collect();
                now.sort_unstable();
                (watcher, now)
            })
            .collect();
    }

    fn apply(&mut self, world: &mut World) {
        for (Watcher { npc, .. }, now) in self.approached.drain(..) {
            let before: Vec<Approached> = world
                .get::<Near>(npc)
                .map(|near| near.0.clone())
                .unwrap_or_default();
            if now == before {
                continue;
            }
            for &Approached { who: other, aloft } in &now {
                let was = before
                    .iter()
                    .find(|was| was.who == other)
                    .map(|was| was.aloft);
                if was == Some(aloft) {
                    continue;
                }
                let is_npc = world.get::<Npc>(other).is_some();
                let def = world.get::<Npc>(other).map(|npc| npc.def);
                let distance = reach::apart(world, npc, other);
                world.resource_mut::<Instances>().raise(
                    Owner::Entity(NPC_RUNNER, npc),
                    EventKind::of::<CameNear>(),
                    Some(other),
                    Vec::new(),
                    move |event| {
                        event.downcast_ref::<CameNear>().is_some_and(|near| {
                            let takes = |aloft: bool| near.fliers || !aloft;
                            takes(aloft)
                                && !was.is_some_and(takes)
                                && distance.is_some_and(|distance| distance <= near.within)
                                && near.by.admits(is_npc)
                                && near.npc.is_none_or(|npc| Some(npc) == def)
                        })
                    },
                );
            }
            world.entity_mut(npc).insert(Near(now));
        }
    }
}

fn actor_bundle(content: &Content, def: &NpcDef, at: StoreyPos, area: AreaId) -> impl Bundle {
    let look = def.appearance(content);
    let model = ActorModel::get(content, look.body);
    let shown = Held {
        hands: held::listed(content, model.hands().len(), &def.held).hands,
    };
    (
        Replicated,
        Position::on(at),
        Spot {
            area,
            at: at.pos,
            storey: at.storey,
        },
        AreaTag { area },
        Actor {
            facing: Radians::SOUTH,
            action: Action::Idle,
            pose: Pose::Idle,
            attack_rate: PlaybackRate::default(),
            speed: MetersPerSec::default(),
        },
        look.hitbox(content),
        look,
        def.stats.clone(),
        shown,
    )
}

fn start_scripts(world: &mut World, entity: Entity, def: NpcId) {
    let procedures = world
        .resource::<Scripts>()
        .of(OwnerRow::of_row(def))
        .to_vec();
    let owner = Owner::Entity(NPC_RUNNER, entity);
    let interactive = Interactive::of(world.resource::<Content>(), &procedures);
    match interactive {
        Some(interactive) => {
            world.entity_mut(entity).insert(interactive);
        }
        None => {
            world.entity_mut(entity).remove::<Interactive>();
        }
    }
    traits::hold_rows(world, entity, AspectSource::Npc(def));
    let mut instances = world.resource_mut::<Instances>();
    instances.spawn_owner(owner, procedures);
    instances.raise(owner, EventKind::of::<Started>(), None, Vec::new(), |_| {
        true
    });
}

type FallenNpcs = QueryState<(Entity, &'static Dead, &'static Npc)>;

/// Ends the scripts of every fallen npc and what they held on it, and takes its body away once it has lain as long as
/// corpses linger.
pub fn clear_fallen(world: &mut World, fallen: &mut FallenNpcs) {
    let time = time::uptime(world);
    let linger = world.resource::<GameSettings>().corpses_linger;
    let ids: Vec<(Entity, Seconds, NpcId)> = fallen
        .iter(world)
        .map(|(id, dead, npc)| (id, dead.at, npc.def))
        .collect();
    for (id, since, def) in ids {
        world
            .resource_mut::<Instances>()
            .remove_owner(Owner::Entity(NPC_RUNNER, id));
        traits::drop(world, id, AspectSource::Npc(def));
        if time - since >= linger {
            world.despawn(id);
        }
    }
}

pub const NPC_RUNNER: RunnerKind = RunnerKind::new("npc");

/// Someone died in the area the script's owner is in.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct DiedHere {
    pub by: Who,
}

/// Someone came within `within` of the npc.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct CameNear {
    pub within: Meters,
    pub by: Who,
    /// Whether someone going through the air, on a mount that flies or with a body that does,
    /// comes near as they pass; either way, one who lands within reach has come near.
    pub fliers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npc: Option<NpcId>,
}

/// The npc was attacked.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Attacked {}

/// The npc was defeated.
#[derive(JsonSchema, PartialEq, Serialize, Deserialize, Clone, Debug)]
pub struct Defeated {}

impl EventDef for DiedHere {
    fn owners(&self) -> &'static [RunnerKind] {
        &[AREA_RUNNER]
    }
}

impl EventDef for CameNear {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
}

impl EventDef for Attacked {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
}

impl EventDef for Defeated {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    steps::scripting(vocabulary);
    vocabulary
        .runner(
            NPC_RUNNER,
            RunnerSpec::named_row::<NpcDef>()
                .standing(Stands::AsItself)
                .lasting_from::<Started>(),
        )
        .binder(absence::bind)
        .event::<DiedHere>("died")
        .event::<CameNear>("came_near")
        .event::<Attacked>("attacked")
        .event::<Defeated>("defeated");
    body::scripting(vocabulary);
    summon::scripting(vocabulary);
}
