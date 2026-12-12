use bevy_ecs::prelude::*;
use bevy_time::Time;

use crate::core::content::Content;
use crate::core::interpolate::{Jumps, Predicted};
use crate::core::math::{Offset, Pos};
use crate::core::text::LineText;
use crate::core::units::{Meters, Radians, Seconds};
use crate::systems::actor::render::RenderActor;
use crate::systems::actor::{Action, Actor};
use crate::systems::area::AreaWalk;
use crate::systems::movement::displace::Displacement;
use crate::systems::movement::{
    HeardMove, MoveRequest, MoveSeq, MoveTarget, Path, Position, RenderPosition, WalkLimits,
    gait_of, plan_on, speed_of, walk, walk_of,
};
use crate::systems::player::{commands_locked, session};
use crate::systems::stat;
use crate::systems::status::{Attempt, traits};

/// Asks the server to walk the client's own character to `goal`, and sets off on screen at once
/// rather than a round trip later, when the server's walk shows up. A goal the walk already passes
/// carries the walk on to its end: asking again along the way keeps a walk going, so asking for
/// every point of a line as the walk crosses them walks it exactly as asking once for its end does.
/// Refused, in the game's words, while a ban the character holds stops it moving: nothing is
/// asked then, and nothing either while a dash or a leap is taking the character.
pub fn request_walk(world: &mut World, goal: Pos<Meters>) -> Result<(), LineText> {
    let Some(me) = predicted_character(world) else {
        return Ok(());
    };
    if world.get::<Displacement>(me).is_some() {
        return Ok(());
    }
    if let Some(refusal) = traits::refused(world, me, Attempt::Move) {
        return Err(refusal);
    }
    let free = !stat::is_dead(world, me) && !commands_locked(world, me);
    let content = world.resource::<Content>().clone();
    let limits = WalkLimits::of(&content);
    let ground = walk_of(&content, world, me);
    let Some(mut stride) = world.get_mut::<Stride>(me) else {
        return Ok(());
    };
    let goal = stride.end_through(goal);
    if !limits.may_head(stride.at, goal) {
        return Ok(());
    }
    stride.sent = MoveSeq(stride.sent.0 + 1);
    let seq = stride.sent;
    if free && let Some(ground) = ground {
        stride.head_for(&ground, limits, goal);
    }
    world.write_message(MoveRequest { pos: goal, seq });
    Ok(())
}

/// The client's own character as it walks on screen. It runs ahead of the server, which hears of
/// each walk a trip over the network later, but it plans and walks the same way, so a walk the
/// client asked for looks on screen as it plays out on the server, only sooner. The server stays the
/// authority: once it has heard every request sent, the stride heads wherever the server's walk
/// goes, which is where the stride was going anyway unless the server sent the character elsewhere.
#[derive(Component)]
pub(super) struct Stride {
    at: Pos<Meters>,
    path: Path,
    target: Option<Pos<Meters>>,
    facing: Radians,
    /// The latest [`MoveRequest`] sent for this character, to compare with its [`HeardMove`].
    sent: MoveSeq,
    /// The server's count of the times it put the character somewhere when the stride last
    /// looked.
    put: Jumps,
}

/// Shows the client's own character where its [`Stride`] has walked it, turned and posed as it
/// walks or, standing, as the server has it stand.
pub fn walk_ahead(world: &mut World) {
    let Some(me) = predicted_character(world) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let limits = WalkLimits::of(&content);
    let (Some(server), Some(ground)) = (
        world.get::<Position>(me).cloned(),
        walk_of(&content, world, me),
    ) else {
        return;
    };
    let heard = world
        .get::<HeardMove>(me)
        .map_or(MoveSeq::default(), |heard| heard.0);
    let server_goal = world.get::<MoveTarget>(me).map(|target| target.pos);
    let alive = !stat::is_dead(world, me)
        && world.get::<Displacement>(me).is_none()
        && traits::barring(world, me, Attempt::Move).is_none();
    let speed = speed_of(world, me);
    let gait = gait_of(world, me, speed);
    let dt = Seconds(world.resource::<Time>().delta_secs());
    let shown = world
        .get::<Actor>(me)
        .map(|actor| (actor.facing, actor.action));
    let Some(mut stride) = world.get_mut::<Stride>(me) else {
        return;
    };
    stride.track(&server);
    let heading = if alive {
        if heard >= stride.sent {
            stride.follow(&ground, limits, server_goal, server.pos);
        }
        stride.advance(speed * dt)
    } else {
        stride.snap(server.pos);
        None
    };
    let pose = stride.pose(heading, gait, shown);
    let at = stride.at;
    if let Some(mut render) = world.get_mut::<RenderPosition>(me) {
        render.0 = at;
    }
    if let Some(mut render) = world.get_mut::<RenderActor>(me) {
        *render = pose;
    }
}

