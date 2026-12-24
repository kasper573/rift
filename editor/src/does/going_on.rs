//! Ways to go on with what is typed in a box of a page, listed by the box while it has the keys:
//! the one lit is taken by the key that moves on, by the one that confirms, or by a press.

use std::ops::Range;

use ui::egui::{Id, Key, Modifiers, Response, Ui};
use ui::input;
use ui::suggest::{Suggestion, suggestions};

use super::formula::Offer;
use crate::keymap::EditorKey;

/// A way to go on: what it is listed as, what it is, and what is typed as it is taken.
pub(super) struct Way {
    pub said: String,
    pub means: String,
    pub types: String,
}

/// The ways to go on at the caret, and the stretch of the text each takes the place of.
#[derive(Default)]
pub(super) struct Ways {
    pub stretch: Range<usize>,
    /// What is said over them.
    pub heading: String,
    pub ways: Vec<Way>,
}

impl Ways {
    /// The ways `offers` in place of `stretch`, each typed as it is listed.
    pub fn of(stretch: Range<usize>, offers: Vec<Offer>) -> Ways {
        let ways = offers.into_iter().map(|offer| Way {
            said: offer.text.clone(),
            means: offer.means,
            types: offer.text,
        });
        Ways {
            stretch,
            heading: String::new(),
            ways: ways.collect(),
        }
    }
}

/// What a box offered in the pass before.
#[derive(Clone, Default)]
struct Offered {
    said: Vec<String>,
    /// Whether the way lit would change what is typed: the key that confirms is the box's own
    /// where it wouldn't.
    takes: bool,
}

/// A box that offers ways to go on, as a pass begins: the keys that are the list's are taken
/// before the box sees them.
pub(super) struct GoingOn {
    id: Id,
    offers: bool,
    confirmed: bool,
    moved: isize,
}

impl GoingOn {
    pub fn begin(ui: &Ui, id: Id) -> GoingOn {
        let offered = offered_by(ui, id);
        let offers = !offered.said.is_empty();
        let pressed =
            |key: Key| offers && ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let moved = isize::from(pressed(Key::ArrowDown)) - isize::from(pressed(Key::ArrowUp));
        let confirmed = offered.takes && ui.input_mut(|input| EditorKey::Confirm.consume(input));
        GoingOn {
            id,
            offers,
            confirmed,
            moved,
        }
    }

    /// Whether the key that moves on is the list's and not the page's.
    pub fn holds_keys(&self) -> bool {
        self.offers
    }

    /// Lists `ways` by the box, `shown` as it was drawn, and types the one taken into `draft`: the
    /// first, until the arrows light another while the text stays as typed.
    pub fn end(self, ui: &Ui, shown: &Response, draft: &mut String, ways: &Ways) -> Vec<String> {
        let (id, list) = (self.id, self.id.with("offers"));
        // A press on the list is one outside the box, which lets go of the keys for it.
        let pressed_at = ui.input(|input| {
            let pointer = &input.pointer;
            pointer
                .any_click()
                .then(|| pointer.interact_pos())
                .flatten()
        });
        let listed_at = ui.memory(|memory| memory.area_rect(list));
        if self.holds_keys()
            && pressed_at.is_some_and(|at| listed_at.is_some_and(|rect| rect.contains(at)))
        {
            shown.request_focus();
        }
        let offered_id = id.with("offered");
        if !shown.has_focus() || ways.ways.is_empty() {
            ui.data_mut(|data| data.remove::<Offered>(offered_id));
            return Vec::new();
        }
        let lit_id = id.with("lit");
        let kept: Option<(String, usize)> = ui.data(|data| data.get_temp(lit_id));
        let lit = kept.filter(|(of, _)| of == draft).map_or(0, |(_, lit)| lit);
        let lit = lit
            .saturating_add_signed(self.moved)
            .min(ways.ways.len().min(MOST_LISTED) - 1);
        ui.data_mut(|data| data.insert_temp(lit_id, (draft.clone(), lit)));
        let listed: Vec<Suggestion> = ways
            .ways
            .iter()
            .take(MOST_LISTED)
            .map(|way| Suggestion {
                text: &way.said,
                detail: &way.means,
                muted: false,
                drawn: None,
            })
            .collect();
        let pressed = suggestions(ui.ctx(), list, shown.rect, &ways.heading, &listed, lit);
        let moves_on = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Tab));
        let mut takes = ways.ways[lit].types != draft[ways.stretch.clone()];
        let taken = pressed.or((moves_on || self.confirmed).then_some(lit));
        if let Some(way) = taken.and_then(|taken| ways.ways.get(taken)) {
            let before = draft[..ways.stretch.start].chars().count();
            draft.replace_range(ways.stretch.clone(), &way.types);
            input::caret_to(ui.ctx(), id, before + way.types.chars().count());
            ui.ctx().request_repaint();
            takes = false;
        }
        let said: Vec<String> = ways.ways.iter().map(|way| way.said.clone()).collect();
        let offered = Offered {
            said: said.clone(),
            takes,
        };
        ui.data_mut(|data| data.insert_temp(offered_id, offered));
        said
    }
}

/// What the box `id` offered in the pass before, while it has the keys.
pub(super) fn offered(ui: &Ui, id: Id) -> Vec<String> {
    offered_by(ui, id).said
}

fn offered_by(ui: &Ui, id: Id) -> Offered {
    let offered: Option<Offered> = ui.data(|data| data.get_temp(id.with("offered")));
    let typed_in = ui.memory(|memory| memory.has_focus(id));
    offered.filter(|_| typed_in).unwrap_or_default()
}

/// Where the caret of the box `id` stands in `draft`, as a byte of it: at its end before the box
/// has one.
pub(super) fn caret_in(ui: &Ui, id: Id, draft: &str) -> usize {
    let caret = input::caret(ui.ctx(), id).unwrap_or(usize::MAX);
    let at = draft.char_indices().nth(caret);
    at.map_or(draft.len(), |(at, _)| at)
}

const MOST_LISTED: usize = 9;
