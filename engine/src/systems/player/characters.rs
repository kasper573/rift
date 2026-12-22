//! An account's characters: as many as the character select scene has places, each saved under an
//! id of its own and named a name no other character has. What the server answers of them, and
//! how it makes, deletes and plays them, with any number of the account's clients at it at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ClientId;
use super::names::{self, CharacterNameRefusal, CharacterNameRules, CuredName};
use super::snapshot::{CharacterSnapshot, SavedCharacter, start_of};
use crate::core::content::{Content, ContentScope, with_content};
use crate::core::store::{
    self, Record, RecordChange, RecordId, RecordOwner, RecordRow, RecordStore, RecordStoreProblem,
    RecordsWritten,
};
use crate::core::time::{DayTold, UnixMillis};
use crate::systems::GameSettings;
use crate::systems::account::{AccountId, AccountIdentity};
use crate::systems::actor::Appearance;
use crate::systems::actor::look::{self, LookRefusal};
use crate::systems::actor::model::ActorModel;
use crate::systems::area::{CharacterPlaceIndex, character_select};
use crate::systems::class::ClassId;
use crate::systems::item::ItemId;
use crate::systems::region::Whereabouts;
use crate::systems::save::DepartedCharacters;
use crate::systems::save::load::{self, LoadedCharacter};

/// Where a game server lists an account's characters, and makes one.
pub const CHARACTERS_ROUTE: &str = "/characters";
/// Where a game server says what a name comes to.
pub const CHARACTER_NAME_ROUTE: &str = "/characters/name";

/// Where a game server deletes the account's character `id`.
pub fn character_route(id: &CharacterId) -> String {
    format!("{CHARACTERS_ROUTE}/{}", id.as_str())
}

/// What a game asks of its players' characters.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CharacterSettings {
    pub name: CharacterNameRules,
}

/// A saved character's own id, the same wherever it is played and for as long as it lives.
#[derive(
    JsonSchema, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct CharacterId(String);

impl CharacterId {
    /// A new id, drawn from the operating system.
    pub fn draw() -> CharacterId {
        let drawn = getrandom::u64().expect("os entropy for an id") as u128
            | (getrandom::u64().expect("os entropy for an id") as u128) << 64;
        CharacterId(format!("{drawn:032x}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Which saved character a character in a world is: what it is saved as, and where it waits on
/// the character select screen. A character without one, staged from the game's content or made
/// with no account, is never saved.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct SavedAs {
    pub id: CharacterId,
    pub place: CharacterPlaceIndex,
}

/// What a client sends to be let into the game: the build and content it runs, and which of its
/// account's characters it plays. It names none only to play a test character staged for its
/// account, or the one already in a world.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct SessionRequest {
    pub build: String,
    /// The top page of the index of the content it runs, as the server's manifest names it.
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character: Option<CharacterId>,
}

/// The character the player chose to play, which the client asks to be let in as.
#[derive(Resource, Default, Clone, Debug, PartialEq)]
pub struct ChosenCharacter(pub Option<CharacterId>);

/// An account's characters, as the character select screen shows them.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CharacterRoster {
    /// The last played first.
    pub characters: Vec<CharacterCard>,
    /// The test character staged for the account, which it joins as without choosing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    /// The game's day, which the character select scene stands in as every world does.
    pub day: DayTold,
}

/// One of the account's characters, as its card and its place in the scene show it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CharacterCard {
    pub id: CharacterId,
    pub name: String,
    pub place: CharacterPlaceIndex,
    pub last_played: UnixMillis,
    /// What the card shows of the character: none for one saved in a shape this build can't
    /// read, which can be deleted but not played.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<CardSheet>,
    /// When the character leaves the world it stands in without its player.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lingers_until: Option<UnixMillis>,
}

