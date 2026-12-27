//! The fixed bounds a bench run is held to, beside the frame criteria every scenario meets: how
//! long the game may take to load and answer, how the server may tick, how much memory each
//! process may hold, and how many bytes a player and a sync may cost. A measurement that passes its
//! bound passes whatever an earlier run measured; one that fails it fails the run. Where a cost
//! may grow with what the game authors, its bound is a rate over the authored bytes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::render::VideoPreset;

/// A measurement's bound: what it is called in the report, the unit it is told in, and the most
/// or the least it may measure.
#[derive(Clone, Copy, Debug)]
pub struct Gate {
    pub name: &'static str,
    pub unit: Unit,
    pub bound: Bound,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    AtMost(f64),
    AtLeast(f64),
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Milliseconds,
    Seconds,
    Megabytes,
    MegabytesPerSecond,
    KilobytesPerSecond,
    Bytes,
    Areas,
}

impl Unit {
    fn symbol(self) -> &'static str {
        match self {
            Unit::Milliseconds => "ms",
            Unit::Seconds => "s",
            Unit::Megabytes => "MB",
            Unit::MegabytesPerSecond => "MB/s",
            Unit::KilobytesPerSecond => "KB/s",
            Unit::Bytes => "bytes",
            Unit::Areas => "areas",
        }
    }
}

/// A measurement held to its gate.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct GateResult {
    pub name: String,
    pub unit: Unit,
    pub measured: f64,
    pub bound: Bound,
    pub passed: bool,
}

impl Gate {
    /// The most the gate lets a measurement come to, of a gate that bounds it from above.
    pub const fn most(self) -> f64 {
        match self.bound {
            Bound::AtMost(most) => most,
            Bound::AtLeast(_) => f64::INFINITY,
        }
    }

    pub fn judge(self, measured: f64) -> GateResult {
        self.judge_named(self.name.to_owned(), measured)
    }

    /// The gate held to a measurement of one of the things it bounds, named `name`.
    pub fn judge_named(self, name: String, measured: f64) -> GateResult {
        let passed = match self.bound {
            Bound::AtMost(most) => measured <= most,
            Bound::AtLeast(least) => measured >= least,
        };
        GateResult {
            name,
            unit: self.unit,
            measured,
            bound: self.bound,
            passed,
        }
    }
}

impl GateResult {
    pub fn line(&self) -> String {
        let (relation, bound) = match self.bound {
            Bound::AtMost(most) => ("at most", most),
            Bound::AtLeast(least) => ("at least", least),
        };
        let unit = self.unit.symbol();
        format!(
            "{:<44} {:>10.2} {unit:<5} ({relation} {bound:.2})  {}",
            self.name,
            self.measured,
            if self.passed { "ok" } else { "FAILED" }
        )
    }
}

const fn at_most(name: &'static str, unit: Unit, most: f64) -> Gate {
    Gate {
        name,
        unit,
        bound: Bound::AtMost(most),
    }
}

const fn at_least(name: &'static str, unit: Unit, least: f64) -> Gate {
    Gate {
        name,
        unit,
        bound: Bound::AtLeast(least),
    }
}

/// The server's mean tick at the bench's load, congested or spread.
pub const SERVER_MEAN_TICK: Gate = at_most("server: mean tick", Unit::Milliseconds, 5.0);
/// The tick the slowest hundredth of ticks take at least.
pub const SERVER_P99_TICK: Gate = at_most("server: p99 tick", Unit::Milliseconds, 10.0);
/// The slowest tick: half a tick's budget, so no tick ever runs late.
pub const SERVER_WORST_TICK: Gate = at_most("server: worst tick", Unit::Milliseconds, 16.7);
/// What the server sends each player a second at the bench's load.
pub const SERVER_BYTES_PER_PLAYER: Gate =
    at_most("server: sent per player", Unit::KilobytesPerSecond, 16.0);
/// The most copies of the spawn area the server ticks within its budget.
pub const SERVER_CAPACITY: Gate = at_least("server: capacity", Unit::Areas, 500.0);

