//! A building's rooms changed as a designer changes them: a room laid across others, which
//! give way to it, a side pushed or pulled, a storey added over the top one or taken away. And
//! what a point of its lattice lies on: which wall, or which room.

use std::collections::{HashMap, HashSet};

use bevy::math::DVec2;

use super::FloorId;
use super::building::{
    Building, BuildingPartition, BuildingStorey, Lattice, LatticeSteps, MAX_STOREYS, RoomFloor,
};
use super::outline;
use super::stood::LaidRoom;

impl Building {
    /// Lays a room over the box from `low` to `high` of the lattice on `storey`. Every room the
    /// box lies across gives way to it: one it cuts through is left as the rooms either side.
    pub fn add_room(&mut self, storey: usize, low: Lattice, high: Lattice) -> Result<(), String> {
        if high.0 - low.0 < LEAST_SIDE || high.1 - low.1 < LEAST_SIDE {
            return Err(format!(
                "A room is {:.0} m across at the least",
                LatticeSteps(LEAST_SIDE).meters()
            ));
        }
        let outline = vec![low, Lattice(high.0, low.1), high, Lattice(low.0, high.1)];
        self.claim(storey, outline, None)
    }

    /// Pushes the side of `room` on `storey` that runs from its `side`th corner `by` steps of
    /// the lattice outward, or pulls it in by as many under nothing. The rooms it is pushed
    /// into give way.
    pub fn push_side(
        &mut self,
        storey: usize,
        room: usize,
        side: usize,
        by: i32,
    ) -> Result<(), String> {
        let held = self.rooms(storey).get(room);
        let mut outline = held.ok_or("The building has no such room")?.clone();
        let count = outline.len();
        let (from, to) = (side % count, (side + 1) % count);
        let along = (
            (outline[to].0 - outline[from].0).signum(),
            (outline[to].1 - outline[from].1).signum(),
        );
        if along.0 != 0 && along.1 != 0 {
            return Err("Only a side that runs along the lattice is pushed or pulled".to_owned());
        }
        let turn = if clockwise(&outline) { 1 } else { -1 };
        let outward = (along.1 * turn * by, -along.0 * turn * by);
        for corner in [from, to] {
            outline[corner] = Lattice(outline[corner].0 + outward.0, outline[corner].1 + outward.1);
        }
        if cells_of(&outline).len() < (LEAST_SIDE * LEAST_SIDE) as usize || crosses_itself(&outline)
        {
            return Err("A room keeps at least a metre across".to_owned());
        }
        self.claim(storey, outline, Some(room))
    }

    /// Adds a storey over the top one, with its rooms.
    pub fn add_storey(&mut self) -> Result<(), String> {
        if self.storeys.len() >= MAX_STOREYS {
            return Err(format!("A building has {MAX_STOREYS} storeys at the most"));
        }
        if self.storeys.is_empty() {
            return Err("The building has no storey".to_owned());
        }
        self.storeys.push(BuildingStorey::default());
        Ok(())
    }

    /// Takes the `storey`th storey away with all that stood on it, and the stairs that led up
    /// to it when it was the top one.
    pub fn remove_storey(&mut self, storey: usize) -> Result<(), String> {
        if self.storeys.len() < 2 || storey >= self.storeys.len() {
            return Err("A building keeps one storey at the least".to_owned());
        }
        let gone = self.storeys.remove(storey);
        if let Some(over) = self.storeys.get_mut(storey)
            && over.rooms.is_empty()
        {
            over.rooms = gone.rooms;
        }
        if let Some(top) = self.storeys.last_mut() {
            top.stairs.clear();
        }
        Ok(())
    }

    /// Takes the room of `storey` that is `room` of its [`rooms_laid`](Self::rooms_laid) away, with
    /// the stairs and the inner walls in it and the doors and windows of the walls that go with it.
    pub fn remove_room(&mut self, storey: usize, room: usize) -> Result<(), String> {
        let mut rooms = self.rooms_laid(storey);
        if storey >= self.storeys.len() || room >= rooms.len() {
            return Err("The building has no such room".to_owned());
        }
        if rooms.len() < 2 {
            return Err("A storey keeps one room at the least".to_owned());
        }
        let gone = rooms.remove(room).corners();
        let held = &mut self.storeys[storey];
        held.stairs
            .retain(|stairs| !outline::holds(&gone, stairs.at.meters()));
        held.partitions.retain(|partition| {
            let middle = (partition.from.meters() + partition.to.meters()) / 2.0;
            !outline::holds(&gone, middle)
        });
        self.hold_rooms(storey, rooms);
        Ok(())
    }