/// What a client that doesn't know the game reads of an account's characters: which they are,
/// where they wait, and whether it can play them.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct BareRoster {
    pub characters: Vec<BareCard>,
    #[serde(default)]
    pub staged: Option<String>,
}

/// One character of a [`BareRoster`].
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct BareCard {
    pub id: CharacterId,
    pub place: CharacterPlaceIndex,
    /// Whether the build reads it, so it may be played.
    #[serde(default, rename = "sheet", deserialize_with = "present")]
    pub readable: bool,
}

fn present<'de, D: serde::Deserializer<'de>>(found: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(found).map(|_| true)
}

/// What a card shows of a character the build reads.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CardSheet {
    pub class: ClassId,
    pub level: u32,
    pub whereabouts: Whereabouts,
    pub appearance: Appearance,
    /// What it wears and holds, in the order it puts it on.
    pub worn: Vec<ItemId>,
}

/// A request to make a character. A client draws `request` once for each attempt, so a request
/// sent again gets the first one's answer rather than a second character.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CreateCharacter {
    pub request: AttemptKey,
    pub name: String,
    /// The first class the game offers when none is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ClassId>,
    pub place: CharacterPlaceIndex,
    /// The look its class starts a character in when none is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<Appearance>,
}

/// One attempt of a client at something it may send again.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(transparent)]
pub struct AttemptKey(pub u64);

/// Why a character wasn't made, by the field the player puts right.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "refused", rename_all = "snake_case")]
pub enum CreateRefusal {
    /// The class is not one the game offers a new character.
    Class,
    /// The place is not one of the scene's, or another of the account's characters holds it.
    PlaceTaken,
    Name {
        verdict: CharacterNameVerdict,
    },
    Look {
        refusal: LookRefusal,
    },
}

/// What a name comes to.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum CharacterNameVerdict {
    Free,
    /// Another character has it, or a name read as the same.
    Taken,
    TooShort {
        min: u32,
    },
    TooLong {
        max: u32,
    },
    NotAllowed,
}

impl From<CharacterNameRefusal> for CharacterNameVerdict {
    fn from(refusal: CharacterNameRefusal) -> CharacterNameVerdict {
        match refusal {
            CharacterNameRefusal::TooShort { min } => CharacterNameVerdict::TooShort { min },
            CharacterNameRefusal::TooLong { max } => CharacterNameVerdict::TooLong { max },
            CharacterNameRefusal::NotAllowed => CharacterNameVerdict::NotAllowed,
        }
    }
}

/// A name a client asks after as the player types it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct CharacterNameAsked {
    pub name: String,
}

/// A request to delete a character: its name as the player typed it again.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct DeleteCharacter {
    pub typed_name: String,
}

/// Why a character wasn't deleted.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeleteRefusal {
    /// The account has no such character.
    Unknown,
    /// The name typed isn't the character's.
    WrongName,
    /// It stands in a world, or has only just left one and is still being saved.
    InWorld,
}

/// Why a client isn't let in to play a character.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "refused", rename_all = "snake_case")]
pub enum SessionRefusal {
    /// It named no character, and none of the account's is staged or in a world.
    NoneChosen,
    /// The account has no such character.
    Unknown,
    /// Another of the account's characters stands in a world, until `leaves` when its player is
    /// gone.
    AnotherInWorld {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leaves: Option<UnixMillis>,
    },
}

/// What a client is let in to play.
pub enum SessionCharacter {
    /// The account's character in a world, or the test character staged for it: nothing is read.
    InPlay,
    /// A saved character of the account, as the game it is read under takes it.
    Read(Box<LoadedCharacter>),
}

/// The number a game server hands a sign-in with its connect token, by which the connection that
/// token opens is told whom it is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SessionTicket(pub u64);

/// A sign-in handed its connect token, whose connection hasn't come yet: who it is, and what it
/// was found to play when it asked.
pub struct PendingSession {
    pub identity: AccountIdentity,
    pub found: SessionCharacter,
    minted: Instant,
}

