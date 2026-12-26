use engine::core::math::Rgb;
use engine::systems::actor::look::LookRefusal;
use engine::systems::actor::look_change::{self, ChangeLook, LookChangeSession, LookChangeView};
use engine::systems::actor::skeleton::{LookOptionKey, PieceKey, TintName};
use engine::systems::actor::stance::HandIndex;
use engine::systems::actor::{Appearance, BodyDef, Hitbox, Pieces, held::Held};
use engine::systems::dialogue::{self, ConversationRequest};
use engine::systems::interact::{self, InteractRequest};
use engine::systems::item::ItemDef;
use engine::systems::{held_ground, movement, window};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, chain, path, told};

#[test]
fn an_npcs_script_dresses_it_anew_and_fills_its_hands() {
    struct Case {
        case: &'static str,
        steps: Value,
        body: &'static str,
        height: f64,
        hands: &'static [(HandIndex, &'static str)],
    }
    let cases = [
        Case {
            case: "a new body, then a sword in hand",
            steps: json!([
                { "change_look": {
                    "look": { "body": path("body", "giant") },
                    "holds": [path("item", "sword")],
                } },
            ]),
            body: "giant",
            height: 4.0,
            hands: &[(HandIndex::MAIN, "sword")],
        },
        Case {
            case: "a body without hands shows nothing it held",
            steps: json!([
                { "change_look": { "holds": [path("item", "sword")] } },
                { "change_look": { "look": { "body": path("body", "slime") } } },
            ]),
            body: "slime",
            height: 1.0,
            hands: &[],
        },
    ];
    for case in cases {
        let mut sim = Sim::new(game(case.steps).load());
        sim.serve("room")
            .plan(engine::core::script::run::FlowRunner::default());
        engine::systems::spawn_scripts(&mut sim.world);
        held_ground::hold_whole(&mut sim.world);
        let guard = sim.npc("guard");
        sim.tick();

        let body = sim.id::<BodyDef>(case.body);
        assert_eq!(
            sim.world.get::<Appearance>(guard),
            Some(&Appearance::of(body)),
            "{}",
            case.case
        );
        assert_eq!(
            sim.world
                .get::<Hitbox>(guard)
                .map(|hitbox| hitbox.0.height.0),
            Some(case.height),
            "{}: hit as the new body is",
            case.case
        );
        let hands = case
            .hands
            .iter()
            .map(|(hand, item)| (*hand, sim.id::<ItemDef>(item)))
            .collect();
        assert_eq!(
            sim.world.get::<Held>(guard).map(|held| held.hands.clone()),
            Some(hands),
            "{}",
            case.case
        );
    }
}

#[test]
fn a_script_dressing_an_npc_in_a_look_its_body_cannot_wear_is_refused() {
    let report = game(json!([{ "change_look": {
        "look": { "body": path("body", "giant"), "colours": { "fur": [1, 2, 3] } },
    } }]))
    .try_load()
    .err()
    .expect("refused");
    let rules: Vec<&str> = report
        .errors
        .iter()
        .filter(|error| error.file == path("npc", "guard"))
        .map(|error| error.problem.rule)
        .collect();
    assert_eq!(rules, ["unknown paint"], "{report}");
}

#[test]
fn a_look_opened_for_change_takes_a_change_of_what_was_opened_and_refuses_any_other() {
    let mut sim = changing_room();
    let player = sim.join(1);
    let conn = sim.conn(1);
    let stand = sim.object("stand");
    let open = |sim: &mut Sim| {
        sim.send(conn, InteractRequest { target: stand });
        assert!(
            sim.run_until(20.0, |world| world.get::<LookChangeView>(player).is_some()),
            "the look never opened for change"
        );
        sim.world
            .get::<LookChangeView>(player)
            .cloned()
            .expect("open")
    };
    let worn = |sim: &Sim| {
        sim.world
            .get::<Appearance>(player)
            .cloned()
            .expect("a look")
    };

    let view = open(&mut sim);
    assert_eq!(view.first, Some(LookOptionKey::new("hair")));
    let mut long_hair = worn(&sim);
    long_hair.pieces = {
        let (hero, key) = (sim.id::<BodyDef>("hero"), PieceKey::new("long_hair"));
        let pieces = sim.content().built::<Pieces>();
        vec![pieces.of(sim.content(), hero, &key).expect("a piece")]
    };
    sim.send(
        conn,
        ChangeLook {
            step: view.step,
            appearance: long_hair.clone(),
        },
    );
    sim.tick();
    assert_eq!(worn(&sim), long_hair, "a change of what it opened is given");
    assert!(
        sim.world.get::<LookChangeView>(player).is_none() && sim.conversation(1).is_none(),
        "the window closes once its change is given"
    );

    let view = open(&mut sim);
    let mut darker = long_hair.clone();
    darker.colours.0.insert(TintName::new("skin"), DARK);
    sim.send(
        conn,
        ChangeLook {
            step: view.step,
            appearance: darker,
        },
    );
    sim.tick();
    assert_eq!(
        worn(&sim),
        long_hair,
        "a change of what it didn't open is refused"
    );
    let refused = sim
        .world
        .get::<LookChangeView>(player)
        .and_then(|view| view.refused.clone());
    assert_eq!(
        refused,
        Some(LookRefusal {
            option: Some(LookOptionKey::new("skin"))
        }),
        "the refusal names the option changed"
    );
}

