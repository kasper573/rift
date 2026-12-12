//! A shape cut out of a model as a mason cuts an opening through a wall: the model less a prism,
//! the prism's outline running straight through it, and the faces the cut leaves made of the
//! model's own surface, so what is cut out stays closed.

use std::collections::HashMap;
use std::ops::{Add, Mul};

use bevy::math::{DVec2, DVec3, Vec3};
use boolmesh::prelude::{Manifold, OpType, compute_boolean};
use geo::{
    Area, ConvexHull, Coord, LineString, MultiPoint, Point, Polygon, Simplify, TriangulateEarcut,
    unary_union,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::gltf::Triangle;
use crate::core::render::world::gpu::arena::ModelVertex;

/// An outline cut straight through a model: its corners, in the model's own space, lying in a
/// plane and going round it, and the way it runs through the model, both ways, as far as `deep`.
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub corners: Vec<DVec3>,
    pub through: DVec3,
    pub deep: f64,
}

/// Which axis of a model one passes along to go through it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CarveAxis {
    X,
    Z,
}

impl CarveAxis {
    pub fn way(self) -> DVec3 {
        match self {
            CarveAxis::X => DVec3::X,
            CarveAxis::Z => DVec3::Z,
        }
    }

    /// The axis across it, level with the ground.
    pub fn across(self) -> DVec3 {
        match self {
            CarveAxis::X => DVec3::Z,
            CarveAxis::Z => DVec3::X,
        }
    }
}

/// The outline of a model of `triangles` seen along `through`: its corners across and up the
/// model, going round it. A model seen as one piece is outlined by its outer edge, so a wall cut
/// to it meets the model everywhere, under eaves and round a waist; one seen in pieces, by the
/// smallest convex shape round them all. None for a model with no extent across it.
pub fn outline_of(triangles: &[Triangle], through: CarveAxis) -> Option<Vec<DVec2>> {
    let across = through.across();
    let seen: Vec<Polygon<f64>> = triangles
        .iter()
        .map(|triangle| {
            let corners: Vec<Coord<f64>> = triangle
                .corners
                .iter()
                .map(|corner| {
                    let corner = corner.as_dvec3();
                    Coord {
                        x: corner.dot(across),
                        y: corner.y,
                    }
                })
                .collect();
            Polygon::new(LineString::from(corners), Vec::new())
        })
        .filter(|seen| seen.unsigned_area() > f64::EPSILON)
        .collect();
    let pieces = unary_union(&seen);
    let outline = match pieces.0.as_slice() {
        [piece] => Polygon::new(piece.exterior().clone(), Vec::new()).simplify(OUTLINE_TOLERANCE),
        _ => seen
            .iter()
            .flat_map(|seen| seen.exterior().points())
            .collect::<MultiPoint<f64>>()
            .convex_hull(),
    };
    let mut corners: Vec<DVec2> = outline
        .exterior()
        .points()
        .map(|point: Point<f64>| DVec2::new(point.x(), point.y()))
        .collect();
    corners.pop();
    (corners.len() >= 3).then_some(corners)
}

/// How far an outline may stray from the model's edge, in the model's units: finer than a
/// mason's joint, coarse enough that a curved edge doesn't cut a wall into slivers.
const OUTLINE_TOLERANCE: f64 = 0.01;

/// The mesh of `vertices` and `indices` less every one of `openings`. A closed mesh is cut as a
/// solid: the faces the cut leaves are lit by their own way and take the mesh's own texture at
/// its own scale, and the colour most of it carries. A mesh that isn't closed has no inside to
/// face, so its faces are cut back to the openings' edges and no faces are made. None for an
/// opening whose corners don't go round a plane.
pub fn carve(
    vertices: &[ModelVertex],
    indices: &[u32],
    openings: &[Opening],
) -> Option<(Vec<ModelVertex>, Vec<u32>)> {
    let caps: Vec<Cap> = openings.iter().map(Cap::of).collect::<Option<_>>()?;
    Some(
        solid_cut(vertices, indices, openings, &caps)
            .unwrap_or_else(|| clipped(vertices, indices, openings, &caps)),
    )
}

