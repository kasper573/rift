//! The editor's scenarios, played as a designer works an area: on the area the game starts in, the
//! stage turned, panned, zoomed and flown across, drawn back from the ground in steps and looked
//! round at each, its ground sculpted and painted with brushes
//! small and wide, ponds dug and flooded, props placed, moved, scattered, copied and pasted, edits undone and done
//! again, the scene's tree browsed and what it holds framed, and another area opened and left; and
//! on the area of the game's home place, which may be far larger, the stage drawn back over all it
//! takes in. Every target comes from what the editor's probe reports, and what a scenario picks
//! from the game (a prop, a terrain, a water, another area) from the game's own content, so a
//! scenario names nothing of any game.

use std::cell::Cell;

use editor::views::area::camera::LENS;
use engine::core::content::{Content, ContentScope, with_content};
use engine::core::math::{Offset, Pos};
use engine::core::units::{Meters, Seconds, WindowPx};
use engine::systems::GameSettings;
use engine::systems::area::prop::{Footprint, PropDef};
use engine::systems::area::{AreaDef, AreaId};
use engine::systems::input::map::KeyModifiers;
use engine::systems::probe::{
    EditorSnapshot, EditorStage, GameAnswers, ProbeGameQuestion, ProbeUiElement, ProbeWater,
};

use crate::bench::editor::{CTRL, EditorDriver};
use crate::bench::frames::{Allowance, Allowances, Class};
use crate::bench::hands::{self, BUDGET, Failure};
use crate::bench::scenario::Button;

/// The opening: from the editor's first frame until the area stands in view, measured on every
/// editor the bench starts.
pub const OPENING: &str = "editor-open";

type Play = Box<dyn Fn(&mut EditorDriver) -> Result<(), Failure>>;

pub struct EditorScenario {
    pub name: &'static str,
    pub class: Class,
    /// What its frames are allowed at each video setting.
    pub allowed: Allowances,
    /// Played before the frames count, to bring the scene about.
    pub setup: Play,
    /// Played over and over until the scenario's least time has passed, then through to its end.
    pub script: Play,
}

/// What the scenarios pick from the game: names a designer would type to find them.
struct Picks {
    start: AreaId,
    prop: Option<String>,
    terrain: Option<String>,
    water: Option<String>,
    other_area: Option<String>,
}

impl Picks {
    /// The first prop of the game nobody walks around, so that placing or scattering it anywhere
    /// changes no walk the game checks; the first terrain and the first water the area the game
    /// starts in lays, each by the name its file goes by; and the widest other area of the game,
    /// by its path.
    fn of(content: &Content) -> Picks {
        let start = content.built::<GameSettings>().initial_spawn.area;
        let def = start.get(content);
        let stem = |path: &str| {
            let file = path.rsplit('/').next().unwrap_or(path);
            file.split('.').next().unwrap_or(file).to_owned()
        };
        Picks {
            start,
            prop: content
                .table::<PropDef>()
                .iter()
                .filter(|(_, prop)| prop.footprint == Footprint::None)
                .map(|(id, _)| id.path(content))
                .min()
                .map(stem),
            terrain: def.terrains.first().map(|id| stem(id.path(content))),
            water: def.waters.first().map(|id| stem(id.path(content))),
            other_area: content
                .table::<AreaDef>()
                .iter()
                .filter(|&(id, _)| id != start)
                .max_by_key(|(_, area)| u64::from(area.size.width) * u64::from(area.size.height))
                .map(|(id, _)| id.path(content).to_owned()),
        }
    }
}

