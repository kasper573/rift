//! What each shape of a model draws, read apart from how its file lays it out.

use std::collections::{BTreeMap, BTreeSet};

use bevy::math::Vec3;
use gltf::json::mesh::Semantic;
use gltf::json::validation::Checked;

use super::{Model, StoodFace};

/// Every triangle drawn of the meshes of one name.
#[derive(Clone, Debug, Default)]
pub struct DrawnShape {
    pub faces: Vec<DrawnFace>,
    /// The names of the materials it is drawn in.
    pub materials: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrawnFace {
    pub corners: [Vec3; 3],
    pub glows: bool,
    /// What the file says of each corner beside where it stands.
    pub said: [CornerSaid; 3],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CornerSaid {
    /// The way it faces.
    pub normal: Option<[f32; 3]>,
    /// Where it lies on the picture laid by the first set of coordinates, and by the second.
    pub spots: [Option<[f32; 2]>; 2],
    pub color: [u16; 3],
    /// The joints it hangs on, by name, and how much on each.
    pub hangs: BTreeMap<String, f32>,
}

impl Model {
    /// Every shape as the model stands, by the name of its mesh.
    pub fn drawn(&self) -> BTreeMap<String, DrawnShape> {
        let names = self.meshes();
        let mut drawn: BTreeMap<String, DrawnShape> = BTreeMap::new();
        let mut said: BTreeMap<(usize, usize), Vec<[CornerSaid; 3]>> = BTreeMap::new();
        for StoodFace {
            face,
            corners,
            glows,
        } in self.faces()
        {
            let of = (face.mesh, face.primitive);
            let said = said.entry(of).or_insert_with(|| self.said(of));
            let shape = drawn.entry(names[face.mesh].clone()).or_default();
            shape.faces.push(DrawnFace {
                corners,
                glows,
                said: said.get(face.triangle).cloned().unwrap_or_default(),
            });
        }
        let materials = self.materials();
        for (mesh, name) in self.root.meshes.iter().zip(&names) {
            let Some(shape) = drawn.get_mut(name) else {
                continue;
            };
            let named = mesh.primitives.iter().filter_map(|of| of.material);
            shape
                .materials
                .extend(named.filter_map(|material| materials.get(material.value()).cloned()));
        }
        drawn
    }

    /// What is said of the corners of each triangle of a primitive of a mesh.
    fn said(&self, (mesh, primitive): (usize, usize)) -> Vec<[CornerSaid; 3]> {
        let of = &self.root.meshes[mesh].primitives[primitive];
        let Some(shape) = self.shape(of) else {
            return Vec::new();
        };
        let count = shape.positions.len();
        let held = |semantic| of.attributes.get(&Checked::Valid(semantic)).copied();
        let normals = held(Semantic::Normals).and_then(|held| self.floats::<3>(held));
        let spots = [0, 1].map(|set| {
            let held = held(Semantic::TexCoords(set))?;
            self.floats::<2>(held)
        });
        let colors = self.colors(of, count);
        let hung = self.hung(of, count).unwrap_or_default();
        let skin = self.skin_of(mesh);
        let joints: Vec<String> = (skin.map(|skin| self.joints_of(skin)))
            .unwrap_or_default()
            .into_iter()
            .map(|joint| self.root.nodes[joint].name.clone().unwrap_or_default())
            .collect();
        let corner = |index: u32| {
            let at = index as usize;
            let [red, green, blue, _] = colors[at];
            let hangs = hung.get(at).into_iter().flat_map(|(on, by)| {
                let hangs = on.iter().zip(by).filter(|(_, by)| **by > 0.0);
                hangs.filter_map(|(on, by)| Some((joints.get(usize::from(*on))?.clone(), *by)))
            });
            CornerSaid {
                normal: normals.as_ref().and_then(|held| held.get(at).copied()),
                spots: spots
                    .each_ref()
                    .map(|set| set.as_ref().and_then(|held| held.get(at).copied())),
                color: [red, green, blue],
                hangs: hangs.collect(),
            }
        };
        let triangles = shape.indices.as_chunks::<3>().0.iter();
        triangles.map(|corners| corners.map(corner)).collect()
    }
}
