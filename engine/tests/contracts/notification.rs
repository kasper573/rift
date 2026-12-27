use bevy_ecs::prelude::*;
use bevy_replication::ToClient;
use bevy_terminal::{TerminalLine, TerminalSaid};
use engine::core::content::Content;
use engine::core::math::{Offset, Pos, Rgba};
use engine::core::text::LineText;
use engine::core::time::WallClock;
use engine::core::units::Meters;
use engine::core::vfx::{ParamValue, VfxParams, VfxShaderDef, VfxShaderId};
use engine::systems::area::vfx;
use engine::systems::area::{self, AreaDef, Place};
use engine::systems::chat::{ChatChannel, ChatSpeaker};
use engine::systems::combat::{self, Attitude, Blow};
use engine::systems::dialogue::{self, Conversation, ConversationRequest};
use engine::systems::held_ground;
use engine::systems::history::{History, HistoryTopic, RecordTally};
use engine::systems::interact::{self, InteractRequest};
use engine::systems::item::ItemDef;
use engine::systems::item::inline::InlineItem;
use engine::systems::item::rarity::RARITY_ICON_SIZE;
use engine::systems::movement::{self, position};
use engine::systems::notification::{self, Notification, NotificationKind, NotificationSent};
use engine::systems::npc::{self, NpcDef};
use engine::systems::player::snapshot::{CharacterSnapshot, JoinAs, JoinOrigin};
use engine::systems::player::{AreaDrawn, commands_locked};
use engine::systems::quest::{self, QuestDef};
use engine::systems::status::{self, StatusEffectDef};
use engine::systems::{actor, belongings, chat, class, stat};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, chain, dialogue, path, script, told};

const BESIDE_PIER: Pos<Meters> = Pos::new(8.0, 6.0);
const ON_PIER: Pos<Meters> = Pos::new(10.0, 6.0);

#[test]
fn stepping_onto_the_pier_narrates_the_gulls_once_even_during_a_conversation() {
    let mut sim = island(&game());
    let player = sim.join(1);
    let talker = sim.npc("talker");
    movement::relocate(&mut sim.world, talker, BESIDE_PIER);
    movement::relocate(&mut sim.world, player, BESIDE_PIER);
    sim.run(0.5);
    sim.open_with(1, talker);

    movement::relocate(&mut sim.world, player, ON_PIER);
    sim.run(0.5);
    assert_eq!(sim.told(1), vec![sim.spoken(gulls())]);

    sim.later(30.0);
    sim.forget_notified();
    movement::relocate(&mut sim.world, player, BESIDE_PIER);
    sim.run(0.5);
    movement::relocate(&mut sim.world, player, ON_PIER);
    sim.run(0.5);
    assert_eq!(sim.told(1), Vec::new());
    assert!(sim.remembers(player, "heard_gulls"));
    assert!(sim.conversation(1).is_some());
}

#[test]
fn a_character_speaks_to_players_on_its_errand_from_its_own_body() {
    let mut sim = island(&game());
    let player = sim.join(1);
    let bystander = sim.join(2);
    let quest = sim.id::<QuestDef>("tusks");
    quest::accept(&mut sim.world, player, quest).expect("accepted");
    let at = position(&sim.world, player).expect("position");
    movement::relocate(&mut sim.world, bystander, at);
    sim.forget_notified();

    let area = sim.id::<AreaDef>("island");
    let def = sim.id::<NpcDef>("chief");
    let chief = npc::spawn(&mut sim.world, def, at + Offset::new(2.0, 0.0), area, None);
    sim.run(0.5);

    let said: Vec<NotificationSent> = sim
        .notified(1)
        .into_iter()
        .filter(|sent| matches!(sent.notification.kind, NotificationKind::Speech { .. }))
        .collect();
    assert_eq!(
        said.iter()
            .map(|sent| sent.notification.clone())
            .collect::<Vec<_>>(),
        vec![sim.spoken(challenge(CHIEF)), sim.spoken(threat(CHIEF))]
    );
    assert!(said.iter().all(|sent| sent.actor == Some(chief)));
    assert!(sim.world.get::<Conversation>(player).is_none());
    assert!(!commands_locked(&sim.world, player));
    assert!(
        !sim.told(2)
            .iter()
            .any(|notification| matches!(notification.kind, NotificationKind::Speech { .. }))
    );

    sim.forget_notified();
    let talker = sim.npc("talker");
    let challenge = sim.spoken(challenge(CHIEF));
    notification::notify(&mut sim.world, player, Some(talker), challenge);
    assert_eq!(
        sim.notified(1)
            .into_iter()
            .map(|sent| sent.actor)
            .collect::<Vec<_>>(),
        vec![None],
        "a line someone else speaks names no body"
    );
}

