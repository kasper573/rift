//! Where this frame's props clear away for hiding the camera's subject, as the culling kernel and
//! the props' pixels read it: whom the camera follows, how far a fade moves this frame, and the
//! circle round the subject on the picture that a prop in the way clears. A model shown alone
//! clears by the same rule, as far as its [`ClearedAway`] says, in the same circle.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::storage::ShaderBuffer;
use bevy::window::PrimaryWindow;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::render::Look;
use crate::core::render::camera::{CameraRig, WorldCamera};
use crate::core::units::{Meters, Seconds};

/// The clearing of the frame: none while no camera follows anyone on screen.
#[derive(Resource, ExtractResource, Clone, Copy, Debug, Default, PartialEq)]
#[extract_app(RenderApp)]
pub struct Clearing(pub Option<ClearingAim>);

/// The body the camera frames whole, from its foot to its top, as while its look is chosen,
/// which nothing may hide: everything in the way of any of it clears. Whoever frames one says so.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct FramedWhole(pub Option<BodySpan>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodySpan {
    pub foot: Vec3,
    pub top: Vec3,
}

/// How what hides the camera's subject clears away.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClearingLook {
    /// How long a fade takes, out or back.
    pub fades: Seconds,
    /// How far round the subject a fading thing is cleared, on the ground it stands on.
    pub radius: Meters,
}

/// What the frame clears, as `camera` sees it: what comes between its eye and the subject, the
/// subject's middle `target` and how far it reaches up and down from there `span`; for a body
/// framed whole, `everything` in the way, whether its prop fades or not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClearingAim {
    pub camera: Entity,
    pub target: Vec3,
    pub span: Vec3,
    pub everything: bool,
    /// How far a fade moves this frame, as a share of the way from whole to cleared.
    pub step: f32,
    /// Where the subject shows on the picture, and how many pixels round it a prop in the way
    /// clears.
    pub focus: Vec2,
    pub focus_radius: f32,
}

/// Aims the frame's clearing from the camera's rig, at the body it frames whole where there is
/// one, its circle round all of it.
pub(crate) fn aim_clearing(
    mut clearing: ResMut<Clearing>,
    time: Res<Time>,
    rig: Option<Res<CameraRig>>,
    look: Option<Res<Look>>,
    framed: Res<FramedWhole>,
    window: Query<&Window, With<PrimaryWindow>>,
    camera: Query<Entity, With<WorldCamera>>,
) {
    let aimed = (|| {
        let (rig, look) = (rig?, look?);
        let window = window.single().ok()?;
        let camera = camera.single().ok()?;
        let body = framed.0;
        let (target, span) = match body {
            Some(body) => ((body.foot + body.top) / 2.0, (body.top - body.foot) / 2.0),
            None => (rig.followed(), Vec3::ZERO),
        };
        let view = rig.view(Vec2::new(
            window.resolution.width(),
            window.resolution.height(),
        ));
        let focus = view.project(target)?;
        let rim = rig.transform().right() * look.clearing.radius.0 as f32;
        let focus_radius = [target + span + rim, target - span + rim]
            .into_iter()
            .filter_map(|edge| view.project(edge))
            .map(|edge| focus.distance(edge))
            .fold(focus.distance(view.project(target + rim)?), f32::max);
        Some(ClearingAim {
            camera,
            target,
            span,
            everything: body.is_some(),
            step: time.delta_secs() / look.clearing.fades.0.max(f32::EPSILON),
            focus,
            focus_radius,
        })
    })();
    clearing.set_if_neq(Clearing(aimed));
}

/// How far a model shown alone in the camera's way has cleared, as the kernel clears the props an
/// area stands: how much of it shows in the circle round the subject, from 1 whole to 0 cleared,
/// and whether its box holds the eye, which leaves it out of the picture whole.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct ClearedAway {
    pub shown: f32,
    pub holds_the_eye: bool,
}

impl Default for ClearedAway {
    fn default() -> Self {
        ClearedAway {
            shown: 1.0,
            holds_the_eye: false,
        }
    }
}

/// The frame's circle as the world's materials read it: where the camera's subject shows on the
/// picture and how many pixels round it a thing in the way clears, none without a clearing.
pub const CLEARING_CIRCLE: Handle<ShaderBuffer> = Handle::Uuid(
    bevy::asset::uuid::Uuid::from_u128(0x5e1f_ace0_0000_4000_8000_0000_0000_010a),
    std::marker::PhantomData,
);

pub(crate) fn install_circle(app: &mut App) {
    app.world_mut()
        .resource_mut::<Assets<ShaderBuffer>>()
        .insert(CLEARING_CIRCLE.id(), circle(&Clearing::default()))
        .expect("a uuid asset id never goes stale");
}

/// Lays the frame's circle in the buffer the materials read: written over in place, as it keeps
/// its size, so no material is bound anew.
pub(crate) fn lay_circle(clearing: Res<Clearing>, mut buffers: ResMut<Assets<ShaderBuffer>>) {
    if clearing.is_changed()
        && let Some(mut buffer) = buffers.get_mut(&CLEARING_CIRCLE)
    {
        *buffer = circle(&clearing);
    }
}

fn circle(clearing: &Clearing) -> ShaderBuffer {
    let words = match clearing.0 {
        Some(aim) => [aim.focus.x, aim.focus.y, aim.focus_radius, 0.0],
        None => [0.0; 4],
    };
    ShaderBuffer::new(words.to_vec(), RenderAssetUsages::default())
}
