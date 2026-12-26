use bevy::prelude::{App, MinimalPlugins};
use bevy_ecs::prelude::*;
use engine::core::content::Content;
use engine::core::math::{Offset, Pos};
use engine::core::script::DialogueCamera;
use engine::core::script::EventKind;
use engine::core::script::Instances;
use engine::core::script::Value as Recalled;
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::units::{MeterPos, Meters, Radians, Storey};
use engine::systems::actor::render::RenderActor;
use engine::systems::actor::{self, Action, Actor};
use engine::systems::attention::{self, Attention, AttentionId, AttentionMark};
use engine::systems::combat::Blow;
use engine::systems::dialogue::{self, Conversation, ConversationRequest};
use engine::systems::held_ground;
use engine::systems::identity::Names;
use engine::systems::interact::Interacted;
use engine::systems::interact::{self, InteractRequest};
use engine::systems::interface::InterfaceIcon;
use engine::systems::memory::{self, MemoryDef};
use engine::systems::movement::{self, MoveRequest, MoveSeq, Position, moving, position};
use engine::systems::player::commands_locked;
use engine::systems::player::session::{ClientSessionPlugin, MyCharacter, MyClient};
use engine::systems::player::{ClientId, PlayedBy};
use engine::systems::probe;
use engine::systems::stat::{self, Immortal, StatKind};
use engine::systems::{combat, npc};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, dialogue, script, sent, told};

#[test]
fn a_client_with_no_window_sees_its_conversation_and_answers_it() {
    let mut sim = inn();
    let player = sim.join(1);
    sim.give(player, "gold", 30);
    let opened = sim.talk(1, "keeper");

    let mut client = App::new();
    client
        .add_plugins((MinimalPlugins, ClientSessionPlugin))
        .insert_resource(sim.world.resource::<Content>().clone())
        .insert_resource(MyClient(Some(MINE)));
    client.world_mut().spawn((
        Names::for_world(0).give(),
        PlayedBy { client: MINE },
        sent(&opened),
    ));
    client.update();
    let seen = probe::sight(client.world_mut())
        .conversation
        .expect("the client sees the conversation its character is in");
    let said: Vec<String> = seen.lines.iter().map(|line| line.text.clone()).collect();
    let offered: Vec<String> = seen
        .choices
        .iter()
        .map(|choice| choice.label.clone())
        .collect();
    assert_eq!(said, sim.lines(&opened));
    assert_eq!(offered, sim.labels(&opened));

    let round = offered
        .iter()
        .position(|label| label == "Buy a round for the room.")
        .expect("the round is offered");
    let conn = sim.conn(1);
    sim.send(
        conn,
        ConversationRequest::Pick {
            step: seen.step,
            choice: round as u32,
        },
    );
    sim.run(0.5);
    let answered = sim.conversation(1).expect("still talking");
    assert_ne!(
        answered.step, opened.step,
        "the answer the client saw how to give was taken"
    );
}

#[test]
fn a_conversation_is_seen_as_its_speakers_kind_is_but_for_a_line_that_says_otherwise() {
    let mut sim = inn();
    sim.join(1);

    let greeting = sim.talk(1, "keeper");
    assert_eq!(
        (greeting.camera, greeting.lines[0].camera),
        (DialogueCamera::Shoulder, Some(DialogueCamera::Gameplay)),
        "a creature is talked to over the shoulder, and the keeper's greeting names another camera"
    );
    assert!(
        greeting.lines[0].gesture.is_some(),
        "the keeper greets with the nod its line names"
    );
    let conn = sim.conn(1);
    sim.send(
        conn,
        ConversationRequest::Leave {
            step: greeting.step,
        },
    );
    sim.tick();

    let tipped = sim.talk(1, "crier");
    assert_eq!(
        (tipped.camera, tipped.lines[0].camera),
        (DialogueCamera::Shoulder, None),
        "a line that names none is seen as the talk is"
    );
}

