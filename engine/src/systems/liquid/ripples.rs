//! The ripples that travel over liquid from where its surface is broken: a field of how far the
//! surface stands over or under its level round the camera's subject, in which whatever disturbs
//! it spreads as waves and fades, as the liquid lying there ripples: a liquid that doesn't lies
//! smooth whatever breaks it. Whatever breaks the surface stirs it by
//! how its flesh moved through the surface since the frame before, limb by limb as its skeleton
//! holds them: a hull pushes a wave ahead of its bow and trails a wake as wide as it is, a wader
//! one from each leg in the shallows and one from the hips where it stands deep, a body that
//! only shifts its weight sends a ring as slight as the shift, and what stands wholly still
//! leaves the liquid still. Rain, and a prop that stirs the liquid it stands in, as a shoal of
//! fish does, break it as the [`RippleSource`] each names tells. Beside the waves the field
//! holds the froth: where the liquid was churned by what broke it, which stays where it was
//! churned and settles. A liquid's shader reads both and draws them as it likes.

use std::ops::Range;
use std::sync::Arc;

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::RowCheck;
use crate::core::interpolate::Jumps;
use crate::core::math::{Pos, Rng};
use crate::core::render::origin::OriginMoved;
use crate::core::render::{CameraRig, GroundHeights, RenderOrigin};
use crate::core::units::{Meters, MetersPerSec, Seconds};
use crate::core::vfx::field::{ShaderFieldPlugin, ShaderFieldWrite};
use crate::systems::area::rain::{RainField, Shelter};
use crate::systems::area::shown_weather::{ShownWeather, Treading, TreadingLimb, blow, tread};
use crate::systems::liquid::RainOn;
use crate::systems::liquid::shown::ShownLiquids;

/// How ripples travel over a liquid: at `speed`, fading to a twentieth over `lasts` on
/// calm liquid and over `lasts_in_gale` in a gale, whose chop swallows them sooner; how long the
/// `froth` lies where the liquid was churned before it has settled to a twentieth; and how fast
/// flesh moves through the liquid to churn it to froth all over, `froths_at`: slower flesh
/// churns it less, by the square of its speed, so a wader leaves a lace and a hull a wake.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Ripples {
    /// How fast ripples travel.
    pub speed: MetersPerSec,
    /// How long ripples take to fade on calm liquid.
    pub lasts: Seconds,
    /// How long ripples take to fade in a gale.
    pub lasts_in_gale: Seconds,
    /// How long churned-up froth takes to settle.
    pub froth: Seconds,
    /// How fast something must move through it to churn it wholly to froth.
    pub froths_at: MetersPerSec,
}

/// What breaks the liquid without a body moving through it: once `every` so often, anywhere
/// within `scatter` of where it is, over a place `size` wide and `strength` strong, 0 to 1, a
/// full one as flesh that wide come into the liquid.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct RippleSource {
    /// How often it breaks the surface.
    pub every: Seconds,
    /// How far from itself the break may land.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub scatter: Meters,
    /// How wide the broken spot is.
    pub size: Meters,
    /// How hard the surface is broken, from 0 to 1.
    pub strength: f32,
}

/// Marks a thing standing in the world that keeps the liquid round it broken.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct RippleSpot(pub RippleSource);

/// How many cells of the field lie each way round the camera's subject, and how wide each is:
/// fine enough to tell a wader's legs apart.
pub const RIPPLE_SIDE: usize = 512;
pub const RIPPLE_CELL: Meters = Meters(0.08);

/// The fastest a ripple may travel: faster, a wave would cross more of a cell in a step than
/// the field can carry it.
pub const FASTEST_RIPPLE: MetersPerSec = MetersPerSec(Meters(
    RIPPLE_CELL.0 / STEP as f64 * std::f64::consts::FRAC_1_SQRT_2,
));

/// Keeps the field of the liquid's ripples, and the picture of it the liquids' shaders read.
pub struct RipplesPlugin;

impl Plugin for RipplesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::core::render::RenderOrigin>();
        app.add_plugins(ShaderFieldPlugin { side: RIPPLE_SIDE })
            .init_resource::<RippleField>()
            .add_systems(PreUpdate, keep_over_origin)
            .add_systems(PostUpdate, stir.after(tread).before(blow));
    }
}

