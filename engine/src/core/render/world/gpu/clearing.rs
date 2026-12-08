//! Where this frame's props clear away for hiding the camera's subject, as the culling kernel and
//! the props' pixels read it: whom the camera follows, how far a fade moves this frame, and the
//! circle round the subject on the picture that a prop in the way clears.

use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_resource::ExtractResource;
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