#[test]
fn whoever_else_says_a_line_turns_to_the_player_while_it_shows() {
    let mut sim = inn();
    let player = sim.join(1);
    let crier = sim.npc("crier");
    sim.give(player, "gold", 30);
    let opened = sim.talk(1, "keeper");
    assert_eq!(action(&sim.world, crier), Action::Idle);

    let conn = sim.conn(1);
    sim.send(
        conn,
        ConversationRequest::Pick {
            step: opened.step,
            choice: choice(&sim, &opened, "Buy a round for the room."),
        },
    );
    sim.run(0.5);
    let round = sim.conversation(1).expect("still talking");
    let at = position(&sim.world, player).expect("position");
    assert_eq!(action(&sim.world, crier), Action::Talk);
    assert!(
        faces(&sim.world, crier, at),
        "the crier cheers facing {:?}",
        facing(&sim.world, crier)
    );

    sim.send(conn, ConversationRequest::Leave { step: round.step });
    sim.run(0.5);
    assert_eq!(action(&sim.world, crier), Action::Idle);
}

#[test]
fn talking_walks_into_reach_opens_the_greeting_and_locks_commands() {
    let mut sim = inn();
    let player = sim.join(1);
    let keeper = sim.npc("keeper");
    sim.world.insert_resource(MyCharacter(Some(player)));
    movement::walk_ahead(&mut sim.world);

    let opened = sim.talk(1, "keeper");

    assert_eq!(sim.lines(&opened), vec!["Welcome in.".to_owned()]);
    assert_eq!(opened.with, Some(keeper));
    // A step under way when the greeting opens still ends on its tile, and the stance settles
    // the tick after.
    assert!(sim.run_until(1.0, |world| !moving(world, player)));
    sim.tick();
    let at = position(&sim.world, player).expect("position");
    let keeper_at = position(&sim.world, keeper).expect("position");
    assert!(at.distance(keeper_at) <= Meters(2.0 + std::f64::consts::SQRT_2));
    assert!(commands_locked(&sim.world, player));
    assert_eq!(action(&sim.world, player), Action::Talk);
    assert_eq!(action(&sim.world, keeper), Action::Talk);
    assert!(
        faces(&sim.world, player, keeper_at) && faces(&sim.world, keeper, at),
        "{:?} and {:?} talk without facing each other",
        facing(&sim.world, player),
        facing(&sim.world, keeper)
    );
    let seen = (0..200)
        .find_map(|_| {
            sim.tick();
            movement::walk_ahead(&mut sim.world);
            let seen = sim.world.get::<RenderActor>(player).copied()?;
            (!seen.action.moves()).then_some(seen)
        })
        .expect("the player's own character comes to rest on their screen");
    assert_eq!(
        (seen.facing, seen.action),
        (facing(&sim.world, player), Action::Talk),
        "the player sees their own character turned to the keeper as everyone else does"
    );

    let conn = sim.conn(1);
    sim.send(
        conn,
        MoveRequest {
            pos: at + Offset::new(0.0, 4.0),
            storey: Storey::GROUND,
            seq: MoveSeq(1),
        },
    );
    sim.run(2.0);
    let still = position(&sim.world, player).expect("position");
    assert!(still.distance(at) < Meters(0.5));

    sim.send(conn, ConversationRequest::Leave { step: opened.step });
    sim.tick();
    assert!(sim.conversation(1).is_none());
    assert!(!commands_locked(&sim.world, player));
    assert_eq!(action(&sim.world, player), Action::Idle);
    assert_eq!(action(&sim.world, keeper), Action::Idle);
}

#[test]
fn a_player_whose_connection_drops_mid_conversation_talks_again_once_back() {
    let mut sim =
        inn_where(|game| game.edit_settings(|settings| settings["lingers_for"] = json!(30.0)));
    sim.join(1);
    sim.talk(1, "keeper");

    sim.disconnect(1);
    sim.tick();
    sim.join(1);
    assert_eq!(
        sim.talk(1, "keeper").with,
        Some(sim.npc("keeper")),
        "a player whose connection dropped mid-conversation talks again once back"
    );
}

fn action(world: &World, actor: Entity) -> Action {
    world.get::<Actor>(actor).expect("an actor").action
}

fn facing(world: &World, actor: Entity) -> Radians {
    world.get::<Actor>(actor).expect("an actor").facing
}

/// Whether the actor faces `there` to within a hair.
fn faces(world: &World, actor: Entity, there: Pos<Meters>) -> bool {
    let at = position(world, actor).expect("position");
    let wanted = Radians::of(there - at);
    let turned = facing(world, actor);
    (turned.0 - wanted.0).sin().abs() < 1e-3 && (turned.0 - wanted.0).cos() > 0.0
}

