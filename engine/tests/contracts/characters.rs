use engine::core::store::{RecordStore, RecordStoreAddress};
use engine::core::time::{DayTold, UnixMillis};
use engine::systems::account::{AccountId, AccountIdentity};
use engine::systems::actor::appearance::BodySize;
use engine::systems::actor::look::LookRefusal;
use engine::systems::actor::skeleton::LookOptionKey;
use engine::systems::area::CharacterPlaceIndex;
use engine::systems::class::ClassDef;
use engine::systems::player::ClientId;
use engine::systems::player::characters::{
    AccountCharacters, AttemptKey, CharacterCard, CharacterInWorld, CharacterNameVerdict,
    CreateCharacter, CreateRefusal, DeleteCharacter, DeleteRefusal, OnlineCharacters,
    PendingSessions, SessionCharacter, SessionRefusal, SessionTicket,
};
use engine::systems::save::DepartedCharacters;
use serde_json::json;
use testkit::{BODY, Declared, Game, Map, path};

#[test]
fn an_account_makes_characters_at_free_places_each_named_a_name_no_other_has() {
    let desk = Desk::open();
    desk.run(async |characters, content| {
        let (nell, otto, pia) = (account("nell"), account("otto"), account("pia"));
        let made = characters
            .create(&nell, desk.ask(1, "Wynn", 0), NOW)
            .await
            .expect("the store answers")
            .expect("made");
        assert_eq!(made.name, "Wynn");
        let again = characters.create(&nell, desk.ask(1, "Wynn", 0), NOW).await;
        assert_eq!(
            again.expect("the store answers"),
            Ok(made.clone()),
            "a request sent again is answered as it was, not made twice"
        );
        assert_eq!(
            roster(&characters, &nell).await,
            std::slice::from_ref(&made)
        );

        let taken = characters.create(&otto, desk.ask(2, "wynn", 0), NOW).await;
        assert_eq!(
            taken.expect("the store answers"),
            Err(name(CharacterNameVerdict::Taken))
        );
        let verdict = |name: &'static str| characters.name_verdict(name);
        assert_eq!(verdict("ＷＹＮＮ").await, Ok(CharacterNameVerdict::Taken));
        assert_eq!(verdict("Ingo").await, Ok(CharacterNameVerdict::Free));
        assert_eq!(
            verdict("E").await,
            Ok(CharacterNameVerdict::TooShort { min: 2 })
        );

        let (first, second) = tokio::join!(
            characters.create(&otto, desk.ask(3, "Ingo", 0), NOW),
            characters.create(&pia, desk.ask(4, "ingo", 0), NOW),
        );
        let mut answers = [first, second].map(|answer| answer.expect("the store answers").is_ok());
        answers.sort();
        assert_eq!(
            answers,
            [false, true],
            "of two claims of one name at once, one wins"
        );

        let refusals = [
            (
                "a place the account holds",
                desk.ask(5, "Fenn", 0),
                CreateRefusal::PlaceTaken,
            ),
            (
                "a place the scene lacks",
                desk.ask(6, "Fenn", 3),
                CreateRefusal::PlaceTaken,
            ),
            (
                "a class the game doesn't offer",
                CreateCharacter {
                    class: Some(content.declared::<ClassDef>("rogue").expect("declared")),
                    ..desk.ask(7, "Fenn", 1)
                },
                CreateRefusal::Class,
            ),
            (
                "a look no option offers",
                CreateCharacter {
                    appearance: Some(engine::systems::actor::Appearance {
                        size: BodySize(2.0),
                        ..desk.preset()
                    }),
                    ..desk.ask(8, "Fenn", 1)
                },
                CreateRefusal::Look {
                    refusal: LookRefusal {
                        option: Some(LookOptionKey::new("size")),
                    },
                },
            ),
        ];
        for (case, asked, refusal) in refusals {
            let answer = characters.create(&nell, asked, NOW).await;
            assert_eq!(answer.expect("the store answers"), Err(refusal), "{case}");
        }
        for (key, (name, place)) in [("Fenn", 1), ("Cole", 2)].into_iter().enumerate() {
            let answer = characters.create(&nell, desk.ask(10 + key as u64, name, place), NOW);
            assert!(answer.await.expect("the store answers").is_ok(), "{name}");
        }
        let full = characters.create(&nell, desk.ask(20, "Dara", 3), NOW).await;
        assert_eq!(
            full.expect("the store answers"),
            Err(CreateRefusal::PlaceTaken),
            "an account holds as many characters as the scene has places"
        );
    });
}

