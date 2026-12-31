use std::collections::HashMap;
use std::sync::Mutex;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use bevy::prelude::*;

use crate::core::audio::playback::SfxId;
use crate::core::content::{
    AudioRef, Content, ContentFile, ContentId, ContentProblem, ImageRef, RowCheck, SchemaMark,
    nearest, read_word, serial,
};
use crate::core::math::{Pos, Rect, Rgb, Rng, Within};
use crate::core::render::world::clouds::{CloudCover, CloudDrift, Cover};
use crate::core::render::world::sky::Daylight;
use crate::core::time::{
    self, DayClock, TimeCourse, UnixMillis, WallClock, WeatherClock, server_now,
};
use crate::core::units::{
    Celsius, DayHours, Degrees, GROUND_ORIGIN, HourOfDay, MeterSize, Meters, Seconds,
};
use crate::core::vfx::ShaderUse;
use crate::systems::area::heavens::NEAREST_SHELL;
use crate::systems::area::sky::{self, Sky};
use crate::systems::area::{AreaId, AreaReads};
use crate::systems::launch::{ServerDay, ServerDaylight};
use crate::systems::liquid::ripples::{RIPPLE_CELL, RippleSource};
use crate::systems::{GameSettings, WorldArea};

pub type WeatherId = ContentId<WeatherDef>;

/// How many shells rain is drawn on round the eye at most, each over the whole picture.
pub const MAX_RAIN_SHELLS: usize = 6;

/// The weather of a moment: its wind, how much cloud covers the sky, how much water the cloud
/// holds, how hard it rains under the cloud that holds water and how often lightning strikes. What
/// grows and hangs in the area sways with the wind, the clouds drift with it and cast their
/// shadows, the sky and the light dim under them, the more so the wetter they are, rain falls
/// where cloud holding water drifts over, and shaders read all of it through the engine.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Weather {
    pub wind: Wind,
    /// 0 no cloud, 1 wholly clouded over.
    pub clouds: f32,
    /// 0 soft white fair-weather cloud, 1 dark storm cloud.
    pub water: f32,
    /// 0 no rain, 1 a cloudburst, under the cloud that holds the most water.
    pub rain: f32,
    /// How many times a minute lightning strikes somewhere in sight, thunder rolling after.
    pub lightning: f32,
}

/// The weather an area turns through: spells of weather, each lasting a while and giving way, over
/// `turns`, to one of the spells that may follow it, by their shares. Its course starts at the
/// first spell as the server starts and runs alike on every client, the course `seed` sets; a
/// server that holds the weather still keeps the first spell. With `patches`, the area is laid out
/// in square regions that wide, each running a course of its own, which comes only to the spells
/// whose bounds its air and its ground lie within, and the weather anywhere is the regions' round
/// it, blended by how near their middles lie; without, the whole area runs one course. Its rain
/// falls as `rain` says, as snow where the air is cold enough as `snow` does, and lightning
/// strikes as `lightning` does; without them it can't.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherDef {
    /// The kinds of weather the area turns through. Its course starts at the first.
    pub spells: Vec<Spell>,
    /// How long one spell takes to turn into the next.
    pub turns: Seconds,
    /// How wide the square regions are that each run weather of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("one weather everywhere"))]
    pub patches: Option<Meters>,
    /// Changes the order and length of spells that come about.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_u64")]
    pub seed: u64,
    /// How rain falls here. None is seen without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rain: Option<Rainfall>,
    /// How snow falls here where the air is cold enough. Rain falls as rain without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snow: Option<Snowfall>,
    /// How lightning strikes here. None is seen without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lightning: Option<Lightning>,
}

/// How an area's snow falls: wherever its rain would fall, as snow where the air lies colder than
/// `below`, and as rain and snow mixed through the `mixes` degrees warmer, rain alone past them;
/// drawn round the eye by a shader of the rain stage, on a shell at each
/// distance of `shells`; lying on the ground wholly after `settles` of the heaviest fall, and
/// melting off it over `melts` once none falls; and sounding as `sounds`
/// say, by how hard it snows.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Snowfall {
    /// What draws the falling snow.
    pub drawn_by: ShaderUse,
    /// The distances from the eye at which snow is drawn.
    pub shells: Vec<Meters>,
    /// The air temperature under which all that falls is snow.
    pub below: Celsius,
    /// Over how many degrees warmer it falls as rain and snow mixed.
    pub mixes: Celsius,
    /// How long the heaviest fall takes to cover the ground.
    pub settles: Seconds,
    /// How long lying snow takes to melt once none falls.
    pub melts: Seconds,
    /// The color lying snow covers the ground in.
    pub cover: Rgb,
    /// What the snow sounds like, by how hard it falls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<FallSound>,
}

impl Snowfall {
    /// How much of what falls through air `warmth` warm falls as snow, 0 none to 1 all of it.
    pub fn share(&self, warmth: Celsius) -> f32 {
        if self.mixes.0 <= 0.0 {
            return if warmth.0 < self.below.0 { 1.0 } else { 0.0 };
        }
        1.0 - ((warmth.0 - self.below.0) / self.mixes.0).clamp(0.0, 1.0)
    }
}

/// How an area's rain falls: from the clouds that hold water, carried `slant` metres downwind for
/// every metre it falls in a full wind, so it lands downwind of the cloud it falls from; drawn
/// round the eye by a shader of the rain stage, on a shell at each distance
/// of `shells`; the ground soaking through over `wets` of a cloudburst and drying over `dries` once
/// the rain stops; breaking the liquid it strikes as `ripples` tell, a drop `every` so often on
/// each patch of liquid `scatter` wide in a cloudburst and fewer in lighter rain, or leaving it
/// as it is without them; and sounding as `sounds` say.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Rainfall {
    /// What draws the falling rain.
    pub drawn_by: ShaderUse,
    /// The distances from the eye at which rain is drawn.
    pub shells: Vec<Meters>,
    /// How far rain drifts downwind for every metre it falls in a full wind.
    pub slant: f32,
    /// How long a cloudburst takes to soak the ground through.
    pub wets: Seconds,
    /// How long soaked ground takes to dry once the rain stops.
    pub dries: Seconds,
    /// How drops break the liquid they strike. It is left as it is without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ripples: Option<RippleSource>,
    /// What the rain sounds like, by how hard it falls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<FallSound>,
}

