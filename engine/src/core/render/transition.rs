use bevy::prelude::*;
use bevy::render::render_resource::ShaderType;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, EnumString, VariantArray};

use super::camera::{self, View};
use super::present;
use crate::core::math::Pos;
use crate::core::units::{Meters, Radians, Seconds};

#[derive(
    Serialize,
    Deserialize,
    VariantArray,
    AsRefStr,
    EnumString,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
)]
pub enum ScreenTransition {
    #[default]
    Crumble,
    #[strum(serialize = "Tile wave")]
    TileWave,
    Sweep,
    Iris,
    #[strum(serialize = "Dither dissolve")]
    Dither,
    Fade,
}

impl ScreenTransition {
    fn pace(self) -> Pace {
        let (cover, uncover) = match self {
            ScreenTransition::Crumble => (0.55, 0.507),
            ScreenTransition::TileWave => (0.45, 0.492),
            ScreenTransition::Iris => (0.45, 0.48),
            ScreenTransition::Sweep => (0.4, 0.45),
            ScreenTransition::Dither => (0.4, 0.5),
            ScreenTransition::Fade => (0.3, 0.4),
        };
        Pace {
            cover: Seconds(cover),
            uncover: Seconds(uncover),
        }
    }
}

#[derive(Resource, Default, Clone, Copy)]
pub struct ScreenTransitionPreference(pub ScreenTransition);

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScreenTransitionPhase {
    Idle,
    Out,
    Hold,
    In,
}

/// Systems that work with the world on view. They hold off while a transition covers the old view:
/// the area being entered isn't on view yet, and whatever they would load for it then loads under
/// the full cover, where a long frame can't stutter the animation.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorldViewSystems;

/// Systems that stand the place on view itself: its ground, its scenery, its sky. They run
/// while a cover falls as at any other time: the view left is held as a picture under the
/// cover, so the place entered stands up behind it from the moment the character arrives, and
/// what takes it longest, worked out off the frame, has the cover's fall for a head start.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorldPlaceSystems;

pub fn covering(transition: Res<ActiveTransition>) -> bool {
    transition.phase() == ScreenTransitionPhase::Out
}

pub fn freeze(world: &mut World, viewed_at: Pos<Meters>, heading: Radians) {
    let Some(view) = camera::view_of(world) else {
        return;
    };
    let from = target_marks(world, &view, viewed_at).unwrap_or(TargetMarks {
        viewed: view.viewport() / 2.0,
    });
    let style = world.resource::<ScreenTransitionPreference>().0;
    present::hold_frame(world);
    world.resource_mut::<ActiveTransition>().0 = Some(Cut {
        style,
        played: Seconds(0.0),
        stood: Seconds(0.0),
        from,
        heading: screen_heading(heading),
        arrival: None,
        unseen: false,
    });
}

/// Covers the screen at once, with nothing on view behind the cover: a view that opens where none
/// stood before, as a session's first area does, is revealed from it like any other.
pub fn cover_unseen(world: &mut World, viewed_at: Pos<Meters>) {
    let from = camera::view_of(world)
        .and_then(|view| target_marks(world, &view, viewed_at))
        .unwrap_or(TargetMarks { viewed: Vec2::ZERO });
    let style = world.resource::<ScreenTransitionPreference>().0;
    world.resource_mut::<ActiveTransition>().0 = Some(Cut {
        style,
        played: style.pace().cover,
        stood: Seconds(0.0),
        from,
        heading: Vec2::X,
        arrival: None,
        unseen: true,
    });
}

pub fn reveal(world: &mut World, viewed_at: Pos<Meters>) {
    camera::forget_history(world);
    if let Some(cut) = world.resource_mut::<ActiveTransition>().0.as_mut()
        && cut.arrival.is_none()
    {
        cut.arrival = Some(Arrival {
            at: cut.played,
            viewed_at,
        });
    }
}

pub fn abort(world: &mut World) {
    world.resource_mut::<ActiveTransition>().0 = None;
}

/// A long frame pauses the transition rather than skipping part of it.
const LONGEST_STEP: Seconds = Seconds(1.0 / 30.0);

/// How long a cover stands still at the most before it begins to fall, over frames too long to
/// show it falling: the frames that first show the place entered are long ones, and pass under
/// the picture of the view left, which can't stutter, rather than in the cover's first steps.
const STANDSTILL: Seconds = Seconds(0.25);

#[derive(Resource, Default)]
pub struct ActiveTransition(Option<Cut>);

impl ActiveTransition {
    pub fn phase(&self) -> ScreenTransitionPhase {
        self.0
            .as_ref()
            .map_or(ScreenTransitionPhase::Idle, |cut| cut.progress().phase)
    }

    /// Whether the cover stands whole over the world, so nothing of it shows until it falls.
    pub fn hides_world(&self) -> bool {
        self.phase() == ScreenTransitionPhase::Hold
    }

    /// Whether the place the view stands in is yet to show: the cover falls over a picture of the
    /// view left, or stands whole.
    pub fn covers_place(&self) -> bool {
        matches!(
            self.phase(),
            ScreenTransitionPhase::Out | ScreenTransitionPhase::Hold
        )
    }