/// The sign-ins waiting for their connection, each for as long as its token lasts and at most one
/// for each account, to be asked from any thread.
#[derive(Clone)]
pub struct PendingSessions {
    held: Arc<Mutex<HashMap<SessionTicket, PendingSession>>>,
    lasts: Duration,
}

impl PendingSessions {
    /// Sign-ins whose tokens last `lasts`.
    pub fn new(lasts: Duration) -> PendingSessions {
        PendingSessions {
            held: Arc::default(),
            lasts,
        }
    }

    /// Holds the sign-in of `identity`, found to play `found`, for the connection `ticket` opens,
    /// in place of the one its account waited with.
    pub fn put(&self, ticket: SessionTicket, identity: AccountIdentity, found: SessionCharacter) {
        let mut held = self.held.lock().expect("pending sessions lock");
        let now = Instant::now();
        held.retain(|_, pending| {
            now.duration_since(pending.minted) < self.lasts && pending.identity.id != identity.id
        });
        held.insert(
            ticket,
            PendingSession {
                identity,
                found,
                minted: now,
            },
        );
    }

    /// The sign-in the connection `ticket` opens is for, which it no longer waits for.
    pub fn take(&self, ticket: SessionTicket) -> Option<PendingSession> {
        self.held
            .lock()
            .expect("pending sessions lock")
            .remove(&ticket)
    }
}

/// The account's character in a world, its player there or gone: the client that plays it, which
/// saved character it is, and when it leaves once its player is gone.
#[derive(Clone, Debug, PartialEq)]
pub struct CharacterInWorld {
    pub client: ClientId,
    pub character: Option<CharacterId>,
    pub leaves: Option<UnixMillis>,
}

/// The accounts whose character is in a world, to be asked from any thread.
#[derive(Clone, Default)]
pub struct OnlineCharacters(Arc<Mutex<HashMap<AccountId, CharacterInWorld>>>);

impl OnlineCharacters {
    pub fn of(&self, account: &AccountId) -> Option<CharacterInWorld> {
        self.held().get(account).cloned()
    }

    pub fn held(&self) -> std::sync::MutexGuard<'_, HashMap<AccountId, CharacterInWorld>> {
        self.0.lock().expect("online characters lock")
    }
}

/// The name a character holds: what claims it, and which character it is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CharacterNameClaim {
    pub name: CuredName,
    pub account: AccountId,
    pub character: CharacterId,
}

impl Record for CharacterNameClaim {
    const KIND: &'static str = "character_name";

    fn id(&self) -> RecordId {
        RecordId(self.name.as_str().to_owned())
    }

    fn owner(&self) -> Option<RecordOwner> {
        Some(RecordOwner(self.account.0.clone()))
    }
}

/// The characters of every account, as the server makes, lists, deletes and plays them. Each
/// account's requests are answered one at a time; what two servers on one store would both write
/// is settled by the store.
#[derive(Clone)]
pub struct AccountCharacters {
    content: Content,
    store: RecordStore,
    departed: DepartedCharacters,
    pub online: OnlineCharacters,
    accounts: Arc<Mutex<HashMap<AccountId, Arc<tokio::sync::Mutex<AccountDesk>>>>>,
    joins_within: Duration,
}

/// What the server keeps of one account between its requests: the last request to make a
/// character, and its answer, and the saved character it last let a client in to play, and when.
#[derive(Default)]
struct AccountDesk {
    answered: Option<(AttemptKey, Result<CharacterCard, CreateRefusal>)>,
    let_in: Option<(CharacterId, Instant)>,
}

impl AccountCharacters {
    /// The characters kept in `store`. A saved character a client is let in to play is held
    /// `joins_within`, the time its client has to join, and can't be deleted until then.
    pub fn new(
        content: Content,
        store: RecordStore,
        departed: DepartedCharacters,
        online: OnlineCharacters,
        joins_within: Duration,
    ) -> AccountCharacters {
        AccountCharacters {
            content,
            store,
            departed,
            online,
            accounts: Arc::default(),
            joins_within,
        }
    }

