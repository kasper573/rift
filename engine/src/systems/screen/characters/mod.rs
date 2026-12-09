//! The character select screen: the account's characters in their lineup at the places of the
//! game's character select area, a window listing every place, and the way into the world as one
//! of them. A test character staged for the account skips the screen: the server answers with
//! it, and the client goes straight on to connect.

mod creator;
mod creator_window;
mod deleting;
pub mod glyph;
pub mod lineup;
mod list;

use std::time::SystemTime;

use bevy::app::AppExit;
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task};
use bevy::window::{PrimaryWindow, Window};
use bevy_egui::EguiPrimaryContextPass;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::sign_in::SignInFailure;
use super::{ClientScreen, Retry, cover};
use crate::core::content::id::Leaf;
use crate::core::content::{Content, ContentScope, with_content};
use crate::core::gui::Band;
use crate::core::math::{Pos, PosSchema, Rect, RectSchema, Rng, Size};
use crate::core::net::auth::Credentials;
use crate::core::os::{FetchFailure, Http, StartParams};
use crate::core::render::CameraRigSystems;
use crate::core::render::transition::{self, ActiveTransition, ScreenTransitionPhase};
use crate::core::time::{self, DayClock, DayTold, ServerClock, UnixMillis};
use crate::core::units::{Radians, Seconds, WindowPx};
use crate::systems::actor::look::LookFraming;
use crate::systems::area::character_select::{self, CharacterPlaceIndex};
use crate::systems::input::map::{self, InputAction};
use crate::systems::messages::{self, messages};
use crate::systems::player::characters::{
    CHARACTERS_ROUTE, CharacterCard, CharacterId, CharacterRoster, ChosenCharacter, SessionRefusal,
};
use creator::{Creator, CreatorStep, Making};
use deleting::{Deleted, Deleting};
use glyph::GlyphShow;
use lineup::{LineupAim, LineupStanding, StagedLineup};

/// The name the panel at the screen's side, the list or the creator in its place, is drawn
/// under, which the camera leaves room for when it is close on a character.
pub(crate) const PANEL: &str = "character_select";

pub struct CharactersPlugin;

impl Plugin for CharactersPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::core::render::RenderOrigin>();
        app.add_systems(OnEnter(ClientScreen::Characters), enter)
            .add_systems(OnExit(ClientScreen::Characters), leave)
            .add_systems(
                Update,
                (ask_again, hear_roster, create, delete, keys, stage, reveal)
                    .chain()
                    .before(CameraRigSystems)
                    .run_if(in_state(ClientScreen::Characters)),
            )
            .add_systems(
                EguiPrimaryContextPass,
                list::draw
                    .in_set(Band::Hud)
                    .run_if(in_state(ClientScreen::Characters)),
            );
    }
}

/// Why the server last refused to let the player in as the character they chose, which the
/// screen they come back to says.
#[derive(Resource, Clone, Debug)]
pub struct SessionRefused(pub SessionRefusal);

/// Where the player is in choosing a character: the account's characters as the server last
/// listed them, the place chosen, whether the camera is close on it and how far its character is
/// turned, and the place the pointer is on.
#[derive(Resource)]
pub(crate) struct Choosing {
    roster: Roster,
    asking: Option<Task<Result<String, FetchFailure>>>,
    retry: Retry,
    chosen: Option<CharacterPlaceIndex>,
    close: bool,
    turned: Radians,
    pointed: Option<CharacterPlaceIndex>,
    /// When the screen opened, and whether its lineup has been revealed since.
    opened: Seconds,
    revealed: bool,
    /// What the screen tells the player of what happened since they last looked.
    notice: Option<String>,
    focused: bool,
    /// The character being made at a free place, while the player makes one.
    creating: Option<Creator>,
    /// The dialog deleting the chosen character, while it is up.
    deleting: Option<Deleting>,
}

/// The account's characters as the screen knows them.
#[derive(Clone, Debug, PartialEq)]
enum Roster {
    Asking,
    /// The server can't reach its records, and said why.
    Unreachable(String),
    Known(CharacterRoster),
}

