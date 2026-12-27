//! How a seeded game plays out, told so that two runs compare line by line: worlds stepped on the
//! server bench's load by their own clock, and what each came to after every tick, hashed.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use bevy_ecs::entity_disabling::Disabled;
use bevy_ecs::prelude::*;
use engine::core::content::Content;
use engine::core::time::UnixMillis;
use engine::core::units::StoreyPos;
use engine::systems::GameSettings;
use engine::systems::actor;
use engine::systems::area::spawned::SpawnedObject;
use engine::systems::area::{AreaDef, AreaId};
use engine::systems::item::{DroppedItem, Inventory};
use engine::systems::movement::Position;
use engine::systems::player::PlayedBy;
use engine::systems::quest::{QuestId, QuestLog};
use engine::systems::resource;
use engine::systems::stat::{self, Stats};
use engine::systems::status::Statuses;
use engine::systems::worlds::{WorldName, Worlds};

use super::sim::{self, Bench, Layout, WorldAt};
use crate::server::SEED;

/// What to play out, and where to tell it.
pub struct Replay<'a> {
    pub ticks: usize,
    /// Each played from a fresh start; the bench's own seed when none is given.
    pub seeds: &'a [u64],
    /// The areas played in, by their paths in the game folder; the initial spawn's when none is
    /// given.
    pub areas: &'a [String],
    /// The file told to, or stdout.
    pub out: Option<&'a Path>,
}

/// Steps the worlds of `replay` for its ticks from each of its seeds, counted from when the ground
/// within reach of the players is held and alive, and writes a line for each tick and world: the
/// seed, the tick, the world's area, then the hashes of its positions, health, statuses, bags and
/// quests, with tabs between.
pub fn run(content: &Content, replay: &Replay) -> Result<(), String> {
    let worlds = worlds(content, replay.areas)?;
    let mut out: Box<dyn Write> = match replay.out {
        Some(path) => {
            let file =
                File::create(path).map_err(|error| format!("{}: {error}", path.display()))?;
            Box::new(BufWriter::new(file))
        }
        None => Box::new(BufWriter::new(io::stdout().lock())),
    };
    let seeds = match replay.seeds {
        [] => &[SEED],
        seeds => seeds,
    };
    for &seed in seeds {
        play_out(content, &worlds, seed, replay.ticks, &mut out)
            .map_err(|error| format!("the replay is written: {error}"))?;
    }
    out.flush()
        .map_err(|error| format!("the replay is written: {error}"))
}

fn play_out(
    content: &Content,
    worlds: &[WorldAt],
    seed: u64,
    ticks: usize,
    out: &mut dyn Write,
) -> io::Result<()> {
    let mut bench = Bench::of(worlds, seed, Layout::AtHomes, content);
    bench.connect();
    sim::hold_ground(&mut bench, |bench| {
        super::step(bench);
    });
    let mut made = vec![Made::default(); worlds.len()];
    for tick in 1..=ticks {
        super::step(&mut bench);
        for ((area, world), made) in bench.worlds().zip(&mut made) {
            let told = Told::of(world, content, made);
            writeln!(
                out,
                "{seed}\t{tick}\t{}\t{}\t{}\t{}\t{}\t{}",
                area.get(content).name,
                hash(told.positions),
                hash(told.health),
                hash(told.statuses),
                hash(told.bags),
                hash(told.quests),
            )?;
        }
    }
    Ok(())
}

/// The worlds of the areas at `paths`, each told apart as the server tells it from its others.
fn worlds(content: &Content, paths: &[String]) -> Result<Vec<WorldAt>, String> {
    let areas: Vec<AreaId> = if paths.is_empty() {
        vec![content.built::<GameSettings>().start.area]
    } else {
        paths
            .iter()
            .map(|path| {
                content
                    .by_path::<AreaDef>(path)
                    .ok_or_else(|| format!("the game has no area {path}"))
            })
            .collect::<Result<_, _>>()?
    };
    let server = Worlds::of(content);
    Ok(areas
        .into_iter()
        .map(|area| WorldAt {
            area,
            ordinal: server.ordinal(WorldName::shared(area)),
        })
        .collect())
}

/// Everything of a world that is hashed, a line for each thing that has any of it: what the thing
/// is, where it was made, and what it has, every number to the bit. Nothing is told by an id, as
/// ids follow the names of files and the order things came to be in.
#[derive(Default)]
struct Told {
    positions: Vec<String>,
    health: Vec<String>,
    statuses: Vec<String>,
    bags: Vec<String>,
    quests: Vec<String>,
}