#[test]
fn a_character_answers_the_words_it_listens_for_when_a_player_says_them_in_earshot() {
    let mut sim = island(&game());
    let player = sim.join(1);
    let talker = sim.npc("talker");
    let at = position(&sim.world, talker).expect("position");
    sim.run(0.5);
    let greeting = sim.spoken(greeting());

    for (stands, said, answered) in [
        (Offset::new(0.0, 8.0), "Well met!", false),
        (Offset::new(1.0, 0.0), "Lovely weather.", false),
        (Offset::new(1.0, 0.0), "Well... MET, stranger!", true),
    ] {
        movement::relocate(&mut sim.world, player, at + stands);
        sim.run(0.5);
        sim.forget_notified();
        say(&mut sim, 1, said);
        sim.run(0.5);
        let told = sim.told(1).contains(&greeting);
        assert_eq!(told, answered, "{said:?} from {stands:?}");
    }
}

#[test]
fn an_area_intro_plays_on_the_first_arrival_only_and_never_for_the_start_zone() {
    let game = game();
    let mut island = island(&game);
    let player = island.join(1);
    island.run(0.5);
    assert_eq!(intros(&mut island, 1), 0);

    let mut forest = area(&game, "forest");
    let player = travel(&mut island, player, &mut forest);
    let intros_told: Vec<Notification> = forest
        .told(1)
        .into_iter()
        .filter(|notification| matches!(notification.kind, NotificationKind::Intro { .. }))
        .collect();
    assert_eq!(intros_told, vec![forest.spoken(arrival("The forest"))]);

    let snapshot = CharacterSnapshot::of_live(&forest.world, player).expect("a character to save");
    let mut back = area(&game, "forest");
    let join_as = JoinAs {
        snapshot,
        start: Place::ground(back.id::<AreaDef>("forest"), Pos::new(3.0, 3.0)),
        origin: JoinOrigin::Saved {
            saved: testkit::saved_as(),
            at: back.world.resource::<WallClock>().now,
            told: Vec::new(),
        },
    };
    back.join_as(1, join_as);
    back.run(0.5);
    assert_eq!(
        intros(&mut back, 1),
        0,
        "signing back in where they were is no first arrival"
    );

    let mut island = area(&game, "island");
    let player = travel(&mut forest, player, &mut island);
    assert_eq!(intros(&mut island, 1), 0);

    let mut forest = area(&game, "forest");
    travel(&mut island, player, &mut forest);
    assert_eq!(intros(&mut forest, 1), 0);
}

#[test]
fn completing_a_quest_and_reaching_a_level_are_milestones() {
    let mut sim = island(&game());
    let player = sim.join(1);
    let quest = sim.id::<QuestDef>("tusks");
    quest::accept(&mut sim.world, player, quest).expect("accepted");

    quest::complete(&mut sim.world, player, quest);
    class::grant_xp(&mut sim.world, player, 30);
    sim.run(0.5);

    let milestones: Vec<(String, String, HistoryTopic)> = sim
        .told(1)
        .into_iter()
        .filter_map(|notification| match notification.kind {
            NotificationKind::Milestone { label, topic, .. } => Some((
                label.into_owned(),
                notification.text.plain_words(sim.content()),
                topic,
            )),
            _ => None,
        })
        .collect();
    assert!(milestones.contains(&(
        "Level up".to_owned(),
        "Level 2".to_owned(),
        HistoryTopic::Notification
    )));
    assert!(milestones.contains(&(
        "Quest complete".to_owned(),
        "Tusks".to_owned(),
        HistoryTopic::Quest
    )));
}