/// What the player did on the screen this frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Choice {
    /// Chose a place: one their character stands at, which the camera closes in on, or a free one.
    Choose(CharacterPlaceIndex),
    /// Stepped back to see the whole lineup.
    Back,
    Turn(Radians),
    Enter(CharacterId),
    /// Began making a character at a free place.
    Create(CharacterPlaceIndex),
    /// Asked for the character being made to be made.
    Make,
    /// Left the creator: throwing away what was made when `discard`, and otherwise asking first
    /// if anything was.
    LeaveCreator {
        discard: bool,
    },
    /// Asked to delete the chosen character, which a dialog confirms.
    Delete,
    ConfirmDelete,
    CancelDelete,
    AskAgain,
    SignOut,
    Quit,
}

impl Choosing {
    fn known(&self) -> Option<&CharacterRoster> {
        match &self.roster {
            Roster::Known(roster) => Some(roster),
            _ => None,
        }
    }

    /// The character at `place`, if the account holds it.
    fn at(&self, place: CharacterPlaceIndex) -> Option<&CharacterCard> {
        self.known()?
            .characters
            .iter()
            .find(|card| card.place == place)
    }

    /// The character chosen, if a place it stands at is.
    fn chosen_character(&self) -> Option<&CharacterCard> {
        self.at(self.chosen?)
    }

    /// The account's character still in a world, other than `but`, and when it leaves.
    fn lingering_besides(
        &self,
        but: &CharacterId,
        now: UnixMillis,
    ) -> Option<(&CharacterCard, UnixMillis)> {
        self.known()?.characters.iter().find_map(|card| {
            let leaves = card.lingers_until.filter(|leaves| *leaves > now)?;
            (card.id != *but).then_some((card, leaves))
        })
    }

    fn take(&mut self, choice: &Choice) {
        match choice {
            Choice::Choose(place) => {
                let stands = self.at(*place).is_some_and(|card| card.sheet.is_some());
                if self.chosen != Some(*place) {
                    self.turned = Radians(0.0);
                }
                self.chosen = Some(*place);
                self.close = stands;
            }
            Choice::Create(place) => {
                self.chosen = Some(*place);
                self.close = false;
            }
            Choice::Back => self.close = false,
            Choice::Turn(by) => self.turned = Radians(self.turned.0 + by.0),
            Choice::Enter(_)
            | Choice::Make
            | Choice::LeaveCreator { .. }
            | Choice::Delete
            | Choice::ConfirmDelete
            | Choice::CancelDelete
            | Choice::AskAgain
            | Choice::SignOut
            | Choice::Quit => {}
        }
    }
}

/// The character select screen as the probe reports it: what the server said of the account's
/// characters, each place with the character at it, how its glyph shows and where it stands on
/// the screen, the place chosen and whether the camera is close on it, how far the character it is
/// close on is turned by dragging, what the screen tells the player, and the creator or the dialog
/// deleting a character while either is up.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownCharacterSelect {
    pub listed: ShownCharacterListing,
    pub revealed: bool,
    pub places: Vec<ShownCharacterPlace>,
    pub chosen: Option<CharacterPlaceIndex>,
    pub close: bool,
    /// From its place's facing.
    pub turned: Radians,
    pub notice: Option<String>,
    pub creator: Option<creator::ShownCharacterCreator>,
    pub deleting: Option<deleting::ShownCharacterDeletion>,
}

/// Whether the server has listed the account's characters.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShownCharacterListing {
    Asking,
    /// The server can't reach its records.
    Unreachable,
    Listed,
}

/// A place of the lineup: the character at it, how its glyph shows, and where the place's feet and
/// the body standing there show on the screen, while they do.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownCharacterPlace {
    pub place: CharacterPlaceIndex,
    pub character: Option<CharacterCard>,
    pub glyph: GlyphShow,
    #[schemars(with = "Option<PosSchema>")]
    pub feet: Option<Pos<WindowPx>>,
    #[schemars(with = "Option<RectSchema>")]
    pub body: Option<Rect<WindowPx>>,
}

