use bevy_ecs::message::{MessageCursor, Messages};
use bevy_ecs::prelude::*;
use bevy_replication::ToClient;
use engine::core::audio::playback::SfxDef;
use engine::core::content::Content;
use engine::core::math::{Offset, Pos};
use engine::core::time::WallClock;
use engine::core::units::Seconds;
use engine::core::vfx::{VfxDef, VfxInstance, VfxSite};
use engine::systems::area::{AreaDef, Place, vfx};
use engine::systems::combat::{self, Attitude, Blow};
use engine::systems::movement::{self, position};
use engine::systems::notification::pop::PopSubject;
use engine::systems::notification::{NotificationKind, SoundPlayed};
use engine::systems::npc::{self, NpcDef};
use engine::systems::player::snapshot::{CharacterSnapshot, JoinAs, JoinOrigin};
use engine::systems::shield::{self, Shielded};
use engine::systems::stat::{self, StatKind, Vital};
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::{actor, region};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, path};

#[test]
fn shields_of_different_statuses_add_up() {
    let (mut sim, player, _) = yard();
    put(&mut sim, player, "warded", 20.0, Some(25.0));
    put(&mut sim, player, "ironbark", 1.0, Some(20.0));
    assert_eq!(
        shield_of(&sim, player),
        50.0,
        "two statuses are two shields"
    );
    strike(&mut sim, player, 5.0);
    assert_eq!(
        shield_of(&sim, player),
        45.0,
        "the total is what is left of each"
    );
    let most = stat::max_health(&sim.world, player);
    put(&mut sim, player, "mighty", 1.0, Some(10.0));
    assert_eq!(
        (
            shield_of(&sim, player),
            stat::max_health(&sim.world, player)
        ),
        (45.0, most * 1.5),
        "a share of max health neither counts a shield nor grows it"
    );
}

#[test]
fn the_same_status_put_on_again_starts_over_at_its_new_amount() {
    let (mut sim, player, _) = yard();
    put(&mut sim, player, "warded", 20.0, Some(25.0));
    strike(&mut sim, player, 14.0);
    assert_eq!(shield_of(&sim, player), 6.0);
    put(&mut sim, player, "warded", 20.0, Some(25.0));
    assert_eq!(
        shield_of(&sim, player),
        20.0,
        "what was left is not added to it"
    );
    put(&mut sim, player, "warded", 12.0, Some(25.0));
    assert_eq!(
        shield_of(&sim, player),
        12.0,
        "a weaker one put on again replaces what was left of a stronger one"
    );
}

#[test]
fn a_blow_spends_the_shield_soonest_to_end_first_and_a_spent_one_ends_its_status() {
    let (mut sim, player, _) = yard();
    put(&mut sim, player, "stoneshell", 1.0, None);
    put(&mut sim, player, "ironbark", 1.0, Some(20.0));
    put(&mut sim, player, "warded", 20.0, Some(5.0));
    assert_eq!(
        left(&sim, player),
        vec![("warded", 20.0), ("ironbark", 30.0), ("stoneshell", 60.0)],
        "the soonest to end first, one with no end last"
    );
    strike(&mut sim, player, 25.0);
    sim.run(0.2);
    assert_eq!(
        left(&sim, player),
        vec![("ironbark", 25.0), ("stoneshell", 60.0)],
        "what the first can't cover goes on to the next, and a spent shield's status ends at once"
    );
    assert!(!carries(&sim, player, "warded"));
    let health = stat::current_health(&sim.world, player);
    strike(&mut sim, player, 100.0);
    assert_eq!(shield_of(&sim, player), 0.0);
    assert_eq!(
        stat::current_health(&sim.world, player),
        health - 15.0,
        "what no shield covers reaches health"
    );

    let (mut sim, player, _) = yard();
    cast(&mut sim, player, "warded", 20.0, Some(20.0));
    cast(&mut sim, player, "ironbark", 1.0, Some(20.0));
    sim.run(0.2);
    strike(&mut sim, player, 10.0);
    assert_eq!(
        left(&sim, player),
        vec![("warded", 10.0), ("ironbark", 30.0)],
        "among shields that end at once, the one taken first goes first"
    );
}

