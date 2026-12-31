//! The editor's scenarios, played as a designer works an area: on the area the game starts in, the
//! stage turned, panned, zoomed and flown across, drawn back from the ground in steps and looked
//! round at each, its ground sculpted and painted with brushes small and wide, hollows flooded,
//! props placed, moved, strewn, copied and pasted, packs of creatures put to live in boxes, floors,
//! ways and houses drawn, a house dragged across the ground, edits undone and done again, the
//! scene's tree browsed and what it holds framed, and another area opened and left; and on the area
//! of the game's home place, which may be far larger, the stage drawn back over all it takes in, and
//! the camera spun round where the game says.
//! Every target comes from what the editor's probe reports, and what a scenario arms from the game
//! (a prop, a creature, a terrain, a liquid, a floor, a way, a building, another area) from the
//! game's own content, so a scenario names nothing of any game.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use editor::views::area::camera::{LENS, LOOK_PER_PIXEL, OrbitCamera};
use editor::views::area::kinds::{Armed, ReadyCard};
use engine::core::content::{Content, ContentFile, ContentScope, with_content};
use engine::core::math::{Offset, Pos};
use engine::core::units::{Degrees, Meters, WindowPx};
use engine::core::work::wait_for;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{AreaDef, AreaId, TerrainDef};
use engine::systems::build::{BuildingDef, FloorDef};
use engine::systems::input::map::KeyModifiers;
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::probe::{
    EditorSearchAnswer, EditorSnapshot, EditorStage, EditorStageMark, EditorTab, EditorTreeRow,
    GameAnswers, ProbeGameQuestion, ProbeLiquid, ProbeUiElement,
};
use engine::systems::way::WayDef;
use engine::systems::{GameSettings, registry};

use crate::bench::desktop::SCREEN;
use crate::bench::editor::{CTRL, EditorDriver};
use crate::bench::frames::Class;
use crate::bench::hands::{self, BUDGET, Driven, Failure};
use crate::bench::scenario::Button;

/// The opening: from the editor's first frame until the area stands in view, measured on every
/// editor the bench starts.
pub const OPENING: &str = "editor-open";

type Play = Box<dyn Fn(&mut EditorDriver) -> Result<(), Failure>>;

pub struct EditorScenario {
    pub name: &'static str,
    pub class: Class,
    /// Played before the frames count, to bring the scene about.
    pub setup: Play,
    /// Played over and over until the scenario's least time has passed, then through to its end.
    pub script: Play,
}

/// What the scenarios pick from the game: the area they play on, the widest other, and the
/// cards they arm.
struct Picks {
    start: AreaId,
    prop: Option<Card>,
    creature: Option<Card>,
    terrain: Option<Card>,
    /// Terrains with a picture that the area doesn't lay yet.
    new_terrains: Vec<Card>,
    liquid: Option<Card>,
    floor: Option<Card>,
    way: Option<Card>,
    building: Option<Card>,
    other_area: Option<Card>,
}

impl Picks {
    /// The first prop of the game that stands free and nobody walks around, so that placing it
    /// anywhere changes no walk the game checks; the first terrain and the first liquid the area
    /// the game starts in lays; the game's first creature, floor, way and building; and the widest
    /// other area of the game.
    fn of(content: &Content) -> Picks {
        let start = content.built::<GameSettings>().start.area;
        let def = start.get(content);
        fn first<Row: ContentFile>(content: &Content) -> Option<Card> {
            content
                .table::<Row>()
                .iter()
                .map(|(id, _)| id.path(content))
                .min()
                .map(|path| Card::of_file::<Row>(content, path))
        }
        Picks {
            start,
            prop: content
                .table::<PropDef>()
                .iter()
                .filter(|(_, prop)| prop.footprint.is_none() && prop.opening.is_none())
                .map(|(id, _)| id.path(content))
                .min()
                .map(|path| Card::of_file::<PropDef>(content, path)),
            creature: first::<NpcDef>(content),
            terrain: def
                .terrains
                .in_order()
                .first()
                .map(|id| Card::of_file::<TerrainDef>(content, id.path(content))),
            new_terrains: {
                let mut paths: Vec<&str> = (content.table::<TerrainDef>().iter())
                    .filter(|(id, terrain)| {
                        terrain.picture.is_some()
                            && !terrain.blocks
                            && !def.terrains.in_order().contains(id)
                    })
                    .map(|(id, _)| id.path(content))
                    .collect();
                paths.sort_unstable();
                (paths.into_iter())
                    .map(|path| Card::of_file::<TerrainDef>(content, path))
                    .collect()
            },
            liquid: def
                .liquids
                .in_order()
                .first()
                .map(|id| Card::of_file::<LiquidDef>(content, id.path(content))),
            floor: first::<FloorDef>(content),
            way: first::<WayDef>(content),
            building: first::<BuildingDef>(content),
            other_area: content
                .table::<AreaDef>()
                .iter()
                .filter(|&(id, _)| id != start)
                .max_by_key(|(_, area)| u64::from(area.size.width) * u64::from(area.size.height))
                .map(|(id, _)| Card::of_file::<AreaDef>(content, id.path(content))),
        }
    }
}

/// A card of the catalogue: the kind the probe reports it by, and the name the search finds it
/// by.
#[derive(Clone)]
struct Card {
    kind: String,
    name: String,
    /// The file it stands for: none for a card of the editor's own.
    file: Option<String>,
}

impl Card {
    fn of(armed: Armed, names: &HashMap<String, String>) -> Card {
        Card {
            kind: armed.key(),
            name: armed.name(names),
            file: match armed {
                Armed::File(path) => Some(path),
                _ => None,
            },
        }
    }

    /// The card of the file of `Row` at `path`.
    fn of_file<Row: ContentFile>(content: &Content, path: &str) -> Card {
        let names = registry()
            .shown_names(content, Row::TABLE)
            .into_iter()
            .flatten()
            .filter(|(_, name)| !name.trim().is_empty())
            .collect();
        Card::of(Armed::File(path.to_owned()), &names)
    }

    /// The card that shapes the ground, which raises it as it is picked up.
    fn shape() -> Card {
        Card::of(Armed::Shape, &HashMap::new())
    }

    fn scatter() -> Card {
        Card::of(Armed::Ready(ReadyCard::Scatter), &HashMap::new())
    }
}

