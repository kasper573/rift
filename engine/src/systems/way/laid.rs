//! What a way lays on its area: the ground graded and laid with its terrain along every stretch
//! of it that lies dry, a deck over liquid too deep to ford, steps up what is steeper than it
//! holds, and what its kind stands along its sides.

use super::{Way, WayDef};
use crate::core::content::Content;
use crate::core::geometry::inside_outline;
use crate::core::ground::{Deck, DeckRamp, Groundwork, TileKey};
use crate::core::math::{Offset, Pos};
use crate::core::units::Meters;
use crate::systems::area::automatic::{AutomaticPiece, LaidAutomatic, hidden};
use crate::systems::area::terrain::SurfaceId;
use crate::systems::build::laid::{
    LaidBuilder, LaidLine, LaidOn, SUNK, offset_line, stand_along, strip_outline,
};
use crate::systems::build::{ClimbLook, FloorLook, LaidFault, LaidWork, WallGap};

/// A stretch of a way between two places along its line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaySection {
    pub from: f64,
    pub to: f64,
}

/// What a way lays for bodies to stand on over the ground: a deck over liquid, or its steps.
pub struct WayDeck {
    pub deck: Deck,
    pub surface: Option<SurfaceId>,
    /// The share of one's pace kept on it.
    pub pace: f32,
    section: WaySection,
    built: WayBuilt,
}

impl WayDeck {
    /// The flight of steps it is, as its way's kind worked it out: none for a deck or a landing.
    pub fn steps(&self) -> Option<LaidAutomatic> {
        let ramp = self.deck.ramp.filter(|_| self.built == WayBuilt::Flight)?;
        Some(LaidAutomatic {
            piece: AutomaticPiece::Steps,
            line: vec![ramp.foot, ramp.top],
            prop: None,
        })
    }
}

/// What is built where a way lays a deck.
#[derive(Clone, Copy, PartialEq)]
enum WayBuilt {
    /// The slab of the kind's deck, on its posts.
    Slab,
    /// A flight of the kind's steps.
    Flight,
    /// Nothing: the ground a flight lands on at its top, which lies level there but is read
    /// as part of the rise from the ground's samples.
    Landing,
}

impl Way {
    /// How wide the way is.
    pub fn width(&self, content: &Content) -> Meters {
        self.width.unwrap_or(self.way.get(content).width)
    }

    /// The middle of its line.
    pub fn middle(&self) -> Pos<Meters> {
        let line = LaidLine::of(&self.points);
        line.at(line.length() / 2.0).0
    }

    /// The stretches of the way that lie dry, where liquid stands as deep over the ground as
    /// `depth` tells: all of it but where it meets liquid.
    pub fn dry(&self, depth: impl Fn(Pos<Meters>) -> f64) -> Vec<WaySection> {
        let line = LaidLine::of(&self.points);
        let along = stations(&line);
        let wet: Vec<bool> = along
            .iter()
            .map(|along| depth(line.at(*along).0) > 0.0)
            .collect();
        runs(&wet, |wet| !wet)
            .into_iter()
            .filter(|(first, last)| last > first)
            .map(|(first, last)| WaySection {
                from: along[first],
                to: along[last],
            })
            .collect()
    }

    /// The line of the way along `section` of it.
    pub fn stretch(&self, section: WaySection) -> Vec<Pos<Meters>> {
        LaidLine::of(&self.points).stretch(section.from, section.to)
    }

    /// The grade the way holds the ground to along each of its `dry` stretches.
    pub fn groundwork(&self, content: &Content, dry: &[WaySection]) -> Vec<Groundwork> {
        let def = self.way.get(content);
        dry.iter()
            .map(|section| Groundwork::Grade {
                path: self.stretch(*section),
                width: self.width(content),
                shoulder: def.shoulder,
                steepest: def.steepest,
            })
            .collect()
    }

    /// The outline of the ground the way takes along `section`.
    pub fn taken(&self, content: &Content, section: WaySection) -> Vec<Pos<Meters>> {
        let half = self.width(content).0 / 2.0;
        strip_outline(&self.stretch(section), (-half, half))
    }

