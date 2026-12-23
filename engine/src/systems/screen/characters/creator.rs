//! Making a character at a free place of the lineup, in three steps the player moves between
//! freely: its class, its look and its name. The new character stands at the place from the first
//! moment, in its class's starting look and starting items, and the camera frames what the open
//! option of its look is about. The name is checked as it is typed, and again by the server once
//! typing pauses; making the character settles it. What the player made so far is kept on the
//! machine after every change, so a crash or a lost connection loses none of it.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::tasks::Task;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{read, written};
use crate::core::content::Content;
use crate::core::net::auth::{Credentials, TokenClaims};
use crate::core::os::{FetchFailure, Http, Profile, StartParams};
use crate::core::time;
use crate::core::units::{Radians, Seconds};
use crate::core::work::{Work, WorkKind, WorkStep};
use crate::systems::GameSettings;
use crate::systems::actor::model_editor::ModelEditor;
use crate::systems::actor::{Appearance, look};
use crate::systems::area::character_select::CharacterPlaceIndex;
use crate::systems::class::ClassId;
use crate::systems::item::ItemId;
use crate::systems::messages;
use crate::systems::player::characters::{
    AttemptKey, CHARACTER_NAME_ROUTE, CHARACTERS_ROUTE, CharacterCard, CharacterNameAsked,
    CharacterNameVerdict, CreateCharacter, CreateRefusal,
};
use crate::systems::player::names;
use crate::systems::player::snapshot::SavedLook;

/// A new character asked of the server.
pub static MAKING: WorkKind = WorkKind::new("Making a character", WorkStep::Connecting);
/// A name asked about of the server, as it is typed.
pub static CHECKING_NAME: WorkKind = WorkKind::new("Checking a name", WorkStep::Connecting);

/// A character being made: where, how far, and everything chosen for it so far.
pub(crate) struct Creator {
    pub place: CharacterPlaceIndex,
    pub step: CreatorStep,
    pub class: ClassId,
    pub look: Appearance,
    pub editor: ModelEditor,
    pub show_equipment: bool,
    pub turned: Radians,
    pub name: String,
    /// When the name last changed, and the server's word on a name, once it has said it.
    typed: Seconds,
    heard: Option<(String, CharacterNameVerdict)>,
    checking: Option<(String, Task<Result<String, FetchFailure>>)>,
    /// The key of this attempt at making the character: sent again after a failure to reach the
    /// server, drawn anew after any answer.
    request: AttemptKey,
    making: Option<Task<Result<String, FetchFailure>>>,
    pub trouble: Option<Trouble>,
    /// Whether the player is asked before what they made is thrown away.
    pub discarding: bool,
    /// Whether the player is asked to carry on with what they made here before.
    pub offered: Option<Draft>,
    /// Whether the name field takes the keyboard on its next frame.
    pub focus_name: bool,
    /// What was last kept on the machine.
    kept: Option<Draft>,
}

/// The creator as the probe reports it: the place, the open step, the class and name chosen, what
/// the name comes to so far, and what it waits on or asks.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownCharacterCreator {
    pub place: CharacterPlaceIndex,
    pub step: CreatorStep,
    pub class: ClassId,
    pub name: String,
    pub verdict: Option<CharacterNameVerdict>,
    pub checking: bool,
    pub making: bool,
    /// Whether making the character never reached the server.
    pub unreachable: bool,
    /// The option of the look the server refused, by its label.
    pub refused_option: Option<String>,
    /// Whether the player is asked before what they made is thrown away.
    pub discarding: bool,
    /// Whether the player is asked to carry on with what they made at this place before.
    pub offered: bool,
}

/// The steps of making a character, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CreatorStep {
    Class,
    Look,
    Name,
}

/// What went wrong with making the character, as the creator tells it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Trouble {
    /// The request never reached the server: it may be sent again as it was.
    Unreachable,
    /// The server refused an option of the look, the option named.
    Look(String),
}