#[test]
fn a_character_in_a_world_keeps_its_account_from_playing_another_and_from_deleting_it() {
    let desk = Desk::open();
    desk.run(async |characters, _| {
        let (nell, otto) = (account("nell"), account("otto"));
        let mut made = Vec::new();
        for (key, (name, place)) in [("Wynn", 0), ("Fenn", 1)].into_iter().enumerate() {
            let answer = characters.create(&nell, desk.ask(key as u64, name, place), NOW);
            made.push(answer.await.expect("the store answers").expect("made"));
        }
        let (wynn, fenn) = (made[0].id.clone(), made[1].id.clone());
        let leaves = UnixMillis(NOW.0 + 30_000);
        characters.online.held().insert(
            nell.clone(),
            CharacterInWorld {
                client: ClientId(1),
                character: Some(wynn.clone()),
                leaves: Some(leaves),
            },
        );
        let session = characters.session(&nell, Some(&fenn), false).await;
        assert!(matches!(
            session.expect("the store answers"),
            Err(SessionRefusal::AnotherInWorld { leaves: Some(at) }) if at == leaves
        ));
        let session = characters.session(&nell, Some(&wynn), false).await;
        assert!(matches!(
            session.expect("the store answers"),
            Ok(SessionCharacter::InPlay)
        ));
        let lingering = roster(&characters, &nell).await;
        let shown = lingering
            .iter()
            .find(|card| card.id == wynn)
            .expect("listed");
        assert_eq!(shown.lingers_until, Some(leaves));
        let typed = |name: &str| DeleteCharacter {
            typed_name: name.to_owned(),
        };
        let deleted = characters.delete(&nell, &wynn, &typed("Wynn")).await;
        assert_eq!(
            deleted.expect("the store answers"),
            Err(DeleteRefusal::InWorld)
        );

        characters.online.held().clear();
        let deleted = characters.delete(&nell, &wynn, &typed("Wyn")).await;
        assert_eq!(
            deleted.expect("the store answers"),
            Err(DeleteRefusal::WrongName)
        );
        let deleted = characters.delete(&nell, &wynn, &typed(" wynn ")).await;
        assert_eq!(deleted.expect("the store answers"), Ok(()));
        assert_eq!(roster(&characters, &nell).await, [made[1].clone()]);
        assert_eq!(
            characters.name_verdict("Wynn").await,
            Ok(CharacterNameVerdict::Free),
            "a deleted character's name is free again"
        );

        let read = characters.session(&nell, Some(&fenn), false).await;
        assert!(matches!(
            read.expect("the store answers"),
            Ok(SessionCharacter::Read(_))
        ));
        let deleted = characters.delete(&nell, &fenn, &typed("Fenn")).await;
        assert_eq!(
            deleted.expect("the store answers"),
            Err(DeleteRefusal::InWorld),
            "a character let in to play can't be deleted while its client may still join"
        );
        let others = characters.session(&otto, Some(&fenn), false).await;
        assert!(matches!(
            others.expect("the store answers"),
            Err(SessionRefusal::Unknown)
        ));
        let none = characters.session(&nell, None, false).await;
        assert!(matches!(
            none.expect("the store answers"),
            Err(SessionRefusal::NoneChosen)
        ));
        let staged = characters.session(&nell, None, true).await;
        assert!(matches!(
            staged.expect("the store answers"),
            Ok(SessionCharacter::InPlay)
        ));
    });
}