/// The scenarios played on the area the game starts in, in the order they play.
pub fn catalogue(content: &Content) -> Vec<EditorScenario> {
    let picks = Picks::of(content);
    let mut scenarios = vec![
        EditorScenario {
            allowed: Allowances {
                highest: Allowance {
                    stalls: 1,
                    missing_frames: 20,
                    arrival: Seconds(2.5),
                    ..Allowance::STANDARD
                },
                lowest: Allowance {
                    slow_share: 0.05,
                    missing_frames: 15,
                    ..Allowance::STANDARD
                },
            },
            ..scenario("editor-camera", Class::Typical, stage_camera)
        },
        EditorScenario {
            allowed: Allowances {
                highest: Allowance {
                    stalls: 1,
                    ..Allowance::STANDARD
                },
                lowest: Allowance {
                    slow_share: 0.03,
                    missing_frames: 50,
                    ..Allowance::STANDARD
                },
            },
            ..scenario("editor-zoom-out", Class::Typical, zoom_out)
        },
        EditorScenario {
            allowed: Allowances {
                highest: Allowance {
                    stalls: 1,
                    ..Allowance::STANDARD
                },
                lowest: Allowance {
                    stalls: 1,
                    ..Allowance::STANDARD
                },
            },
            ..scenario("editor-fly", Class::Busy, fly_low)
        },
        EditorScenario {
            allowed: Allowances {
                highest: Allowance {
                    arrival: Seconds(2.5),
                    ..Allowance::STANDARD
                },
                ..Allowances::STANDARD
            },
            ..scenario("editor-jump", Class::Busy, jump_about)
        },
        EditorScenario {
            setup: tool(SCULPT),
            ..scenario("editor-brush", Class::Busy, |driver| {
                strokes(driver, STROKE)
            })
        },
        EditorScenario {
            setup: Box::new(|driver| {
                take_tool(driver, SCULPT)?;
                draw_back_by(driver, WIDE_LINES)?;
                resize_brush(driver, BRUSH_STEPS)
            }),
            ..scenario("editor-brush-wide", Class::Busy, |driver| {
                strokes(driver, WIDE_STROKE)
            })
        },
    ];
    if let Some(prop) = picks.prop.clone() {
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_tool(driver, PLACE)?;
                pick_palette_prop(driver, &prop)
            }),
            ..scenario("editor-place", Class::Busy, place_props)
        });
    }
    scenarios.push(EditorScenario {
        setup: Box::new(|driver| {
            take_tool(driver, SELECT)?;
            draw_in_to_marks(driver)
        }),
        ..scenario("editor-move", Class::Busy, move_marks)
    });
    if let Some(prop) = picks.prop {
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_tool(driver, SCATTER)?;
                pick_palette_prop(driver, &prop)?;
                close_in(driver)?;
                back_to_patches(driver)
            }),
            ..scenario("editor-scatter", Class::Busy, scatter_regions)
        });
    }
    scenarios.extend([
        EditorScenario {
            setup: tool(SELECT),
            ..scenario("editor-clipboard", Class::Busy, copy_paste)
        },
        EditorScenario {
            setup: tool(SCULPT),
            ..scenario("editor-undo", Class::Busy, undo_redo)
        },
        EditorScenario {
            allowed: Allowances {
                highest: Allowance {
                    slow_share: 0.05,
                    stalls: 1,
                    missing_frames: 10,
                    ..Allowance::STANDARD
                },
                lowest: Allowance {
                    slow_share: 0.10,
                    missing_frames: 10,
                    ..Allowance::STANDARD
                },
            },
            ..scenario("editor-scene", Class::Typical, browse_scene)
        },
    ]);
    if let Some(terrain) = picks.terrain {
        let pass = Cell::new(0);
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_tool(driver, PAINT)?;
                pick_in_inspector(driver, "terrain", &terrain)
            }),
            ..scenario("editor-paint", Class::Busy, move |driver| {
                pass.set(pass.get() + 1);
                fresh_strokes(driver, pass.get())
            })
        });
    }
    if let Some(water) = picks.water {
        let land = DryLand {
            content: content.clone(),
            area: picks.start,
        };
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_tool(driver, WATER)?;
                pick_in_inspector(driver, "water", &water)
            }),
            script: Box::new(move |driver| floods(driver, &land)),
            ..scenario("editor-water", Class::Busy, |_| Ok(()))
        });
    }
    if let Some(area) = picks.other_area {
        scenarios.push(EditorScenario {
            script: Box::new(move |driver| switch_area(driver, &area)),
            allowed: Allowances {
                highest: Allowance {
                    slow_share: 0.05,
                    ..Allowance::STANDARD
                },
                lowest: Allowance {
                    slow_share: 0.02,
                    ..Allowance::STANDARD
                },
            },
            ..scenario("editor-switch", Class::Busy, |_| Ok(()))
        });
    }
    scenarios
}

/// The scenarios played on the area the game's home place lies in, which may be far larger than
/// the one the game starts in.
pub fn overview_catalogue() -> Vec<EditorScenario> {
    vec![EditorScenario {
        setup: Box::new(|driver| draw_back(driver).map(drop)),
        allowed: Allowances::slow_at_lowest(0.02),
        ..scenario("editor-overview", Class::Typical, overview_camera)
    }]
}

fn scenario(
    name: &'static str,
    class: Class,
    script: impl Fn(&mut EditorDriver) -> Result<(), Failure> + 'static,
) -> EditorScenario {
    EditorScenario {
        name,
        class,
        allowed: Allowances::STANDARD,
        setup: Box::new(|_| Ok(())),
        script: Box::new(script),
    }
}

fn tool(key: &'static str) -> Play {
    Box::new(move |driver| take_tool(driver, key))
}

/// The stage turned and panned there and back, flicked in, flicked back out as far as the
/// camera draws back, and turned quickly there.
fn stage_camera(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    turn(driver, middle, ORBIT_DRAG)?;
    pan(driver, middle, PAN_DRAG)?;
    pan(driver, middle, -PAN_DRAG)?;
    turn(driver, middle, -ORBIT_DRAG)?;
    let far = driver.stage_at_rest()?.distance;
    hands::move_pointer(driver, middle)?;
    let near = all_the_way(driver, -FLICK)?.distance;
    if near.0 >= far.0 {
        return Err(harness("the wheel flicked the camera no nearer"));
    }
    let stage = all_the_way(driver, FLICK)?;
    if stage.distance.0 < stage.farthest.0 {
        return Err(harness(&format!(
            "the wheel flicked the camera out only to {:.0} m of the {:.0} m it draws back to",
            stage.distance.0, stage.farthest.0
        )));
    }
    for dx in [QUICK_TURN, -QUICK_TURN, QUICK_TURN, -QUICK_TURN] {
        quick_turn(driver, middle, dx)?;
    }
    Ok(())
}

