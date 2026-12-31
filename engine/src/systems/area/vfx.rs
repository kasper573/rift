use std::collections::BTreeMap;

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_replication::{AppReplicationExt, Replicated};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AreaObject, AreaTag, PropDef};
use crate::core::content::{Content, Loading, SchemaMark, serial};
use crate::core::geometry::{PlacedShape, Shape, facing_from};
use crate::core::math::{Pos, Rgba};
use crate::core::script::{
    self, Answer, Arrow, Compiler, EffectCall, EffectDef, EffectStep, Eval, Expr, FlowCx, FlowKey,
    LoweredOwners, NEXT, Node, Reach, ReachDef, ScriptFault, ValueType, Vocabulary,
};
use crate::core::time::{UnixMillis, WallClock};
use crate::core::units::StoreyPos;
use crate::core::units::{Meters, Radians, Seconds, Storey};
use crate::core::vfx::{
    ParamKind, ParamValue, PathStop, PlayedVfx, SiteKind, VfxId, VfxInstance, VfxParams, VfxPart,
    VfxPlay, VfxSite, check_play,
};
use crate::systems::WorldArea;
use crate::systems::interface::InterfaceEffect;
use crate::systems::movement::displace::Displace;
use crate::systems::movement::{Position, position, storey};
use crate::systems::roster::{Among, TickRoster};
use crate::systems::skill::{self, SKILL_RUNNER, SkillDef};

pub fn register(app: &mut App) {
    app.replicate::<VfxInstance>();
}

/// The effects the steps of scripts, the trails of moves and props play.
pub fn plays(content: &Content) -> Vec<PlayedVfx> {
    let mut plays = Vec::new();
    let lowered = content.try_built::<LoweredOwners>().into_iter();
    for lowered in lowered.flat_map(LoweredOwners::nodes) {
        let Node::Effect(effect) = lowered.node else {
            continue;
        };
        if let Some(play) = effect.downcast_ref::<PlayVfx>() {
            plays.push(PlayedVfx::by(lowered.label, play.effect, play.sites()));
        }
        let displaced = effect.downcast_ref::<Displace>();
        if let Some(trail) = displaced.and_then(|displace| displace.trail) {
            plays.push(PlayedVfx::by(lowered.label, trail.vfx, &[SiteKind::Area]));
        }
    }
    for (id, prop) in content.table::<PropDef>().iter() {
        let by = id.path(content);
        let effects = prop.effects.iter().map(|effect| effect.play.effect);
        plays.extend(effects.map(|effect| PlayedVfx::by(by, effect, &[SiteKind::Object])));
    }
    plays
}

/// Refuses a prop's play that fills what its vfx doesn't declare.
pub fn check_plays(loading: &mut Loading) {
    let content = loading.content();
    for (id, prop) in loading.rows::<PropDef>(&content) {
        let mut check = crate::core::content::RowCheck::default();
        for (index, effect) in prop.effects.iter().enumerate() {
            let play = &effect.play;
            check_play(
                &content,
                play,
                &format!("/effects/{index}/play"),
                &mut check,
            );
        }
        loading.row_errors(id, check);
    }
}

/// How long an instance outlives its last layer, so a client sees the end before the entity goes.
const LINGER: Seconds = Seconds(0.25);

/// How a vfx is dealt, beyond its site: by whom, which heads a vfx on an actor from where the
/// dealer stands and lets a layer leave from the dealer's hand, and `struck`, the actors a skill
/// hit, which an area's `on_actors_inside` then reaches instead of everyone standing in it.
#[derive(Default)]
pub struct Delivery {
    pub dealer: Option<Entity>,
    pub struck: Option<Vec<Entity>>,
    /// The moment it starts, where that isn't now: the moment of the script that plays it.
    pub started: Option<UnixMillis>,
    /// The storey an area or a path it plays on lies on, where that isn't its dealer's own.
    pub on: Option<Storey>,
}

/// The site a thing is to a vfx played on it: an object of the area as one, anyone else as an
/// actor.
pub fn site_on(world: &World, thing: Entity) -> VfxSite {
    match world.get::<AreaObject>(thing) {
        Some(_) => VfxSite::Object(thing),
        None => VfxSite::Actor(thing),
    }
}

