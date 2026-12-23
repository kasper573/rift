//! A still of an effect at its brightest moment: the effect played through once on the stage its
//! page plays it on, read back as it goes, the picture that differs the most from the stage without
//! it kept until the effect changes.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use bevy::render::gpu_readback::ReadbackOnce;
use bevy_egui::EguiUserTextures;
use engine::core::content::{Content, fields_file};
use engine::core::math::Offset;
use engine::core::units::{Degrees, Meters, Seconds};
use engine::core::vfx::render::VfxPreview;
use engine::core::vfx::{VfxDef, VfxId, VfxParams};
use engine::systems::actor::ModelDef;
use ui::egui;

use crate::app::Editor;
use crate::project::files::FileStamp;
use crate::project::{Project, ProjectFiles};
use crate::row_form::preview::starting_model;
use crate::stage::{self, PosedVfx};
use crate::views::area::camera::OrbitCamera;
use crate::views::stage as view_stage;
use crate::views::vfx::{APART, PlayedOnKind};

const SIZE: u32 = 128;
const VIEW: &str = "effect stills";
/// How far from its middle a still takes in: a body, the two an effect runs between, or a patch
/// of ground.
const REACH: Meters = Meters(1.9);
const REACH_OF_A_PATH: Meters = Meters(3.0);
const REACH_OF_GROUND: Meters = Meters(3.2);
const PITCH: Degrees = Degrees(30.0);
/// How far over the ground a still's middle lies: about that of a body.
const MIDDLE: Meters = Meters(0.9);
/// How many pictures of the empty stage pass before one is taken as it: each is smoothed with those
/// before it, which still show the effect drawn last.
const UNTIL_CLEAR: u32 = 6;

/// The stills drawn so far, by the path of their effect.
#[derive(Default)]
pub struct EffectStills {
    ready: HashMap<String, Still>,
    /// The effects shown since the last frame.
    asked: Vec<String>,
    drawing: Option<Drawing>,
}

struct Still {
    made_from: Vec<Option<FileStamp>>,
    /// None for an effect that shows nothing on the stage.
    picture: Option<(egui::TextureId, Handle<Image>)>,
}

struct Drawing {
    effect: String,
    made_from: Vec<Option<FileStamp>>,
    generation: u64,
    on: PlayedOnKind,
    at: Seconds,
    readback: Option<Entity>,
    /// How many pictures of the empty stage were read.
    cleared: u32,
    /// The stage without the effect.
    empty: Option<Vec<u8>>,
    brightest: Option<(u64, Vec<u8>)>,
}

impl EffectStills {
    /// The still of the effect at `effect`, drawn before long when there is none yet.
    pub fn still(&mut self, ctx: &egui::Context, effect: &str) -> Option<egui::TextureId> {
        if !self.asked.iter().any(|asked| asked == effect) {
            self.asked.push(effect.to_owned());
        }
        match self.ready.get(effect) {
            Some(still) => still.picture.as_ref().map(|(texture, _)| *texture),
            None => {
                ctx.request_repaint();
                None
            }
        }
    }
}

/// Draws the stills shown that are missing or older than their effect, one at a time. To be called
/// before the viewports are drawn, and after every view asked for its own.
pub fn sync(editor: &mut Editor, world: &mut World) {
    let asked = std::mem::take(&mut editor.form.renders.effects.asked);
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let Some(content) = project.content.clone() else {
        return;
    };
    let generation = project.generation;
    let stills = &mut editor.form.renders.effects;
    let known: HashSet<&str> = content
        .table::<VfxDef>()
        .paths()
        .iter()
        .map(String::as_str)
        .collect();
    let gone = stills
        .ready
        .extract_if(|effect, _| !known.contains(effect.as_str()));
    let gone: Vec<Still> = gone.map(|(_, still)| still).collect();
    for still in gone {
        still.let_go(world);
    }
    if stills
        .drawing
        .as_ref()
        .is_some_and(|drawing| drawing.generation != generation)
    {
        stills.give_up(world);
    }
    if stills.drawing.is_none() {
        stills.drawing = asked
            .iter()
            .filter(|effect| {
                let ready = stills.ready.get(*effect);
                let from = made_from(project, &content, effect);
                ready.is_none_or(|still| from.is_some_and(|from| from != still.made_from))
            })
            .find_map(|effect| Drawing::of(project, &content, effect));
    }
    let Some(mut drawing) = stills.drawing.take() else {
        return;
    };
    let camera = drawing.camera(&content);
    if !editor.views.area.viewports.asked_beside(&camera) {
        drawing.give_up(world);
        return;
    }
    let read = drawing
        .readback
        .and_then(|entity| super::taken(world, entity));
    if read.is_some() {
        drawing.readback = None;
    }
    if let Some(pixels) = read {
        drawing.take(pixels);
    }
    let Some((id, lasts)) = content
        .by_path::<VfxDef>(&drawing.effect)
        .map(|id| (id, id.get(&content).lasts))
    else {
        drawing.give_up(world);
        return;
    };
    if drawing.at >= lasts && drawing.readback.is_none() && drawing.brightest.is_some() {
        let (effect, still) = drawing.done(world);
        let stills = &mut editor.form.renders.effects;
        if let Some(old) = stills.ready.insert(effect, still) {
            old.let_go(world);
        }
        return;
    }
    if drawing.empty.is_some() && drawing.at < lasts {
        drawing.at.0 += world.resource::<Time>().delta_secs();
    }
    if drawing.readback.is_none()
        && let Some(image) = editor.views.area.viewports.drawn_whole(world, VIEW)
    {
        drawing.readback = Some(world.spawn(ReadbackOnce::texture(image)).id());
    }
    let shot = drawing
        .shot(editor, &content, id)
        .map(|shot| view_stage::StageShot { camera, ..shot });
    if let Some(shot) = shot {
        view_stage::ask(editor, VIEW, [SIZE, SIZE], shot);
        editor.form.renders.effects.drawing = Some(drawing);
    } else {
        drawing.give_up(world);
    }
}