/// How lightning strikes: lighting the world, for a moment, `flash` times as brightly as the open
/// sky lights it by day where it strikes within `near`, fainter the further off; its thunder
/// following at the speed of sound, the `clap` of a strike close by, sharp and soon lost to the
/// air, and the `roll` that carries. Both play as loud as their clips for a strike within `near`.
/// Further off the clap falls away with the square of the distance and the roll with its root,
/// fading to nothing at `reach`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Lightning {
    /// How brightly a close strike lights the world, against the open sky by day.
    pub flash: f32,
    /// The sharp crack of a strike close by, soon lost with distance.
    pub clap: SfxId,
    /// The rumble that carries far.
    pub roll: SfxId,
    /// How close a strike must be to be seen and heard at full strength.
    pub near: Meters,
    /// How far off a strike's rumble fades to nothing.
    pub reach: Meters,
}

/// How the thunder of one strike is heard: how loud its clap and its roll, 0 silent to 1 as loud
/// as their clips, and how long after the flash.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThunderHeard {
    pub clap: f32,
    pub roll: f32,
    pub after: Seconds,
}

impl Lightning {
    /// How fast its thunder travels, in metres a second.
    const SPEED: f64 = 343.0;

    /// How near a strike `away` is: 1 within `near`, falling away with the distance.
    pub fn nearness(&self, away: Meters) -> f32 {
        (self.near.0 / away.0.max(f64::EPSILON)).min(1.0) as f32
    }

    pub fn heard(&self, away: Meters) -> ThunderHeard {
        let nearness = self.nearness(away);
        let carried =
            (1.0 - (away.0 - self.near.0) / (self.reach.0 - self.near.0)).clamp(0.0, 1.0) as f32;
        ThunderHeard {
            clap: nearness * nearness,
            roll: nearness.sqrt() * carried,
            after: Seconds((away.0 / Lightning::SPEED) as f32),
        }
    }
}

/// A spell of weather: what it is called, its weather, how long it lasts at the shortest and the
/// longest, and the spells that may follow it, each by its name with its share; with none, it
/// holds for good. It comes `only_where` a region's air and ground lie within its bounds.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spell {
    /// What the spell is called. Other spells follow it by this name.
    pub name: String,
    /// The wind that blows.
    #[schemars(extend("default" = Wind::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub wind: Wind,
    /// 0 no cloud, 1 wholly clouded over.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub clouds: f32,
    /// 0 soft white fair-weather cloud, 1 dark storm cloud.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub water: f32,
    /// 0 no rain, 1 a cloudburst, under the cloud that holds the most water.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub rain: f32,
    /// How many times a minute lightning strikes somewhere in sight, thunder rolling after.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub lightning: f32,
    /// How long the spell holds before another follows. One that nothing follows holds for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("for good"))]
    pub lasts: Option<SpellLength>,
    /// The spells that may follow it. With none, it holds for good.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<NextSpell>,
    /// Where the spell may come, by how warm the air and how wet the ground is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_where: Option<SpellBounds>,
}

impl Spell {
    pub fn weather(&self) -> Weather {
        Weather {
            wind: self.wind,
            clouds: self.clouds,
            water: self.water,
            rain: self.rain,
            lightning: self.lightning,
        }
    }

    /// How long it lasts, which nothing reads of a spell that holds for good.
    fn length(&self) -> SpellLength {
        self.lasts.unwrap_or(SpellLength {
            shortest: Seconds(3600.0),
            longest: Seconds(3600.0),
        })
    }
}

/// Where a spell may come: over a region whose air lies within `warmth`, at its ground, and whose
/// ground lies within `wetness`, its share of the downpour, 0 none to 1 all of it. A bound on what
/// the area doesn't tell holds everywhere.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpellBounds {
    /// How warm the air is where the spell may come.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("any warmth"))]
    pub warmth: Option<Within<Celsius>>,
    /// How wet the ground is where the spell may come, from 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("any ground"))]
    pub wetness: Option<Within<f32>>,
}

impl SpellBounds {
    /// Whether the bounds hold over a region of `climate`.
    pub fn hold(&self, climate: &RegionClimate) -> bool {
        let held = |bounds: Option<Within<f32>>, value: Option<f32>| {
            bounds
                .zip(value)
                .is_none_or(|(bounds, value)| bounds.holds(f64::from(value), f64::from))
        };
        held(
            self.warmth.map(|warmth| Within {
                from: warmth.from.map(|from| from.0),
                to: warmth.to.map(|to| to.0),
            }),
            climate.warmth.map(|warmth| warmth.0),
        ) && held(self.wetness, climate.wetness)
    }
}

/// One of the square regions an area's weather lays it out in, by its column and row from the
/// ground's corner; the whole area where the weather lays out none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WeatherRegion {
    pub column: i64,
    pub row: i64,
}

/// How warm the air lies over a region's ground and how wet its ground lies, as the spells that
/// may come over it ask: none where the area doesn't tell.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RegionClimate {
    pub warmth: Option<Celsius>,
    pub wetness: Option<f32>,
}

/// A region, and the climate its course runs in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClimateRegion {
    pub at: WeatherRegion,
    pub climate: RegionClimate,
}

impl ClimateRegion {
    /// The only region of a weather that lays out none, where every spell may come.
    pub fn whole() -> ClimateRegion {
        ClimateRegion {
            at: WeatherRegion { column: 0, row: 0 },
            climate: RegionClimate::default(),
        }
    }
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "[Seconds; 2]", into = "[Seconds; 2]")]
#[schemars(with = "[Seconds; 2]")]
pub struct SpellLength {
    /// The least time it lasts.
    pub shortest: Seconds,
    /// The most time it lasts.
    pub longest: Seconds,
}

crate::two_ends!(SpellLength { shortest, longest }: Seconds);

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextSpell {
    /// The name of the spell that may follow.
    pub spell: String,
    /// How likely it is to follow, against the other spells listed.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub share: f32,
}

/// A sound of what falls, rain or snow: loudest where it falls `falls`
/// hard, 0 to 1, fading out toward the next sound's either way, at `volume`, and silent where
/// nothing falls.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallSound {
    /// The loop that plays.
    pub sound: AudioRef,
    /// How hard it must be falling for this sound to be loudest, from 0 to 1.
    pub falls: f32,
    /// How loud it plays at its loudest.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub volume: f32,
}

/// Where a weather's course stands: the spell under way, which one follows it, when it began and
/// when it gives way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpellCourse {
    step: u64,
    spell: usize,
    next: usize,
    began: UnixMillis,
    ends: UnixMillis,
}