    /// The stretches of the line through `points` the way passes through, each as wide as the
    /// way is where it crosses.
    pub fn gaps_in(&self, content: &Content, points: &[Pos<Meters>]) -> Vec<WallGap> {
        let half = self.width(content).0 / 2.0;
        let mut gaps = Vec::new();
        let mut walked = 0.0;
        for crossed in points.windows(2) {
            let run = crossed[1] - crossed[0];
            let length = run.length();
            for own in self.points.windows(2) {
                let way = own[1] - own[0];
                let turned = run.cross(way);
                if turned.abs() <= f64::EPSILON {
                    continue;
                }
                let apart = own[0] - crossed[0];
                let (on_line, on_way) = (apart.cross(way) / turned, apart.cross(run) / turned);
                if !(0.0..=1.0).contains(&on_line) || !(0.0..=1.0).contains(&on_way) {
                    continue;
                }
                // A way crossing at a slant opens the line for longer.
                let slant = (turned.abs() / (length * way.length())).max(SHARPEST_CROSSING);
                let (at, reach) = (walked + on_line * length, half / slant);
                gaps.push(WallGap {
                    from: at - reach,
                    to: at + reach,
                });
            }
            walked += length;
        }
        gaps
    }

    /// What the way lays for bodies to stand on over the ground of `on`: a deck over every
    /// stretch of liquid deeper than its kind fords, and steps up every stretch steeper than
    /// its kind holds. What it can lay neither over is told as a fault.
    pub fn decks(&self, on: &LaidOn, faults: &mut Vec<LaidFault>) -> Vec<WayDeck> {
        let content = on.content;
        let def = self.way.get(content);
        let line = LaidLine::of(&self.points);
        let half = self.width(content).0 / 2.0;
        let along: Vec<f64> = stations(&line);
        let ground: Vec<f64> = along
            .iter()
            .map(|along| on.ground(line.at(*along).0))
            .collect();
        let depth: Vec<f64> = along
            .iter()
            .map(|along| on.depth(line.at(*along).0))
            .collect();
        let mut decks = Vec::new();
        for (first, last) in runs(&depth, |depth| *depth > 0.0) {
            let deepest = depth[first..=last].iter().copied().fold(0.0, f64::max);
            if deepest <= def.ford.0 {
                continue;
            }
            let slab = def.deck.and_then(|deck| match deck.get(content).look {
                FloorLook::Slab { surface, thick, .. } => Some((surface, thick.0)),
                FloorLook::Ground { .. } => None,
            });
            let Some((surface, thick)) = slab else {
                faults.push(deep_liquid(def, deepest, line.at(along[first]).0));
                continue;
            };
            // The deck lands on each bank a metre past where the liquid ends, its slab lying
            // on the ground there.
            let (from, to) = (first.saturating_sub(2), (last + 2).min(along.len() - 1));
            let section = WaySection {
                from: along[from],
                to: along[to],
            };
            decks.push(WayDeck {
                deck: ramp(
                    strip_outline(&line.stretch(section.from, section.to), (-half, half)),
                    (line.at(section.from).0, ground[from] + thick),
                    (line.at(section.to).0, ground[to] + thick),
                ),
                surface: Some(surface),
                pace: 1.0,
                section,
                built: WayBuilt::Slab,
            });
        }
        let Some(steps) = def.steps else {
            return decks;
        };
        let climb = steps.get(content);
        let ClimbLook::Steps { rise, going, .. } = climb.look else {
            return decks;
        };
        let steepest = f64::from(def.steepest.0).to_radians().tan();
        let rises: Vec<f64> = (0..along.len().saturating_sub(1))
            .map(|at| (ground[at + 1] - ground[at]) / (along[at + 1] - along[at]).max(f64::EPSILON))
            .collect();
        // Under a deck and in the liquid the ground lies as steep as it likes.
        let wet: Vec<bool> = (0..along.len())
            .map(|at| {
                depth[at] > 0.0
                    || decks
                        .iter()
                        .any(|laid| (laid.section.from..=laid.section.to).contains(&along[at]))
            })
            .collect();
        let wet = |at: usize| wet[at];
        let steep: Vec<bool> = rises
            .iter()
            .enumerate()
            .map(|(at, rise)| {
                rise.abs() > steepest * STEEPER + 0.002 / STATION && !wet(at) && !wet(at + 1)
            })
            .collect();
        let mut flights: Vec<(WayDeck, WayDeck)> = Vec::new();
        for (first, last) in runs(&steep, |steep| *steep) {
            let (low, high) = if ground[last + 1] >= ground[first] {
                (first, last + 1)
            } else {
                (last + 1, first)
            };
            // The flight comes down from the top of the rise as steeply as its steps do, to
            // where it meets the ground.
            let down: isize = if low < high { -1 } else { 1 };
            let mut foot = low as isize;
            let lands = loop {
                let at = foot as usize;
                let run = (along[high] - along[at]).abs();
                if ground[high] - run * rise.0 / going.0 <= ground[at] + LANDS_WITHIN {
                    break true;
                }
                let next = foot + down;
                if next < 0 || next as usize >= along.len() || wet(next as usize) {
                    break false;
                }
                foot = next;
            };
            let climbed = ground[high] - ground[foot as usize];
            if !lands {
                faults.push(LaidFault {
                    field: "/points",
                    rule: "a way too steep for its steps",
                    found: format!(
                        "{:.2} m to climb at {:.1}, {:.1}, with no room for steps rising {} m \
                         every {} m",
                        climbed,
                        line.at(along[high]).0.x,
                        line.at(along[high]).0.y,
                        rise.0,
                        going.0
                    ),
                    expected: "a way long enough below the rise for its steps to come down, or \
                               gentler ground"
                        .to_owned(),
                });
                continue;
            }
            let foot = foot as usize;
            let (foot_at, top_at) = (line.at(along[foot]).0, line.at(along[high]).0);
            let section = WaySection {
                from: along[foot].min(along[high]),
                to: along[foot].max(along[high]),
            };
            let onward = (top_at - foot_at).normalize() * LANDING;
            flights.push((
                WayDeck {
                    deck: ramp(
                        strip_outline(&[foot_at, top_at], (-half, half)),
                        (foot_at, ground[foot]),
                        (top_at, ground[high]),
                    ),
                    surface: None,
                    pace: climb.pace,
                    section,
                    built: WayBuilt::Flight,
                },
                WayDeck {
                    deck: Deck::level(
                        strip_outline(&[top_at, top_at + onward], (-half, half)),
                        Meters(ground[high]),
                    ),
                    surface: None,
                    pace: 1.0,
                    section,
                    built: WayBuilt::Landing,
                },
            ));
        }
        let left_out = hidden(
            &self.skips,
            AutomaticPiece::Steps,
            (flights.iter()).filter_map(|(flight, _)| flight.steps().map(|steps| steps.middle())),
        );
        decks.extend(
            (flights.into_iter().enumerate())
                .filter(|(index, _)| !left_out.contains(index))
                .flat_map(|(_, (flight, landing))| [flight, landing]),
        );
        decks
    }

