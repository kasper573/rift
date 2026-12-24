//! Several files of one body made one model: the clips of one taken into another, and a file whose
//! joints hang from a joint of another hung there with its shapes.

use bevy::math::Mat4;
use gltf::json;

use super::{Model, matrix_of, textures_of};

impl Model {
    /// Takes the clip `name` of `other`, called `called` here.
    pub fn adopt_clip(&mut self, other: &Model, name: &str, called: &str) {
        let known = self.root.animations.len();
        self.take_clip(other, name);
        let taken = match self.root.animations.len() {
            now if now > known => self.root.animations.last_mut(),
            _ => None,
        };
        if let Some(taken) = taken {
            taken.name = Some(called.to_owned());
        }
    }

    pub fn rename_clip(&mut self, name: &str, called: &str) {
        let mut clips = self.root.animations.iter_mut();
        if let Some(clip) = clips.find(|clip| clip.name.as_deref() == Some(name)) {
            clip.name = Some(called.to_owned());
        }
    }

    /// The joint all others hang under, with the name of the node above it.
    pub fn top_joint(&self) -> Option<(String, Option<String>)> {
        let joints = self.joints();
        let parents = self.parents();
        let nodes = &self.root.nodes;
        let is_joint = |node: usize| {
            let name = nodes[node].name.as_ref();
            name.is_some_and(|name| joints.contains(name))
        };
        let top = (0..nodes.len())
            .find(|&node| is_joint(node) && parents[node].is_none_or(|parent| !is_joint(parent)))?;
        let above = parents[top].and_then(|parent| nodes[parent].name.clone());
        Some((nodes[top].name.clone()?, above))
    }

    /// Hangs all `other` shows, with its joints, from the joint `from` of this model, standing where
    /// it stands on its own.
    pub fn hang(&mut self, other: &Model, from: &str) -> Result<(), String> {
        let named = |node: &json::Node| node.name.as_deref() == Some(from);
        let joint = (self.root.nodes.iter().position(named))
            .ok_or_else(|| format!("it has no joint {from}"))?;
        let known = self.names();
        if let Some(twice) = other.joints().intersection(&known).next() {
            return Err(format!("both files have a joint {twice}"));
        }
        let world = self.stands_at(joint);
        let materials = self.adopt_looks(other);
        let (nodes, meshes, skins) = (
            self.root.nodes.len() as u32,
            self.root.meshes.len() as u32,
            self.root.skins.len() as u32,
        );
        for mesh in &other.root.meshes {
            let mut mesh = mesh.clone();
            for primitive in &mut mesh.primitives {
                for accessor in primitive.attributes.values_mut() {
                    *accessor = self.adopted(other, *accessor);
                }
                primitive.indices = (primitive.indices).map(|indices| self.adopted(other, indices));
                primitive.targets = None;
                primitive.material = (primitive.material)
                    .map(|material| json::Index::new(materials + material.value() as u32));
            }
            self.root.meshes.push(mesh);
        }
        for skin in &other.root.skins {
            let mut skin = skin.clone();
            skin.inverse_bind_matrices =
                (skin.inverse_bind_matrices).map(|binds| self.adopted(other, binds));
            skin.joints.iter_mut().for_each(|joint| shift(joint, nodes));
            skin.skeleton
                .iter_mut()
                .for_each(|joint| shift(joint, nodes));
            self.root.skins.push(skin);
        }
        for node in &other.root.nodes {
            let mut node = node.clone();
            node.children
                .iter_mut()
                .flatten()
                .for_each(|child| shift(child, nodes));
            node.mesh.iter_mut().for_each(|mesh| shift(mesh, meshes));
            node.skin.iter_mut().for_each(|skin| shift(skin, skins));
            node.camera = None;
            self.root.nodes.push(node);
        }
        let here = world.inverse();
        for top in other.scene_nodes().to_vec() {
            let index = top.value() + nodes as usize;
            let node = &mut self.root.nodes[index];
            let stood = here * matrix_of(node);
            place(node, stood);
            let children = &mut self.root.nodes[joint].children;
            children
                .get_or_insert_default()
                .push(json::Index::new(index as u32));
        }
        for used in &other.root.extensions_used {
            if !self.root.extensions_used.contains(used) {
                self.root.extensions_used.push(used.clone());
            }
        }
        Ok(())
    }

    fn stands_at(&self, node: usize) -> Mat4 {
        let parents = self.parents();
        let mut up = std::iter::successors(Some(node), |&node| parents[node]);
        let matrices: Vec<Mat4> = up
            .by_ref()
            .map(|node| matrix_of(&self.root.nodes[node]))
            .collect();
        matrices.into_iter().rev().product()
    }

    /// Takes in the materials of `other` with their pictures: where they begin here.
    fn adopt_looks(&mut self, other: &Model) -> u32 {
        let (images, samplers, textures, materials) = (
            self.root.images.len() as u32,
            self.root.samplers.len() as u32,
            self.root.textures.len() as u32,
            self.root.materials.len() as u32,
        );
        self.root
            .samplers
            .extend(other.root.samplers.iter().cloned());
        for image in &other.root.images {
            let mut image = image.clone();
            image.buffer_view = image.buffer_view.map(|view| self.adopted_view(other, view));
            self.root.images.push(image);
        }
        for texture in &other.root.textures {
            let mut texture = texture.clone();
            shift(&mut texture.source, images);
            texture
                .sampler
                .iter_mut()
                .for_each(|sampler| shift(sampler, samplers));
            self.root.textures.push(texture);
        }
        for material in &other.root.materials {
            let mut material = material.clone();
            (textures_of(&mut material).into_iter()).for_each(|texture| shift(texture, textures));
            self.root.materials.push(material);
        }
        materials
    }

    fn adopted_view(
        &mut self,
        other: &Model,
        view: json::Index<json::buffer::View>,
    ) -> json::Index<json::buffer::View> {
        let mut held = other.root.buffer_views[view.value()].clone();
        let start = super::offset(held.byte_offset);
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        held.byte_offset = Some(json::validation::USize64::from(self.bin.len()));
        let bytes = &other.bin[start..start + held.byte_length.0 as usize];
        self.bin.extend_from_slice(bytes);
        self.root.push(held)
    }
}

fn shift<T>(index: &mut json::Index<T>, by: u32) {
    *index = json::Index::new(index.value() as u32 + by);
}

fn place(node: &mut json::Node, stood: Mat4) {
    let (size, turn, at) = stood.to_scale_rotation_translation();
    node.matrix = None;
    node.scale = Some(size.to_array());
    node.rotation = Some(json::scene::UnitQuaternion(turn.to_array()));
    node.translation = Some(at.to_array());
}