/// The liquid's rise and fall round the camera's subject, a cell every [`RIPPLE_CELL`], row by
/// row from its north-west corner. It lies still until something breaks the liquid, and again
/// once what broke it has faded.
#[derive(Resource)]
pub struct RippleField {
    /// The cell of the ground its north-west corner lies in.
    corner: IVec2,
    now: Vec<f32>,
    before: Vec<f32>,
    /// What the next step is worked out into.
    next: Vec<f32>,
    /// How churned the liquid is, from still at 0 to all froth at 1.
    froth: Vec<f32>,
    /// The time passed that no step has answered for yet, in seconds.
    owed: f32,
    /// How long ago the liquid was last broken, in seconds; none while it lies still.
    quiet: Option<f32>,
    /// The cells the liquid is broken in: every cell beyond them lies level, so a step, and what
    /// is published of it, cost what the broken liquid covers and not the field.
    stirred: Option<StirredCells>,
    /// The rows the picture shows broken liquid in, as last published.
    shown: Range<usize>,
    unpublished: bool,
    /// Which liquid lies under each block of [`BLOCK`] cells each way, row by row, by its place
    /// among the liquids the field is passed, [`SMOOTH`] where none that ripples does: the
    /// first of them until the field is told otherwise.
    lying: Vec<u8>,
}

/// The rows of the field that changed since they were last published, from the row `from` on:
/// the liquid's rise and fall in them and its froth, row by row.
pub struct RippleRows<'a> {
    pub from: usize,
    pub heights: &'a [f32],
    pub froth: &'a [f32],
}

/// The flesh of a body in liquid: its limbs, and the level of the liquid they stand or float in.
#[derive(Clone, Copy, Debug)]
pub struct LimbsInLiquid<'a> {
    pub limbs: &'a [TreadingLimb],
    pub level: f32,
}

impl Ripples {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/speed"),
            self.speed.0.0,
            0.05,
            FASTEST_RIPPLE.0.0,
            "meters a second",
        );
        for (field, lasts) in [
            ("lasts", self.lasts),
            ("lasts_in_gale", self.lasts_in_gale),
            ("froth", self.froth),
        ] {
            cx.range(format!("{pointer}/{field}"), lasts.0, 0.05, 60.0, "seconds");
        }
        cx.range(
            format!("{pointer}/froths_at"),
            self.froths_at.0.0,
            0.05,
            100.0,
            "meters a second",
        );
    }

    /// These ripples over a liquid of `viscosity`: as much slower as it is thick.
    pub fn thickened(self, viscosity: f32) -> Ripples {
        let thin = f64::from(1.0 - viscosity.clamp(0.0, 1.0));
        Ripples {
            speed: MetersPerSec(Meters(self.speed.0.0 * thin)),
            ..self
        }
    }

    /// How long a ripple lasts under a wind of `strength`, from calm at 0 to a gale at 1.
    fn lasts_under(&self, strength: f32) -> f32 {
        self.lasts.0 + (self.lasts_in_gale.0 - self.lasts.0) * strength.clamp(0.0, 1.0)
    }
}

impl RippleSource {
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/every"),
            self.every.0,
            0.01,
            600.0,
            "seconds",
        );
        cx.range(
            format!("{pointer}/scatter"),
            self.scatter.0,
            0.0,
            50.0,
            "meters",
        );
        cx.range(format!("{pointer}/size"), self.size.0, 0.01, 5.0, "meters");
        cx.range(
            format!("{pointer}/strength"),
            self.strength,
            0.0,
            1.0,
            "of flesh as wide come into the liquid",
        );
    }
}

impl Default for RippleField {
    fn default() -> RippleField {
        RippleField {
            corner: IVec2::ZERO,
            now: vec![0.0; RIPPLE_SIDE * RIPPLE_SIDE],
            before: vec![0.0; RIPPLE_SIDE * RIPPLE_SIDE],
            next: vec![0.0; RIPPLE_SIDE * RIPPLE_SIDE],
            froth: vec![0.0; RIPPLE_SIDE * RIPPLE_SIDE],
            owed: 0.0,
            quiet: None,
            stirred: None,
            shown: 0..0,
            unpublished: false,
            lying: vec![0; BLOCKS * BLOCKS],
        }
    }
}

impl RippleField {
    /// The ground point of its north-west corner.
    pub fn corner(&self) -> Vec2 {
        self.corner.as_vec2() * RIPPLE_CELL.0 as f32
    }

    /// How far the liquid stands over its level at the ground point `at`, under it where
    /// negative; nothing off the field.
    pub fn height_at(&self, at: Vec2) -> f32 {
        let cell = (at / RIPPLE_CELL.0 as f32).floor().as_ivec2() - self.corner;
        let side = RIPPLE_SIDE as i32;
        if cell.min_element() < 0 || cell.max_element() >= side {
            return 0.0;
        }
        self.now[cell.y as usize * RIPPLE_SIDE + cell.x as usize]
    }