/// The stage drawn in as near as it comes, then drawn back a few lines at a time as far as it
/// draws back, turned all the way round at every stop: a designer rising slowly from the ground,
/// looking round at each height to see the area from there.
fn zoom_out(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    let mut height = all_the_way(driver, -FLICK)?.distance;
    loop {
        turn_round(driver, middle)?;
        hands::move_pointer(driver, middle)?;
        let next = driver.leap(RISE)?.distance;
        if next == height {
            return Ok(());
        }
        height = next;
    }
}

/// Turns the stage, drag after drag, until it has turned all the way round.
fn turn_round(driver: &mut EditorDriver, middle: Pos<WindowPx>) -> Result<(), Failure> {
    let mut turned = 0.0;
    while turned < std::f32::consts::TAU {
        let before = driver.stage_at_rest()?.yaw.0;
        turn(driver, middle, ORBIT_DRAG)?;
        let after = driver.stage_at_rest()?.yaw.0;
        let step = (after - before + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        turned += step.abs();
    }
    Ok(())
}

/// The stage drawn in close over the ground and dragged along it the same way, drag after drag,
/// as a designer flies low over an area looking for a spot, then all the way back.
fn fly_low(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    let before = close_in(driver)?;
    for direction in [1.0, -1.0] {
        for _ in 0..FLY_DRAGS {
            pan(driver, middle, FLY_DRAG * direction)?;
        }
    }
    hands::move_pointer(driver, middle)?;
    let after = driver.leap(FLICK)?;
    if after.distance.0 < before.distance.0 {
        driver.leap(FLICK)?;
    }
    Ok(())
}

/// The stage drawn in as near as it comes over its middle, and back a little: as close as a
/// designer works on a spot of ground. Gives the stage as it was before.
fn close_in(driver: &mut EditorDriver) -> Result<EditorStage, Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    let before = driver.stage_at_rest()?;
    all_the_way(driver, -FLICK)?;
    draw_back_by(driver, LOW_LINES)?;
    Ok(before)
}

/// The stage wheeled `lines` at a time, out when positive, until the camera draws back no farther
/// or comes no nearer: as far as it draws back, or as near as it comes, however wide the area.
fn all_the_way(driver: &mut EditorDriver, lines: i32) -> Result<EditorStage, Failure> {
    let mut last = driver.leap(lines)?;
    loop {
        let next = driver.leap(lines)?;
        if next.distance == last.distance {
            return Ok(next);
        }
        last = next;
    }
}

/// The stage drawn back as far as it goes, dragged far off, and drawn in close there, once each
/// way: a designer leaping to another part of the area and back.
fn jump_about(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    for drag in JUMPS {
        hands::move_pointer(driver, middle)?;
        all_the_way(driver, FLICK)?;
        pan(driver, middle, drag)?;
        hands::move_pointer(driver, middle)?;
        all_the_way(driver, -FLICK)?;
    }
    hands::move_pointer(driver, middle)?;
    all_the_way(driver, FLICK).map(drop)
}

/// The stage drawn back as far as the camera draws back.
fn draw_back(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    let stage = all_the_way(driver, FLICK)?;
    if stage.distance.0 < stage.farthest.0 {
        return Err(harness(&format!(
            "the wheel drew the camera back only to {:.0} m of the {:.0} m it draws back to",
            stage.distance.0, stage.farthest.0
        )));
    }
    driver.stood()?;
    Ok(())
}

/// The stage drawn back `lines` of the wheel, in when negative, and stood there.
fn draw_back_by(driver: &mut EditorDriver, lines: i32) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    driver.leap(lines)?;
    Ok(())
}

/// The stage, drawn back as far as it goes, turned and panned there and back, and turned
/// quickly there.
fn overview_camera(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    turn(driver, middle, ORBIT_DRAG)?;
    pan(driver, middle, PAN_DRAG)?;
    pan(driver, middle, -PAN_DRAG)?;
    turn(driver, middle, -ORBIT_DRAG)?;
    for dx in [QUICK_TURN, -QUICK_TURN, QUICK_TURN, -QUICK_TURN] {
        quick_turn(driver, middle, dx)?;
    }
    Ok(())
}

/// Strokes of the tool in hand across the stage's middle, `reach` pixels each way, each of
/// which must edit the area.
fn strokes(driver: &mut EditorDriver, reach: f32) -> Result<(), Failure> {
    let middle = driver.stage()?.viewport.center();
    strokes_at(driver, middle, reach)
}

fn strokes_at(driver: &mut EditorDriver, middle: Pos<WindowPx>, reach: f32) -> Result<(), Failure> {
    for dy in STROKE_ROWS {
        let before = driver.snapshot()?.undoable;
        hands::drag(
            driver,
            Button::Left,
            &KeyModifiers::default(),
            middle + Offset::new(-reach, dy),
            middle + Offset::new(reach, dy),
        )?;
        if !driver.edited_since(before)? {
            return Err(harness("a stroke left the area as it was"));
        }
    }
    Ok(())
}

/// Strokes of the brush in hand across the stage's middle as [`strokes`] lays them, each `pass`
/// [`PASS_SHIFT`] lower than the last, wrapping round: painting a terrain again where the last pass
/// painted it lays nothing new.
fn fresh_strokes(driver: &mut EditorDriver, pass: u32) -> Result<(), Failure> {
    let shift = (pass as f32 * PASS_SHIFT) % PASS_SHIFTS_WITHIN;
    let middle = driver.stage()?.viewport.center() + Offset::new(0.0, shift);
    strokes_at(driver, middle, STROKE)
}