#[test]
fn a_pick_is_answered_once_and_a_choice_that_costs_too_much_changes_nothing() {
    let mut sim = inn();
    let player = sim.join(1);
    let opened = sim.talk(1, "keeper");
    let index = choice(&sim, &opened, "Buy a round for the room.");
    assert!(!opened.choices[index as usize].locked);

    let conn = sim.conn(1);
    sim.send(
        conn,
        ConversationRequest::Pick {
            step: opened.step,
            choice: index,
        },
    );
    sim.tick();

    let refused = sim.conversation(1).expect("still talking");
    assert_eq!(sim.lines(&refused), vec!["Welcome in.".to_owned()]);
    assert_eq!(refused.refused.map(|refused| refused.choice), Some(index));
    assert_eq!(sim.errors(1), vec!["Needs 10 Gold more".to_owned()]);
    assert_eq!(favour(&sim, player), Recalled::Int(0));

    sim.give(player, "gold", 30);
    let round = ConversationRequest::Pick {
        step: refused.step,
        choice: index,
    };
    sim.send(conn, round);
    sim.send(conn, round);
    sim.tick();

    assert_eq!(sim.count(player, "gold"), 20);
    let now = sim.conversation(1).expect("still talking");
    assert_eq!(
        sim.lines(&now),
        vec!["Cheers!".to_owned(), "Hear, hear!".to_owned()]
    );
    assert_eq!(favour(&sim, player), Recalled::Int(1));

    sim.send(conn, round);
    sim.tick();
    assert_eq!(sim.count(player, "gold"), 20);
}

/// An answer the line on show doesn't offer does nothing: one that is shown closed, one beyond its
/// answers, one whose condition stopped holding after it was shown open, and one of a line that
/// is no longer on show.
#[test]
fn an_answer_the_line_on_show_does_not_offer_changes_nothing() {
    let known = json!({
        "type": "about",
        "who": told("player"),
        "value": { "type": "remembers", "memory": "met" },
    });
    let mut sim = inn_where(|game| {
        game.edit("npc", "keeper", |keeper| {
            keeper["script"]["nodes"]["welcome"]["dialogue"]["answers"]
                .as_array_mut()
                .expect("answers")
                .push(json!({
                    "label": "The usual.",
                    "requires": known,
                    "reveal": ["locked"],
                    "to": "usual",
                }));
            keeper["script"]["nodes"]["usual"] = json!({
                "give": { "item": "gold.item.json", "count": 50, "who": told("player") },
                "reads": { "player": { "when_talked_to": "player" } },
            });
        })
    });
    let player = sim.join(1);
    let met = sim.id::<MemoryDef>("met");
    let conn = sim.conn(1);
    let opened = sim.talk(1, "keeper");
    let usual = choice(&sim, &opened, "The usual.");
    let round = choice(&sim, &opened, "Buy a round for the room.");
    let pick = |sim: &mut Sim, step, choice| {
        sim.send(conn, ConversationRequest::Pick { step, choice });
        sim.tick();
        sim.conversation(1).expect("still talking")
    };

    assert!(opened.choices[usual as usize].locked);
    let closed = pick(&mut sim, opened.step, usual);
    assert_eq!(closed.refused.map(|refused| refused.choice), Some(usual));
    let beyond = pick(&mut sim, closed.step, 9);
    assert_eq!(beyond.refused.map(|refused| refused.choice), Some(usual));

    memory::set(&mut sim.world, player, met, Recalled::Bool(true));
    sim.tick();
    let open = sim.conversation(1).expect("still talking");
    assert!(!open.choices[usual as usize].locked);
    memory::forget(&mut sim.world, player, met);
    let stopped = pick(&mut sim, open.step, usual);
    assert_eq!(
        (sim.lines(&stopped), sim.count(player, "gold")),
        (vec!["Welcome in.".to_owned()], 0),
        "the server judges an answer as it is picked, not as it was shown"
    );

    sim.give(player, "gold", 30);
    let cheered = pick(&mut sim, stopped.step, round);
    assert_eq!(sim.count(player, "gold"), 20);
    memory::set(&mut sim.world, player, met, Recalled::Bool(true));
    let earlier = pick(&mut sim, stopped.step, usual);
    let another = pick(&mut sim, cheered.step, usual);
    assert_eq!(
        (earlier, another, sim.count(player, "gold")),
        (cheered.clone(), cheered, 20),
        "an answer of the line before is no answer to this one"
    );
}

