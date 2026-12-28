//! What needs its designer's attention, told on the line under the top bar: an act that was refused,
//! or what one left wrong elsewhere. An act whose outcome shows is never told of. The newest message
//! shows with what can be done about it, the others that ask for something waiting behind it.

use std::sync::Arc;

use crate::app::Editor;
use crate::deletion::{self, Deletion};
use crate::keymap::EditorKey;
use crate::moves;
use crate::play;
use crate::shell;
use crate::tabs::EditorPage;

#[derive(Default)]
pub struct Messages {
    told: Vec<EditorMessage>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorMessage {
    pub text: String,
    pub actions: Vec<MessageAction>,
    /// The deletion that was refused, or that left what it tells of.
    pub deletion: Option<Deletion>,
    /// The things it tells of, each with what is wrong with it now.
    pub places: Arc<[MessagePlace]>,
    /// Whether the places it tells of show under the line.
    pub unfolded: bool,
    /// Whether it tells how things stand rather than of an act: it stays through what is done
    /// next, until that is over or it is closed.
    pub standing: bool,
}

/// A thing a message tells of, with what is wrong with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagePlace {
    /// Its file, which a click on it opens.
    pub file: String,
    pub name: String,
    pub said: String,
    /// What stands in its scene that this tells of, which the click selects.
    pub node: Option<String>,
}

impl EditorMessage {
    pub(crate) fn new(text: impl Into<String>, actions: Vec<MessageAction>) -> EditorMessage {
        EditorMessage {
            text: text.into(),
            actions,
            deletion: None,
            places: Arc::default(),
            unfolded: false,
            standing: false,
        }
    }
}

/// What a button on a message does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageAction {
    /// Takes back the step told of, offered only while it is the last one of `applied`.
    Undo {
        applied: usize,
    },
    ShowProblems,
    ShowPlayLog,
    PlayAgain,
    /// Points what names files that moved on disk at where they are now.
    PointThere,
    /// Goes on closing, letting go of the edits that can't be written.
    CloseAnyway,
    /// Shows, or hides again, every place the message tells of.
    ShowPlaces,
    /// Has everything that named what was deleted name another thing instead.
    ReplaceUsages,
}

impl MessageAction {
    /// Whether it leads on to a page.
    pub(crate) fn opens_a_page(self) -> bool {
        matches!(
            self,
            MessageAction::ShowProblems | MessageAction::ShowPlayLog
        )
    }

    pub fn label(self, message: &EditorMessage) -> &'static str {
        match self {
            MessageAction::Undo { .. } => "Undo",
            MessageAction::ShowProblems => "Show",
            MessageAction::ShowPlayLog => "Show the play log",
            MessageAction::PlayAgain => "Play again",
            MessageAction::PointThere => "Point the references there",
            MessageAction::CloseAnyway => "Close without saving",
            MessageAction::ShowPlaces if message.unfolded => "Hide",
            MessageAction::ShowPlaces => "Show",
            MessageAction::ReplaceUsages => "Replace usages with...",
        }
    }

    pub(crate) fn key(self) -> Option<EditorKey> {
        match self {
            MessageAction::Undo { .. } => Some(EditorKey::Undo),
            _ => None,
        }
    }

    /// Why the button can't be pressed now, where it can't.
    pub(crate) fn refused(self, editor: &Editor) -> Option<&'static str> {
        match self {
            MessageAction::PlayAgain => play::refused(editor),
            _ => None,
        }
    }

    fn offered(self, editor: &Editor, message: &EditorMessage) -> bool {
        match self {
            MessageAction::ReplaceUsages => {
                let deletion = message.deletion.as_ref();
                let project = editor.project.as_ref();
                deletion.zip(project).is_some_and(|(deletion, project)| {
                    deletion
                        .applied
                        .is_none_or(|applied| applied == project.history.applied())
                })
            }
            MessageAction::Undo { applied } => editor
                .project
                .as_ref()
                .is_some_and(|project| project.history.applied() == applied),
            MessageAction::PointThere => editor
                .project
                .as_ref()
                .is_some_and(|project| !project.moved_outside.is_empty()),
            MessageAction::CloseAnyway => editor.closing.is_some(),
            // What an edit left wrong is what is wrong for as long as it is the last one.
            MessageAction::ShowPlaces => {
                let undo = |action: &&MessageAction| matches!(action, MessageAction::Undo { .. });
                let undo = message.actions.iter().find(undo);
                undo.is_some_and(|undo| undo.offered(editor, message))
            }
            _ => true,
        }
    }

    fn act(self, editor: &mut Editor, message: EditorMessage) {
        match self {
            // Folding the places in and out leaves the message where it is.
            MessageAction::ShowPlaces => {}
            MessageAction::ReplaceUsages => {
                if let Some(deletion) = message.deletion {
                    deletion::pick_another(editor, deletion);
                }
            }
            MessageAction::Undo { .. } => editor.undo(),
            MessageAction::ShowProblems => editor.open_page(EditorPage::Problems),
            MessageAction::ShowPlayLog => editor.open_page(EditorPage::PlayLog),
            MessageAction::PlayAgain => play::again(editor),
            MessageAction::PointThere => moves::point_there(editor),
            MessageAction::CloseAnyway => {
                if let Some(then) = editor.closing.take() {
                    shell::finish_close(editor, then);
                }
            }
        }
    }
}