/// What the probe reports of the screen, while it is up.
pub fn shown(world: &mut World) -> Option<ShownCharacterSelect> {
    world.get_resource::<Choosing>()?;
    let content = world.resource::<Content>().clone();
    let glyphs = lineup::glyphs_shown(world);
    let spots: Vec<Option<lineup::PlaceOnScreen>> = (0..character_select::place_count(&content))
        .map(|place| lineup::on_screen(world, CharacterPlaceIndex(place)))
        .collect();
    let choosing = world.resource::<Choosing>();
    let places = spots
        .into_iter()
        .enumerate()
        .map(|(index, spot)| {
            let place = CharacterPlaceIndex(index as u32);
            ShownCharacterPlace {
                place,
                character: choosing.at(place).cloned(),
                glyph: glyphs.get(index).copied().unwrap_or_default(),
                feet: spot.map(|spot| Pos::new(spot.feet.x, spot.feet.y)),
                body: spot.map(|spot| {
                    Rect::new(
                        Pos::new(spot.body.min.x, spot.body.min.y),
                        Size::new(spot.body.width(), spot.body.height()),
                    )
                }),
            }
        })
        .collect();
    Some(ShownCharacterSelect {
        listed: match choosing.roster {
            Roster::Asking => ShownCharacterListing::Asking,
            Roster::Unreachable(_) => ShownCharacterListing::Unreachable,
            Roster::Known(_) => ShownCharacterListing::Listed,
        },
        revealed: choosing.revealed,
        places,
        chosen: choosing.chosen,
        close: choosing.close,
        turned: choosing
            .creating
            .as_ref()
            .map_or(choosing.turned, |creator| creator.turned),
        notice: choosing.notice.clone(),
        creator: choosing
            .creating
            .as_ref()
            .map(|creator| creator.shown(&content)),
        deleting: choosing.deleting.as_ref().map(Deleting::shown),
    })
}

/// `body`, an answer of the server's, read as a `T`, naming content by its paths in the game.
fn read<T: serde::de::DeserializeOwned>(content: &Content, body: &str) -> Result<T, String> {
    let (read, scope) = with_content(ContentScope::of(content), || {
        serde_json::from_str::<T>(body)
    });
    let read = read.map_err(|error| error.to_string())?;
    match scope.leaves().iter().find_map(Leaf::reported) {
        Some(unknown) => Err(unknown.to_string()),
        None => Ok(read),
    }
}

/// `value`, a request to the server, written naming content by its paths in the game.
fn written<T: serde::Serialize>(content: &Content, value: &T) -> String {
    let (json, _) = with_content(ContentScope::of(content), || serde_json::to_string(value));
    json.expect("a request serializes")
}

/// The machine's moment, against which the server's moments are read on this screen.
fn now() -> UnixMillis {
    UnixMillis::from(SystemTime::now())
}

fn enter(world: &mut World) {
    world.remove_resource::<ChosenCharacter>();
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).characters;
    let notice = world
        .remove_resource::<SessionRefused>()
        .map(|refused| match refused.0 {
            SessionRefusal::AnotherInWorld { .. } => words.refused_in_world().to_owned(),
            SessionRefusal::Unknown | SessionRefusal::NoneChosen => words.refused_gone().to_owned(),
        });
    lineup::open(world);
    if world.resource::<ActiveTransition>().phase() == ScreenTransitionPhase::Idle {
        let at = lineup::camera_target(world);
        transition::cover_unseen(world, at);
    }
    world.insert_resource(Choosing {
        roster: Roster::Asking,
        asking: None,
        retry: Retry::default(),
        chosen: None,
        close: false,
        turned: Radians(0.0),
        pointed: None,
        opened: time::uptime(world),
        revealed: false,
        notice,
        focused: true,
        creating: None,
        deleting: None,
    });
    ask(world);
}

fn leave(world: &mut World) {
    lineup::close(world);
    world.remove_resource::<Choosing>();
}

