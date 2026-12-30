use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::sync::{LazyLock, Mutex, PoisonError};

use bevy_math::{Quat, Vec2, Vec3};
use engine::core::content::gltf::{
    NodeTree, Rest, TreeNode, glb as write_glb, placeholder_body, placeholder_mesh,
    placeholder_rig, posed_body, push_accessor,
};
use engine::core::units::Seconds;
use gltf::json;
use gltf::json::validation::{Checked, USize64};

/// A PNG of `width` × `height` transparent pixels: an image a row can name, the right size and no
/// more.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    plain_png(width, height, [0; 4])
}

/// A PNG of `width` × `height` pixels, every one `color`: a picture that shows where it is drawn.
pub fn plain_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    static ENCODED: LazyLock<Mutex<HashMap<PlainPng, Vec<u8>>>> = LazyLock::new(Mutex::default);
    let key = PlainPng {
        width,
        height,
        color,
    };
    let known = ENCODED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
        .cloned();
    known.unwrap_or_else(|| {
        let encoded = encode_plain_png(width, height, color);
        ENCODED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, encoded.clone());
        encoded
    })
}

/// A PNG of `pixels`, row by row, `width` of them to a row.
pub fn pixels_png(width: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    let height = pixels.len() as u32 / width;
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a png header");
    writer
        .write_image_data(pixels.as_flattened())
        .expect("png pixels");
    writer.finish().expect("a png");
    bytes
}

/// A library of one clip, `name`, made on `tree`: its joints at rest, and the clip holding each
/// joint `turns` names at its turn.
pub fn pose_glb(tree: &NodeTree, name: &str, turns: &[(&str, Quat)]) -> Vec<u8> {
    posed_body(tree, name, Seconds(0.5), turns)
}

/// A glTF binary of one triangle animated by `clips`, each named and as long as given.
pub fn glb(clips: &[(&str, Seconds)]) -> Vec<u8> {
    placeholder_rig(clips)
}

/// A glTF binary of a box `size` metres across, tall and deep, standing on its origin, in one
/// material named `material` of the plain colour `color`: a model a picture shows.
pub fn box_glb(size: Vec3, material: &str, color: [f32; 4]) -> Vec<u8> {
    boxes_glb(&[(Vec3::ZERO, size)], material, color)
}

/// A glTF binary of boxes, each standing on its spot off the origin and as large as given, in one
/// material named `material` of the plain colour `color`: one model of parts apart.
pub fn boxes_glb(boxes: &[(Vec3, Vec3)], material: &str, color: [f32; 4]) -> Vec<u8> {
    let quads: Vec<(Vec3, [Vec3; 4])> = boxes
        .iter()
        .flat_map(|&(spot, size)| box_quads(spot, size))
        .collect();
    quads_glb(&quads, material, color)
}

/// The boxes [`boxes_glb`] makes, in a material whose picture is cut out all over, as the card a
/// leaf is drawn on is cut out round the leaf: nothing of them shows.
pub fn cut_out_boxes_glb(boxes: &[(Vec3, Vec3)], material: &str, color: [f32; 4]) -> Vec<u8> {
    parts_glb(&[Part {
        node: None,
        quads: boxes
            .iter()
            .flat_map(|&(spot, size)| box_quads(spot, size))
            .collect(),
        material,
        color,
        cut_out: true,
    }])
}

/// A glTF binary of a roof with no underside: one face `size` metres across and deep, `height`
/// metres over its origin, looking up, in one material named `material` of the plain colour
/// `color`.
pub fn roof_glb(size: Vec2, height: f32, material: &str, color: [f32; 4]) -> Vec<u8> {
    let corner = |x: f32, z: f32| Vec3::new(x * size.x / 2.0, height, z * size.y / 2.0);
    let quad = [
        corner(-1.0, -1.0),
        corner(-1.0, 1.0),
        corner(1.0, 1.0),
        corner(1.0, -1.0),
    ];
    quads_glb(&[(Vec3::Y, quad)], material, color)
}

