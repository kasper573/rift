//! A body's model that comes back from the program it was edited in: what its export broke is put
//! back from the version kept, and what whoever edited it changed is taken.

use bevy::math::{Mat4, Quat, Vec3};
use editor::import::model::{ClipChange, MEANT_MARK, Model};
use editor::import::repair::{self, ModelPart, PartChoice, RepairedModel};
use engine::core::content::gltf::{self, NodeTree};
use engine::core::units::Seconds;
use serde_json::{Value, json};

/// How a creature of a hip, a tail that hangs on it and a seat on the tail was written to a file.
struct Written {
    /// How far the tail was turned in the frame its joints were written in.
    tail: Quat,
    /// Where the seat stands on the tail.
    seat: Vec3,
    /// Whether the seat is a joint, which each clip then holds where it stands.
    jointed: bool,
    /// How far from there the clips hold it.
    lifted: f32,
    /// How far the wag goes, by how many keys it is written with, and how long it runs.
    wag: (f32, usize, f32),
    bite: f32,
    /// Added to every weight.
    weights: f32,
    mark: Option<&'static str>,
}

/// How many of the units its joints are laid out in make a metre: a rig made in centimetres and
/// blown up again lies in units a hundred metres long.
const UNITS: f32 = 0.01;

impl Written {
    fn at_first() -> Written {
        Written {
            tail: Quat::IDENTITY,
            seat: Vec3::new(0.0, 0.2, 0.0),
            jointed: false,
            lifted: 0.0,
            wag: (2.4, 3, 1.0),
            bite: 0.4,
            weights: 0.0,
            mark: None,
        }
    }

    /// As a program writes it unasked: its joints as the wag left them, a key for each of its own
    /// frames, none of them at the height of the wag, and the end of the wag cut off.
    fn by_hand() -> Written {
        Written {
            tail: Quat::from_rotation_z(0.6),
            wag: (2.4, 26, 0.98),
            ..Written::at_first()
        }
    }

    fn seat_rests(&self) -> Vec3 {
        self.seat * UNITS
    }