/// Asks the server for the account's characters, unless it is asked already.
fn ask(world: &mut World) {
    let Some(credentials) = world.get_resource::<Credentials>().cloned() else {
        return;
    };
    if world
        .get_resource::<Choosing>()
        .is_none_or(|choosing| choosing.asking.is_some())
    {
        return;
    }
    let server = world.resource::<StartParams>().game_server_url.clone();
    let fetch = world.resource::<Http>().get_as(
        format!("{server}{CHARACTERS_ROUTE}"),
        credentials.authorization,
    );
    let task = IoTaskPool::get().spawn(fetch);
    world.resource_mut::<Choosing>().asking = Some(task);
}

/// Asks again once a retry is due, the window is focused again, or a character the list shows
/// still in a world has left it.
fn ask_again(world: &mut World) {
    let uptime = time::uptime(world);
    let focused = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .iter(world)
        .next()
        .is_some_and(|window| window.focused);
    let Some(mut choosing) = world.get_resource_mut::<Choosing>() else {
        return;
    };
    let refocused = focused && !choosing.focused;
    choosing.focused = focused;
    let due = matches!(choosing.roster, Roster::Unreachable(_)) && choosing.retry.is_due(uptime);
    let now = now();
    let left = choosing.known().is_some_and(|roster| {
        roster
            .characters
            .iter()
            .any(|card| card.lingers_until.is_some_and(|leaves| leaves <= now))
    });
    if due {
        choosing.retry = choosing.retry.held();
    }
    if due || refocused || left {
        ask(world);
    }
}