/// The faces of a box `size` metres across, tall and deep, standing on `spot`, each its normal and
/// its corners wound about it.
fn box_quads(spot: Vec3, size: Vec3) -> [(Vec3, [Vec3; 4]); 6] {
    [
        (Vec3::X, Vec3::Z, Vec3::Y),
        (Vec3::NEG_X, Vec3::Y, Vec3::Z),
        (Vec3::Y, Vec3::X, Vec3::Z),
        (Vec3::NEG_Y, Vec3::Z, Vec3::X),
        (Vec3::Z, Vec3::Y, Vec3::X),
        (Vec3::NEG_Z, Vec3::X, Vec3::Y),
    ]
    .map(|(normal, along, up)| {
        let center = spot + Vec3::Y * (size.y / 2.0) + normal * (size / 2.0);
        let corner = |a: f32, b: f32| {
            center
                + along * (a * (size * along).length() / 2.0)
                + up * (b * (size * up).length() / 2.0)
        };
        let quad = [
            corner(-1.0, -1.0),
            corner(-1.0, 1.0),
            corner(1.0, 1.0),
            corner(1.0, -1.0),
        ];
        (normal, quad)
    })
}

/// A node of a model of boxes: its name, its boxes, each standing on its spot off the origin and
/// as large as given, and the plain colour of the material it is drawn in, named as the node.
pub struct BoxedNode<'a> {
    pub name: &'a str,
    pub boxes: &'a [(Vec3, Vec3)],
    pub color: [f32; 4],
}

/// A glTF binary of `nodes`, each a node of the scene: a model of named parts, as a door's leaf
/// apart from its frame.
pub fn named_boxes_glb(nodes: &[BoxedNode]) -> Vec<u8> {
    let parts: Vec<Part> = nodes
        .iter()
        .map(|node| Part {
            node: Some(node.name),
            quads: node
                .boxes
                .iter()
                .flat_map(|&(spot, size)| box_quads(spot, size))
                .collect(),
            material: node.name,
            color: node.color,
            cut_out: false,
        })
        .collect();
    parts_glb(&parts)
}

/// A glTF binary of the quads `quads`, each its normal and its corners wound about it, in one
/// material named `material` of the plain colour `color`.
fn quads_glb(quads: &[(Vec3, [Vec3; 4])], material: &str, color: [f32; 4]) -> Vec<u8> {
    parts_glb(&[Part {
        node: None,
        quads: quads.to_vec(),
        material,
        color,
        cut_out: false,
    }])
}

/// A node of a model: its name, if it has one, and its quads, each its normal and its corners
/// wound about it, in one material named `material` of the plain colour `color`, whose alpha its
/// vertices carry: under a half, it glows; and whether the material is cut out all over.
struct Part<'a> {
    node: Option<&'a str>,
    quads: Vec<(Vec3, [Vec3; 4])>,
    material: &'a str,
    color: [f32; 4],
    cut_out: bool,
}

/// A glTF binary of `parts`, each a node of the scene.
fn parts_glb(parts: &[Part]) -> Vec<u8> {
    let mut root = json::Root::default();
    let mut bin = Vec::new();
    let nodes: Vec<json::Index<json::Node>> = parts
        .iter()
        .map(|part| push_part(&mut root, &mut bin, part))
        .collect();
    let scene = root.push(json::Scene {
        extensions: None,
        extras: Default::default(),
        name: None,
        nodes,
    });
    root.scene = Some(scene);
    root.push(json::Buffer {
        byte_length: USize64::from(bin.len()),
        extensions: None,
        extras: Default::default(),
        name: None,
        uri: None,
    });
    write_glb(&root, bin)
}