    /// The account's characters, the last played first, the test character staged for it, and
    /// the game's `day`.
    pub async fn roster(
        &self,
        account: &AccountId,
        staged: Option<String>,
        day: DayTold,
    ) -> Result<CharacterRoster, RecordStoreProblem> {
        let _desk = self.desk(account).await;
        let mut characters = self.cards(account).await?;
        characters.sort_by_key(|card| std::cmp::Reverse(card.last_played));
        Ok(CharacterRoster {
            characters,
            staged,
            day,
        })
    }

    /// What `name` comes to, were a character made with it now.
    pub async fn name_verdict(
        &self,
        name: &str,
    ) -> Result<CharacterNameVerdict, RecordStoreProblem> {
        let cured = match names::screen(&self.content, self.rules(), name) {
            Ok(cured) => cured,
            Err(refusal) => return Ok(refusal.into()),
        };
        let held = self
            .store
            .one(
                CharacterNameClaim::KIND,
                &RecordId(cured.as_str().to_owned()),
            )
            .await?;
        Ok(match held {
            Some(_) => CharacterNameVerdict::Taken,
            None => CharacterNameVerdict::Free,
        })
    }

    /// Makes the character `asked` asks for, wearing its class's starting items, or says why
    /// not. A request asked again is answered as it was the first time.
    pub async fn create(
        &self,
        account: &AccountId,
        asked: CreateCharacter,
        now: UnixMillis,
    ) -> Result<Result<CharacterCard, CreateRefusal>, RecordStoreProblem> {
        let mut desk = self.desk(account).await;
        if let Some((request, answer)) = &desk.answered
            && *request == asked.request
        {
            return Ok(answer.clone());
        }
        let request = asked.request;
        let answer = self.make(account, asked, now).await?;
        desk.answered = Some((request, answer.clone()));
        Ok(answer)
    }

    /// Deletes the account's character `id` once the name typed is its own.
    pub async fn delete(
        &self,
        account: &AccountId,
        id: &CharacterId,
        asked: &DeleteCharacter,
    ) -> Result<Result<(), DeleteRefusal>, RecordStoreProblem> {
        let desk = self.desk(account).await;
        let Some(card) = self
            .cards(account)
            .await?
            .into_iter()
            .find(|card| card.id == *id)
        else {
            return Ok(Err(DeleteRefusal::Unknown));
        };
        let in_world = self
            .online
            .of(account)
            .is_some_and(|online| online.character.as_ref() == Some(id));
        let joining = desk
            .let_in
            .as_ref()
            .is_some_and(|(let_in, at)| let_in == id && at.elapsed() < self.joins_within);
        if in_world || joining || self.departed.of(id).is_some() {
            return Ok(Err(DeleteRefusal::InWorld));
        }
        if !names::typed_again(&asked.typed_name, &card.name) {
            return Ok(Err(DeleteRefusal::WrongName));
        }
        let owner = RecordOwner(account.0.clone());
        let claims = self.store.owned(CharacterNameClaim::KIND, &owner).await?;
        let mut changes = vec![RecordChange::Remove {
            kind: SavedCharacter::KIND,
            id: RecordId(id.as_str().to_owned()),
        }];
        let scope = self.saves();
        changes.extend(
            claims
                .iter()
                .filter_map(|body| store::read::<CharacterNameClaim>(body, &scope).ok())
                .filter(|claim| claim.character == *id)
                .map(|claim| RecordChange::Remove {
                    kind: CharacterNameClaim::KIND,
                    id: claim.id(),
                }),
        );
        self.store.write(changes).await?;
        Ok(Ok(()))
    }

