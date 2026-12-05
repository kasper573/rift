use bevy::platform::collections::HashMap;
use engine::core::ground::GroundSize;
use engine::core::math::Rng;
use engine::core::render::camera::Lens;
use engine::core::render::world::gpu::arena::ModelSize;
use engine::core::units::{Degrees, MeterSize, Meters};
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::scenery::expand::SceneryChunk;
use engine::systems::area::scenery::tree::{self, SceneryNode, Thinning};
use engine::systems::area::{self, AreaDef, PropPlacement};
use serde_json::json;
use testkit::{Game, Map, path};

const GROUND: GroundSize = GroundSize {
    width: 1024,
    height: 1024,
};
/// The props a node holds of one source at the most: few, so the forest fills it at every level.
const MOST: u32 = 96;

/// A forest's props stand in the tree a node at a time, a parent's always among its children's:
/// a leaf holds every prop its chunk stands, placed, scattered and grown by the turf's stand, and
/// each node above holds only props the four under it hold, never more than twice its count of a
/// source, whatever the land holds, and fewer the wider it is than the stand fills: of what a
/// stand grows the largest, which are what shows from as far off as a wide node stands.
#[test]
fn a_node_of_the_tree_holds_only_props_its_children_hold_and_no_more_than_its_count() {
    let seed = testkit::drawn_seed();
    let mut rng = Rng::new(seed);
    let mut scene = vec![json!({
        "type": "prop", "prop": path("prop", "tower"), "at": { "x": 300.0, "y": 700.0 },
    })];
    for _ in 0..12 {
        let (x, y) = (
            f64::from(rng.rand_float()) * 800.0,
            f64::from(rng.rand_float()) * 800.0,
        );
        scene.push(json!({
            "type": "scatter",
            "props": [path("prop", "rock"), path("prop", "pine")],
            "region": { "x": x, "y": y, "w": 200.0, "h": 200.0 },
            "per_square_meter": 0.01,
            "seed": u64::from(rng.rand_range(0..u32::MAX)),
        }));
    }
    let content = Game::new()
        .prop("pine", json!({ "type": "circle", "radius": 0.5 }))
        .prop("rock", json!({ "type": "none" }))
        .prop("tower", json!({ "type": "none" }))
        .area(
            "forest",
            &Map::open(GROUND.width as usize, GROUND.height as usize),
            json!(scene),
        )
        .edit("terrain", testkit::TURF, |turf| {
            turf["groves"] = json!({ "across": 48.0, "open": 0.25, "rim": 0.25, "seed": 2 });
            turf["stands"] = json!([{
                "props": [{ "prop": path("prop", "pine") }, { "prop": path("prop", "rock") }],
                "per_square_meter": 0.05,
                "scale": { "min": 0.6, "max": 1.4 },
                "seed": 11,
                "apart": 0.8,
                "grows": "thick",
                "patches": { "across": 64.0, "dominance": 100.0 },
            }]);
        })
        .hero("forest", 1.0, 1.0)
        .load();
    let id = content
        .by_path::<AreaDef>(&path("area", "forest"))
        .expect("the forest loads");
    let forest = area::load(&content, id);
    let ground = forest.size.bounds();
    let prop = |name: &str| -> PropId {
        content
            .by_path::<PropDef>(&path("prop", name))
            .expect("the prop loads")
    };
    let sized = |extent: f64| ModelSize {
        extent: Meters(extent),
        tall: Meters(extent),
        radius: Meters(extent / 2.0),
    };
    let extents: HashMap<PropId, ModelSize> = [
        (prop("pine"), sized(8.0)),
        (prop("rock"), sized(0.8)),
        (prop("tower"), sized(40.0)),
    ]
    .into_iter()
    .collect();
    let lens = Lens::new(1080.0, Degrees(60.0));
    let in_leaf = |chunk: SceneryChunk| -> Vec<PropPlacement> {
        forest
            .sources_by_chunk
            .sourced_props_in(chunk)
            .into_iter()
            .map(|(_, placed)| placed)
            .chain(
                forest
                    .stands
                    .props_in(forest.laid(), &forest.scatter_clearing, ground, chunk),
            )
            .collect()
    };
    let in_node = |node: SceneryNode| -> Vec<PropPlacement> {
        match node.chunk() {
            Some(chunk) => in_leaf(chunk),
            None => tree::node_props(
                forest,
                &forest.sources_by_chunk,
                forest.laid(),
                (ground, node),
                &extents,
                Thinning::of(node.level, lens, MOST),
            )
            .into_iter()
            .map(|shown| shown.placed)
            .collect(),
        }
    };
    let mut held_by_level = Vec::new();
    for level in 1..=5u8 {
        let mut held_at_level = 0;
        for node in SceneryNode::within(ground, level, ground) {
            let held = in_node(node);
            let under: Vec<PropPlacement> = node.children().into_iter().flat_map(in_node).collect();
            assert!(
                held.len() <= 2 * MOST as usize,
                "the node {node:?} holds {} props, more than twice the {MOST} a node \
                 holds of a source (test seed {seed})",
                held.len()
            );
            for placed in &held {
                assert!(
                    under.contains(placed),
                    "the node {node:?} holds a prop at {:?} none of its four holds (test seed \
                     {seed})",
                    placed.at
                );
            }
            held_at_level += held.len();
        }
        held_by_level.push(held_at_level);
    }
    let grown: Vec<PropPlacement> = SceneryChunk::all(ground).flat_map(in_leaf).collect();
    let leaves = grown.len();
    assert!(
        leaves > 30_000,
        "the forest grows over all its ground: {leaves} props (test seed {seed})"
    );
    let widest: Vec<PropPlacement> = SceneryNode::within(ground, 5, ground)
        .flat_map(in_node)
        .collect();
    let mean_scale = |props: &[PropPlacement]| {
        props.iter().map(|prop| f64::from(prop.scale)).sum::<f64>() / props.len() as f64
    };
    assert!(
        mean_scale(&widest) > mean_scale(&grown) + 0.1,
        "the widest node holds the largest the forest grows: its props are {:.2} of their \
         models' size at the mean, the forest's {:.2} (test seed {seed})",
        mean_scale(&widest),
        mean_scale(&grown)
    );
    assert!(
        held_by_level.windows(2).all(|pair| pair[1] < pair[0]) && held_by_level[0] <= leaves,
        "the wider its nodes, the fewer of the forest's props a level holds: {held_by_level:?} \
         of {leaves} (test seed {seed})"
    );
    assert!(
        *held_by_level.last().expect("five levels") > 0,
        "the widest node still holds the props that show from where it stands (test seed {seed})"
    );
}