#[test]
fn a_timed_shield_ends_at_its_time_and_one_with_no_end_holds_until_broken() {
    let (mut sim, player, _) = yard();
    put(&mut sim, player, "ironbark", 1.0, Some(2.0));
    put(&mut sim, player, "stoneshell", 1.0, None);
    sim.later(60.0);
    assert!(
        !carries(&sim, player, "ironbark"),
        "a timed shield ends at its time, unused or not"
    );
    assert_eq!(shield_of(&sim, player), 60.0);
    strike(&mut sim, player, 59.0);
    sim.later(600.0);
    assert_eq!(shield_of(&sim, player), 1.0, "one with no end holds");
    strike(&mut sim, player, 1.0);
    sim.run(0.2);
    assert!(
        !carries(&sim, player, "stoneshell"),
        "until its last point is gone"
    );
}

#[test]
fn a_spent_shield_ends_its_status_unless_the_status_stays() {
    let (mut sim, player, _) = yard();
    let armor = stat::effective(&sim.world, player, StatKind::Armor);
    put(&mut sim, player, "guarded", 15.0, Some(30.0));
    strike(&mut sim, player, 40.0);
    sim.run(0.2);
    assert!(
        carries(&sim, player, "guarded"),
        "a status that stays lives out its time with an empty shield"
    );
    assert_eq!(shield_of(&sim, player), 0.0);
    assert_eq!(
        stat::effective(&sim.world, player, StatKind::Armor),
        armor + 10.0,
        "and keeps the rest of what it holds"
    );
    assert!(
        sim.world.get::<Shielded>(player).is_none(),
        "an empty shield is no shield"
    );
}

#[test]
fn a_strip_takes_a_share_of_every_shield_or_points_in_the_order_blows_spend_them() {
    let (mut sim, _, dummy) = yard();
    put(&mut sim, dummy, "warded", 20.0, Some(10.0));
    put(&mut sim, dummy, "ironbark", 1.0, Some(20.0));
    put(&mut sim, dummy, "stoneshell", 1.0, None);
    sim.forget_notified();

    put(&mut sim, dummy, "stripping_half", 1.0, None);
    assert_eq!(
        left(&sim, dummy),
        [("warded", 10.0), ("ironbark", 15.0), ("stoneshell", 30.0)],
        "a share strips that much of every shield"
    );
    assert_eq!(
        stripped(&mut sim),
        ["55"],
        "and pops all it took as one number"
    );

    put(&mut sim, dummy, "stripping_thirty", 1.0, None);
    assert_eq!(
        left(&sim, dummy),
        [("stoneshell", 25.0)],
        "points strip the shields in the order blows spend them"
    );
    assert!(
        !carries(&sim, dummy, "warded") && !carries(&sim, dummy, "ironbark"),
        "and a shield stripped bare ends its status"
    );
    assert_eq!(stripped(&mut sim), ["30"]);
    assert_eq!(
        stat::current(&sim.world, dummy, Vital::Health),
        100.0,
        "a strip takes no health"
    );
}

#[test]
fn a_shield_travels_and_is_saved_with_what_is_left_of_it() {
    let (mut sim, player, _) = yard();
    put(&mut sim, player, "warded", 20.0, Some(60.0));
    strike(&mut sim, player, 8.0);
    let content = sim.world.resource::<Content>().clone();

    let mut field = served(&content, "field");
    let arrived = sim.cross(player, &mut field, Pos::new(3.0, 3.0));
    field.run(0.5);
    assert_eq!(
        shield_of(&field, arrived),
        12.0,
        "walking through a door neither refills it nor loses it"
    );

    let snapshot = CharacterSnapshot::of_live(&field.world, arrived).expect("a character");
    let mut again = served(&content, "yard");
    let back = rejoin(&mut again, snapshot);
    again.run(0.5);
    assert_eq!(
        shield_of(&again, back),
        12.0,
        "signing out and in neither refills it nor loses it"
    );
}

