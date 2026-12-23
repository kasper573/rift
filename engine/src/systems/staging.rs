//! Scenes a bench stages on the server for a test character, through the requests its own client
//! would send, so the client only has to be watched while they play out.

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::Content;
use crate::core::math::{Pos, PosSchema};
use crate::core::script::ScriptId;
use crate::core::time::{TimeCourse, WallClock, WeatherClock};
use crate::core::units::StoreyPos;
use crate::core::units::{HourOfDay, MeterPos, Meters, Storey};
use crate::systems::actor::BodyId;
use crate::systems::area;
use crate::systems::area::Place;
use crate::systems::combat::{self, AttackRequest, Relation};
use crate::systems::mount;
use crate::systems::movement::{self, MoveRequest, MoveSeq, Position};
use crate::systems::notification::{self, notice};
use crate::systems::npc::Npc;
use crate::systems::player::{conn_player, may_command, tell_clocks};
use crate::systems::skill::casting::CastAim;
use crate::systems::{
    GameSettings, ServerClocks, WorldArea, from_client, run_day, start_clocks, stat,
};

/// Where a game server that stages scenes takes them, beside its test characters.
pub const STAGING_ROUTE: &str = "/test/stage";

/// What a server that hands out test characters takes at [`STAGING_ROUTE`], for the character
/// the asking account plays.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum Staging {
    /// Walks the character to `to` in its area.
    Walk {
        #[schemars(with = "PosSchema")]
        to: Pos<Meters>,
        /// The storey the spot is on.
        #[serde(default)]
        storey: Storey,
    },
    /// Attacks the nearest foe.
    Fight,
    /// Puts the character at `place`, in its own area or another.
    Place { place: Place },
    /// Holds the weather of the character's area at the spell of its weather named `spell`, for
    /// everyone in the area, until staged again or restored.
    Weather { spell: String },
    /// Starts the weather of the character's area on its course anew, the first spell
    /// beginning now, for everyone in the area, until staged again or restored.
    WeatherCourse,
    /// Sets the day to `hour` o'clock for everyone on the server, turning on from there or held,
    /// until staged again or restored.
    Day { hour: HourOfDay, turning: bool },
    /// Returns the day and the weather of the character's area to how the server runs them, as
    /// it started them.
    Restore,
    /// Tells the character's player the notice the step `step` of `script` sends, with nothing in the
    /// places its text leaves for the script's values.
    Notify { script: ScriptId, step: String },
    /// Seats the character on a `mount` of their own where they stand, as calling it does.
    Mount { mount: BodyId },
    /// Takes the character off their mount onto the free ground nearest them, if they ride.
    Dismount,
}

/// Stages `staging` for the character the connection `conn` plays, as its client would ask for it.
pub fn stage(world: &mut World, conn: Entity, staging: Staging) -> Result<(), String> {
    let player = conn_player(world, conn).ok_or("the connection plays no character")?;
    match staging {
        Staging::Walk { to, storey } => {
            if !may_command(world, player) {
                return Err("the character may not be commanded".to_owned());
            }
            let goal = StoreyPos::new(to, storey);
            if !movement::reaches(world, player, goal) {
                return Err(format!("the character has no way to {goal:?}"));
            }
            from_client(
                world,
                conn,
                MoveRequest {
                    pos: to,
                    storey,
                    seq: MoveSeq::default(),
                },
            );
        }
        Staging::Fight => {
            let foe = nearest(world, player, |world, npc| {
                combat::relation(world, player, npc) == Relation::Enemy
                    && !stat::is_dead(world, npc)
            })
            .ok_or("no foe in the character's area")?;
            from_client(world, conn, AttackRequest { target: foe });
        }
        Staging::Place { place } => area::warp::warp(world, player, place)
            .map_err(|refusal| refusal.plain_words(world.resource::<Content>()))?,
        Staging::Weather { spell } => {
            let area = world.resource::<WorldArea>().0;
            let kind = &area::load(world.resource::<Content>(), area).weather;
            let held = kind
                .spell_named(&spell)
                .ok_or_else(|| format!("the area's weather has no spell named {spell}"))?;
            world.insert_resource(WeatherClock(Some(TimeCourse::Held(held))));
            tell_clocks(world);
        }
        Staging::WeatherCourse => {
            let now = world.resource::<WallClock>().now;
            world.insert_resource(WeatherClock(Some(TimeCourse::Since(now))));
            tell_clocks(world);
        }
        Staging::Day { hour, turning } => {
            let cycle = world
                .resource::<Content>()
                .built::<GameSettings>()
                .daylight
                .clone()
                .ok_or("the game has no day cycle")?;
            if !(0.0..=24.0).contains(&hour.0) {
                return Err(format!("{} is no hour of the day", hour.0));
            }
            let course = if turning {
                cycle.turning_from(hour, world.resource::<WallClock>().now)
            } else {
                TimeCourse::Held(hour)
            };
            run_day(world, Some(course));
        }
        Staging::Restore => {
            let clocks = *world.resource::<ServerClocks>();
            start_clocks(world, clocks);
            tell_clocks(world);
        }
        Staging::Notify { script, step } => {
            let content = world.resource::<Content>();
            let told = notice::sent_by(content, script, &step)
                .ok_or_else(|| format!("the script has no step {step} that sends a notice"))?
                .notification(content, None, &[])
                .ok_or("the notice is said by whoever owns its script")?;
            notification::notify(world, player, None, told);
        }
        Staging::Mount { mount } if mount.get(world.resource::<Content>()).ridden.is_none() => {
            return Err("nobody can ride that body".to_owned());
        }
        Staging::Mount { mount } => mount::call(world, player, mount, CastAim::None)
            .map_err(|refusal| refusal.plain_words(world.resource::<Content>()))?,
        Staging::Dismount => mount::step_off(world, player, None)
            .map_err(|refusal| refusal.plain_words(world.resource::<Content>()))?,
    }
    Ok(())
}

fn nearest(
    world: &mut World,
    player: Entity,
    which: impl Fn(&World, Entity) -> bool,
) -> Option<Entity> {
    let at = world.get::<Position>(player)?.pos;
    let npcs: Vec<(Entity, Pos<Meters>)> = world
        .query_filtered::<(Entity, &Position), With<Npc>>()
        .iter(world)
        .map(|(npc, position)| (npc, position.pos))
        .collect();
    npcs.into_iter()
        .filter(|&(npc, _)| which(world, npc))
        .min_by(|a, b| a.1.distance(at).0.total_cmp(&b.1.distance(at).0))
        .map(|(npc, _)| npc)
}
