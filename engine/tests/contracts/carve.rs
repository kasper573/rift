use std::collections::HashMap;
use std::sync::Arc;

use bevy::math::{DVec3, Vec3};
use engine::core::carve::{self, Opening};
use engine::core::content::{FolderReader, fields_file};
use engine::core::ground::{GroundSize, LiquidSurface};
use engine::core::math::Pos;
use engine::core::render::world::gpu::arena::ModelVertex;
use engine::core::units::Meters;
use engine::systems::area::{self, AreaDef};
use engine::systems::registry;
use serde_json::{Value, json};
use testkit::{Game, HEIGHTS, Map, box_footprint, box_glb, held_otherwise, path};

const LONG: f32 = 4.0;
const TALL: f32 = 4.0;
const THICK: f32 = 0.8;
const GATE_WIDE: f64 = 2.0;
const GATE_TALL: f64 = 3.0;

#[test]
fn an_opening_cut_through_a_wall_leaves_nothing_where_it_runs_and_a_closed_wall_closed() {
    let (half, tall) = (GATE_WIDE / 2.0, GATE_TALL);
    let arch = [(-half, -1.0), (half, -1.0), (half, tall), (-half, tall)];
    let eaves = [
        (-half / 2.0, -1.0),
        (half / 2.0, -1.0),
        (half / 2.0, tall - 1.0),
        (half, tall - 1.0),
        (half, tall),
        (-half, tall),
        (-half, tall - 1.0),
        (-half / 2.0, tall - 1.0),
    ];
    let arch_area = GATE_WIDE * GATE_TALL;
    let eaves_area = half * (tall - 1.0) + GATE_WIDE;
    for (closed, outline, within_wall) in [
        (true, &arch[..], arch_area),
        (true, &eaves[..], eaves_area),
        (false, &arch[..], arch_area),
        (false, &eaves[..], eaves_area),
    ] {
        let (vertices, indices) = if closed { wall() } else { facing_wall() };
        let opening = Opening {
            corners: outline
                .iter()
                .map(|(x, y)| DVec3::new(*x, *y, 0.0))
                .collect(),
            through: DVec3::Z,
            deep: 1.0,
        };

        let (cut, cut_indices) =
            carve::carve(&vertices, &indices, &[opening]).expect("a closed wall can be cut");

        let triangles: Vec<[Vec3; 3]> = cut_indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.map(|i| Vec3::from_array(cut[i as usize].position)))
            .collect();
        assert!(
            triangles.iter().all(|corners| {
                let middle = ((corners[0] + corners[1] + corners[2]) / 3.0).as_dvec3();
                !deep_within(outline, (middle.x, middle.y), 0.01)
            }),
            "no face stands in the opening"
        );
        let front = facing_area(&triangles, Vec3::Z);
        let expected = LONG * TALL - within_wall as f32;
        assert!(
            (front - expected).abs() < 0.01,
            "its face is the wall's less the opening, the wall staying under the eaves: \
             {front} against {expected}"
        );
        if !closed {
            continue;
        }
        assert_eq!(open_edges(&cut, &cut_indices), 0, "the cut wall is closed");
        let sides = facing_area(&triangles, Vec3::X);
        let expected_side = TALL * THICK + (GATE_TALL as f32) * THICK;
        assert!(
            (sides - expected_side).abs() < 0.01,
            "the opening's sides are faced: {sides} against {expected_side}"
        );
        let made: Vec<&ModelVertex> = cut
            .iter()
            .filter(|vertex| Vec3::from_array(vertex.normal).x < -0.9 && vertex.position[0] > 0.5)
            .collect();
        assert!(
            made.iter()
                .all(|vertex| vertex.color == [0.5, 0.5, 0.5, 1.0]),
            "the faces the cut makes take the wall's colour"
        );
    }
}

