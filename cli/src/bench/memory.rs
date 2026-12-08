//! The memory the game's processes hold as the system sees it, and what the client holds on the GPU,
//! while the player crosses back and forth between the spawn area and the area its first warp leads
//! to, and then stands still: an area's footprint must go when the player leaves it, so once a few
//! crossings have grown the caches and pools that are sized to the busiest moment, each visit to an
//! area holds what the first did, and standing still costs nothing. Standing still may still grow
//! the GPU's mesh buffers once, to fit a mesh first seen there. Both processes hand what they free
//! back to the system at once, so each reading is what they hold rather than what an allocator is
//! still on its way to handing back, which differs from visit to visit by more than a leak would.
//! Then the player is put through a journey across places far apart, each new to them: what a
//! place's ground and scenery cost must go once the player has left it, so whatever caches the
//! journey fills, the memory levels off over its second half rather than growing with every place,
//! however far the player goes.

use std::path::Path;
use std::time::Duration;

use engine::core::content::Content;
use engine::core::render::video::VideoPreferences;
use engine::core::units::Bytes;
use engine::systems::area::Place;
use engine::systems::staging::Staging;

use super::gates::{self, Bound, Gate, GateResult, Unit};
use super::places::{arrived, away_from, settled_in_world, staged};
use super::playtest::Playtest;
use crate::server::Freeing;

// The caches and pools sized to the busiest moment fill over a varying number of crossings, the
// graphics driver's command memory slowest of all, so the visits are measured once a few round
// trips in a row grow the client by no more than the measured ones may on average: one quiet
// trip proves nothing while the pools still fill. One that never settles leaks.
const MOST_WARM_UPS: usize = 12;
const QUIET_ROUND_TRIPS: usize = 2;
const ROUND_TRIPS: usize = 2;
// Long enough, once an arrival's scenery stands, for what its loading dropped to be freed.
const SETTLE: Duration = Duration::from_secs(1);
const STILL: Duration = Duration::from_secs(10);
// What the process may keep beyond what the game holds: what its allocator holds on to, and the
// command memory the graphics driver keeps for each of wgpu's pooled command encoders at the most
// it ever recorded, which only fills up over dozens of crossings.
const PROCESS_SLACK: Slack = Slack {
    share: 0.05,
    least: Bytes(64 * 1024 * 1024),
};
// What the GPU's buffers and textures may differ by from visit to visit: a frame's draws differ.
const GPU_SLACK: Slack = Slack {
    share: 0.02,
    least: Bytes(256 * 1024),
};
// What the GPU may hold more of at one place of a journey than at another: a place's kinds bring
// their models' own pictures, which differ from place to place.
const JOURNEY_GPU_SLACK: Slack = Slack {
    share: 0.0,
    least: Bytes(40 * 1024 * 1024),
};

/// What the processes held at their busiest and how much each grew, against their gates; an
/// error where the run could not be played through or the memory never settled.
pub fn run(game: &Path, content: &Content, journey: &[Place]) -> Result<Vec<GateResult>, String> {
    let profile = tempfile::tempdir().expect("a folder for the client's profile");
    let mut me = Playtest::start(
        game,
        content,
        None,
        VideoPreferences::default(),
        profile.path(),
        Freeing::AtOnce,
    )?;
    let home = settled_in_world(&mut me);
    let mut gated = Vec::new();
    let mut held = Vec::new();
    match away_from(content, home) {
        Some(away) => gated.extend(crossings(&mut me, content, home, away, &mut held)?),
        None => println!("[memory-bench] no crossings: no warp out of the spawn area"),
    }
    gated.extend(journeyed(&mut me, journey, &mut held));
    let peak = |of: fn(&Reading) -> Bytes| {
        held.iter()
            .map(of)
            .max_by_key(|bytes| bytes.0)
            .unwrap_or_default()
            .megabytes()
    };
    gated.push(gates::SERVER_MEMORY.judge(peak(|reading| reading.server)));
    Ok(gated)
}