/// A game's day and night: a world starts at `start` o'clock and the whole cycle turns once every
/// `day_length` of real time from then on, through its `times` in their order.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct DayCycle {
    /// How long a whole day of the game lasts in real time.
    pub day_length: Seconds,
    #[schemars(title = "A new world starts at")]
    pub start: HourOfDay,
    /// The times the day is divided into, in the order they come. Without any the day has its
    /// clock and nothing can follow a time of it.
    #[schemars(transform = SchemaMark::DayTimes.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Blank.with("no times of its own"))]
    #[schemars(title = "Times of day")]
    pub times: Vec<TimeOfDay>,
}

/// A time of the game's day: it begins `from` o'clock and holds until the next of the day's times
/// begins, the last past midnight into the first. It comes over `eases`, half before `from` and
/// half after, as the one before it goes. Its `color` and `icon` are how the game shows it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeOfDay {
    pub name: TimeOfDayName,
    pub from: HourOfDay,
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "DayHours::is_zero")]
    pub eases: DayHours,
    pub color: Rgb,
    /// The picture that stands for it.
    pub icon: ImageRef,
}

/// One of the game's times of day, by its name.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
#[schemars(transform = SchemaMark::TimeOfDay.with(true))]
pub struct TimeOfDayName(pub String);

/// The kind its words are of.
pub(super) const TIME_OF_DAY: &str = "time of day";

impl<'de> Deserialize<'de> for TimeOfDayName {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<TimeOfDayName, D::Error> {
        read_word(TIME_OF_DAY, from).map(TimeOfDayName)
    }
}

impl DayCycle {
    /// How the day runs for a world starting `now` on a server running it as `day` says.
    pub fn course(&self, day: ServerDay, now: UnixMillis) -> TimeCourse<HourOfDay> {
        match day.daylight {
            ServerDaylight::Turning => self.turning_from(day.hour.unwrap_or(self.start), now),
            ServerDaylight::Still => TimeCourse::Held(self.start),
            ServerDaylight::Fixed => {
                TimeCourse::Held(day.hour.expect("a fixed daylight names its hour"))
            }
        }
    }

    /// The day turning on from `hour` o'clock at `now`, whenever that is: a day that would have
    /// begun before the epoch, as far back as an instant goes, is told from its next midnight.
    pub fn turning_from(&self, hour: HourOfDay, now: UnixMillis) -> TimeCourse<HourOfDay> {
        let begun = Seconds(hour.share() * self.day_length.0);
        TimeCourse::Since(if now.since(UnixMillis(0)) >= begun {
            now.before(begun)
        } else {
            now.after(self.day_length - begun)
        })
    }

    /// The hour of the day at `now` on a day running its `course`, before its midnight as after.
    pub fn hour(&self, course: TimeCourse<HourOfDay>, now: UnixMillis) -> HourOfDay {
        match course {
            TimeCourse::Since(midnight) => {
                let run = now.since(midnight) - midnight.since(now);
                HourOfDay(run.0.rem_euclid(self.day_length.0) / self.day_length.0 * 24.0)
            }
            TimeCourse::Held(hour) => hour,
        }
    }

    /// The time of day that holds at `hour`, when the game names any.
    pub fn time_at(&self, hour: HourOfDay) -> Option<&TimeOfDay> {
        self.holding(hour).map(|at| &self.times[at])
    }

    /// The hour halfway through `time`, one of the day's.
    pub fn middle_of(&self, time: &TimeOfDay) -> HourOfDay {
        let at = self.times.iter().position(|other| other.name == time.name);
        let lasts = at.map_or(DayHours(0.0), |at| self.lasts(at));
        HourOfDay::wrapped(time.from.0 + lasts.0 / 2.0)
    }

    /// How much of the time named `time` has come at `hour`, 0 to 1; the shares of all the day's
    /// times add up to 1.
    pub fn share(&self, time: &TimeOfDayName, hour: HourOfDay) -> f32 {
        let Some(at) = self.holding(hour) else {
            return 0.0;
        };
        let count = self.times.len();
        let (before, after) = ((at + count - 1) % count, (at + 1) % count);
        let (holds, next) = (&self.times[at], &self.times[after]);
        let named = |index: usize| self.times[index].name == *time;
        if count == 1 {
            return if named(at) { 1.0 } else { 0.0 };
        }
        let come = HourOfDay::wrapped(hour.0).since(holds.from).0;
        let left = next.from.since(HourOfDay::wrapped(hour.0)).0;
        let (held, other) = if come < holds.eases.0 / 2.0 {
            (0.5 + come / holds.eases.0, before)
        } else if left < next.eases.0 / 2.0 {
            (0.5 + left / next.eases.0, after)
        } else {
            (1.0, at)
        };
        if named(at) {
            held
        } else if named(other) {
            1.0 - held
        } else {
            0.0
        }
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/day_length"),
            self.day_length.0,
            1.0,
            86_400.0,
            "real seconds a day lasts",
        );
        cx.range(
            format!("{pointer}/start"),
            self.start.0,
            0.0,
            24.0,
            "o'clock",
        );
        for (index, time) in self.times.iter().enumerate() {
            let at = format!("{pointer}/times/{index}");
            cx.text(format!("{at}/name"), &time.name.0, 1, 40);
            if !(0.0..24.0).contains(&time.from.0) {
                cx.error(
                    format!("{at}/from"),
                    "out of range",
                    time.from.0,
                    "o'clock 0 up to 24",
                );
            }
            if self.times[..index]
                .iter()
                .any(|other| other.name == time.name)
            {
                cx.error(
                    format!("{at}/name"),
                    "duplicate name",
                    &time.name.0,
                    "each time of day to have a name of its own",
                );
            }
            let earlier = &self.times[(index + self.times.len() - 1) % self.times.len()];
            if index > 0 && time.from == earlier.from {
                cx.error(
                    format!("{at}/from"),
                    "same hour",
                    format!(
                        "{} and {} both begin at {}",
                        earlier.name.0, time.name.0, time.from.0
                    ),
                    "each time of day to begin at its own hour",
                );
            } else if index > 0 && time.from < earlier.from {
                cx.error(
                    format!("{at}/from"),
                    "out of order",
                    format!(
                        "{} from {} after {} from {}",
                        time.name.0, time.from.0, earlier.name.0, earlier.from.0
                    ),
                    "the times of day in the order of their hours",
                );
            }
            cx.range(
                format!("{at}/eases"),
                time.eases.0,
                0.0,
                self.lasts(index).0.min(self.lasts_before(index).0),
                "hours, at most what the time and the one before it last",
            );
        }
    }

    /// Refuses a `name` that is none of the day's times, saying the nearest of them.
    pub fn check_named(
        daylight: Option<&DayCycle>,
        pointer: impl Into<String>,
        name: &TimeOfDayName,
        cx: &mut RowCheck,
    ) {
        if let Some(problem) = DayCycle::unknown_time(daylight, name) {
            cx.problem(pointer, problem);
        }
    }

    /// What is wrong with `name` when it is none of the day's times.
    pub fn unknown_time(
        daylight: Option<&DayCycle>,
        name: &TimeOfDayName,
    ) -> Option<ContentProblem> {
        let names: Vec<&String> = daylight
            .iter()
            .flat_map(|cycle| &cycle.times)
            .map(|time| &time.name.0)
            .collect();
        (!names.contains(&&name.0)).then(|| {
            ContentProblem::new(
                "unknown time of day",
                &name.0,
                "the name of one of the game's times of day",
            )
            .near(nearest(names, &name.0))
        })
    }

    fn holding(&self, hour: HourOfDay) -> Option<usize> {
        let hour = HourOfDay::wrapped(hour.0);
        self.times
            .iter()
            .rposition(|time| time.from <= hour)
            .or(self.times.len().checked_sub(1))
    }

    fn lasts(&self, index: usize) -> DayHours {
        let next = &self.times[(index + 1) % self.times.len()];
        match self.times.len() {
            1 => DayHours(24.0),
            _ => next.from.since(self.times[index].from),
        }
    }

    fn lasts_before(&self, index: usize) -> DayHours {
        self.lasts((index + self.times.len() - 1) % self.times.len())
    }
}