/// The closed mesh of `vertices` and `indices` less the solid of every one of `openings`, or
/// None when the mesh isn't closed.
fn solid_cut(
    vertices: &[ModelVertex],
    indices: &[u32],
    openings: &[Opening],
    caps: &[Cap],
) -> Option<(Vec<ModelVertex>, Vec<u32>)> {
    let (positions, welded) = welded(vertices, indices);
    let values: Vec<Carried> = indices
        .iter()
        .map(|&index| Carried::of(&vertices[index as usize]))
        .collect();
    let mut carved = Manifold::new_with_values(&positions, &welded, &values).ok()?;
    for (opening, cap) in openings.iter().zip(caps) {
        let prism = prism(opening, cap)?;
        carved = compute_boolean(&carved, &prism, OpType::Subtract).ok()?;
    }
    let made = MadeFaces::of(vertices, indices);
    let mut out = Mesh::default();
    for (face, corners) in carved.hs.as_chunks::<3>().0.iter().enumerate() {
        let way = DVec3::from_array(carved.fns[face].to_array());
        for (corner, half) in corners.iter().enumerate() {
            let at = DVec3::from_array(carved.ps[half.tail].to_array());
            let value = &carved.vals[face * 3 + corner];
            out.corner(if value.made >= 0.5 {
                made.vertex(at, way)
            } else {
                value.vertex(at)
            });
        }
    }
    Some((out.vertices, out.indices))
}

/// The mesh of `vertices` and `indices` with every face cut back to what lies outside
/// `openings`.
fn clipped(
    vertices: &[ModelVertex],
    indices: &[u32],
    openings: &[Opening],
    caps: &[Cap],
) -> (Vec<ModelVertex>, Vec<u32>) {
    let solids: Vec<[Plane; 5]> = openings
        .iter()
        .zip(caps)
        .flat_map(|(opening, cap)| cap.solids(opening))
        .collect();
    let mut out = Mesh::default();
    for triangle in indices.as_chunks::<3>().0 {
        let mut kept: Vec<Vec<ModelVertex>> = vec![
            triangle
                .iter()
                .map(|&index| vertices[index as usize])
                .collect(),
        ];
        for solid in &solids {
            kept = kept
                .into_iter()
                .flat_map(|face| outside(face, solid))
                .collect();
        }
        for face in kept {
            for k in 1..face.len() - 1 {
                for corner in [&face[0], &face[k], &face[k + 1]] {
                    out.corner(*corner);
                }
            }
        }
    }
    (out.vertices, out.indices)
}

/// The pieces of the flat convex `face` lying outside the convex `solid`.
fn outside(face: Vec<ModelVertex>, solid: &[Plane; 5]) -> Vec<Vec<ModelVertex>> {
    let mut pieces = Vec::new();
    let mut within = face;
    for plane in solid {
        let beyond = plane.flipped().keep(&within);
        if spans(&beyond) {
            pieces.push(beyond);
        }
        within = plane.keep(&within);
        if within.len() < 3 {
            break;
        }
    }
    pieces
}

/// Whether `face` covers any ground at all.
fn spans(face: &[ModelVertex]) -> bool {
    let at = |corner: &ModelVertex| Vec3::from_array(corner.position).as_dvec3();
    face.len() >= 3
        && (1..face.len() - 1)
            .map(|k| {
                (at(&face[k]) - at(&face[0]))
                    .cross(at(&face[k + 1]) - at(&face[0]))
                    .length()
            })
            .sum::<f64>()
            > SLIVER
}

/// The area under which a piece of a face is too thin to keep, in square model units.
const SLIVER: f64 = 1e-10;

/// A plane, its inside where `way · at <= offset`.
#[derive(Clone, Copy, Debug)]
struct Plane {
    way: DVec3,
    offset: f64,
}

impl Plane {
    fn flipped(self) -> Plane {
        Plane {
            way: -self.way,
            offset: -self.offset,
        }
    }

    /// The part of the flat convex `face` on the plane's inside, each corner it makes where the
    /// plane crosses an edge carrying what that edge's ends carry, in between.
    fn keep(self, face: &[ModelVertex]) -> Vec<ModelVertex> {
        let beyond = |corner: &ModelVertex| {
            self.way.dot(Vec3::from_array(corner.position).as_dvec3()) - self.offset
        };
        let mut kept = Vec::with_capacity(face.len() + 1);
        for (k, corner) in face.iter().enumerate() {
            let next = &face[(k + 1) % face.len()];
            let (here, there) = (beyond(corner), beyond(next));
            if here <= 0.0 {
                kept.push(*corner);
            }
            if (here <= 0.0) != (there <= 0.0) {
                kept.push(between(corner, next, here / (here - there)));
            }
        }
        kept
    }
}

/// The corner `share` of the way from `a` to `b`, carrying what they carry in between.
fn between(a: &ModelVertex, b: &ModelVertex, share: f64) -> ModelVertex {
    let share = share as f32;
    let mix = |a: f32, b: f32| a + (b - a) * share;
    let normal = Vec3::from_array(std::array::from_fn(|k| mix(a.normal[k], b.normal[k])));
    ModelVertex {
        position: std::array::from_fn(|k| mix(a.position[k], b.position[k])),
        normal: normal.normalize_or(Vec3::from_array(a.normal)).to_array(),
        uv: std::array::from_fn(|k| mix(a.uv[k], b.uv[k])),
        uv_b: std::array::from_fn(|k| mix(a.uv_b[k], b.uv_b[k])),
        color: std::array::from_fn(|k| mix(a.color[k], b.color[k])),
    }
}

