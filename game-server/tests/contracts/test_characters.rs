use std::sync::mpsc::{Receiver, channel};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use engine::core::content::Content;
use engine::systems::account::AccountId;
use engine::systems::item::ItemDef;
use engine::systems::launch::{TEST_CHARACTER_ROUTE, fake_token};
use engine::systems::player::ClientId;
use engine::systems::player::characters::{CharacterId, CharacterInWorld, OnlineCharacters};
use engine::systems::player::standing::StandingCharacter;
use engine::systems::staging::STAGING_ROUTE;
use game_server::asking::Auth;
use game_server::test_characters::{TestAsked, TestCharacters, routes};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, path};
use tower::ServiceExt;

const LAST_XP: u32 = 100;

#[tokio::test]
async fn a_posted_character_is_played_by_the_account_that_posted_it() {
    let content = game().load();
    let server = Server::of(&content);
    let mut hero = hero();
    hero["bag"] = json!([{ "item": path("item", "coin"), "count": 20 }]);
    assert_eq!(
        server.post(json!({ "test_character": hero })).await.0,
        StatusCode::NO_CONTENT
    );

    let join_as = server.characters.take(&account()).expect("handed out");
    assert_eq!(join_as.start.area.path(&content), path("area", "village"));
    let carried: Vec<_> = join_as
        .snapshot
        .bag
        .iter()
        .map(|entry| (entry.item, entry.count))
        .collect();
    let coin = content
        .by_path::<ItemDef>(&path("item", "coin"))
        .expect("a coin");
    assert_eq!(carried, [(coin, 20)]);
    assert!(server.characters.take(&account()).is_none(), "once");
}