/// Keeps the client's daylight at the game's hour, or fixed for a game without a day cycle or
/// before the server has told the time.
pub fn tell_time(world: &mut World) {
    let hour = || {
        let cycle = world
            .resource::<Content>()
            .built::<GameSettings>()
            .daylight
            .as_ref()?;
        let course = world.resource::<DayClock>().0?;
        Some(cycle.hour(course, server_now(world)?))
    };
    let now = hour().map_or(Daylight::Fixed, Daylight::Hour);
    world.resource_mut::<Daylight>().set_if_neq(now);
}

/// Where each region of the shown area stands along its course, so each frame walks on from the
/// last; nowhere along it where the server holds the weather at a spell.
#[derive(Resource, Default)]
pub struct ShownCourses(Option<(AreaId, Courses)>);

/// Where each region's course stood when last asked, so asking again walks on from there: the
/// courses of the regions round where the weather was asked lately, and as many as the clouds'
/// cover last asked of beside them.
#[derive(Clone, Debug, Default)]
pub struct Courses {
    walked: HashMap<WeatherRegion, SpellCourse>,
    covered: usize,
}

/// How many regions' courses are kept round where the weather was asked lately.
const COURSES_KEPT: usize = 64;

impl Courses {
    /// The weather at `at` over the area read at `now` on `course`: the weather of each region round it,
    /// its course walked on to `now`, blended by how near their middles lie; the spell held
    /// everywhere on a held course.
    pub fn weather_at(
        &mut self,
        on: AreaReads<'_>,
        course: TimeCourse<usize>,
        now: UnixMillis,
        at: Pos<Meters>,
    ) -> Weather {
        on.area()
            .weather
            .regions_round(at)
            .blend(|region| self.region_weather(on, course, now, region))
    }

    /// How cloud covers the sky over the ground of the area read at `now` on `course`, as far as `reach`
    /// round `around`: each region's own cover at its middle, blended between them as the weather
    /// is, so every stretch of ground is covered as the weather over it has it.
    pub fn cloud_cover(
        &mut self,
        on: AreaReads<'_>,
        course: TimeCourse<usize>,
        now: UnixMillis,
        around: Pos<Meters>,
        reach: Meters,
    ) -> CloudCover {
        let Some(wide) = on
            .area()
            .weather
            .patches
            .filter(|_| matches!(course, TimeCourse::Since(_)))
        else {
            return self.weather_at(on, course, now, around).cloud_cover();
        };
        let middles = |at: f64, origin: f64| {
            let place = |value: f64| (value - origin) / wide.0 - 0.5;
            (
                place(at - reach.0).floor() as i64,
                place(at + reach.0).ceil() as i64,
            )
        };
        let (west, east) = middles(around.x, GROUND_ORIGIN.x);
        let (north, south) = middles(around.y, GROUND_ORIGIN.y);
        let regions: Vec<WeatherRegion> = (north..=south)
            .flat_map(|row| (west..=east).map(move |column| WeatherRegion { column, row }))
            .collect();
        self.covered = regions.len();
        let covers = regions
            .into_iter()
            .map(|region| self.region_weather(on, course, now, region).cover())
            .collect();
        let middle = |index: i64, origin: f64| origin + (index as f64 + 0.5) * wide.0;
        CloudCover {
            first: Pos::new(
                middle(west, GROUND_ORIGIN.x),
                middle(north, GROUND_ORIGIN.y),
            ),
            spacing: wide,
            columns: (east - west + 1) as usize,
            covers,
        }
    }

    /// The weather over `region` of the area read at `now` on `course`, its course walked on to `now`;
    /// the spell held everywhere on a held course.
    pub fn region_weather(
        &mut self,
        on: AreaReads<'_>,
        course: TimeCourse<usize>,
        now: UnixMillis,
        region: WeatherRegion,
    ) -> Weather {
        if let TimeCourse::Held(spell) = course {
            return on.area().weather.held(spell);
        }
        let along = self.along(on, course, now, region);
        on.area().weather.weather_at(along, now)
    }

    /// The spell under way over the region nearest `at`, by its place among the weather's spells.
    pub fn spell_at(
        &mut self,
        on: AreaReads<'_>,
        course: TimeCourse<usize>,
        now: UnixMillis,
        at: Pos<Meters>,
    ) -> usize {
        match course {
            TimeCourse::Held(spell) => spell,
            TimeCourse::Since(_) => {
                let region = on.area().weather.region_holding(at);
                self.along(on, course, now, region)
                    .map_or(0, |along| along.spell())
            }
        }
    }

    fn along(
        &mut self,
        on: AreaReads<'_>,
        course: TimeCourse<usize>,
        now: UnixMillis,
        region: WeatherRegion,
    ) -> Option<SpellCourse> {
        let known = on.knows_region(region);
        let region = on.weather_region(region);
        let along = on.area().weather.course_at(
            course,
            now,
            self.walked.get(&region.at).copied(),
            &region,
        )?;
        // A course walked on by a climate only made do with would keep what it came to by it.
        if !known {
            return Some(along);
        }
        if self.walked.len() >= COURSES_KEPT + self.covered && !self.walked.contains_key(&region.at)
        {
            self.walked.clear();
        }
        self.walked.insert(region.at, along);
        Some(along)
    }
}

