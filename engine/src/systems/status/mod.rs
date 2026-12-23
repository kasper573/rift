pub mod aspect;
pub mod effects;
pub mod query;
pub mod status_type;
pub mod traits;
pub mod widget;

pub use aspect::{ActiveAspects, AspectSource, CarriedStatus, CarriedStatuses, StatusBeat};
pub use effects::{
    ApplyStatus, BanActs, Boost, Conceal, Empower, Exempt, Perceive, RemoveStatus, Resist, Ward,
    boosts_of,
};
pub use status_type::{StatusTypeDef, StatusTypeId};
pub use traits::{Attempt, Ban, ConditionId, Exemption, HeldTrait, Share, Trait, Traits};

use std::borrow::Cow;

use crate::core::script::RunnerSpec;
use crate::core::script::Vocabulary;
use bevy_app::App;
use bevy_ecs::entity::{EntityMapper, MapEntities};
use bevy_ecs::prelude::*;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::core::audio::playback::SfxId;
use crate::core::content::ImageRef;
use crate::core::content::{
    Content, ContentFile, ContentId, Loading, ModuleRule, ModuleSet, NamedContent, RowCheck,
    SchemaMark,
};
use crate::core::math::Rgb;
use crate::core::script::{RunnerKind, ScriptModule, ScriptedRow};
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::Seconds;
use crate::core::vfx::{SiteKind, VfxPlay, check_play, check_played};
use crate::systems::messages::messages;
use crate::systems::notification::pop::{PopShader, PopSubject};
use crate::systems::notification::{self};
use crate::systems::npc;

pub type StatusEffectId = ContentId<StatusEffectDef>;

pub fn register(app: &mut App) {
    use bevy_replication::AppReplicationExt;
    app.replicate::<Statuses>().replicate_private::<Traits>();
}

/// Refuses the stage of a status effect's vfx that an actor or an object, whoever carries the
/// status, cannot take.
pub fn check_vfx(loading: &mut Loading) {
    let content = loading.content();
    for (id, status) in loading.rows::<StatusEffectDef>(&content) {
        let mut check = RowCheck::default();
        let phases = [
            ("on_activate", &status.vfx.on_activate),
            ("during", &status.vfx.during),
            ("on_expire", &status.vfx.on_expire),
        ];
        for (phase, play) in phases {
            let Some(play) = play else {
                continue;
            };
            let carriers = &[SiteKind::Actor, SiteKind::Object];
            check_played(loading, play.vfx, carriers, id.path(&content));
            check_play(&content, play, &format!("/vfx/{phase}"), &mut check);
        }
        loading.row_errors(id, check);
    }
}

/// A state an actor or an object of an area carries for a while or until it is taken off: the row
/// says how it looks and sounds coming, staying and going, and its script says what it does while
/// it holds.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusEffectDef {
    /// The status's name, as players see it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub name: String,
    /// The picture that stands for it.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub icon: ImageRef,
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub category: StatusCategory,
    /// What kinds of status this is: what its tooltip shows, and what a cure, a count or a ward
    /// can single out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<StatusTypeId>,
    /// What players read about it.
    #[schemars(transform = SchemaMark::Blank.with("no description"))]
    #[schemars(extend("default" = ""))]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[schemars(transform = SchemaMark::Words.with(true))]
    pub description: String,
    /// What is seen as the status comes, stays and goes.
    #[schemars(extend("default" = Phased::<VfxPlay>::default()))]
    #[serde(default, skip_serializing_if = "Phased::is_empty")]
    pub vfx: Phased<VfxPlay>,
    /// Sounds as the status comes, stays and goes.
    #[schemars(extend("default" = Phased::<SfxId>::default()))]
    #[serde(default, skip_serializing_if = "Phased::is_empty")]
    pub sfx: Phased<SfxId>,
    /// The colour its name pops in over whoever gains it.
    #[schemars(transform = SchemaMark::Blank.with("no pop-up"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub pop_color: Option<Rgb>,
    /// What the status does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modules: Vec<StatusModule>,
}

/// Only a label other systems filter by, such as a cleanse of every debuff; nothing is built into
/// either.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    VariantArray,
    IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "title_case")]
pub enum StatusCategory {
    Buff,
    Debuff,
}

/// What a status shows or plays coming, staying and going.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Phased<T> {
    /// Shown or heard as it takes hold.
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_activate: Option<T>,
    /// Shown or heard for as long as it lasts.
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub during: Option<T>,
    /// Shown or heard as it ends.
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_expire: Option<T>,
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StatusModule {
    Script(ScriptModule),
}