/// Ponds dug on dry land round the stage's middle, as many as [`FLOODS`]: each dug with strokes
/// of the sculpt brush, Shift lowering it, and flooded with a click of the water tool, which fills
/// the pit it is clicked in. A pond whose flood spills past its pit, or that the game refuses, as
/// where it would drown ground someone must stand on, is left dry, and the next is dug.
fn floods(driver: &mut EditorDriver, land: &DryLand) -> Result<(), Failure> {
    let stage = driver.stage_at_rest()?;
    let mut laid = 0;
    for site in land.sites(&stage) {
        take_tool(driver, SCULPT)?;
        let undug = driver.snapshot()?.undoable;
        for _ in 0..DIG_STROKES {
            hands::drag(
                driver,
                Button::Left,
                &SHIFT,
                site - Offset::new(DIG_REACH, 0.0),
                site + Offset::new(DIG_REACH, 0.0),
            )?;
        }
        if !driver.edited_since(undug)? {
            continue;
        }
        let before = driver.snapshot()?.undoable;
        hands::move_pointer(driver, site)?;
        hands::key(driver, WATER)?;
        let would = hands::wait_for(
            driver,
            "the water tool to show the flood whole",
            BUDGET,
            |snapshot| {
                let says = |starts: &str| {
                    snapshot.ui.iter().any(|element| {
                        element
                            .text
                            .as_deref()
                            .is_some_and(|text| text.starts_with(starts))
                    })
                };
                if FLOOD_SPILLS.iter().any(|spills| says(spills)) {
                    return Some(false);
                }
                (!says(FLOOD_READING) && !says(FLOOD_SPREADING)).then(|| says(FLOOD_WOULD))
            },
        )?;
        if !would {
            continue;
        }
        hands::click(driver, Button::Left, 1)?;
        if driver.edited_since(before)? {
            laid += 1;
            if laid == FLOODS {
                return Ok(());
            }
        }
    }
    Err(harness("too few ponds dug on dry land flooded"))
}

/// The ground of the area a scenario plays on, as the game tells where it lies dry.
struct DryLand {
    content: Content,
    area: AreaId,
}

impl DryLand {
    /// Where the stage shows dry land round its middle, as many as [`FLOOD_TRIES`]: points spread
    /// evenly over the ground round what the camera looks at, nearest first, each kept where the
    /// game says no water lies and it shows well inside the stage.
    fn sites(&self, stage: &EditorStage) -> Vec<Pos<WindowPx>> {
        let mut answers = GameAnswers::default();
        let reach = stage.distance.0 * SITES_REACH;
        let inside = stage.viewport.inflate(-SITE_MARGIN, -SITE_MARGIN);
        (1..=SITES_LOOKED_AT)
            .filter_map(|index| {
                let turn = f64::from(index) * GOLDEN_TURN;
                let off = reach * (f64::from(index) / f64::from(SITES_LOOKED_AT)).sqrt();
                let at = Pos::new(
                    stage.target.x + off * turn.cos(),
                    stage.target.y + off * turn.sin(),
                );
                let question = ProbeGameQuestion::Water {
                    area: self.area,
                    at,
                };
                let answer = answers.answer(&self.content, &question);
                let (water, _) = with_content(ContentScope::of(&self.content), || {
                    serde_json::from_str::<ProbeWater>(&answer)
                });
                let water = water.ok()?;
                let site = stage.window_point(at, water.ground);
                (water.water.is_none() && inside.contains(site)).then_some(site)
            })
            .take(FLOOD_TRIES as usize)
            .collect()
    }
}

/// Props of the palette's pick put down with a click each, in a ring round the stage's middle.
fn place_props(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage()?.viewport.center();
    for spot in ring(middle, PLACE_RING, PLACES) {
        let before = driver.snapshot()?.undoable;
        hands::move_pointer(driver, spot)?;
        hands::click(driver, Button::Left, 1)?;
        if !driver.edited_since(before)? {
            return Err(harness("a click of the place tool placed nothing"));
        }
    }
    Ok(())
}

/// Scatters of the palette's pick laid by dragging a region out, one after another.
fn scatter_regions(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage()?.viewport.center();
    for corner in ring(middle, SCATTER_RING, SCATTERS) {
        let before = driver.snapshot()?.undoable;
        hands::drag(
            driver,
            Button::Left,
            &KeyModifiers::default(),
            corner,
            corner + SCATTER_SPAN,
        )?;
        if !driver.edited_since(before)? {
            return Err(harness("a drag of the scatter tool laid no scatter"));
        }
    }
    Ok(())
}

/// The stage drawn back from close in until a drag of the scatter tool strews a patch of
/// ground a designer would, whatever the area's ground looks like up close.
fn back_to_patches(driver: &mut EditorDriver) -> Result<(), Failure> {
    loop {
        let stage = driver.stage_at_rest()?;
        let across = Meters(f64::from(SCATTER_SPAN.y) * metres_per_pixel(&stage));
        if across.0 >= SCATTER_PATCH.0 {
            return Ok(());
        }
        if stage.distance.0 >= stage.farthest.0 {
            return Err(harness(&format!(
                "a scatter drag strews only {:.2} m drawn back as far as the camera goes",
                across.0
            )));
        }
        draw_back_by(driver, 1)?;
    }
}