/// The regions whose weather makes the weather at a place: the one region of a weather that lays
/// out none, or the four whose middles lie round it, north-west, north-east, south-west and
/// south-east, the place lying `across` of the way east from the western pair's middles to the
/// eastern's and `down` of the way south.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RegionsRound {
    One(WeatherRegion),
    Four {
        corners: [WeatherRegion; 4],
        across: f32,
        down: f32,
    },
}

impl RegionsRound {
    /// The weather `weather` says over each of the regions, blended by how near their middles
    /// lie.
    pub fn blend(self, mut weather: impl FnMut(WeatherRegion) -> Weather) -> Weather {
        match self {
            RegionsRound::One(region) => weather(region),
            RegionsRound::Four {
                corners,
                across,
                down,
            } => {
                let [north_west, north_east, south_west, south_east] = corners.map(weather);
                let north = north_west.toward(&north_east, across);
                let south = south_west.toward(&south_east, across);
                north.toward(&south, down)
            }
        }
    }
}

/// Where each region of the shown `area` stood along its course when the client last asked, for
/// work off the main thread to walk on from; none while another area is shown.
pub fn shown_courses(world: &World, area: AreaId) -> Option<Courses> {
    world
        .get_resource::<ShownCourses>()?
        .0
        .as_ref()
        .filter(|(shown, _)| *shown == area)
        .map(|(_, courses)| courses.clone())
}

/// The spell under way over the region the camera's subject stands in, of the shown `area`, at the
/// server's moment, by its place among the weather's spells, once the server has told the
/// weather's course.
pub fn spell_now(world: &mut World, area: AreaId, at: Pos<Meters>) -> Option<usize> {
    let now = server_now(world)?;
    let course = world.resource::<WeatherClock>().0?;
    let content = world.resource::<Content>().clone();
    let shown = super::shared(&content, area);
    Some(courses_of(world, area).spell_at(shown.at_hand(), course, now, at))
}

/// The weather at `at` over the area `area` at the server's moment on the course the server runs
/// its weather on, and the area's prevailing wind, the weather's at its middle, which carries its
/// clouds; the first spell's before the server has told the time.
pub fn weather_now(world: &mut World, area: AreaId, at: Pos<Meters>) -> (Weather, Wind) {
    let content = world.resource::<Content>().clone();
    let shown = super::shared(&content, area);
    let (Some(now), Some(course)) = (server_now(world), world.resource::<WeatherClock>().0) else {
        let first = shown.weather.first();
        return (first, first.wind);
    };
    let middle = shown.size.bounds().center();
    let courses = courses_of(world, area);
    let here = courses.weather_at(shown.at_hand(), course, now, at);
    let prevailing = courses.weather_at(shown.at_hand(), course, now, middle);
    (here, prevailing.wind)
}

/// How cloud covers the sky over the ground of `area` as far as `reach` round `around`, as the
/// server's courses have it this moment: its weather's first spell's all over before the client
/// knows them.
pub fn cloud_cover_now(
    world: &mut World,
    area: AreaId,
    around: Pos<Meters>,
    reach: Meters,
) -> CloudCover {
    let content = world.resource::<Content>().clone();
    let shown = super::shared(&content, area);
    let (Some(now), Some(course)) = (server_now(world), world.resource::<WeatherClock>().0) else {
        return shown.weather.first().cloud_cover();
    };
    courses_of(world, area).cloud_cover(shown.at_hand(), course, now, around, reach)
}

fn courses_of(world: &mut World, area: AreaId) -> &mut Courses {
    let shown = world.get_resource_or_init::<ShownCourses>().into_inner();
    if shown.0.as_ref().is_none_or(|(shown, _)| *shown != area) {
        shown.0 = Some((area, Courses::default()));
    }
    &mut shown.0.as_mut().expect("the shown area's courses").1
}

/// The sky over the area a world serves, as its server keeps it for everyone there: the weather
/// its weather's course makes this tick at the area's middle, which carries its clouds, how far
/// they have drifted on that wind, and where each region's course stands, for the weather asked
/// of a place. A course begun anew starts the clouds over, where the field has them undrifted, so
/// the same course plays the same sky again.
#[derive(Resource, Default)]
pub struct ServerSky {
    began: Option<UnixMillis>,
    courses: Mutex<Courses>,
    weather: Option<Weather>,
    clouds: CloudDrift,
}

impl ServerSky {
    /// The weather over the area's middle this tick, once the sky has turned.
    pub fn weather(&self) -> Option<&Weather> {
        self.weather.as_ref()
    }

    /// The weather at `at` over the area the world serves, as it is read, at `now` on `course`.
    pub fn weather_at(
        &self,
        on: AreaReads<'_>,
        course: Option<TimeCourse<usize>>,
        now: UnixMillis,
        at: Pos<Meters>,
    ) -> Weather {
        match course {
            None => on.area().weather.first(),
            Some(course) => self
                .courses
                .lock()
                .expect("the sky's courses")
                .weather_at(on, course, now, at),
        }
    }

    /// How far the clouds have drifted.
    pub fn drift(&self) -> Vec2 {
        self.clouds.drift()
    }

    /// Has the clouds have drifted `drift` by now.
    pub fn told(&mut self, drift: Vec2) {
        self.clouds = CloudDrift::told(drift);
    }
}

/// The spells of an area's weather that may come over `at`, each by its place among them and its
/// name, that its course begins with first.
pub fn spells_over(on: AreaReads<'_>, at: Pos<Meters>) -> Vec<(usize, &str)> {
    let weather = &on.area().weather;
    let region = on.weather_region(weather.region_holding(at));
    (weather.spells.iter().enumerate())
        .filter(|(place, _)| weather.comes_over(*place, &region))
        .map(|(place, spell)| (place, spell.name.as_str()))
        .collect()
}