impl Messages {
    pub fn newest(&self) -> Option<&EditorMessage> {
        self.told.last()
    }

    /// Takes off the line what was told in the words `text`.
    pub(crate) fn withdraw(&mut self, text: &str) {
        self.told.retain(|told| told.text != text);
    }

    pub fn waiting(&self) -> usize {
        self.told.len().saturating_sub(1)
    }

    fn tell(&mut self, message: EditorMessage) {
        self.told.retain(|told| *told != message);
        self.told.push(message);
    }
}

impl Editor {
    pub fn warn(&mut self, text: impl Into<String>) {
        self.warn_with(text, Vec::new());
    }

    /// Warns of what the step just made did wrong, with the button that takes it back.
    pub fn warn_undoable(&mut self, text: impl Into<String>) {
        let undo = self.project.as_ref().map(|project| MessageAction::Undo {
            applied: project.history.applied(),
        });
        self.warn_with(text, undo.into_iter().collect());
    }

    pub fn warn_with(&mut self, text: impl Into<String>, actions: Vec<MessageAction>) {
        self.tell_message(EditorMessage::new(text, actions));
    }

    /// Tells what is wrong for as long as it is, whatever is done meanwhile.
    pub(crate) fn tell_standing(&mut self, text: String, actions: Vec<MessageAction>) {
        self.tell_message(EditorMessage {
            standing: true,
            ..EditorMessage::new(text, actions)
        });
    }

    /// Tells what the step just made left wrong with the things at `places`: what `deletion` did,
    /// where it was one.
    pub(crate) fn tell_left(
        &mut self,
        text: String,
        places: Vec<MessagePlace>,
        deletion: Option<Deletion>,
    ) {
        let applied = self
            .project
            .as_ref()
            .map_or(0, |project| project.history.applied());
        let replaces = deletion.as_ref().is_some_and(Deletion::replaceable);
        let replace = replaces.then_some(MessageAction::ReplaceUsages);
        let actions = [MessageAction::ShowPlaces]
            .into_iter()
            .chain(replace)
            .chain([MessageAction::Undo { applied }]);
        self.tell_message(EditorMessage {
            places: places.into(),
            deletion,
            ..EditorMessage::new(text, actions.collect())
        });
    }

    pub(crate) fn tell_message(&mut self, message: EditorMessage) {
        self.say(message.text.clone());
        self.drop_told_acts();
        self.messages.tell(message);
    }

    /// Takes off every message of an act, now that another was made or refused: only one whose
    /// step is still the last, and can be taken back from it, waits.
    pub(crate) fn drop_told_acts(&mut self) {
        let told = std::mem::take(&mut self.messages.told);
        self.messages.told = told
            .into_iter()
            .filter(|message| {
                let mut offered =
                    (message.actions.iter()).filter(|action| action.offered(self, message));
                if message.standing {
                    message.actions.is_empty() || offered.next().is_some()
                } else {
                    offered.any(|action| matches!(action, MessageAction::Undo { .. }))
                }
            })
            .collect();
    }

    /// The buttons the message on the line offers as things stand.
    pub fn message_actions(&self) -> Vec<MessageAction> {
        let Some(message) = self.messages.newest() else {
            return Vec::new();
        };
        let offered = message.actions.iter().copied();
        offered
            .filter(|action| action.offered(self, message))
            .collect()
    }

    /// Does what `action`, a button of the message on the line, says, and takes the message off
    /// unless it only folds what the message tells.
    pub fn answer_message(&mut self, action: MessageAction) {
        if action == MessageAction::ShowPlaces {
            if let Some(message) = self.messages.told.last_mut() {
                message.unfolded = !message.unfolded;
            }
            return;
        }
        let Some(message) = self.messages.newest().cloned() else {
            return;
        };
        self.close_message();
        action.act(self, message);
    }

    /// Takes the newest message off the line, and what waited behind it that can no longer be done.
    pub fn close_message(&mut self) {
        self.messages.told.pop();
        while self.messages.newest().is_some_and(|told| !told.standing)
            && self.message_actions().is_empty()
        {
            self.messages.told.pop();
        }
    }
}
