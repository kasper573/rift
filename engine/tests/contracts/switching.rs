use bevy::prelude::*;
use engine::core::math::Pos;
use engine::core::render::Look;
use engine::core::time::UnixMillis;
use engine::core::units::{Meters, Seconds, Storey};
use engine::core::vfx::{VfxId, VfxInstance, VfxParams, VfxPart, VfxSite};
use engine::systems::identity::{self, ClientIdentityPlugin, Lingering, Names};
use engine::systems::movement::{Position, RenderPosition};
use engine::systems::player::session::{self, ClientSessionPlugin, MyClient};
use engine::systems::player::{ClientId, PlayedBy};

/// While a client switches worlds (its own character gone from the one it was in, not yet come
/// in the next), what the server despawns keeps being shown as it was, and what the next world
/// replicates under the same name takes it over, figure and all, so the view never gaps. What
/// the next world doesn't replicate goes once the character is back; and outside a switch, a
/// despawn is a despawn, that frame.
#[test]
fn what_comes_back_under_its_name_while_the_client_switches_worlds_keeps_its_depiction_and_the_rest_goes()
 {
    let mut app = client();
    let mut names = Names::for_world(0);
    let (me, brute, gone, stray) = (names.give(), names.give(), names.give(), names.give());
    let world = app.world_mut();
    let hero = world
        .spawn((
            me,
            PlayedBy { client: MINE },
            RenderPosition(Pos::new(1.0, 2.0), Storey::GROUND),
        ))
        .id();
    let figure = world.spawn(ChildOf(hero)).id();
    let other = world
        .spawn((brute, RenderPosition(Pos::new(3.0, 4.0), Storey::GROUND)))
        .id();
    let left_behind = world
        .spawn((gone, RenderPosition(Pos::new(7.0, 8.0), Storey::GROUND)))
        .id();
    vanish(world, other);
    vanish(world, left_behind);
    vanish(world, hero);
    app.update();
    let world = app.world_mut();
    assert_eq!(
        shown(world),
        3,
        "all keep being shown while the character is away"
    );

    let hero_back = world.spawn((me, PlayedBy { client: MINE })).id();
    let brute_back = world.spawn(brute).id();
    app.update();
    let world = app.world_mut();
    assert_eq!(played_back(world, hero_back), Some(Pos::new(1.0, 2.0)));
    assert_eq!(
        world.get::<ChildOf>(figure).map(ChildOf::parent),
        Some(hero_back),
        "the figure follows its character"
    );
    assert_eq!(played_back(world, brute_back), Some(Pos::new(3.0, 4.0)));
    assert_eq!(
        shown(world),
        2,
        "nothing stands in for anything any more, and what the next world doesn't replicate goes"
    );
    assert!(world.get_entity(hero).is_err() && world.get_entity(other).is_err());

    let passerby = world
        .spawn((stray, RenderPosition(Pos::new(5.0, 6.0), Storey::GROUND)))
        .id();
    vanish(world, passerby);
    app.update();
    assert_eq!(
        shown(app.world_mut()),
        2,
        "a despawn outside a switch goes at once"
    );
}

/// An area's world names its entities from its own pool, so the character a player arrives as
/// is no entity of the world they left. What stood for them there fades where it stood, and
/// is no longer theirs. Once it has faded it is gone, on a client that draws nothing as well.
/// A vfx never fades so: it is gone when its server ends it.
#[test]
fn the_character_a_world_replicates_is_the_clients_own_while_the_one_it_left_fades() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ClientSessionPlugin));
    app.insert_resource(MyClient(Some(MINE)));
    app.insert_resource(Look {
        presence_fades: Seconds(1.0),
        ..testkit::look()
    });
    let (mut left, mut entered) = (Names::for_world(0), Names::for_world(1));
    let world = app.world_mut();
    let hero = world
        .spawn((
            left.give(),
            PlayedBy { client: MINE },
            Position::at(Pos::new(1.0, 2.0)),
        ))
        .id();
    app.update();
    assert_eq!(session::me(app.world()), Some(hero));

    let world = app.world_mut();
    let stars = world
        .spawn((
            left.give(),
            Position::at(Pos::new(1.0, 2.0)),
            VfxInstance {
                vfx: VfxId::new(0),
                site: VfxSite::Actor(hero),
                part: VfxPart::Whole,
                params: VfxParams::default(),
                dealer: None,
                heading: None,
                started: UnixMillis(0),
                until: None,
                storey: Storey::GROUND,
            },
        ))
        .id();
    vanish(world, stars);
    vanish(world, hero);
    let arrived = world
        .spawn((
            entered.give(),
            PlayedBy { client: MINE },
            Position::at(Pos::new(5.0, 6.0)),
        ))
        .id();
    for _ in 0..3 {
        app.update();
        assert_eq!(session::me(app.world()), Some(arrived));
    }
    assert_eq!(
        shown(app.world_mut()),
        1,
        "what was left behind is still fading where it stood, and the vfx on it is gone"
    );
    app.world_mut()
        .resource_mut::<Time<Virtual>>()
        .advance_by(std::time::Duration::from_secs(2));
    app.update();
    assert_eq!(shown(app.world_mut()), 0, "what has faded out is gone");
}

const MINE: ClientId = ClientId(1);

fn client() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, ClientIdentityPlugin));
    app.insert_resource(MyClient(Some(MINE)));
    app
}

/// A server's despawn, as the client lands it.
fn vanish(world: &mut World, entity: Entity) {
    identity::vanish(world.entity_mut(entity));
}

fn played_back(world: &World, entity: Entity) -> Option<Pos<Meters>> {
    world
        .get::<RenderPosition>(entity)
        .map(|position| position.0)
}

/// How many depictions the client shows: entities with a played-back position, stand-ins among
/// them.
fn shown(world: &mut World) -> usize {
    world
        .query_filtered::<(), Or<(With<RenderPosition>, With<Lingering>)>>()
        .iter(world)
        .count()
}