/// Pushes `part` into `root` and its bytes onto `bin`: its node.
fn push_part(root: &mut json::Root, bin: &mut Vec<u8>, part: &Part) -> json::Index<json::Node> {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    for (normal, quad) in &part.quads {
        for index in [0, 1, 2, 0, 2, 3] {
            positions.extend_from_slice(&quad[index].to_array());
            normals.extend_from_slice(&normal.to_array());
            uvs.extend_from_slice(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]][index]);
            colors.extend_from_slice(&[1.0, 1.0, 1.0, part.color[3]]);
        }
    }
    let low = part
        .quads
        .iter()
        .flat_map(|(_, quad)| quad.iter().copied())
        .fold(Vec3::INFINITY, Vec3::min);
    let high = part
        .quads
        .iter()
        .flat_map(|(_, quad)| quad.iter().copied())
        .fold(Vec3::NEG_INFINITY, Vec3::max);
    let floats = |values: &[f32]| -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    };
    let corners = positions.len() / 3;
    let position = push_accessor(
        root,
        bin,
        &floats(&positions),
        corners,
        json::accessor::Type::Vec3,
        Some((&low.to_array(), &high.to_array())),
    );
    let normal = push_accessor(
        root,
        bin,
        &floats(&normals),
        corners,
        json::accessor::Type::Vec3,
        None,
    );
    let uv = push_accessor(
        root,
        bin,
        &floats(&uvs),
        corners,
        json::accessor::Type::Vec2,
        None,
    );
    let tint = push_accessor(
        root,
        bin,
        &floats(&colors),
        corners,
        json::accessor::Type::Vec4,
        None,
    );
    let [red, green, blue, _] = part.color;
    let (alpha, alpha_mode) = if part.cut_out {
        (0.0, json::material::AlphaMode::Mask)
    } else {
        (1.0, json::material::AlphaMode::Opaque)
    };
    let material = root.push(json::Material {
        name: Some(part.material.to_owned()),
        alpha_mode: Checked::Valid(alpha_mode),
        pbr_metallic_roughness: json::material::PbrMetallicRoughness {
            base_color_factor: json::material::PbrBaseColorFactor([red, green, blue, alpha]),
            metallic_factor: json::material::StrengthFactor(0.0),
            roughness_factor: json::material::StrengthFactor(1.0),
            ..Default::default()
        },
        ..Default::default()
    });
    let mesh = root.push(json::Mesh {
        extensions: None,
        extras: Default::default(),
        name: None,
        primitives: vec![json::mesh::Primitive {
            attributes: BTreeMap::from([
                (Checked::Valid(json::mesh::Semantic::Positions), position),
                (Checked::Valid(json::mesh::Semantic::Normals), normal),
                (Checked::Valid(json::mesh::Semantic::TexCoords(0)), uv),
                (Checked::Valid(json::mesh::Semantic::Colors(0)), tint),
            ]),
            extensions: None,
            extras: Default::default(),
            indices: None,
            material: Some(material),
            mode: Checked::Valid(json::mesh::Mode::Triangles),
            targets: None,
        }],
        weights: None,
    });
    root.push(json::Node {
        mesh: Some(mesh),
        name: part.node.map(str::to_owned),
        ..Default::default()
    })
}

/// A glTF binary of nothing to look at, keeping the PNG `png` inside it as its image `name`.
pub fn glb_with_image_inside(name: &str, png: &[u8]) -> Vec<u8> {
    let (mut root, mut bin) = opened(placeholder_rig(&[]));
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let view = root.push(json::buffer::View {
        buffer: json::Index::new(0),
        byte_length: USize64::from(png.len()),
        byte_offset: Some(USize64::from(bin.len())),
        byte_stride: None,
        extensions: None,
        extras: Default::default(),
        name: None,
        target: None,
    });
    bin.extend_from_slice(png);
    root.buffers[0].byte_length = USize64::from(bin.len());
    root.push(json::Image {
        buffer_view: Some(view),
        mime_type: Some(json::image::MimeType("image/png".to_owned())),
        name: Some(name.to_owned()),
        uri: None,
        extensions: None,
        extras: Default::default(),
    });
    write_glb(&root, bin)
}

/// A glTF binary of nothing to look at whose one material is coloured by its one image, the file
/// at `uri` beside it.
pub fn glb_naming_image(uri: &str) -> Vec<u8> {
    let (mut root, bin) = opened(placeholder_rig(&[]));
    let image = root.push(json::Image {
        buffer_view: None,
        mime_type: None,
        name: None,
        uri: Some(uri.to_owned()),
        extensions: None,
        extras: Default::default(),
    });
    let texture = root.push(json::Texture {
        name: None,
        sampler: None,
        source: image,
        extensions: None,
        extras: Default::default(),
    });
    root.push(json::Material {
        pbr_metallic_roughness: json::material::PbrMetallicRoughness {
            base_color_texture: Some(json::texture::Info {
                index: texture,
                tex_coord: 0,
                extensions: None,
                extras: Default::default(),
            }),
            ..Default::default()
        },
        ..Default::default()
    });
    write_glb(&root, bin)
}