#[test]
fn a_gate_standing_in_a_wall_opens_the_way_through_it_and_the_wall_beside_it_stays_shut() {
    let walks = |gate: Option<Pos<Meters>>, at: Pos<Meters>| {
        let content = walled(gate).load();
        let id = content
            .by_path::<AreaDef>(&path("area", "yard"))
            .expect("the yard");
        area::load(&content, id)
            .whole(testkit::off())
            .walk()
            .walkable(at)
    };
    let through = WALL_AT;
    let beside = Pos::new(WALL_AT.x + GATE_WIDE / 2.0 + 1.0, WALL_AT.y);

    assert!(!walks(None, through), "a wall with no gate is shut");
    assert!(
        walks(Some(WALL_AT), through),
        "a gate standing in it opens it"
    );
    assert!(
        !walks(Some(WALL_AT), beside),
        "the wall beside the gate stays shut"
    );
    let apart = Pos::new(WALL_AT.x, WALL_AT.y + 4.0);
    assert!(
        !walks(Some(apart), through),
        "a gate standing clear of the wall opens nothing"
    );
}

/// A wall is cut where it stands: one that rests on a raft is cut elsewhere once the raft floats out from
/// under it.
#[test]
fn a_wall_is_cut_anew_where_it_comes_to_stand_once_what_it_rests_on_stands_otherwise() {
    let raft = |stands: &str| {
        let slab = box_glb(Vec3::new(6.0, 0.5, 3.0), "wood", [1.0; 4]);
        let liquid = LiquidSurface::from_fn(YARD, HEIGHTS, |_, _| Meters(1.0));
        walled(Some(WALL_AT))
            .edit("prop", "wall", |wall| wall["stands"] = json!("snap"))
            .prop_of("raft", slab, json!({ "footprint": [], "stands": stands }))
            .edit_scene("yard", |scene| {
                let at = json!({ "x": WALL_AT.x, "y": WALL_AT.y });
                let raft = json!({ "type": "thing", "prop": path("prop", "raft"), "at": at });
                scene.as_array_mut().expect("nodes").push(raft);
            })
            .liquid("yard", &liquid)
    };
    let (aground, afloat) = (raft("ground").load(), raft("afloat"));
    let reader = FolderReader::new(registry(), Arc::new(afloat.folder()));
    let changed = [fields_file(&path("prop", "raft"))];
    let followed = reader.following(&aground, &changed, Vec::new(), |_| None, testkit::off());
    let afloat = afloat.load();
    let moved = held_otherwise(&aground, &afloat);
    assert!(
        moved.iter().any(|told| told.contains("prop sources")),
        "the wall is cut alike on a raft aground and beside one afloat: {moved:#?}"
    );
    let differs = held_otherwise(&afloat, &followed.content);
    assert!(differs.is_empty(), "{differs:#?}");
}

const YARD: GroundSize = GroundSize {
    width: 16,
    height: 16,
};

const WALL_AT: Pos<Meters> = Pos::new(8.0, 8.0);

/// A yard with a wall running east and west across it, and a gate standing at `gate`.
fn walled(gate: Option<Pos<Meters>>) -> Game {
    let mut scene = vec![json!({
        "type": "thing",
        "prop": path("prop", "wall"),
        "at": { "x": WALL_AT.x, "y": WALL_AT.y },
    })];
    scene.extend(gate.map(|at| {
        json!({ "type": "thing", "prop": path("prop", "gate"), "at": { "x": at.x, "y": at.y } })
    }));
    let grey = [0.5, 0.5, 0.5, 1.0];
    Game::new()
        .terrains()
        .prop_of(
            "wall",
            box_glb(Vec3::new(LONG * 2.0, TALL, THICK), "stone", grey),
            json!({
                "footprint": box_footprint(f64::from(LONG) * 2.0, f64::from(THICK)),
                "carvable": true,
            }),
        )
        .prop_of(
            "gate",
            box_glb(
                Vec3::new(GATE_WIDE as f32, GATE_TALL as f32, THICK / 2.0),
                "wood",
                grey,
            ),
            json!({ "footprint": [], "opening": { "passes": "shut" } }),
        )
        .area("yard", &Map::open(16, 16), Value::Array(scene))
        .hero("yard", 2.0, 2.0)
}