/// The statuses a thing carries, one per effect: applying one it has refreshes its power and
/// clock.
#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[component(map_entities)]
pub struct Statuses(pub Vec<StatusInstance>);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct StatusInstance {
    pub effect: StatusEffectId,
    pub power: f32,
    pub since: UnixMillis,
    /// `None` holds until removed.
    pub until: Option<UnixMillis>,
    /// Who put it there, for as long as both share a world: who its damage is credited to, and
    /// who `status_source` answers. Not saved, and not carried to another area.
    pub by: Option<Entity>,
}

impl MapEntities for Statuses {
    fn map_entities<E: EntityMapper>(&mut self, mapper: &mut E) {
        for status in &mut self.0 {
            status.by = status
                .by
                .map(|by| mapper.get_mapped(by))
                .filter(|by| *by != Entity::PLACEHOLDER);
        }
    }
}

/// Which statuses are meant: one effect, those of any of some types, those of a category. A part
/// left out lets every status pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusFilter {
    pub effect: Option<StatusEffectId>,
    pub types: Vec<StatusTypeId>,
    pub category: Option<StatusCategory>,
}

/// The file form leaves out the parts that let every status pass; the wire form always carries
/// all three, as a binary format cannot tell an omitted field from a missing one.
#[derive(JsonSchema, Serialize, Deserialize)]
struct StatusFilterRow {
    /// Only this status.
    #[schemars(transform = SchemaMark::Blank.with("any status"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effect: Option<StatusEffectId>,
    /// Only statuses of any of these types.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    types: Vec<StatusTypeId>,
    /// Only statuses of this category.
    #[schemars(transform = SchemaMark::Blank.with("buffs and debuffs"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    category: Option<StatusCategory>,
}

impl Serialize for StatusFilter {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            return StatusFilterRow {
                effect: self.effect,
                types: self.types.clone(),
                category: self.category,
            }
            .serialize(serializer);
        }
        (self.effect, &self.types, self.category).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StatusFilter {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<StatusFilter, D::Error> {
        let (effect, types, category) = if deserializer.is_human_readable() {
            let row = StatusFilterRow::deserialize(deserializer)?;
            (row.effect, row.types, row.category)
        } else {
            Deserialize::deserialize(deserializer)?
        };
        Ok(StatusFilter {
            effect,
            types,
            category,
        })
    }
}

impl JsonSchema for StatusFilter {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("StatusFilter")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        StatusFilterRow::json_schema(generator)
    }

    fn inline_schema() -> bool {
        true
    }
}

impl StatusFilter {
    pub fn of(effect: StatusEffectId) -> StatusFilter {
        StatusFilter {
            effect: Some(effect),
            ..StatusFilter::default()
        }
    }

    /// Whether `effect` is one of the statuses meant.
    pub fn passes(&self, content: &Content, effect: StatusEffectId) -> bool {
        let def = effect.get(content);
        self.effect.is_none_or(|wanted| wanted == effect)
            && (self.types.is_empty() || self.types.iter().any(|kind| def.types.contains(kind)))
            && self.category.is_none_or(|wanted| wanted == def.category)
    }
}

impl Statuses {
    pub fn get(&self, effect: StatusEffectId) -> Option<&StatusInstance> {
        self.0.iter().find(|status| status.effect == effect)
    }

    pub fn has(&self, effect: StatusEffectId) -> bool {
        self.get(effect).is_some()
    }

    /// The statuses as they arrive in another world, where nobody who put one on stands.
    pub fn carried_away(&self) -> Statuses {
        Statuses(
            self.0
                .iter()
                .map(|status| StatusInstance {
                    by: None,
                    ..*status
                })
                .collect(),
        )
    }

    /// How many of the statuses `filter` means it holds.
    pub fn count(&self, content: &Content, filter: &StatusFilter) -> usize {
        self.0
            .iter()
            .filter(|status| filter.passes(content, status.effect))
            .count()
    }
}

/// What came of putting a status on someone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Took,
    /// A ward the actor holds refused it: the aspect that holds the ward.
    Warded(AspectSource),
    /// There was nobody there to carry it.
    Nobody,
}

/// Puts a status on `actor` that nobody is to answer for.
pub fn apply(
    world: &mut World,
    actor: Entity,
    effect: StatusEffectId,
    power: f32,
    lasts: Option<Seconds>,
) -> Applied {
    apply_by(world, actor, None, effect, power, lasts)
}