    fn glb(&self) -> Vec<u8> {
        let mut file = Buffers::default();
        let hip = Mat4::from_translation(Vec3::Y) * Mat4::from_scale(Vec3::ONE / UNITS);
        let hangs = Mat4::from_translation(Vec3::new(0.0, 0.0, -0.5 * UNITS));
        let tail = hip * hangs * Mat4::from_quat(self.tail);
        let points = [
            (Vec3::new(0.0, 1.0, 0.0), 0),
            (Vec3::new(0.1, 1.0, 0.0), 0),
            (Vec3::new(0.0, 1.2, 0.0), 0),
            (Vec3::new(0.0, 1.0, -0.6), 1),
            (Vec3::new(0.1, 1.0, -0.6), 1),
            (Vec3::new(0.0, 1.2, -0.6), 1),
        ];
        // The points stand where the joints hold them as the file was written.
        let stood = points.map(|(at, joint)| match joint {
            0 => at,
            _ => (tail * (hip * hangs).inverse()).transform_point3(at),
        });
        let positions: Vec<f32> = stood.iter().flat_map(|at| at.to_array()).collect();
        let bound = |pick: fn(Vec3, Vec3) -> Vec3| {
            stood
                .iter()
                .copied()
                .reduce(pick)
                .expect("points")
                .to_array()
        };
        let positions = file.floats("VEC3", 3, &positions);
        file.accessors[positions]["min"] = json!(bound(Vec3::min));
        file.accessors[positions]["max"] = json!(bound(Vec3::max));
        let weights = [1.0 + self.weights, 0.0, 0.0, 0.0].repeat(points.len());
        let weights = file.floats("VEC4", 4, &weights);
        let joints: Vec<u8> = points.iter().flat_map(|(_, on)| [*on, 0, 0, 0]).collect();
        let joints = file.push(&joints, 5121, "VEC4", points.len());
        let mut hung = vec![hip, tail];
        if self.jointed {
            hung.push(tail * Mat4::from_translation(self.seat_rests()));
        }
        let joints_hung: Vec<usize> = (0..hung.len()).collect();
        let binds: Vec<f32> = hung
            .iter()
            .flat_map(|joint| joint.inverse().to_cols_array())
            .collect();
        let binds = file.floats("MAT4", 16, &binds);
        let (turn, keys, length) = self.wag;
        let mut wag = file.clip("wag", keys, length, |time| {
            // Between its keys a turn is written straight across, as another program reckons it.
            Quat::IDENTITY.lerp(Quat::from_rotation_z(turn), 1.0 - (2.0 * time - 1.0).abs())
        });
        let mut bite = file.clip("bite", 2, self.bite, |time| {
            Quat::from_rotation_x(time / self.bite)
        });
        if self.jointed {
            let held = self.seat_rests() + Vec3::Y * self.lifted * UNITS;
            for (clip, length) in [(&mut wag, length), (&mut bite, self.bite)] {
                file.hold(clip, length, 2, held);
            }
        }
        let mut asset = json!({ "version": "2.0" });
        if let Some(mark) = self.mark {
            asset["copyright"] = json!(mark);
        }
        let root = json!({
            "asset": asset,
            "scene": 0,
            "scenes": [{ "nodes": [0, 3] }],
            "nodes": [
                {
                    "name": "hip",
                    "translation": [0.0, 1.0, 0.0],
                    "scale": [1.0 / UNITS, 1.0 / UNITS, 1.0 / UNITS],
                    "children": [1],
                },
                {
                    "name": "tail",
                    "translation": [0.0, 0.0, -0.5 * UNITS],
                    "rotation": self.tail.to_array(),
                    "children": [2],
                },
                { "name": "seat", "translation": self.seat_rests().to_array() },
                { "name": "hide", "mesh": 0, "skin": 0 },
            ],
            "skins": [{ "joints": joints_hung, "inverseBindMatrices": binds }],
            "meshes": [{
                "name": "hide",
                "primitives": [{
                    "attributes": {
                        "POSITION": positions, "WEIGHTS_0": weights, "JOINTS_0": joints,
                    },
                }],
            }],
            "animations": [wag, bite],
            "accessors": file.accessors,
            "bufferViews": file.views,
            "buffers": [{ "byteLength": file.bin.len() }],
        });
        let root = serde_json::from_value(root).expect("a glTF document");
        gltf::glb(&root, file.bin)
    }
}

/// The data of a glTF file as it is put together.
#[derive(Default)]
struct Buffers {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Buffers {
    fn push(&mut self, bytes: &[u8], component: u32, kind: &str, count: usize) -> usize {
        self.views.push(json!({
            "buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len(),
        }));
        self.bin.extend_from_slice(bytes);
        self.accessors.push(json!({
            "bufferView": self.views.len() - 1, "componentType": component,
            "type": kind, "count": count,
        }));
        self.accessors.len() - 1
    }

    fn floats(&mut self, kind: &str, parts: usize, values: &[f32]) -> usize {
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        self.push(&bytes, 5126, kind, values.len() / parts)
    }

    /// A clip that turns the tail as `turn` says of each of `keys` times spread over `length`.
    fn clip(&mut self, name: &str, keys: usize, length: f32, turn: impl Fn(f32) -> Quat) -> Value {
        let times: Vec<f32> = (0..keys)
            .map(|key| length * key as f32 / (keys - 1) as f32)
            .collect();
        let turns: Vec<f32> = times
            .iter()
            .flat_map(|time| turn(*time).to_array())
            .collect();
        let input = self.floats("SCALAR", 1, &times);
        self.accessors[input]["min"] = json!([0.0]);
        self.accessors[input]["max"] = json!([length]);
        let output = self.floats("VEC4", 4, &turns);
        json!({
            "name": name,
            "samplers": [{ "input": input, "output": output }],
            "channels": [{ "sampler": 0, "target": { "node": 1, "path": "rotation" } }],
        })
    }

