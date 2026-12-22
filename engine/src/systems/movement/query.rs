//! The points a script works out where to take an actor, and whether one end sees another.

use bevy_ecs::entity::Entity;
use bevy_ecs::world::World;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::displace::clear_between;
use super::{position, walk_of};
use crate::core::content::Content;
use crate::core::math::{Offset, Pos, Rect};
use crate::core::script::{
    Compiler, Eval, Expr, QueryDef, ScriptFault, Value, ValueType, Vocabulary,
};
use crate::core::text::LineText;
use crate::core::units::StoreyPos;
use crate::core::units::{Degrees, MeterPos, Meters};
use crate::systems::actor::{Actor, Hitbox};
use crate::systems::aim::actor;
use crate::systems::area::{self, ReachEnd};
use crate::systems::requirement::Describers;

/// Where an actor stands.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionOf {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub of: Option<Box<Expr>>,
}

/// The point `by` metres from `from` in the direction of `toward`: past `toward` when that is
/// nearer, and away from it when `by` is negative. Each is an actor or a point.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OffsetPoint {
    pub from: Box<Expr>,
    pub toward: Box<Expr>,
    pub by: Box<Expr>,
}

/// The point `by` metres ahead of where an actor faces, the way it faces turned by `turned`:
/// behind it when `by` is negative.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointAhead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub of: Option<Box<Expr>>,
    pub by: Box<Expr>,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub turned: Degrees,
}

/// The nearest ground to `point` that an actor could stand on: on what it moves over, where it
/// can walk to from where it stands.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WalkablePoint {
    pub point: Box<Expr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub of: Option<Box<Expr>>,
}

/// Whether the line of sight between two ends is clear: nothing as tall as the line stands under
/// it. An actor's end is the top of its head, a point's the ground there.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearLine {
    pub from: Box<Expr>,
    pub to: Box<Expr>,
}

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .query::<PositionOf>("position")
        .query::<OffsetPoint>("offset")
        .query::<PointAhead>("ahead_of")
        .query::<WalkablePoint>("walkable")
        .query::<ClearLine>("clear_line");
    vocabulary
        .extension::<Describers>()
        .alone::<PositionOf>(|_, d| LineText::plain(d.words().position()))
        .alone::<OffsetPoint>(|_, d| LineText::plain(d.words().offset()))
        .alone::<PointAhead>(|_, d| LineText::plain(d.words().ahead_of()))
        .alone::<WalkablePoint>(|_, d| LineText::plain(d.words().walkable()))
        .alone::<ClearLine>(|_, d| LineText::plain(d.words().clear_line()));
}

/// Compiles what `name` gives as a place: an actor, the first of several, a point, or the point
/// an area is laid at.
pub(super) fn place<'c>(
    cx: &mut Compiler<'c>,
    name: &str,
    expr: &'c Expr,
) -> Result<Eval, ScriptFault> {
    let (eval, ty) = cx.typed(expr)?;
    match ty {
        ValueType::Actor | ValueType::Actors | ValueType::Point | ValueType::Area => Ok(eval),
        other => Err(ScriptFault::new(
            "wrong type",
            format!("{name} is {}, not an actor or a point", other.name()),
        )),
    }
}

/// Where the place `value` names is on the ground.
pub(super) fn placed(world: &World, value: &Value) -> Option<Pos<Meters>> {
    placed_on(world, value).map(|place| place.pos)
}

/// Where the place `value` names is, on the storey it lies on.
pub(super) fn placed_on(world: &World, value: &Value) -> Option<StoreyPos> {
    value.as_place().or_else(|| {
        value
            .as_actors()
            .first()
            .and_then(|actor| super::standing(world, *actor))
    })
}

impl QueryDef for PositionOf {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Point)
    }

    fn reads_subject(&self) -> bool {
        self.of.is_none()
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let of = match &self.of {
            Some(of) => place(cx, "of", of)?,
            None => cx.actor(None)?,
        };
        Ok(Box::new(move |world, cx| {
            Value::Point(placed_on(world, &of(world, cx)))
        }))
    }
}