/// The scenarios played on the area the game starts in, in the order they play.
pub fn catalogue(content: &Content) -> Vec<EditorScenario> {
    let picks = Picks::of(content);
    let mut scenarios = vec![
        scenario("editor-camera", Class::Typical, stage_camera),
        scenario("editor-zoom-out", Class::Typical, zoom_out),
        scenario("editor-fly", Class::Busy, fly_low),
        scenario("editor-jump", Class::Busy, jump_about),
        EditorScenario {
            setup: Box::new(|driver| arm(driver, &Card::shape())),
            ..scenario("editor-brush", Class::Busy, |driver| {
                strokes(driver, STROKE)
            })
        },
        EditorScenario {
            setup: Box::new(|driver| {
                select(driver)?;
                draw_back_by(driver, WIDE_LINES)?;
                arm(driver, &Card::shape())?;
                widen_brush(driver, WIDE_BRUSH)
            }),
            ..scenario("editor-brush-wide", Class::Busy, |driver| {
                strokes(driver, WIDE_STROKE)
            })
        },
    ];
    if let Some(prop) = picks.prop.clone() {
        scenarios.push(EditorScenario {
            setup: Box::new({
                let prop = prop.clone();
                move |driver| arm(driver, &prop)
            }),
            ..scenario("editor-place", Class::Busy, place_props)
        });
    }
    let found = Rc::new(RefCell::new(Vec::new()));
    let movable = found.clone();
    scenarios.push(EditorScenario {
        setup: Box::new(move |driver| {
            select(driver)?;
            *found.borrow_mut() = draw_in_to(driver, MOVES, |driver, rows| match rows {
                [.., row] => Ok(steady(driver, row)? && drag_there_and_back(driver, row)?),
                [] => Ok(false),
            })?;
            Ok(())
        }),
        ..scenario("editor-move", Class::Busy, move |driver| {
            for row in movable.borrow().iter() {
                if !drag_there_and_back(driver, row)? {
                    return Err(refused(driver, "a thing that moved no longer does"));
                }
            }
            Ok(())
        })
    });
    if let Some(creature) = picks.creature {
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_in(driver, BOXED_ACROSS)?;
                arm(driver, &creature)
            }),
            ..scenario("editor-pack", Class::Busy, lay_boxes)
        });
    }
    let found = Rc::new(RefCell::new(Vec::new()));
    let copied = found.clone();
    scenarios.extend([
        EditorScenario {
            setup: Box::new(move |driver| {
                select(driver)?;
                *found.borrow_mut() = draw_in_to(driver, COPIES, |driver, rows| {
                    copy_paste(driver, rows, steady)
                })?;
                Ok(())
            }),
            ..scenario("editor-clipboard", Class::Busy, move |driver| {
                if !copy_paste(driver, &copied.borrow(), told)? {
                    return Err(refused(
                        driver,
                        "what copied, pasted and deleted no longer does",
                    ));
                }
                Ok(())
            })
        },
        EditorScenario {
            setup: Box::new(|driver| arm(driver, &Card::shape())),
            ..scenario("editor-undo", Class::Busy, undo_redo)
        },
        scenario("editor-scene", Class::Typical, browse_scene),
    ]);
    if let Some(terrain) = picks.terrain {
        let pass = Cell::new(0);
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| arm(driver, &terrain)),
            ..scenario("editor-paint", Class::Busy, move |driver| {
                pass.set(pass.get() + 1);
                fresh_strokes(driver, pass.get())
            })
        });
    }
    if !picks.new_terrains.is_empty() {
        let terrains = picks.new_terrains;
        let pass = Cell::new(0);
        scenarios.push(scenario("editor-paint-new", Class::Busy, move |driver| {
            let terrain = &terrains[pass.replace(pass.get() + 1) % terrains.len()];
            first_stroke(driver, terrain)
        }));
    }
    let land = DryLand {
        content: content.clone(),
        area: picks.start,
    };
    if let Some(prop) = picks.prop {
        let land = land.clone();
        let found = Rc::new(RefCell::new(Vec::new()));
        let strewn = found.clone();
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_in(driver, BUILT_ACROSS)?;
                *found.borrow_mut() = drawing_back(driver, "dry ground to strew over", |driver| {
                    let boxes = land.boxes(&driver.stage_at_rest()?);
                    Ok((boxes.len() == BOXES as usize).then_some(boxes))
                })?;
                arm(driver, &Card::scatter())?;
                name_strewn(driver, &prop)
            }),
            ..scenario("editor-strew", Class::Busy, move |driver| {
                strew(driver, &strewn.borrow())
            })
        });
    }
    if let Some(liquid) = picks.liquid {
        let land = land.clone();
        let found = Rc::new(RefCell::new(Vec::new()));
        let flooded = found.clone();
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                arm(driver, &liquid)?;
                *found.borrow_mut() = drawing_back(driver, "hollows to flood", |driver| {
                    find_floods(driver, &land)
                })?;
                Ok(())
            }),
            ..scenario("editor-liquid", Class::Busy, move |driver| {
                floods(driver, &flooded.borrow())
            })
        });
    }
    let drawn: Vec<Drawn> = [
        (picks.floor, FLOOR_BOX),
        (picks.way, WAY_RUN),
        (picks.building.clone(), HOUSE_BOX),
    ]
    .into_iter()
    .filter_map(|(card, span)| Some(Drawn { card: card?, span }))
    .collect();
    if !drawn.is_empty() {
        let land = land.clone();
        let found = Rc::new(RefCell::new(Vec::new()));
        let drags = found.clone();
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_in(driver, BUILT_ACROSS)?;
                *found.borrow_mut() = drawing_back(driver, "ground to draw on", |driver| {
                    find_drags(driver, &land, &drawn)
                })?;
                Ok(())
            }),
            ..scenario("editor-draw", Class::Busy, move |driver| {
                draw_kinds(driver, &drags.borrow())
            })
        });
    }
    if let Some(building) = picks.building {
        let found = Rc::new(Cell::new(None));
        let on_house = found.clone();
        scenarios.push(EditorScenario {
            setup: Box::new(move |driver| {
                take_in(driver, BUILT_ACROSS)?;
                let house = Drawn {
                    card: building.clone(),
                    span: HOUSE_BOX,
                };
                let laid = drawing_back(driver, "ground for a house", |driver| {
                    draw_on_dry_land(driver, &land, &house, |driver, laid| {
                        select(driver)?;
                        hands::move_pointer(driver, laid.middle())?;
                        hands::click(driver, Button::Left, 1)?;
                        Ok(driver.settled()?.selected.iter().any(|row| is_row(row))
                            && drag_house(driver, laid.middle())?)
                    })
                })?;
                found.set(Some(laid.middle()));
                Ok(())
            }),
            ..scenario("editor-drag-built", Class::Busy, move |driver| {
                let at = on_house
                    .get()
                    .ok_or_else(|| harness("no house was laid to drag"))?;
                if !drag_house(driver, at)? {
                    return Err(refused(driver, "a drag of the house moved nothing"));
                }
                Ok(())
            })
        });
    }
    if let Some(area) = picks.other_area {
        scenarios.push(EditorScenario {
            script: Box::new(move |driver| switch_area(driver, &area)),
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
        ..scenario("editor-overview", Class::Typical, overview_camera)
    }]
}

/// The scenarios played from the view the game's spin starts from.
pub fn spin_catalogue() -> Vec<EditorScenario> {
    vec![
        scenario("editor-spin", Class::Typical, spin),
        scenario("editor-travel", Class::Busy, travel),
    ]
}

fn scenario(
    name: &'static str,
    class: Class,
    script: impl Fn(&mut EditorDriver) -> Result<(), Failure> + 'static,
) -> EditorScenario {
    EditorScenario {
        name,
        class,
        setup: Box::new(|_| Ok(())),
        script: Box::new(script),
    }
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
    let near = draw_to(driver, nearest())?.distance;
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
    let mut height = draw_to(driver, nearest())?.distance;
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
    let before = driver.stage_at_rest()?.distance;
    draw_to(driver, Meters(nearest().0 * LOW))?;
    for direction in [1.0, -1.0] {
        for _ in 0..FLY_DRAGS {
            pan(driver, middle, FLY_DRAG * direction)?;
        }
    }
    hands::move_pointer(driver, middle)?;
    draw_to(driver, before).map(drop)
}