    /// Has `clip`, `length` long, hold the node `node` at `at` all through.
    fn hold(&mut self, clip: &mut Value, length: f32, node: usize, at: Vec3) {
        let input = self.floats("SCALAR", 1, &[0.0, length]);
        self.accessors[input]["min"] = json!([0.0]);
        self.accessors[input]["max"] = json!([length]);
        let output = self.floats("VEC3", 3, &[at.to_array(), at.to_array()].concat());
        let add = |list: &mut Value, one: Value| list.as_array_mut().expect("a list").push(one);
        add(
            &mut clip["samplers"],
            json!({ "input": input, "output": output }),
        );
        add(
            &mut clip["channels"],
            json!({ "sampler": 1, "target": { "node": node, "path": "translation" } }),
        );
    }
}

fn back(was: &Written, came: &Written) -> RepairedModel {
    repair::repaired(&was.glb(), &came.glb()).unwrap_or_else(|why| panic!("{why}"))
}

fn told(back: &RepairedModel) -> Vec<&str> {
    back.changes
        .iter()
        .map(|change| change.says.as_str())
        .collect()
}

fn tree(bytes: &[u8]) -> NodeTree {
    gltf::inspect(bytes).expect("a model").tree
}

/// How far the corners of `one` stand from those of `other`, at the most.
fn apart(one: &Model, other: &Model) -> f32 {
    let (one, other) = (one.faces(), other.faces());
    assert_eq!(one.len(), other.len());
    let corners = one.iter().zip(&other);
    corners
        .flat_map(|(one, other)| one.corners.into_iter().zip(other.corners))
        .map(|(one, other)| one.distance(other))
        .fold(0.0, f32::max)
}

#[test]
fn what_an_export_by_hand_breaks_of_a_body_is_put_back_and_what_was_edited_is_kept() {
    let was = Written::at_first();
    let untouched = back(&was, &Written::by_hand());
    assert_eq!(
        told(&untouched),
        ["tail turned 34°"],
        "what looks and moves as it did is no change of shape or clip"
    );
    let first = Model::read(&was.glb()).expect("a model");
    let model = untouched.model();
    assert!(apart(&model, &first) < 1e-4, "its hide looks as it did");
    assert_eq!(model.clip_change(&first, "wag"), Some(ClipChange::Same));
    assert_eq!(model.clip_length("wag"), Some(Seconds(1.0)));
    let written = model.write();
    assert!(gltf::is_signed(&written));
    assert_eq!(
        tree(&written),
        tree(&was.glb()),
        "its joints rest as they did"
    );

    let edited = Written {
        bite: 0.3,
        ..Written::by_hand()
    };
    let edited = back(&was, &edited);
    assert!(
        told(&edited).contains(&"bite is 100 ms shorter than before"),
        "{:?}",
        told(&edited)
    );
    assert!(!edited.kept.contains(&ModelPart::Clip("bite".to_owned())));
    let mut model = edited.model();
    assert_eq!(model.clip_length("bite"), Some(Seconds(0.3)));
    model.stretch_clip("bite", Seconds(0.4));
    assert_eq!(model.clip_length("bite"), Some(Seconds(0.4)));
    assert_eq!(
        model.clip_change(&first, "bite"),
        Some(ClipChange::Same),
        "at its old length its keys are where they were"
    );
}

#[test]
fn nothing_is_put_back_of_an_export_that_was_set_up_for_the_game() {
    let was = Written::at_first();
    let came = Written {
        seat: Vec3::new(0.0, 0.208, 0.0),
        wag: Written::by_hand().wag,
        mark: Some(MEANT_MARK),
        ..Written::at_first()
    };
    let back = back(&was, &came);
    assert_eq!(told(&back), ["seat moved 8 mm"]);
    assert_eq!(
        back.unchanged(None).as_deref(),
        Some("the 2 clips and all 2 joints"),
        "a clip that plays as it did is no change, however its keys are written"
    );
    assert!(back.kept.is_empty());
    let mut model = back.model();
    assert!(!model.take_mark(), "the mark is gone");
    let written = tree(&model.write());
    let seat = written.named("seat").expect("the seat");
    assert_eq!(written.nodes[seat].rest.translation, came.seat_rests());
}

/// A point is a joint nothing hangs on, which every clip another program writes holds in its place.
#[test]
fn a_point_moved_elsewhere_is_told_by_itself_and_stands_there_in_every_clip_or_as_it_was() {
    let was = Written {
        jointed: true,
        ..Written::at_first()
    };
    let hand = Written {
        jointed: true,
        ..Written::by_hand()
    };
    let seat = Some("seat");
    let untouched = back(&was, &hand);
    assert_eq!(told(&untouched), ["tail turned 34°"]);

    let lifted = Written {
        lifted: 0.03,
        ..hand
    };
    let clips = [
        "wag is 20 ms shorter than before",
        "bite moves otherwise than before",
    ];
    assert_eq!(told(&back(&was, &lifted))[1..], clips);

    let moved = Written {
        seat: Vec3::new(0.0, 0.22, 0.0),
        ..hand
    };
    let mut back = back(&was, &moved);
    assert_eq!(told(&back), ["tail turned 34°", "seat moved 20 mm"]);
    assert_eq!(back.unchanged(seat).as_deref(), Some("the 2 clips"));
    let stands = |back: &RepairedModel| {
        let written = back.model().write();
        let rests = tree(&written);
        let at = rests.named("seat").expect("the seat");
        let clips = gltf::inspect(&written).expect("a model").clips;
        assert!(clips.iter().all(|clip| !clip.targets.contains(&at)));
        let tail = rests.named("tail").expect("the tail");
        let turned = rests.nodes[tail].rest.rotation;
        assert!(turned.angle_between(Quat::IDENTITY) < 1e-3);
        rests.nodes[at].rest.translation
    };
    assert_eq!(stands(&back), moved.seat_rests());
    back.choose(&ModelPart::Point("seat".to_owned()), PartChoice::AsItWas);
    assert_eq!(stands(&back), was.seat_rests());
}

#[test]
fn a_point_on_a_joint_is_made_a_joint_that_holds_nothing() {
    let was = Written::at_first().glb();
    let mut model = Model::read(&was).expect("a model");
    let stood = Model::read(&was).expect("a model");
    assert_eq!(model.make_points_joints(), ["seat"]);
    assert!(apart(&model, &stood) < 1e-6);
    let written = gltf::inspect(&model.write()).expect("a model");
    let seat = written.tree.named("seat").expect("the seat");
    assert!(written.skin_joints.contains(&seat));
    let (_, bind) = (written.binds.iter())
        .find(|(joint, _)| *joint == seat)
        .expect("how it was bound");
    let rests = written.tree.worlds()[seat];
    assert!(
        (rests * *bind).abs_diff_eq(Mat4::IDENTITY, 1e-5),
        "where it rests"
    );
}

/// A file of clips shows nothing, and another program opens joints only where a shape hangs on them.
#[test]
fn a_file_of_clips_is_lent_a_shape_to_be_opened_by_and_given_back_without_it() {
    let rig = testkit::rig();
    let clips = testkit::library_glb(&rig, &[("wave", Seconds(0.5))]);
    for file in [clips, testkit::rig_glb(&rig)] {
        let mut lent = Model::read(&file).expect("a model");
        lent.add_stand_in();
        let lent = lent.write();
        assert!(gltf::inspect(&lent).expect("a model").skinned);
        let mut back = Model::read(&lent).expect("a model");
        back.take_stand_in();
        let back = back.write();
        assert_eq!(tree(&back), tree(&file));
        let kept = gltf::inspect(&back).expect("a model");
        assert!(!kept.skinned && kept.triangles == 0);
        assert_eq!(kept.clips, gltf::inspect(&file).expect("a model").clips);
    }
}

/// A model is content from elsewhere: one whose hide hangs on nothing sensible never lands.
#[test]
fn a_body_whose_weights_are_no_numbers_is_refused_by_name() {
    let broken = Written {
        weights: f32::NAN,
        ..Written::at_first()
    };
    let refused = repair::repaired(&Written::at_first().glb(), &broken.glb()).err();
    let refused = refused.expect("refused");
    assert!(
        refused.contains("6 points of `hide` have broken skin weights"),
        "{refused}"
    );
}