/// How much ground a pixel of the stage's middle spans, at the least: as a view straight down,
/// which a tilted view only stretches.
fn metres_per_pixel(stage: &EditorStage) -> f64 {
    let lens = f64::from(LENS.radians().0);
    2.0 * stage.distance.0 * (lens / 2.0).tan() / f64::from(stage.viewport.height().max(1.0))
}

/// The stage wheeled in a line at a time until it shows [`MOVES`] things to move clear of the
/// pins, as a designer draws in to what they move: drawn back over a neighbourhood, a town's
/// things stand under the pins of the places in it.
fn draw_in_to_marks(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    loop {
        let stage = driver.stage_at_rest()?;
        if movable(&stage).len() >= MOVES {
            return Ok(());
        }
        if driver.leap(-1)?.distance == stage.distance {
            return Err(harness(&format!(
                "the stage shows fewer than {MOVES} things to move however near it draws"
            )));
        }
    }
}

/// What the stage holds nearest its middle, as many as [`MOVES`], each far enough inside the
/// stage to be dragged [`MOVE`] and stay on it, and [`APART`] from every other mark: where two
/// show as one, a press picks only one of them.
fn movable(stage: &EditorStage) -> Vec<Pos<WindowPx>> {
    let marks: Vec<Pos<WindowPx>> = stage.marks.iter().map(|mark| mark.at).collect();
    let alone = |at: Pos<WindowPx>| {
        marks
            .iter()
            .filter(|&&other| (other - at).length() < APART)
            .count()
            == 1
    };
    marks
        .iter()
        .copied()
        .filter(|&at| {
            stage
                .viewport
                .inflate(-MOVE.x.abs(), -MOVE.y.abs())
                .contains(at)
                && alone(at)
        })
        .take(MOVES)
        .collect()
}

/// What the stage holds nearest its middle dragged a little way, one after another, each drag
/// an edit.
fn move_marks(driver: &mut EditorDriver) -> Result<(), Failure> {
    let stage = driver.stage_at_rest()?;
    let middle = stage.viewport.center();
    let marks = movable(&stage);
    if marks.is_empty() {
        return Err(harness("the stage shows nothing to move near its middle"));
    }
    for from in marks {
        let before = driver.snapshot()?.undoable;
        hands::drag(
            driver,
            Button::Left,
            &KeyModifiers::default(),
            from,
            from + MOVE,
        )?;
        if !driver.edited_since(before)? {
            return Err(harness("a drag of a mark moved nothing"));
        }
        hands::move_pointer(driver, middle)?;
    }
    Ok(())
}

/// What the stage holds near its middle picked a few at once, copied, pasted beside, and the
/// pasted copies deleted again.
fn copy_paste(driver: &mut EditorDriver) -> Result<(), Failure> {
    let stage = driver.stage_at_rest()?;
    let middle = stage.viewport.center();
    let marks: Vec<Pos<WindowPx>> = stage
        .marks
        .iter()
        .map(|mark| mark.at)
        .take(COPIES)
        .collect();
    let Some((&first, rest)) = marks.split_first() else {
        return Err(harness("the stage shows nothing to copy near its middle"));
    };
    hands::move_pointer(driver, first)?;
    hands::click(driver, Button::Left, 1)?;
    for &mark in rest {
        hands::move_pointer(driver, mark)?;
        hands::hold(driver, &CTRL, |driver| {
            hands::click(driver, Button::Left, 1).map(drop)
        })?;
    }
    let picked = driver.settled()?.selected.len();
    if picked == 0 {
        return Err(harness("clicking the stage's marks picked nothing"));
    }
    driver.shortcut(CTRL, "c")?;
    let before = driver.snapshot()?.undoable;
    driver.shortcut(CTRL, "v")?;
    hands::move_pointer(driver, middle + PASTE_OFFSET)?;
    driver.settled()?;
    hands::click(driver, Button::Left, 1)?;
    if !driver.edited_since(before)? {
        return Err(harness("pasting placed nothing"));
    }
    let before = driver.snapshot()?.undoable;
    hands::key(driver, "Delete")?;
    if !driver.edited_since(before)? {
        return Err(harness("Delete deleted nothing"));
    }
    hands::key(driver, "Escape")?;
    Ok(())
}

/// Strokes of the brush, every one of them undone, then done again, then undone.
fn undo_redo(driver: &mut EditorDriver) -> Result<(), Failure> {
    let first = driver.snapshot()?.undoable;
    strokes(driver, STROKE)?;
    let made = driver.snapshot()?.undoable - first;
    for _ in 0..made {
        driver.undo()?;
    }
    for _ in 0..made {
        let before = driver.snapshot()?.undoable;
        driver.shortcut(CTRL_SHIFT, "z")?;
        hands::wait_for(driver, "the edit to be done again", BUDGET, |snapshot| {
            (snapshot.undoable > before).then_some(())
        })?;
    }
    Ok(())
}