    /// How churned the liquid is at the ground point `at`, from still at 0 to all froth at 1.
    pub fn froth_at(&self, at: Vec2) -> f32 {
        let cell = (at / RIPPLE_CELL.0 as f32).floor().as_ivec2() - self.corner;
        let side = RIPPLE_SIDE as i32;
        if cell.min_element() < 0 || cell.max_element() >= side {
            return 0.0;
        }
        self.froth[cell.y as usize * RIPPLE_SIDE + cell.x as usize]
    }

    /// Keeps the field round `middle`, carrying its ripples along where it moves: it follows
    /// once the middle has strayed from its own, so it moves seldom.
    pub fn follow(&mut self, middle: Vec2) {
        let wanted = (middle / RIPPLE_CELL.0 as f32).floor().as_ivec2()
            - IVec2::splat(RIPPLE_SIDE as i32 / 2);
        let moved = wanted - self.corner;
        if moved.abs().max_element() <= STRAYS {
            return;
        }
        self.corner = wanted;
        if self.quiet.is_none() {
            return;
        }
        if moved.abs().max_element() >= RIPPLE_SIDE as i32 {
            self.still();
            return;
        }
        for held in [
            &mut self.now,
            &mut self.before,
            &mut self.next,
            &mut self.froth,
        ] {
            carry(held, moved);
        }
        self.stirred = self.stirred.take().and_then(|cells| cells.carried(moved));
        self.unpublished = true;
    }

    /// Tells the field which liquid lies where: `lying` says, of the ground point at the middle
    /// of each block of its cells, the place among the liquids it is passed of the one lying
    /// there, none where none that ripples does.
    pub fn survey(&mut self, lying: impl Fn(Vec2) -> Option<u8>) {
        let cell = RIPPLE_CELL.0 as f32;
        for (index, block) in self.lying.iter_mut().enumerate() {
            let at = IVec2::new((index % BLOCKS) as i32, (index / BLOCKS) as i32);
            let middle = self.corner + at * BLOCK as i32 + IVec2::splat(BLOCK as i32 / 2);
            *block = lying(middle.as_vec2() * cell).unwrap_or(SMOOTH);
        }
    }

    /// Breaks the liquid at the ground point `at`, over a place `size` wide and `strength`
    /// strong: the liquid is pushed up there, and falls back as a ring.
    pub fn strike(&mut self, at: Vec2, size: Meters, strength: f32) {
        let reach = (size.0 as f32 * 0.5).max(FINEST);
        // A place too small for the field to hold is laid as wide as it can hold one, with as
        // much less liquid as it is smaller.
        let pushed = strength * (size.0 as f32 * 0.5 / reach).powi(2);
        self.raise(
            at - reach,
            at + reach,
            |point| {
                let off = point.distance_squared(at) / (reach * reach);
                pushed * (1.0 - off).max(0.0).powi(2)
            },
            f32::abs,
        );
    }

    /// Moves a body's flesh through the liquid, from where it lay in the surface `over` ago to
    /// where it lies now: the liquid rises where flesh came into the surface and falls where it
    /// left, and is churned by how fast the flesh went through it, as `ripples` tell. A body
    /// newly in the liquid has no `was`, one that left it no `now`.
    pub fn part(
        &mut self,
        was: Option<LimbsInLiquid>,
        now: Option<LimbsInLiquid>,
        over: Seconds,
        ripples: &Ripples,
    ) {
        let cuts = |wading: Option<LimbsInLiquid>| -> Vec<(TreadingLimb, f32)> {
            wading.map_or_else(Vec::new, |wading| {
                wading
                    .limbs
                    .iter()
                    .filter(|limb| cut_by(limb, wading.level))
                    .map(|limb| (*limb, wading.level))
                    .collect()
            })
        };
        let (was, now) = (cuts(was), cuts(now));
        let bounds = was
            .iter()
            .chain(&now)
            .map(|(limb, _)| ground_under(limb))
            .reduce(|(least, most), (from, to)| (least.min(from), most.max(to)));
        let Some((from, to)) = bounds else {
            return;
        };
        let flesh = |cut: &[(TreadingLimb, f32)], point: Vec2| {
            cut.iter()
                .map(|(limb, level)| flesh_at(limb, point, *level))
                .fold(0.0, f32::max)
        };
        // Flesh fills a cell over the width of its edge, so how much of one it filled tells
        // how fast it went.
        let full = ripples.froths_at.0.0 as f32 * over.0 / EDGE;
        self.raise(
            from,
            to,
            |point| flesh(&now, point) - flesh(&was, point),
            |raised| raised.abs() * (raised.abs() / full).min(1.0).powi(2),
        );
    }

