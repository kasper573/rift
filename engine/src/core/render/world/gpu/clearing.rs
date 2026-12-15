//! Where this frame's props clear away for hiding the camera's subject, as the culling kernel and
//! the props' pixels read it: whom the camera follows, how far round them on the picture what
//! stands before them clears, and how far the top of the building they stand in lifts off this
//! frame. A model shown alone clears by the same rule, as its [`ClearedAway`] says.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::render_resource::{ShaderType, encase};
use bevy::render::storage::ShaderBuffer;
use bevy::window::PrimaryWindow;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::arena::Housed;
use crate::core::render::Look;
use crate::core::render::camera::{CameraRig, ShownStoreys, WorldCamera};
use crate::core::units::{Meters, Seconds};

/// The clearing of the frame: none while no camera follows anyone on screen.
#[derive(Resource, ExtractResource, Clone, Copy, Debug, Default, PartialEq)]
#[extract_app(RenderApp)]
pub struct Clearing(pub Option<ClearingAim>);

/// The body the camera frames whole, from its foot to its top, as while its look is chosen,
/// which nothing may hide: everything in the way of any of it clears. Whoever frames one says so.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct FramedWhole(pub Option<BodySpan>);

/// The body the camera follows, where the camera frames it: what fades clears from the way to
/// any of it, not only to where the camera looks. Whoever follows one says so; without one, what
/// clears is what stands in the way of where the camera looks.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct FollowedBody(pub Option<BodySpan>);

/// A body upright from its `foot` to its `top`, reaching `girth` out from the line between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodySpan {
    pub foot: Vec3,
    pub top: Vec3,
    pub girth: f32,
}

/// How what hides the camera's subject clears away.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClearingLook {
    /// How long what the picture takes away of a building takes to fade out, or back in: its
    /// top as the subject goes in, and whoever steps where the picture doesn't show.
    pub fades: Seconds,
    /// How far round the subject a fading thing standing before them clears: a circle on the
    /// picture as wide as this where the subject stands.
    pub radius: Meters,
}

/// What the frame clears, as `camera` sees it: what stands before the subject, the subject's
/// middle `target`, how far it reaches up and down from there `span` and out from its middle
/// line `girth`; for a body framed whole, `everything` before it, whether its prop fades or not;
/// and of the building the subject stands `inside`, all that lies over the storey the subject is
/// on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClearingAim {
    pub camera: Entity,
    pub target: Vec3,
    pub span: Vec3,
    pub girth: f32,
    pub everything: bool,
    pub inside: Housed,
    /// How far a lift moves this frame, as a share of the way from whole to gone.
    pub step: f32,
    /// How far round the subject what stands before it clears.
    pub radius: Meters,
}

/// Aims the frame's clearing from the camera's rig, at the body it frames whole where there is
/// one, else at the body it follows, else where it looks, while the subject shows on the picture.
/// A host that shows the world through no rig aims the clearing itself.
pub(crate) fn aim_clearing(
    mut clearing: ResMut<Clearing>,
    time: Res<Time>,
    rig: Option<Res<CameraRig>>,
    look: Option<Res<Look>>,
    (framed, followed, shown): (Res<FramedWhole>, Res<FollowedBody>, Res<ShownStoreys>),
    window: Query<&Window, With<PrimaryWindow>>,
    camera: Query<Entity, With<WorldCamera>>,
) {
    let (Some(rig), Some(look)) = (rig, look) else {
        return;
    };
    let aimed = (|| {
        let window = window.single().ok()?;
        let camera = camera.single().ok()?;
        let body = framed.0.or(followed.0);
        let (target, span, girth) = match body {
            Some(body) => (
                (body.foot + body.top) / 2.0,
                (body.top - body.foot) / 2.0,
                body.girth,
            ),
            None => (rig.followed(), Vec3::ZERO, 0.0),
        };
        let view = rig.view(Vec2::new(
            window.resolution.width(),
            window.resolution.height(),
        ));
        view.project(target)?;
        Some(ClearingAim {
            camera,
            target,
            span,
            girth,
            everything: framed.0.is_some(),
            inside: shown.housed(),
            step: time.delta_secs() / look.clearing.fades.0.max(f32::EPSILON),
            radius: look.clearing.radius,
        })
    })();
    clearing.set_if_neq(Clearing(aimed));
}

/// How a model shown alone clears out of the camera's way, as the kernel clears the props an
/// area stands: whether what of it stands before the subject clears, and whether its box holds
/// the eye, which leaves it out of the picture whole.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct ClearedAway {
    pub clears: bool,
    pub holds_the_eye: bool,
}

/// The frame's clearing as the world's materials read it: the camera's subject from its foot to its
/// top, how far round it what stands before it clears and how far it reaches out, no way at all
/// without a clearing.
pub const CLEARING_BUFFER: Handle<ShaderBuffer> = Handle::Uuid(
    bevy::asset::uuid::Uuid::from_u128(0x5e1f_ace0_0000_4000_8000_0000_0000_010a),
    std::marker::PhantomData,
);

pub(crate) fn install_buffer(app: &mut App) {
    app.world_mut()
        .resource_mut::<Assets<ShaderBuffer>>()
        .insert(CLEARING_BUFFER.id(), buffer(&Clearing::default()))
        .expect("a uuid asset id never goes stale");
}

/// Lays the frame's clearing in the buffer the materials read: written over in place, as it keeps
/// its size, so no material is bound anew.
pub(crate) fn lay_clearing(clearing: Res<Clearing>, mut buffers: ResMut<Assets<ShaderBuffer>>) {
    if clearing.is_changed()
        && let Some(mut laid) = buffers.get_mut(&CLEARING_BUFFER)
    {
        *laid = buffer(&clearing);
    }
}

/// The clearing as the shaders read it, a `Clearing` of `clearing.wesl`: the subject's foot and
/// how far round it clears, then its top and how far it reaches out.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ClearingUniform {
    foot: Vec3,
    radius: f32,
    top: Vec3,
    girth: f32,
}

impl ClearingUniform {
    pub(crate) fn of(clearing: &Clearing) -> ClearingUniform {
        clearing
            .0
            .map_or(ClearingUniform::default(), |aim| ClearingUniform {
                foot: aim.target - aim.span,
                radius: aim.radius.0 as f32,
                top: aim.target + aim.span,
                girth: aim.girth,
            })
    }
}

fn buffer(clearing: &Clearing) -> ShaderBuffer {
    let mut laid = encase::StorageBuffer::new(Vec::<u8>::new());
    laid.write(&ClearingUniform::of(clearing))
        .expect("a clearing always fits a buffer of its own");
    ShaderBuffer::new(laid.into_inner(), RenderAssetUsages::default())
}