/// What the creator answers a frame with.
pub(crate) enum Making {
    /// Making goes on.
    Going,
    /// The character is made, as its card says.
    Made(CharacterCard),
    /// The place was taken meanwhile, from another device.
    PlaceTaken,
    /// The server no longer takes the player's sign-in.
    SignedOut,
}

/// What the player made of a character they haven't finished, kept between visits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Draft {
    place: CharacterPlaceIndex,
    step: CreatorStep,
    class: ClassId,
    look: SavedLook,
    name: String,
}

impl Creator {
    /// The creator opened at `place`, on a character of the game's first class in its starting
    /// look; offering what the player made there before, if they left it unfinished.
    pub fn new(world: &World, place: CharacterPlaceIndex) -> Creator {
        let content = world.resource::<Content>();
        let class = classes(content)[0];
        let look = starting_look(content, class);
        let step = if classes(content).len() > 1 {
            CreatorStep::Class
        } else {
            CreatorStep::Look
        };
        Creator {
            place,
            step,
            class,
            editor: ModelEditor::new(&look, None),
            look,
            show_equipment: true,
            turned: Radians(0.0),
            name: String::new(),
            typed: Seconds(0.0),
            heard: None,
            checking: None,
            request: AttemptKey(getrandom::u64().expect("os entropy")),
            making: None,
            trouble: None,
            discarding: false,
            offered: drafted(world).filter(|draft| draft.place == place),
            focus_name: false,
            kept: None,
        }
    }

    /// Opens `step`, its field taking the keyboard when it is the name's.
    pub fn open(&mut self, step: CreatorStep) {
        self.focus_name = step == CreatorStep::Name;
        self.step = step;
    }

    /// Takes up what the player made before, as the draft has it.
    pub fn carry_on(&mut self, content: &Content, draft: Draft) {
        let look = draft.look.look(content);
        self.open(draft.step);
        self.class = draft.class;
        self.editor = ModelEditor::new(&look, None);
        self.look = look;
        self.name = draft.name;
        self.offered = None;
    }

    /// Whether the look is still its class's starting one.
    pub fn untouched(&self, content: &Content) -> bool {
        self.look == starting_look(content, self.class)
    }

    /// Whether anything was chosen that throwing the character away would lose.
    pub fn changed(&self, content: &Content) -> bool {
        self.class != classes(content)[0]
            || !self.untouched(content)
            || !self.name.trim().is_empty()
    }

    /// Takes `class` for the character. Its look follows the class while the player hasn't
    /// changed it; once they have, it stays as they made it.
    pub fn choose_class(&mut self, content: &Content, class: ClassId) {
        if self.untouched(content) {
            self.look = starting_look(content, class);
            self.editor.reopen(&self.look);
        }
        self.class = class;
    }

    /// What the character wears where it stands: its class's starting items, unless the player
    /// hid them.
    pub fn worn(&self, content: &Content) -> Vec<ItemId> {
        if self.show_equipment {
            self.class.get(content).starting_items.clone()
        } else {
            Vec::new()
        }
    }

    /// What the name comes to as far as it is known: by the game's rules on this machine at
    /// once, then by the server's word once it has said it.
    pub fn verdict(&self, content: &Content) -> Option<CharacterNameVerdict> {
        let typed = names::trimmed(&self.name);
        if typed.is_empty() {
            return None;
        }
        let rules = &content.built::<GameSettings>().names;
        if let Err(refused) = names::screen(content, rules, typed) {
            return Some(refused.into());
        }
        self.heard
            .as_ref()
            .filter(|(heard, _)| heard == typed)
            .map(|(_, verdict)| *verdict)
    }

    /// Whether the server is asked about the name, or is to be once typing pauses.
    pub fn checking(&self, content: &Content) -> bool {
        self.verdict(content).is_none() && !names::trimmed(&self.name).is_empty()
    }

    /// Whether the character may be made now: its name passes the checks and nobody claimed it.
    pub fn makeable(&self, content: &Content) -> bool {
        self.verdict(content) == Some(CharacterNameVerdict::Free) && self.making.is_none()
    }