    /// Lets `passed` go by: the ripples travel on and fade as each of `liquids` tells where it
    /// lies, sooner the stronger the `wind`, from calm at 0 to a gale at 1, and a liquid with
    /// none lies level. Liquid nothing broke for long enough lies still again.
    pub fn pass(&mut self, passed: Seconds, liquids: &[Option<Ripples>], wind: f32) {
        let Some(quiet) = self.quiet.as_mut() else {
            return;
        };
        let longest = liquids
            .iter()
            .flatten()
            .map(|ripples| ripples.lasts_under(wind).max(ripples.froth.0))
            .fold(0.0, f32::max);
        *quiet += passed.0;
        if *quiet > longest * SPENT_AFTER {
            self.still();
            return;
        }
        self.owed += passed.0;
        let steps = ((self.owed / STEP) as usize).min(MOST_STEPS);
        self.owed = (self.owed - steps as f32 * STEP).min(STEP);
        if steps == 0 {
            return;
        }
        let paces: Vec<Option<RipplePace>> = liquids
            .iter()
            .map(|ripples| {
                let ripples = ripples.as_ref()?;
                Some(RipplePace {
                    spreads: (ripples.speed.0.0.min(FASTEST_RIPPLE.0.0) as f32 * STEP
                        / RIPPLE_CELL.0 as f32)
                        .powi(2),
                    keeps: (-SPENT_LENGTHS * STEP / ripples.lasts_under(wind)).exp(),
                    settles: (-SPENT_LENGTHS * STEP * steps as f32 / ripples.froth.0).exp(),
                })
            })
            .collect();
        for _ in 0..steps {
            self.step(&paces);
        }
        if let Some(cells) = &self.stirred {
            for row in cells.rows.clone() {
                for (columns, lying) in blocks_of(&self.lying, row, cells.columns.clone()) {
                    let settles = pace_of(&paces, lying).map_or(0.0, |pace| pace.settles);
                    let cells = row * RIPPLE_SIDE + columns.start..row * RIPPLE_SIDE + columns.end;
                    for froth in &mut self.froth[cells] {
                        *froth *= settles;
                    }
                }
            }
        }
        self.let_go_of_faded();
        self.unpublished = true;
    }