/// A mesh being gathered corner by corner, corners alike in everything kept once.
#[derive(Default)]
struct Mesh {
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
    seen: HashMap<[u32; 14], u32>,
}

impl Mesh {
    fn corner(&mut self, vertex: ModelVertex) {
        let vertices = &mut self.vertices;
        let index = *self.seen.entry(bits(&vertex)).or_insert_with(|| {
            vertices.push(vertex);
            vertices.len() as u32 - 1
        });
        self.indices.push(index);
    }
}

/// An opening's outline laid into triangles, each going round as the outline does, and which
/// way that is about the way the opening runs.
struct Cap {
    triangles: Vec<[usize; 3]>,
    forward: bool,
}

impl Cap {
    fn of(opening: &Opening) -> Option<Cap> {
        let count = opening.corners.len();
        if count < 3 {
            return None;
        }
        let up = opening.through.any_orthonormal_vector();
        let side = opening.through.cross(up);
        let flat: Vec<DVec2> = opening
            .corners
            .iter()
            .map(|corner| DVec2::new(corner.dot(up), corner.dot(side)))
            .collect();
        let round: f64 = (0..count)
            .map(|k| flat[k].perp_dot(flat[(k + 1) % count]))
            .sum();
        let outline = Polygon::new(
            LineString::from(
                flat.iter()
                    .map(|at| Coord { x: at.x, y: at.y })
                    .collect::<Vec<_>>(),
            ),
            Vec::new(),
        );
        let laid = outline.earcut_triangles_raw();
        let corner_of = |index: usize| {
            let at = DVec2::from_array(laid.vertices[index]);
            flat.iter().position(|corner| *corner == at)
        };
        let triangles = laid
            .triangle_indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| {
                let [a, mut b, mut c] = [
                    corner_of(triangle[0])?,
                    corner_of(triangle[1])?,
                    corner_of(triangle[2])?,
                ];
                if (flat[b] - flat[a]).perp_dot(flat[c] - flat[a]) * round < 0.0 {
                    std::mem::swap(&mut b, &mut c);
                }
                Some([a, b, c])
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Cap {
            triangles,
            forward: round > 0.0,
        })
    }

    /// The convex solids that together are `opening`'s: one for each of the cap's triangles,
    /// bounded by its three sides along the way the opening runs and by the opening's two ends.
    fn solids<'a>(&'a self, opening: &'a Opening) -> impl Iterator<Item = [Plane; 5]> + 'a {
        let through = opening.through;
        let middle = through.dot(opening.corners[0]);
        self.triangles.iter().map(move |triangle| {
            let side = |a: usize, b: usize, c: usize| {
                let (a, b, c) = (
                    opening.corners[triangle[a]],
                    opening.corners[triangle[b]],
                    opening.corners[triangle[c]],
                );
                let way = (b - a).cross(through);
                let way = if way.dot(c - a) > 0.0 { -way } else { way };
                Plane {
                    way,
                    offset: way.dot(a),
                }
            };
            [
                side(0, 1, 2),
                side(1, 2, 0),
                side(2, 0, 1),
                Plane {
                    way: through,
                    offset: middle + opening.deep,
                },
                Plane {
                    way: -through,
                    offset: opening.deep - middle,
                },
            ]
        })
    }
}

/// The prism of `opening` as a closed mesh, its faces marked as made by the cut.
fn prism(opening: &Opening, cap: &Cap) -> Option<Manifold<Carried>> {
    let count = opening.corners.len();
    let reach = opening.through * opening.deep;
    let mut positions = Vec::with_capacity(count * 6);
    for corner in &opening.corners {
        positions.extend((*corner - reach).to_array());
    }
    for corner in &opening.corners {
        positions.extend((*corner + reach).to_array());
    }
    let mut indices: Vec<usize> = Vec::new();
    let mut face = |a: usize, b: usize, c: usize| {
        if cap.forward {
            indices.extend([a, b, c]);
        } else {
            indices.extend([a, c, b]);
        }
    };
    for &[a, b, c] in &cap.triangles {
        face(a, c, b);
        face(count + a, count + b, count + c);
    }
    for k in 0..count {
        let next = (k + 1) % count;
        face(k, next, count + next);
        face(k, count + next, count + k);
    }
    let values = vec![Carried::MADE; indices.len()];
    Manifold::new_with_values(&positions, &indices, &values).ok()
}

/// The positions of `vertices` with those standing at one point joined, and `indices` into them.
fn welded(vertices: &[ModelVertex], indices: &[u32]) -> (Vec<f64>, Vec<usize>) {
    let mut points: HashMap<[i64; 3], usize> = HashMap::new();
    let mut positions = Vec::new();
    let welded = indices
        .iter()
        .map(|&index| {
            let at = Vec3::from_array(vertices[index as usize].position).as_dvec3();
            let key = (at * WELD).round().as_i64vec3().to_array();
            *points.entry(key).or_insert_with(|| {
                positions.extend(at.to_array());
                positions.len() / 3 - 1
            })
        })
        .collect();
    (positions, welded)
}