#[test]
fn walking_out_of_reach_losing_the_speaker_a_blow_or_death_ends_the_conversation_but_damage_does_not()
 {
    let mut sim = inn();
    let player = sim.join(1);
    let keeper = sim.npc("keeper");
    let ended = |sim: &mut Sim, how: &str| {
        assert!(sim.conversation(1).is_none(), "{how} ends the talk");
        assert!(!commands_locked(&sim.world, player), "{how}");
        sim.tick();
        assert_eq!(action(&sim.world, player), Action::Idle, "{how}");
    };
    sim.talk(1, "keeper");
    let at = position(&sim.world, player).expect("position");

    movement::relocate(&mut sim.world, player, at + Offset::new(0.0, 7.0));
    sim.tick();
    ended(&mut sim, "walking out of reach");

    sim.talk(1, "keeper");
    stat::apply_damage(&mut sim.world, player, 1.0);
    sim.tick();
    assert!(sim.conversation(1).is_some(), "damage from no one keeps it");

    let crier = sim.npc("crier");
    combat::strike(&mut sim.world, Blow::plain(player, Some(crier), 1.0));
    sim.tick();
    ended(&mut sim, "a blow");
    assert_eq!(action(&sim.world, keeper), Action::Idle);

    sim.talk(1, "crier");
    npc::despawn(&mut sim.world, crier);
    sim.tick();
    ended(&mut sim, "losing the speaker");

    sim.talk(1, "keeper");
    sim.world.entity_mut(player).remove::<Immortal>();
    let health = stat::effective(&sim.world, player, StatKind::Health);
    stat::apply_damage(&mut sim.world, player, health);
    sim.tick();
    assert!(sim.conversation(1).is_none(), "death ends the talk");
}

#[test]
fn a_conversation_an_npc_starts_replaces_the_one_in_progress() {
    let mut sim = inn();
    let player = sim.join(1);
    let keeper = sim.npc("keeper");
    sim.talk(1, "keeper");

    let crier = sim.npc("crier");
    let owner =
        engine::systems::area::script::owner_of(&sim.world, crier).expect("the crier runs scripts");
    sim.world.resource_mut::<Instances>().raise(
        owner,
        EventKind::of::<Interacted>(),
        Some(player),
        Vec::new(),
        |_| true,
    );
    sim.tick();

    let opened = sim.conversation(1).expect("talking");
    assert_eq!(opened.with, Some(crier));
    assert_ne!(opened.with, Some(keeper));
    assert_eq!(
        sim.lines(&opened),
        vec!["The crier tips his hat.".to_owned()]
    );
}

/// Ending a conversation is no coming near: whoever talked with an npc can walk off when it ends,
/// however close they stand. News called out to someone who comes near while they talk waits
/// until they are free.
#[test]
fn news_called_out_waits_until_you_are_free_and_a_talk_ending_calls_out_nothing() {
    let mut sim = inn();
    let player = sim.join(1);
    let conn = sim.conn(1);
    let met = sim.talk(1, "crier");
    assert_eq!(sim.lines(&met), vec!["The crier tips his hat.".to_owned()]);
    sim.run(1.0);
    sim.send(conn, ConversationRequest::Leave { step: met.step });
    sim.run(2.0);
    assert!(
        sim.conversation(1).is_none(),
        "leaving the crier's talk, close by him, is no coming near him"
    );

    let kept = sim.talk(1, "keeper");
    let crier = sim.npc("crier");
    let beside = position(&sim.world, player).expect("the player stands") + Offset::new(1.0, 0.0);
    sim.world.entity_mut(crier).insert(Position::at(beside));
    sim.run(1.0);
    assert_eq!(
        sim.conversation(1).map(|now| now.step),
        Some(kept.step),
        "the crier's news waits while the keeper talks"
    );
    sim.send(conn, ConversationRequest::Leave { step: kept.step });
    assert!(sim.run_until(1.0, |world| {
        world
            .get::<Conversation>(player)
            .is_some_and(|now| now.step != kept.step)
    }));
    let news = sim.conversation(1).expect("the crier's news");
    assert_eq!(sim.lines(&news), vec!["Hear ye!".to_owned()]);
}