/// A look change opens for whoever uses what opens it, whatever their class, so a game with a
/// class whose body offers no hair refuses the stand that opens it.
#[test]
fn a_look_change_that_offers_what_one_classes_body_lacks_is_refused_naming_that_body() {
    let report = changing_game()
        .body("ogre", 3.0)
        .row(
            "class",
            "brute",
            json!({
                "name": "Brute",
                "icon": "icons/hero.png",
                "look": { "body": path("body", "ogre") },
                "xp": [0],
                "skill_points": [1],
            }),
        )
        .edit_settings(|settings| {
            settings["player"]["classes"]
                .as_array_mut()
                .expect("classes")
                .push(json!(path("class", "brute")));
        })
        .try_load()
        .err()
        .expect("refused");
    let told: Vec<(&str, String)> = report
        .errors
        .iter()
        .map(|error| (error.problem.rule, error.problem.to_string()))
        .collect();
    assert!(
        matches!(&told[..], [("unknown look option", told)] if told.contains("ogre") && told.contains("hair")),
        "{report}"
    );
}

/// A room with a stand that opens its user's hair for change, and a hero whose body lets its player
/// choose hair and skin.
fn changing_room() -> Sim {
    let mut sim = Sim::new(changing_game().load());
    sim.serve("room")
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .accept::<ChangeLook>()
        .add((
            interact::interact_request,
            dialogue::requests,
            look_change::requests,
        ))
        .plan((
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((
            interact::interactions,
            dialogue::hold,
            dialogue::refresh,
            window::hold::<LookChangeSession>,
        ));
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

fn changing_game() -> Game {
    Game::new()
        .area(
            "room",
            &Map::open(9, 9),
            json!([{
                "type": "thing",
                "name": "stand",
                "at": { "x": 4.0, "y": 4.0 }, "use": { "title": "Stand", "reach": 2.0 },
                "prop": path("prop", "stand"),
                "script": chain(json!({ "when_used": {} }), json!([{ "open_look_change": {
                    "offers": ["hair"],
                    "first": "hair",
                    "who": told("user"),
                } }])),
            }]),
        )
        .prop("stand", json!([]))
        .hero("room", 4.0, 3.0)
        .pieces("hero", "hair", &["long_hair"])
        .pieces("hero", "head", &["bald"])
        .edit("body", "hero", |hero| {
            hero["wears"] = json!(["bald"]);
            hero["paints"] = json!({ "skin": { "label": "Skin", "colour": PALE.0, "swatches": [
                { "label": "Pale", "colour": PALE.0 },
                { "label": "Dark", "colour": DARK.0 },
            ] } });
            hero["players_choose"] = json!([{ "pieces": "hair" }, { "paint": "skin" }]);
        })
}

const PALE: Rgb = Rgb([250, 220, 200]);
const DARK: Rgb = Rgb([90, 60, 40]);

/// A room where a guard does `steps` as it wakes; a giant's body with hands and a slime's without
/// to dress it in, and a sword to show.
fn game(steps: Value) -> Game {
    Game::new()
        .area(
            "room",
            &Map::open(9, 9),
            json!([{ "type": "life", "who": [{ "what": "guard.npc.json" }], "at": { "x": 6.0, "y": 6.0 } }]),
        )
        .hero("room", 2.0, 2.0)
        .body("giant", 4.0)
        .body("slime", 1.0)
        .edit("body", "slime", |slime| slime["hands"] = json!([]))
        .sword()
        .npc(
            "guard",
            30.0,
            json!({ "script": chain(json!({ "when_started": {} }), steps) }),
        )
}