    /// Lays `floor` in the room of `storey` that is `room` of its [`rooms_laid`](Self::rooms_laid),
    /// or the building's own again without one.
    pub fn lay_floor(
        &mut self,
        storey: usize,
        room: usize,
        floor: Option<FloorId>,
    ) -> Result<(), String> {
        let rooms = self.rooms_laid(storey);
        let at = rooms
            .get(room)
            .and_then(|_| point_in(&rooms, room))
            .ok_or("The building has no such room")?;
        let held = &mut self.storeys[storey];
        held.floors
            .retain(|laid| room_at(&rooms, laid.at) != Some(room));
        held.floors
            .extend(floor.map(|floor| RoomFloor { at, floor }));
        Ok(())
    }

    /// Puts a wall across the middle of the room of `storey` that is `room` of its
    /// [`rooms_laid`](Self::rooms_laid), the shorter way over: its place among the storey's.
    pub fn part_room(&mut self, storey: usize, room: usize) -> Result<usize, String> {
        let rooms = self.rooms_laid(storey);
        let missing = "The building has no such room";
        let outline = &rooms.get(room).ok_or(missing)?.outline;
        let (low, high) = box_of(outline).ok_or(missing)?;
        let across = high.0 - low.0 >= high.1 - low.1;
        let [from, to] = widest_at_middle(outline, across).ok_or(missing)?;
        let partitions = &mut self.storeys[storey].partitions;
        partitions.push(BuildingPartition {
            from,
            to,
            wall: None,
        });
        Ok(partitions.len() - 1)
    }

    /// Has the side of `room` on `storey` that runs from its `side`th corner stand open, or walled
    /// again.
    pub fn open_side(
        &mut self,
        storey: usize,
        room: usize,
        side: u16,
        open: bool,
    ) -> Result<(), String> {
        let rooms = self.rooms_laid(storey);
        let laid = rooms.get(room).ok_or("The building has no such room")?;
        if open {
            let only = LaidRoom {
                open: vec![side],
                ..laid.clone()
            };
            let point = open_points(&only)
                .pop()
                .ok_or("A side half a metre long can't stand open")?;
            self.storeys[storey].open.push(point);
            return Ok(());
        }
        let count = laid.outline.len();
        let (from, to) = (
            laid.outline[usize::from(side) % count],
            laid.outline[(usize::from(side) + 1) % count],
        );
        let held = &mut self.storeys[storey].open;
        held.retain(|&at| between(from, to, at).is_none());
        Ok(())
    }

    /// The rooms of its `storey`th storey with what is set in them, but for what is set where no
    /// room of it is.
    pub fn rooms_laid(&self, storey: usize) -> Vec<LaidRoom> {
        let outlines = self.rooms(storey).iter().cloned();
        let mut rooms: Vec<LaidRoom> = outlines.map(LaidRoom::of).collect();
        let Some(held) = self.storeys.get(storey) else {
            return rooms;
        };
        for floor in &held.floors {
            if let Some(room) = room_at(&rooms, floor.at) {
                rooms[room].floor = Some(floor.floor);
            }
        }
        for &open in &held.open {
            if let Some((room, side, _)) = side_through(&rooms, open) {
                rooms[usize::from(room)].open.push(side);
            }
        }
        rooms
    }

    /// Makes `outline` a room of `storey`, in place of the room `replaces` when it names one:
    /// every other room gives up the ground it claims, and each door and window stays in the
    /// wall that still stands where it was set.
    fn claim(
        &mut self,
        storey: usize,
        outline: Vec<Lattice>,
        replaces: Option<usize>,
    ) -> Result<(), String> {
        if storey >= self.storeys.len() {
            return Err("The building has no such storey".to_owned());
        }
        let claimed = cells_of(&outline);
        let mut rooms = Vec::new();
        let mut taken = LaidRoom::of(outline);
        for (index, room) in self.rooms_laid(storey).into_iter().enumerate() {
            if Some(index) == replaces {
                taken.floor = room.floor;
                taken.open = open_sides(&room, &taken.outline);
                continue;
            }
            let cells = cells_of(&room.outline);
            if cells.is_disjoint(&claimed) {
                rooms.push(room);
                continue;
            }
            let left: HashSet<(i32, i32)> = cells.difference(&claimed).copied().collect();
            for outline in outlines_of(&left)? {
                rooms.push(LaidRoom {
                    open: open_sides(&room, &outline),
                    outline,
                    floor: room.floor,
                });
            }
        }
        rooms.push(taken);
        self.hold_rooms(storey, rooms);
        Ok(())
    }