#[test]
fn an_npc_shows_news_only_to_those_who_have_not_heard_him_out() {
    let mut sim = inn();
    let regular = sim.join(1);
    let stranger = sim.join(2);
    let crier = sim.npc("crier");
    let step = sim.talk(1, "crier").step;
    let conn = sim.conn(1);
    sim.send(conn, ConversationRequest::Leave { step });
    sim.tick();
    sim.world.insert_resource(WallClock {
        now: UnixMillis(3_600_000),
        reset: UtcHour::MIDNIGHT,
    });

    sim.run(0.5);

    let marks = |sim: &Sim, player: Entity| -> Vec<AttentionId> {
        sim.world
            .get::<Attention>(player)
            .expect("attention")
            .of(crier)
            .to_vec()
    };
    let news = AttentionMark::News.id();
    assert!(!marks(&sim, regular).contains(&news));
    assert!(marks(&sim, stranger).contains(&news));

    let teller = sim.npc("teller");
    assert!(
        sim.world
            .get::<Attention>(stranger)
            .expect("attention")
            .of(teller)
            .contains(&news),
        "a tale behind a random pick is news until it is heard"
    );
}

#[test]
fn marks_over_one_head_come_the_engines_first_then_the_games_by_picture_each_once() {
    let shop = |mark: &str| json!({ "name": "Wares", "mark": testkit::mark(mark), "buys_back": 0, "sells": [] });
    let opening = |shop: &str| {
        json!({
            "open_shop": { "shop": testkit::path("shop", shop), "who": told("player") },
            "reads": { "player": { "when_talked_to": "player" } },
        })
    };
    let mut sim = inn_where(|game| {
        game.mark("anvil")
            .mark("bed")
            .mark("sack")
            .row("shop", "wares", shop("sack"))
            .row("shop", "leftovers", shop("sack"))
            .row("shop", "smithy", shop("anvil"))
            .edit_settings(|settings| {
                settings["interface"]["own_marks"] = json!({ "innkeeper": testkit::mark("bed") });
            })
            .edit("npc", "keeper", |keeper| {
                let nodes = &mut keeper["script"]["nodes"];
                nodes["when_talked_to"]["when_talked_to"] =
                    json!({ "reach": 2.0, "news": true, "marks": ["innkeeper"] });
                let answers = nodes["welcome"]["dialogue"]["answers"].as_array_mut();
                answers.expect("the keeper's answers").extend([
                    json!({ "label": "Wares.", "to": "wares" }),
                    json!({ "label": "Leftovers.", "to": "leftovers" }),
                    json!({ "label": "Smithy.", "to": "smithy" }),
                ]);
                for shop in ["wares", "leftovers", "smithy"] {
                    nodes[shop] = opening(shop);
                }
            })
    });
    let player = sim.join(1);
    let keeper = sim.npc("keeper");

    sim.run(0.5);

    let content = sim.world.resource::<Content>();
    let marks: Vec<&str> = attention::plate_marks(&sim.world, Some(player), keeper)
        .into_iter()
        .map(|mark| mark.told(content))
        .collect();
    assert_eq!(marks, ["news", "anvil", "innkeeper", "sack"]);
}

fn inn() -> Sim {
    inn_where(|game| game)
}