    pub fn making(&self) -> bool {
        self.making.is_some()
    }

    /// What the probe reports of the creator.
    pub fn shown(&self, content: &Content) -> ShownCharacterCreator {
        ShownCharacterCreator {
            place: self.place,
            step: self.step,
            class: self.class,
            name: self.name.clone(),
            verdict: self.verdict(content),
            checking: self.checking(content),
            making: self.making(),
            unreachable: self.trouble == Some(Trouble::Unreachable),
            refused_option: match &self.trouble {
                Some(Trouble::Look(option)) => Some(option.clone()),
                _ => None,
            },
            discarding: self.discarding,
            offered: self.offered.is_some(),
        }
    }

    /// Notes that the name changed now.
    pub fn typed(&mut self, now: Seconds) {
        self.typed = now;
    }

    /// Sends the character to be made.
    pub fn make(&mut self, world: &World) {
        let Some(credentials) = world.get_resource::<Credentials>() else {
            return;
        };
        let content = world.resource::<Content>();
        let asked = CreateCharacter {
            request: self.request,
            name: names::trimmed(&self.name).to_owned(),
            class: Some(self.class),
            place: self.place,
            appearance: Some(self.look.clone()),
        };
        let server = &world.resource::<StartParams>().game_server_url;
        let sent = world.resource::<Http>().post(
            format!("{server}{CHARACTERS_ROUTE}"),
            credentials.authorization.clone(),
            written(content, &asked),
        );
        self.trouble = None;
        self.making = Some(world.resource::<Work>().spawn_io(&MAKING, sent));
    }

    /// Asks the server about the name once typing has paused, and hears what it says and what
    /// came of making the character.
    pub fn poll(&mut self, world: &World) -> Making {
        let content = world.resource::<Content>();
        let now = time::uptime(world);
        self.hear_name(content);
        let typed = names::trimmed(&self.name).to_owned();
        let asked = self.checking.as_ref().map(|(name, _)| name.as_str());
        if self.checking(content)
            && now - self.typed > TYPING_PAUSE
            && asked != Some(typed.as_str())
        {
            self.ask_name(world, typed);
        }
        let Some(answer) = self
            .making
            .as_mut()
            .and_then(bevy::tasks::futures::check_ready)
        else {
            return Making::Going;
        };
        self.making = None;
        match answer {
            Ok(body) => match read::<CharacterCard>(content, &body) {
                Ok(card) => {
                    forget_draft(world);
                    Making::Made(card)
                }
                Err(unreadable) => {
                    warn!("the character made doesn't read: {unreadable}");
                    self.trouble = Some(Trouble::Unreachable);
                    Making::Going
                }
            },
            Err(FetchFailure::Status { status: 401, .. }) => Making::SignedOut,
            Err(FetchFailure::Status { body, .. }) => match read::<CreateRefusal>(content, &body) {
                Ok(refusal) => {
                    self.request = AttemptKey(getrandom::u64().expect("os entropy"));
                    self.refused(content, refusal)
                }
                Err(_) => {
                    info!("the character could not be made: {body}");
                    self.trouble = Some(Trouble::Unreachable);
                    Making::Going
                }
            },
            Err(failure) => {
                info!("the character could not be made: {failure}");
                self.trouble = Some(Trouble::Unreachable);
                Making::Going
            }
        }
    }