#[test]
fn what_a_player_is_told_is_throttled_by_line_and_rate_but_every_refusal_and_history_keep_all() {
    let game = game();

    let mut sim = island(&game);
    let player = sim.join(1);
    let gulls = sim.spoken(gulls());
    for _ in 0..25 {
        notification::notify(&mut sim.world, player, None, gulls.clone());
    }
    assert_eq!(
        sim.told(1),
        vec![gulls.clone()],
        "the same line from the same speaker goes out once per window"
    );
    let records = recorded(&sim, player);
    assert_eq!(
        records
            .iter()
            .filter(|(_, by, ..)| by.as_deref() == Some("Gulls"))
            .map(|(topic, _, text, repeats)| (*topic, text.as_str(), *repeats))
            .collect::<Vec<_>>(),
        vec![(
            HistoryTopic::Notification,
            "Gulls squabble over a fish head.",
            25
        )],
        "and merges in history"
    );
    sim.later(11.0);
    notification::notify(&mut sim.world, player, None, gulls.clone());
    assert_eq!(sim.told(1), vec![gulls.clone(), gulls]);

    let mut sim = island(&game);
    let player = sim.join(1);
    for line in 0..15 {
        notification::notify(
            &mut sim.world,
            player,
            None,
            narration(format!("Beat {line}")),
        );
    }
    assert_eq!(sim.told(1).len(), 10, "a flood goes out in a burst");
    assert_eq!(
        recorded(&sim, player)
            .iter()
            .filter(|(_, by, ..)| by.as_deref() == Some("Drums"))
            .count(),
        15,
        "history keeps all of it"
    );
    sim.later(0.7);
    for line in 15..20 {
        notification::notify(
            &mut sim.world,
            player,
            None,
            narration(format!("Beat {line}")),
        );
    }
    assert_eq!(sim.told(1).len(), 12, "and then at the refill rate");

    let mut sim = island(&game);
    let player = sim.join(1);
    let refused = refusal(&sim);
    for _ in 0..20 {
        notification::notify(&mut sim.world, player, None, refused.clone());
    }
    assert_eq!(
        sim.told(1),
        vec![refused; 20],
        "every refusal answers its action"
    );
    assert!(
        recorded(&sim, player)
            .iter()
            .any(|(topic, by, text, _)| *topic == HistoryTopic::Error
                && by.is_none()
                && text == "Needs 10 Gold"),
        "and history keeps refusals"
    );

    let unheaded = Notification {
        kind: NotificationKind::Narration {
            label: "".into(),
            sfx: None,
        },
        ..narration("The blade hums.".to_owned())
    };
    notification::notify(&mut sim.world, player, None, unheaded);
    assert!(
        recorded(&sim, player)
            .iter()
            .any(|(_, by, text, _)| by.is_none() && text == "The blade hums."),
        "and a notice without a heading, under no name"
    );
}

#[test]
fn a_hit_healing_a_level_and_a_status_pop_with_their_own_look_for_everyone_who_sees_and_never_in_history()
 {
    let mut sim = island(&game());
    let player = sim.join(1);
    sim.join(2);
    let at = position(&sim.world, player).expect("position");
    let area = sim.id::<AreaDef>("island");
    let def = sim.id::<NpcDef>("dummy");
    let dummy = npc::spawn(&mut sim.world, def, at + Offset::new(1.0, 0.0), area, None);
    sim.world.entity_mut(dummy).insert(Attitude::Hostile);
    stat::apply_damage(&mut sim.world, player, 6.0);
    sim.run(0.5);
    sim.forget_notified();

    combat::strike(&mut sim.world, Blow::plain(dummy, Some(player), 4.0));
    sim.tick();
    let shader = |sim: &Sim, key: &str| Some(sim.id::<VfxShaderDef>(key));
    for client in [1, 2] {
        assert_eq!(
            pops(&mut sim, client),
            vec![(
                Some(dummy),
                "4".to_owned(),
                shader(&sim, "damage_pop"),
                VfxParams::default()
            )],
            "a hit pops its amount out of the one struck for everyone who sees it"
        );
    }
    sim.forget_notified();

    stat::heal(&mut sim.world, player, 3.0);
    class::grant_xp(&mut sim.world, player, 30);
    let guarded = sim.id::<StatusEffectDef>("guarded");
    status::apply(&mut sim.world, player, guarded, 10.0, None);
    let kindled = sim.id::<StatusEffectDef>("kindled");
    status::apply(&mut sim.world, player, kindled, 10.0, None);
    sim.run(0.5);

    let plain = VfxParams::default;
    let own = ParamValue::Color(Rgba::from([90, 160, 255, 255]));
    let looks = vec![
        (
            Some(player),
            "+3".to_owned(),
            shader(&sim, "heal_pop"),
            plain(),
        ),
        (
            Some(player),
            "Level 2".to_owned(),
            shader(&sim, "level_pop"),
            plain(),
        ),
        (
            Some(player),
            "Guarded".to_owned(),
            shader(&sim, "status_pop"),
            VfxParams(vec![(notification::pop::TINT.to_owned(), own)]),
        ),
    ];
    assert_eq!(
        pops(&mut sim, 1),
        looks,
        "a status pops in the colour it names, and one that names none keeps quiet"
    );
    assert!(
        !recorded(&sim, player)
            .iter()
            .any(|(_, _, text, _)| text == "+3" || text == "4"),
        "a pop is never kept in history"
    );
}

