//! What is taken out of a building on the stage: a door, stairs, an inner wall or a room picked
//! inside of it, and its top storey with all that stands on it.

use engine::core::content::FolderReader;
use engine::core::geometry::inside_outline;
use engine::core::math::Pos;
use engine::core::units::{Meters, Storey};
use engine::systems::area::AreaModule;
use engine::systems::area::scene::SceneNode;
use engine::systems::build::Building;

use super::handles::Fitting;
use super::{AreaSnapshot, PickedInside, enclose, lay, nodes, placement};
use crate::app::Editor;
use crate::doc::SceneEdit;

/// Takes what is picked of the building the stage is inside of out of it, as one step named for
/// it: whether something of it was picked. The building itself never goes with it.
pub(super) fn picked(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot) -> bool {
    let Some(inside) = frame.inside(editor) else {
        return false;
    };
    let Some(picked) = editor.views.area.view(view_key).picked_inside() else {
        return false;
    };
    if frame.selected_in_order(editor) != [inside.building.clone()] {
        return false;
    }
    let (building, frame) = (frame.held(&inside.building), frame.clone());
    let view_key = view_key.to_owned();
    editor.once_placed_as_it_was(building, move |editor, node| {
        let mut refused = None;
        let taken = nodes::change_scene(editor, &frame.bundle, |scene| {
            let module = scene.module_mut(&node)?;
            let AreaModule::Building(building) = &mut *module else {
                return None;
            };
            let taken = match picked {
                PickedInside::Fitting(fitting) => {
                    take_fitting(building, inside.storey, fitting.places(), &frame)
                }
                PickedInside::Room(room) => building
                    .remove_room(inside.storey.index(), room.place())
                    .map(|()| "A room".to_owned()),
            };
            match taken {
                Ok(what) => Some(format!("{what} of {} deleted", frame.label(module))),
                Err(why) => {
                    refused = Some(why);
                    None
                }
            }
        });
        if let Some(why) = refused {
            editor.warn(why);
        }
        if taken {
            // With the building still selected, the key pressed once more would take all of it.
            editor.unselect_parts();
            editor.views.area.view_mut(&view_key).pick_inside(None);
        }
    });
    true
}

/// Takes the top storey off the building at `node`: where all that stood on it is written, which
/// goes with it. None where no building is written there.
pub(super) fn top_storey(
    scene: &mut SceneEdit,
    reader: &FolderReader,
    node: &str,
) -> Option<Result<Vec<String>, String>> {
    let AreaModule::Building(building) = scene.module_mut(node)? else {
        return None;
    };
    let stood = building.clone();
    let top = building.storeys.len().saturating_sub(1);
    if let Err(why) = building.remove_storey(top) {
        return Some(Err(why));
    }
    Some(Ok(standing_on(scene.nodes(), reader, &stood, top)))
}

fn take_fitting(
    building: &mut Building,
    storey: Storey,
    fitting: Fitting,
    frame: &AreaSnapshot,
) -> Result<String, String> {
    let gone = || "It is no longer there".to_owned();
    let held = (building.storeys.get_mut(storey.index())).ok_or_else(gone)?;
    match fitting {
        Fitting::Opening(at) if at < held.openings.len() => {
            let prop = held.openings.remove(at).prop;
            Ok(prop
                .and_then(|prop| frame.reader.path_of(prop))
                .map_or_else(
                    || "The building's door".to_owned(),
                    |prop| frame.called(prop),
                ))
        }
        Fitting::Stairs(at) if at < held.stairs.len() => {
            held.stairs.remove(at);
            Ok("The stairs".to_owned())
        }
        Fitting::Partition(at) if at < held.partitions.len() => {
            held.partitions.remove(at);
            Ok("A partition wall".to_owned())
        }
        _ => Err(gone()),
    }
}

/// Where the modules of `scene` are written that stand on the `top`th storey of `building`: a copy
/// of a saved group does once anything it brings does.
fn standing_on(
    scene: &[SceneNode],
    reader: &FolderReader,
    building: &Building,
    top: usize,
) -> Vec<String> {
    let Some(storey) = u8::try_from(top).ok().map(Storey) else {
        return Vec::new();
    };
    let rooms = enclose::outlines(building, storey);
    let within = |at: Pos<Meters>| {
        rooms
            .iter()
            .any(|room| inside_outline(room, at) || lay::from_edge(room, at) <= ON_ITS_EDGE.0)
    };
    let stands = |module: &AreaModule| match module {
        AreaModule::Thing(thing) => thing.storey == storey && within(thing.at),
        AreaModule::Life(life) => life.storey == storey && life.anchor().is_some_and(within),
        AreaModule::Floor(floor) => {
            floor.storey == storey && floor.outline.iter().copied().all(within)
        }
        AreaModule::Way(way) => {
            let ends = [way.points.first(), way.points.last()];
            (ends.into_iter().zip(way.storeys))
                .any(|(end, on)| on == storey && end.is_some_and(|end| within(*end)))
        }
        _ => false,
    };
    let mut found = Vec::new();
    nodes::walk(scene, &mut |pointer, node| {
        let SceneNode::Module(module) = node else {
            return;
        };
        let stands = match module.as_ref() {
            AreaModule::Group(copy) => placement::brought(reader, copy).iter().any(stands),
            module => stands(module),
        };
        if stands {
            found.push(pointer.to_owned());
        }
    });
    found
}

/// How far off the outline of a room what is drawn along its walls lies at the most.
const ON_ITS_EDGE: Meters = Meters(0.01);