#[test]
fn an_actor_is_shielded_or_not_once_a_tick_with_one_moment_for_each_change() {
    let (mut sim, player, dummy) = yard();
    let mut heard = MessageCursor::<ToClient<SoundPlayed>>::default();
    let mut watch = |sim: &mut Sim, actor: Entity, case: &str, shielded: bool, moments: &[&str]| {
        let sounds = listen(sim, &mut heard, 1.2);
        assert_eq!(
            sim.world.get::<Shielded>(actor).is_some(),
            shielded,
            "{case}: shielded"
        );
        assert_eq!(
            sheens(sim, actor),
            usize::from(shielded),
            "{case}: one lasting look while shielded"
        );
        let mut played = played(sim, actor);
        played.sort_unstable();
        let mut wanted: Vec<&str> = moments.to_vec();
        wanted.sort_unstable();
        assert_eq!(played, wanted, "{case}: moments played");
        let wanted: Vec<&str> = ["shield_gained", "shield_lost"]
            .into_iter()
            .filter(|sound| moments.contains(sound))
            .collect();
        assert_eq!(sounds, wanted, "{case}: sounds sent");
    };

    cast(&mut sim, player, "warded", 20.0, Some(25.0));
    watch(&mut sim, player, "gained", true, &["shield_gained"]);
    cast(&mut sim, player, "ironbark", 1.0, Some(20.0));
    watch(&mut sim, player, "a second shield", true, &[]);
    cast(&mut sim, player, "warded", 20.0, Some(25.0));
    watch(
        &mut sim,
        player,
        "the only shield's status cast again",
        true,
        &[],
    );
    strike(&mut sim, player, 35.0);
    watch(
        &mut sim,
        player,
        "a blow breaks one of two",
        true,
        &["shield_absorbed"],
    );

    strike(&mut sim, player, 1000.0);
    cast(&mut sim, player, "warded", 20.0, Some(25.0));
    watch(
        &mut sim,
        player,
        "the last broken as a new one is cast",
        true,
        &[],
    );
    strike(&mut sim, player, 1000.0);
    watch(&mut sim, player, "lost to a blow", false, &["shield_lost"]);

    cast(&mut sim, player, "warded", 20.0, Some(25.0));
    sim.tick();
    strike(&mut sim, player, 1000.0);
    watch(
        &mut sim,
        player,
        "gained and broken in one tick",
        false,
        &[],
    );

    cast(&mut sim, player, "ironbark", 1.0, Some(2.0));
    watch(&mut sim, player, "gained again", true, &["shield_gained"]);
    watch(
        &mut sim,
        player,
        "its time runs out",
        false,
        &["shield_lost"],
    );

    cast(&mut sim, player, "stoneshell", 1.0, None);
    watch(
        &mut sim,
        player,
        "one with no end",
        true,
        &["shield_gained"],
    );
    let stoneshell = sim.id::<StatusEffectDef>("stoneshell");
    status::remove(&mut sim.world, player, stoneshell);
    watch(
        &mut sim,
        player,
        "its status removed",
        false,
        &["shield_lost"],
    );

    cast(&mut sim, dummy, "stoneshell", 1.0, None);
    cast(&mut sim, dummy, "warded", 20.0, None);
    watch(
        &mut sim,
        dummy,
        "a monster gains two at once",
        true,
        &["shield_gained"],
    );
    strike(&mut sim, dummy, 100_000.0);
    watch(&mut sim, dummy, "it falls while shielded", false, &[]);
    assert!(stat::is_dead(&sim.world, dummy));

    cast(&mut sim, dummy, "stoneshell", 1.0, None);
    watch(&mut sim, dummy, "put on the fallen", false, &[]);
    combat::revive(&mut sim.world, dummy, Pos::new(9.0, 4.0));
    watch(
        &mut sim,
        dummy,
        "the fallen rise wearing it, which is not gaining it",
        true,
        &[],
    );

    cast(&mut sim, player, "stoneshell", 1.0, None);
    watch(
        &mut sim,
        player,
        "shielded before leaving",
        true,
        &["shield_gained"],
    );
    let content = sim.world.resource::<Content>().clone();
    let mut field = served(&content, "field");
    let arrived = sim.cross(player, &mut field, Pos::new(3.0, 3.0));
    let mut heard_there = MessageCursor::<ToClient<SoundPlayed>>::default();
    let sounds = listen(&mut field, &mut heard_there, 1.0);
    sim.run(0.2);
    assert_eq!(
        sheens(&mut sim, player),
        0,
        "the area it left keeps no look of it"
    );
    let snapshot = CharacterSnapshot::of_live(&field.world, arrived).expect("a character");
    let mut again = served(&content, "yard");
    let back = rejoin(&mut again, snapshot);
    let mut heard_back = MessageCursor::<ToClient<SoundPlayed>>::default();
    let sounds_back = listen(&mut again, &mut heard_back, 1.0);
    for (sim, actor, sounds, case) in [
        (&mut field, arrived, sounds, "walks into another area"),
        (
            &mut again,
            back,
            sounds_back,
            "signs in with a saved shield",
        ),
    ] {
        assert!(
            sim.world.get::<Shielded>(actor).is_some(),
            "{case}: shielded"
        );
        assert_eq!(sheens(sim, actor), 1, "{case}: wears the look at once");
        assert_eq!(
            played(sim, actor),
            Vec::<&str>::new(),
            "{case}: arriving shielded is not gaining a shield"
        );
        assert_eq!(sounds, Vec::<&str>::new(), "{case}: no sound");
    }
}