#[test]
fn an_item_gained_reaches_the_client_as_its_inline_item_and_is_kept_so_in_history() {
    let mut sim = island(&game());
    let player = sim.join(1);
    sim.run(0.5);
    sim.forget_notified();

    sim.give(player, "tusk", 2);
    sim.give(player, "ring", 1);
    sim.run(0.5);

    let named = |sim: &Sim, key: &str| LineText::from(InlineItem::of(sim.id::<ItemDef>(key)));
    let (ring, tusk) = (named(&sim, "ring"), named(&sim, "tusk"));
    let gained: Vec<(LineText, Option<RecordTally>)> = sim
        .told(1)
        .into_iter()
        .filter_map(|notification| match notification.kind {
            NotificationKind::Feed(row) => Some((notification.text, row.tally)),
            _ => None,
        })
        .collect();
    assert!(gained.contains(&(ring.clone(), Some(RecordTally::Change(1)))));
    assert!(gained.contains(&(tusk, Some(RecordTally::Change(2)))));
    for (text, _) in &gained {
        let wire = postcard::to_allocvec(text).expect("a told line serializes");
        let received: LineText = postcard::from_bytes(&wire).expect("a told line deserializes");
        assert_eq!(&received, text);
    }
    let history = sim.world.get::<History>(player).expect("a history");
    assert!(history.records().any(|record| record.entry.text == ring));
}