    /// The rows whose liquid changed since they were last asked for, if the ripples travelled on
    /// or the field followed its middle since: liquid broken since then shows once it has
    /// travelled a step.
    pub fn unpublished(&mut self) -> Option<RippleRows<'_>> {
        if !std::mem::take(&mut self.unpublished) {
            return None;
        }
        let broken = self
            .stirred
            .as_ref()
            .map_or(0..0, |cells| cells.rows.clone());
        let shown = std::mem::replace(&mut self.shown, broken.clone());
        let rows = match (shown.is_empty(), broken.is_empty()) {
            (true, true) => return None,
            (true, false) => broken,
            (false, true) => shown,
            (false, false) => shown.start.min(broken.start)..shown.end.max(broken.end),
        };
        let texels = rows.start * RIPPLE_SIDE..rows.end * RIPPLE_SIDE;
        Some(RippleRows {
            from: rows.start,
            heights: &self.now[texels.clone()],
            froth: &self.froth[texels],
        })
    }

    fn still(&mut self) {
        for held in [
            &mut self.now,
            &mut self.before,
            &mut self.next,
            &mut self.froth,
        ] {
            held.fill(0.0);
        }
        self.owed = 0.0;
        self.quiet = None;
        self.stirred = None;
        self.unpublished = true;
    }

    /// Lets go of the rim of the broken liquid where it has faded: a row or a column at its edge
    /// is levelled once it and the [`CALM_RIM`] inside it lie under [`FADED`], and all of it
    /// once nothing is left.
    fn let_go_of_faded(&mut self) {
        let Some(mut cells) = self.stirred.take() else {
            return;
        };
        while !cells.rows.is_empty() && !cells.columns.is_empty() {
            let (rows, columns) = (cells.rows.clone(), cells.columns.clone());
            let rim = |edge: Range<usize>| edge.start..(edge.start + CALM_RIM + 1).min(edge.end);
            let far_rim = |edge: Range<usize>| {
                edge.end.saturating_sub(CALM_RIM + 1).max(edge.start)..edge.end
            };
            if self.faded(rim(rows.clone()), columns.clone()) {
                self.level(rows.start..rows.start + 1, columns);
                cells.rows.start += 1;
            } else if self.faded(far_rim(rows.clone()), columns.clone()) {
                self.level(rows.end - 1..rows.end, columns);
                cells.rows.end -= 1;
            } else if self.faded(rows.clone(), rim(columns.clone())) {
                self.level(rows, columns.start..columns.start + 1);
                cells.columns.start += 1;
            } else if self.faded(rows.clone(), far_rim(columns.clone())) {
                self.level(rows, columns.end - 1..columns.end);
                cells.columns.end -= 1;
            } else {
                self.stirred = Some(cells);
                return;
            }
        }
        self.owed = 0.0;
        self.quiet = None;
    }

    /// Whether the liquid has faded in every cell of `rows` and `columns`.
    fn faded(&self, rows: Range<usize>, columns: Range<usize>) -> bool {
        rows.flat_map(|row| {
            columns
                .clone()
                .map(move |column| row * RIPPLE_SIDE + column)
        })
        .all(|cell| {
            self.now[cell].abs() < FADED
                && self.before[cell].abs() < FADED
                && self.froth[cell] < FADED
        })
    }

    fn level(&mut self, rows: Range<usize>, columns: Range<usize>) {
        for row in rows {
            let cells = row * RIPPLE_SIDE + columns.start..row * RIPPLE_SIDE + columns.end;
            for held in [
                &mut self.now,
                &mut self.before,
                &mut self.next,
                &mut self.froth,
            ] {
                held[cells.clone()].fill(0.0);
            }
        }
    }

    /// Raises the liquid by what `by` tells at each cell's middle between the ground points
    /// `from` and `to`, moving it without setting it in motion: what is raised falls back and
    /// spreads on its own, and churned by what `churns` makes of how far it was raised.
    fn raise(
        &mut self,
        from: Vec2,
        to: Vec2,
        by: impl Fn(Vec2) -> f32,
        churns: impl Fn(f32) -> f32,
    ) {
        let cell = RIPPLE_CELL.0 as f32;
        let first = ((from / cell).floor().as_ivec2() - self.corner).max(IVec2::ONE);
        let last = ((to / cell).floor().as_ivec2() - self.corner)
            .min(IVec2::splat(RIPPLE_SIDE as i32 - 2));
        let mut broken = false;
        let raised = StirredCells {
            rows: first.y as usize..(last.y + 1).max(first.y) as usize,
            columns: first.x as usize..(last.x + 1).max(first.x) as usize,
        };
        for row in first.y..=last.y {
            for column in first.x..=last.x {
                let middle = (IVec2::new(column, row) + self.corner).as_vec2() * cell + cell * 0.5;
                let raised = by(middle);
                if raised == 0.0 {
                    continue;
                }
                let index = row as usize * RIPPLE_SIDE + column as usize;
                self.now[index] += raised;
                self.before[index] += raised;
                self.froth[index] = (self.froth[index] + churns(raised)).min(1.0);
                broken = true;
            }
        }
        if broken {
            self.quiet = Some(0.0);
            self.stirred = Some(match self.stirred.take() {
                Some(cells) => cells.with(&raised),
                None => raised,
            });
        }
    }

    /// Carries the ripples on by one [`STEP`]: each cell is drawn toward the cells round it, as
    /// far of the way as the liquid lying there spreads, its motion evened out with theirs by
    /// [`EVENS`], which wears the finest ripples away first as liquid does, and all of it is
    /// left as much of what it was as that liquid keeps. A cell no liquid that ripples lies
    /// under is left level. The field's rim stays level, so a ripple that reaches it is turned
    /// back, long since faded.
    fn step(&mut self, paces: &[Option<RipplePace>]) {
        let Some(cells) = self.stirred.as_mut() else {
            return;
        };
        // A step carries the liquid one cell on at the most.
        cells.rows = cells.rows.start.max(2) - 1..(cells.rows.end + 1).min(RIPPLE_SIDE - 1);
        cells.columns =
            cells.columns.start.max(2) - 1..(cells.columns.end + 1).min(RIPPLE_SIDE - 1);
        let now = self.now.as_chunks::<RIPPLE_SIDE>().0;
        let was = self.before.as_chunks::<RIPPLE_SIDE>().0;
        let next = self.next.as_chunks_mut::<RIPPLE_SIDE>().0;
        for row in cells.rows.clone() {
            let (north, here, south) = (&now[row - 1], &now[row], &now[row + 1]);
            let (north_before, before, south_before) = (&was[row - 1], &was[row], &was[row + 1]);
            let next = &mut next[row];
            for (columns, lying) in blocks_of(&self.lying, row, cells.columns.clone()) {
                let Some(pace) = pace_of(paces, lying) else {
                    next[columns].fill(0.0);
                    continue;
                };
                let (draws, keeps) = (pace.spreads + EVENS, pace.keeps);
                for column in columns {
                    next[column] = keeps
                        * (2.0 * here[column] + draws * around(north, here, south, column))
                        - keeps
                            * keeps
                            * (before[column]
                                + EVENS * around(north_before, before, south_before, column));
                }
            }
        }
        std::mem::swap(&mut self.before, &mut self.now);
        std::mem::swap(&mut self.now, &mut self.next);
    }
}