/// Turns the sky over the world's area on to this tick: the weather at the area's middle where its
/// course stands, the rain as hard as it falls there under the cloud that holds the most water,
/// the clouds carried along on its wind, and the hour of the game's day. The world is told that
/// sky, and the scripts of a game that names its times of day hear the day turn from one into
/// the next.
pub fn turn_sky(world: &mut World) {
    let content = world.resource::<Content>().clone();
    let area = super::shared(&content, world.resource::<WorldArea>().0);
    let look = content.built::<GameSettings>().look.clouds;
    let now = world.resource::<WallClock>().now;
    let seconds = time::uptime(world).0;
    let course = world
        .get_resource::<WeatherClock>()
        .and_then(|clock| clock.0);
    let began = match course {
        Some(TimeCourse::Since(began)) => Some(began),
        Some(TimeCourse::Held(_)) | None => None,
    };
    let middle = area.size.bounds().center();
    let weather = world.resource_scope(|world, mut sky: Mut<ServerSky>| {
        if sky.began != began {
            *sky = ServerSky { began, ..default() };
        }
        let on = AreaReads::in_world(world, area);
        let weather = sky.weather_at(on, course, now, middle);
        sky.clouds.blown(weather.wind.blowing(), seconds, &look);
        sky.weather = Some(weather);
        weather
    });
    let cycle = content.built::<GameSettings>().daylight.as_ref();
    let hour = cycle
        .zip(world.get_resource::<DayClock>().and_then(|clock| clock.0))
        .map(|(cycle, course)| cycle.hour(course, now));
    sky::turn(
        world,
        Sky {
            hour,
            weather,
            rain: weather.rain,
        },
    );
    if cycle.is_some_and(|cycle| !cycle.times.is_empty()) {
        sky::raise_turns(world);
    }
}

/// Wind blowing toward `direction` (degrees from north, clockwise) at `strength`, from calm at 0
/// to a gale at 1.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wind {
    /// Where the wind blows toward, clockwise from north.
    pub direction: Degrees,
    /// From calm at 0 to a gale at 1.
    pub strength: f32,
}

impl Weather {
    /// The cloud of this weather covering all the ground alike.
    pub fn cloud_cover(&self) -> CloudCover {
        CloudCover::even(self.cover())
    }

    /// How much of the sky this weather's cloud covers and how much of it holds water.
    pub fn cover(&self) -> Cover {
        Cover {
            clouds: self.clouds,
            water: self.water,
        }
    }

    /// A light breeze from the south-west under a clear sky, as a day outside has.
    pub fn breezy() -> Weather {
        Weather {
            wind: Wind {
                direction: Degrees(240.0),
                strength: 0.35,
            },
            ..Weather::default()
        }
    }

    /// The weather `share` of the way from this to `other`, the wind turning the shorter way.
    pub fn toward(&self, other: &Weather, share: f32) -> Weather {
        let lerp = |a: f32, b: f32| a + (b - a) * share;
        let blown = |wind: &Wind| {
            let (sin, cos) = wind.direction.radians().0.sin_cos();
            (sin * wind.strength, cos * wind.strength)
        };
        let ((ax, ay), (bx, by)) = (blown(&self.wind), blown(&other.wind));
        let (x, y) = (lerp(ax, bx), lerp(ay, by));
        let direction = match (x, y) {
            (0.0, 0.0) => lerp(self.wind.direction.0, other.wind.direction.0),
            _ => x.atan2(y).to_degrees().rem_euclid(360.0),
        };
        Weather {
            wind: Wind {
                direction: Degrees(direction),
                strength: lerp(self.wind.strength, other.wind.strength),
            },
            clouds: lerp(self.clouds, other.clouds),
            water: lerp(self.water, other.water),
            rain: lerp(self.rain, other.rain),
            lightning: lerp(self.lightning, other.lightning),
        }
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/wind/direction"),
            self.wind.direction.0,
            0.0,
            360.0,
            "degrees from north",
        );
        cx.range(
            format!("{pointer}/wind/strength"),
            self.wind.strength,
            0.0,
            1.0,
            "of a gale",
        );
        cx.range(
            format!("{pointer}/clouds"),
            self.clouds,
            0.0,
            1.0,
            "of the sky clouded over",
        );
        cx.range(
            format!("{pointer}/water"),
            self.water,
            0.0,
            1.0,
            "of the way from fair-weather cloud to storm cloud",
        );
        cx.range(
            format!("{pointer}/rain"),
            self.rain,
            0.0,
            1.0,
            "of a cloudburst",
        );
        cx.range(
            format!("{pointer}/lightning"),
            self.lightning,
            0.0,
            60.0,
            "strikes a minute",
        );
    }
}

impl ContentFile for WeatherDef {
    const TABLE: &'static str = "weather";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.range("/spells", self.spells.len(), 1, MAX_SPELLS, "spells");
        cx.at_least("/turns", self.turns.0, 0.0, "seconds");
        for (index, spell) in self.spells.iter().enumerate() {
            let at = format!("/spells/{index}");
            self.check_spell(spell, &at, cx);
            if self.spells[..index]
                .iter()
                .any(|other| other.name == spell.name)
            {
                cx.error(
                    format!("{at}/name"),
                    "duplicate name",
                    &spell.name,
                    "Each spell needs a name of its own.",
                );
            }
        }
        if let Some(wide) = self.patches {
            cx.at_least("/patches", wide.0, 1.0, "metres a patch is wide");
        }
        if let Some(rain) = &self.rain {
            rain.check("/rain", cx);
        }
        if let Some(snow) = &self.snow {
            snow.check("/snow", cx);
        }
        if let Some(lightning) = &self.lightning {
            lightning.check("/lightning", cx);
        }
    }
}

/// The most spells a weather turns through.
const MAX_SPELLS: usize = 64;

impl Default for WeatherDef {
    fn default() -> WeatherDef {
        WeatherDef::always(Weather::default())
    }
}

impl WeatherDef {
    /// A weather of one spell that never changes: `weather`, for good.
    pub fn always(weather: Weather) -> WeatherDef {
        WeatherDef {
            spells: vec![Spell {
                name: "Always".to_owned(),
                wind: weather.wind,
                clouds: weather.clouds,
                water: weather.water,
                rain: weather.rain,
                lightning: weather.lightning,
                lasts: None,
                next: Vec::new(),
                only_where: None,
            }],
            turns: Seconds(60.0),
            patches: None,
            seed: 0,
            rain: None,
            snow: None,
            lightning: None,
        }
    }

