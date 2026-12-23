//! Taking a model into the game: what every model of it holds is worked out for one that comes from
//! elsewhere, its pictures become files the models beside it share, and one with a mesh and no
//! joints becomes a prop.

use bevy::color::Color;
use engine::core::content::files::{default_file, part_file};
use engine::core::content::{ContentFile, FileHash, gltf, media, name_of, parent_of};
use engine::core::math::{Pos, Rgb};
use engine::core::units::Meters;
use engine::systems::area::material::{MaterialDef, MaterialId};
use engine::systems::area::prop::{Footprint, MAX_PROP_TRIANGLES, PropDef, PropLight};

use super::model::Model;
use crate::project::{ContentEdit, FileBytes, Project, ProjectFiles};
use crate::rows;

/// The folder beside models their pictures lie in.
const PICTURES: &str = "textures";

/// A model as the game keeps it, with the pictures it brings that the game doesn't have yet.
pub(crate) struct TakenIn {
    pub glb: Vec<u8>,
    pub pictures: Vec<(String, Vec<u8>)>,
}

/// `model` as the game keeps it at `path`, or why it can't be.
pub(crate) fn taken_in(
    files: &ProjectFiles,
    path: &str,
    mut model: Model,
) -> Result<TakenIn, String> {
    model.make_points_joints();
    model.add_tangents();
    let held = gltf::externalize(&model.write(), PICTURES)?;
    let mut renamed: Vec<(String, String)> = Vec::new();
    let mut pictures: Vec<(String, Vec<u8>)> = Vec::new();
    for (uri, bytes) in held.images {
        let own = media::path_from(path, &uri).ok_or("a picture of it has no name")?;
        let there = match equal_picture(files, &bytes) {
            Some(there) => there,
            None => {
                let there = free_picture(files, &pictures, &own);
                pictures.push((there.clone(), bytes));
                there
            }
        };
        renamed.push((uri, media::uri_from(path, &there)));
    }
    let named = |uri: &str| {
        let renamed = renamed.iter().find(|(was, _)| was == uri);
        renamed.map(|(_, now)| now.clone())
    };
    let glb = gltf::with_images_renamed(&held.glb, named).unwrap_or(held.glb);
    Ok(TakenIn {
        glb: gltf::sign(&glb).ok_or("it doesn't write as a glTF binary")?,
        pictures,
    })
}

impl TakenIn {
    /// Has `edit` write the model at `path` and the pictures it brings.
    pub fn write(self, edit: &mut ContentEdit, path: &str) {
        edit.write(path, FileBytes::from(self.glb));
        for (picture, bytes) in self.pictures {
            edit.write(picture, FileBytes::from(bytes));
        }
    }
}

/// Why `model` can't be a prop: it moves by joints, shows nothing, or is far too heavy.
pub(crate) fn not_a_prop(model: &Model) -> Option<String> {
    if model.has_joints() {
        return Some("it moves by joints, as a body does".to_owned());
    }
    match model.faces().len() {
        0 => Some("it has no mesh".to_owned()),
        many if many > MAX_PROP_TRIANGLES => Some(format!(
            "it draws {many} triangles; a prop has at most {MAX_PROP_TRIANGLES}"
        )),
        _ => None,
    }
}

/// Has `edit` make the prop at `path` of `model`: with an outline round its base for somebody
/// `tall`, the light of the lamp it holds, and the game's own materials where they go by the names
/// of the model's.
pub(crate) fn make_prop(
    edit: &mut ContentEdit,
    project: &Project,
    path: &str,
    mut model: Model,
    tall: Option<Meters>,
) -> Result<(), String> {
    let default = (project.files.json(&default_file(PropDef::TABLE)))
        .ok_or("the game has no default prop")?;
    let mut prop: PropDef = project.reader().from_json(&default)?;
    for name in model.materials() {
        let Some((id, pictured)) = proposed(project, &model, &name) else {
            continue;
        };
        if pictured {
            model.project_pictures(&name);
        }
        prop.materials.insert(name, id);
    }
    if let Some(lamp) = model.lamp() {
        let [red, green, blue] = lamp.color;
        let at = Pos::new(f64::from(lamp.at.x), f64::from(lamp.at.z));
        prop.light = Some(PropLight::starting(
            Rgb::nearest(Color::linear_rgb(red, green, blue)),
            at,
            Meters(f64::from(lamp.at.y)),
        ));
    }
    let there = part_file(path, ".glb");
    let taken = taken_in(&project.files, &there, model)?;
    let triangles = gltf::triangles(&taken.glb)?;
    if let Some(footprint) = tall.and_then(|tall| Footprint::fitted(&triangles, tall)) {
        prop.footprint = footprint;
    }
    edit.write_content(project, path, &prop)?;
    taken.write(edit, &there);
    Ok(())
}

/// The material of the game that goes by the name of the model's material `name`, when the model
/// can be drawn in it, and whether it lays a picture.
fn proposed(project: &Project, model: &Model, name: &str) -> Option<(MaterialId, bool)> {
    let index = project.files.index();
    let path = (index.paths_of(MaterialDef::TABLE))
        .find(|path| name_of(path).eq_ignore_ascii_case(name))?;
    let material = project.read::<MaterialDef>(path).ok()?;
    if material.wear.is_some() && !model.has_second_spots(name) {
        return None;
    }
    let id = project.reader().id_of::<MaterialDef>(path)?;
    Some((id, material.picture.is_some()))
}

/// The picture of the game that holds the same as `bytes`.
fn equal_picture(files: &ProjectFiles, bytes: &[u8]) -> Option<String> {
    let hash = FileHash::of(bytes).hash;
    let mut pictures = files.paths().filter(|path| path.ends_with(".png"));
    let equal = pictures.find(|path| files.hash_of(path).as_deref() == Some(&hash));
    equal.cloned()
}

/// `path`, or the next free name beside it, where neither the game nor `taken` has a file.
fn free_picture(files: &ProjectFiles, taken: &[(String, Vec<u8>)], path: &str) -> String {
    let free = |path: &str| !files.contains(path) && taken.iter().all(|(held, _)| held != path);
    let stem = path.strip_suffix(".png").unwrap_or(path);
    std::iter::once(path.to_owned())
        .chain((2..).map(|number| format!("{stem}_{number}.png")))
        .find(|path| free(path))
        .expect("a free number")
}

/// Where a model picked as the file `picked` becomes a prop: beside where the file would lie, under
/// a name a file of the game can have.
pub(crate) fn prop_path(picked: &str) -> String {
    let folder = parent_of(picked);
    let file = picked.rsplit('/').next().unwrap_or(picked);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let name = match rows::name_from(stem) {
        name if name.is_empty() => PropDef::TABLE.to_owned(),
        name => name,
    };
    rows::content_file_path(folder, &name, PropDef::TABLE)
}