    /// Makes `rooms` those of the `storey`th storey.
    fn hold_rooms(&mut self, storey: usize, rooms: Vec<LaidRoom>) {
        let outlines = rooms.iter().map(|room| room.outline.clone()).collect();
        let held = &mut self.storeys[storey];
        held.open = rooms.iter().flat_map(open_points).collect();
        held.floors = (0..rooms.len())
            .filter_map(|room| {
                Some(RoomFloor {
                    at: point_in(&rooms, room)?,
                    floor: rooms[room].floor?,
                })
            })
            .collect();
        held.rooms = outlines;
        self.keep_what_stands(storey);
    }

    /// Takes out what is set in the walls and rooms of the `storey`th storey, and of every one
    /// over it that has the same rooms, where none is there any more.
    fn keep_what_stands(&mut self, storey: usize) {
        for index in storey..self.storeys.len() {
            if index > storey && !self.storeys[index].rooms.is_empty() {
                return;
            }
            let outlines = self.rooms(index).iter().cloned();
            let rooms: Vec<LaidRoom> = outlines.map(LaidRoom::of).collect();
            let held = &mut self.storeys[index];
            let on_a_wall = |at: Lattice| side_through(&rooms, at).is_some();
            held.openings.retain(|opening| on_a_wall(opening.at));
            held.open.retain(|open| on_a_wall(*open));
            held.floors
                .retain(|floor| room_at(&rooms, floor.at).is_some());
        }
    }
}

/// The fewest steps of the lattice a room is across.
const LEAST_SIDE: i32 = 2;

/// Whether an outline goes round clockwise as the lattice is seen from above, east to the
/// right and south down.
fn clockwise(outline: &[Lattice]) -> bool {
    let twice: i64 = (0..outline.len())
        .map(|at| {
            let (a, b) = (outline[at], outline[(at + 1) % outline.len()]);
            i64::from(a.0) * i64::from(b.1) - i64::from(b.0) * i64::from(a.1)
        })
        .sum();
    twice > 0
}

/// Whether two sides of an outline that share no corner cross or touch.
fn crosses_itself(outline: &[Lattice]) -> bool {
    let count = outline.len();
    let side = |at: usize| (outline[at].meters(), outline[(at + 1) % count].meters());
    (0..count).any(|a| {
        (a + 2..count).filter(|b| (b + 1) % count != a).any(|b| {
            let ((p, q), (r, s)) = (side(a), side(b));
            let turn = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(c - a);
            turn(p, q, r) * turn(p, q, s) <= 0.0 && turn(r, s, p) * turn(r, s, q) <= 0.0
        })
    })
}

/// The cells of the lattice an outline holds, each by its north-west corner.
fn cells_of(outline: &[Lattice]) -> HashSet<(i32, i32)> {
    let (Some(west), Some(east), Some(north), Some(south)) = (
        outline.iter().map(|corner| corner.0).min(),
        outline.iter().map(|corner| corner.0).max(),
        outline.iter().map(|corner| corner.1).min(),
        outline.iter().map(|corner| corner.1).max(),
    ) else {
        return HashSet::new();
    };
    let holds = |column: i32, row: i32| {
        let (x, y) = (f64::from(column) + 0.5, f64::from(row) + 0.5);
        let mut inside = false;
        for at in 0..outline.len() {
            let (a, b) = (outline[at], outline[(at + 1) % outline.len()]);
            let (ax, ay, bx, by) = (
                f64::from(a.0),
                f64::from(a.1),
                f64::from(b.0),
                f64::from(b.1),
            );
            if (ay > y) != (by > y) && x < ax + (y - ay) / (by - ay) * (bx - ax) {
                inside = !inside;
            }
        }
        inside
    };
    (north..south)
        .flat_map(|row| (west..east).map(move |column| (column, row)))
        .filter(|&(column, row)| holds(column, row))
        .collect()
}