/// How much the memory grew as the player crossed back and forth between `home` and `away`, then
/// stood still, every reading kept in `held`; an error where the memory never settled.
fn crossings(
    me: &mut Playtest,
    content: &Content,
    home: Place,
    away: Place,
    held: &mut Vec<Reading>,
) -> Result<Vec<GateResult>, String> {
    let mut grew = Vec::new();
    let mut warm = settle(me);
    let mut warm_ups = 0;
    let mut quiet = 0;
    loop {
        if warm_ups == MOST_WARM_UPS {
            return Err(format!(
                "[memory-bench] memory never settles: client {:.0} MB after {MOST_WARM_UPS} round trips",
                warm.client.megabytes()
            ));
        }
        let before = warm;
        for place in [away, home] {
            cross_into(me, place);
            warm = settle(me);
        }
        warm_ups += 1;
        println!(
            "[memory-bench] round trip {warm_ups}: client {:.0} MB",
            warm.client.megabytes()
        );
        let allowed = PROCESS_SLACK.of(before.client).0 / ROUND_TRIPS as u64;
        quiet = if warm.client.0 <= before.client.0 + allowed {
            quiet + 1
        } else {
            0
        };
        if quiet == QUIET_ROUND_TRIPS {
            break;
        }
    }
    println!("[memory-bench] settled after {warm_ups} round trips");
    let mut visits: Vec<(Place, Reading)> = vec![(home, warm)];
    for _ in 0..ROUND_TRIPS {
        for place in [away, home] {
            cross_into(me, place);
            visits.push((place, settle(me)));
        }
    }
    let still = {
        let before = settle(me);
        me.linger(STILL);
        (before, read(me))
    };
    held.extend(visits.iter().map(|(_, reading)| *reading));
    held.extend([still.0, still.1]);
    for place in [home, away] {
        let held: Vec<Reading> = visits
            .iter()
            .filter(|(visited, _)| visited.area == place.area)
            .map(|(_, reading)| *reading)
            .collect();
        let (first, last) = (held[0], held[held.len() - 1]);
        let name = &place.area.get(content).name;
        report(&format!("{name}, visit by visit"), &held);
        grew.push(grown(
            &format!("{name}: client"),
            first.client,
            last.client,
            PROCESS_SLACK,
        ));
        grew.push(grown(
            &format!("{name}: server"),
            first.server,
            last.server,
            PROCESS_SLACK,
        ));
        grew.push(grown(
            &format!("{name}: gpu"),
            first.gpu,
            last.gpu,
            GPU_SLACK,
        ));
    }
    report(
        &format!("standing still for {STILL:?}"),
        &[still.0, still.1],
    );
    grew.push(grown(
        "standing still: client",
        still.0.client,
        still.1.client,
        PROCESS_SLACK,
    ));
    grew.push(grown(
        "standing still: server",
        still.0.server,
        still.1.server,
        PROCESS_SLACK,
    ));
    Ok(grew)
}

/// How much the memory grew over the second half of a journey through `journey`, each place new to
/// the player, every reading kept in `held`.
fn journeyed(me: &mut Playtest, journey: &[Place], held: &mut Vec<Reading>) -> Vec<GateResult> {
    let mut grew = Vec::new();
    if journey.len() >= 2 {
        let readings: Vec<Reading> = journey
            .iter()
            .map(|&place| {
                cross_into(me, place);
                settle(me)
            })
            .collect();
        report(
            &format!("a journey through {} places, place by place", journey.len()),
            &readings,
        );
        held.extend(&readings);
        let later = &readings[readings.len() / 2..];
        let peak = |of: fn(&Reading) -> Bytes| {
            later
                .iter()
                .map(of)
                .max_by_key(|bytes| bytes.0)
                .unwrap_or_default()
        };
        let halfway = later[0];
        grew.push(grown(
            "journey's second half: client",
            halfway.client,
            peak(|reading| reading.client),
            PROCESS_SLACK,
        ));
        grew.push(grown(
            "journey's second half: server",
            halfway.server,
            peak(|reading| reading.server),
            PROCESS_SLACK,
        ));
        grew.push(grown(
            "journey's second half: gpu",
            halfway.gpu,
            peak(|reading| reading.gpu),
            JOURNEY_GPU_SLACK,
        ));
    }
    grew
}

#[derive(Clone, Copy)]
struct Reading {
    client: Bytes,
    server: Bytes,
    gpu: Bytes,
}

fn cross_into(me: &mut Playtest, place: Place) {
    staged(me, Staging::Place { place });
    me.wait_until("the crossing", |snapshot| arrived(snapshot, place));
}

fn settle(me: &mut Playtest) -> Reading {
    me.wait_until("the scenery to stand", |snapshot| {
        !snapshot.scenery_standing && !snapshot.on_its_way.any()
    });
    me.linger(SETTLE);
    read(me)
}

fn read(me: &mut Playtest) -> Reading {
    Reading {
        gpu: me.snapshot().gpu_memory,
        client: me.client_memory(),
        server: me.server_memory(),
    }
}

/// How much a process grew from `first` to `last`, against the growth `allowed` of it.
fn grown(what: &str, first: Bytes, last: Bytes, allowed: Slack) -> GateResult {
    Gate {
        name: "",
        unit: Unit::Megabytes,
        bound: Bound::AtMost(allowed.of(first).megabytes()),
    }
    .judge_named(
        format!("memory growth: {what}"),
        last.megabytes() - first.megabytes(),
    )
}

/// How much a reading may grow by: a share of what was held, but never less than a floor.
#[derive(Clone, Copy)]
struct Slack {
    share: f64,
    least: Bytes,
}

impl Slack {
    fn of(self, held: Bytes) -> Bytes {
        self.least.max(Bytes((held.0 as f64 * self.share) as u64))
    }
}

fn report(what: &str, held: &[Reading]) {
    let column = |of: fn(&Reading) -> Bytes| {
        held.iter()
            .map(|reading| format!("{:.0}", of(reading).megabytes()))
            .collect::<Vec<_>>()
            .join(" ")
    };
    println!(
        "[memory-bench] {what}: client {} MB, server {} MB, gpu {} MB",
        column(|reading| reading.client),
        column(|reading| reading.server),
        column(|reading| reading.gpu)
    );
}