/// An island with a pier the gulls haunt, a forest across the liquid that greets newcomers, and a
/// chief who taunts whoever is after his tusks.
fn game() -> Content {
    let intro = |title: &str| {
        json!({
            "type": "place",
            "name": "intro",
            "script": chain(json!({ "when_entered": { "first": true } }), json!([
                { "notify": { "notice": arrival(title), "who": told("visitor") } },
            ])),
        })
    };
    let island_modules = json!([
        intro("The island"),
        { "type": "life", "who": [{ "what": "talker.npc.json" }], "at": { "x": 2.0, "y": 2.0 } },
        {
            "type": "place",
            "name": "pier",
            "outlines": [testkit::box_border([9.5, 5.5, 2.0, 2.0])],
            "script": script(json!({
                "when_entered": { "when_entered": {}, "to": { "next": "if" } },
                "if": {
                    "if": { "holds": {
                        "type": "about",
                        "who": told("visitor"),
                        "value": {
                            "type": "remembered_within",
                            "memory": "heard_gulls",
                            "seconds": 600,
                        },
                    } },
                    "to": { "no": "remember" },
                },
                "remember": {
                    "remember": { "memory": "heard_gulls", "who": told("visitor") },
                    "to": { "next": "notify" },
                },
                "notify": { "notify": { "notice": gulls(), "who": told("visitor") } },
            })),
        },
    ]);
    Game::new()
        .area("island", &Map::open(12, 12), island_modules)
        .area("forest", &Map::open(8, 8), json!([intro("The forest")]))
        .hero("island", 3.0, 8.0)
        .edit("class", "hero", |hero| {
            hero["xp"] = json!([0, 20]);
            hero["skill_points"] = json!([1, 0])
        })
        .npc(
            "talker",
            40.0,
            json!({ "script": script(json!({
                "when_talked_to": { "when_talked_to": { "reach": 3.0 }, "to": { "next": "weather" } },
                "weather": dialogue("Fine weather.", json!([{ "label": "Goodbye." }])),
                "when_told": {
                    "when_told": { "words": ["well met"], "within": 4.0 }, "to": { "next": "greet" },
                },
                "greet": { "notify": { "notice": greeting(), "who": told("speaker") } },
            })) }),
        )
        .letters("low")
        .npc(
            "chief",
            40.0,
            json!({
                "voice": { "letters": testkit::letters("low") },
                "script": script(json!({
                    "when_near": {
                        "when_near": { "within": 8.0, "who": "characters", "fliers": true },
                        "to": { "next": "if" },
                    },
                    "if": {
                        "if": { "holds": {
                            "type": "and",
                            "of": [
                                {
                                    "type": "about",
                                    "who": told("approacher"),
                                    "value": {
                                        "type": "quest",
                                        "quest": "tusks.quest.json",
                                        "is": "active",
                                    },
                                },
                                {
                                    "type": "not",
                                    "of": {
                                        "type": "about",
                                        "who": told("approacher"),
                                        "value": {
                                            "type": "remembered_within",
                                            "memory": "taunted",
                                            "seconds": 120,
                                        },
                                    },
                                },
                            ],
                        } },
                        "to": { "yes": "remember" },
                    },
                    "remember": {
                        "remember": { "memory": "taunted", "who": told("approacher") },
                        "to": { "next": "notify" },
                    },
                    "notify": {
                        "notify": { "notice": challenge(None), "who": told("approacher") },
                        "to": { "next": "notify_2" },
                    },
                    "notify_2": { "notify": { "notice": threat(None), "who": told("approacher") } },
                })),
            }),
        )
        .npc("dummy", 40.0, json!({}))
        .item("tusk", json!({ "category": "material", "stack": 50 }))
        .asset(
            "rarities/fine.png",
            testkit::png(RARITY_ICON_SIZE.0, RARITY_ICON_SIZE.1),
        )
        .rarity(
            "fine",
            json!({
                "icon": "rarities/fine.png",
                "colours": { "from": [90, 60, 200], "to": [40, 20, 120] },
            }),
        )
        .item(
            "ring",
            json!({ "category": "material", "rarity": path("rarities", "fine") }),
        )
        .quest(
            "tusks",
            json!({
                "name": "Tusks",
                "category": "Errands",
                "blurb": "Bring tusks.",
                "goals": [{ "bring": { "item": "tusk.item.json", "count": 5 } }],
                "hand_over": "Here are your tusks.",
            }),
        )
        .status(
            "guarded",
            json!({
                "name": "Guarded",
                "icon": "icons/status.png",
                "description": "Guarded.",
                "kind": "buff",
                "pop_colour": [90, 160, 255],
            }),
        )
        .status(
            "kindled",
            json!({ "name": "Kindled", "icon": "icons/status.png", "kind": "buff" }),
        )
        .asset("icons/status.png", testkit::png(1, 1))
        .memory("heard_gulls", "never")
        .memory("taunted", "never")
        .sfx("gull_cries")
        .sfx("drums")
        .sfx("ui_refuse")
        .sfx("ui_close")
        .sfx("ui_chime")
        .sfx("level_up")
        .sfx("tally_tick")
        .sfx("quest_accepted")
        .sfx("quest_completed")
        .vfx("healed")
        .vfx("level_up")
        .vfx("defeated")
        .shader("pop")
        .shader("damage_pop")
        .shader("heal_pop")
        .shader("level_pop")
        .shader("status_pop")
        .mark("quest_ready")
        .mark("quest_offered")
        .mark("repeatable_ready")
        .mark("repeatable_offered")
        .mark("quest_in_progress")
        .mark("quest_locked")
        .load()
}

const CHIEF: Option<&str> = Some("chief.npc.json");

fn gulls() -> Value {
    json!({
        "text": "Gulls squabble over a fish head.",
        "as": { "narration": { "heading": "Gulls", "sound": "gull_cries.sound" } },
    })
}

fn greeting() -> Value {
    json!({ "text": "Well met yourself.", "as": { "narration": { "heading": "Talker" } } })
}