    /// The character a client of `account` is let in to play: the one it names, or without one
    /// the account's character in a world or the test character `staged` for it.
    pub async fn session(
        &self,
        account: &AccountId,
        named: Option<&CharacterId>,
        staged: bool,
    ) -> Result<Result<SessionCharacter, SessionRefusal>, RecordStoreProblem> {
        let mut desk = self.desk(account).await;
        if staged {
            return Ok(Ok(SessionCharacter::InPlay));
        }
        if let Some(online) = self.online.of(account) {
            return Ok(match named {
                Some(named) if online.character.as_ref() != Some(named) => {
                    Err(SessionRefusal::AnotherInWorld {
                        leaves: online.leaves,
                    })
                }
                _ => Ok(SessionCharacter::InPlay),
            });
        }
        let Some(id) = named else {
            return Ok(Err(SessionRefusal::NoneChosen));
        };
        if let Some(saved) = self.departed.of(id) {
            if saved.account != *account {
                return Ok(Err(SessionRefusal::Unknown));
            }
            let loaded = load::unchanged(&self.content, &saved);
            desk.let_in = Some((id.clone(), Instant::now()));
            return Ok(Ok(SessionCharacter::Read(Box::new(loaded))));
        }
        let body = self
            .store
            .one(SavedCharacter::KIND, &RecordId(id.as_str().to_owned()))
            .await?;
        let Some(body) = body else {
            return Ok(Err(SessionRefusal::Unknown));
        };
        let loaded = load::load(&self.content, &body)?;
        if loaded.saved.account != *account {
            return Ok(Err(SessionRefusal::Unknown));
        }
        desk.let_in = Some((id.clone(), Instant::now()));
        Ok(Ok(SessionCharacter::Read(Box::new(loaded))))
    }

    /// What the server answers is written in: the files it names by their paths.
    pub fn scope(&self) -> ContentScope {
        ContentScope::of(&self.content)
    }

    /// What the characters are kept in: the files each names by their identities.
    fn saves(&self) -> ContentScope {
        ContentScope::saves(&self.content)
    }

    /// `answer` as the server sends it.
    pub fn written<T: Serialize>(&self, answer: &T) -> String {
        with_content(self.scope(), || serde_json::to_string(answer))
            .0
            .expect("an answer serializes")
    }

    async fn make(
        &self,
        account: &AccountId,
        asked: CreateCharacter,
        now: UnixMillis,
    ) -> Result<Result<CharacterCard, CreateRefusal>, RecordStoreProblem> {
        let content = &self.content;
        let def = super::def(content);
        let class = asked.class.unwrap_or_else(|| def.first_class());
        if !def.classes.contains(&class) {
            return Ok(Err(CreateRefusal::Class));
        }
        let appearance = asked
            .appearance
            .unwrap_or_else(|| class.get(content).preset.get(content).0.clone());
        let places = character_select::place_count(content);
        let held = self.cards(account).await?;
        if asked.place.0 >= places || held.iter().any(|card| card.place == asked.place) {
            return Ok(Err(CreateRefusal::PlaceTaken));
        }
        let cured = match names::screen(content, self.rules(), &asked.name) {
            Ok(cured) => cured,
            Err(refusal) => {
                return Ok(Err(CreateRefusal::Name {
                    verdict: refusal.into(),
                }));
            }
        };
        if let Err(refusal) = self.check_look(class, &appearance) {
            return Ok(Err(CreateRefusal::Look { refusal }));
        }
        let mut character =
            CharacterSnapshot::of_class(content, names::trimmed(&asked.name), class);
        character.appearance = appearance.into();
        let saved = SavedCharacter {
            id: CharacterId::draw(),
            account: account.clone(),
            place: asked.place,
            saved_at: now,
            character,
            told: Vec::new(),
        };
        let claim = CharacterNameClaim {
            name: cured,
            account: account.clone(),
            character: saved.id.clone(),
        };
        let scope = self.saves();
        let written = self
            .store
            .write(vec![
                RecordChange::Claim(RecordRow::of(&claim, &scope)),
                RecordChange::Put(RecordRow::of(&saved, &scope)),
            ])
            .await?;
        Ok(match written {
            RecordsWritten::Whole => Ok(self.card(&saved, None)),
            RecordsWritten::Taken(_) => Err(CreateRefusal::Name {
                verdict: CharacterNameVerdict::Taken,
            }),
        })
    }