/// Plays one of the interface's effects on `site`, shown to everyone nearby.
pub fn play_interface(world: &mut World, effect: InterfaceEffect, site: VfxSite) {
    let play = effect.play(world.resource::<Content>());
    show(world, &play, site);
}

pub fn show(world: &mut World, play: &VfxPlay, site: VfxSite) -> Option<Entity> {
    spawn(world, play, site, Delivery::default())
}

/// Plays a vfx on a site over and over, until whoever shows it removes it.
pub fn show_lasting(world: &mut World, play: &VfxPlay, site: VfxSite) -> Option<Entity> {
    spawn_lasting(world, play, site, Delivery::default())
}

/// As [`show_lasting`], dealt as `delivery` says.
pub fn spawn_lasting(
    world: &mut World,
    play: &VfxPlay,
    site: VfxSite,
    delivery: Delivery,
) -> Option<Entity> {
    let shown = spawn(world, play, site, delivery)?;
    world.get_mut::<VfxInstance>(shown)?.until = None;
    Some(shown)
}

/// Plays a vfx on a site everyone nearby sees.
pub fn spawn(
    world: &mut World,
    play: &VfxPlay,
    site: VfxSite,
    delivery: Delivery,
) -> Option<Entity> {
    let at = match &site {
        VfxSite::Actor(entity) | VfxSite::Object(entity) => position(world, *entity)?,
        VfxSite::Area(footprint) => footprint.at,
        VfxSite::Path(stops) => stop_at(world, stops.first()?)?,
    };
    let from = delivery.dealer.and_then(|dealer| position(world, dealer));
    let heading = match &site {
        VfxSite::Area(footprint) => Some(footprint.facing),
        VfxSite::Path(stops) => Some(facing_from(at, stop_at(world, stops.last()?)?)),
        _ => from
            .filter(|from| *from != at)
            .map(|from| facing_from(from, at)),
    };
    let on = match &site {
        VfxSite::Actor(entity) | VfxSite::Object(entity) => storey(world, *entity),
        VfxSite::Area(_) | VfxSite::Path(_) => delivery.on.unwrap_or_else(|| {
            delivery
                .dealer
                .map_or(Storey::GROUND, |dealer| storey(world, dealer))
        }),
    };
    let params = play.set();
    let started = delivery
        .started
        .unwrap_or_else(|| world.resource::<WallClock>().now);
    if let VfxSite::Area(footprint) = &site
        && let Some(inner) = play
            .effect
            .get(world.resource::<Content>())
            .on_actors_inside
    {
        for (actor, stood) in reached(world, (footprint, on), delivery.struck.as_deref()) {
            let instance = VfxInstance {
                part: VfxPart::Whole,
                heading: Some(footprint.facing),
                storey: on,
                ..instance(world, inner, VfxSite::Actor(actor), params.clone(), started)
            };
            spawn_at(world, instance, stood);
        }
    }
    let instance = VfxInstance {
        part: play.part.clone(),
        dealer: delivery.dealer,
        heading,
        storey: on,
        ..instance(world, play.effect, site, params, started)
    };
    Some(spawn_at(world, instance, at))
}

/// The living actors of this world's area an area vfx laid on a storey reaches, each where it
/// stands: the `struck` ones standing inside `footprint`, or everyone standing in it on that
/// storey.
fn reached(
    world: &World,
    (footprint, on): (&PlacedShape, Storey),
    struck: Option<&[Entity]>,
) -> Vec<(Entity, Pos<Meters>)> {
    let area = world.resource::<WorldArea>().0;
    let mut reached: Vec<(Entity, Pos<Meters>)> = world
        .get_resource::<TickRoster>()
        .into_iter()
        .flat_map(|roster| roster.near(Among::Anyone, footprint.at, footprint.reach()))
        .filter(|listed| listed.area == area && !listed.dead && footprint.contains(listed.at))
        .filter(|listed| match struck {
            Some(struck) => struck.contains(&listed.entity),
            None => listed.stands().storey == on,
        })
        .map(|listed| (listed.entity, listed.at))
        .collect();
    reached.sort_unstable_by_key(|(entity, _)| *entity);
    reached
}

