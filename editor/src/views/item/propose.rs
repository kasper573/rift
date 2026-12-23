//! Where a hand would take hold of a thing nothing says the grip of: by the node of its model made
//! for that, or as something like it is held.

use bevy::math::{EulerRot, Vec3};
use engine::core::content::media::GltfInfos;
use engine::core::content::{Content, NamedContent};
use engine::core::units::{Degrees, Meters};
use engine::systems::actor::skeleton::{LocalOffset, LocalTurn};
use engine::systems::item::{Grip, ItemDef, ItemId, Wear};

/// The node of a model that says where the hand takes hold of it.
const GRIP: &str = "grip";

/// How much longer or shorter than a thing another may be to be held alike.
const ALIKE: f32 = 0.25;

/// A grip for the item, and what it is taken from, in words: none where nothing tells.
pub fn proposed(content: &Content, item: ItemId) -> Option<(Grip, String)> {
    let of_its_own = marked(content, item);
    let marked = of_its_own.map(|grip| (grip, "where its model marks the grip".to_owned()));
    marked.or_else(|| {
        let (like, grip) = held_alike(content, item)?;
        let name = like.get(content).shown_name();
        Some((grip, format!("as {name} is held")))
    })
}

fn marked(content: &Content, item: ItemId) -> Option<Grip> {
    let tree = &model_of(content, item)?.tree;
    let node = tree.named(GRIP)?;
    let (_, turn, at) = tree.worlds()[node]
        .inverse()
        .to_scale_rotation_translation();
    let tenth = |value: f32| (value * 10.0).round() / 10.0;
    let (x, y, z) = turn.to_euler(EulerRot::XYZ);
    let near = |value: f32| Meters((f64::from(value) * 1000.0).round() / 1000.0);
    Some(Grip {
        offset: LocalOffset(at.to_array().map(near)),
        turn: LocalTurn([x, y, z].map(|radians| Degrees(tenth(radians.to_degrees())))),
        ..Grip::default()
    })
}

/// The item of the same stance nearest in length, where it is near, with how it is held.
fn held_alike(content: &Content, item: ItemId) -> Option<(ItemId, Grip)> {
    let grasp = |def: &ItemDef| {
        let (stance, grip) = def.wear(content).and_then(Wear::grasp)?;
        Some((stance, *grip))
    };
    let (stance, _) = grasp(item.get(content))?;
    let length = length_of(content, item)?;
    let others = content.table::<ItemDef>().iter().filter_map(|(id, def)| {
        let (held, grip) = grasp(def)?;
        let fits = id != item && held == stance && !grip.is_identity();
        let apart = (length_of(content, id).filter(|_| fits)? / length)
            .ln()
            .abs();
        (apart <= ALIKE.ln_1p()).then_some((apart, id, grip))
    });
    let nearest = others.min_by(|(a, ..), (b, ..)| a.total_cmp(b));
    nearest.map(|(_, id, grip)| (id, grip))
}

fn length_of(content: &Content, item: ItemId) -> Option<f32> {
    let bounds = model_of(content, item)?.bounds;
    let size: Vec3 = bounds.max - bounds.min;
    Some(size.max_element()).filter(|length| *length > 0.0)
}

fn model_of(content: &Content, item: ItemId) -> Option<&engine::core::content::gltf::GltfInfo> {
    let prop = item.get(content).look(content)?;
    let model = prop.get(content).model.as_ref()?;
    content.built::<GltfInfos>().0.get(model.as_str())
}
