//! Ways to go on with what is typed in a box, listed by the box while it has the keys: the one lit
//! is taken by the key that moves on, by the one that confirms, or by a press.

use std::ops::Range;

use egui::{EventFilter, Id, Key, Modifiers, Response, Ui};

use crate::signature::Signature;
use crate::suggest::{DrawnSuggestion, Suggestion, suggestions};
use crate::{float, input, keys};

/// A way to go on: what it is listed as, what it is, and what is typed as it is taken.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    pub listed: WayListed,
    pub means: String,
    pub types: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WayListed {
    Words(String),
    Signature(Signature),
}

impl Way {
    pub fn text(&self) -> String {
        match &self.listed {
            WayListed::Words(words) => words.clone(),
            WayListed::Signature(signature) => signature.text(),
        }
    }
}

/// The ways to go on at the caret, and the stretch of the text each takes the place of.
#[derive(Clone, Debug, Default)]
pub struct Ways {
    pub stretch: Range<usize>,
    /// What is said over them.
    pub heading: String,
    pub ways: Vec<Way>,
}

/// What a box offered in the pass before.
#[derive(Clone, Default)]
struct Offered {
    count: usize,
    /// Whether the way lit would change what is typed: the key that confirms is the box's own
    /// where it wouldn't.
    takes: bool,
}

/// A box that offers ways to go on, as a pass begins: the keys that are the list's are taken
/// before the box sees them.
pub struct GoingOn {
    id: Id,
    offers: bool,
    asked: bool,
    confirmed: bool,
    moved: isize,
}

impl GoingOn {
    pub fn begin(ui: &Ui, id: Id) -> GoingOn {
        let offered = offered_by(ui, id);
        let offers = offered.count > 0;
        let moved = isize::from(offers && pressed(ui, Key::ArrowDown))
            - isize::from(offers && pressed(ui, Key::ArrowUp));
        let confirmed =
            offered.takes && ui.input_mut(|input| input.consume_shortcut(&keys::CONFIRM));
        GoingOn {
            id,
            offers,
            asked: false,
            confirmed,
            moved,
        }
    }

    /// As [`Self::begin`], for a box of one line that holds `typed` and lists everything that can
    /// stand at its caret once the down key asks. It does until something is typed, or until the
    /// key that cancels closes the list and leaves the box as it is.
    pub fn begin_asked(ui: &Ui, id: Id, typed: &str) -> GoingOn {
        let asked_id = id.with("asked");
        let has_keys = ui.memory(|memory| memory.has_focus(id));
        let asked: Option<String> = ui.data(|data| data.get_temp(asked_id));
        let mut asked = has_keys && asked.as_deref() == Some(typed);
        let offers = offered_by(ui, id).count > 0;
        if asked && offers && pressed(ui, keys::CANCEL.logical_key) {
            asked = false;
        } else if has_keys && !offers && pressed(ui, Key::ArrowDown) {
            asked = true;
        }
        ui.data_mut(|data| {
            if asked {
                data.insert_temp(asked_id, typed.to_owned());
            } else {
                data.remove::<String>(asked_id);
            }
        });
        GoingOn {
            asked,
            ..GoingOn::begin(ui, id)
        }
    }

    /// Whether the key that moves on is the list's and not the page's.
    pub fn holds_keys(&self) -> bool {
        self.offers
    }

    /// The keys that are the box's while it has the keyboard, and would else take it away: the one
    /// that moves on while a list is there, and the one that cancels while that closes the list.
    pub fn keys(&self) -> EventFilter {
        EventFilter {
            tab: self.offers,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: self.asked,
        }
    }

    /// Whether everything that can stand at the caret is asked for.
    pub fn asked(&self) -> bool {
        self.asked
    }

    /// Lists `ways` by the box, `shown` as it was drawn, and types the one taken into `draft`.
    pub fn end(self, ui: &Ui, shown: &Response, draft: &mut String, ways: &Ways) {
        let id = self.id;
        if let Some(way) = self.taken(ui, shown, draft, ways) {
            let way = &ways.ways[way];
            let before = draft[..ways.stretch.start].chars().count();
            draft.replace_range(ways.stretch.clone(), &way.types);
            input::caret_to(ui.ctx(), id, before + way.types.chars().count());
        }
    }

    /// Lists `ways` by the box, `shown` as it was drawn while it holds `draft`: the place of the one
    /// taken, which is the first until the arrows light another while the text stays as typed.
    pub fn taken(self, ui: &Ui, shown: &Response, draft: &str, ways: &Ways) -> Option<usize> {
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
            return None;
        }
        let lit_id = id.with("lit");
        let kept: Option<(String, usize)> = ui.data(|data| data.get_temp(lit_id));
        let lit = kept.filter(|(of, _)| of == draft).map_or(0, |(_, lit)| lit);
        let lit = lit
            .saturating_add_signed(self.moved)
            .min(ways.ways.len() - 1);
        ui.data_mut(|data| data.insert_temp(lit_id, (draft.to_owned(), lit)));
        let texts: Vec<String> = ways.ways.iter().map(Way::text).collect();
        let listed = ways.ways.iter().zip(&texts).map(|(way, text)| Suggestion {
            text,
            detail: &way.means,
            muted: false,
            drawn: match &way.listed {
                WayListed::Words(_) => None,
                WayListed::Signature(signature) => Some(signature as &dyn DrawnSuggestion),
            },
        });
        let listed: Vec<Suggestion> = listed.collect();
        let field = float::on_screen(ui.ctx(), shown.layer_id, shown.rect);
        let pressed_on = suggestions(ui.ctx(), list, field, &ways.heading, &listed, lit);
        let moves_on = pressed(ui, Key::Tab);
        let mut takes = ways.ways[lit].types != draft[ways.stretch.clone()];
        let taken = pressed_on.or((moves_on || self.confirmed).then_some(lit));
        if taken.is_some() {
            ui.ctx().request_repaint();
            takes = false;
        }
        let offered = Offered {
            count: ways.ways.len(),
            takes,
        };
        ui.data_mut(|data| data.insert_temp(offered_id, offered));
        taken
    }
}

/// Where the caret of the box `id` stands in `draft`, as a byte of it: at its end before the box
/// has one.
pub fn caret_in(ui: &Ui, id: Id, draft: &str) -> usize {
    let caret = input::caret(ui.ctx(), id).unwrap_or(usize::MAX);
    let at = draft.char_indices().nth(caret);
    at.map_or(draft.len(), |(at, _)| at)
}

fn offered_by(ui: &Ui, id: Id) -> Offered {
    let offered: Option<Offered> = ui.data(|data| data.get_temp(id.with("offered")));
    let has_keys = ui.memory(|memory| memory.has_focus(id));
    offered.filter(|_| has_keys).unwrap_or_default()
}

fn pressed(ui: &Ui, key: Key) -> bool {
    ui.input_mut(|input| input.consume_key(Modifiers::NONE, key))
}
