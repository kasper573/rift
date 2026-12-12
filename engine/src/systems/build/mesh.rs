//! What the engine builds as the GPU draws it: a mesh for each material it is drawn in, and the
//! flat faces, boxes and strips every kind is put together from.

use bevy::math::{Vec2, Vec3};
use geo::{Coord, LineString, Polygon, TriangulateEarcut};

use crate::core::render::world::gpu::arena::ModelVertex;
use crate::systems::area::prop_material::PropMaterialId;

/// A piece of a building as it is drawn: a part for each material, in the piece's own space,
/// east, up and south of where the building stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuiltModel {
    pub parts: Vec<BuiltPart>,
}

/// What a built piece draws in one material.
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltPart {
    pub material: PropMaterialId,
    pub vertices: Vec<ModelVertex>,
    pub indices: Vec<u32>,
}

impl BuiltModel {
    /// The box the model fills, none for a model of nothing.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.parts
            .iter()
            .flat_map(|part| &part.vertices)
            .map(|vertex| Vec3::from_array(vertex.position))
            .fold(None, |bounds, at| match bounds {
                None => Some((at, at)),
                Some((low, high)) => Some((low.min(at), high.max(at))),
            })
    }

    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|part| part.indices.len() / 3).sum()
    }
}

/// A flat stretch of what is built: where its corner lies, and the ways along it and up it. It
/// faces out toward whoever sees `right` to their right and `up` upward.
#[derive(Clone, Copy, Debug)]
pub(super) struct Face {
    pub origin: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Face {
    pub fn normal(&self) -> Vec3 {
        self.right.cross(self.up).normalize_or_zero()
    }

    pub fn at(&self, on: Vec2) -> Vec3 {
        self.origin + self.right * on.x + self.up * on.y
    }

    /// The face moved `by` out along the way it faces.
    pub fn out(&self, by: f32) -> Face {
        Face {
            origin: self.origin + self.normal() * by,
            ..*self
        }
    }

    /// The same stretch seen from behind: its far end the corner, facing the other way.
    pub fn behind(&self, width: f32) -> Face {
        Face {
            origin: self.origin + self.right * width,
            right: -self.right,
            up: self.up,
        }
    }
}

/// How a material's picture is laid over a face: repeating every `tile`, from `shift` along and
/// up the face, so faces that meet carry it on from one to the next. Its wear is laid once over
/// the `span` from the `foot` of whatever the face is a part of, a wall's whole height or a
/// slope's whole length.
#[derive(Clone, Copy, Debug)]
pub(super) struct Lay {
    pub tile: f32,
    pub shift: Vec2,
    pub foot: f32,
    pub span: f32,
}

impl Lay {
    pub fn tiled(tile: f32) -> Lay {
        Lay {
            tile,
            shift: Vec2::ZERO,
            foot: 0.0,
            span: 1.0,
        }
    }

    pub fn uv(&self, on: Vec2) -> [f32; 2] {
        [
            (on.x + self.shift.x) / self.tile,
            -(on.y + self.shift.y) / self.tile,
        ]
    }

    pub fn uv_b(&self, on: Vec2) -> [f32; 2] {
        let span = self.span.max(f32::EPSILON);
        [(on.x + self.shift.x) / span, (on.y - self.foot) / span]
    }
}

/// A model being built, part by part.
#[derive(Default)]
pub(super) struct Mesher {
    model: BuiltModel,
}

impl Mesher {
    pub fn finish(self) -> BuiltModel {
        self.model
    }

    fn part(&mut self, material: PropMaterialId) -> &mut BuiltPart {
        let at = match self
            .model
            .parts
            .iter()
            .position(|part| part.material == material)
        {
            Some(at) => at,
            None => {
                self.model.parts.push(BuiltPart {
                    material,
                    vertices: Vec::new(),
                    indices: Vec::new(),
                });
                self.model.parts.len() - 1
            }
        };
        &mut self.model.parts[at]
    }