    /// Builds what the way is over the ground of `on` beside the ground itself: the slab of
    /// each of its `decks` and what stands along it, its steps, and what its kind stands along
    /// its sides, but in the mouths `others`, the ground the ways it meets take, open in them.
    pub fn lay(
        &self,
        on: &LaidOn,
        decks: &[WayDeck],
        others: &[Vec<Pos<Meters>>],
        work: &mut LaidWork,
    ) {
        let content = on.content;
        let def = self.way.get(content);
        let line = LaidLine::of(&self.points);
        let width = self.width(content);
        let half = width.0 / 2.0;
        for laid in decks {
            let (from, to) = (laid.section.from, laid.section.to);
            let middle = line.at((from + to) / 2.0).0;
            let mut builder = LaidBuilder::at(middle, laid.deck.height.0);
            if laid.built == WayBuilt::Landing {
                continue;
            }
            if laid.built == WayBuilt::Flight {
                let (Some(steps), Some(ramp)) = (def.steps, laid.deck.ramp) else {
                    continue;
                };
                let ClimbLook::Steps {
                    material,
                    tile,
                    going,
                    ..
                } = steps.get(content).look
                else {
                    continue;
                };
                work.automatic.extend(laid.steps());
                let run = ramp.foot.distance_to(ramp.top);
                builder.flight(
                    material,
                    (tile, width),
                    (ramp.foot, laid.deck.height.0),
                    (ramp.top, laid.deck.height.0 + ramp.rise.0),
                    ((run / going.0).round() as u32).max(1),
                );
            } else if let Some(floor) = def.deck.map(|deck| deck.get(content))
                && let FloorLook::Slab {
                    material,
                    tile,
                    thick,
                    posts,
                    ..
                } = floor.look
            {
                builder.slab(material, (tile, thick), &laid.deck);
                let stretch = line.stretch(from, to);
                for side in [1.0, -1.0] {
                    let edge = offset_line(&stretch, side * half);
                    if let Some(posts) = posts {
                        let inset = side * (half - posts.thick.0 / 2.0);
                        let stood = LaidLine::of(&offset_line(&stretch, inset));
                        let count = (stood.length() / posts.every.0).ceil().max(1.0) as usize;
                        for post in 0..=count {
                            let at = stood.at(stood.length() * post as f64 / count as f64).0;
                            builder.post(
                                posts.material,
                                (posts.tile, posts.thick),
                                at,
                                (on.ground(at) - SUNK, laid.deck.height_at(at).0 - thick.0),
                            );
                        }
                    }
                    if let Some(held) = &floor.edge {
                        let foot = |at: Pos<Meters>| Some(laid.deck.height_at(at).0);
                        stand_along(
                            on,
                            (&mut builder, &mut *work),
                            &held.along,
                            &edge,
                            -side,
                            &foot,
                        );
                    }
                }
            }
            work.pieces.extend(builder.finish(content));
        }
        if def.edges.is_empty() {
            return;
        }
        let taken = |at: Pos<Meters>| others.iter().any(|other| inside_outline(other, at));
        let along = stations(&line);
        for side in [1.0, -1.0] {
            let out = |along: f64| {
                let (at, way) = line.at(along);
                at + Offset::new(-way.y, way.x) * (side * half)
            };
            let stands = |along: &f64| {
                let decked = decks
                    .iter()
                    .any(|laid| (laid.section.from..=laid.section.to).contains(along));
                !decked && on.depth(line.at(*along).0) <= 0.0 && !taken(out(*along))
            };
            let standing: Vec<bool> = along.iter().map(stands).collect();
            for (first, last) in runs(&standing, |stands| *stands) {
                if last == first {
                    continue;
                }
                let stretch = line.stretch(along[first], along[last]);
                let edge = offset_line(&stretch, side * half);
                let mut builder = LaidBuilder::at(out(along[first]), on.ground(out(along[first])));
                stand_along(
                    on,
                    (&mut builder, &mut *work),
                    &def.edges,
                    &edge,
                    side,
                    &|_| None,
                );
                work.pieces.extend(builder.finish(content));
            }
        }
    }
}