/// The files the look of the effect at `path` comes from, as they stand.
fn made_from(project: &Project, content: &Content, path: &str) -> Option<Vec<Option<FileStamp>>> {
    let files: &ProjectFiles = &project.files;
    let def = content.by_path::<VfxDef>(path)?.get(content);
    let shaders = def.layers.iter().filter_map(|layer| layer.shader());
    let shaders = shaders.map(|(shader, _)| fields_file(shader.path(content)));
    let all = [path.to_owned()].into_iter().chain(shaders);
    Some(all.map(|file| files.stamp_of(&file)).collect())
}

impl EffectStills {
    fn give_up(&mut self, world: &mut World) {
        if let Some(drawing) = self.drawing.take() {
            drawing.give_up(world);
        }
    }
}

impl Still {
    fn let_go(self, world: &mut World) {
        if let Some((_, image)) = self.picture {
            world
                .resource_mut::<EguiUserTextures>()
                .remove_image(&image);
        }
    }
}

impl Drawing {
    fn of(project: &Project, content: &Content, effect: &str) -> Option<Drawing> {
        let def = content.by_path::<VfxDef>(effect)?.get(content);
        Some(Drawing {
            effect: effect.to_owned(),
            made_from: made_from(project, content, effect)?,
            generation: project.generation,
            on: PlayedOnKind::fitting(def).first().copied()?,
            at: Seconds(0.0),
            readback: None,
            cleared: 0,
            empty: None,
            brightest: None,
        })
    }

    /// A camera looks at a point of the ground, so one with a body's `MIDDLE` in the middle of its picture
    /// looks at the ground its line of sight meets behind it.
    fn camera(&self, content: &Content) -> OrbitCamera {
        let (reach, along, over) = match self.on {
            PlayedOnKind::Path => (REACH_OF_A_PATH, Meters(APART.0 / 2.0), MIDDLE),
            PlayedOnKind::Ground => (REACH_OF_GROUND, Meters(0.0), Meters(0.0)),
            PlayedOnKind::Person | PlayedOnKind::Thing => (REACH, Meters(0.0), MIDDLE),
        };
        let framing = view_stage::framing(reach.0);
        let pitch = PITCH.radians();
        let behind = over.0 / f64::from(pitch.0.tan());
        let (sin, cos) = framing.yaw.0.sin_cos();
        let past = Offset::new(along.0 - behind * f64::from(sin), -behind * f64::from(cos));
        OrbitCamera {
            target: stage::center(content) + past,
            pitch,
            ..framing
        }
    }

    /// Takes what the stage was read back as: the stage without the effect, or a moment of it.
    fn take(&mut self, pixels: Vec<u8>) {
        let Some(empty) = &self.empty else {
            self.cleared += 1;
            if self.cleared >= UNTIL_CLEAR {
                self.empty = Some(pixels);
            }
            return;
        };
        let differs = pixels.iter().zip(empty);
        let differs = differs
            .map(|(now, was)| u64::from(now.abs_diff(*was)))
            .sum();
        if self
            .brightest
            .as_ref()
            .is_none_or(|(most, _)| differs > *most)
        {
            self.brightest = Some((differs, pixels));
        }
    }

    /// The stage as it is read next: empty first, then with the effect as far in as it is.
    fn shot(
        &self,
        editor: &mut Editor,
        content: &Content,
        effect: VfxId,
    ) -> Option<view_stage::StageShot> {
        let picture = editor.views.stage.picture(content, self.generation)?;
        let model = content.by_path::<ModelDef>(&starting_model(content));
        let (mut posed, on, _) = self.on.pose(content, model, Default::default());
        posed.vfx = self.empty.as_ref().map(|_| PosedVfx {
            effect,
            preview: VfxPreview::default(),
            on,
            inside: effect.get(content).on_actors_inside,
            params: VfxParams::default(),
            at: self.at,
        });
        let mut shot = stage::shot(content, picture, posed);
        for actor in &mut shot.cast {
            actor.held = Some(Seconds(0.0));
        }
        Some(shot)
    }

    fn done(self, world: &mut World) -> (String, Still) {
        let shows = self.brightest.filter(|(differs, _)| *differs > SHOWS);
        let picture = shows.map(|(_, pixels)| super::keep(world, pixels, SIZE));
        let still = Still {
            made_from: self.made_from,
            picture,
        };
        (self.effect, still)
    }

    fn give_up(self, world: &mut World) {
        if let Some(readback) = self.readback {
            world.despawn(readback);
        }
    }
}

/// How far a still's pixels differ all told from the empty stage's once an effect is seen: the
/// grass moves by itself.
const SHOWS: u64 = 8 * (SIZE as u64) * (SIZE as u64) / 10;