/// What the chief says, `by` whom where the notice names its speaker.
fn challenge(by: Option<&str>) -> Value {
    said(by, "WHO DARES?!")
}

fn threat(by: Option<&str>) -> Value {
    said(by, "I'll grind your bones!")
}

fn said(by: Option<&str>, text: &str) -> Value {
    json!({ "text": text, "as": { "speech": { "by": by } } })
}

fn arrival(title: &str) -> Value {
    json!({
        "text": "Pines close in around you.",
        "as": {
            "intro": {
                "heading": format!("<pulse>{title}</pulse>"),
                "tint": [143, 209, 139],
                "sound": "drums.sound",
            },
        },
        "lasts": 5.0,
    })
}

fn island(game: &Content) -> Sim {
    let mut sim = area(game, "island");
    held_ground::hold_whole(&mut sim.world);
    sim
}

/// The server of the area under `key`, running what raises and carries notifications.
fn area(game: &Content, key: &str) -> Sim {
    let mut sim = Sim::new(game.clone());
    sim.serve(key)
        .accept::<AreaDrawn>()
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .message::<TerminalSaid>()
        .message::<ToClient<TerminalLine>>()
        .message::<ToClient<ChatSpeaker>>()
        .add((movement::file_by_chunk, status::expire))
        .add((
            vfx::expire,
            engine::systems::player::arrival_holds,
            interact::interact_request,
            dialogue::requests,
        ))
        .plan((
            status::aspect::SettleAspects::default(),
            status::aspect::TickAspects::default(),
        ))
        .plan((
            engine::systems::roster::ListRoster::default(),
            area::object::TrackUnderfoot::default(),
            npc::ApproachWatchers::default(),
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((
            combat::tell_blows,
            interact::interactions,
            dialogue::hold,
            dialogue::refresh,
            chat::speak,
        ))
        .plan(stat::SettleVitals::default())
        .add(combat::defeats)
        .plan(actor::SettleActions::default())
        .add(belongings::notify_changes);
    chat::route_lines(&mut sim.world);
    engine::systems::spawn_scripts(&mut sim.world);
    sim
}

/// The client's player says `text` aloud, as a line typed into the terminal.
fn say(sim: &mut Sim, client: u32, text: &str) {
    let conn = sim.conn(client);
    sim.world.write_message(TerminalSaid {
        conn,
        channel: ChatChannel::Area.terminal(),
        text: text.to_owned(),
        embeds: Vec::new(),
    });
}

/// Hands `player` over from one area's server to the other's, and lets it settle in.
fn travel(from: &mut Sim, player: Entity, to: &mut Sim) -> Entity {
    let arrived = from.cross(player, to, Pos::new(3.0, 3.0));
    to.run(0.5);
    arrived
}

fn refusal(sim: &Sim) -> Notification {
    Notification::new(
        NotificationKind::error(sim.world.resource::<Content>()),
        LineText::plain("Needs 10 Gold"),
    )
}

type Popped = (Option<Entity>, String, Option<VfxShaderId>, VfxParams);

fn pops(sim: &mut Sim, client: u32) -> Vec<Popped> {
    sim.notified(client)
        .into_iter()
        .filter_map(|sent| match sent.notification.kind {
            NotificationKind::Pop { shader, params, .. } => Some((
                sent.actor,
                sent.notification.text.plain_words(sim.content()),
                shader,
                params,
            )),
            _ => None,
        })
        .collect()
}

fn recorded(sim: &Sim, player: Entity) -> Vec<(HistoryTopic, Option<String>, String, u32)> {
    sim.world
        .get::<History>(player)
        .map(|history| {
            history
                .records()
                .map(|record| {
                    let entry = &record.entry;
                    (
                        entry.topic,
                        entry.by.clone(),
                        entry.text.plain_words(sim.content()),
                        entry.repeats,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn narration(text: String) -> Notification {
    Notification::new(
        NotificationKind::Narration {
            label: "Drums".into(),
            sfx: None,
        },
        LineText::plain(text),
    )
}

fn intros(sim: &mut Sim, client: u32) -> usize {
    sim.told(client)
        .iter()
        .filter(|notification| matches!(notification.kind, NotificationKind::Intro { .. }))
        .count()
}