/// How many points to a metre joining vertices count as one, finer than any model's detail.
const WELD: f64 = 100_000.0;

/// What a corner of the mesh carries through the cut, and whether the cut made it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Carried {
    normal: DVec3,
    uv: DVec2,
    uv_b: DVec2,
    color: [f64; 4],
    made: f64,
}

impl Carried {
    const MADE: Carried = Carried {
        normal: DVec3::ZERO,
        uv: DVec2::ZERO,
        uv_b: DVec2::ZERO,
        color: [0.0; 4],
        made: 1.0,
    };

    fn of(vertex: &ModelVertex) -> Carried {
        Carried {
            normal: Vec3::from_array(vertex.normal).as_dvec3(),
            uv: DVec2::from_array(vertex.uv.map(f64::from)),
            uv_b: DVec2::from_array(vertex.uv_b.map(f64::from)),
            color: vertex.color.map(f64::from),
            made: 0.0,
        }
    }

    fn vertex(&self, at: DVec3) -> ModelVertex {
        ModelVertex {
            position: at.as_vec3().to_array(),
            normal: self.normal.normalize_or(DVec3::Y).as_vec3().to_array(),
            uv: self.uv.as_vec2().to_array(),
            uv_b: self.uv_b.as_vec2().to_array(),
            color: self.color.map(|channel| channel as f32),
        }
    }
}

impl Add for Carried {
    type Output = Carried;

    fn add(self, other: Carried) -> Carried {
        Carried {
            normal: self.normal + other.normal,
            uv: self.uv + other.uv,
            uv_b: self.uv_b + other.uv_b,
            color: std::array::from_fn(|channel| self.color[channel] + other.color[channel]),
            made: self.made + other.made,
        }
    }
}

impl Mul<f64> for Carried {
    type Output = Carried;

    fn mul(self, by: f64) -> Carried {
        Carried {
            normal: self.normal * by,
            uv: self.uv * by,
            uv_b: self.uv_b * by,
            color: self.color.map(|channel| channel * by),
            made: self.made * by,
        }
    }
}

/// How the faces a cut makes look: the mesh's texture at the scale it is laid on the mesh, in
/// texture units a metre, and the colour most of the mesh carries.
struct MadeFaces {
    scale: f64,
    color: [f32; 4],
}

impl MadeFaces {
    fn of(vertices: &[ModelVertex], indices: &[u32]) -> MadeFaces {
        let mut lengths = 0.0;
        let mut stretches = 0.0;
        for triangle in indices.as_chunks::<3>().0 {
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                let (a, b) = (
                    &vertices[triangle[a] as usize],
                    &vertices[triangle[b] as usize],
                );
                let length = Vec3::from_array(a.position).distance(Vec3::from_array(b.position));
                let stretch =
                    bevy::math::Vec2::from_array(a.uv).distance(bevy::math::Vec2::from_array(b.uv));
                lengths += f64::from(length);
                stretches += f64::from(stretch);
            }
        }
        let mut counts: HashMap<[u32; 4], usize> = HashMap::new();
        for vertex in vertices {
            *counts.entry(vertex.color.map(f32::to_bits)).or_default() += 1;
        }
        let color = counts
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map_or([1.0; 4], |(color, _)| color.map(f32::from_bits));
        MadeFaces {
            scale: if lengths > 0.0 {
                stretches / lengths
            } else {
                1.0
            },
            color,
        }
    }

    /// A corner at `at` of a face the cut made, facing `way`: its texture laid flat on the face,
    /// running up it where it stands and across it where it lies.
    fn vertex(&self, at: DVec3, way: DVec3) -> ModelVertex {
        let way = way.normalize_or(DVec3::Y);
        let up = if way.y.abs() < 0.9 {
            (DVec3::Y - way * way.y).normalize()
        } else {
            way.any_orthonormal_vector()
        };
        let across = way.cross(up);
        ModelVertex {
            position: at.as_vec3().to_array(),
            normal: way.as_vec3().to_array(),
            uv: [
                (at.dot(across) * self.scale) as f32,
                (-at.dot(up) * self.scale) as f32,
            ],
            uv_b: [0.0; 2],
            color: self.color,
        }
    }
}

fn bits(vertex: &ModelVertex) -> [u32; 14] {
    let mut out = [0; 14];
    let values = vertex
        .position
        .iter()
        .chain(&vertex.normal)
        .chain(&vertex.uv)
        .chain(&vertex.uv_b)
        .chain(&vertex.color);
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = value.to_bits();
    }
    out
}