/// The scene's tree scrolled down and back, and rows far apart in it picked and framed on the
/// stage, the camera carried to each.
fn browse_scene(driver: &mut EditorDriver) -> Result<(), Failure> {
    let trees = driver.trees()?;
    let tree = trees
        .trees
        .iter()
        .find(|tree| tree.name == SCENE_TREE && !tree.rows.is_empty())
        .ok_or_else(|| harness("the editor shows no scene tree with rows"))?
        .clone();
    hands::move_pointer(driver, tree.rect.center())?;
    for lines in [-TREE_SCROLL, TREE_SCROLL] {
        for _ in 0..TREE_SCROLLS {
            hands::wheel(driver, lines)?;
        }
        driver.settled()?;
    }
    let folders: Vec<_> = driver
        .trees()?
        .trees
        .into_iter()
        .find(|shown| shown.name == tree.name)
        .map(|shown| shown.rows)
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.folder && !row.open && tree.rect.contains(row.rect.center()))
        .take(FOLDERS)
        .collect();
    for folder in folders {
        hands::move_pointer(driver, folder.rect.center())?;
        show_folder(driver)?;
        let rows: Vec<_> = driver
            .trees()?
            .trees
            .into_iter()
            .find(|shown| shown.name == tree.name)
            .map(|shown| shown.rows)
            .unwrap_or_default()
            .into_iter()
            .filter(|row| !row.folder && tree.rect.contains(row.rect.center()))
            .take(FRAMED)
            .collect();
        for row in rows {
            hands::move_pointer(driver, row.rect.center())?;
            hands::click(driver, Button::Left, 1)?;
            driver.settled()?;
            let stage = driver.stage()?;
            hands::move_pointer(driver, stage.viewport.center())?;
            let since = hands::key(driver, "f")?.frame;
            driver.stage_at_rest()?;
            driver.arrived(since)?;
        }
        hands::move_pointer(driver, folder.rect.center())?;
        show_folder(driver)?;
    }
    hands::key(driver, "Escape")?;
    Ok(())
}

/// Double-clicks the scene tree's folder under the pointer, which opens or closes it and shows it
/// on the stage: the view taken to the folder, an arrival.
fn show_folder(driver: &mut EditorDriver) -> Result<(), Failure> {
    let since = hands::click(driver, Button::Left, 2)?.frame;
    driver.settled()?;
    driver.stage_at_rest()?;
    driver.arrived(since)?;
    Ok(())
}

/// Another area found by its path in the files' filter and opened, stood in view, then the tab
/// of the area the editor was on clicked and stood in view again: a designer going to another
/// area and back.
fn switch_area(driver: &mut EditorDriver, area: &str) -> Result<(), Failure> {
    let first = driver
        .snapshot()?
        .tab
        .ok_or_else(|| harness("the editor shows no tab"))?;
    driver.shortcut(CTRL, "p")?;
    driver.settled()?;
    driver.shortcut(CTRL, "a")?;
    hands::type_text(driver, area)?;
    driver.settled()?;
    let since = hands::key(driver, "Return")?.frame;
    hands::wait_for(driver, "the other area's tab", BUDGET, |snapshot| {
        (snapshot.tab.as_ref() != Some(&first) && snapshot.stage.is_some()).then_some(())
    })?;
    driver.arrived(since)?;
    let tab = driver
        .settled()?
        .ui
        .into_iter()
        .find(|element| element.button && element.text.as_ref() == Some(&first))
        .ok_or_else(|| harness(&format!("the editor shows no tab {first}")))?;
    hands::move_pointer(driver, tab.rect.center())?;
    let since = hands::click(driver, Button::Left, 1)?.frame;
    hands::wait_for(driver, "the first area's tab", BUDGET, |snapshot| {
        (snapshot.tab.as_ref() == Some(&first) && snapshot.stage.is_some()).then_some(())
    })?;
    driver.arrived(since)?;
    Ok(())
}

/// The prop `name` found in the palette by its name, typed over whatever its search held, and
/// picked by its card.
fn pick_palette_prop(driver: &mut EditorDriver, name: &str) -> Result<(), Failure> {
    let snapshot = driver.settled()?;
    let search = snapshot
        .ui
        .iter()
        .find(|element| element.editable && in_panel(&snapshot, element, "bottom"))
        .ok_or_else(|| harness("the palette shows no search"))?;
    take_keyboard(driver, search.rect.center())?;
    driver.shortcut(CTRL, "a")?;
    hands::type_text(driver, name)?;
    let snapshot = driver.settled()?;
    let card = snapshot
        .ui
        .iter()
        .filter(|element| {
            element.button
                && element.rect.height() >= PALETTE_CARD
                && in_panel(&snapshot, element, "bottom")
        })
        .find(|element| {
            element
                .text
                .as_deref()
                .and_then(|text| text.split('.').next())
                == Some(name)
        })
        .cloned()
        .ok_or_else(|| {
            let searched = snapshot
                .ui
                .iter()
                .find(|element| element.editable && in_panel(&snapshot, element, "bottom"))
                .and_then(|search| search.text.clone());
            let shown: Vec<&str> = snapshot
                .ui
                .iter()
                .filter(|element| element.button && in_panel(&snapshot, element, "bottom"))
                .filter_map(|element| element.text.as_deref())
                .collect();
            harness(&format!(
                "the palette shows no card of {name}, searched for {searched:?}: {shown:?}"
            ))
        })?;
    hands::move_pointer(driver, card.rect.center())?;
    hands::click(driver, Button::Left, 1)?;
    driver.settled()?;
    Ok(())
}