fn opened(glb: Vec<u8>) -> (json::Root, Vec<u8>) {
    let read = gltf::Gltf::from_slice(&glb).expect("a placeholder reads");
    (read.document.into_json(), read.blob.unwrap_or_default())
}

/// A glTF binary of `triangles` triangles animated by `clips`: a model as heavy as a test wants.
pub fn glb_of(triangles: usize, clips: &[(&str, Seconds)]) -> Vec<u8> {
    placeholder_mesh(clips, triangles)
}

/// The joints of every rig a test declares: a root, a body beneath it, a right and a left hand on
/// the body, and a finger on the right hand.
pub fn rig() -> NodeTree {
    let joint = |name: &str, parent: Option<usize>, at: [f32; 3]| TreeNode {
        name: name.to_owned(),
        parent,
        rest: Rest {
            translation: Vec3::from(at),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        },
        mesh: false,
    };
    NodeTree {
        nodes: vec![
            joint("model", None, [0.0, 0.0, 0.0]),
            joint("body", Some(0), [0.0, 1.0, 0.0]),
            joint("hand.r", Some(1), [-0.3, 0.2, 0.0]),
            joint("hand.l", Some(1), [0.3, 0.2, 0.0]),
            joint("finger.r", Some(2), [-0.05, 0.0, 0.0]),
        ],
    }
}

/// A rig's glTF: `tree`'s joints at rest and nothing to draw.
pub fn rig_glb(tree: &NodeTree) -> Vec<u8> {
    placeholder_body(tree, &[], 0, None)
}

/// A library of `clips` made on `tree`: its joints at rest, the clips moving them, nothing drawn.
pub fn library_glb(tree: &NodeTree, clips: &[(&str, Seconds)]) -> Vec<u8> {
    placeholder_body(tree, clips, 0, None)
}

/// A skin on `tree`: its joints at rest, a triangle nobody would notice, and `clips` of its own.
pub fn skin_glb(tree: &NodeTree, clips: &[(&str, Seconds)]) -> Vec<u8> {
    placeholder_body(tree, clips, 1, None)
}

/// A skin made on `tree` like [`skin_glb`], whose joints its file has rest as those of `resting`.
pub fn skin_glb_resting(tree: &NodeTree, resting: &NodeTree) -> Vec<u8> {
    let (mut root, bin) = opened(skin_glb(tree, &[]));
    for (node, joint) in root.nodes.iter_mut().zip(&resting.nodes) {
        node.translation = Some(joint.rest.translation.to_array());
        node.rotation = Some(json::scene::UnitQuaternion(joint.rest.rotation.to_array()));
    }
    write_glb(&root, bin)
}

/// A skin on `tree` like [`skin_glb`], whose triangle lies at `spot` on the picture it is drawn
/// with: a part a material paints only where its masks mark that spot.
pub fn skin_glb_at(tree: &NodeTree, spot: Vec2) -> Vec<u8> {
    placeholder_body(tree, &[], 1, Some(spot))
}

/// A WAV of a moment of silence.
pub fn wav() -> Vec<u8> {
    wav_of(&[0; 8])
}

/// A WAV a moment long whose waves go half as high again as full.
pub fn wav_over_full() -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).expect("a wav header");
    for _ in 0..8 {
        writer.write_sample(1.5_f32).expect("a wav sample");
    }
    writer.finalize().expect("a wav");
    bytes.into_inner()
}

/// A WAV of `samples`, a moment long.
pub(crate) fn wav_of(samples: &[i16]) -> Vec<u8> {
    const RATE: u32 = 8000;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).expect("a wav header");
    for sample in samples {
        writer.write_sample(*sample).expect("a wav sample");
    }
    writer.finalize().expect("a wav");
    bytes.into_inner()
}

fn encode_plain_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a png header");
    writer
        .write_image_data(&color.repeat((width * height) as usize))
        .expect("png pixels");
    writer.finish().expect("a png");
    bytes
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PlainPng {
    width: u32,
    height: u32,
    color: [u8; 4],
}