/// The stage's camera wheeled in or out over the stage's middle to `distance` off the ground it
/// looks at, a [`FLICK`] at a time, as near to it as whole lines of the wheel come without going
/// past it. It never presses against how near or far the camera goes: held there it stands still
/// while the wheel still runs on, and what is left of that turn would eat into the next.
fn draw_to(driver: &mut EditorDriver, distance: Meters) -> Result<EditorStage, Failure> {
    let from = driver.stage_at_rest()?;
    hands::move_pointer(driver, from.viewport.center())?;
    let line = if distance.0 < from.distance.0 { -1 } else { 1 };
    let first = driver.leap(line)?;
    let turned = (first.distance.0 / from.distance.0).ln();
    if turned == 0.0 {
        return Ok(first);
    }
    let mut left = ((distance.0 / first.distance.0).ln() / turned) as i32;
    let mut stage = first;
    while left > 0 {
        let lines = left.min(FLICK);
        stage = driver.leap(lines * line)?;
        left -= lines;
    }
    Ok(stage)
}

/// How near the ground the stage's camera comes.
fn nearest() -> Meters {
    let mut camera = OrbitCamera::default();
    camera.zoom(0.0, camera.distance);
    camera.distance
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
        draw_to(driver, nearest())?;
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

/// The camera turned full circle where it stands with the look button held, down to the ground and
/// up to the sky over and over on the way round, back to the view it began at. The hand goes on
/// past the stage's edge, and takes a new grip only where the screen ends.
fn spin(driver: &mut EditorDriver) -> Result<(), Failure> {
    let stage = driver.stage_at_rest()?;
    let pixels = |degrees: f32| degrees / LOOK_PER_PIXEL;
    let began = stage.pitch.0.to_degrees();
    let middle = stage.viewport.center().y - pixels((SPIN_GROUND.0 + SPIN_SKY.0) / 2.0 - began);
    let height = |pitch: f32| middle + pixels(pitch - began);
    let across = |turned: f32| pixels(360.0 * turned);
    let mut corners = vec![(0.0, began)];
    for tooth in 0..SPIN_TEETH {
        let tooth = tooth as f32;
        corners.push(((tooth + 0.25) / SPIN_TEETH as f32, SPIN_GROUND.0));
        corners.push(((tooth + 0.75) / SPIN_TEETH as f32, SPIN_SKY.0));
    }
    corners.push((1.0, began));
    let mut path: Vec<Offset<WindowPx>> = vec![Offset::new(0.0, height(began))];
    for pair in corners.windows(2) {
        let [from, to] = [pair[0], pair[1]]
            .map(|(turned, pitch)| Offset::<WindowPx>::new(across(turned), height(pitch)));
        let steps = ((to - from).length() / SPIN_STEP).ceil();
        path.extend((1..=steps as u32).map(|step| from + (to - from) * (step as f32 / steps)));
    }
    let left = stage.viewport.min_x() + SPIN_EDGE;
    let reach = SCREEN.0 as f32 - SPIN_EDGE - left;
    let mut from = 0;
    while from + 1 < path.len() {
        let start = path[from];
        let grip: Vec<Pos<WindowPx>> = (path[from..].iter())
            .take_while(|at| at.x - start.x <= reach)
            .map(|at| Pos::new(left + at.x - start.x, at.y))
            .collect();
        hands::move_pointer(driver, grip[0])?;
        hands::button_down(driver, Button::Right)?;
        hands::sweep(driver, &grip[1..])?;
        hands::button_up(driver, Button::Right)?;
        from += grip.len() - 1;
    }
    Ok(())
}

/// The camera taken far over new ground by the wheel, trip after trip: drawn back over the ground,
/// turned up until it looks out over it, and wheeled ahead to where it looks, a few times over with
/// no rest between, the scenery then waited for where the trip ends. It stands as soon after the last
/// trip as after the first.
fn travel(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    for _ in 0..TRIPS {
        let from = driver.stage()?.target;
        driver.crosses(|driver| {
            for _ in 0..HOPS {
                tilt(driver, middle, HOP_FROM)?;
                hands::wheel(driver, HOP_BACK)?;
                tilt(driver, middle, HOP_TO)?;
                hands::wheel(driver, -HOP_AHEAD)?;
            }
            Ok(())
        })?;
        let gone = Meters(driver.stage()?.target.distance_to(from));
        driver.note(&format!("a trip of {:.0} m", gone.0));
        if gone.0 < TRIP_LEAST.0 {
            let told = format!("the wheel took the camera only {:.0} m", gone.0);
            return Err(harness(&told));
        }
    }
    Ok(())
}

/// Looks up or down from where the camera stands until it looks `down` so far.
fn tilt(driver: &mut EditorDriver, middle: Pos<WindowPx>, down: Degrees) -> Result<(), Failure> {
    let pitch = driver.stage()?.pitch.0.to_degrees();
    let by = Offset::new(0.0, (down.0 - pitch) / LOOK_PER_PIXEL);
    let steps = (by.length() / SPIN_STEP).ceil().max(1.0) as u32;
    let path: Vec<Pos<WindowPx>> = (1..=steps)
        .map(|step| middle + by * (step as f32 / steps as f32))
        .collect();
    hands::move_pointer(driver, middle)?;
    hands::button_down(driver, Button::Right)?;
    hands::sweep(driver, &path)?;
    hands::button_up(driver, Button::Right)?;
    hands::move_pointer(driver, middle)?;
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
            return Err(refused(driver, "a stroke left the area as it was"));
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

/// A stroke of `terrain`, which the area doesn't lay yet, begun as soon as its card is in hand, and
/// taken back again.
fn first_stroke(driver: &mut EditorDriver, terrain: &Card) -> Result<(), Failure> {
    let first = driver.snapshot()?.undoable;
    arm(driver, terrain)?;
    let middle = driver.stage()?.viewport.center();
    hands::drag(
        driver,
        Button::Left,
        &KeyModifiers::default(),
        middle - Offset::new(STROKE, 0.0),
        middle + Offset::new(STROKE, 0.0),
    )?;
    if !driver.edited_since(first)? {
        return Err(refused(driver, "a stroke left the area as it was"));
    }
    take_back(driver, first)
}

/// Where a click of the armed liquid floods a hollow on dry land round the stage's middle, as many
/// spots as [`FLOODS`], each beside the floods before it: found by flooding them, all of it taken
/// back again. A flood the game refuses, as where it would drown ground someone must stand on, is
/// passed over for the next hollow. None where the stage shows too few.
fn find_floods(
    driver: &mut EditorDriver,
    land: &DryLand,
) -> Result<Option<Vec<Pos<WindowPx>>>, Failure> {
    let stage = driver.stage_at_rest()?;
    let first = driver.snapshot()?.undoable;
    let mut found = Vec::new();
    for site in land.hollows(&stage) {
        let at = stage.window_point(site.at, site.ground);
        if flood(driver, at)? {
            found.push(at);
            if found.len() == FLOODS {
                take_back(driver, first)?;
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

/// The hollows at `spots` flooded, each with a click of the armed liquid, and all of them taken
/// back again.
fn floods(driver: &mut EditorDriver, spots: &[Pos<WindowPx>]) -> Result<(), Failure> {
    let first = driver.snapshot()?.undoable;
    for &spot in spots {
        if !flood(driver, spot)? {
            return Err(refused(driver, "a hollow that flooded no longer does"));
        }
    }
    take_back(driver, first)
}

/// Whether a click of the armed liquid at `at`, once its ghost shows the flood whole, floods the
/// ground there.
fn flood(driver: &mut EditorDriver, at: Pos<WindowPx>) -> Result<bool, Failure> {
    let before = driver.snapshot()?.undoable;
    hands::move_pointer(driver, at)?;
    let would = hands::wait_for(
        driver,
        "the liquid's ghost to show the flood whole",
        BUDGET,
        |snapshot| {
            let drawing = &snapshot.stage.as_ref()?.drawing;
            if drawing.refused.is_some() {
                return Some(false);
            }
            let tip = drawing.tip.as_deref()?;
            (drawing.water.is_some() && !tip.ends_with(FLOOD_SPREADING)).then_some(true)
        },
    )?;
    if !would {
        return Ok(false);
    }
    hands::click(driver, Button::Left, 1)?;
    driver.edited_since(before)
}

/// Undoes every edit made since `first` edits stood undoable, and waits for the editor to load
/// the folder without them: until it has, it goes on telling of the area as the edits left it.
fn take_back(driver: &mut EditorDriver, first: usize) -> Result<(), Failure> {
    let made = driver.snapshot()?.undoable.saturating_sub(first);
    for _ in 0..made {
        driver.undo()?;
    }
    driver.undoable_once_checked().map(drop)
}

/// The ground of the area a scenario plays on, as the game tells where it lies dry.
#[derive(Clone)]
struct DryLand {
    content: Content,
    area: AreaId,
}

/// A spot of dry land, and how high its ground lies.
struct DrySite {
    at: Pos<Meters>,
    ground: Meters,
}

impl DryLand {
    /// Where the stage shows boxes of `span` on dry land round its middle, by their first corners:
    /// points spread evenly over the ground round what the camera looks at, nearest first, each
    /// kept where the game says no liquid lies at the box's corners and middle, and where it and
    /// the corner across from it show well inside the stage.
    fn sites(&self, stage: &EditorStage, span: Offset<Meters>) -> Vec<DrySite> {
        let mut answers = GameAnswers::default();
        let reach = stage.distance.0 * SITES_REACH;
        (1..=SITES_LOOKED_AT)
            .filter_map(|index| {
                let turn = f64::from(index) * GOLDEN_TURN;
                let off = reach * (f64::from(index) / f64::from(SITES_LOOKED_AT)).sqrt();
                let at = Pos::new(
                    stage.target.x + off * turn.cos(),
                    stage.target.y + off * turn.sin(),
                );
                let site = self.dry(&mut answers, at)?;
                let across = stage.window_point(at + span, site.ground);
                let shows = well_inside(stage, stage.window_point(at, site.ground))
                    && well_inside(stage, across);
                let dry = [
                    span,
                    Offset::new(span.x, 0.0),
                    Offset::new(0.0, span.y),
                    span * 0.5,
                ];
                (shows
                    && dry
                        .into_iter()
                        .all(|by| self.dry(&mut answers, at + by).is_some()))
                .then_some(site)
            })
            .collect()
    }

    /// The boxes of [`STREW_BOX`] the stage shows on dry land round its middle, as many as
    /// [`BOXES`]: what is strewn grows on dry ground alone.
    fn boxes(&self, stage: &EditorStage) -> Vec<(Pos<WindowPx>, Pos<WindowPx>)> {
        self.sites(stage, STREW_BOX)
            .into_iter()
            .map(|site| {
                (
                    stage.window_point(site.at, site.ground),
                    stage.window_point(site.at + STREW_BOX, site.ground),
                )
            })
            .take(BOXES as usize)
            .collect()
    }

    /// Hollows the stage shows round its middle, where liquid gathers rather than runs off:
    /// from each spot of dry land [`DryLand::sites`] finds, the ground it comes to rest on going
    /// downhill, each hollow once, kept where it lies dry and shows well inside the stage.
    fn hollows<'a>(&'a self, stage: &'a EditorStage) -> impl Iterator<Item = DrySite> + 'a {
        let mut answers = GameAnswers::default();
        let mut known: Vec<Pos<Meters>> = Vec::new();
        (self.sites(stage, Offset::new(0.0, 0.0)).into_iter()).filter_map(move |site| {
            let hollow = self.downhill(&mut answers, site)?;
            let again = (known.iter()).any(|known| known.distance_to(hollow.at) < HOLLOW_STEP);
            known.push(hollow.at);
            let shows = well_inside(stage, stage.window_point(hollow.at, hollow.ground));
            (!again && shows).then_some(hollow)
        })
    }

    /// Where going ever downhill from `site` over dry land, a step at a time, comes to rest:
    /// none for a walk that never does.
    fn downhill(&self, answers: &mut GameAnswers, mut site: DrySite) -> Option<DrySite> {
        for _ in 0..HOLLOW_STEPS {
            let lowest = (0..8)
                .filter_map(|turn| {
                    let turn = f64::from(turn) * std::f64::consts::FRAC_PI_4;
                    let at = Pos::new(
                        site.at.x + HOLLOW_STEP * turn.cos(),
                        site.at.y + HOLLOW_STEP * turn.sin(),
                    );
                    self.dry(answers, at)
                })
                .min_by(|a, b| a.ground.0.total_cmp(&b.ground.0));
            match lowest {
                Some(lower) if lower.ground.0 < site.ground.0 => site = lower,
                _ => return Some(site),
            }
        }
        None
    }

    /// The spot at `at`, where the game says no liquid lies there.
    fn dry(&self, answers: &mut GameAnswers, at: Pos<Meters>) -> Option<DrySite> {
        let question = ProbeGameQuestion::Liquid {
            area: self.area,
            at,
        };
        let answer = wait_for(|off| answers.answer(&self.content, &question, off));
        let (liquid, _) = with_content(ContentScope::of(&self.content), || {
            serde_json::from_str::<ProbeLiquid>(&answer)
        });
        let liquid = liquid.ok()?;
        liquid.liquid.is_none().then_some(DrySite {
            at,
            ground: liquid.ground,
        })
    }
}

/// Whether `at` shows far enough inside the stage for a hand to work there.
fn well_inside(stage: &EditorStage, at: Pos<WindowPx>) -> bool {
    stage
        .viewport
        .inflate(-SITE_MARGIN, -SITE_MARGIN)
        .contains(at)
}

/// A card drawn by a drag, and how far over the ground the drag goes.
struct Drawn {
    card: Card,
    span: Offset<Meters>,
}

/// A drag that lays what `card` is of, from where to where in the window.
struct Drag {
    card: Card,
    from: Pos<WindowPx>,
    to: Pos<WindowPx>,
}

impl Drag {
    fn middle(&self) -> Pos<WindowPx> {
        self.from + (self.to - self.from) * 0.5
    }
}

/// The drags that lay each of `drawn` on dry land round the stage's middle, each beside those
/// before it: found by drawing them, all of it taken back again. None where the stage shows no
/// site for one.
fn find_drags(
    driver: &mut EditorDriver,
    land: &DryLand,
    drawn: &[Drawn],
) -> Result<Option<Vec<Drag>>, Failure> {
    let first = driver.snapshot()?.undoable;
    let drags = drawn
        .iter()
        .map(|drawn| draw_on_dry_land(driver, land, drawn, |_, _| Ok(true)).transpose())
        .collect::<Option<Result<_, _>>>()
        .transpose()?;
    take_back(driver, first)?;
    Ok(drags)
}

/// A floor, a way and a house drawn, whichever of them the game has a kind of, each an edit, and
/// all of them taken back again.
fn draw_kinds(driver: &mut EditorDriver, drags: &[Drag]) -> Result<(), Failure> {
    let first = driver.snapshot()?.undoable;
    for Drag { card, from, to } in drags {
        arm(driver, card)?;
        let before = driver.snapshot()?.undoable;
        hands::drag(driver, Button::Left, &KeyModifiers::default(), *from, *to)?;
        if !driver.edited_since(before)? {
            return Err(refused(
                driver,
                &format!("a drag of {} laid nothing", card.name),
            ));
        }
    }
    take_back(driver, first)
}

/// Arms the card of `drawn` and drags it out on dry land round the stage's middle: at the first
/// site where the drag is an edit and what it laid `serves`, the game refusing it at those before.
/// Gives that drag, none where every site the stage shows is refused.
fn draw_on_dry_land(
    driver: &mut EditorDriver,
    land: &DryLand,
    drawn: &Drawn,
    serves: impl Fn(&mut EditorDriver, &Drag) -> Result<bool, Failure>,
) -> Result<Option<Drag>, Failure> {
    let first = driver.snapshot()?.undoable;
    arm(driver, &drawn.card)?;
    let stage = driver.stage_at_rest()?;
    for site in land.sites(&stage, drawn.span) {
        let from = stage.window_point(site.at, site.ground);
        let to = stage.window_point(site.at + drawn.span, site.ground);
        if (to - from).length() < APART {
            continue;
        }
        let before = driver.snapshot()?.undoable;
        hands::drag(driver, Button::Left, &KeyModifiers::default(), from, to)?;
        if !driver.edited_since(before)? {
            continue;
        }
        let drag = Drag {
            card: drawn.card.clone(),
            from,
            to,
        };
        if serves(driver, &drag)? {
            return Ok(Some(drag));
        }
        take_back(driver, first)?;
        arm(driver, &drawn.card)?;
    }
    Ok(None)
}

/// What `find` finds on the stage, drawn back [`WIDER`] at a time over more ground until it finds
/// `what` it looks for, each search's edits taken back before the next.
fn drawing_back<T>(
    driver: &mut EditorDriver,
    what: &str,
    find: impl Fn(&mut EditorDriver) -> Result<Option<T>, Failure>,
) -> Result<T, Failure> {
    loop {
        let first = driver.snapshot()?.undoable;
        if let Some(found) = find(driver)? {
            return Ok(found);
        }
        take_back(driver, first)?;
        let stage = driver.stage_at_rest()?;
        draw_back_by(driver, WIDER)?;
        if driver.stage_at_rest()?.distance == stage.distance {
            return Err(harness(&format!(
                "the area shows no {what} however far the stage draws back"
            )));
        }
    }
}

/// Whether the house that shows at `at`, selected, dragged a little way over the ground and back,
/// moves both times, each drag an edit: the ground follows it where it comes to stand.
fn drag_house(driver: &mut EditorDriver, at: Pos<WindowPx>) -> Result<bool, Failure> {
    for (from, to) in [(at, at + MOVE), (at + MOVE, at)] {
        let before = driver.snapshot()?.undoable;
        hands::drag(driver, Button::Left, &KeyModifiers::default(), from, to)?;
        if !driver.edited_since(before)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Props of the armed kind put down with a click each, in a ring round the stage's middle.
fn place_props(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage()?.viewport.center();
    for spot in ring(middle, PLACE_RING, PLACES) {
        let before = driver.snapshot()?.undoable;
        hands::move_pointer(driver, spot)?;
        hands::click(driver, Button::Left, 1)?;
        if !driver.edited_since(before)? {
            return Err(refused(driver, "a click of the armed prop placed nothing"));
        }
    }
    Ok(())
}

/// Boxes drawn with the creature in hand, one after another round the stage's middle, each an
/// edit: a pack of it to live in each.
fn lay_boxes(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage()?.viewport.center();
    for from in ring(middle, BOX_RING, BOXES) {
        let before = driver.snapshot()?.undoable;
        hands::drag(
            driver,
            Button::Left,
            &KeyModifiers::default(),
            from,
            from + BOX_SPAN,
        )?;
        if !driver.edited_since(before)? {
            return Err(refused(
                driver,
                "a box drawn with the creature in hand laid nothing",
            ));
        }
    }
    Ok(())
}

/// The scatter in hand strewn over each of `boxes`, each an edit.
fn strew(
    driver: &mut EditorDriver,
    boxes: &[(Pos<WindowPx>, Pos<WindowPx>)],
) -> Result<(), Failure> {
    for &(from, to) in boxes {
        let before = driver.snapshot()?.undoable;
        hands::drag(driver, Button::Left, &KeyModifiers::default(), from, to)?;
        if !driver.edited_since(before)? {
            return Err(refused(driver, "a box of the scatter strewed nothing"));
        }
    }
    Ok(())
}

/// Says what the scatter in hand strews, as a designer does on its card: `prop`, picked among all
/// that the button under the scatter's props offers.
fn name_strewn(driver: &mut EditorDriver, prop: &Card) -> Result<(), Failure> {
    let stage = driver.stage()?.viewport;
    let adder = hands::wait_for(driver, "the scatter's + Prop", BUDGET, |snapshot| {
        let reads = |element: &ProbeUiElement, word: &str| {
            element.rect.min_x() >= stage.max_x()
                && (element.text.as_deref()).is_some_and(|text| text.ends_with(word))
        };
        let heading = (snapshot.ui.iter()).find(|element| reads(element, SCATTER_PROPS))?;
        (snapshot.ui.iter())
            .filter(|element| {
                element.button
                    && reads(element, ADD_PROP)
                    && element.rect.min_y() >= heading.rect.min_y()
            })
            .map(|element| element.rect)
            .min_by(|one, other| one.min_y().total_cmp(&other.min_y()))
    })?;
    hands::move_pointer(driver, adder.center())?;
    hands::click(driver, Button::Left, 1)?;
    hands::wait_for(driver, "the props to be offered", BUDGET, |snapshot| {
        snapshot.picker.as_ref().map(drop)
    })?;
    hands::type_text(driver, &prop.name)?;
    let row = hands::wait_for(driver, "the prop to be offered", BUDGET, |snapshot| {
        let picker = snapshot.picker.as_ref()?;
        (picker.rows.iter())
            .find(|row| row.file == prop.file && picker.typed == prop.name)
            .map(|row| row.rect)
    })?;
    hands::move_pointer(driver, row.center())?;
    hands::click(driver, Button::Left, 1)?;
    hands::move_pointer(driver, stage.center())?;
    hands::wait_for(driver, "the scatter's ghost to strew", BUDGET, |snapshot| {
        snapshot.stage.as_ref()?.drawing.tip.as_ref().map(drop)
    })
}

/// The stage drawn in or back until its height takes in `across` of ground, and at most a line of
/// the wheel more, whatever the area's ground looks like up close.
fn take_in(driver: &mut EditorDriver, across: Meters) -> Result<(), Failure> {
    let stage = driver.stage_at_rest()?;
    let shown = f64::from(stage.viewport.height()) * metres_per_pixel(&stage);
    draw_to(driver, Meters(stage.distance.0 * across.0 / shown))?;
    loop {
        let stage = driver.stage_at_rest()?;
        let shown = f64::from(stage.viewport.height()) * metres_per_pixel(&stage);
        if shown >= across.0 {
            return Ok(());
        }
        if stage.distance.0 >= stage.farthest.0 {
            return Err(harness(&format!(
                "the stage takes in only {shown:.0} m drawn back as far as the camera goes"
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

/// The stage wheeled in a line at a time until it shows `count` things clear of the pins that
/// `serve`, as a designer draws in to what they work on: drawn back over a neighbourhood, a town's
/// things stand under the pins of the places in it. Gives their rows of the scene, found by
/// playing `serves` on those found so far with the next last, all of it taken back again: what
/// doesn't serve, as where the area's rules keep it as it stands, is passed over.
fn draw_in_to(
    driver: &mut EditorDriver,
    count: usize,
    serves: fn(&mut EditorDriver, &[String]) -> Result<bool, Failure>,
) -> Result<Vec<String>, Failure> {
    let middle = driver.stage_at_rest()?.viewport.center();
    loop {
        hands::move_pointer(driver, middle)?;
        let stage = driver.stage_at_rest()?;
        let marks = apart(&stage);
        if marks.len() >= count {
            let mut found = Vec::new();
            for mark in marks.into_iter().take(MARK_TRIES) {
                let first = driver.snapshot()?.undoable;
                found.push(mark.row);
                if !serves(driver, &found)? {
                    found.pop();
                }
                take_back(driver, first)?;
                if found.len() == count {
                    let_go(driver)?;
                    return Ok(found);
                }
            }
            let_go(driver)?;
        }
        if driver.leap(-1)?.distance == stage.distance {
            return Err(harness(&format!(
                "the stage shows fewer than {count} things that serve however near it draws"
            )));
        }
    }
}

/// What the stage holds nearest its middle first, each far enough inside the stage to be dragged
/// [`MOVE`] and stay on it, and [`APART`] from every other mark: where two show as one, a press
/// picks only one of them.
fn apart(stage: &EditorStage) -> Vec<EditorStageMark> {
    let alone = |at: Pos<WindowPx>| {
        stage
            .marks
            .iter()
            .filter(|other| (other.at - at).length() < APART)
            .count()
            == 1
    };
    stage
        .marks
        .iter()
        .filter(|mark| {
            stage
                .viewport
                .inflate(-MOVE.x.abs(), -MOVE.y.abs())
                .contains(mark.at)
                && alone(mark.at)
        })
        .cloned()
        .collect()
}

/// Whether what stands at `row` of the scene, dragged a little way over the ground and back, moves
/// both times, each drag an edit.
fn drag_there_and_back(driver: &mut EditorDriver, row: &str) -> Result<bool, Failure> {
    for by in [MOVE, -MOVE] {
        let stage = driver.stage_at_rest()?;
        let Some(from) = stage.marks.iter().find(|mark| mark.row == row) else {
            return Ok(false);
        };
        let before = driver.snapshot()?.undoable;
        hands::drag(
            driver,
            Button::Left,
            &KeyModifiers::default(),
            from.at,
            from.at + by,
        )?;
        if !driver.edited_since(before)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What stands at `rows` of the scene picked at once, copied, pasted beside, and the pasted copies
/// picked and deleted again: whether every one of them was, each step an edit. `points` points at
/// each before it is clicked.
fn copy_paste(driver: &mut EditorDriver, rows: &[String], points: Points) -> Result<bool, Failure> {
    let held: HashSet<String> = marked(driver)?.into_iter().collect();
    if !paste_beside(driver, rows, points)? {
        let_go(driver)?;
        return Ok(false);
    }
    let_go(driver)?;
    let copies: Vec<String> = marked(driver)?
        .into_iter()
        .filter(|row| !held.contains(row))
        .collect();
    let deleted = copies.len() == rows.len() && pick(driver, &copies, points)? && {
        let before = driver.snapshot()?.undoable;
        hands::key(driver, "Delete")?;
        driver.edited_since(before)?
    };
    let_go(driver)?;
    Ok(deleted)
}

/// The rows of what the stage marks.
fn marked(driver: &mut EditorDriver) -> Result<Vec<String>, Failure> {
    let marks = driver.stage_at_rest()?.marks;
    Ok(marks.into_iter().map(|mark| mark.row).collect())
}

/// Picks what stands at `rows` of the scene, copies it, and clicks a copy of it down beside the
/// stage's middle: whether all of it was picked and that is an edit.
fn paste_beside(
    driver: &mut EditorDriver,
    rows: &[String],
    points: Points,
) -> Result<bool, Failure> {
    if !pick(driver, rows, points)? {
        return Ok(false);
    }
    driver.shortcut(CTRL, "c")?;
    let before = driver.snapshot()?.undoable;
    driver.shortcut(CTRL, "v")?;
    let middle = driver.stage()?.viewport.center();
    hands::move_pointer(driver, middle + PASTE_OFFSET)?;
    driver.settled()?;
    hands::click(driver, Button::Left, 1)?;
    driver.edited_since(before)
}

/// Selects what stands at `rows` of the scene: a click on the first, and each other added with the
/// key held. Whether each click picked what the stage marks there: something nearer the camera may
/// stand before it.
fn pick(driver: &mut EditorDriver, rows: &[String], points: Points) -> Result<bool, Failure> {
    for (index, row) in rows.iter().enumerate() {
        if !points(driver, row)? {
            return Ok(false);
        }
        let held = if index == 0 { KeyModifiers::NONE } else { CTRL };
        hands::hold(driver, &held, |driver| {
            hands::click(driver, Button::Left, 1).map(drop)
        })?;
        if !driver.settled()?.selected.contains(row) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A way to point at what stands at a row of the scene: whether a click there would pick it.
type Points = fn(&mut EditorDriver, &str) -> Result<bool, Failure>;

/// Points at what stands at `row` of the scene, and waits for the stage to tell that a click picks
/// it: what the picture shows under the pointer is told a little after the pointer comes there.
fn told(driver: &mut EditorDriver, row: &str) -> Result<bool, Failure> {
    point_at(driver, row)?;
    hands::wait_for(
        driver,
        "the stage to tell what is pointed at",
        BUDGET,
        |snapshot| (snapshot.stage.as_ref()?.picked.as_deref() == Some(row)).then_some(true),
    )
}

/// Points at what stands at `row` of the scene: whether a click picks it on any frame. The
/// picture's camera wavers a little from frame to frame to smooth its edges, so at the edge of a
/// thing a click picks now it, now what stands beside it.
fn steady(driver: &mut EditorDriver, row: &str) -> Result<bool, Failure> {
    point_at(driver, row)?;
    let mut told = 0;
    for _ in 0..3 * WAVERS_ROUND {
        let picked = driver.stage_glance()?.stage.and_then(|stage| stage.picked);
        told = if picked.as_deref() == Some(row) {
            told + 1
        } else {
            0
        };
        if told == WAVERS_ROUND {
            return Ok(true);
        }
    }
    Ok(false)
}

fn point_at(driver: &mut EditorDriver, row: &str) -> Result<(), Failure> {
    let stage = driver.stage_at_rest()?;
    let mark = (stage.marks.iter())
        .find(|mark| mark.row == row)
        .ok_or_else(|| harness("the stage no longer shows what is to be picked"))?;
    hands::move_pointer(driver, mark.at).map(drop)
}

/// Puts down the card in hand, then lets go of what is selected.
fn let_go(driver: &mut EditorDriver) -> Result<(), Failure> {
    select(driver)?;
    if driver.settled()?.selected.iter().any(|row| is_row(row)) {
        select(driver)?;
    }
    Ok(())
}

/// Whether `selected` names a row of the scene rather than the file the page is about.
fn is_row(selected: &str) -> bool {
    selected.starts_with('/')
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
        fold(driver, &folder)?;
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
            let since = driver.stage_glance()?.frame;
            hands::key(driver, "f")?;
            hands::wait_for(driver, "the row picked to be framed", BUDGET, |snapshot| {
                let now = snapshot.stage.as_ref()?;
                (now.target != stage.target || now.distance != stage.distance).then_some(())
            })?;
            driver.stage_at_rest()?;
            driver.arrived(since)?;
        }
        fold(driver, &folder)?;
    }
    select(driver)
}

/// Clicks the fold arrow of `row`, a folder at the top of its tree, which opens or closes it.
fn fold(driver: &mut EditorDriver, row: &EditorTreeRow) -> Result<(), Failure> {
    let arrow = Pos::new(row.rect.min_x() + FOLD_ARROW, row.rect.center().y);
    hands::move_pointer(driver, arrow)?;
    hands::click(driver, Button::Left, 1)?;
    driver.settled().map(drop)
}

/// Another area searched for by its name and opened in a tab of its own, stood in view, then the
/// tab of the area the editor was on clicked and stood in view again, and the other closed: a
/// designer going to another area and back.
fn switch_area(driver: &mut EditorDriver, area: &Card) -> Result<(), Failure> {
    let path = (area.file.as_deref()).ok_or_else(|| harness("the area to go to has no file"))?;
    let first = front(&driver.snapshot()?)
        .and_then(|tab| tab.file.clone())
        .ok_or_else(|| harness("the editor shows no page of an area"))?;
    driver.shortcut(CTRL, "p")?;
    hands::wait_for(
        driver,
        "the search to take the keyboard",
        BUDGET,
        |snapshot| {
            snapshot
                .ui
                .iter()
                .any(|element| element.editable && element.focused)
                .then_some(())
        },
    )?;
    driver.shortcut(CTRL, "a")?;
    hands::type_text(driver, &area.name)?;
    let above = hands::wait_for(
        driver,
        "the area to answer the search",
        BUDGET,
        |snapshot| {
            let search = snapshot.search.as_ref()?;
            let answers = search.answers.iter();
            (search.text == area.name)
                .then(|| answers.take_while(|answer| !leads_to(answer, path)).count())
                .filter(|&above| above < search.answers.len())
        },
    )?;
    // Things may share a name, and the first of them is the one marked.
    for _ in 0..above {
        hands::key(driver, "Down")?;
    }
    hands::wait_for(driver, "the area to be marked", BUDGET, |snapshot| {
        let mut answers = snapshot.search.as_ref()?.answers.iter();
        answers
            .any(|answer| answer.lit && leads_to(answer, path))
            .then_some(())
    })?;
    let since = driver.stage_glance()?.frame;
    driver.shortcut(CTRL, "Return")?;
    let other = stand_on(driver, path)?;
    driver.arrived(since)?;
    let tab = driver
        .settled()?
        .tabs
        .into_iter()
        .find(|tab| tab.file.as_ref() == Some(&first))
        .ok_or_else(|| harness(&format!("the editor shows no tab of {first}")))?;
    hands::move_pointer(driver, tab.rect.center())?;
    let since = driver.stage_glance()?.frame;
    hands::click(driver, Button::Left, 1)?;
    stand_on(driver, &first)?;
    driver.arrived(since)?;
    hands::move_pointer(driver, other.rect.center())?;
    hands::click(driver, Button::Middle, 1)?;
    hands::wait_for(
        driver,
        "the other area's tab to close",
        BUDGET,
        |snapshot| {
            let open = |tab: &EditorTab| tab.file.as_deref() == Some(path);
            (!snapshot.tabs.iter().any(open)).then_some(())
        },
    )
}

/// Whether confirming `answer` opens the page of the file at `path`.
fn leads_to(answer: &EditorSearchAnswer, path: &str) -> bool {
    (answer.place.as_ref()).is_some_and(|place| place.file == path && place.pointer.is_empty())
}

fn stand_on(driver: &mut EditorDriver, path: &str) -> Result<EditorTab, Failure> {
    hands::wait_for(driver, "the area's page", BUDGET, |snapshot| {
        front(snapshot)
            .filter(|tab| tab.file.as_deref() == Some(path) && snapshot.stage.is_some())
            .cloned()
    })
}

/// Arms `card`: searched for by its name, and armed by a click on it.
fn arm(driver: &mut EditorDriver, card: &Card) -> Result<(), Failure> {
    let Card { kind, name, .. } = card;
    let middle = driver.stage()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    hands::key(driver, SEARCH)?;
    hands::wait_for(
        driver,
        "the catalogue's search to take the keyboard",
        BUDGET,
        |snapshot| {
            snapshot
                .ui
                .iter()
                .any(|element| element.editable && element.focused)
                .then_some(())
        },
    )?;
    driver.shortcut(CTRL, "a")?;
    hands::type_text(driver, name)?;
    let found = hands::wait_for(driver, "the card searched for", BUDGET, |snapshot| {
        snapshot
            .catalogue
            .as_ref()?
            .cards
            .iter()
            .find(|shown| &shown.kind == kind)
            .cloned()
    })
    .map_err(|_| harness(&format!("the catalogue shows no card of {kind}")))?;
    if let Some(why) = found.refused {
        return Err(harness(&format!("{kind} can't be armed: {why}")));
    }
    hands::move_pointer(driver, found.rect.center())?;
    hands::click(driver, Button::Left, 1)?;
    hands::move_pointer(driver, middle)?;
    hands::wait_for(driver, "the kind to be armed", BUDGET, |snapshot| {
        (snapshot.stage.as_ref()?.drawing.armed.as_ref() == Some(kind)).then_some(())
    })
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

/// Grows the brush in hand until it spans `share` of the stage's height.
fn widen_brush(driver: &mut EditorDriver, share: f64) -> Result<(), Failure> {
    let stage = driver.stage()?;
    hands::move_pointer(driver, stage.viewport.center())?;
    let wanted = f64::from(stage.viewport.height()) * metres_per_pixel(&stage) * share;
    let mut width = brush_width(driver, 0.0)?;
    while width < wanted {
        hands::key(driver, LARGER_BRUSH)?;
        width = brush_width(driver, width)?;
    }
    driver.note(&format!("the brush is {width:.0} m wide"));
    Ok(())
}

/// How many metres wide the brush in hand is, once it is wider than `than`.
fn brush_width(driver: &mut EditorDriver, than: f64) -> Result<f64, Failure> {
    hands::wait_for(driver, "the brush to widen", BUDGET, |snapshot| {
        let width = snapshot.stage.as_ref()?.drawing.amount?;
        (width > than).then_some(width)
    })
}

/// What is held while the left button turns the stage round what it looks at.
const ORBITS: KeyModifiers = KeyModifiers {
    ctrl: false,
    shift: false,
    alt: true,
    super_key: false,
};

/// Turns the stage round what it looks at by dragging `dx` pixels across, from `from`.
fn turn(driver: &mut EditorDriver, from: Pos<WindowPx>, dx: f32) -> Result<(), Failure> {
    let yaw = driver.stage_at_rest()?.yaw;
    hands::drag(
        driver,
        Button::Left,
        &ORBITS,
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

/// Turns the stage round what it looks at as a quick flick of the hand.
fn quick_turn(driver: &mut EditorDriver, from: Pos<WindowPx>, dx: f32) -> Result<(), Failure> {
    let yaw = driver.stage()?.yaw;
    hands::move_pointer(driver, from)?;
    let through: Vec<Pos<WindowPx>> = (1..=QUICK_STEPS)
        .map(|step| from + Offset::new(dx * step as f32 / QUICK_STEPS as f32, 0.0))
        .collect();
    hands::hold(driver, &ORBITS, |driver| {
        hands::button_down(driver, Button::Left)?;
        hands::sweep(driver, &through)?;
        hands::button_up(driver, Button::Left).map(drop)
    })?;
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

/// Back to Select, with the pointer over the stage the key is for.
fn select(driver: &mut EditorDriver) -> Result<(), Failure> {
    let middle = driver.stage()?.viewport.center();
    hands::move_pointer(driver, middle)?;
    hands::key(driver, SELECT)?;
    hands::wait_for(
        driver,
        "the card in hand to be let go",
        BUDGET,
        |snapshot| (snapshot.stage.as_ref()?.drawing.armed.is_none()).then_some(()),
    )
}

/// A harness failure over an input that made no edit, with what the editor told of it.
fn refused(driver: &mut EditorDriver, why: &str) -> Failure {
    match driver.snapshot().map(|snapshot| message(&snapshot)) {
        Ok(Some(told)) => harness(&format!("{why}; the editor said: {told}")),
        Ok(None) => harness(why),
        Err(failure) => failure,
    }
}

fn message(snapshot: &EditorSnapshot) -> Option<String> {
    snapshot.line.as_ref().map(|line| line.text.clone())
}

fn front(snapshot: &EditorSnapshot) -> Option<&EditorTab> {
    snapshot.tabs.iter().find(|tab| tab.front)
}

fn harness(why: &str) -> Failure {
    Failure::Harness(why.to_owned())
}

const SELECT: &str = "Escape";
const SEARCH: &str = "slash";
const LARGER_BRUSH: &str = "bracketright";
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
/// How often a spin looks down and up again on its way round, and how far each way.
const SPIN_TEETH: u32 = 8;
const SPIN_GROUND: Degrees = Degrees(75.0);
const SPIN_SKY: Degrees = Degrees(-45.0);
const TRIPS: usize = 8;
/// How often a trip draws the camera back and in again farther on, how it looks as it draws back and
/// as it goes in, and by how many lines of the wheel.
const HOPS: usize = 3;
const HOP_FROM: Degrees = Degrees(25.0);
const HOP_TO: Degrees = Degrees(3.0);
const HOP_BACK: i32 = 16;
const HOP_AHEAD: i32 = 17;
const TRIP_LEAST: Meters = Meters(200.0);
/// Pixels the hand goes between two reports of the mouse, some two thousand a second.
const SPIN_STEP: f32 = 8.0;
/// Pixels kept off the edge of the stage and of the screen.
const SPIN_EDGE: f32 = 12.0;
const STROKE: f32 = 160.0;
const WIDE_STROKE: f32 = 320.0;
const STROKE_ROWS: [f32; 3] = [-80.0, 0.0, 80.0];
/// Pixels each pass of the paint scenario strokes lower than the last, within a band of
/// [`PASS_SHIFTS_WITHIN`]: no multiple of it comes back to a row of [`STROKE_ROWS`] in a band.
const PASS_SHIFT: f32 = 23.0;
const PASS_SHIFTS_WITHIN: f32 = 240.0;
/// How many floods the liquid scenario lays.
const FLOODS: usize = 3;
/// What the ghost of a liquid's flood ends on while the flood still spreads.
const FLOOD_SPREADING: &str = "spreading";
/// How far round what the camera looks at dry land is looked for, as a share of how far the
/// camera stands off it, how many points over that ground are looked at, and how far inside the
/// stage's edge a site must show.
const SITES_REACH: f64 = 0.6;
const SITES_LOOKED_AT: u32 = 96;
/// How far each step of a walk downhill to a hollow goes, in metres, and how many it takes at
/// the most.
const HOLLOW_STEP: f64 = 1.0;
const HOLLOW_STEPS: u32 = 600;
const SITE_MARGIN: f32 = 48.0;
/// The turn between points laid on a sunflower's spiral, spreading them evenly over a disc.
const GOLDEN_TURN: f64 = 2.399_963_229_728_653;
/// How many times as far off as the stage comes nearest it flies low.
const LOW: f64 = 4.0;
/// Lines of the wheel the stage is drawn back each time it shows no site for what a scenario
/// does.
const WIDER: i32 = 3;
/// Lines of the wheel the stage is drawn back from where it opens for the wide brush, and the
/// share of the stage's height the brush then spans.
const WIDE_LINES: i32 = 8;
const WIDE_BRUSH: f64 = 0.1;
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
const BOXES: u32 = 4;
const BOX_RING: f32 = 120.0;
const BOX_SPAN: Offset<WindowPx> = Offset::new(90.0, 60.0);
/// How much ground the stage takes in for the boxes of packs: each then covers a few metres.
const BOXED_ACROSS: Meters = Meters(24.0);
/// How the panel heads the props a scatter strews, and words the button that adds one.
const SCATTER_PROPS: &str = "Props";
const ADD_PROP: &str = "Prop";
/// How much ground the stage takes in for what is built or strewn, and how far the drags of a
/// floor, a way, a scatter and a house go over it: a house roomy enough for any kind's flight of stairs.
const BUILT_ACROSS: Meters = Meters(90.0);
const FLOOR_BOX: Offset<Meters> = Offset::new(8.0, 6.0);
const WAY_RUN: Offset<Meters> = Offset::new(16.0, 6.0);
const STREW_BOX: Offset<Meters> = Offset::new(7.0, 5.0);
const HOUSE_BOX: Offset<Meters> = Offset::new(12.0, 9.0);
const MOVES: usize = 4;
const MOVE: Offset<WindowPx> = Offset::new(60.0, 40.0);
/// Pixels apart two marks must show for a press to tell them apart.
const APART: f32 = 12.0;
/// How many of the marks nearest the stage's middle are tried for things a drag moves.
const MARK_TRIES: usize = 12;
const COPIES: usize = 3;
/// How many glances in a row must tell the same pick for it to be steady: twice the frames the
/// picture's camera wavers over before it begins again.
const WAVERS_ROUND: u32 = 16;
/// Close enough to what was copied that the copies stay among what the probe marks.
const PASTE_OFFSET: Offset<WindowPx> = Offset::new(36.0, 24.0);
const TREE_SCROLL: i32 = 10;
const TREE_SCROLLS: u32 = 6;
const FOLDERS: usize = 2;
const FRAMED: usize = 3;
/// Pixels in from the left edge of a row at the top of a tree where its fold arrow stands.
const FOLD_ARROW: f32 = 8.0;