#[test]
fn an_account_waits_with_one_sign_in_at_a_time_however_many_it_asks_for() {
    let sessions = PendingSessions::new(JOINS_WITHIN);
    let (nell, otto) = (identity("nell"), identity("otto"));
    for ticket in 1..=3 {
        sessions.put(
            SessionTicket(ticket),
            nell.clone(),
            SessionCharacter::InPlay,
        );
    }
    sessions.put(SessionTicket(4), otto.clone(), SessionCharacter::InPlay);
    let joins = |ticket| {
        sessions
            .take(SessionTicket(ticket))
            .map(|pending| pending.identity.id.0)
    };
    assert_eq!(
        (1..=4).map(joins).collect::<Vec<_>>(),
        [None, None, Some("nell".to_owned()), Some("otto".to_owned())],
        "a sign-in takes the place of the one its account waited with, so no client holds the server's memory with sign-ins it never joins"
    );
}

const NOW: UnixMillis = UnixMillis(1_000_000_000);
const JOINS_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

/// The characters of a game whose scene has three places and whose hero's skeleton offers its
/// bodies and a size, kept in a store of their own.
struct Desk {
    runtime: tokio::runtime::Runtime,
    characters: AccountCharacters,
    content: engine::core::content::Content,
    _folder: tempfile::TempDir,
}

impl Desk {
    fn open() -> Desk {
        let content = game().load();
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let folder = tempfile::tempdir().expect("a folder for the store");
        let address = RecordStoreAddress::file(&folder.path().join("records.sqlite"));
        let store = runtime
            .block_on(RecordStore::open(&address))
            .expect("a file opens");
        let characters = AccountCharacters::new(
            content.clone(),
            store,
            DepartedCharacters::default(),
            OnlineCharacters::default(),
            JOINS_WITHIN,
        );
        Desk {
            runtime,
            characters,
            content,
            _folder: folder,
        }
    }

    fn run(&self, test: impl AsyncFnOnce(AccountCharacters, engine::core::content::Content)) {
        self.runtime
            .block_on(test(self.characters.clone(), self.content.clone()));
    }

    /// A request, the `key`th, for a character called `name` at the place numbered `place`, in
    /// its class's starting look.
    fn ask(&self, key: u64, name: &str, place: u32) -> CreateCharacter {
        CreateCharacter {
            request: AttemptKey(key),
            name: name.to_owned(),
            class: None,
            place: CharacterPlaceIndex(place),
            appearance: None,
        }
    }

    /// The look the hero class starts a character in.
    fn preset(&self) -> engine::systems::actor::Appearance {
        let hero = self
            .content
            .declared::<ClassDef>("knight")
            .expect("declared");
        hero.get(&self.content).look.resolve(&self.content).clone()
    }
}

fn game() -> Game {
    Game::new()
        .area("start", &Map::open(8, 8), json!([]))
        .hero("start", 1.0, 1.0)
        .engine_rows()
        .edit("skeleton", BODY, |skeleton| {
            skeleton["look"] = json!([
                { "type": "model", "key": "body", "label": "Body" },
                { "type": "size", "key": "size", "label": "Size", "least": 0.9, "most": 1.1 },
            ])
        })
        .row(
            "class",
            "rogue",
            json!({
                "name": "Rogue",
                "icon": "icons/hero.png",
                "look": { "preset": path("model_preset", "hero") },
                "xp": [0],
                "skill_points": [1],
            }),
        )
        .rename("class", "hero", "knight")
}

fn account(name: &str) -> AccountId {
    AccountId(name.to_owned())
}

fn identity(name: &str) -> AccountIdentity {
    AccountIdentity {
        id: account(name),
        name: name.to_owned(),
        roles: Vec::new(),
    }
}

fn name(verdict: CharacterNameVerdict) -> CreateRefusal {
    CreateRefusal::Name { verdict }
}

async fn roster(characters: &AccountCharacters, account: &AccountId) -> Vec<CharacterCard> {
    characters
        .roster(
            account,
            None,
            DayTold {
                now: NOW,
                day: None,
            },
        )
        .await
        .expect("the store answers")
        .characters
}