/// How a liquid's ripples go over a step of the field: how far of the way a cell is drawn toward
/// the cells round it, how much of itself it keeps, and how much of its froth is left once the
/// steps of a frame have passed.
#[derive(Clone, Copy)]
struct RipplePace {
    spreads: f32,
    keeps: f32,
    settles: f32,
}

fn pace_of(paces: &[Option<RipplePace>], lying: u8) -> Option<RipplePace> {
    paces.get(usize::from(lying)).copied().flatten()
}

/// The cells of `columns` in the row `row`, a block's at a time, each with the liquid `lying`
/// says lies under it.
fn blocks_of(
    lying: &[u8],
    row: usize,
    columns: Range<usize>,
) -> impl Iterator<Item = (Range<usize>, u8)> + '_ {
    let lying = &lying[(row / BLOCK) * BLOCKS..][..BLOCKS];
    let mut from = columns.start;
    std::iter::from_fn(move || {
        (from < columns.end).then(|| {
            let until = ((from / BLOCK + 1) * BLOCK).min(columns.end);
            let block = (from..until, lying[from / BLOCK]);
            from = until;
            block
        })
    })
}

/// Whether a surface at `level` cuts through the flesh of `limb`, or lies near enough to.
fn cut_by(limb: &TreadingLimb, level: f32) -> bool {
    let girth = limb.girth.max(limb.tail_girth) + EDGE * 0.5;
    limb.from.y.min(limb.to.y) - girth < level && level < limb.from.y.max(limb.to.y) + girth
}

/// The ground the flesh of `limb` lies over at most, from its north-west to its south-east.
fn ground_under(limb: &TreadingLimb) -> (Vec2, Vec2) {
    let girth = Vec2::splat(limb.girth.max(limb.tail_girth) + EDGE * 0.5);
    let (from, to) = (limb.from.xz(), limb.to.xz());
    (from.min(to) - girth, from.max(to) + girth)
}

/// How much of the surface at `level` is flesh of `limb` at the ground point `point`, from none
/// to all of it, across the [`EDGE`] round the flesh.
fn flesh_at(limb: &TreadingLimb, point: Vec2, level: f32) -> f32 {
    let at = Vec3::new(point.x, level, point.y);
    let bone = limb.to - limb.from;
    let along =
        ((at - limb.from).dot(bone) / bone.length_squared().max(f32::EPSILON)).clamp(0.0, 1.0);
    let girth = limb.girth + (limb.tail_girth - limb.girth) * along;
    let away = at.distance(limb.from + bone * along) - girth;
    (0.5 - away / EDGE).clamp(0.0, 1.0)
}

/// The ground the liquids ripple on and where on it the view looks, told by a host that shows the
/// world through no camera rig: what a client's shown area and its rig tell.
#[derive(Resource, Clone)]
pub struct RippledGround {
    pub ground: Arc<GroundHeights>,
    pub subject: Vec3,
}

/// What the ripples are stirred by: the moment, how the liquids on view ripple, who treads the
/// liquid, what keeps it broken, the rain and the wind, and where the camera looks.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct Stirring<'w, 's> {
    time: Res<'w, Time>,
    liquids: Option<Res<'w, ShownLiquids>>,
    treading: Res<'w, Treading>,
    spots: Query<'w, 's, (&'static GlobalTransform, &'static RippleSpot)>,
    shown: Option<Res<'w, ShownWeather>>,
    rain: Res<'w, RainField>,
    shelter: Res<'w, Shelter>,
    origin: Res<'w, RenderOrigin>,
    rig: Option<Res<'w, CameraRig>>,
    ground: Option<Res<'w, GroundHeights>>,
    told: Option<Res<'w, RippledGround>>,
}

