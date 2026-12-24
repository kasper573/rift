//! Whether something standing on the ground shows to the camera, or lies behind what is built, a
//! prop or a rise of the ground.

use bevy::math::DVec3;
use engine::core::content::Content;
use engine::core::math::{Pos, Rect};
use engine::core::render::origin::WorldRay;
use engine::core::units::Meters;
use engine::systems::area::Area;
use engine::systems::build::TurnedBox;

use super::camera::AreaCanvas;

/// What may stand between the camera and a stretch of ground.
pub(super) struct InTheWay<'a> {
    canvas: &'a AreaCanvas,
    eye: DVec3,
    boxes: Vec<TurnedBox>,
}

impl<'a> InTheWay<'a> {
    /// What stands on `area` near enough `ground` to hide what is on it.
    pub fn of(
        canvas: &'a AreaCanvas,
        content: &Content,
        area: &Area,
        ground: Rect<Meters>,
    ) -> InTheWay<'a> {
        let heights = canvas.ground();
        let (at, over) = canvas.camera.eye(heights);
        let eye = DVec3::new(at.x, heights.height_at(at).0 + over.0, at.y);
        let near = ground.inflate(HIDES_WITHIN.0, HIDES_WITHIN.0);
        let built = (area.built.stood())
            .filter(|(_, piece)| near.contains(piece.at))
            .map(|(_, piece)| TurnedBox::of_piece(piece));
        let props = area.props_within(near);
        let props = (props.iter())
            .filter_map(|prop| TurnedBox::of_prop(content, prop, heights.height_at(prop.at)));
        InTheWay {
            canvas,
            eye,
            boxes: built.chain(props).collect(),
        }
    }

    /// Whether anything hides the foot or the head of what stands `tall` high at `at`.
    pub fn hides(&self, at: Pos<Meters>, tall: Meters) -> bool {
        let foot = self.canvas.ground().height_at(at).0;
        [CLEAR_OF_GROUND.0, tall.0].into_iter().any(|over| {
            let to = DVec3::new(at.x, foot + over, at.y);
            self.behind_a_rise(to) || self.behind_a_box(to)
        })
    }

    fn behind_a_rise(&self, to: DVec3) -> bool {
        (1..GROUND_STEPS).any(|step| {
            let on = to.lerp(self.eye, f64::from(step) / f64::from(GROUND_STEPS));
            self.canvas.ground().height_at(Pos::new(on.x, on.z)).0 > on.y
        })
    }

    fn behind_a_box(&self, to: DVec3) -> bool {
        let away = self.eye.distance(to);
        let ray = WorldRay {
            origin: self.eye,
            direction: (to - self.eye) / away,
        };
        let enters = |stands: &TurnedBox| stands.entered_by(ray);
        (self.boxes.iter())
            .filter_map(enters)
            .any(|along| along < away)
    }
}

/// How far from what it hides something may stand.
const HIDES_WITHIN: Meters = Meters(40.0);

/// How far over the ground the foot of what stands is looked for: the ground and the floor under
/// it would hide the point where it touches them.
const CLEAR_OF_GROUND: Meters = Meters(0.2);

/// How many times the ground is measured on the way to the eye.
const GROUND_STEPS: u32 = 64;