/// Where each thing of a world was first seen to stand.
type Made = HashMap<Entity, StoreyPos>;

impl Told {
    /// What `world` holds now, `made` telling where each thing of it was made and kept up with
    /// what came and went.
    fn of(world: &mut World, content: &Content, made: &mut Made) -> Told {
        let mut told = Told::default();
        // What sleeps is as much of the world as what is awake.
        let things: Vec<(Entity, StoreyPos)> = world
            .query_filtered::<(Entity, &Position), Allow<Disabled>>()
            .iter(world)
            .map(|(thing, position)| (thing, position.stands()))
            .collect();
        *made = things
            .iter()
            .map(|(thing, at)| (*thing, made.get(thing).copied().unwrap_or(*at)))
            .collect();
        for (thing, at) in things {
            let who = named(world, content, thing, made[&thing]);
            told.positions.push(format!("{who} at {}", spot(at)));
            if world.get::<Stats>(thing).is_some() {
                let health = stat::current_health(world, thing).to_bits();
                told.health.push(format!("{who} has {health:x}"));
            }
            if let Some(statuses) = world.get::<Statuses>(thing) {
                told.statuses.push(format!(
                    "{who} under {}",
                    listed(&statuses.0, |status| format!(
                        "{:?} {:x} {} {}",
                        status.effect.get(content).name,
                        status.power.to_bits(),
                        status.since.0,
                        moment(status.until),
                    ))
                ));
            }
            if let Some(bag) = world.get::<Inventory>(thing) {
                told.bags.push(format!(
                    "{who} carries {}",
                    listed(&bag.slots, |slot| slot.map_or_else(
                        || "nothing".to_owned(),
                        |stack| format!("{} {:?}", stack.count, stack.item.get(content).name),
                    ))
                ));
            }
            if let Some(log) = world.get::<QuestLog>(thing) {
                told.quests
                    .push(format!("{who} is on {}", quests(content, log)));
            }
        }
        told
    }
}

/// What `thing` is, with where it was `made`: a character by the client playing it instead, as
/// many may play one of a name from one spot.
fn named(world: &World, content: &Content, thing: Entity, made: StoreyPos) -> String {
    if let Some(played) = world.get::<PlayedBy>(thing) {
        return format!("{:?} of {}", actor::called(world, thing), played.client.0);
    }
    let name = if let Some(item) = world.get::<DroppedItem>(thing) {
        Some(item.item.get(content).name.to_string())
    } else if let Some(resource) = world.get::<resource::Resource>(thing) {
        resource::harvest(content, resource.def).map(|harvest| harvest.name.to_string())
    } else if let Some(object) = world.get::<SpawnedObject>(thing) {
        object
            .prop
            .get(content)
            .used
            .as_ref()
            .and_then(|used| used.title.as_ref().map(ToString::to_string))
    } else {
        actor::called(world, thing)
    };
    format!("{name:?} of {}", spot(made))
}

fn quests(content: &Content, log: &QuestLog) -> String {
    let title = |quest: &QuestId| format!("{:?}", quest.get(content).name);
    let active = listed(&log.active, |active| {
        format!(
            "{} {:?} {} {} {:?}",
            title(&active.quest),
            active.counts,
            moment(active.deadline),
            active.dry_kills,
            active.decided,
        )
    });
    let finished = listed(&log.finished, |finished| {
        format!(
            "{} {:?} {:?} {} {}",
            title(&finished.quest),
            finished.result,
            finished.day,
            moment(finished.resets_at),
            finished.offered_again,
        )
    });
    format!(
        "{active}; done {finished}; tracked {}; ready {}",
        listed(&log.tracked, title),
        listed(&log.told_ready, title),
    )
}

fn spot(at: StoreyPos) -> String {
    format!(
        "{:x} {:x} {}",
        at.pos.x.to_bits(),
        at.pos.y.to_bits(),
        at.storey.0
    )
}

fn moment(at: Option<UnixMillis>) -> String {
    at.map_or_else(|| "never".to_owned(), |at| at.0.to_string())
}

fn listed<T>(of: &[T], told: impl Fn(&T) -> String) -> String {
    of.iter().map(told).collect::<Vec<_>>().join(", ")
}

/// The hash of `lines`, in the order of what they say.
fn hash(mut lines: Vec<String>) -> String {
    lines.sort_unstable();
    let hash = blake3::hash(lines.join("\n").as_bytes());
    hash.to_hex()[..HASH_DIGITS].to_owned()
}

/// How much of a hash is told: enough that two worlds that differ never share one.
const HASH_DIGITS: usize = 16;
