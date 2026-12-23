use std::collections::HashSet;

use super::{AreaSnapshot, draw, nodes, shapes};
use crate::app::Editor;
use crate::project::IdPaths;
use crate::rows;
use crate::tabs::file_title;
use engine::core::content::{ContentScope, Over};
use engine::core::geometry::corners;
use engine::core::math::Pos;
use engine::core::script::{PlaceValue, ScriptModule, VarValue};
use engine::core::units::{Degrees, MeterPos, Meters, Storey};
use engine::systems::area::Place;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{self, AreaDef, AreaModule, AreaPlace, Thing};
use engine::systems::interact::ThingUse;

/// Every place `scripts` lead to, by the path of its area and its ground.
pub(crate) fn warp_destinations(
    scripts: &[ScriptModule],
    paths: &impl IdPaths,
) -> Vec<(String, Pos<Meters>)> {
    scripts
        .iter()
        .flat_map(|script| script.values.values())
        .filter_map(|value| match value {
            VarValue::Place(place) => {
                let place = crate::views::script::nodes::place_of(place);
                Some((paths.path_of(place.area)?.to_owned(), place.at))
            }
            _ => None,
        })
        .collect()
}

/// Points every place `scripts` name at `to`, so a copy of a warp leads there instead.
fn redirect_places(scripts: &mut [ScriptModule], to: Place) {
    for value in scripts
        .iter_mut()
        .flat_map(|script| script.values.values_mut())
    {
        if let VarValue::Place(place) = value {
            *place = PlaceValue::new(to);
        }
    }
}

/// Adds a spot, or a place where the warp is one, to the area the warp at `node` leads to, on the
/// nearest walkable cell beside its arrival, with the warp's scripts pointed back here, so the
/// player can come back.
pub(crate) fn return_door(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    let area_key = &frame.bundle;
    let Some(warp) = frame.module(node) else {
        return;
    };
    let scripts = warp.scripts().map_or(&[][..], Vec::as_slice);
    let Some((target_area, target_at)) = warp_destinations(scripts, frame.reader.as_ref())
        .into_iter()
        .next()
    else {
        editor.warn("It has no warp to return from");
        return;
    };
    let Some(content) = editor.project.as_ref().and_then(|p| p.content.clone()) else {
        return;
    };
    let Some(here_id) = content.by_path::<AreaDef>(area_key) else {
        return;
    };
    let Some(there_id) = content.by_path::<AreaDef>(&target_area) else {
        return;
    };
    let here = area::load(&content, here_id);
    let there = area::load(&content, there_id);
    let door_bounds = match warp {
        AreaModule::Thing(thing) => (thing.prop)
            .and_then(|prop| draw::loaded(&content, &frame.reader, prop))
            .and_then(|prop| prop.footprint.bounds(thing.at, thing.turn, thing.scale))
            .unwrap_or_else(|| shapes::cell_rect(thing.at)),
        _ => match frame.module_bounds(node) {
            Some(bounds) => bounds,
            None => return,
        },
    };
    let back_to = here
        .walk()
        .nearest_where(door_bounds.center(), here.bodies.spacing(), |at| {
            !door_bounds.contains(at)
        });
    let Some(back_to) = back_to else {
        editor.warn("No walkable cell outside the door to come back to");
        return;
    };
    let Some(beside_arrival) =
        there
            .walk()
            .nearest_where(target_at, there.bodies.spacing(), |at| {
                at.distance(target_at) >= there.bodies.spacing()
            })
    else {
        editor.warn("The destination has no walkable cell beside the arrival for a door back");
        return;
    };
    let mut names = object_names(area::placed(&content, there_id));
    let Some(here_in_files) = frame.reader.id_of::<AreaDef>(area_key) else {
        return;
    };
    let name = rows::free_name(&format!("{}_back", warp.name().unwrap_or("door")), &names);
    names.insert(name.clone());
    let mut scripts = scripts.to_vec();
    redirect_places(&mut scripts, Place::ground(here_in_files, back_to));
    let door = SceneNode::module(match warp {
        AreaModule::Place(_) => AreaModule::Place(AreaPlace {
            name: Some(name),
            outlines: vec![corners(shapes::cell_rect(beside_arrival)).to_vec()],
            scripts,
            ..AreaPlace::default()
        }),
        _ => AreaModule::Thing(Thing {
            name: Some(name),
            prop: None,
            at: beside_arrival,
            turn: Degrees(0.0),
            scale: 1.0,
            storey: Storey::GROUND,
            lift: Meters(0.0),
            light: None,
            when: None,
            used: Some(Over::whole(
                &ContentScope::of(&content),
                &ThingUse::default(),
            )),
            scripts,
        }),
    });
    let applied = nodes::change_scene(editor, &target_area, |scene| {
        nodes::SceneTree::new(scene).append("", vec![door]);
        Some(format!(
            "Return door from {} to {}",
            file_title(&target_area),
            file_title(area_key)
        ))
    });
    if applied {
        editor.tell(format!(
            "Added a door back in {target_area} at {:.1}, {:.1}",
            beside_arrival.x, beside_arrival.y
        ));
    }
}

/// The names the objects of `placed` go by.
pub(crate) fn object_names(placed: &[area::group::Flattened]) -> HashSet<String> {
    area::objects(placed)
        .filter_map(|(_, object)| object.name.clone())
        .collect()
}
