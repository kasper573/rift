//! Deleting a character, which can't be undone: a dialog that says what goes, and deletes only
//! once the character's name is typed again. It stays up while the server deletes, and says why
//! when it couldn't.

use bevy::prelude::*;
use bevy::tasks::Task;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ui::egui::{self, Id};
use ui::face::TextRole;
use ui::input::InputField;
use ui::{dialog, ink};

use super::{Choice, NAME_SLACK, read, written};
use crate::core::content::Content;
use crate::core::net::auth::Credentials;
use crate::core::os::{FetchFailure, Http, StartParams};
use crate::core::work::{Work, WorkKind, WorkStep};
use crate::systems::messages;
use crate::systems::player::characters::{
    CharacterCard, CharacterId, DeleteCharacter, DeleteRefusal, character_route,
};
use crate::systems::player::names;

/// A character's deletion asked of the server.
pub static DELETING: WorkKind = WorkKind::new("Deleting a character", WorkStep::Connecting);

/// The dialog deleting a character: the character, the name typed so far, and the request once
/// it is sent.
pub(crate) struct Deleting {
    pub id: CharacterId,
    name: String,
    level: Option<u32>,
    typed: String,
    sent: Option<Task<Result<String, FetchFailure>>>,
    trouble: Option<Trouble>,
    focused: bool,
}

/// The dialog deleting a character as the probe reports it: the character, the name typed, whether
/// it is the character's, and whether the request is under way.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ShownCharacterDeletion {
    pub id: CharacterId,
    pub name: String,
    pub typed: String,
    pub confirmed: bool,
    pub sending: bool,
}

/// What came of deleting the character.
pub(crate) enum Deleted {
    Going,
    /// It is gone, or the account no longer held it.
    Gone,
    /// The server no longer takes the player's sign-in.
    SignedOut,
}

/// Why the character wasn't deleted, as the dialog says it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Trouble {
    Unreachable,
    WrongName,
    InWorld,
}

impl Deleting {
    pub fn of(card: &CharacterCard) -> Deleting {
        Deleting {
            id: card.id.clone(),
            name: card.name.clone(),
            level: card.sheet.as_ref().map(|sheet| sheet.level),
            typed: String::new(),
            sent: None,
            trouble: None,
            focused: false,
        }
    }

    /// What the probe reports of the dialog.
    pub fn shown(&self) -> ShownCharacterDeletion {
        ShownCharacterDeletion {
            id: self.id.clone(),
            name: self.name.clone(),
            typed: self.typed.clone(),
            confirmed: self.confirmed(),
            sending: self.sent.is_some(),
        }
    }

    /// Whether the name typed is the character's, so the character may be deleted now.
    fn confirmed(&self) -> bool {
        self.sent.is_none() && names::typed_again(&self.typed, &self.name)
    }

    /// Sends the character to be deleted, once its name is typed again.
    pub fn delete(&mut self, world: &World) {
        let Some(credentials) = world.get_resource::<Credentials>() else {
            return;
        };
        if !self.confirmed() {
            return;
        }
        let asked = DeleteCharacter {
            typed_name: names::trimmed(&self.typed).to_owned(),
        };
        let server = &world.resource::<StartParams>().game_server_url;
        let sent = world.resource::<Http>().delete(
            format!("{server}{}", character_route(&self.id)),
            credentials.authorization.clone(),
            written(world.resource::<Content>(), &asked),
        );
        self.trouble = None;
        self.sent = Some(world.resource::<Work>().spawn_io(&DELETING, sent));
    }

    /// Hears what the server made of the request.
    pub fn poll(&mut self, content: &Content) -> Deleted {
        let Some(answer) = self
            .sent
            .as_mut()
            .and_then(bevy::tasks::futures::check_ready)
        else {
            return Deleted::Going;
        };
        self.sent = None;
        match answer {
            Ok(_) => Deleted::Gone,
            Err(FetchFailure::Status { status: 401, .. }) => Deleted::SignedOut,
            Err(FetchFailure::Status { body, .. }) => match read::<DeleteRefusal>(content, &body) {
                Ok(DeleteRefusal::Unknown) => Deleted::Gone,
                Ok(DeleteRefusal::WrongName) => self.trouble(Trouble::WrongName),
                Ok(DeleteRefusal::InWorld) => self.trouble(Trouble::InWorld),
                Err(_) => {
                    info!("the character could not be deleted: {body}");
                    self.trouble(Trouble::Unreachable)
                }
            },
            Err(failure) => {
                info!("the character could not be deleted: {failure}");
                self.trouble(Trouble::Unreachable)
            }
        }
    }

    /// Draws the dialog, and says what the player answered.
    pub fn draw(
        &mut self,
        gui: &egui::Context,
        content: &Content,
        submit: Option<egui::KeyboardShortcut>,
    ) -> Option<Choice> {
        let messages = messages::of(content);
        let words = &messages.characters;
        let name = self.name.clone();
        let name = name.as_str();
        dialog::modal(gui, "delete character", WIDTH, |ui| {
            dialog::title(ui, &words.delete_title(name));
            let body = match self.level {
                Some(level) => words.delete_body(name, level),
                None => words.delete_body_unreadable(name),
            };
            ui.label(TextRole::Body.rich(body).color(ink::INK2));
            ui.add_space(10.0);
            ui.label(
                TextRole::Small
                    .rich(words.delete_type(name))
                    .color(ink::INK3),
            );
            let sending = self.sent.is_some();
            let field = ui
                .add_enabled_ui(!sending, |ui| {
                    InputField::new(&mut self.typed)
                        .id(Id::new("delete character name"))
                        .char_limit(name.chars().count() * NAME_SLACK)
                        .return_key(submit)
                        .show(ui)
                })
                .inner;
            if !self.focused {
                field.request_focus();
                self.focused = true;
            }
            if field.changed() {
                self.trouble = None;
            }
            let said = match self.trouble {
                Some(Trouble::Unreachable) => messages.characters.unreachable(),
                Some(Trouble::WrongName) => words.delete_wrong_name(),
                Some(Trouble::InWorld) => words.delete_in_world(),
                None => "",
            };
            ui.add_space(4.0);
            ui.label(TextRole::Small.rich(said).color(ink::RUBRIC));
            ui.add_space(8.0);
            let confirm = if self.trouble == Some(Trouble::Unreachable) {
                messages.screen.try_again()
            } else {
                words.delete_confirm()
            };
            let answer = ui
                .horizontal(|ui| {
                    let answer = dialog::AnswerRow::new(confirm, messages.interface.cancel())
                        .danger(true)
                        .enabled(self.confirmed())
                        .show(ui);
                    if sending {
                        ui.spinner();
                    }
                    answer
                })
                .inner;
            match answer {
                Some(dialog::Answer::Confirm) => Some(Choice::ConfirmDelete),
                Some(dialog::Answer::Cancel) if !sending => Some(Choice::CancelDelete),
                _ => None,
            }
        })
    }

    fn trouble(&mut self, trouble: Trouble) -> Deleted {
        self.trouble = Some(trouble);
        Deleted::Going
    }
}

const WIDTH: f32 = 440.0;