/// Every frame, breaks the liquid where the bodies treading it moved through its surface, where
/// the rain strikes it and where a thing keeps it broken, lets the ripples travel on, and
/// publishes the field where it changed.
pub(crate) fn stir(
    sources: Stirring,
    mut field: ResMut<RippleField>,
    mut write: ResMut<ShaderFieldWrite>,
    mut waded: Local<HashMap<Entity, Waded>>,
    mut rng: Local<Option<Rng>>,
    mut surveyed: Local<Option<(IVec2, Pos<Meters>)>>,
) {
    let Stirring {
        time,
        liquids,
        treading,
        spots,
        shown,
        rain,
        shelter,
        origin,
        rig,
        ground,
        told,
    } = sources;
    let viewed = match (ground.as_deref(), rig.as_deref(), told.as_deref()) {
        (Some(ground), Some(rig), _) => Some((ground, rig.target())),
        (_, _, Some(told)) => Some((&*told.ground, told.subject)),
        _ => None,
    };
    let (Some(liquids), Some((ground, subject))) = (liquids, viewed) else {
        return;
    };
    if !liquids.any_ripples() {
        return;
    }
    let field = &mut *field;
    let rng = rng.get_or_insert_with(Rng::from_entropy);
    let passed = time.delta_secs();
    field.follow(subject.xz());
    let ground_at = |point: Vec2| origin.ground_pos(Vec3::new(point.x, 0.0, point.y));
    let lies = (field.corner, origin.at());
    if liquids.is_changed() || *surveyed != Some(lies) {
        field.survey(|point| liquids.rippling(ground_at(point)));
        *surveyed = liquids.told().then_some(lies);
    }
    waded.retain(|entity, _| treading.0.iter().any(|body| body.entity == *entity));
    for body in &treading.0 {
        let now = Waded {
            limbs: body.limbs.clone(),
            level: body.liquid,
            put: body.put,
        };
        // A body put where it is came no way through the liquid to stir it along.
        if let Some(was) = waded.get(&body.entity)
            && was.put == now.put
            && (was.limbs != now.limbs || was.level != now.level)
            && let Some(ripples) = liquids.ripples_at(ground_at(body.ground))
        {
            field.part(was.wading(), now.wading(), Seconds(passed), ripples);
        }
        waded.insert(body.entity, now);
    }
    let level_at = |point: Vec2| {
        let surface =
            (ground.liquid.at_hand()).surface_over(ground.heights.at_hand(), ground_at(point));
        surface.map(|surface| surface.0 as f32)
    };
    for (placed, spot) in &spots {
        if rng.rand_float() * spot.0.every.0 >= passed {
            continue;
        }
        let turn = rng.rand_float() * std::f32::consts::TAU;
        let off = Vec2::from_angle(turn) * rng.rand_float().sqrt() * spot.0.scatter.0 as f32;
        let at = placed.translation().xz() + off;
        if liquids.rippling(ground_at(at)).is_some() && level_at(at).is_some() {
            field.strike(at, spot.0.size, spot.0.strength);
        }
    }
    let wind = shown.as_ref().map_or(0.0, |shown| shown.wind.length());
    if let Some(drops) = shown.and_then(|shown| shown.ripples) {
        let side = RIPPLE_SIDE as f32 * RIPPLE_CELL.0 as f32;
        let patches = (side / drops.scatter.0 as f32).powi(2);
        let struck = (patches * passed / drops.every.0 + rng.rand_float()).min(MOST_DROPS);
        for _ in 0..struck as usize {
            let at = field.corner() + Vec2::new(rng.rand_float(), rng.rand_float()) * side;
            if liquids.rippling(ground_at(at)).is_none()
                || liquids.rain_on(ground_at(at)) != Some(RainOn::Rings)
                || rng.rand_float() >= rain.rain_at(ground_at(at))
            {
                continue;
            }
            let Some(level) = level_at(at) else {
                continue;
            };
            if !shelter.covers(origin.world_space(Vec3::new(at.x, level, at.y))) {
                field.strike(at, drops.size, drops.strength);
            }
        }
    }
    field.pass(Seconds(passed), liquids.ripples(), wind);
    if let Some(rows) = field.unpublished() {
        *write = ShaderFieldWrite::rows(rows.from, rows.heights, rows.froth);
    }
}

/// What a body's flesh was like the frame before: its limbs, the level of the liquid it stood or
/// floated in, none on dry ground, and the count of the times it was put where it stood.
pub(crate) struct Waded {
    limbs: Vec<TreadingLimb>,
    level: Option<f32>,
    put: Option<Jumps>,
}

impl Waded {
    fn wading(&self) -> Option<LimbsInLiquid<'_>> {
        self.level.map(|level| LimbsInLiquid {
            limbs: &self.limbs,
            level,
        })
    }
}

/// The rows and the columns of the field the liquid is broken in.
struct StirredCells {
    rows: Range<usize>,
    columns: Range<usize>,
}

impl StirredCells {
    /// These and `other` together.
    fn with(&self, other: &StirredCells) -> StirredCells {
        StirredCells {
            rows: self.rows.start.min(other.rows.start)..self.rows.end.max(other.rows.end),
            columns: self.columns.start.min(other.columns.start)
                ..self.columns.end.max(other.columns.end),
        }
    }