/// How far apart a way is measured along its line: as far as the ground's samples lie.
const STATION: f64 = 0.5;

/// How many times as steep as its kind holds a way runs before it lays steps: what reading a
/// grade back off the ground's samples, rounded to millimetres and laid across a bend, adds to
/// its slope is no steeper.
const STEEPER: f64 = 1.25;

/// How far past its top the ground a flight of steps lands on is stood on as the flight is: as
/// far as the rise it climbs is read into the ground beside it.
const LANDING: f64 = 1.0;

/// How near the ground a flight of steps comes down to count as landing on it.
const LANDS_WITHIN: f64 = 0.05;

/// The sharpest slant a way crossing a line is taken to cross it at, as the sine of the angle
/// between them: one running nearly along the line opens it no longer than this makes.
const SHARPEST_CROSSING: f64 = 0.25;

/// How far along `line` each place lies that a way along it is measured at.
fn stations(line: &LaidLine) -> Vec<f64> {
    let count = (line.length() / STATION).ceil().max(1.0) as usize;
    debug_assert!((TileKey::spacing(0).0 - STATION).abs() < f64::EPSILON);
    (0..=count)
        .map(|at| line.length() * at as f64 / count as f64)
        .collect()
}

/// The runs of `values` that `holds` holds for, each from its first place to its last.
fn runs<T>(values: &[T], holds: impl Fn(&T) -> bool) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut first = None;
    for (at, value) in values.iter().enumerate() {
        match (holds(value), first) {
            (true, None) => first = Some(at),
            (false, Some(start)) => {
                runs.push((start, at - 1));
                first = None;
            }
            _ => {}
        }
    }
    if let Some(start) = first {
        runs.push((start, values.len() - 1));
    }
    runs
}

/// A deck within `outline` rising evenly from `foot` to `top`, each where it lies and how high.
fn ramp(outline: Vec<Pos<Meters>>, foot: (Pos<Meters>, f64), top: (Pos<Meters>, f64)) -> Deck {
    Deck {
        outline,
        height: Meters(foot.1),
        ramp: Some(DeckRamp {
            foot: foot.0,
            top: top.0,
            rise: Meters(top.1 - foot.1),
        }),
    }
}

fn deep_liquid(def: &WayDef, deepest: f64, at: Pos<Meters>) -> LaidFault {
    LaidFault {
        field: "/points",
        rule: "a way through liquid too deep for it",
        found: format!(
            "{} meets liquid {:.2} m deep at {:.1}, {:.1}",
            def.name, deepest, at.x, at.y
        ),
        expected: format!(
            "liquid no deeper than the {} m its kind fords, a kind that lays a deck, or a way \
             that ends at the shore",
            def.ford.0
        ),
    }
}
