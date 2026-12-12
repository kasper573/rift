//! A building's rooms changed as a designer changes them: a room laid across others, which
//! give way to it, a side pushed or pulled, a storey added over the top one or taken away.

use std::collections::{HashMap, HashSet};

use super::building::{
    Building, BuildingOpening, BuildingRoom, BuildingStorey, Lattice, LatticeSteps, MAX_STOREYS,
};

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
        let held = self
            .storeys
            .get(storey)
            .and_then(|storey| storey.rooms.get(room))
            .ok_or("The building has no such room")?;
        let mut outline = held.outline.clone();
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

    /// Adds a storey over the top one, with the outlines of its rooms.
    pub fn add_storey(&mut self) -> Result<(), String> {
        if self.storeys.len() >= MAX_STOREYS {
            return Err(format!("A building has {MAX_STOREYS} storeys at the most"));
        }
        let below = self.storeys.last().ok_or("The building has no storey")?;
        let rooms = below
            .rooms
            .iter()
            .map(|room| BuildingRoom {
                outline: room.outline.clone(),
                floor: None,
                open: Vec::new(),
            })
            .collect();
        self.storeys.push(BuildingStorey {
            rooms,
            partitions: Vec::new(),
            openings: Vec::new(),
            flights: Vec::new(),
        });
        Ok(())
    }

    /// Takes the `storey`th storey away with all that stood on it, and the flights that led up
    /// to it when it was the top one.
    pub fn remove_storey(&mut self, storey: usize) -> Result<(), String> {
        if self.storeys.len() < 2 || storey >= self.storeys.len() {
            return Err("A building keeps one storey at the least".to_owned());
        }
        self.storeys.remove(storey);
        if let Some(top) = self.storeys.last_mut() {
            top.flights.clear();
        }
        Ok(())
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
        let held = self
            .storeys
            .get_mut(storey)
            .ok_or("The building has no such storey")?;
        let claimed = cells_of(&outline);
        let stood: Vec<(BuildingOpening, Lattice)> = held
            .openings
            .iter()
            .filter_map(|opening| {
                let room = held.rooms.get(usize::from(opening.room))?;
                Some((opening.clone(), on_side(room, opening.side, opening.along)?))
            })
            .collect();
        let mut rooms = Vec::new();
        let mut taken = BuildingRoom {
            outline,
            floor: None,
            open: Vec::new(),
        };
        for (index, room) in held.rooms.iter().enumerate() {
            if Some(index) == replaces {
                taken.floor = room.floor;
                taken.open = open_sides(room, &taken.outline);
                continue;
            }
            let cells = cells_of(&room.outline);
            if cells.is_disjoint(&claimed) {
                rooms.push(room.clone());
                continue;
            }
            let left: HashSet<(i32, i32)> = cells.difference(&claimed).copied().collect();
            for outline in outlines_of(&left)? {
                rooms.push(BuildingRoom {
                    open: open_sides(room, &outline),
                    outline,
                    floor: room.floor,
                });
            }
        }
        rooms.push(taken);
        held.openings = stood
            .into_iter()
            .filter_map(|(opening, at)| {
                let (room, side, along) = side_through(&rooms, at)?;
                Some(BuildingOpening {
                    room,
                    side,
                    along,
                    ..opening
                })
            })
            .collect();
        held.rooms = rooms;
        Ok(())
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
            let turn = |a: bevy::math::DVec2, b: bevy::math::DVec2, c: bevy::math::DVec2| {
                (b - a).perp_dot(c - a)
            };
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

/// The point of the lattice `along` the side of `room` that runs from its `side`th corner,
/// for a side that runs along the lattice.
fn on_side(room: &BuildingRoom, side: u16, along: LatticeSteps) -> Option<Lattice> {
    let count = room.outline.len();
    let (from, to) = (
        *room.outline.get(usize::from(side))?,
        room.outline[(usize::from(side) + 1) % count],
    );
    let way = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
    (way.0 == 0 || way.1 == 0).then(|| Lattice(from.0 + way.0 * along.0, from.1 + way.1 * along.0))
}

/// The side of a room of `rooms` that passes through `at` between its ends: the room, the
/// corner the side runs from, and how far along it.
fn side_through(rooms: &[BuildingRoom], at: Lattice) -> Option<(u16, u16, LatticeSteps)> {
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
fn open_sides(room: &BuildingRoom, outline: &[Lattice]) -> Vec<u16> {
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