impl QueryDef for OffsetPoint {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Point)
    }

    fn reads_subject(&self) -> bool {
        false
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let from = place(cx, "from", &self.from)?;
        let toward = place(cx, "toward", &self.toward)?;
        let by = cx.expr(&self.by, ValueType::Number)?;
        Ok(Box::new(move |world, cx| {
            let ends = placed_on(world, &from(world, cx)).zip(placed(world, &toward(world, cx)));
            let by = Meters(by(world, cx).as_num());
            Value::Point(ends.map(|(from, toward)| {
                if from.pos.distance(toward) == Meters(0.0) {
                    from
                } else {
                    StoreyPos::new(from.pos.toward(toward, by), from.storey)
                }
            }))
        }))
    }
}

impl QueryDef for PointAhead {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Point)
    }

    fn reads_subject(&self) -> bool {
        self.of.is_none()
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let of = first(cx, "of", self.of.as_deref())?;
        let by = cx.expr(&self.by, ValueType::Number)?;
        let turned = self.turned.radians();
        Ok(Box::new(move |world, cx| {
            let by = by(world, cx).as_num();
            Value::Point(of(world, cx).as_actors().first().and_then(|&who| {
                let facing = f64::from(world.get::<Actor>(who)?.facing.0 + turned.0);
                let ahead = Offset::new(facing.cos(), facing.sin()) * by;
                let stands = super::standing(world, who)?;
                Some(StoreyPos::new(stands.pos + ahead, stands.storey))
            }))
        }))
    }
}

impl QueryDef for WalkablePoint {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Point)
    }

    fn reads_subject(&self) -> bool {
        self.of.is_none()
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let point = place(cx, "point", &self.point)?;
        let of = cx.actor(self.of.as_deref())?;
        Ok(Box::new(move |world, cx| {
            let content = world.resource::<Content>();
            Value::Point(actor(world, cx, &of).and_then(|who| {
                let at = placed(world, &point(world, cx))?;
                let walk = walk_of(content, world, who)?;
                let stands = position(world, who).filter(|stands| walk.walkable(*stands))?;
                let reached = walk.reach_around(stands, Rect::from_points([at]));
                let step = Meters(area::of_in(content, world, who)?.bodies.radius.0 * 2.0);
                walk.nearest_where(at, step, |spot| reached.holds(&walk, spot))
                    .map(|spot| StoreyPos::new(spot, super::storey(world, who)))
            }))
        }))
    }
}

impl QueryDef for ClearLine {
    fn static_type(&self) -> Option<ValueType> {
        Some(ValueType::Boolean)
    }

    fn reads_subject(&self) -> bool {
        false
    }

    fn is_shared(&self) -> bool {
        false
    }

    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<Eval, ScriptFault> {
        let from = place(cx, "from", &self.from)?;
        let to = place(cx, "to", &self.to)?;
        Ok(Box::new(move |world, cx| {
            let content = world.resource::<Content>();
            let (from, to) = (from(world, cx), to(world, cx));
            let end = |value: &Value| {
                let who = value.as_actors().first().copied();
                let over = who
                    .and_then(|who| world.get::<Hitbox>(who))
                    .map_or(Meters(0.0), |hitbox| hitbox.0.height);
                Some((who, placed(world, value)?, over))
            };
            let clear = end(&from).zip(end(&to)).and_then(|(from, to)| {
                let among = from.0.or(to.0).or(cx.subject)?;
                let area = area::of_in(content, world, among)?;
                // A point is taken on the storey of whoever the line is drawn for.
                let storey = super::storey(world, among);
                let end = |(who, at, over): (Option<Entity>, Pos<Meters>, Meters)| ReachEnd {
                    at: who
                        .and_then(|who| super::standing(world, who))
                        .unwrap_or(StoreyPos::new(at, storey)),
                    over,
                };
                Some(clear_between(world, area, end(from), end(to)))
            });
            Value::Bool(clear.unwrap_or(false))
        }))
    }
}

/// Compiles what `name` gives as one actor: the one named, the first of several, or the subject
/// when nothing is named.
fn first<'c>(
    cx: &mut Compiler<'c>,
    name: &str,
    expr: Option<&'c Expr>,
) -> Result<Eval, ScriptFault> {
    let Some(expr) = expr else {
        return cx.actors(None);
    };
    let (eval, ty) = cx.typed(expr)?;
    match ty {
        ValueType::Actor | ValueType::Actors => Ok(eval),
        other => Err(ScriptFault::new(
            "wrong type",
            format!("{name} is {}, not an actor", other.name()),
        )),
    }
}