/// The file `name` picked in the field the label `label` names: the field beside the label
/// clicked, the name typed into the list it opens, and the first it lists taken.
fn pick_in_inspector(driver: &mut EditorDriver, label: &str, name: &str) -> Result<(), Failure> {
    let snapshot = driver.settled()?;
    let field = beside_label(&snapshot, label).ok_or_else(|| {
        harness(&format!(
            "the editor shows no field beside the label {label}"
        ))
    })?;
    take_keyboard(driver, field)?;
    hands::type_text(driver, name)?;
    driver.settled()?;
    hands::key(driver, "Return")?;
    driver.settled()?;
    Ok(())
}

/// Clicks at `at` until a field holds the keyboard, as a hand clicks again when no caret shows:
/// keys typed while none does are the editor's shortcuts.
fn take_keyboard(driver: &mut EditorDriver, at: Pos<WindowPx>) -> Result<(), Failure> {
    for _ in 0..CLICKS_TO_TAKE_KEYBOARD {
        hands::move_pointer(driver, at)?;
        hands::click(driver, Button::Left, 1)?;
        let snapshot = driver.settled()?;
        if snapshot
            .ui
            .iter()
            .any(|element| element.editable && element.focused)
        {
            return Ok(());
        }
    }
    Err(harness("no field takes the keyboard where the hand clicks"))
}

/// Where the field beside the label `label` shows: the first thing to its right on its line.
fn beside_label(snapshot: &EditorSnapshot, label: &str) -> Option<Pos<WindowPx>> {
    let label = snapshot
        .ui
        .iter()
        .find(|element| element.text.as_deref() == Some(label) && !element.button)?;
    let line = label.rect.center().y;
    snapshot
        .ui
        .iter()
        .filter(|element| {
            element.rect.min().x > label.rect.max().x
                && (element.rect.center().y - line).abs() <= label.rect.height()
        })
        .min_by(|a, b| a.rect.min().x.total_cmp(&b.rect.min().x))
        .map(|element| element.rect.center())
}

/// Whether `element` lies in the panel named `name`.
fn in_panel(snapshot: &EditorSnapshot, element: &ProbeUiElement, name: &str) -> bool {
    snapshot
        .panels
        .iter()
        .filter(|panel| panel.name == name)
        .any(|panel| panel.rect.contains(element.rect.center()))
}

/// `count` points evenly round `middle`, `radius` pixels off.
fn ring(middle: Pos<WindowPx>, radius: f32, count: u32) -> Vec<Pos<WindowPx>> {
    (0..count)
        .map(|index| {
            let angle = std::f32::consts::TAU * index as f32 / count as f32;
            middle + Offset::new(angle.cos() * radius, angle.sin() * radius)
        })
        .collect()
}

/// Grows the brush `steps` times, shrinks it when negative.
fn resize_brush(driver: &mut EditorDriver, steps: i32) -> Result<(), Failure> {
    let key = if steps > 0 {
        "bracketright"
    } else {
        "bracketleft"
    };
    let middle = driver.stage()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    for _ in 0..steps.unsigned_abs() {
        hands::key(driver, key)?;
    }
    Ok(())
}

/// Turns the stage by dragging `dx` pixels across with the right button, from `from`.
fn turn(driver: &mut EditorDriver, from: Pos<WindowPx>, dx: f32) -> Result<(), Failure> {
    let yaw = driver.stage_at_rest()?.yaw;
    hands::drag(
        driver,
        Button::Right,
        &KeyModifiers::default(),
        from,
        from + Offset::new(dx, 0.0),
    )?;
    hands::wait_for(driver, "the stage to turn", BUDGET, |snapshot| {
        snapshot
            .stage
            .as_ref()
            .is_some_and(|stage| stage.yaw.0 != yaw.0)
            .then_some(())
    })
}

/// Turns the stage as a quick flick of the hand with the right button held.
fn quick_turn(driver: &mut EditorDriver, from: Pos<WindowPx>, dx: f32) -> Result<(), Failure> {
    let yaw = driver.stage()?.yaw;
    hands::move_pointer(driver, from)?;
    hands::button_down(driver, Button::Right)?;
    let through: Vec<Pos<WindowPx>> = (1..=QUICK_STEPS)
        .map(|step| from + Offset::new(dx * step as f32 / QUICK_STEPS as f32, 0.0))
        .collect();
    hands::sweep(driver, &through)?;
    hands::button_up(driver, Button::Right)?;
    hands::wait_for(driver, "the stage to turn", BUDGET, |snapshot| {
        snapshot
            .stage
            .as_ref()
            .is_some_and(|stage| stage.yaw.0 != yaw.0)
            .then_some(())
    })
}

/// Pans the stage by dragging `by` pixels with the middle button, from `from`.
fn pan(
    driver: &mut EditorDriver,
    from: Pos<WindowPx>,
    by: Offset<WindowPx>,
) -> Result<(), Failure> {
    let target = driver.stage_at_rest()?.target;
    hands::drag(
        driver,
        Button::Middle,
        &KeyModifiers::default(),
        from,
        from + by,
    )?;
    hands::wait_for(driver, "the stage to pan", BUDGET, |snapshot| {
        snapshot
            .stage
            .as_ref()
            .is_some_and(|stage| stage.target != target)
            .then_some(())
    })
}