/// Puts a status on `actor` as `by`'s doing, unless a ward `actor` holds refuses it.
pub fn apply_by(
    world: &mut World,
    actor: Entity,
    by: Option<Entity>,
    effect: StatusEffectId,
    power: f32,
    lasts: Option<Seconds>,
) -> Applied {
    if world.get::<Statuses>(actor).is_none() {
        return Applied::Nobody;
    }
    if let Some(ward) = traits::warding(world, actor, effect) {
        let kept_off = PopSubject::Warded(effect);
        notification::pop_about(world, actor, "", PopShader::ImmunePop, kept_off);
        return Applied::Warded(ward);
    }
    let now = world.resource::<WallClock>().now;
    let fresh = StatusInstance {
        effect,
        power,
        since: now,
        until: lasts.map(|lasts| now.after(lasts)),
        by,
    };
    let renewed = match world.get_mut::<Statuses>(actor) {
        Some(mut statuses) => match statuses.0.iter_mut().find(|held| held.effect == effect) {
            Some(held) => {
                *held = fresh;
                true
            }
            None => {
                statuses.0.push(fresh);
                false
            }
        },
        None => false,
    };
    // A status renewed keeps what it holds until the next tick renews it whole; a new one takes
    // hold at once.
    if !renewed {
        aspect::settle_now(world, actor);
    }
    if let Some(by) = by.filter(|by| *by != actor)
        && effect.get(world.resource::<Content>()).category == StatusCategory::Debuff
    {
        npc::attacked(world, actor, by);
    }
    Applied::Took
}

/// Keeps a status on `actor` until `lasts` from now: put on anew where the actor doesn't carry
/// it, and only held longer where it does, as the status it has been since it was put on, so
/// what it does on a beat keeps its beat.
pub fn renew(world: &mut World, actor: Entity, effect: StatusEffectId, lasts: Seconds) -> Applied {
    let until = Some(world.resource::<WallClock>().now.after(lasts));
    let held = world.get::<Statuses>(actor).and_then(|statuses| {
        let held = statuses.get(effect)?;
        Some(
            held.until
                .is_none_or(|held| until.is_some_and(|until| held >= until)),
        )
    });
    match held {
        None => apply(world, actor, effect, 1.0, Some(lasts)),
        Some(true) => Applied::Took,
        Some(false) => {
            if let Some(mut statuses) = world.get_mut::<Statuses>(actor)
                && let Some(held) = statuses.0.iter_mut().find(|held| held.effect == effect)
            {
                held.until = until;
            }
            Applied::Took
        }
    }
}

pub fn remove(world: &mut World, actor: Entity, effect: StatusEffectId) -> bool {
    let Some(mut statuses) = world.get_mut::<Statuses>(actor) else {
        return false;
    };
    if !statuses.has(effect) {
        return false;
    }
    statuses.0.retain(|held| held.effect != effect);
    aspect::settle_now(world, actor);
    true
}

/// Takes the statuses `filter` means off, as many as `most` when it is given, those soonest to
/// end first; how many went.
pub fn cleanse(
    world: &mut World,
    actor: Entity,
    filter: &StatusFilter,
    most: Option<usize>,
) -> usize {
    let content = world.resource::<Content>().clone();
    let Some(statuses) = world.get::<Statuses>(actor) else {
        return 0;
    };
    let mut meant: Vec<StatusInstance> = statuses
        .0
        .iter()
        .filter(|held| filter.passes(&content, held.effect))
        .copied()
        .collect();
    meant.sort_by_key(|held| held.until.unwrap_or(UnixMillis(u64::MAX)));
    meant.truncate(most.unwrap_or(usize::MAX));
    if meant.is_empty() {
        return 0;
    }
    if let Some(mut statuses) = world.get_mut::<Statuses>(actor) {
        statuses
            .0
            .retain(|held| meant.iter().all(|gone| gone.effect != held.effect));
    }
    aspect::settle_now(world, actor);
    meant.len()
}

/// Who put the status `effect` on `actor`, while it holds and they share its world.
pub fn source(world: &World, actor: Entity, effect: StatusEffectId) -> Option<Entity> {
    let by = world.get::<Statuses>(actor)?.get(effect)?.by?;
    world.get_entity(by).is_ok().then_some(by)
}

pub fn has(world: &World, actor: Entity, effect: StatusEffectId) -> bool {
    world
        .get::<Statuses>(actor)
        .is_some_and(|statuses| statuses.has(effect))
}

