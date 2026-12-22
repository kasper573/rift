use std::sync::mpsc::channel;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use engine::core::content::Content;
use engine::systems::account::AccountId;
use engine::systems::item::ItemDef;
use engine::systems::launch::{TEST_CHARACTER_ROUTE, fake_token};
use engine::systems::player::characters::OnlineCharacters;
use game_server::asking::Auth;
use game_server::test_characters::{TestCharacters, routes};
use serde_json::{Value, json};
use testkit::{Game, Map, path};
use tower::ServiceExt;

const LAST_XP: u32 = 100;

#[tokio::test]
async fn a_posted_character_is_played_by_the_account_that_posted_it() {
    let content = game().load();
    let server = Server::of(&content);
    let mut hero = hero();
    hero["bag"] = json!([{ "slot": 0, "item": path("item", "coin"), "count": 20 }]);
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
async fn a_server_that_hands_out_no_test_characters_has_no_place_to_post_one() {
    let content = game().load();
    let closed = routes(None, Auth::Fake, content);
    let (status, _) = post(closed, json!({ "test_character": hero() })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_posted_character_is_held_to_what_a_file_is() {
    let content = game().load();
    let server = Server::of(&content);
    let vault = json!({ "area": path("area", "vault"), "x": 3.0, "y": 3.0 });
    let coins = |slot: u32, count: u32| json!({ "slot": slot, "item": path("item", "coin"), "count": count });
    let mut slipped = Vec::new();
    for (what, field, value, rule) in [
        (
            "more stacks than the bag holds",
            "bag",
            json!([coins(0, 1), coins(1, 1), coins(2, 1)]),
            "slot past the bag",
        ),
        (
            "a stack past its most",
            "bag",
            json!([coins(0, 21)]),
            "bag too full",
        ),
        (
            "more ranks than its level grants",
            "skills",
            json!([{ "node": "guard", "rank": 2 }]),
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
            json!([{ "slot": 0, "item": path("item", "token") }]),
            "missing file",
        ),
        (
            "a file things start from, which is none itself",
            "bag",
            json!([{ "slot": 0, "item": "starter/default.item.json" }]),
            "missing file",
        ),
        ("a field it has not", "admin", json!(true), "unknown field"),
    ] {
        let mut asked = hero();
        asked[field] = value;
        let (status, said) = server.post(json!({ "test_character": asked })).await;
        if status != StatusCode::BAD_REQUEST || !said.contains(rule) {
            slipped.push(format!("{what}: {status} {said}"));
        }
    }
    assert!(slipped.is_empty(), "{slipped:#?}");
    let (status, said) = server
        .post(json!({ "test_character": hero(), "start": vault }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(said.contains("starts in an instance"), "{said}");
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

    hero["skills"] = json!([{ "node": "guard", "rank": 3 }]);
    let (status, said) = server.post(json!({ "test_character": hero })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(said.contains("too many ranks"), "{said}");
}

/// The routes of a server that hands out test characters, and what it handed out.
struct Server {
    characters: TestCharacters,
    routes: Router,
}

impl Server {
    fn of(content: &Content) -> Server {
        let (stages, _) = channel();
        let characters = TestCharacters::new(OnlineCharacters::default(), stages);
        Server {
            routes: routes(Some(characters.clone()), Auth::Fake, content.clone()),
            characters,
        }
    }

    async fn post(&self, asked: Value) -> (StatusCode, String) {
        post(self.routes.clone(), asked).await
    }
}

async fn post(routes: Router, asked: Value) -> (StatusCode, String) {
    let request = Request::post(TEST_CHARACTER_ROUTE)
        .header("Authorization", fake_token("wren"))
        .body(Body::from(asked.to_string()))
        .expect("a request");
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
        "appearance": { "model": path("model", "hero") },
        "start": "initial_spawn",
    })
}

/// A village to start in, a vault entered only as an instance, a bag of two slots, a coin that
/// was made as a token, and a class of two levels with one skill to learn.
fn game() -> Game {
    Game::new()
        .area("village", &Map::open(9, 9), json!([]))
        .area("vault", &Map::open(9, 9), json!([]))
        .edit("area", "vault", |vault| {
            vault["instance"] = json!({
                "players": { "least": 1, "most": 1 },
                "entry": {
                    "needs": [{ "item": path("item", "token"), "count": 1 }],
                    "empty": "Nothing is inserted.",
                    "wrong": "{items} is not what it takes.",
                    "right": "That is what it takes.",
                },
                "cooldown": 60.0,
                "goals": [{ "type": "task", "task": "read", "label": "Read the ledger" }],
                "empties_after": 300.0,
                "closes_after": 30.0,
            });
        })
        .hero("village", 4.0, 4.0)
        .edit_settings(|settings| settings["slots"]["bag"] = json!(2))
        .item(
            "token",
            json!({ "kind": { "type": "resource" }, "modules": [{ "type": "stack", "max": 20 }] }),
        )
        .rename("item", "token", "coin")
        .edit("class", "hero", |hero| {
            hero["tree"] = json!({
                "guard": { "skill": path("skill", "guard"), "at": { "x": 0.0, "y": 0.0 } },
            });
            hero["levels"] = json!([
                { "xp": 0, "skill_points": 1 },
                { "xp": LAST_XP, "skill_points": 1 },
            ]);
        })
        .row(
            "skill",
            "guard",
            json!({
                "name": "Guard",
                "icon": "icons/hero.png",
                "target": { "type": "caster" },
                "cooldown": 600.0,
                "levels": [{ "cost": 1 }, { "cost": 1 }, { "cost": 1 }],
                "modules": [{ "type": "script", "script": path("script", "mends") }],
            }),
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