/// A box of a wall, a face of its own for each side as a model gives it, coloured alike.
fn wall() -> (Vec<ModelVertex>, Vec<u32>) {
    let (x, y, z) = (LONG / 2.0, TALL, THICK / 2.0);
    let faces: [(Vec3, [Vec3; 4]); 6] = [
        (
            Vec3::Z,
            [
                Vec3::new(-x, 0.0, z),
                Vec3::new(x, 0.0, z),
                Vec3::new(x, y, z),
                Vec3::new(-x, y, z),
            ],
        ),
        (
            Vec3::NEG_Z,
            [
                Vec3::new(x, 0.0, -z),
                Vec3::new(-x, 0.0, -z),
                Vec3::new(-x, y, -z),
                Vec3::new(x, y, -z),
            ],
        ),
        (
            Vec3::X,
            [
                Vec3::new(x, 0.0, z),
                Vec3::new(x, 0.0, -z),
                Vec3::new(x, y, -z),
                Vec3::new(x, y, z),
            ],
        ),
        (
            Vec3::NEG_X,
            [
                Vec3::new(-x, 0.0, -z),
                Vec3::new(-x, 0.0, z),
                Vec3::new(-x, y, z),
                Vec3::new(-x, y, -z),
            ],
        ),
        (
            Vec3::Y,
            [
                Vec3::new(-x, y, z),
                Vec3::new(x, y, z),
                Vec3::new(x, y, -z),
                Vec3::new(-x, y, -z),
            ],
        ),
        (
            Vec3::NEG_Y,
            [
                Vec3::new(-x, 0.0, -z),
                Vec3::new(x, 0.0, -z),
                Vec3::new(x, 0.0, z),
                Vec3::new(-x, 0.0, z),
            ],
        ),
    ];
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (normal, corners) in faces {
        let base = vertices.len() as u32;
        for corner in corners {
            vertices.push(ModelVertex {
                position: corner.to_array(),
                normal: normal.to_array(),
                uv: [corner.x + corner.z, corner.y],
                uv_b: [0.0; 2],
                color: [0.5, 0.5, 0.5, 1.0],
            });
        }
        indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (vertices, indices)
}

/// Whether `at` lies inside `outline` further than `margin` from its every edge.
fn deep_within(outline: &[(f64, f64)], at: (f64, f64), margin: f64) -> bool {
    let edges = || {
        outline
            .iter()
            .zip(outline.iter().cycle().skip(1))
            .map(|(a, b)| (*a, *b))
    };
    let crossings = edges()
        .filter(|((ax, ay), (bx, by))| {
            (*ay > at.1) != (*by > at.1) && at.0 < ax + (at.1 - ay) / (by - ay) * (bx - ax)
        })
        .count();
    let near = edges().any(|((ax, ay), (bx, by))| {
        let (dx, dy) = (bx - ax, by - ay);
        let along = (((at.0 - ax) * dx + (at.1 - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (at.0 - ax - dx * along).hypot(at.1 - ay - dy * along) <= margin
    });
    crossings % 2 == 1 && !near
}

/// The faces of a wall a model gives only where it is seen from, its front and its coping: a
/// mesh with no inside, as walls of panels and planks often are.
fn facing_wall() -> (Vec<ModelVertex>, Vec<u32>) {
    let (vertices, indices) = wall();
    let seen = |triangle: &[u32]| {
        let normal = Vec3::from_array(vertices[triangle[0] as usize].normal);
        normal == Vec3::Z || normal == Vec3::Y
    };
    let indices = indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|triangle| seen(&triangle[..]))
        .flatten()
        .copied()
        .collect();
    (vertices, indices)
}

/// How many edges of the mesh border only one face, joining corners that stand at one point.
fn open_edges(vertices: &[ModelVertex], indices: &[u32]) -> usize {
    let point = |index: u32| {
        let at = Vec3::from_array(vertices[index as usize].position).as_dvec3() * 1000.0;
        at.round().as_i64vec3().to_array()
    };
    let mut edges: HashMap<([i64; 3], [i64; 3]), i32> = HashMap::new();
    for triangle in indices.as_chunks::<3>().0 {
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            let (a, b) = (point(triangle[a]), point(triangle[b]));
            if a < b {
                *edges.entry((a, b)).or_default() += 1;
            } else {
                *edges.entry((b, a)).or_default() -= 1;
            }
        }
    }
    edges.values().filter(|count| **count != 0).count()
}

/// The area of the faces of `triangles` looking `way`.
fn facing_area(triangles: &[[Vec3; 3]], way: Vec3) -> f32 {
    triangles
        .iter()
        .map(|[a, b, c]| (*b - *a).cross(*c - *a) / 2.0)
        .filter(|normal| normal.normalize_or_zero().dot(way) > 0.99)
        .map(|normal| normal.length())
        .sum()
}