pub fn power(world: &World, actor: Entity, effect: StatusEffectId) -> f32 {
    world
        .get::<Statuses>(actor)
        .and_then(|statuses| statuses.get(effect))
        .map_or(0.0, |status| status.power)
}

pub fn expire(world: &mut World, held: &mut QueryState<(Entity, &Statuses)>) {
    let now = world.resource::<WallClock>().now;
    let due: Vec<Entity> = held
        .iter(world)
        .filter(|(_, statuses)| {
            statuses
                .0
                .iter()
                .any(|status| status.until.is_some_and(|until| until <= now))
        })
        .map(|(entity, _)| entity)
        .collect();
    for entity in due {
        if let Some(mut statuses) = world.get_mut::<Statuses>(entity) {
            statuses
                .0
                .retain(|status| status.until.is_none_or(|until| until > now));
        }
    }
}

impl StatusCategory {
    pub fn named(self, words: &StatusMessages) -> &str {
        match self {
            StatusCategory::Buff => words.buff(),
            StatusCategory::Debuff => words.debuff(),
        }
    }

    pub fn plural(self, words: &StatusMessages) -> &str {
        match self {
            StatusCategory::Buff => words.buffs(),
            StatusCategory::Debuff => words.debuffs(),
        }
    }
}

impl<T> Default for Phased<T> {
    fn default() -> Phased<T> {
        Phased {
            on_activate: None,
            during: None,
            on_expire: None,
        }
    }
}

impl<T> Phased<T> {
    fn is_empty(&self) -> bool {
        self.on_activate.is_none() && self.during.is_none() && self.on_expire.is_none()
    }
}

impl ContentFile for StatusEffectDef {
    const TABLE: &'static str = "status_effect";
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        check.text("/description", &self.description, 0, 200);
    }
}

impl NamedContent for StatusEffectDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl ModuleSet for StatusEffectDef {
    type Module = StatusModule;

    fn modules(&self) -> &[StatusModule] {
        &self.modules
    }

    fn modules_mut(&mut self) -> &mut Vec<StatusModule> {
        &mut self.modules
    }

    fn rule(_: &StatusModule) -> ModuleRule {
        ModuleRule::AnyNumber
    }
}

impl ScriptedRow for StatusEffectDef {
    const OWNER: RunnerKind = STATUS_EFFECT_RUNNER;

    fn script(module: &StatusModule) -> Option<&ScriptModule> {
        match module {
            StatusModule::Script(script) => Some(script),
        }
    }
}

messages! {
    /// What the game says of statuses.
    pub struct StatusMessages {
        /// A status that helps who carries it.
        buff,
        /// A status that hinders who carries it.
        debuff,
        /// Statuses that help, together.
        buffs,
        /// Statuses that hinder, together.
        debuffs,
        /// Statuses of either kind, together.
        statuses,
        /// How a screen reader names a status `{name}` of the kind `{category}`.
        named(category: Text, name: Text),
        /// How long a status lasts that lasts until something removes it.
        until_removed,
        /// Who put a status on its carrier, `{who}`, as its tooltip says it.
        from(who: Text),
        /// How many more statuses someone carries than their plate lists, `{count}`.
        more(count: Number),
        /// What is said of a status, `{name}`, that a ward has just kept off someone.
        kept_off(name: Text),
        /// What a card says of a cure for the statuses of one kind, `{kind}`: a status type, or
        /// those that help or those that hinder.
        cures(kind: Text),
        /// What a card says of a cure for one status, `{status}`.
        cures_status(status: Text),
        /// What a card says of a cure for every status.
        cures_all,
    }
}

pub const STATUS_EFFECT_RUNNER: RunnerKind = RunnerKind::new("status_effect");

pub fn scripting(vocabulary: &mut Vocabulary) {
    query::scripting(vocabulary);
    vocabulary
        .runner(
            STATUS_EFFECT_RUNNER,
            RunnerSpec::named_row::<StatusEffectDef>()
                .stateless()
                .starting_with_world(),
        )
        .binder(|loading, content, bind| bind.bind_table::<StatusEffectDef>(loading, content))
        .event::<aspect::Activated>("activated")
        .event::<aspect::Deactivated>("deactivated")
        .event::<aspect::Interval>("interval")
        .event::<aspect::Struck>("struck")
        .event::<aspect::Dealt>("dealt")
        .event::<aspect::Cast>("cast");
    effects::scripting(vocabulary);
}
