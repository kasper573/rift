//! What the editor tells its designer, on the line under the top bar: the newest message with what
//! can be done about it, the others that ask for something waiting behind it.

use crate::app::Editor;
use crate::deletion::{self, Deletion};
use crate::import;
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
    /// Whether it tells of something that went wrong or was refused.
    pub alarming: bool,
    pub actions: Vec<MessageAction>,
    /// What was deleted, for a message that tells of it.
    pub deletion: Option<Deletion>,
    /// The things an edit changed, for a message that tells of one that reached several.
    pub changed: Vec<MessagePlace>,
    /// Whether the places it tells of show under the line.
    pub unfolded: bool,
}

/// A thing a message tells of, with what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagePlace {
    /// Its file, which a click on it opens.
    pub file: String,
    pub name: String,
    pub left: String,
    /// What stands in its scene that this tells of, which the click selects.
    pub node: Option<String>,
}

impl EditorMessage {
    pub fn places(&self) -> Vec<MessagePlace> {
        let deleted = self.deletion.iter().flat_map(|deletion| &deletion.places);
        let deleted = deleted.map(|place| MessagePlace {
            file: place.file.clone(),
            name: place.name.clone(),
            left: match place.times {
                1 => place.left.words().to_owned(),
                times => format!("{} · {times} times", place.left.words()),
            },
            node: None,
        });
        deleted.chain(self.changed.iter().cloned()).collect()
    }
}

/// What a button on a message does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageAction {
    /// Takes back the step told of, offered only while it is the last one of `applied`.
    Undo {
        applied: usize,
    },
    /// Has what the step told of brought in as a prop be a model file alone, offered only while it
    /// is the last one of `applied`.
    OnlyTheModel {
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
    UseAnother,
}

impl MessageAction {
    pub fn label(self, message: &EditorMessage) -> &'static str {
        match self {
            MessageAction::Undo { .. } => "Undo",
            MessageAction::OnlyTheModel { .. } => "It is something else",
            MessageAction::ShowProblems => "Show",
            MessageAction::ShowPlayLog => "Show the play log",
            MessageAction::PlayAgain => "Play again",
            MessageAction::PointThere => "Point them there",
            MessageAction::CloseAnyway => "Close without them",
            MessageAction::ShowPlaces if message.unfolded => "Hide",
            MessageAction::ShowPlaces => "Show",
            MessageAction::UseAnother => "Use another instead…",
        }
    }

    pub(crate) fn key(self) -> Option<EditorKey> {
        match self {
            MessageAction::Undo { .. } => Some(EditorKey::Undo),
            _ => None,
        }
    }

    fn offered(self, editor: &Editor, message: &EditorMessage) -> bool {
        match self {
            MessageAction::UseAnother => {
                let deletion = message.deletion.as_ref();
                let project = editor.project.as_ref();
                deletion.zip(project).is_some_and(|(deletion, project)| {
                    deletion
                        .applied
                        .is_none_or(|applied| applied == project.history.applied())
                })
            }
            MessageAction::Undo { applied } | MessageAction::OnlyTheModel { applied } => editor
                .project
                .as_ref()
                .is_some_and(|project| project.history.applied() == applied),
            MessageAction::PointThere => editor
                .project
                .as_ref()
                .is_some_and(|project| !project.moved_outside.is_empty()),
            MessageAction::CloseAnyway => editor.closing.is_some(),
            // What an edit changed is worth a look for as long as it is the last one.
            MessageAction::ShowPlaces if message.deletion.is_none() => {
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
            MessageAction::UseAnother => {
                if let Some(deletion) = message.deletion {
                    deletion::pick_another(editor, deletion);
                }
            }
            MessageAction::Undo { .. } => editor.undo(),
            MessageAction::OnlyTheModel { .. } => {
                if let Err(why) = import::only_the_model(editor) {
                    editor.warn(why);
                }
            }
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
        // What only informs is over once something newer is told; what offers something to do
        // waits until it is done or closed.
        self.told
            .retain(|told| !told.actions.is_empty() && *told != message);
        self.told.push(message);
    }
}

impl Editor {
    pub fn tell(&mut self, text: impl Into<String>) {
        self.tell_with(text, false, Vec::new());
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.tell_with(text, true, Vec::new());
    }

    /// Tells the designer of the step just made, with the button that takes it back.
    pub fn tell_undoable(&mut self, text: impl Into<String>) {
        let undo = self.project.as_ref().map(|project| MessageAction::Undo {
            applied: project.history.applied(),
        });
        self.tell_with(text, false, undo.into_iter().collect());
    }

    pub fn tell_with(
        &mut self,
        text: impl Into<String>,
        alarming: bool,
        actions: Vec<MessageAction>,
    ) {
        self.tell_message(EditorMessage {
            text: text.into(),
            alarming,
            actions,
            deletion: None,
            changed: Vec::new(),
            unfolded: false,
        });
    }

    /// Tells the designer of the step just made, which reached the things `changed`, with the
    /// button that shows them and the one that takes it back.
    pub(crate) fn tell_changed(&mut self, text: String, changed: Vec<MessagePlace>) {
        let applied = self
            .project
            .as_ref()
            .map_or(0, |project| project.history.applied());
        self.tell_message(EditorMessage {
            text,
            alarming: false,
            actions: vec![MessageAction::ShowPlaces, MessageAction::Undo { applied }],
            deletion: None,
            changed,
            unfolded: false,
        });
    }

    pub(crate) fn tell_message(&mut self, message: EditorMessage) {
        self.say(message.text.clone());
        self.drop_answered_messages();
        self.messages.tell(message);
    }

    /// Takes off every message of a deletion that was undone since.
    pub(crate) fn drop_undone_messages(&mut self) {
        let applied = self.project.as_ref().map(|p| p.history.applied());
        self.messages.told.retain(|message| {
            let deletion = message.deletion.as_ref();
            let after = deletion.and_then(|deletion| deletion.applied);
            after.is_none_or(|after| applied.is_some_and(|applied| applied >= after))
        });
    }

    /// Takes off every message that offers nothing to do any more, as the undo of a step another
    /// came after.
    pub(crate) fn drop_answered_messages(&mut self) {
        let told = std::mem::take(&mut self.messages.told);
        self.messages.told = told
            .into_iter()
            .filter(|message| {
                let mut actions = message.actions.iter();
                actions.any(|action| action.offered(self, message))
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
        while self.messages.newest().is_some() && self.message_actions().is_empty() {
            self.messages.told.pop();
        }
    }
}