    fn check_spell(&self, spell: &Spell, at: &str, cx: &mut RowCheck) {
        cx.text(format!("{at}/name"), &spell.name, 1, 60);
        spell.weather().check(at, cx);
        if spell.rain > 0.0 && self.rain.is_none() {
            cx.error(
                format!("{at}/rain"),
                "no rain",
                spell.rain,
                "This weather can't rain. Add Rain or take it off the spell.",
            );
        }
        if spell.lightning > 0.0 && self.lightning.is_none() {
            cx.error(
                format!("{at}/lightning"),
                "no lightning",
                spell.lightning,
                "This weather can't thunder. Add Lightning or take it off the spell.",
            );
        }
        match &spell.lasts {
            Some(lasts) => cx.range(
                format!("{at}/lasts/0"),
                lasts.shortest.0,
                1.0,
                lasts.longest.0,
                "seconds, at most the longest",
            ),
            None if spell.next.is_empty() => {}
            None => cx.error(
                format!("{at}/lasts"),
                "no length",
                &spell.name,
                "How long does it last, before another follows?",
            ),
        }
        for (follows, next) in spell.next.iter().enumerate() {
            if self.spell_named(&next.spell).is_none() {
                cx.error(
                    format!("{at}/next/{follows}/spell"),
                    "unknown spell",
                    &next.spell,
                    "There is no spell of that name.",
                );
            }
            cx.at_least(
                format!("{at}/next/{follows}/share"),
                next.share,
                0.0,
                "times as likely",
            );
        }
        if !spell.next.is_empty() && spell.next.iter().all(|next| next.share <= 0.0) {
            cx.error(
                format!("{at}/next"),
                "no spell follows",
                "every share 0",
                "One of the spells must be able to follow.",
            );
        }
    }

    /// The weather with only what its spells can bring: no rain where none rains, and with it no
    /// snow, and no lightning where it never strikes.
    pub fn that_comes(&self) -> WeatherDef {
        let rains = self.spells.iter().any(|spell| spell.rain > 0.0);
        let strikes = self.spells.iter().any(|spell| spell.lightning > 0.0);
        WeatherDef {
            rain: self.rain.clone().filter(|_| rains),
            snow: self.snow.clone().filter(|_| rains),
            lightning: self.lightning.filter(|_| strikes),
            ..self.clone()
        }
    }

    /// The spell the course starts at.
    pub fn first(&self) -> Weather {
        self.held(0)
    }

    /// The weather of the spell at `spell` among the weather's spells, held there for good; the
    /// last spell's past the end.
    pub fn held(&self, spell: usize) -> Weather {
        self.spells
            .get(spell)
            .or(self.spells.last())
            .map_or_else(Weather::default, Spell::weather)
    }

    /// The place among the weather's spells of the one named `name`.
    pub fn spell_named(&self, name: &str) -> Option<usize> {
        self.spells.iter().position(|spell| spell.name == name)
    }

    /// The weather `phase` of the way through the spell at `spell`, 0 to 1: the spell's own,
    /// turning toward the one that most likely follows it over the last `turns` of its longest
    /// run, as it does on a turning course.
    pub fn held_at(&self, spell: usize, phase: f32) -> Weather {
        let Some(of) = self.spells.get(spell) else {
            return self.held(spell);
        };
        let next = of
            .next
            .iter()
            .max_by(|a, b| a.share.total_cmp(&b.share))
            .and_then(|next| self.spell_named(&next.spell));
        let Some(next) = next else {
            return of.weather();
        };
        let left = of.length().longest.0 * (1.0 - phase.clamp(0.0, 1.0));
        let turning = self.turns.0.min(of.length().longest.0).max(f32::EPSILON);
        let share = (1.0 - left / turning).clamp(0.0, 1.0);
        of.weather().toward(
            &self.spells[next].weather(),
            share * share * (3.0 - 2.0 * share),
        )
    }

    /// Where the course of `region` running `course` stands at `now`, from `from` when it last
    /// stood there, so a caller asking again and again walks on from where it last stood. It
    /// starts at the first spell that may come over the region.
    pub fn course_at(
        &self,
        course: TimeCourse<usize>,
        now: UnixMillis,
        from: Option<SpellCourse>,
        region: &ClimateRegion,
    ) -> Option<SpellCourse> {
        let TimeCourse::Since(origin) = course else {
            return None;
        };
        let first = (0..self.spells.len())
            .find(|&spell| self.comes_over(spell, region))
            .unwrap_or(0);
        let mut at = from
            .filter(|at| at.began <= now && at.began >= origin)
            .unwrap_or_else(|| self.step(0, first, origin, region));
        while at.ends <= now && !self.spells[at.spell].next.is_empty() {
            at = self.step(at.step + 1, at.next, at.ends, region);
        }
        Some(at)
    }

    /// A course of `region` that begins with the spell at `spell` at `began`, for `course_at` to
    /// walk on from: what would follow if that spell came now.
    pub fn course_from(
        &self,
        spell: usize,
        began: UnixMillis,
        region: &ClimateRegion,
    ) -> SpellCourse {
        self.step(0, spell, began, region)
    }

