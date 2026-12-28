//! What the box asks of the whole game, answered beside the frames: the answers that came last
//! stand until those to what is typed now are in, and the keys pressed meanwhile wait for those.

use std::sync::Arc;

use engine::core::work::WorkStep;

use super::answers::{AnswerSort, SearchGroup, SearchedGame};
use super::is_read;
use crate::app::Editor;
use crate::kept_answer::{Answered, KeptAnswer};
use crate::pools::PooledWork;

static ANSWERING: PooledWork = PooledWork::awaited("Searching", WorkStep::Preparing);

/// How many answers a group shows until it is asked for all of them.
const SHOWN: usize = 5;

/// All that the answers depend on.
#[derive(Clone, PartialEq)]
pub(super) struct SearchQuestion {
    pub text: String,
    /// The group asked for whole.
    pub whole: Option<AnswerSort>,
    /// Whether the game was all read when it was asked.
    pub read: bool,
    files: u64,
    generation: u64,
    playing: bool,
}

pub(super) type StandingAnswers = Answered<SearchQuestion, Vec<SearchGroup>>;

/// What the keys asked of the answers.
#[derive(Default)]
pub(super) struct PressedKeys {
    /// The rows gone down, or up where less than none, by each press of an arrow.
    pub steps: Vec<isize>,
    /// Whether the lit answer was confirmed, and if so whether in a tab of its own.
    pub confirmed: Option<bool>,
}

#[derive(Default)]
pub(super) struct KeptAnswers {
    kept: KeptAnswer<SearchQuestion, Vec<SearchGroup>>,
    /// The text the box held last.
    text: String,
    /// What was pressed on that text.
    waiting: PressedKeys,
    /// What was asked as an answer was confirmed.
    confirmed: Option<SearchQuestion>,
}

impl SearchQuestion {
    fn of(editor: &Editor) -> Option<SearchQuestion> {
        let project = editor.project.as_ref()?;
        Some(SearchQuestion {
            text: editor.search.text.clone(),
            whole: editor.search.whole,
            read: is_read(editor),
            files: project.files.revision(),
            generation: project.generation,
            playing: editor.play.running.is_some(),
        })
    }
}

impl KeptAnswers {
    pub fn forget_keys(&mut self) {
        self.waiting = PressedKeys::default();
        self.confirmed = None;
    }
}

/// Whether the answers that stand are those to what is asked now.
pub(super) fn is_answered(editor: &Editor) -> bool {
    let now = SearchQuestion::of(editor);
    now.is_none_or(|now| editor.search.answers.kept.is_answered(&now))
}

/// Takes in the answers that came and asks for those to what is typed now. Gives the answers that
/// stand, and what was pressed on them: none while they answer another text than the one typed.
pub(super) fn keep_up(
    editor: &mut Editor,
    pressed: PressedKeys,
) -> Option<(Arc<StandingAnswers>, Option<PressedKeys>)> {
    // A confirmed text is acted on by its own answers, whatever is typed after it.
    let question = match editor.search.answers.confirmed.clone() {
        Some(confirmed) => confirmed,
        None => {
            let search = &mut editor.search;
            if search.answers.text != search.text {
                search.answers.text.clone_from(&search.text);
                search.start_over();
            }
            let now = SearchQuestion::of(editor)?;
            let answers = &mut editor.search.answers;
            answers.waiting.steps.extend(pressed.steps);
            answers.waiting.confirmed = pressed.confirmed;
            answers.confirmed = pressed.confirmed.map(|_| now.clone());
            now
        }
    };
    let mut kept = std::mem::take(&mut editor.search.answers.kept);
    let stands = kept.keep_up(question.clone(), |question, _| {
        let game = SearchedGame::of(editor);
        let (text, whole) = (question.text.clone(), question.whole);
        let most = move |sort| {
            if whole == Some(sort) {
                usize::MAX
            } else {
                SHOWN
            }
        };
        ANSWERING.work_out(&editor.work, move |off| {
            game.map_or_default(|game| game.answers(&text, most, off))
        })
    });
    let answered = kept.is_answered(&question);
    let search = &mut editor.search;
    search.answers.kept = kept;
    let stands = stands?;
    let keys = if answered {
        search.answers.confirmed = None;
        Some(std::mem::take(&mut search.answers.waiting))
    } else {
        (stands.question.text == search.text).then(PressedKeys::default)
    };
    Some((stands, keys))
}