fn hear_roster(world: &mut World) {
    let Some(answer) = world
        .get_resource_mut::<Choosing>()
        .and_then(|mut choosing| {
            let outcome = bevy::tasks::futures::check_ready(choosing.asking.as_mut()?)?;
            choosing.asking = None;
            Some(outcome)
        })
    else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let answer = answer.map(|body| read::<CharacterRoster>(&content, &body));
    if let Ok(Ok(roster)) = &answer {
        hear_day(world, roster.day);
    }
    match answer {
        Ok(Ok(roster)) if roster.staged.is_some() => {
            world.insert_resource(ChosenCharacter(None));
            go(world, ClientScreen::Connecting);
        }
        Ok(Ok(roster)) => {
            let words = &messages::of(&content).characters;
            let mut choosing = world.resource_mut::<Choosing>();
            let gone: Vec<&CharacterCard> = choosing
                .known()
                .map(|was| {
                    was.characters
                        .iter()
                        .filter(|card| roster.characters.iter().all(|now| now.id != card.id))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(card) = gone.first() {
                choosing.notice = Some(words.deleted_elsewhere(card.name.as_str()));
            }
            let still = choosing.chosen.filter(|place| {
                let held = |card: &CharacterCard| card.place == *place;
                let was_held = choosing.at(*place).is_some();
                roster.characters.iter().any(held) || !was_held
            });
            choosing.chosen = still.or_else(|| roster.characters.first().map(|card| card.place));
            if still.is_none() {
                choosing.close = false;
            }
            choosing.roster = Roster::Known(roster);
            choosing.retry = Retry::default();
        }
        Err(FetchFailure::Status { status: 401, body }) => {
            info!("the server refused the sign-in: {body}");
            signed_out(world);
        }
        failed => {
            let why = match failed {
                Ok(Err(unreadable)) => format!("the list of characters doesn't read: {unreadable}"),
                Err(failure) => failure.to_string(),
                Ok(Ok(_)) => unreachable!("an answer read is taken above"),
            };
            info!("the characters could not be listed: {why}");
            let uptime = time::uptime(world);
            let retry = world.resource::<Choosing>().retry;
            let next = retry.failed(uptime, &mut world.resource_mut::<Rng>());
            let mut choosing = world.resource_mut::<Choosing>();
            choosing.retry = next;
            if choosing.known().is_none() {
                choosing.roster = Roster::Unreachable(why);
            }
        }
    }
}

/// The server no longer takes the player's sign-in: back to signing in, saying so.
fn signed_out(world: &mut World) {
    world.remove_resource::<Credentials>();
    let content = world.resource::<Content>().clone();
    let refused = messages::of(&content).screen.sign_in_refused().to_owned();
    world.insert_resource(SignInFailure(refused));
    go(world, ClientScreen::SigningIn);
}

/// Hears what came of the character being made, and keeps what the player made so far.
fn create(world: &mut World) {
    let Some(made) = with_creator(world, |creator, world| {
        let made = creator.poll(world);
        creator.keep(world);
        made
    }) else {
        return;
    };
    match made {
        Making::Going => {}
        Making::Made(card) => {
            let mut choosing = world.resource_mut::<Choosing>();
            choosing.creating = None;
            choosing.chosen = Some(card.place);
            choosing.close = true;
            choosing.turned = Radians(0.0);
            if let Roster::Known(roster) = &mut choosing.roster {
                roster.characters.retain(|held| held.place != card.place);
                roster.characters.push(card);
            }
        }
        Making::PlaceTaken => {
            let content = world.resource::<Content>().clone();
            let mut choosing = world.resource_mut::<Choosing>();
            choosing.creating = None;
            choosing.notice = Some(messages::of(&content).characters.place_taken().to_owned());
            ask(world);
        }
        Making::SignedOut => signed_out(world),
    }
}

/// Hears what came of deleting the chosen character.
fn delete(world: &mut World) {
    let content = world.resource::<Content>().clone();
    let Some(mut choosing) = world.get_resource_mut::<Choosing>() else {
        return;
    };
    let Some(deleted) = choosing
        .deleting
        .as_mut()
        .map(|deleting| deleting.poll(&content))
    else {
        return;
    };
    match deleted {
        Deleted::Going => {}
        Deleted::Gone => {
            let gone = choosing.deleting.take().map(|deleting| deleting.id);
            if let Roster::Known(roster) = &mut choosing.roster {
                roster
                    .characters
                    .retain(|card| Some(&card.id) != gone.as_ref());
            }
            choosing.chosen = choosing
                .known()
                .and_then(|roster| roster.characters.first())
                .map(|card| card.place);
            choosing.close = false;
            ask(world);
        }
        Deleted::SignedOut => signed_out(world),
    }
}

/// What `act` comes to on the character being made, if one is.
fn with_creator<R>(world: &mut World, act: impl FnOnce(&mut Creator, &World) -> R) -> Option<R> {
    let mut choosing = world.remove_resource::<Choosing>()?;
    let done = choosing
        .creating
        .as_mut()
        .map(|creator| act(creator, world));
    world.insert_resource(choosing);
    done
}

/// Reads the keys the screen answers: up and down through the places, Enter to play the chosen
/// character, and Esc back to the whole lineup.
fn keys(world: &mut World) {
    let Some(choosing) = world.get_resource::<Choosing>() else {
        return;
    };
    if !choosing.revealed || choosing.known().is_none() || choosing.deleting.is_some() {
        return;
    }
    if let Some(creator) = &choosing.creating {
        let free = !creator.discarding && !creator.editor.asking();
        let choice = if !free {
            None
        } else if map::just_pressed(world, InputAction::Dismiss) {
            Some(Choice::LeaveCreator { discard: false })
        } else if map::just_pressed(world, InputAction::PickChoice)
            && creator.step == CreatorStep::Name
        {
            Some(Choice::Make)
        } else {
            None
        };
        if let Some(choice) = choice {
            take(world, choice);
        }
        return;
    }
    let places = character_select::place_count(world.resource::<Content>());
    let chosen = choosing.chosen;
    let choice = if map::just_pressed(world, InputAction::ChooseNext) && places > 0 {
        let next = chosen.map_or(0, |place| (place.0 + 1) % places);
        Some(Choice::Choose(CharacterPlaceIndex(next)))
    } else if map::just_pressed(world, InputAction::ChoosePrevious) && places > 0 {
        let previous = chosen.map_or(places - 1, |place| (place.0 + places - 1) % places);
        Some(Choice::Choose(CharacterPlaceIndex(previous)))
    } else if map::just_pressed(world, InputAction::PickChoice) {
        match (chosen, choosing.chosen_character()) {
            (Some(place), None) => Some(Choice::Create(place)),
            _ => playable(choosing, now()).map(|card| Choice::Enter(card.id.clone())),
        }
    } else if map::just_pressed(world, InputAction::Dismiss) && choosing.close {
        Some(Choice::Back)
    } else {
        None
    };
    if let Some(choice) = choice {
        take(world, choice);
    }
}

/// The chosen character, when the player may enter the world as it now: one this build reads,
/// while no other of the account's characters is still in a world.
fn playable(choosing: &Choosing, now: UnixMillis) -> Option<&CharacterCard> {
    let card = choosing.chosen_character()?;
    (card.sheet.is_some() && choosing.lingering_besides(&card.id, now).is_none()).then_some(card)
}

/// Does what the player chose.
pub(crate) fn take(world: &mut World, choice: Choice) {
    match &choice {
        Choice::Enter(id) => {
            world.insert_resource(ChosenCharacter(Some(id.clone())));
            let at = lineup::camera_target(world);
            transition::freeze(world, at, Radians(0.0));
            go(world, ClientScreen::Connecting);
        }
        Choice::AskAgain => {
            let held = world.resource::<Choosing>().retry.held();
            world.resource_mut::<Choosing>().retry = held;
            ask(world);
        }
        Choice::SignOut => {
            world.remove_resource::<Credentials>();
            let at = lineup::camera_target(world);
            transition::freeze(world, at, Radians(0.0));
            go(world, ClientScreen::SigningIn);
        }
        Choice::Quit => {
            world.write_message(AppExit::Success);
        }
        Choice::Create(place) => {
            let creator = Creator::new(world, *place);
            world.resource_mut::<Choosing>().creating = Some(creator);
        }
        Choice::Make => {
            with_creator(world, |creator, world| {
                if creator.makeable(world.resource::<Content>()) {
                    creator.make(world);
                }
            });
        }
        Choice::LeaveCreator { discard } => {
            let content = world.resource::<Content>().clone();
            let mut choosing = world.resource_mut::<Choosing>();
            if let Some(creator) = &mut choosing.creating
                && !discard
                && creator.changed(&content)
            {
                creator.discarding = true;
            } else {
                choosing.creating = None;
                if *discard {
                    Creator::discard(world);
                }
            }
        }
        Choice::Delete => {
            let mut choosing = world.resource_mut::<Choosing>();
            let card = choosing
                .chosen_character()
                .filter(|card| card.lingers_until.is_none_or(|leaves| leaves <= now()));
            choosing.deleting = card.map(Deleting::of);
        }
        Choice::ConfirmDelete => {
            let mut choosing = world.remove_resource::<Choosing>().expect("choosing");
            if let Some(deleting) = &mut choosing.deleting {
                deleting.delete(world);
            }
            world.insert_resource(choosing);
        }
        Choice::CancelDelete => world.resource_mut::<Choosing>().deleting = None,
        Choice::Choose(_) | Choice::Back | Choice::Turn(_) => {}
    }
    if let Some(mut choosing) = world.get_resource_mut::<Choosing>() {
        choosing.take(&choice);
    }
}

fn go(world: &mut World, screen: ClientScreen) {
    world.resource_mut::<NextState<ClientScreen>>().set(screen);
}

/// Stands the lineup as the player's choosing has it.
fn stage(world: &mut World) {
    let Some(choosing) = world.get_resource::<Choosing>() else {
        return;
    };
    let mut standing: Vec<LineupStanding> = choosing
        .known()
        .map(|roster| {
            roster
                .characters
                .iter()
                .filter_map(|card| {
                    let sheet = card.sheet.as_ref()?;
                    Some(LineupStanding {
                        place: card.place,
                        appearance: sheet.appearance.clone(),
                        worn: sheet.worn.clone(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let content = world.resource::<Content>();
    let made = choosing.creating.as_ref().map(|creator| {
        standing.push(LineupStanding {
            place: creator.place,
            appearance: creator.look.clone(),
            worn: creator.worn(content),
        });
        let framing = match creator.step {
            CreatorStep::Look => creator.editor.framing(content, &creator.look, &[]),
            CreatorStep::Class | CreatorStep::Name => LookFraming::Body,
        };
        (creator.place, framing, creator.turned)
    });
    let chosen = made.map(|(place, ..)| place).or(choosing.chosen);
    let stands = chosen.filter(|place| standing.iter().any(|standing| standing.place == *place));
    let risen = stands.filter(|_| choosing.close || made.is_some());
    let aim = match made {
        Some((place, framing, _)) => LineupAim::Close(place, framing),
        None => risen.map_or(LineupAim::Overlook, |place| {
            LineupAim::Close(place, LookFraming::Body)
        }),
    };
    let known = choosing.known().is_some();
    let close = choosing.close || made.is_some();
    let pointed = choosing.pointed;
    let held: Vec<CharacterPlaceIndex> = standing.iter().map(|standing| standing.place).collect();
    let show = |place: CharacterPlaceIndex| {
        let free = !held.contains(&place);
        if chosen == Some(place) && !free {
            GlyphShow::Chosen
        } else if !known || close {
            GlyphShow::Hidden
        } else if pointed == Some(place) || chosen == Some(place) {
            GlyphShow::Pointed
        } else if free {
            GlyphShow::Free
        } else {
            GlyphShow::Hidden
        }
    };
    let turned = made.map_or(choosing.turned, |(.., turned)| turned);
    lineup::stage(
        world,
        StagedLineup {
            standing: &standing,
            risen,
            turned,
            glyphs: &show,
            aim,
        },
    );
}

/// Uncovers the lineup once it stands, and the server has answered or kept the player waiting
/// long enough that what is under way should show.
fn reveal(world: &mut World) {
    let uptime = time::uptime(world);
    let Some(choosing) = world.get_resource::<Choosing>() else {
        return;
    };
    let answered = !matches!(choosing.roster, Roster::Asking);
    let waited = uptime - choosing.opened > ANSWER_PATIENCE;
    if choosing.revealed {
        return;
    }
    if let Some(select) = character_select::area(world.resource::<Content>()) {
        let waits = cover::view_waits(world, select);
        if waits.is_empty() && !answered {
            cover::await_answer(world);
        }
        cover::await_view(world, select, &waits);
    }
    if !(answered || waited) || !lineup::ready(world) {
        return;
    }
    let at = lineup::camera_target(world);
    transition::reveal(world, at);
    world.resource_mut::<Choosing>().revealed = true;
}

/// How far the screen's windows and buttons stand off its edge, and how much of its foot the
/// buttons there take.
const MARGIN: f32 = 18.0;
const BOTTOM: f32 = 70.0;
/// How far round a drag of one point turns a character in the lineup.
const TURN_PER_POINT: f32 = 0.012;
/// How many times the most letters a name has a name field takes, so letters that combine into
/// one can still be typed, while what is typed stays bounded.
const NAME_SLACK: usize = 4;

/// How long the lineup stays covered for the server's first answer, so a test character staged
/// for the account goes on without showing it, before it shows its places waiting on the list.
const ANSWER_PATIENCE: Seconds = Seconds(1.0);

messages! {
    /// What the character select screen says.
    pub struct CharacterMessages {
        /// The title of the window listing the account's characters.
        title,
        /// How many of the places, `{places}`, the account's characters hold, `{used}`.
        count(used: Number, places: Number),
        /// A free place, where the player may make a character.
        new_character,
        /// The level `{level}` under a character's name over its head.
        level(level: Number),
        /// What a character is: its level `{level}`, its class `{class}` and the place `{place}` it is in, by its location label.
        summary(level: Number, class: Text, place: Text),
        /// When the character was last played, `{when}`.
        played(when: Text),
        /// A character this version of the game can't read, which can be deleted but not played.
        unreadable,
        /// Why a character can't be played when this version of the game can't read it.
        unreadable_why,
        /// A character still in the world without its player, for `{time}` more.
        lingering(time: Text),
        /// The button that enters the world as the chosen character.
        enter_world,
        /// Why the chosen character can't enter the world: `{name}` is still in it for `{time}`.
        waits_for(name: Text, time: Text),
        /// The button that signs the player out.
        sign_out,
        /// The button that closes the game.
        quit,
        /// The button that deletes the chosen character, `{name}`.
        delete(name: Text),
        /// Why a character still in the world can't be deleted.
        delete_in_world,
        /// The title of the dialog deleting `{name}`.
        delete_title(name: Text),
        /// What deleting `{name}`, at level `{level}`, takes away for good, and what stays.
        delete_body(name: Text, level: Number),
        /// What deleting `{name}`, a character this version of the game can't read, takes away
        /// for good, and what stays.
        delete_body_unreadable(name: Text),
        /// What the player types to delete `{name}`.
        delete_type(name: Text),
        /// The answer that deletes the character.
        delete_confirm,
        /// What the dialog says when the name typed isn't the character's.
        delete_wrong_name,
        /// What the key that steps back to every character does.
        all_characters,
        /// What dragging the chosen character does.
        drag_to_turn,
        /// What the list says when every one of its places, `{places}`, holds a character.
        full(places: Number),
        /// What the screen says when `{name}` was deleted somewhere else.
        deleted_elsewhere(name: Text),
        /// What the screen says when the server refused the chosen character because another of
        /// the account's is still in the world.
        refused_in_world,
        /// What the screen says when the server refused the chosen character because it is gone.
        refused_gone,
        /// What the screen says when the place a character was being made at was taken from
        /// another device meanwhile.
        place_taken,
        /// The step of making a character that chooses its class, in the bar of steps.
        step_class,
        /// The step of making a character that makes its look, in the bar of steps.
        step_look,
        /// The step of making a character that names it, in the bar of steps.
        step_name,
        /// The heading over the classes to choose from.
        choose_class,
        /// What a class starts its character with, `{items}`.
        starting_items[items: Line],
        /// The line under the classes saying the choice is for good.
        class_for_good,
        /// The heading over the name field.
        name_heading,
        /// What the empty name field holds.
        name_hint,
        /// What the line under the name field says of a name nobody has.
        name_free,
        /// What the line under the name field says of a name, `{name}`, somebody has already.
        name_taken(name: Text),
        /// What the line under the name field says of a name the game doesn't allow.
        name_not_allowed,
        /// What the line under the name field says of a name shorter than `{min}` letters.
        name_too_short(min: Number),
        /// What the line under the name field says of a name longer than `{max}` letters.
        name_too_long(max: Number),
        /// What the line under the name field says while the server is asked about the name.
        name_checking,
        /// The rules a name follows: `{min}` to `{max}` letters, unique in the game.
        name_rules(min: Number, max: Number),
        /// The button that makes the character.
        make_character,
        /// The title of the question asked before a character being made is thrown away.
        discard_title,
        /// The question asked before a character being made is thrown away.
        discard_body,
        /// The answer that throws the character being made away.
        discard,
        /// The answer that goes on making the character.
        keep_making,
        /// What the creator says when the server refused an option of the look, `{option}`.
        look_refused(option: Text),
        /// What the creator says when making the character never reached the server.
        unreachable,
        /// The title of the question whether to carry on with the character the player left
        /// unfinished at this place.
        carry_on_title,
        /// The question whether to carry on with the character the player left unfinished here.
        carry_on_body,
        /// The answer that carries on with the unfinished character.
        carry_on,
        /// The answer that sets the unfinished character aside and starts a new one.
        start_over,
    }
}

fn hear_day(world: &mut World, told: DayTold) {
    let uptime = time::real_uptime(world.resource::<Time<Real>>());
    world.resource_scope(|world, mut clock: Mut<ServerClock>| {
        told.hear(uptime, &mut clock, &mut world.resource_mut::<DayClock>());
    });
}