/// The outline of each stretch of `cells` that hangs together side by side, going round it
/// clockwise. Refused where a stretch has a hole in it, which no outline goes round.
fn outlines_of(cells: &HashSet<(i32, i32)>) -> Result<Vec<Vec<Lattice>>, String> {
    let mut edges: HashMap<(i32, i32), Vec<(i32, i32)>> = HashMap::new();
    for &(column, row) in cells {
        let corners = [
            (column, row),
            (column + 1, row),
            (column + 1, row + 1),
            (column, row + 1),
        ];
        let beside = [
            (column, row - 1),
            (column + 1, row),
            (column, row + 1),
            (column - 1, row),
        ];
        for side in 0..4 {
            if !cells.contains(&beside[side]) {
                edges
                    .entry(corners[side])
                    .or_default()
                    .push(corners[(side + 1) % 4]);
            }
        }
    }
    let mut starts: Vec<(i32, i32)> = edges.keys().copied().collect();
    starts.sort_unstable();
    let mut outlines = Vec::new();
    for start in starts {
        while let Some(first) = edges.get_mut(&start).and_then(Vec::pop) {
            let mut outline = vec![start];
            let (mut from, mut at) = (start, first);
            while at != start {
                let way = (at.0 - from.0, at.1 - from.1);
                let right = (-way.1, way.0);
                let onward = edges.get_mut(&at).and_then(|ends| {
                    let pick = [right, way, (-right.0, -right.1)]
                        .into_iter()
                        .find_map(|turn| {
                            ends.iter()
                                .position(|end| (end.0 - at.0, end.1 - at.1) == turn)
                        })?;
                    Some(ends.swap_remove(pick))
                });
                let Some(next) = onward else {
                    return Err("The rooms left over have no outline to go round".to_owned());
                };
                if (next.0 - at.0, next.1 - at.1) != way {
                    outline.push(at);
                }
                (from, at) = (at, next);
            }
            if outline.len() >= 2 {
                let (last, second) = (outline[outline.len() - 1], outline[1]);
                let straight = (start.0 - last.0).signum() == (second.0 - start.0).signum()
                    && (start.1 - last.1).signum() == (second.1 - start.1).signum();
                if straight {
                    outline.remove(0);
                }
            }
            outlines.push(outline.into_iter().map(|(x, y)| Lattice(x, y)).collect());
        }
    }
    if outlines.len() > stretches(cells) {
        return Err(
            "That would leave a room with a hole in it: draw the room across to a wall".to_owned(),
        );
    }
    Ok(outlines)
}

/// How many stretches of `cells` hang together side by side.
fn stretches(cells: &HashSet<(i32, i32)>) -> usize {
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    let mut count = 0;
    for &cell in cells {
        if !seen.insert(cell) {
            continue;
        }
        count += 1;
        let mut front = vec![cell];
        while let Some((column, row)) = front.pop() {
            for beside in [
                (column, row - 1),
                (column + 1, row),
                (column, row + 1),
                (column - 1, row),
            ] {
                if cells.contains(&beside) && seen.insert(beside) {
                    front.push(beside);
                }
            }
        }
    }
    count
}

/// A point on each side of `room` that stands open: the one of the lattice nearest the side's
/// middle, between its ends. A side half a metre long has none.
fn open_points(room: &LaidRoom) -> Vec<Lattice> {
    let count = room.outline.len();
    let point = |&side: &u16| {
        let (from, to) = (
            *room.outline.get(usize::from(side))?,
            room.outline[(usize::from(side) + 1) % count],
        );
        let middle = Lattice((from.0 + to.0) / 2, (from.1 + to.1) / 2);
        between(from, to, middle).map(|_| middle)
    };
    room.open.iter().filter_map(point).collect()
}

/// A point of the lattice that tells `rooms[room]` from every other, as near its middle as one
/// lies.
fn point_in(rooms: &[LaidRoom], room: usize) -> Option<Lattice> {
    let (low, high) = box_of(&rooms[room].outline)?;
    let middle = (low.meters() + high.meters()) / 2.0;
    (low.1..=high.1)
        .flat_map(|y| (low.0..=high.0).map(move |x| Lattice(x, y)))
        .filter(|&at| room_at(rooms, at) == Some(room))
        .min_by(|a, b| {
            let off = |at: &Lattice| at.meters().distance_squared(middle);
            off(a).total_cmp(&off(b))
        })
}

/// The longest stretch of the room in `outline` along the line that halves its box: the line runs
/// north to south where that is `across` its longer way, else west to east.
fn widest_at_middle(outline: &[Lattice], across: bool) -> Option<[Lattice; 2]> {
    let turned = |at: Lattice| if across { at } else { Lattice(at.1, at.0) };
    let corners: Vec<Lattice> = outline.iter().copied().map(turned).collect();
    let (low, high) = box_of(&corners)?;
    let middle = low.0 + (high.0 - low.0) / 2;
    let mut meets: Vec<f64> = (0..corners.len())
        .filter_map(|side| {
            let (from, to) = (corners[side], corners[(side + 1) % corners.len()]);
            let crossed = from.0.min(to.0) <= middle && middle < from.0.max(to.0);
            crossed.then(|| {
                let share = f64::from(middle - from.0) / f64::from(to.0 - from.0);
                f64::from(from.1) + share * f64::from(to.1 - from.1)
            })
        })
        .collect();
    meets.sort_by(f64::total_cmp);
    let (from, to) = (meets.as_chunks::<2>().0.iter())
        .map(|[from, to]| (from.ceil() as i32, to.floor() as i32))
        .max_by_key(|(from, to)| to - from)
        .filter(|(from, to)| from < to)?;
    Some([from, to].map(|along| turned(Lattice(middle, along))))
}