impl Stride {
    fn new(server: &Position, facing: Radians) -> Stride {
        Stride {
            at: server.pos,
            path: Path::default(),
            target: None,
            facing,
            sent: MoveSeq::default(),
            put: server.put(),
        }
    }

    /// Where a walk through `goal` ends: at the stride's own end when `goal` lies on the way to it.
    fn end_through(&self, goal: Pos<Meters>) -> Pos<Meters> {
        match self.target {
            Some(end) if self.path.passes(self.at, goal) => end,
            _ => goal,
        }
    }

    /// Plans the walk to `goal` as the server does, returning whether it found a way there.
    fn head_for(&mut self, ground: &AreaWalk, limits: WalkLimits, goal: Pos<Meters>) -> bool {
        match plan_on(ground, limits, self.at, Some(&self.path), goal) {
            Some(corners) => {
                self.path = Path { corners };
                self.target = Some(goal);
                true
            }
            None => {
                self.halt();
                false
            }
        }
    }

    fn halt(&mut self) {
        self.path = Path::default();
        self.target = None;
    }

    /// Heads where the server's walk ends, or with none, where the server has the character stand.
    fn follow(
        &mut self,
        ground: &AreaWalk,
        limits: WalkLimits,
        server_goal: Option<Pos<Meters>>,
        server: Pos<Meters>,
    ) {
        let goal = server_goal.unwrap_or(server);
        if self.target.unwrap_or(self.at) == goal {
            return;
        }
        if !self.head_for(ground, limits, goal) {
            self.snap(server);
        }
    }

    /// Shows the character where the server put it, should it have jumped: walking there would only
    /// show a walk that never happened.
    fn track(&mut self, server: &Position) {
        if std::mem::replace(&mut self.put, server.put()) != server.put() {
            self.snap(server.pos);
        }
    }

    fn snap(&mut self, to: Pos<Meters>) {
        self.at = to;
        self.halt();
    }

    fn advance(&mut self, distance: Meters) -> Option<Offset<Meters>> {
        let (reached, heading) = walk(&mut self.at, &self.path.corners, distance);
        let left = self.path.corners.len() - reached;
        self.path.corners.truncate(left);
        if left == 0 {
            self.target = None;
        }
        heading
    }

    /// The stride's own walking pose, unless the server shows the character doing something walking
    /// can't: a swing or a death shows as soon as the server's word of it arrives. Standing, the
    /// character is turned and posed as the server has it stand, so it faces whom it talks to; a
    /// walk the server still shows is one the stride has already finished, and turns nothing.
    fn pose(
        &mut self,
        heading: Option<Offset<Meters>>,
        gait: Action,
        shown: Option<(Radians, Action)>,
    ) -> RenderActor {
        match (heading, shown) {
            (_, Some((facing, action @ (Action::Attack | Action::Dead)))) => {
                RenderActor { facing, action }
            }
            (Some(step), _) => {
                self.facing = Radians::of(step);
                RenderActor {
                    facing: self.facing,
                    action: gait,
                }
            }
            (None, shown) => {
                let standing = shown.filter(|(_, action)| !action.moves());
                if let Some((facing, _)) = standing {
                    self.facing = facing;
                }
                RenderActor {
                    facing: self.facing,
                    action: standing.map_or(Action::Idle, |(_, action)| action),
                }
            }
        }
    }
}

fn predicted_character(world: &mut World) -> Option<Entity> {
    let me = session::my_character(world)?.id();
    if !world.entity(me).contains::<Stride>() {
        let server = world.get::<Position>(me)?.clone();
        let actor = world.get::<Actor>(me)?;
        let pose = RenderActor {
            facing: actor.facing,
            action: actor.action,
        };
        world.entity_mut(me).insert((
            Stride::new(&server, pose.facing),
            Predicted,
            RenderPosition(server.pos),
            pose,
        ));
    }
    Some(me)
}