/// Ends every vfx whose last layer has ended, and every lasting one whose actor or object is gone,
/// and goes on with every script that waited for a vfx it played to land.
pub fn expire(world: &mut World, instances: &mut QueryState<(Entity, &VfxInstance)>) {
    let now = world.resource::<WallClock>().now;
    let landed: Vec<(Entity, Landing)> = world
        .query::<(Entity, &Landing)>()
        .iter(world)
        .filter(|(_, landing)| landing.at <= now)
        .map(|(entity, landing)| (entity, *landing))
        .collect();
    for (entity, landing) in landed {
        world.despawn(entity);
        script::answer_at(world, landing.flow, Answer::Output(NEXT), landing.at);
    }
    let done: Vec<Entity> = instances
        .iter(world)
        .filter(|(_, instance)| match instance.until {
            Some(until) => until.after(LINGER) <= now,
            None => match instance.site {
                VfxSite::Actor(thing) | VfxSite::Object(thing) => world.get_entity(thing).is_err(),
                _ => false,
            },
        })
        .map(|(entity, _)| entity)
        .collect();
    for entity in done {
        world.despawn(entity);
    }
}

/// Keeps every vfx that plays on a thing where the thing stands, so whoever comes within sight
/// of the thing sees what plays on it.
pub fn follow(world: &mut World, instances: &mut QueryState<(Entity, &VfxInstance, &Position)>) {
    let moved: Vec<(Entity, Pos<Meters>)> = instances
        .iter(world)
        .filter_map(|(entity, instance, stood)| {
            let (VfxSite::Actor(thing) | VfxSite::Object(thing)) = &instance.site else {
                return None;
            };
            let at = position(world, *thing)?;
            (at != stood.pos).then_some((entity, at))
        })
        .collect();
    for (entity, at) in moved {
        if let Some(mut stood) = world.get_mut::<Position>(entity) {
            stood.pos = at;
        }
    }
}

/// Plays an effect on whatever is named: each actor of a set, a point or an area; or on a path from
/// the subject through the actors named, each nearest to the last. The subject deals it.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayVfx {
    /// The effect that plays.
    pub effect: VfxId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub on: Option<Expr>,
    #[schemars(extend("default" = VfxTarget::default()))]
    #[serde(default, skip_serializing_if = "VfxTarget::is_place")]
    pub site: VfxTarget,
    /// The part of each thing it plays on that it covers.
    #[schemars(extend("default" = VfxPart::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub part: VfxPart,
    /// What of the effect is set here, of what it lets others set.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(title = "Options")]
    #[schemars(transform = SchemaMark::ParamsOf.with("effect"))]
    pub params: BTreeMap<String, VfxArg>,
    /// Goes on once the effect lands: when its last layer that travels its path arrives, or, with
    /// none travelling, when it ends. A shot lands before the blow it deals.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub wait: bool,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

/// A script's value for one of a vfx's parameters: a colour, as it is given, or what an
/// expression yields for a number or a flag.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum VfxArg {
    Color(
        #[serde(with = "serial::color")]
        #[schemars(schema_with = "serial::color::schema")]
        Rgba,
    ),
    Expr(Expr),
}

#[derive(JsonSchema, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum VfxTarget {
    /// On each actor named, or on the area or point named.
    #[default]
    Place,
    /// Along a path from the subject: through every actor named, nearest first, or to the point
    /// named, or the middle of the area. The path may start elsewhere instead: at an actor, or at
    /// a point of the ground, so that it runs between two points.
    Path {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<Expr>,
    },
}

impl PlayVfx {
    /// The kinds of site the node plays its vfx on: a place is the actors `on` names, or the area
    /// or point it names; without `on`, the subject.
    pub fn sites(&self) -> &'static [SiteKind] {
        match &self.site {
            VfxTarget::Place => match self.on.as_ref().map(value_type) {
                None | Some(Some(ValueType::Actor | ValueType::Actors)) => {
                    &[SiteKind::Actor, SiteKind::Object]
                }
                Some(Some(ValueType::Point | ValueType::Area)) => &[SiteKind::Area],
                Some(_) => &[SiteKind::Actor, SiteKind::Object, SiteKind::Area],
            },
            VfxTarget::Path { .. } => &[SiteKind::Path],
        }
    }
}