    /// Whether a new character of `class` may look as `look`: a body of its class's preset's
    /// skeleton, every part and colour a choice the skeleton's options offer.
    fn check_look(&self, class: ClassId, look: &Appearance) -> Result<(), LookRefusal> {
        let content = &self.content;
        let skeleton = |model| ActorModel::loaded(content, model).map(|body| body.skeleton_id());
        let preset = &class.get(content).preset.get(content).0;
        if skeleton(look.model).is_none() || skeleton(look.model) != skeleton(preset.model) {
            return Err(LookRefusal { option: None });
        }
        look::check(content, look)
    }

    /// Every character of the account as its card shows it, in no order.
    async fn cards(&self, account: &AccountId) -> Result<Vec<CharacterCard>, RecordStoreProblem> {
        let owner = RecordOwner(account.0.clone());
        let held = self.store.owned_rows(SavedCharacter::KIND, &owner).await?;
        let online = self.online.of(account);
        Ok(held
            .into_iter()
            .filter_map(|(id, body)| {
                let lingering = |character: &CharacterId| {
                    online
                        .as_ref()
                        .filter(|online| online.character.as_ref() == Some(character))
                        .and_then(|online| online.leaves)
                };
                let saved = match self.departed.of(&CharacterId(id.0)) {
                    Some(newest) => Ok((*newest).clone()),
                    None => load::load(&self.content, &body).map(|loaded| loaded.saved),
                };
                match saved {
                    Ok(saved) => Some(self.card(&saved, lingering(&saved.id))),
                    Err(_) => {
                        let header: SavedHeader = serde_json::from_str(&body).ok()?;
                        Some(CharacterCard {
                            lingers_until: lingering(&header.id),
                            id: header.id,
                            name: header.character.name,
                            place: header.place,
                            last_played: header.saved_at,
                            sheet: None,
                        })
                    }
                }
            })
            .collect())
    }

    fn card(&self, saved: &SavedCharacter, lingers_until: Option<UnixMillis>) -> CharacterCard {
        let content = &self.content;
        let character = &saved.character;
        CharacterCard {
            id: saved.id.clone(),
            name: character.name.clone(),
            place: saved.place,
            last_played: saved.saved_at,
            sheet: Some(CardSheet {
                class: character.class,
                level: character.class.get(content).level_at(character.xp),
                whereabouts: {
                    let start = start_of(content, character);
                    Whereabouts::at(content, start.area, start.at)
                },
                appearance: character.appearance.resolve(content).clone(),
                worn: character.equipped.iter().copied().collect(),
            }),
            lingers_until,
        }
    }

    fn rules(&self) -> &CharacterNameRules {
        &self.content.built::<GameSettings>().characters.name
    }

    /// The desk of `account`, held until what it is taken for is done.
    async fn desk(&self, account: &AccountId) -> tokio::sync::OwnedMutexGuard<AccountDesk> {
        let desk = self
            .accounts
            .lock()
            .expect("account desks lock")
            .entry(account.clone())
            .or_default()
            .clone();
        desk.lock_owned().await
    }
}

/// What every saved character's record holds whatever the shape of the rest: enough for a card
/// of a character this build can't read.
#[derive(Deserialize)]
struct SavedHeader {
    id: CharacterId,
    place: CharacterPlaceIndex,
    saved_at: UnixMillis,
    character: NamedHeader,
}

#[derive(Deserialize)]
struct NamedHeader {
    name: String,
}