/// The game loaded as the bench loads it, rows and areas.
pub const CONTENT_LOAD: Gate = at_most("load: content", Unit::Seconds, 1.5);
/// A server started until it takes players.
pub const SERVER_BOOT: Gate = at_most("load: server boot", Unit::Seconds, 2.0);
/// `rift check` on a game it never checked, over the game's authored bytes.
pub const CHECK_COLD: Gate = at_least("load: check, cold", Unit::MegabytesPerSecond, 100.0);
/// `rift check` again with nothing changed.
pub const CHECK_UNCHANGED: Gate = at_most("load: check again, unchanged", Unit::Seconds, 0.15);
/// `rift check` again after one file changed.
pub const CHECK_ONE_EDIT: Gate = at_most("load: check again, one file changed", Unit::Seconds, 1.0);
/// `rift ask` started until it answers its first question.
pub const ASK_COLD: Gate = at_most("load: ask, first answer", Unit::Seconds, 1.75);
/// A question to `rift ask` already running, the slowest hundredth of each kind.
pub const ASK_WARM: Gate = at_most("ask: p99", Unit::Milliseconds, 30.0);
/// Whether one spot connects to another by walking, the slowest hundredth: a search that finds
/// no way spends its whole bound before it answers.
pub const ASK_CONNECTS: Gate = at_most("ask: p99 connects", Unit::Milliseconds, 30.0);

/// The game client from its start until the player stands in the world with the scenery standing.
pub const OPENING: Gate = at_most("arrival: opening", Unit::Seconds, 8.0);
/// The player's arrival somewhere, from the move until the view is uncovered over the scenery
/// standing there.
pub const ARRIVAL: Gate = at_most("arrival", Unit::Seconds, 2.0);
/// A designer's arrival somewhere in the editor: a leap of the camera or another area opened.
pub const EDITOR_ARRIVAL: Gate = at_most("arrival: editor", Unit::Seconds, 2.5);
/// The player's arrival somewhere on a machine confined to a few cores.
pub const CONFINED_ARRIVAL: Gate = at_most("arrival: confined", Unit::Seconds, 3.0);
/// The editor from its start until the area it opens stands drawn.
pub const EDITOR_OPENING: Gate = at_most("arrival: editor opening", Unit::Seconds, 4.0);
/// The frames past the stall the editor's opening may take: its window's first picture, on which
/// the driver makes the window's swapchain and the render world first runs.
pub const EDITOR_OPENING_STALLS: u32 = 1;
/// An edit from the act until the view shows the thing edited.
pub const EDIT_SEEN: Gate = at_most("editor: edit seen", Unit::Milliseconds, 100.0);
/// An edit from the act until all that follows from it stands, is drawn and is judged.
pub const EDIT_SETTLED: Gate = at_most("editor: edit settled", Unit::Seconds, 1.0);
/// The editor's save of one edit, from asking until the files are written.
pub const EDITOR_SAVE: Gate = at_most("editor: save one edit", Unit::Seconds, 0.25);

/// What the game client holds at its busiest over its scenarios at `video`.
pub const fn client_memory(video: VideoPreset) -> Gate {
    match video {
        VideoPreset::Highest => at_most("memory: client", Unit::Megabytes, 3072.0),
        VideoPreset::Lowest => at_most("memory: client", Unit::Megabytes, 3072.0),
    }
}
/// What the game client holds on the GPU at its busiest over its scenarios at `video`.
pub const fn client_gpu_memory(video: VideoPreset) -> Gate {
    match video {
        VideoPreset::Highest => at_most("memory: client gpu", Unit::Megabytes, 2048.0),
        VideoPreset::Lowest => at_most("memory: client gpu", Unit::Megabytes, 1024.0),
    }
}
/// What the editor holds at its busiest over its scenarios at `video`.
pub const fn editor_memory(video: VideoPreset) -> Gate {
    match video {
        VideoPreset::Highest => at_most("memory: editor", Unit::Megabytes, 3072.0),
        VideoPreset::Lowest => at_most("memory: editor", Unit::Megabytes, 3072.0),
    }
}
/// What the editor holds on the GPU at its busiest over its scenarios at `video`.
pub const fn editor_gpu_memory(video: VideoPreset) -> Gate {
    match video {
        VideoPreset::Highest => at_most("memory: editor gpu", Unit::Megabytes, 2048.0),
        VideoPreset::Lowest => at_most("memory: editor gpu", Unit::Megabytes, 1024.0),
    }
}
/// What the game server holds at its busiest over the memory bench, one player playing.
pub const SERVER_MEMORY: Gate = at_most("memory: server", Unit::Megabytes, 512.0);

/// A fresh client's download of the whole game, against the game's authored bytes.
pub const FULL_SYNC: Gate = at_most(
    "sync: whole game, beyond its authored bytes",
    Unit::Bytes,
    0.0,
);
/// What a client that holds the game downloads after one file changed, beyond that file.
pub const DELTA_SYNC: Gate = at_most(
    "sync: one file changed, beyond it",
    Unit::Bytes,
    64.0 * 1024.0,
);