#[tokio::test]
async fn a_server_that_hands_out_no_test_characters_has_no_place_to_post_one_or_ask_for_one() {
    let content = game().load();
    let closed = routes(None, Auth::Fake, content);
    let (status, _) = post(closed.clone(), json!({ "test_character": hero() })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = ask(closed.clone(), "wren").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let staging = Request::post(STAGING_ROUTE)
        .header("Authorization", fake_token("wren"))
        .body(Body::from("{}"))
        .expect("a request");
    assert_eq!(answered(closed, staging).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_character_asked_for_as_it_stands_is_handed_to_its_own_account_as_one_it_may_post_again()
{
    let content = game().load();
    let server = Server::of(&content);
    let mut hero = hero();
    hero["bag"] = json!([{ "item": path("item", "coin"), "count": 20 }]);
    hero["start"] = json!({ "area": path("area", "village"), "x": 6.0, "y": 2.0 });
    server.post(json!({ "test_character": hero })).await;
    let join_as = server.characters.take(&account()).expect("handed out");
    let mut village = Sim::new(content.clone());
    village.serve("village");
    village.join_as(WREN.0, join_as);
    server.in_world(&account(), WREN, None);

    let (status, standing) = server.ask("wren", &village).await;
    assert_eq!(status, StatusCode::OK, "{standing}");
    let standing: Value = serde_json::from_str(&standing).expect("an answer in JSON");
    let character = &standing["test_character"];
    assert_eq!(character["bag"], hero["bag"]);
    assert_eq!(character["start"]["area"], hero["start"]["area"]);

    server.online.held().clear();
    let (status, said) = server.post(standing).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    let again = server
        .characters
        .take(&account())
        .expect("handed out again");
    assert_eq!(again.start.area.path(&content), path("area", "village"));
    assert!(
        again.start.at.distance_to((6.0, 2.0).into()) <= 1.5,
        "stands at {:?}",
        again.start.at
    );
}

#[tokio::test]
async fn an_account_is_told_of_no_character_but_the_test_character_it_plays() {
    let content = game().load();
    let server = Server::of(&content);
    let mut village = Sim::new(content.clone());
    village.serve("village");
    village.join(WREN.0);
    server.in_world(&account(), WREN, None);
    let mut told = Vec::new();
    for (whose, asks) in [
        (
            "another account's",
            ask(server.routes.clone(), "moth").await,
        ),
        (
            "another account's, named in the address",
            ask_at(
                server.routes.clone(),
                &format!("{TEST_CHARACTER_ROUTE}?account=wren&client=1"),
                "moth",
            )
            .await,
        ),
    ] {
        if asks.0 != StatusCode::NOT_FOUND {
            told.push(format!("{whose}: {asks:?}"));
        }
    }
    let saved = testkit::saved_as().id;
    server.in_world(&account(), WREN, Some(saved));
    let asks = server.ask("wren", &village).await;
    if asks.0 != StatusCode::NOT_FOUND {
        told.push(format!("its own saved character: {asks:?}"));
    }
    let (status, _) = ask(server.routes.clone(), "").await;
    if status != StatusCode::UNAUTHORIZED {
        told.push(format!("nobody's: {status}"));
    }
    assert!(told.is_empty(), "{told:#?}");
}

#[tokio::test]
async fn a_posted_character_is_held_to_what_a_file_is() {
    let content = game().load();
    let server = Server::of(&content);
    let vault = json!({ "area": path("area", "vault"), "x": 3.0, "y": 3.0 });
    let coins = |count: u32| json!({ "item": path("item", "coin"), "count": count });
    let mut slipped = Vec::new();
    for (what, field, value, rule) in [
        (
            "more stacks than the bag holds",
            "bag",
            json!([coins(1), coins(1), coins(1)]),
            "bag too full",
        ),
        (
            "a stack past its most",
            "bag",
            json!([coins(21)]),
            "bag too full",
        ),
        (
            "more ranks than its level grants",
            "skills",
            json!({ (path("skill", "guard")): 2 }),
            "too many ranks",
        ),
        (
            "an area entered only as an instance",
            "start",
            vault.clone(),
            "starts in an instance",
        ),
        (
            "a place off the ground",
            "start",
            json!({ "area": path("area", "village"), "x": 300.0, "y": 3.0 }),
            "not walkable",
        ),
        (
            "an item by what saves know it by",
            "bag",
            json!([{ "item": path("item", "token") }]),
            "missing file",
        ),
        (
            "a file things start from, which is none itself",
            "bag",
            json!([{ "item": "starter/default.item.json" }]),
            "missing file",
        ),
        ("a field it has not", "admin", json!(true), "unknown field"),
        (
            "a skill of no tree of its class",
            "skills",
            json!({ (path("skill", "smite")): 1 }),
            "not in the tree",
        ),
        (
            "a bar past its slots",
            "bar",
            json!(vec![path("item", "coin"); 500]),
            "bar too full",
        ),
        (
            "worn, though it is no equipment",
            "wears",
            json!([path("item", "coin")]),
            "not equipment",
        ),
        (
            "a status past all strength",
            "statuses",
            json!([{ "status": path("status_effect", "burning"), "power": 1e39 }]),
            "out of range",
        ),
        (
            "one status over and over",
            "statuses",
            json!(vec![
                json!({ "status": path("status_effect", "burning") });
                5000
            ]),
            "status twice",
        ),
        (
            "a name that fills every screen",
            "name",
            json!("W".repeat(100_000)),
            "too long",
        ),
        (
            "no name a command could reach it by",
            "name",
            json!(""),
            "no command can type",
        ),
    ] {
        let mut asked = hero();
        asked[field] = value;
        let (status, said) = server.post(json!({ "test_character": asked })).await;
        if status != StatusCode::BAD_REQUEST || !said.contains(rule) {
            slipped.push(format!("{what}: {status} {said}"));
        }
    }
    assert!(slipped.is_empty(), "{slipped:#?}");
    let village = |x: f64| json!({ "area": path("area", "village"), "x": x, "y": 3.0 });
    let nowhere = json!({ "area": path("area", "nowhere"), "x": 3.0, "y": 3.0 });
    for (what, start, rule) in [
        ("an instance", vault, "starts in an instance"),
        ("off the ground", village(300.0), "not walkable"),
        ("past every number", village(1e300), "not walkable"),
        ("no area of the game", nowhere, "missing file"),
    ] {
        let asked = json!({ "test_character": hero(), "start": start });
        let (status, said) = server.post(asked).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {said}");
        assert!(said.contains(rule), "{what}: {said}");
    }
    assert!(server.characters.take(&account()).is_none());
}

#[tokio::test]
async fn xp_past_the_last_level_gives_no_more_than_the_last_level_does() {
    let content = game().load();
    let server = Server::of(&content);
    let mut hero = hero();
    hero["xp"] = json!(u32::MAX);
    assert_eq!(
        server
            .post(json!({ "test_character": hero.clone() }))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let snapshot = server
        .characters
        .take(&account())
        .expect("handed out")
        .snapshot;
    let class = snapshot.class.get(&content);
    assert_eq!(class.level_at(snapshot.xp), class.level_at(LAST_XP));
    assert_eq!(
        class.granted_points(snapshot.xp),
        class.granted_points(LAST_XP)
    );

    hero["skills"] = json!({ (path("skill", "guard")): 3 });
    let (status, said) = server.post(json!({ "test_character": hero })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(said.contains("too many ranks"), "{said}");
}

const WREN: ClientId = ClientId(1);

/// The routes of a server that hands out test characters, what it handed out, who is in a world
/// and what was asked of the worlds.
struct Server {
    characters: TestCharacters,
    online: OnlineCharacters,
    asked: Receiver<TestAsked>,
    routes: Router,
}

impl Server {
    fn of(content: &Content) -> Server {
        let (asks, asked) = channel();
        let online = OnlineCharacters::default();
        let characters = TestCharacters::new(online.clone(), asks);
        Server {
            routes: routes(Some(characters.clone()), Auth::Fake, content.clone()),
            characters,
            online,
            asked,
        }
    }

    /// Has `account` play a character as `client`: one of its own saved ones, or a test character.
    fn in_world(&self, account: &AccountId, client: ClientId, character: Option<CharacterId>) {
        self.online.held().insert(
            account.clone(),
            CharacterInWorld {
                client,
                character,
                leaves: None,
            },
        );
    }

    async fn post(&self, asked: Value) -> (StatusCode, String) {
        post(self.routes.clone(), asked).await
    }

    /// What `account` is told of its character, while the server steps `world`.
    async fn ask(&self, account: &str, world: &Sim) -> (StatusCode, String) {
        let answer = ask(self.routes.clone(), account);
        let step = async {
            tokio::task::yield_now().await;
            for asked in self.asked.try_iter() {
                if let TestAsked::Standing(asked) = asked {
                    let _ = asked
                        .answer
                        .send(StandingCharacter::of(&world.world, asked.client));
                }
            }
        };
        tokio::join!(answer, step).0
    }
}

async fn post(routes: Router, asked: Value) -> (StatusCode, String) {
    let request = Request::post(TEST_CHARACTER_ROUTE)
        .header("Authorization", fake_token("wren"))
        .body(Body::from(asked.to_string()))
        .expect("a request");
    answered(routes, request).await
}

async fn ask(routes: Router, account: &str) -> (StatusCode, String) {
    ask_at(routes, TEST_CHARACTER_ROUTE, account).await
}

async fn ask_at(routes: Router, address: &str, account: &str) -> (StatusCode, String) {
    let request = Request::get(address)
        .header("Authorization", fake_token(account))
        .body(Body::empty())
        .expect("a request");
    answered(routes, request).await
}

async fn answered(routes: Router, request: Request<Body>) -> (StatusCode, String) {
    let response = routes.oneshot(request).await.expect("an answer");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    (status, String::from_utf8(body.to_vec()).expect("words"))
}

fn account() -> AccountId {
    AccountId("wren".to_owned())
}

fn hero() -> Value {
    json!({
        "name": "Wren",
        "class": path("class", "hero"),
    })
}

/// A village to start in, a vault entered only as an instance, a bag of two slots, a coin that
/// was made as a token, and a class of two levels with one skill to learn.
fn game() -> Game {
    Game::new()
        .area("village", &Map::open(9, 9), json!([]))
        .area("vault", &Map::open(9, 9), json!([]))
        .edit("area", "vault", |vault| {
            vault["private"] = json!({
                "players": [1, 1],
                "price": [{ "item": path("item", "token") }],
                "says": {
                    "empty": "Nothing is inserted.",
                    "wrong": "{items} is not what it takes.",
                    "right": "That is what it takes.",
                },
                "cooldown": 60.0,
                "goals": [{ "task": { "task": "read", "label": "Read the ledger" } }],
                "empties_after": 300.0,
                "closes_after": 30.0,
            });
        })
        .hero("village", 4.0, 4.0)
        .edit_settings(|settings| settings["slots"]["bag"] = json!(2))
        .item("token", json!({ "category": "material", "stack": 20 }))
        .rename("item", "token", "coin")
        .edit("class", "hero", |hero| {
            hero["tree"] = json!([
                { "key": "guard", "skill": path("skill", "guard"), "at": [0.0, -0.428571] },
            ]);
            hero["xp"] = json!([0, LAST_XP]);
            hero["skill_points"] = json!([1, 1]);
        })
        .row(
            "skill",
            "guard",
            json!({
                "name": "Guard",
                "icon": "icons/hero.png",
                "target": "self",
                "points": [1, 1, 1],
                "cooldown": 600.0,
                "scripts": [{ "script": path("script", "mends") }],
            }),
        )
        .row(
            "skill",
            "smite",
            json!({
                "name": "Smite",
                "icon": "icons/hero.png",
                "target": "self",
                "points": [1],
                "cooldown": 600.0,
                "scripts": [{ "script": path("script", "mends") }],
            }),
        )
        .status(
            "burning",
            json!({ "name": "Burning", "icon": "icons/hero.png", "kind": "debuff" }),
        )
        .script(
            "mends",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "mend" },
                "mend": { "type": "heal", "who": { "type": "skill_targets" }, "by": 1.0 },
            }),
        )
}