/// What a condition yields when its own shape says, before any script compiles it.
fn value_type(condition: &Expr) -> Option<ValueType> {
    match condition {
        Expr::Query(query) => query.static_type(),
        _ => None,
    }
}

impl EffectDef for PlayVfx {
    fn needs_subject(&self) -> bool {
        self.on.is_none()
    }
    crate::outputs!(NEXT => next);
    fn pauses(&self) -> bool {
        self.wait
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let on = match &self.on {
            Some(expr) => {
                let (eval, ty) = cx.typed(expr)?;
                match ty {
                    ValueType::Actor | ValueType::Actors | ValueType::Point | ValueType::Area => {
                        eval
                    }
                    other => {
                        return Err(ScriptFault::new(
                            "wrong type",
                            format!(
                                "on is {}, not an actor, a set, a point or an area",
                                other.name()
                            ),
                        ));
                    }
                }
            }
            None => cx.actor(None)?,
        };
        let def = self.effect.get(cx.content);
        let mut fillers: Vec<(String, ParamFiller)> = Vec::new();
        for (name, arg) in &self.params {
            let filler = match (def.declares(name), arg) {
                (Some(ParamKind::Number), VfxArg::Expr(expr)) => {
                    ParamFiller::Number(cx.expr(expr, ValueType::Float)?)
                }
                (Some(ParamKind::Bool), VfxArg::Expr(expr)) => {
                    ParamFiller::Flag(cx.expr(expr, ValueType::Boolean)?)
                }
                (Some(ParamKind::Color), VfxArg::Color(color)) => ParamFiller::Color(*color),
                (Some(kind), _) => {
                    return Err(ScriptFault::new(
                        "wrong parameter kind",
                        format!("{name} takes a {}", kind.label()),
                    ));
                }
                (None, _) => {
                    return Err(ScriptFault::new(
                        "unknown parameter",
                        format!("{} takes no {name}", self.effect.path(cx.content)),
                    ));
                }
            };
            fillers.push((name.clone(), filler));
        }
        let from = match &self.site {
            VfxTarget::Place => None,
            VfxTarget::Path { from: None } => Some(None),
            VfxTarget::Path { from: Some(from) } => {
                let (eval, ty) = cx.typed(from)?;
                if !matches!(ty, ValueType::Actor | ValueType::Point) {
                    return Err(ScriptFault::new(
                        "wrong type",
                        format!("an actor or a point, not {}", ty.said()),
                    ));
                }
                Some(Some(eval))
            }
        };
        let (effect, part, wait) = (self.effect, self.part.clone(), self.wait);
        let lands = def.lands();
        let used = cx
            .owner_row()
            .filter(|row| row.kind == SKILL_RUNNER)
            .map(|row| row.id::<SkillDef>());
        Ok(Box::new(move |world, flow, cx| {
            let play = VfxPlay {
                effect,
                part: part.clone(),
                params: fillers
                    .iter()
                    .map(|(name, filler)| (name.clone(), filler.fill(world, cx)))
                    .collect(),
            };
            let value = on(world, cx);
            let dealer = cx.subject;
            let started = Some(cx.moment(world));
            let struck = used.map(|skill| skill::targets(world, cx, skill));
            let mut played = false;
            match &from {
                None => {
                    for actor in value.as_actors() {
                        if world.get_entity(actor).is_err() {
                            continue;
                        }
                        let site = site_on(world, actor);
                        let dealt = Delivery {
                            dealer,
                            struck: None,
                            started,
                            on: None,
                        };
                        played |= spawn(world, &play, site, dealt).is_some();
                    }
                    let footprint = value.as_area().or_else(|| {
                        value.as_point().map(|point| PlacedShape {
                            at: point,
                            facing: Radians::default(),
                            shape: Shape::Circle {
                                radius: Meters(0.5),
                            },
                        })
                    });
                    if let Some(footprint) = footprint {
                        let dealt = Delivery {
                            dealer,
                            struck,
                            started,
                            on: None,
                        };
                        played |= spawn(world, &play, VfxSite::Area(footprint), dealt).is_some();
                    }
                }
                Some(from) => {
                    let start = match from {
                        Some(from) => {
                            let from = from(world, cx);
                            from.as_point()
                                .map(PathStop::Point)
                                .or_else(|| from.as_actors().first().copied().map(PathStop::Actor))
                        }
                        None => cx.subject.map(PathStop::Actor),
                    };
                    let end = value.as_area().map(|area| area.middle());
                    let stops = match end.or_else(|| value.as_point()) {
                        Some(point) => start.into_iter().chain([PathStop::Point(point)]).collect(),
                        None => chained(world, start, &value.as_actors()),
                    };
                    if stops.len() >= 2 {
                        let dealt = Delivery {
                            dealer,
                            struck: None,
                            started,
                            on: None,
                        };
                        played |= spawn(world, &play, VfxSite::Path(stops), dealt).is_some();
                    }
                }
            }
            if !(wait && played) {
                return EffectStep::Done;
            }
            let at = cx.moment(world).after(lands);
            world.spawn(Landing { flow, at });
            EffectStep::Pause
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(ShowsVfx)]
    }
}

impl VfxTarget {
    fn is_place(&self) -> bool {
        matches!(self, VfxTarget::Place)
    }
}

/// A script waiting for a vfx it played to land, and when it does.
#[derive(Component, Clone, Copy)]
struct Landing {
    flow: FlowKey,
    at: UnixMillis,
}

/// A script's value for a parameter, read as the kind the vfx declares.
enum ParamFiller {
    Number(Eval),
    Flag(Eval),
    Color(Rgba),
}

impl ParamFiller {
    fn fill(&self, world: &World, cx: &FlowCx) -> ParamValue {
        match self {
            ParamFiller::Number(eval) => ParamValue::Number(eval(world, cx).as_num() as f32),
            ParamFiller::Flag(eval) => ParamValue::Bool(eval(world, cx).truthy()),
            ParamFiller::Color(color) => ParamValue::Color(*color),
        }
    }
}

/// Where a path through actors runs: from `from`, when there is one, to the actor nearest it, then
/// the one nearest that, until every actor is passed.
fn chained(world: &World, from: Option<PathStop>, actors: &[Entity]) -> Vec<PathStop> {
    let mut left: Vec<(Entity, Pos<Meters>)> = actors
        .iter()
        .filter(|actor| Some(PathStop::Actor(**actor)) != from)
        .filter_map(|actor| Some((*actor, position(world, *actor)?)))
        .collect();
    let start = match from.and_then(|from| Some((from, stop_at(world, &from)?))) {
        Some(start) => start,
        None if left.is_empty() => return Vec::new(),
        None => {
            let (first, at) = left.remove(0);
            (PathStop::Actor(first), at)
        }
    };
    let mut stops = vec![start.0];
    let mut here = start.1;
    while !left.is_empty() {
        let (index, _) = left
            .iter()
            .enumerate()
            .min_by(|(_, (_, a)), (_, (_, b))| a.distance_to(here).total_cmp(&b.distance_to(here)))
            .expect("left is not empty");
        let (actor, at) = left.swap_remove(index);
        here = at;
        stops.push(PathStop::Actor(actor));
    }
    stops
}

/// Where a stop of a path stands now.
fn stop_at(world: &World, stop: &PathStop) -> Option<Pos<Meters>> {
    match stop {
        PathStop::Actor(actor) => position(world, *actor),
        PathStop::Point(at) => Some(*at),
    }
}

/// A vfx starting at `started` on `site`, ending as its last layer does, dealt by nobody and
/// headed east.
fn instance(
    world: &World,
    vfx: VfxId,
    site: VfxSite,
    params: VfxParams,
    started: UnixMillis,
) -> VfxInstance {
    VfxInstance {
        vfx,
        site,
        part: VfxPart::Whole,
        params,
        dealer: None,
        heading: None,
        started,
        until: Some(started.after(vfx.get(world.resource::<Content>()).ends())),
        storey: Storey::GROUND,
    }
}

fn spawn_at(world: &mut World, instance: VfxInstance, at: Pos<Meters>) -> Entity {
    let area = world.resource::<WorldArea>().0;
    world
        .spawn((
            Replicated,
            Position::on(StoreyPos::new(at, instance.storey)),
            AreaTag { area },
            instance,
        ))
        .id()
}

/// A script that may show a visual effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShowsVfx;

impl ReachDef for ShowsVfx {}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.effect::<PlayVfx>("vfx");
}
