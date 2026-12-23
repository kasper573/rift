//! Bodies stood off screen as the game stands them: dressed in what the body has on of itself, posed in a
//! clip of its own or in its stance's idle, and holding its items in its hands.

use std::collections::BTreeMap;

use bevy::prelude::*;
use engine::core::content::Content;
use engine::core::render::world::body;
use engine::core::render::world::layers::Layered;
use engine::core::render::world::mannequin::mannequin;
use engine::core::render::world::plumb::Plumb;
use engine::core::render::world::shine::HeldPiece;
use engine::core::units::Seconds;
use engine::systems::actor::layering::{self, HandHold, Layering};
use engine::systems::actor::model::ActorModel;
use engine::systems::actor::skeleton::ClipName;
use engine::systems::actor::stance::{self, HandIndex, StanceId};
use engine::systems::actor::{
    Action, Appearance, BodyDef, BodyId, Motion, Pose, appearance, render,
};
use engine::systems::area::PropId;
use engine::systems::area::scenery::ShowsProp;
use engine::systems::item::{ItemDef, PropHold, Wear};

/// How a body stands: which by its path, the items in its hands by theirs, hand by hand, and
/// the clip it plays, its stance's idle unless given, held at `moment` or played on a loop.
pub struct Posed<'a> {
    pub body: &'a str,
    pub held: &'a [Option<String>],
    pub clip: Option<&'a ClipName>,
    pub moment: Option<Seconds>,
}

/// A body stood: its rig, and the props that hang from its hands once its joints stand.
pub struct Body {
    pub rig: Entity,
    body: BodyId,
    stance: Option<StanceId>,
    props: Vec<Prop>,
    hung: bool,
}

struct Prop {
    hand: HandIndex,
    joint: String,
    look: PropId,
    transform: Transform,
    plumb: Option<Plumb>,
    hold: Option<PropHold>,
}

/// Stands a body of `posed` at `placed`.
pub fn stand(world: &mut World, content: &Content, posed: &Posed, placed: Transform) -> Body {
    let body_id = content
        .by_path::<BodyDef>(posed.body)
        .unwrap_or_else(|| panic!("no body {}", posed.body));
    let model = loaded(content, body_id);
    let held: BTreeMap<HandIndex, _> = posed
        .held
        .iter()
        .enumerate()
        .filter_map(|(hand, item)| {
            let item = item.as_ref()?;
            let id = content
                .by_path::<ItemDef>(item)
                .unwrap_or_else(|| panic!("no item {item}"));
            Some((HandIndex(hand as u8), id))
        })
        .collect();
    let stance = stance::of_hands(content, &held);
    let built = model.rig();
    let played = match posed.clip {
        Some(clip) => built
            .played(clip)
            .unwrap_or_else(|| panic!("{} plays no clip {clip}", posed.body)),
        None => model.standing_clip(stance, &Motion::Action(Action::Idle), Pose::Idle),
    };
    let made = render::rig_clip(world, built, played);
    let mut mannequin = mannequin(world, made);
    mannequin.hold(posed.moment);
    let look = appearance::look(content, &Appearance::of(body_id), &BTreeMap::new());
    let figure = model.dressed(&look);
    let rig = world.spawn((placed, Visibility::default(), mannequin)).id();
    body::dress(world, rig, &figure);
    let hung = render::hung(content, model, &held);
    for item in held.values() {
        assert!(
            hung.values().any(|hanging| hanging == item),
            "{} holds {} in no hand: list it for every hand its stance holds it with",
            posed.body,
            item.path(content)
        );
    }
    let props = hung
        .into_iter()
        .filter_map(|(hand, item)| {
            let (_, grip) = item.get(content).wear(content).and_then(Wear::grasp)?;
            let at = model.hands().get(hand.index())?;
            Some(Prop {
                hand,
                joint: at.joint.0.clone(),
                look: item.get(content).look(content)?,
                transform: render::held_at(model, at, grip),
                plumb: render::plumb_from(model, at, grip),
                hold: grip.hold,
            })
        })
        .collect();
    Body {
        rig,
        body: body_id,
        stance,
        props,
        hung: false,
    }
}

impl Body {
    pub fn model<'c>(&self, content: &'c Content) -> &'c ActorModel {
        loaded(content, self.body)
    }

    /// Hangs the body's props under their joints and puts its layers on, once its scene has
    /// spawned the joints and every part of it shows: whether it has.
    pub fn hang(&mut self, world: &mut World, content: &Content) -> bool {
        if self.hung {
            return true;
        }
        let model = loaded(content, self.body);
        let Some(joints) = world
            .get::<body::Body>(self.rig)
            .map(|body| body.joints().clone())
        else {
            return false;
        };
        let tree = &model.rig().tree;
        let rigged = tree
            .joints()
            .all(|joint| joints.contains_key(&tree.nodes[joint].name));
        let dressed = world
            .get::<Children>(self.rig)
            .into_iter()
            .flatten()
            .filter(|child| world.get::<WorldAssetRoot>(**child).is_some())
            .all(|skin| world.get::<Visibility>(*skin) != Some(&Visibility::Hidden));
        if !rigged || !dressed {
            return false;
        }
        for prop in &self.props {
            let Some(&joint) = joints.get(&prop.joint) else {
                continue;
            };
            let mut hung = world.spawn((
                HeldPiece(self.rig),
                ShowsProp(prop.look),
                prop.transform,
                Visibility::default(),
                ChildOf(joint),
            ));
            if let Some(plumb) = prop.plumb {
                hung.insert(plumb);
            }
        }
        if let Some((layered, layering)) = layering::layered(model, &joints) {
            world.entity_mut(self.rig).insert((layered, layering));
        }
        self.hung = true;
        true
    }
}

/// Drives each body's layers as the game drives an idle body holding its props.
pub fn drive<'b>(world: &mut World, bodies: impl IntoIterator<Item = &'b Body>) {
    for standing in bodies {
        let holding: Vec<HandHold> = standing
            .props
            .iter()
            .map(|prop| (prop.hand, prop.hold))
            .collect();
        if let Ok((mut layered, layering)) = world
            .query::<(&mut Layered, &Layering)>()
            .get_mut(world, standing.rig)
        {
            layering::drive(
                &mut layered,
                layering,
                Action::Idle,
                Pose::Idle,
                standing.stance,
                &holding,
                false,
            );
        }
    }
}

fn loaded(content: &Content, body: BodyId) -> &ActorModel {
    ActorModel::loaded(content, body)
        .unwrap_or_else(|| panic!("{} did not build", body.path(content)))
}
