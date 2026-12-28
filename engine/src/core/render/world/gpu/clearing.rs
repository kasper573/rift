//! Where this frame's props clear away for hiding the camera's subject, as the culling kernel and
//! the props' pixels read it: whom the camera follows, how far round them on the picture what
//! stands before them clears, and how far the top of the building they stand in lifts off this
//! frame. A model shown alone clears by the same rule, as its [`ClearedAway`] says.

use bevy::asset::RenderAssetUsages;
use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_resource::ExtractResource;
use bevy::render::render_resource::{ShaderType, encase};
use bevy::render::storage::ShaderBuffer;
use bevy::window::PrimaryWindow;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::ground::HousedIn;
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
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct ClearingLook {
    /// How long what the picture takes away of a building takes to fade out, or back in: its
    /// top as the subject goes in, and whoever steps where the picture doesn't show.
    pub fades: Seconds,
    /// How far round the subject a fading thing standing before them clears: a circle on the
    /// picture as wide as this where the subject stands.
    pub radius: Meters,
}

impl BodySpan {
    /// The body as it stands in the frame of `local_from_world`, whose scale is alike every way.
    pub fn in_frame(self, local_from_world: &Affine3A) -> BodySpan {
        BodySpan {
            foot: local_from_world.transform_point3(self.foot),
            top: local_from_world.transform_point3(self.top),
            girth: self.girth * local_from_world.matrix3.x_axis.length(),
        }
    }
}

/// How far the box from `low` to `high` stands in the way of the sight from `eye` of `body`, as
/// the share of the clearing's circle it clears within where it shows before the body: all of
/// it while the box comes within the body's girth of a line from the eye to the body's middle line, hiding some of the
/// body, and none once it misses every such line by twice that, standing aside however near the
/// body it shows on the picture. A body with no girth has the box all in its way or none. The
/// culling kernel judges the props an area stands by the same rule (`cull.wgsl`), as near as the
/// GPU's rounding draws it.
pub fn in_the_way(low: Vec3, high: Vec3, eye: Vec3, body: BodySpan) -> f32 {
    let missed = missed_by(low, high, eye, body);
    if body.girth <= 0.0 {
        return if missed <= 0.0 { 1.0 } else { 0.0 };
    }
    let past = ((missed - body.girth) / body.girth).clamp(0.0, 1.0);
    1.0 - past * past * (3.0 - 2.0 * past)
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
    pub inside: Option<HousedIn>,
    /// How far a lift moves this frame, as a share of the way from whole to gone.
    pub step: f32,
    /// How far round the subject what stands before it clears.
    pub radius: Meters,
}

/// Aims the frame's clearing from the camera's rig, at the body it frames whole where there is
/// one, else at the body it follows, else where it looks, while the subject shows on the picture.
/// A host that shows the world through no [`WorldCamera`] aims the clearing itself.
pub(crate) fn aim_clearing(
    mut clearing: ResMut<Clearing>,
    time: Res<Time>,
    rig: Option<Res<CameraRig>>,
    look: Option<Res<Look>>,
    (framed, followed, shown): (Res<FramedWhole>, Res<FollowedBody>, Res<ShownStoreys>),
    window: Query<&Window, With<PrimaryWindow>>,
    camera: Query<Entity, With<WorldCamera>>,
) {
    let (Some(rig), Some(look), Ok(camera)) = (rig, look, camera.single()) else {
        return;
    };
    let aimed = (|| {
        let window = window.single().ok()?;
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

impl ClearingAim {
    /// The body the frame clears round, from its foot to its top.
    pub fn body(&self) -> BodySpan {
        BodySpan {
            foot: self.target - self.span,
            top: self.target + self.span,
            girth: self.girth,
        }
    }
}

/// How a model shown alone clears out of the camera's way, as the kernel clears the props an
/// area stands: how far it stands in the way of the subject, the share of the circle round them it
/// clears within (see [`in_the_way`]), and whether its box holds the eye, which leaves it out
/// of the picture whole.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct ClearedAway {
    pub in_the_way: f32,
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

/// How far a sight line from `eye` to `body`'s middle line passes outside the box from `low` to
/// `high` at the nearest, each way along the box's axes, the farthest of them: 0 or less where one
/// crosses it. How far a point lies outside a box is convex over the lines' triangle, and so is
/// its least across each slice of it as far from the eye toward the body: it is found by narrowing
/// in on the nearest slice, and across it the nearest point, as the kernel does.
fn missed_by(low: Vec3, high: Vec3, eye: Vec3, body: BodySpan) -> f32 {
    let middle = (low + high) / 2.0;
    let half = (high - low) / 2.0;
    let reach = Vec3::splat(2.0 * body.girth.max(0.0));
    let lowest = eye.min(body.foot).min(body.top);
    let highest = eye.max(body.foot).max(body.top);
    if (lowest - reach).cmpgt(high).any() || (highest + reach).cmplt(low).any() {
        return f32::INFINITY;
    }
    let outside = |point: Vec3| ((point - middle).abs() - half).max_element();
    let across = |share: f32| {
        move |toward: f32| {
            let to = body.foot + (body.top - body.foot) * toward;
            outside(eye + (to - eye) * share)
        }
    };
    nearest(|share| nearest(across(share)))
}

/// How many times [`nearest`] narrows its span, each time to the golden ratio's share of it.
const NARROWINGS: u32 = 24;

/// The least `convex` takes between 0 and 1, narrowed in on by golden section.
fn nearest(convex: impl Fn(f32) -> f32) -> f32 {
    let golden = (5f32.sqrt() - 1.0) / 2.0;
    let (mut from, mut to) = (0.0, 1.0);
    let mut left = to - golden * (to - from);
    let mut right = from + golden * (to - from);
    let (mut at_left, mut at_right) = (convex(left), convex(right));
    for _ in 0..NARROWINGS {
        if at_left <= at_right {
            to = right;
            right = left;
            at_right = at_left;
            left = to - golden * (to - from);
            at_left = convex(left);
        } else {
            from = left;
            left = right;
            at_left = at_right;
            right = from + golden * (to - from);
            at_right = convex(right);
        }
    }
    at_left.min(at_right).min(convex(0.0)).min(convex(1.0))
}

fn buffer(clearing: &Clearing) -> ShaderBuffer {
    let mut laid = encase::StorageBuffer::new(Vec::<u8>::new());
    laid.write(&ClearingUniform::of(clearing))
        .expect("a clearing always fits a buffer of its own");
    ShaderBuffer::new(laid.into_inner(), RenderAssetUsages::default())
}