/// A yard where a player and a sturdy monster stand, and statuses that hold shields, one of
/// another kind, and one that does more besides.
fn yard() -> (Sim, Entity, Entity) {
    let held: Vec<(&str, Value)> = vec![
        ("warded", shield(json!({ "type": "status_power" }), false)),
        ("ironbark", shield(json!(30.0), false)),
        ("stoneshell", shield(json!(60.0), false)),
        (
            "stripping_half",
            json!({ "type": "strip_shield", "by": 0.5, "share": true }),
        ),
        (
            "stripping_thirty",
            json!({ "type": "strip_shield", "by": 30.0 }),
        ),
        (
            "mighty",
            json!({ "type": "boost", "stat": "max_health", "by": 0.5, "share": true }),
        ),
    ];
    let mut game = Game::new()
        .area("yard", &Map::open(13, 9), json!([]))
        .area("field", &Map::open(13, 9), json!([]))
        .hero("yard", 4.0, 4.0)
        .asset("icons/status.png", testkit::png(1, 1))
        .npc("dummy", 100.0, json!([]))
        .shader("damage_pop")
        .shader("immune_pop")
        .vfx("defeated");
    for vfx in [
        "shielded",
        "shield_gained",
        "shield_absorbed",
        "shield_lost",
    ] {
        game = game.vfx(vfx);
    }
    for sound in ["shield_gained", "shield_lost"] {
        game = game.sfx(sound);
    }
    for (name, node) in held {
        game = holding(game, name, &[node]);
    }
    let guarded = [
        shield(json!({ "type": "status_power" }), true),
        json!({ "type": "boost", "stat": "armor", "by": 10.0 }),
    ];
    let content = holding(game, "guarded", &guarded).load();
    let mut sim = served(&content, "yard");
    let player = sim.join(1);
    let at = position(&sim.world, player).expect("position") + Offset::new(3.0, 0.0);
    let (area, def) = (sim.id::<AreaDef>("yard"), sim.id::<NpcDef>("dummy"));
    let dummy = npc::spawn(&mut sim.world, def, at, area, None);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    sim.run(0.5);
    (sim, player, dummy)
}

/// The server of the area under `key`, ticking what shields and statuses need.
fn served(content: &Content, key: &str) -> Sim {
    let mut sim = Sim::new(content.clone());
    sim.serve(key)
        .message::<ToClient<SoundPlayed>>()
        .add((movement::file_by_chunk, status::expire, vfx::expire))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan((
            engine::systems::roster::ListRoster::default(),
            engine::core::script::run::FlowRunner::default(),
        ))
        .plan((
            stat::SettleVitals::default(),
            shield::SettleShields::default(),
        ))
        .add(combat::defeats)
        .plan(actor::SettleActions::default());
    engine::systems::spawn_scripts(&mut sim.world);
    region::hold_whole(&mut sim.world);
    sim
}

/// A status effect whose script holds `held` as it is put on, one node after another.
fn holding(game: Game, name: &str, held: &[Value]) -> Game {
    let script = format!("{name}_held");
    let mut nodes = serde_json::Map::new();
    nodes.insert(
        "activated".to_owned(),
        json!({ "type": "on", "event": "activated", "next": "hold_0" }),
    );
    for (index, node) in held.iter().enumerate() {
        let mut node = node.clone();
        if index + 1 < held.len() {
            node["next"] = json!(format!("hold_{}", index + 1));
        }
        nodes.insert(format!("hold_{index}"), node);
    }
    game.row(
        "status_effect",
        name,
        json!({
            "name": name,
            "icon": "icons/status.png",
            "category": "buff",
            "modules": [{ "type": "script", "script": path("script", &script) }],
        }),
    )
    .script(&script, "status_effect", Value::Object(nodes))
}

fn shield(by: Value, stays: bool) -> Value {
    json!({ "type": "shield", "by": by, "stays": stays })
}

/// Puts `status` on `who` and lets it settle.
fn put(sim: &mut Sim, who: Entity, status: &str, power: f32, seconds: Option<f32>) {
    cast(sim, who, status, power, seconds);
    sim.run(0.2);
}

