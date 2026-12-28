//! What the box asks of the whole game, answered beside the frames: the answers that came last
//! stand until those to what is typed now are in, and the keys pressed meanwhile wait for those.

use std::sync::Arc;

use bevy::tasks::futures::check_ready;
use engine::core::work::{WorkStep, WorkTask};

use super::answers::{AnswerSort, SearchGroup, SearchedGame};
use super::is_read;
use crate::app::Editor;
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

pub(super) struct StandingAnswers {
    pub question: SearchQuestion,
    pub groups: Vec<SearchGroup>,
}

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
    stands: Option<Arc<StandingAnswers>>,
    asked: Option<(SearchQuestion, WorkTask<Vec<SearchGroup>>)>,
    /// What was pressed on the text asked about.
    pub waiting: PressedKeys,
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
    fn take_in(&mut self) {
        let Some((question, task)) = &mut self.asked else {
            return;
        };
        if let Some(groups) = check_ready(task) {
            self.stands = Some(Arc::new(StandingAnswers {
                question: question.clone(),
                groups,
            }));
            self.asked = None;
        }
    }

    /// What was asked last.
    fn last(&self) -> Option<&SearchQuestion> {
        let asked = self.asked.as_ref().map(|(question, _)| question);
        asked.or(self.stands.as_ref().map(|stands| &stands.question))
    }

    fn stand_for(&self, question: &SearchQuestion) -> bool {
        (self.stands.as_ref()).is_some_and(|stands| stands.question == *question)
    }
}

/// Whether the answers that stand are those to what is asked now.
pub(super) fn is_answered(editor: &Editor) -> bool {
    let kept = &editor.search.answers;
    let now = SearchQuestion::of(editor);
    kept.asked.is_none() && now.is_none_or(|now| kept.stand_for(&now))
}

/// Takes in the answers that came and asks for those to what is typed now. Gives the answers that
/// stand, and what was pressed on them: none while they answer another text than the one typed.
pub(super) fn keep_up(
    editor: &mut Editor,
    pressed: PressedKeys,
) -> Option<(Arc<StandingAnswers>, Option<PressedKeys>)> {
    editor.search.answers.take_in();
    // A confirmed text is acted on by its own answers, whatever is typed after it.
    if editor.search.answers.waiting.confirmed.is_none() {
        ask(editor);
        let waiting = &mut editor.search.answers.waiting;
        waiting.steps.extend(pressed.steps);
        waiting.confirmed = pressed.confirmed;
    }
    let search = &mut editor.search;
    let stands = search.answers.stands.clone()?;
    let keys = if search.answers.asked.is_none() {
        Some(std::mem::take(&mut search.answers.waiting))
    } else {
        (stands.question.text == search.text).then(PressedKeys::default)
    };
    Some((stands, keys))
}

fn ask(editor: &mut Editor) {
    let search = &mut editor.search;
    let last = search.answers.last();
    if last.is_some_and(|last| last.text != search.text) {
        search.start_over();
    }
    let Some(now) = SearchQuestion::of(editor) else {
        return;
    };
    if editor.search.answers.stand_for(&now) {
        editor.search.answers.asked = None;
    } else if editor.search.answers.last() != Some(&now)
        && let Some(game) = SearchedGame::of(editor)
    {
        let (text, whole) = (now.text.clone(), now.whole);
        let most = move |sort| {
            if whole == Some(sort) {
                usize::MAX
            } else {
                SHOWN
            }
        };
        let task = ANSWERING.work_out(&editor.work, move |off| game.answers(&text, most, off));
        editor.search.answers.asked = Some((now, task));
    }
}