/// The inn, its game changed by `change` first.
fn inn_where(change: impl FnOnce(Game) -> Game) -> Sim {
    let game = Game::new()
        .area(
            "inn",
            &Map::open(15, 15),
            json!([
                { "type": "life", "who": [{ "what": "keeper.npc.json" }], "at": { "x": 7.0, "y": 4.0 } },
                { "type": "life", "who": [{ "what": "crier.npc.json" }], "at": { "x": 7.0, "y": 13.0 } },
                { "type": "life", "who": [{ "what": "teller.npc.json" }], "at": { "x": 1.0, "y": 13.0 } },
            ]),
        )
        .hero("inn", 7.0, 7.0)
        .item(
            "gold",
            json!({ "name": "Gold", "category": "material", "stack": 100_000 }),
        )
        .npc("keeper", 40.0, keeping())
        .plays("keeper", json!({ "nod": "attack" }))
        .npc("crier", 40.0, crying())
        .npc(
            "teller",
            40.0,
            json!({ "script": script(json!({
                "when_talked_to": {
                    "when_talked_to": { "reach": 2.0, "news": true }, "to": { "next": "one_of" },
                },
                "one_of": { "one_of": [{ "share": 1, "to": "tale" }, { "share": 1, "to": "wait" }] },
                "tale": dialogue("Once upon a time.", json!([{ "label": "Thanks." }])),
                "wait": { "wait": { "seconds": 1 } },
            })) }),
        )
        .row(
            "memories",
            "favour",
            json!({ "name": "Rounds bought", "holds": "integer" }),
        )
        .memory("met", "never")
        .memory("news_today", "daily")
        .mark("news")
        .mark("talking")
        .interface_icon(InterfaceIcon::Map)
        .sfx("ui_refuse")
        .sfx("ui_close")
        .shader("damage_pop")
        .vfx("defeated");
    let mut sim = Sim::new(change(game).load());
    sim.serve("inn")
        .accept::<MoveRequest>()
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .add((
            movement::move_request,
            interact::interact_request,
            dialogue::requests,
        ))
        .add(movement::file_by_chunk)
        .plan((
            engine::systems::roster::ListRoster::default(),
            npc::ApproachWatchers::default(),
            engine::core::script::run::FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((interact::interactions, dialogue::hold, dialogue::refresh))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan((
            actor::SettleActions::default(),
            attention::MarkAttention::default(),
        ));
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

fn keeping() -> Value {
    let theirs = |value: Value| json!({ "type": "about", "who": told("player"), "value": value });
    let favour = theirs(json!({ "type": "remembers", "memory": "favour" }));
    let in_the_inn = theirs(json!({ "type": "inside", "place": testkit::path("area", "inn") }));
    json!({ "script": script(json!({
        "when_talked_to": { "when_talked_to": { "reach": 2.0 }, "to": { "next": "welcome" } },
        "welcome": { "dialogue": {
            "text": "Welcome in.", "gesture": "nod", "camera": "gameplay", "answers": [
                { "label": "Buy a round for the room.", "reveal": ["costs"], "to": "take" },
                { "label": "Show me the cellar.", "requires": in_the_inn, "reveal": ["needs"] },
                { "label": "Goodbye." },
            ],
        } },
        "take": {
            "take": { "items": [{ "item": "gold.item.json", "count": 10 }], "who": told("player") },
            "to": { "next": "remember" },
        },
        "remember": {
            "remember": {
                "memory": "favour",
                "value": { "type": "+", "a": favour, "b": 1 },
                "who": told("player"),
            },
            "to": { "next": "cheers" },
        },
        "cheers": {
            "dialogue": { "text": "Cheers!", "camera": "participants" }, "to": { "next": "hear" },
        },
        "hear": { "dialogue": {
            "text": "Hear, hear!",
            "by": "crier.npc.json",
            "camera": "participants",
            "answers": [{ "label": "Goodbye." }],
        } },
    })) })
}

fn crying() -> Value {
    let recalls = |memory: &str| {
        json!({
            "type": "about",
            "who": told("approacher"),
            "value": { "type": "remembers", "memory": memory },
        })
    };
    json!({ "script": script(json!({
        "when_talked_to": {
            "when_talked_to": { "reach": 2.0, "news": true }, "to": { "next": "remember" },
        },
        "remember": {
            "remember": { "memory": "met", "who": told("player") }, "to": { "next": "hat" },
        },
        "hat": dialogue("The crier tips his hat.", json!([{ "label": "Goodbye." }])),
        "when_near": {
            "when_near": { "within": 3.0, "fliers": false }, "to": { "next": "if" },
        },
        "if": {
            "if": { "holds": { "type": "and", "of": [
                recalls("met"),
                { "type": "not", "of": recalls("news_today") },
            ] } },
            "to": { "yes": "remember_news" },
        },
        "remember_news": {
            "remember": { "memory": "news_today", "who": told("approacher") },
            "to": { "next": "news" },
        },
        "news": dialogue("Hear ye!", json!([{ "label": "Thanks." }])),
    })) })
}

fn favour(sim: &Sim, player: Entity) -> Recalled {
    let favour = sim.id::<MemoryDef>("favour");
    memory::get(&sim.world, player, favour)
}

fn choice(sim: &Sim, conversation: &Conversation, label: &str) -> u32 {
    conversation
        .choices
        .iter()
        .position(|choice| choice.label.plain_words(sim.content()) == label)
        .expect("the choice") as u32
}

const MINE: ClientId = ClientId(1);
