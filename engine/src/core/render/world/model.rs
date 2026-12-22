//! A model as the world draws it: the pieces its glTF holds, each mesh placed by its node's
//! transform, and their vertices joined by the material they are drawn in.

use std::sync::Arc;

use bevy::gltf::{Gltf, GltfMaterial, GltfMesh, GltfNode};
use bevy::mesh::VertexAttributeValues;
use bevy::platform::collections::hash_map::Entry;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;

/// A piece of a model: its mesh, placed by its node's transform, the material the model draws
/// it with, and whether it is of the leaf of a door the model holds.
pub struct Piece {
    pub mesh: Arc<Mesh>,
    pub transform: Transform,
    pub material: Option<Handle<GltfMaterial>>,
    pub leaf: bool,
}

/// The vertices of `pieces` joined into one piece for each material they are drawn in, a door's
/// leaf apart from the rest of the model.
pub fn by_material(pieces: &[Piece]) -> Vec<DrawnIn> {
    let placed: Vec<(&Piece, PieceVertices)> = pieces
        .iter()
        .filter_map(|piece| Some((piece, piece_vertices(piece)?)))
        .collect();
    let mut drawn_in: Vec<(Option<Handle<GltfMaterial>>, bool)> = Vec::new();
    for (piece, _) in &placed {
        let kind = (piece.material.clone(), piece.leaf);
        if !drawn_in.contains(&kind) {
            drawn_in.push(kind);
        }
    }
    drawn_in
        .into_iter()
        .map(|(material, leaf)| {
            let drawn: Vec<&PieceVertices> = placed
                .iter()
                .filter(|(piece, _)| piece.material == material && piece.leaf == leaf)
                .map(|(_, vertices)| vertices)
                .collect();
            DrawnIn {
                material,
                leaf,
                vertices: joined(&drawn),
            }
        })
        .collect()
}

/// The vertices of a model's pieces drawn in one of its materials, of a door's leaf or not.
pub struct DrawnIn {
    pub material: Option<Handle<GltfMaterial>>,
    pub leaf: bool,
    pub vertices: PieceVertices,
}

/// The pieces' vertices as one piece's.
fn joined(pieces: &[&PieceVertices]) -> PieceVertices {
    let mut joined = PieceVertices {
        positions: Vec::new(),
        normals: Vec::new(),
        uvs: Vec::new(),
        uvs_b: Some(Vec::new()),
        colors: Some(Vec::new()),
        indices: Vec::new(),
    };
    for piece in pieces {
        let base = joined.positions.len() as u32;
        joined.positions.extend(&piece.positions);
        joined.normals.extend(&piece.normals);
        joined.uvs.extend(&piece.uvs);
        if let Some(uvs_b) = joined.uvs_b.as_mut() {
            match &piece.uvs_b {
                Some(piece_uvs) => uvs_b.extend(piece_uvs),
                None => uvs_b.extend(std::iter::repeat_n([0.0; 2], piece.positions.len())),
            }
        }
        if let Some(colors) = joined.colors.as_mut() {
            match &piece.colors {
                Some(piece_colors) => colors.extend(piece_colors),
                None => colors.extend(std::iter::repeat_n([1.0; 4], piece.positions.len())),
            }
        }
        joined
            .indices
            .extend(piece.indices.iter().map(|index| base + index));
    }
    joined
}

/// A piece's vertices in the model's own space, with the second texture coordinates and the
/// colours it carries if any.
pub struct PieceVertices {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<[f32; 2]>,
    pub uvs_b: Option<Vec<[f32; 2]>>,
    pub colors: Option<Vec<[f32; 4]>>,
    pub indices: Vec<u32>,
}

/// The model's meshes as pieces, each placed by its node's transform down from the roots, those
/// of the node named `leaf` and under it the leaf of a door, once every mesh has loaded. The
/// meshes are taken out of `meshes` rather than copied, as nothing but the model's pieces reads
/// them: a mesh several nodes place is shared between their pieces.
pub fn pieces_of(
    gltf: &Gltf,
    nodes: &Assets<GltfNode>,
    gltf_meshes: &Assets<GltfMesh>,
    meshes: &mut Assets<Mesh>,
    leaf: Option<&str>,
) -> Option<Vec<Piece>> {
    let children: HashSet<AssetId<GltfNode>> = gltf
        .nodes
        .iter()
        .filter_map(|node| nodes.get(node))
        .flat_map(|node| node.children.iter().map(Handle::id))
        .collect();
    let mut placed = Vec::new();
    let mut pending: Vec<(Handle<GltfNode>, Transform, bool)> = gltf
        .nodes
        .iter()
        .filter(|node| !children.contains(&node.id()))
        .map(|node| (node.clone(), Transform::IDENTITY, false))
        .collect();
    while let Some((handle, parent, under_leaf)) = pending.pop() {
        let node = nodes.get(&handle)?;
        let transform = parent * node.transform;
        let of_leaf = under_leaf || leaf == Some(node.name.as_str());
        if let Some(mesh) = &node.mesh {
            for primitive in &gltf_meshes.get(mesh)?.primitives {
                meshes.get(&primitive.mesh)?;
                placed.push((
                    primitive.mesh.id(),
                    transform,
                    primitive.material.clone(),
                    of_leaf,
                ));
            }
        }
        pending.extend(
            node.children
                .iter()
                .map(|child| (child.clone(), transform, of_leaf)),
        );
    }
    let mut taken: HashMap<AssetId<Mesh>, Arc<Mesh>> = HashMap::new();
    let pieces = placed
        .into_iter()
        .filter_map(|(mesh, transform, material, leaf)| {
            let mesh = match taken.entry(mesh) {
                Entry::Occupied(shared) => shared.get().clone(),
                Entry::Vacant(free) => free.insert(Arc::new(meshes.remove(mesh)?)).clone(),
            };
            Some(Piece {
                mesh,
                transform,
                material,
                leaf,
            })
        })
        .collect();
    Some(pieces)
}

fn piece_vertices(piece: &Piece) -> Option<PieceVertices> {
    let positions: Vec<Vec3> = piece
        .mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)?
        .as_float3()?
        .iter()
        .map(|position| piece.transform.transform_point(Vec3::from_array(*position)))
        .collect();
    let normals: Vec<Vec3> = match piece.mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        Some(normals) => normals
            .as_float3()?
            .iter()
            .map(|normal| piece.transform.rotation * Vec3::from_array(*normal))
            .collect(),
        None => vec![Vec3::Y; positions.len()],
    };
    let uvs: Vec<[f32; 2]> = match piece.mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(uvs)) => uvs.clone(),
        _ => vec![[0.0, 0.0]; positions.len()],
    };
    let uvs_b = match piece.mesh.attribute(Mesh::ATTRIBUTE_UV_1) {
        Some(VertexAttributeValues::Float32x2(uvs)) => Some(uvs.clone()),
        _ => None,
    };
    let colors = match piece.mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(colors)) => Some(colors.clone()),
        _ => None,
    };
    let indices: Vec<u32> = match piece.mesh.indices() {
        Some(indices) => indices.iter().map(|index| index as u32).collect(),
        None => (0..positions.len() as u32).collect(),
    };
    Some(PieceVertices {
        positions,
        normals,
        uvs,
        uvs_b,
        colors,
        indices,
    })
}