/// The corners of the box round an outline.
fn box_of(outline: &[Lattice]) -> Option<(Lattice, Lattice)> {
    let of = |axis: fn(&Lattice) -> i32| {
        let steps = || outline.iter().map(axis);
        Some((steps().min()?, steps().max()?))
    };
    let ((west, east), (north, south)) = (of(|corner| corner.0)?, of(|corner| corner.1)?);
    Some((Lattice(west, north), Lattice(east, south)))
}

/// Which of `rooms` the point `at` lies in: one it lies inside, or else the first whose wall it
/// lies on.
pub fn room_at(rooms: &[LaidRoom], at: Lattice) -> Option<usize> {
    let on_edge = |room: &LaidRoom| {
        outline::edges(&room.corners())
            .any(|(from, to)| outline::distance_to_edge(at.meters(), from, to) == 0.0)
    };
    let inside = |room: &LaidRoom| outline::holds(&room.corners(), at.meters()) && !on_edge(room);
    let within = rooms.iter().position(inside);
    within.or_else(|| rooms.iter().position(on_edge))
}

/// Whether `at` is a corner of one of `rooms`.
pub(super) fn on_corner(rooms: &[LaidRoom], at: Lattice) -> bool {
    rooms.iter().any(|room| room.outline.contains(&at))
}

/// The point between two corners of one of `rooms`, on the wall between them, nearest `at`.
pub(super) fn nearest_on_a_wall(rooms: &[LaidRoom], at: Lattice) -> Option<Lattice> {
    let points = rooms.iter().flat_map(|room| {
        let count = room.outline.len();
        (0..count).flat_map(move |side| {
            let (from, to) = (room.outline[side], room.outline[(side + 1) % count]);
            let way = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
            let length = (to.0 - from.0).abs().max((to.1 - from.1).abs());
            let runs = way.0 == 0 || way.1 == 0;
            (1..length)
                .filter(move |_| runs)
                .map(move |step| Lattice(from.0 + way.0 * step, from.1 + way.1 * step))
        })
    });
    points.min_by_key(|point| {
        let (x, y) = (i64::from(point.0 - at.0), i64::from(point.1 - at.1));
        x * x + y * y
    })
}

/// The side of a room of `rooms` that passes through `at` between its ends: the room, the
/// corner the side runs from, and how far along it.
pub fn side_through(rooms: &[LaidRoom], at: Lattice) -> Option<(u16, u16, LatticeSteps)> {
    rooms.iter().enumerate().find_map(|(room, held)| {
        let count = held.outline.len();
        (0..count).find_map(|side| {
            let (from, to) = (held.outline[side], held.outline[(side + 1) % count]);
            let along = between(from, to, at)?;
            Some((room as u16, side as u16, LatticeSteps(along)))
        })
    })
}

/// How far along the side from `from` to `to` the point `at` lies, when it lies on it between
/// its ends and the side runs along the lattice.
fn between(from: Lattice, to: Lattice, at: Lattice) -> Option<i32> {
    let way = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
    if way.0 != 0 && way.1 != 0 {
        return None;
    }
    let length = (to.0 - from.0).abs() + (to.1 - from.1).abs();
    let along = (at.0 - from.0) * way.0 + (at.1 - from.1) * way.1;
    let on = Lattice(from.0 + way.0 * along, from.1 + way.1 * along) == at;
    (on && along > 0 && along < length).then_some(along)
}

/// The sides of `outline` that stand open as `room`'s did: those lying along a side of it that
/// stood open.
fn open_sides(room: &LaidRoom, outline: &[Lattice]) -> Vec<u16> {
    let count = room.outline.len();
    let stood_open = |a: Lattice, b: Lattice| {
        room.open.iter().any(|&side| {
            let (from, to) = (
                room.outline[usize::from(side) % count],
                room.outline[(usize::from(side) + 1) % count],
            );
            let lies = |at: Lattice| at == from || at == to || between(from, to, at).is_some();
            lies(a) && lies(b)
        })
    };
    (0..outline.len())
        .filter(|&side| stood_open(outline[side], outline[(side + 1) % outline.len()]))
        .map(|side| side as u16)
        .collect()
}