/// Puts `status` on `who`, to settle as the world ticks on.
fn cast(sim: &mut Sim, who: Entity, status: &str, power: f32, seconds: Option<f32>) {
    let status = sim.id::<StatusEffectDef>(status);
    status::apply_by(
        &mut sim.world,
        who,
        None,
        status,
        power,
        seconds.map(Seconds),
    );
}

/// Signs the character `snapshot` holds back in, a while after it was saved: its character.
fn rejoin(sim: &mut Sim, snapshot: CharacterSnapshot) -> Entity {
    let now = sim.world.resource::<WallClock>().now;
    sim.world.resource_mut::<WallClock>().now = now.after(Seconds(5.0));
    let area = sim.id::<AreaDef>("yard");
    sim.join_as(
        1,
        JoinAs {
            snapshot,
            start: Place {
                area,
                at: Pos::new(4.0, 4.0),
            },
            origin: JoinOrigin::Saved {
                at: now,
                told: Vec::new(),
            },
        },
    )
}

fn strike(sim: &mut Sim, target: Entity, amount: f32) {
    combat::strike(&mut sim.world, Blow::plain(target, None, amount));
}

fn shield_of(sim: &Sim, who: Entity) -> f32 {
    stat::effective(&sim.world, who, StatKind::Shield)
}

fn carries(sim: &Sim, who: Entity, status: &str) -> bool {
    status::has(&sim.world, who, sim.id::<StatusEffectDef>(status))
}

/// What is left of each shield `who` holds, by its status's name, in the order blows spend them.
fn left(sim: &Sim, who: Entity) -> Vec<(&'static str, f32)> {
    let content = sim.world.resource::<Content>();
    shield::held(&sim.world, who)
        .into_iter()
        .map(|held| {
            let name = ["warded", "ironbark", "stoneshell", "guarded"]
                .into_iter()
                .find(|name| content.by_path(&path("status_effect", name)) == Some(held.status))
                .expect("a shield of the yard's");
            (name, held.left)
        })
        .collect()
}

/// The numbers strips popped since this was last asked, as client 1 is told them.
fn stripped(sim: &mut Sim) -> Vec<String> {
    let told = sim.notified(1);
    sim.forget_notified();
    told.into_iter()
        .filter_map(|sent| match sent.notification.kind {
            NotificationKind::Pop {
                subject: PopSubject::Stripped { .. },
                ..
            } => Some(sent.notification.text.plain_words(sim.content())),
            _ => None,
        })
        .collect()
}

/// How many lasting shield looks play on `actor`.
fn sheens(sim: &mut Sim, actor: Entity) -> usize {
    let shielded = sim.id::<VfxDef>("shielded");
    sim.world
        .query::<&VfxInstance>()
        .iter(&sim.world)
        .filter(|instance| instance.vfx == shielded && instance.site == VfxSite::Actor(actor))
        .filter(|instance| instance.until.is_none())
        .count()
}

/// The shield moments played on `actor` since this was last asked, by name.
fn played(sim: &mut Sim, actor: Entity) -> Vec<&'static str> {
    let moments = ["shield_gained", "shield_absorbed", "shield_lost"].map(|moment| {
        let id = sim.id::<VfxDef>(moment);
        (moment, id)
    });
    let shown: Vec<(Entity, &'static str)> = sim
        .world
        .query::<(Entity, &VfxInstance)>()
        .iter(&sim.world)
        .filter(|(_, instance)| instance.site == VfxSite::Actor(actor))
        .filter_map(|(entity, instance)| {
            let (moment, _) = moments.iter().find(|(_, id)| *id == instance.vfx)?;
            Some((entity, *moment))
        })
        .collect();
    for (entity, _) in &shown {
        sim.world.despawn(*entity);
    }
    shown.into_iter().map(|(_, moment)| moment).collect()
}

/// Runs on for `seconds` and tells the shield sounds sent to anyone meanwhile, by name.
fn listen(
    sim: &mut Sim,
    heard: &mut MessageCursor<ToClient<SoundPlayed>>,
    seconds: f32,
) -> Vec<&'static str> {
    let sounds = ["shield_gained", "shield_lost"].map(|sound| (sound, sim.id::<SfxDef>(sound)));
    let mut sounded = Vec::new();
    sim.run_until(seconds, |world| {
        let sent = world.resource::<Messages<ToClient<SoundPlayed>>>();
        sounded.extend(heard.read(sent).filter_map(|sent| {
            sounds
                .iter()
                .find(|(_, id)| *id == sent.message.sfx)
                .map(|(name, _)| *name)
        }));
        false
    });
    sounded
}