    /// Where they lie once the field's corner has `moved` that many cells, none once they all
    /// lie off it.
    fn carried(&self, moved: IVec2) -> Option<StirredCells> {
        let along = |cells: &Range<usize>, moved: i32| {
            let on = |cell: usize| (cell as i32 - moved).clamp(0, RIPPLE_SIDE as i32) as usize;
            on(cells.start)..on(cells.end)
        };
        let (rows, columns) = (along(&self.rows, moved.y), along(&self.columns, moved.x));
        (!rows.is_empty() && !columns.is_empty()).then_some(StirredCells { rows, columns })
    }
}

/// A row of the field, from its west to its east.
type RippleRow = [f32; RIPPLE_SIDE];

/// How far the mean of the cells round the one at `column` of the row `here` stands over it, the
/// rows to its `north` and `south` given: the cells straight across weigh four times the ones
/// cornerwise, which spreads a ripple alike every way over the grid.
fn around(north: &RippleRow, here: &RippleRow, south: &RippleRow, column: usize) -> f32 {
    let (west, east) = (column - 1, column + 1);
    (4.0 * (here[west] + here[east] + north[column] + south[column])
        + north[west]
        + north[east]
        + south[west]
        + south[east]
        - 20.0 * here[column])
        / 6.0
}

/// Carries what `held` holds to where it lies once the field's corner has `moved` that many
/// cells, levelling the cells that came into the field and its rim.
fn carry(held: &mut [f32], moved: IVec2) {
    let side = RIPPLE_SIDE;
    let offset = moved.y as isize * side as isize + moved.x as isize;
    let size = held.len();
    if offset > 0 {
        held.copy_within(offset as usize.., 0);
    } else {
        held.copy_within(..size - offset.unsigned_abs(), offset.unsigned_abs());
    }
    let entered = |moved: i32| -> Range<usize> {
        let cells = moved.unsigned_abs() as usize;
        if moved > 0 {
            side - cells..side
        } else {
            0..cells
        }
    };
    let (rows, columns) = (entered(moved.y), entered(moved.x));
    held[rows.start * side..rows.end * side].fill(0.0);
    for row in held.chunks_exact_mut(side) {
        row[columns.clone()].fill(0.0);
        row[0] = 0.0;
        row[side - 1] = 0.0;
    }
    held[..side].fill(0.0);
    held[size - side..].fill(0.0);
}

/// How long a step of the field is, in seconds, and how many of them one frame runs at most: a
/// frame that took longer leaves the ripples that much behind.
const STEP: f32 = 1.0 / 60.0;
const MOST_STEPS: usize = 4;

/// How many lengths of fading leave a twentieth of a ripple, and after how many times as long
/// as a ripple lasts unbroken liquid lies still again.
const SPENT_LENGTHS: f32 = 3.0;
const SPENT_AFTER: f32 = 2.0;

/// How little of the liquid a place fully struck raises still tells as a ripple, and how many
/// cells of liquid under it stay round the broken liquid: a ripple's foot rises in them before it
/// tells, so letting go of the rim never holds a ripple back.
const FADED: f32 = 0.0001;
const CALM_RIM: usize = 8;

/// How far from the field's middle, in cells, the camera's subject strays before the field
/// follows it.
const STRAYS: i32 = RIPPLE_SIDE as i32 / 8;

/// How wide the edge of flesh is laid in the surface, and the narrowest place a strike is laid
/// over, from its middle: what the field's cells can hold without a ripple taking their shape.
const EDGE: f32 = RIPPLE_CELL.0 as f32 * 1.5;
const FINEST: f32 = RIPPLE_CELL.0 as f32 * 2.0;

/// How much of the way a cell's motion is evened out with that of the cells round it in a step.
const EVENS: f32 = 0.06;

/// How many cells of the field each way share one reading of which liquid lies under them, how
/// many such blocks the field holds each way, and what marks a block no liquid that ripples
/// lies under.
const BLOCK: usize = 8;
const BLOCKS: usize = RIPPLE_SIDE / BLOCK;
const SMOOTH: u8 = u8::MAX;

/// How many drops of rain strike the field in a frame at most.
const MOST_DROPS: f32 = 256.0;

/// Keeps the field over the same liquid as the views' origin moves under it.
fn keep_over_origin(mut moved: MessageReader<OriginMoved>, mut field: ResMut<RippleField>) {
    for OriginMoved(by) in moved.read() {
        let cells = (*by / RIPPLE_CELL.0 as f32).round().as_ivec2();
        field.corner -= cells;
    }
}