    pub(super) fn advance(
        &mut self,
        frame: Seconds,
        world: &World,
        view: Option<View>,
    ) -> CutUniform {
        let Some(cut) = &mut self.0 else {
            return CutUniform::IDLE;
        };
        let stands = cut.played.0 == 0.0 && frame > LONGEST_STEP && cut.stood < STANDSTILL;
        if stands {
            cut.stood += frame;
        } else {
            cut.played += frame.min(LONGEST_STEP);
        }
        let progress = cut.progress();
        if progress.phase == ScreenTransitionPhase::Idle {
            self.0 = None;
            return CutUniform::IDLE;
        }
        let size = view.map_or(Vec2::ONE, |view| view.viewport());
        let to = cut
            .arrival
            .as_ref()
            .zip(view.as_ref())
            .and_then(|(arrival, view)| target_marks(world, view, arrival.viewed_at))
            .unwrap_or(cut.from);
        CutUniform {
            style: cut.style as u32,
            out_progress: progress.cover,
            in_progress: progress.uncover,
            time: cut.played.0,
            tile: GRID_TEXELS,
            from_radius: radius(cut.from, size),
            to_radius: radius(to, size),
            from_anchor: cut.from.viewed,
            to_anchor: to.viewed,
            from_grid: cut.from.viewed,
            to_grid: to.viewed,
            sweep: -cut.heading,
            from_reach: reach(cut.from, size),
            to_reach: reach(to, size),
            unseen: u32::from(cut.unseen),
        }
    }
}

#[derive(ShaderType, Clone, Copy, Debug, PartialEq)]
pub(super) struct CutUniform {
    style: u32,
    out_progress: f32,
    in_progress: f32,
    time: f32,
    tile: f32,
    from_radius: f32,
    to_radius: f32,
    from_anchor: Vec2,
    to_anchor: Vec2,
    from_grid: Vec2,
    to_grid: Vec2,
    sweep: Vec2,
    from_reach: f32,
    to_reach: f32,
    unseen: u32,
}

impl CutUniform {
    pub(super) const IDLE: CutUniform = CutUniform {
        style: 0,
        out_progress: 1.0,
        in_progress: 1.0,
        time: 0.0,
        tile: 1.0,
        from_radius: 1.0,
        to_radius: 1.0,
        from_anchor: Vec2::ZERO,
        to_anchor: Vec2::ZERO,
        from_grid: Vec2::ZERO,
        to_grid: Vec2::ZERO,
        sweep: Vec2::X,
        from_reach: 1.0,
        to_reach: 1.0,
        unseen: 0,
    };
}

struct Pace {
    cover: Seconds,
    uncover: Seconds,
}

struct Cut {
    style: ScreenTransition,
    played: Seconds,
    /// How long the cover has stood still before beginning to fall.
    stood: Seconds,
    from: TargetMarks,
    heading: Vec2,
    arrival: Option<Arrival>,
    /// Whether nothing was on view as the cover fell, so none of the old view shows through it.
    unseen: bool,
}

struct Arrival {
    at: Seconds,
    viewed_at: Pos<Meters>,
}

/// Where the viewed point shows in the world's picture, in its pixels.
#[derive(Clone, Copy)]
struct TargetMarks {
    viewed: Vec2,
}

/// The cells a transition works in, in pixels of the world's picture.
const GRID_TEXELS: f32 = 24.0;

struct Progress {
    cover: f32,
    uncover: f32,
    phase: ScreenTransitionPhase,
}

impl Cut {
    fn progress(&self) -> Progress {
        let pace = self.style.pace();
        let uncover_from = self
            .arrival
            .as_ref()
            .map(|arrival| Seconds(arrival.at.0.max(pace.cover.0)));
        let cover = fraction(self.played, pace.cover);
        let uncover = uncover_from.map_or(0.0, |from| fraction(self.played - from, pace.uncover));
        let phase = if cover < 1.0 {
            ScreenTransitionPhase::Out
        } else if uncover_from.is_none_or(|from| self.played < from) {
            ScreenTransitionPhase::Hold
        } else if uncover < 1.0 {
            ScreenTransitionPhase::In
        } else {
            ScreenTransitionPhase::Idle
        };
        Progress {
            cover,
            uncover,
            phase,
        }
    }
}

fn fraction(elapsed: Seconds, span: Seconds) -> f32 {
    (elapsed.0 / span.0).clamp(0.0, 1.0)
}

fn target_marks(world: &World, view: &View, viewed_at: Pos<Meters>) -> Option<TargetMarks> {
    let ground = camera::ground_height(world, viewed_at);
    let point = world
        .resource::<super::RenderOrigin>()
        .world_point(viewed_at, ground);
    let viewed = view.project(point)?;
    Some(TargetMarks { viewed })
}

fn corners(size: Vec2) -> [Vec2; 4] {
    [
        Vec2::ZERO,
        Vec2::new(size.x, 0.0),
        Vec2::new(0.0, size.y),
        size,
    ]
}

fn radius(marks: TargetMarks, size: Vec2) -> f32 {
    corners(size)
        .into_iter()
        .map(|corner| corner.distance(marks.viewed))
        .fold(0.0, f32::max)
        + 1.0
}

fn reach(marks: TargetMarks, size: Vec2) -> f32 {
    let cell = |at: Vec2| ((at - marks.viewed) / GRID_TEXELS).floor();
    let center = cell(marks.viewed);
    corners(size - Vec2::ONE)
        .into_iter()
        .map(|corner| {
            let apart = (cell(corner) - center).abs();
            apart.x + apart.y
        })
        .fold(1.0, f32::max)
}

fn screen_heading(heading: Radians) -> Vec2 {
    let heading = heading.heading();
    Vec2::new(heading.x as f32, heading.y as f32)
}