    /// Keeps what the player made so far on the machine, for the next visit to the place, once
    /// it differs from what was kept. A draft offered back stays as it was until it is taken up
    /// or set aside.
    pub fn keep(&mut self, world: &World) {
        let content = world.resource::<Content>();
        if self.offered.is_some() || !self.changed(content) {
            return;
        }
        let draft = Draft {
            place: self.place,
            step: self.step,
            class: self.class,
            look: SavedLook::of(content, &self.look),
            name: self.name.clone(),
        };
        if self.kept.as_ref() == Some(&draft) {
            return;
        }
        if let Some(path) = draft_path(world) {
            let text = written(content, &draft);
            let kept = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, text));
            if let Err(error) = kept {
                warn!("the unfinished character was not kept: {error}");
            }
        }
        self.kept = Some(draft);
    }

    /// Throws away what the player made, here and on the machine.
    pub fn discard(world: &World) {
        forget_draft(world);
    }

    fn refused(&mut self, content: &Content, refusal: CreateRefusal) -> Making {
        match refusal {
            CreateRefusal::Name { verdict } => {
                self.heard = Some((names::trimmed(&self.name).to_owned(), verdict));
                self.open(CreatorStep::Name);
                Making::Going
            }
            CreateRefusal::Look { refusal } => {
                self.open(CreatorStep::Look);
                let option = refusal.option.and_then(|key| {
                    look::offered_for(content, &self.look)
                        .into_iter()
                        .find(|option| option.key == key)
                });
                if let Some(option) = &option {
                    self.editor.open(&option.key);
                }
                let label = option.map_or_else(String::new, |option| {
                    option.label(&messages::of(content).look).to_owned()
                });
                self.trouble = Some(Trouble::Look(label));
                Making::Going
            }
            CreateRefusal::Class => {
                self.open(CreatorStep::Class);
                Making::Going
            }
            CreateRefusal::PlaceTaken => Making::PlaceTaken,
        }
    }

    fn ask_name(&mut self, world: &World, name: String) {
        let Some(credentials) = world.get_resource::<Credentials>() else {
            return;
        };
        let server = &world.resource::<StartParams>().game_server_url;
        let body = serde_json::to_string(&CharacterNameAsked { name: name.clone() })
            .expect("a name serializes");
        let asked = world.resource::<Http>().post(
            format!("{server}{CHARACTER_NAME_ROUTE}"),
            credentials.authorization.clone(),
            body,
        );
        let asking = world.resource::<Work>().spawn_io(&CHECKING_NAME, asked);
        self.checking = Some((name, asking));
    }

    fn hear_name(&mut self, content: &Content) {
        let Some((name, answer)) = self.checking.as_mut().and_then(|(name, task)| {
            let answer = bevy::tasks::futures::check_ready(task)?;
            Some((name.clone(), answer))
        }) else {
            return;
        };
        self.checking = None;
        match answer.map(|body| read::<CharacterNameVerdict>(content, &body)) {
            Ok(Ok(verdict)) => self.heard = Some((name, verdict)),
            Ok(Err(unreadable)) => warn!("the server's word on a name doesn't read: {unreadable}"),
            Err(failure) => info!("the name could not be checked: {failure}"),
        }
    }
}

/// The classes a new character may take, in the creator's order.
pub(crate) fn classes(content: &Content) -> &[ClassId] {
    &content.built::<GameSettings>().player.classes
}

/// How long typing must pause before the server is asked about the name.
const TYPING_PAUSE: Seconds = Seconds(0.45);

fn starting_look(content: &Content, class: ClassId) -> Appearance {
    class.get(content).look.resolve(content)
}

/// Where the unfinished character of the account signed in is kept on the machine.
fn draft_path(world: &World) -> Option<PathBuf> {
    let credentials = world.get_resource::<Credentials>()?;
    let token = credentials.authorization.strip_prefix("Bearer ")?;
    let account = TokenClaims::read_unverified(token)?.sub;
    let file = format!("{}.json", hex(&account));
    Some(world.resource::<Profile>().0.join(DRAFTS).join(file))
}

fn drafted(world: &World) -> Option<Draft> {
    let text = std::fs::read_to_string(draft_path(world)?).ok()?;
    read(world.resource::<Content>(), &text).ok()
}

fn forget_draft(world: &World) {
    if let Some(path) = draft_path(world) {
        let _ = std::fs::remove_file(path);
    }
}

/// The account's id as a file name can hold it: an id may hold characters a path can't.
fn hex(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

const DRAFTS: &str = "unfinished characters";