    /// The stretch of `face` within `outline`, less `holes`, each going round its corners.
    pub fn polygon(
        &mut self,
        material: PropMaterialId,
        face: &Face,
        outline: &[Vec2],
        holes: &[Vec<Vec2>],
        lay: &Lay,
    ) {
        if outline.len() < 3 {
            return;
        }
        let ring = |corners: &[Vec2]| {
            LineString::from(
                corners
                    .iter()
                    .map(|corner| Coord {
                        x: f64::from(corner.x),
                        y: f64::from(corner.y),
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let laid = Polygon::new(ring(outline), holes.iter().map(|hole| ring(hole)).collect())
            .earcut_triangles_raw();
        let normal = face.normal().to_array();
        let part = self.part(material);
        let first = part.vertices.len() as u32;
        let corners: Vec<Vec2> = laid
            .vertices
            .iter()
            .map(|corner| Vec2::new(corner[0] as f32, corner[1] as f32))
            .collect();
        part.vertices
            .extend(corners.iter().map(|corner| ModelVertex {
                position: face.at(*corner).to_array(),
                normal,
                uv: lay.uv(*corner),
                uv_b: lay.uv_b(*corner),
                color: [1.0; 4],
            }));
        for triangle in laid.triangle_indices.as_chunks::<3>().0 {
            let [a, b, c] = *triangle;
            let turn = (corners[b] - corners[a]).perp_dot(corners[c] - corners[a]);
            if turn.abs() <= f32::EPSILON {
                continue;
            }
            // Corners going round to the left, seen from where the face looks, face that way.
            let around = if turn > 0.0 { [a, b, c] } else { [a, c, b] };
            part.indices
                .extend(around.map(|corner| first + corner as u32));
        }
    }

    /// The stretch of `face` from `low` to `high` along and up it.
    pub fn rect(
        &mut self,
        material: PropMaterialId,
        face: &Face,
        low: Vec2,
        high: Vec2,
        lay: &Lay,
    ) {
        if high.x - low.x <= 0.0 || high.y - low.y <= 0.0 {
            return;
        }
        let corners = [
            low,
            Vec2::new(high.x, low.y),
            high,
            Vec2::new(low.x, high.y),
        ];
        let normal = face.normal().to_array();
        let part = self.part(material);
        let first = part.vertices.len() as u32;
        part.vertices.extend(corners.map(|corner| ModelVertex {
            position: face.at(corner).to_array(),
            normal,
            uv: lay.uv(corner),
            uv_b: lay.uv_b(corner),
            color: [1.0; 4],
        }));
        part.indices
            .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    }

    /// Four corners going round to the left as seen from outside, each as given.
    pub fn quad(&mut self, material: PropMaterialId, corners: [ModelVertex; 4]) {
        let part = self.part(material);
        let first = part.vertices.len() as u32;
        part.vertices.extend(corners);
        part.indices
            .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    }

    /// Three corners going round to the left as seen from outside, each as given.
    pub fn triangle(&mut self, material: PropMaterialId, corners: [ModelVertex; 3]) {
        let part = self.part(material);
        let first = part.vertices.len() as u32;
        part.vertices.extend(corners);
        part.indices.extend([first, first + 1, first + 2]);
    }

    /// A beam lying on `face` from `from` to `to`, `across` wide, standing `proud` of the face
    /// and sunk `sunk` into it, the picture running along it and repeating every `tile`.
    pub fn beam(
        &mut self,
        material: PropMaterialId,
        face: &Face,
        (from, to): (Vec2, Vec2),
        (across, proud, sunk): (f32, f32, f32),
        tile: f32,
    ) {
        let along = to - from;
        let length = along.length();
        if length <= f32::EPSILON || across <= 0.0 {
            return;
        }
        let way = along / length;
        let side = way.perp() * (across / 2.0);
        // The beam's own stretch of the face: along it, and across it.
        let top = Face {
            origin: face.at(from - side) + face.normal() * proud,
            right: (face.right * way.x + face.up * way.y).normalize_or_zero(),
            up: (face.right * way.perp().x + face.up * way.perp().y).normalize_or_zero(),
        };
        let deep = proud + sunk;
        let lay = Lay::tiled(tile);
        self.rect(material, &top, Vec2::ZERO, Vec2::new(length, across), &lay);
        let normal = top.normal();
        // Its two long sides, then its two ends.
        let sides = [
            Face {
                origin: top.origin - normal * deep,
                right: top.right,
                up: normal,
            },
            Face {
                origin: top.origin + top.up * across + top.right * length - normal * deep,
                right: -top.right,
                up: normal,
            },
        ];
        for side in &sides {
            self.rect(material, side, Vec2::ZERO, Vec2::new(length, deep), &lay);
        }
        let ends = [
            Face {
                origin: top.origin + top.up * across - normal * deep,
                right: -top.up,
                up: normal,
            },
            Face {
                origin: top.origin + top.right * length - normal * deep,
                right: top.up,
                up: normal,
            },
        ];
        for end in &ends {
            self.rect(material, end, Vec2::ZERO, Vec2::new(across, deep), &lay);
        }
    }
}

/// A corner of something built at `position`, facing `normal`.
pub(super) fn vertex(position: Vec3, normal: Vec3, uv: [f32; 2], uv_b: [f32; 2]) -> ModelVertex {
    ModelVertex {
        position: position.to_array(),
        normal: normal.to_array(),
        uv,
        uv_b,
        color: [1.0; 4],
    }
}