    /// The regions whose weather makes the weather at `at`.
    pub fn regions_round(&self, at: Pos<Meters>) -> RegionsRound {
        let Some(wide) = self.patches else {
            return RegionsRound::One(WeatherRegion { column: 0, row: 0 });
        };
        let along = |value: f64, origin: f64| (value - origin) / wide.0 - 0.5;
        let (x, y) = (along(at.x, GROUND_ORIGIN.x), along(at.y, GROUND_ORIGIN.y));
        let (column, row) = (x.floor() as i64, y.floor() as i64);
        let corner = |east: i64, south: i64| WeatherRegion {
            column: column + east,
            row: row + south,
        };
        RegionsRound::Four {
            corners: [corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1)],
            across: (x - x.floor()) as f32,
            down: (y - y.floor()) as f32,
        }
    }

    /// The region `at` lies in.
    pub fn region_holding(&self, at: Pos<Meters>) -> WeatherRegion {
        let Some(wide) = self.patches else {
            return WeatherRegion { column: 0, row: 0 };
        };
        WeatherRegion {
            column: ((at.x - GROUND_ORIGIN.x) / wide.0).floor() as i64,
            row: ((at.y - GROUND_ORIGIN.y) / wide.0).floor() as i64,
        }
    }

    /// The middle of `region`'s ground in an area whose ground spans `bounds`, held within them.
    pub fn region_middle(&self, region: WeatherRegion, bounds: Rect<Meters>) -> Pos<Meters> {
        let Some(wide) = self.patches else {
            return bounds.center();
        };
        let middle = |index: i64, origin: f64| origin + (index as f64 + 0.5) * wide.0;
        Pos::new(
            middle(region.column, GROUND_ORIGIN.x).clamp(bounds.min_x(), bounds.max_x()),
            middle(region.row, GROUND_ORIGIN.y).clamp(bounds.min_y(), bounds.max_y()),
        )
    }

    /// Whether the spell at `spell` may come over `region`.
    fn comes_over(&self, spell: usize, region: &ClimateRegion) -> bool {
        self.spells[spell]
            .only_where
            .is_none_or(|bounds| bounds.hold(&region.climate))
    }

    /// The weather where the course stands at `now`: its spell's, turning toward the next over the
    /// last `turns` of the spell; on a held course, the first spell's.
    pub fn weather_at(&self, at: Option<SpellCourse>, now: UnixMillis) -> Weather {
        let Some(at) = at else {
            return self.first();
        };
        let weather = self.spells[at.spell].weather();
        if self.spells[at.spell].next.is_empty() {
            return weather;
        }
        let left = at.ends.since(now).0.max(0.0);
        let turning = self
            .turns
            .0
            .min(at.ends.since(at.began).0)
            .max(f32::EPSILON);
        let share = (1.0 - left / turning).clamp(0.0, 1.0);
        weather.toward(
            &self.spells[at.next].weather(),
            share * share * (3.0 - 2.0 * share),
        )
    }

    /// The `step`th spell of `region`'s course, `spell`, beginning at `began`: how long it lasts
    /// and which of the spells that may come over the region follows it, drawn from the course's
    /// seed, the region and the step alone. Where none of those that may follow it may come over
    /// the region, it holds on.
    fn step(
        &self,
        step: u64,
        spell: usize,
        began: UnixMillis,
        region: &ClimateRegion,
    ) -> SpellCourse {
        let mut rng =
            Rng::new(self.region_seed(region.at) ^ step.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let of = &self.spells[spell.min(self.spells.len() - 1)];
        let length = of.length();
        let lasts = length.shortest.0 + (length.longest.0 - length.shortest.0) * rng.rand_float();
        let may: Vec<(usize, f32)> = of
            .next
            .iter()
            .filter_map(|next| {
                let index = self
                    .spells
                    .iter()
                    .position(|other| other.name == next.spell)?;
                (next.share > 0.0 && self.comes_over(index, region)).then_some((index, next.share))
            })
            .collect();
        let total: f32 = may.iter().map(|(_, weight)| weight).sum();
        let mut drawn = rng.rand_float() * total;
        let next = may
            .iter()
            .find(|(_, weight)| {
                drawn -= weight;
                drawn < 0.0
            })
            .or(may.last())
            .map_or(spell, |(index, _)| *index);
        SpellCourse {
            step,
            spell,
            next,
            began,
            ends: began.after(Seconds(lasts)),
        }
    }

    /// The seed `region`'s course draws from: the weather's own for the one region of a weather
    /// that lays out none, so its course runs as it always has.
    fn region_seed(&self, region: WeatherRegion) -> u64 {
        if self.patches.is_none() {
            return self.seed;
        }
        let mut hash = (region.column as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (region.row as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        hash ^= hash >> 31;
        self.seed ^ hash.wrapping_mul(0xFF51_AFD7_ED55_8CCD)
    }
}

impl Lightning {
    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/flash"),
            self.flash,
            0.0,
            16.0,
            "times the open sky's light by day",
        );
        cx.at_least(format!("{pointer}/near"), self.near.0, 1.0, "metres");
        if self.reach <= self.near {
            cx.error(
                format!("{pointer}/reach"),
                "out of range",
                format!("{} m, within its near of {} m", self.reach.0, self.near.0),
                "The roll must carry further than the clap.",
            );
        }
    }
}

impl Rainfall {
    /// How far the rain is carried sideways for every metre it falls in `wind`, a direction
    /// scaled by the wind's strength (x east, y south).
    pub fn lean(&self, wind: Vec2) -> Vec2 {
        wind * self.slant
    }

    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/slant"),
            self.slant,
            0.0,
            4.0,
            "metres downwind for every metre fallen",
        );
        cx.range(
            format!("{pointer}/shells"),
            self.shells.len(),
            1,
            MAX_RAIN_SHELLS,
            "shells",
        );
        for (index, shell) in self.shells.iter().enumerate() {
            cx.range(
                format!("{pointer}/shells/{index}"),
                shell.0,
                NEAREST_SHELL.0,
                200.0,
                "metres from the eye",
            );
        }
        if let Some(ripples) = &self.ripples {
            ripples.check(&format!("{pointer}/ripples"), cx);
            cx.at_least(
                format!("{pointer}/ripples/scatter"),
                ripples.scatter.0,
                RIPPLE_CELL.0,
                "meters, the width of a patch of liquid a drop strikes, no narrower than the \
                 ripples are followed at",
            );
        }
        cx.at_least(format!("{pointer}/wets"), self.wets.0, 0.0, "seconds");
        cx.at_least(format!("{pointer}/dries"), self.dries.0, 0.0, "seconds");
        check_sounds(&self.sounds, pointer, cx);
    }
}

impl Snowfall {
    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/shells"),
            self.shells.len(),
            1,
            MAX_RAIN_SHELLS,
            "shells",
        );
        for (index, shell) in self.shells.iter().enumerate() {
            cx.range(
                format!("{pointer}/shells/{index}"),
                shell.0,
                NEAREST_SHELL.0,
                200.0,
                "metres from the eye",
            );
        }
        cx.at_least(format!("{pointer}/mixes"), self.mixes.0, 0.0, "°C");
        cx.at_least(format!("{pointer}/settles"), self.settles.0, 0.0, "seconds");
        cx.at_least(format!("{pointer}/melts"), self.melts.0, 0.0, "seconds");
        check_sounds(&self.sounds, pointer, cx);
    }
}

fn check_sounds(sounds: &[FallSound], pointer: &str, cx: &mut RowCheck) {
    for (index, sound) in sounds.iter().enumerate() {
        let at = format!("{pointer}/sounds/{index}");
        cx.range(
            format!("{at}/falls"),
            sound.falls,
            0.0,
            1.0,
            "of the heaviest fall",
        );
        cx.range(format!("{at}/volume"), sound.volume, 0.0, 4.0, "times");
    }
}

impl SpellCourse {
    /// Which of the weather's spells is under way, by its place among them.
    pub fn spell(&self) -> usize {
        self.spell
    }

    /// When the spell under way began.
    pub fn began(&self) -> UnixMillis {
        self.began
    }

    /// When the spell under way gives way to the one that follows it.
    pub fn ends(&self) -> UnixMillis {
        self.ends
    }
}

impl Wind {
    /// The way the wind blows over the ground (x east, y south), as long as it is strong.
    pub fn blowing(&self) -> Vec2 {
        let (sin, cos) = self.direction.radians().0.sin_cos();
        Vec2::new(sin, -cos) * self.strength
    }
}
