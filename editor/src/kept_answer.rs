//! What a frame shows of something too heavy for it to work out: the answer that came last stands
//! until the one to what is asked now is in.

use std::sync::Arc;

use bevy::tasks::futures::check_ready;
use engine::core::work::WorkTask;

use crate::pools::drop_in_background;

/// The answers to `Q`, which holds all that an answer depends on.
pub(crate) struct KeptAnswer<Q, A> {
    stands: Option<Arc<Answered<Q, A>>>,
    asked: Option<(Q, WorkTask<A>)>,
}

pub(crate) struct Answered<Q, A> {
    pub question: Q,
    pub answer: A,
}

impl<Q, A> Default for KeptAnswer<Q, A> {
    fn default() -> KeptAnswer<Q, A> {
        KeptAnswer {
            stands: None,
            asked: None,
        }
    }
}

impl<Q, A> KeptAnswer<Q, A>
where
    Q: PartialEq + Send + Sync + 'static,
    A: Send + Sync + 'static,
{
    /// Takes in the answer that came, and has `ask` work out the one to `question` unless it
    /// stands, given what does: the answer that stands now.
    pub fn keep_up(
        &mut self,
        question: Q,
        ask: impl FnOnce(&Q, Option<&Answered<Q, A>>) -> WorkTask<A>,
    ) -> Option<Arc<Answered<Q, A>>> {
        if let Some(answer) = self.asked.as_mut().and_then(|(_, task)| check_ready(task))
            && let Some((question, _)) = self.asked.take()
        {
            let answered = Arc::new(Answered { question, answer });
            if let Some(before) = self.stands.replace(answered) {
                drop_in_background(before);
            }
        }
        // What is under way is let end first: answers would never come in to a question that
        // changes faster than one is worked out.
        if self.asked.is_none() && !self.is_answered(&question) {
            let task = ask(&question, self.stands.as_deref());
            self.asked = Some((question, task));
        }
        self.stands.clone()
    }

    /// Whether the answer to `question` stands and no other is on its way.
    pub fn is_answered(&self, question: &Q) -> bool {
        let stands = self.stands.as_ref();
        self.asked.is_none() && stands.is_some_and(|stands| stands.question == *question)
    }
}