/// Takes the tool `key` stands for, with the pointer over the stage the key is for.
fn take_tool(driver: &mut EditorDriver, key: &str) -> Result<(), Failure> {
    let middle = driver.stage()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    hands::key(driver, key).map(drop)
}

fn harness(why: &str) -> Failure {
    Failure::Harness(why.to_owned())
}

const SELECT: &str = "v";
const SCULPT: &str = "s";
const PAINT: &str = "b";
const WATER: &str = "w";
const PLACE: &str = "p";
const SCATTER: &str = "g";
const SHIFT: KeyModifiers = KeyModifiers {
    shift: true,
    ..KeyModifiers::NONE
};
const CTRL_SHIFT: KeyModifiers = KeyModifiers {
    ctrl: true,
    shift: true,
    ..KeyModifiers::NONE
};
/// Pixels of drag that turn the stage, and pan it.
const ORBIT_DRAG: f32 = 320.0;
const PAN_DRAG: Offset<WindowPx> = Offset::new(220.0, 120.0);
/// Lines of the wheel, out when positive, in one quick flick.
const FLICK: i32 = 40;
/// Lines of the wheel each step of the zoom-out draws back.
const RISE: i32 = 6;
/// The tree the editor shows an area's scene in, by the name the probe reports it by.
const SCENE_TREE: &str = "scene";
const QUICK_TURN: f32 = 480.0;
const QUICK_STEPS: u32 = 16;
const STROKE: f32 = 160.0;
const WIDE_STROKE: f32 = 320.0;
const STROKE_ROWS: [f32; 3] = [-80.0, 0.0, 80.0];
/// Pixels each pass of the paint scenario strokes lower than the last, within a band of
/// [`PASS_SHIFTS_WITHIN`]: no multiple of it comes back to a row of [`STROKE_ROWS`] in a band.
const PASS_SHIFT: f32 = 23.0;
const PASS_SHIFTS_WITHIN: f32 = 240.0;
/// How many floods the water scenario lays, of how many spots it tries.
const FLOODS: u32 = 3;
const FLOOD_TRIES: u32 = 12;
/// What the Water tool's inspector says while it reads the ground under the pointer, while the
/// flood it shows spreads, and once it shows the flood a click lays there; and what it says of a
/// flood that spills past the pit it is shown in, which is no pond.
const FLOOD_READING: &str = "Point at the ground to see what a flood would fill";
const FLOOD_SPREADING: &str = "Spreading";
const FLOOD_WOULD: &str = "Would flood";
const FLOOD_SPILLS: [&str; 2] = ["Runs off the area", "Stops at its reach"];
/// Strokes of the sculpt brush that dig a pond, each `DIG_REACH` pixels either side of it.
const DIG_STROKES: u32 = 14;
const DIG_REACH: f32 = 12.0;
/// How far round what the camera looks at ponds are looked for, as a share of how far the camera
/// stands off it, how many points over that ground are looked at, and how far inside the stage's
/// edge a pond must show.
const SITES_REACH: f64 = 0.6;
const SITES_LOOKED_AT: u32 = 96;
const SITE_MARGIN: f32 = 48.0;
/// The turn between points laid on a sunflower's spiral, spreading them evenly over a disc.
const GOLDEN_TURN: f64 = 2.399_963_229_728_653;
/// Lines of the wheel the stage is drawn back from as near as it comes to fly low, and drawn back
/// from where it opens for the wide brush; the steps that grow the brush to its largest.
const LOW_LINES: i32 = 6;
const WIDE_LINES: i32 = 8;
const BRUSH_STEPS: i32 = 16;
/// How far a drag flying low carries the stage, and how many drags each way.
const FLY_DRAG: Offset<WindowPx> = Offset::new(0.0, 360.0);
const FLY_DRAGS: u32 = 8;
/// The drags that carry the stage, drawn back, to other parts of the area.
const JUMPS: [Offset<WindowPx>; 3] = [
    Offset::new(300.0, 0.0),
    Offset::new(-300.0, 200.0),
    Offset::new(0.0, -200.0),
];
const PLACES: u32 = 8;
const PLACE_RING: f32 = 140.0;
const SCATTERS: u32 = 4;
const SCATTER_RING: f32 = 120.0;
const SCATTER_SPAN: Offset<WindowPx> = Offset::new(90.0, 60.0);
/// The least ground a drag of the scatter tool strews across, well past the least the tool takes.
const SCATTER_PATCH: Meters = Meters(2.0);
const MOVES: usize = 4;
/// The least height of a card the palette shows a prop by.
const PALETTE_CARD: f32 = 64.0;
/// How many times a hand clicks a field before it gives up on the field taking the keyboard.
const CLICKS_TO_TAKE_KEYBOARD: u32 = 3;
const MOVE: Offset<WindowPx> = Offset::new(60.0, 40.0);
/// Pixels apart two marks must show for a press to tell them apart.
const APART: f32 = 12.0;
const COPIES: usize = 3;
const PASTE_OFFSET: Offset<WindowPx> = Offset::new(120.0, 80.0);
const TREE_SCROLL: i32 = 10;
const TREE_SCROLLS: u32 = 6;
const FOLDERS: usize = 2;
const FRAMED: usize = 3;
