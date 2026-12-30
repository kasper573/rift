//! Which list a new thing goes into: the line that makes it says one, and the others are asked for
//! in the place of what the picker lists.

use ui::controls;
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, Rect, Ui, Vec2};
use ui::face;
use ui::find::Sought;
use ui::input;
use ui::menu;

use crate::forms::plain_pointer;
use crate::keymap::EditorKey;
use crate::memories::{self, HomeOffer};
use crate::project::Project;
use crate::shown::{self, ShownPicker, ShownPickerRow};

/// How much of a list's name the line that makes a new thing has room for.
pub(super) const LONGEST: usize = 22;

/// The list picked in the picker `id`, or the first of the `offers`.
pub(super) fn picked(ui: &Ui, offers: &[HomeOffer], id: egui::Id) -> Option<HomeOffer> {
    let picked = ui.data(|data| data.get_temp(home_of(id)));
    picked.or_else(|| offers.first().cloned())
}

pub(super) fn ask(ui: &Ui, id: egui::Id) {
    ui.data_mut(|data| data.insert_temp(asks(id), true));
    ui.ctx().request_repaint();
}

pub(super) fn asked(ui: &Ui, id: egui::Id) -> bool {
    ui.data(|data| data.get_temp(asks(id))).unwrap_or(false)
}

pub(super) fn forget(ui: &Ui, id: egui::Id) {
    ui.data_mut(|data| data.remove::<HomeOffer>(home_of(id)));
    leave(ui, id);
}

/// Goes back to what the picker lists.
fn leave(ui: &Ui, id: egui::Id) {
    ui.data_mut(|data| {
        data.remove::<bool>(asks(id));
        data.remove::<bool>(names(id));
        data.remove::<usize>(lit_of(id));
    });
    clear_draft(ui, typed_in(id));
    ui.ctx().request_repaint();
}

/// The lists `offers` tells of and, for a new one, the box its name is typed in: picking one goes
/// back to what the picker `id` at `path` lists.
pub(super) fn choose(
    ui: &mut Ui,
    project: &Project,
    offers: &[HomeOffer],
    path: &str,
    id: egui::Id,
) {
    let naming = ui.data(|data| data.get_temp(names(id))).unwrap_or(false);
    let mut typed = draft_of(ui, typed_in(id)).unwrap_or_default();
    let hint = if naming {
        "The new list's name"
    } else {
        "Filter lists"
    };
    let search = menu::search_box(ui, &mut typed, hint);
    input::default_focus(ui, &search);
    if search.changed() {
        set_draft(ui, typed_in(id), &typed);
        ui.data_mut(|data| data.remove::<usize>(lit_of(id)));
    }
    let typed = typed.trim();
    let needle = typed.to_lowercase();
    let called = |offer: &&HomeOffer| offer.title.to_lowercase() == needle;
    let mut lines: Vec<HomeLine> = match (naming, offers.iter().find(called)) {
        (true, Some(there)) => vec![HomeLine::Offer(there.clone())],
        (true, None) => Vec::new(),
        (false, _) => Sought::of(typed)
            .best_first(offers.iter().map(|offer| offer.title.as_str()))
            .into_iter()
            .map(|place| HomeLine::Offer(offers[place].clone()))
            .collect(),
    };
    if lines.is_empty() && !typed.is_empty() {
        lines.push(HomeLine::Offer(HomeOffer::new_list(project, typed)));
    } else if !naming {
        lines.push(HomeLine::NewList);
    }
    let known = ui.data(|data| data.get_temp::<usize>(lit_of(id)));
    let mut lit = known.unwrap_or(0).min(lines.len().saturating_sub(1));
    let (step, enter, escape) = ui.input(|input| {
        (
            EditorKey::Move.arrow(input).map(|[_, step]| step),
            EditorKey::Confirm.pressed(input),
            EditorKey::Cancel.pressed(input),
        )
    });
    if let Some(step) = step {
        lit = lit
            .saturating_add_signed(step as isize)
            .min(lines.len().saturating_sub(1));
        ui.data_mut(|data| data.insert_temp(lit_of(id), lit));
    }
    ui.add_space(2.0);
    let mut told = Vec::new();
    let mut pressed = None;
    menu::list(super::LIST_HEIGHT)
        .across()
        .id_salt(id.with("homes"))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (at, home) in lines.iter().enumerate() {
                let title = home.title();
                let line = line(ui, title, at == lit);
                if line.clicked() {
                    pressed = Some(at);
                }
                if step.is_some() && at == lit {
                    line.scroll_to_me(None);
                }
                told.push(told_as(title, at == lit, line.rect));
            }
        });
    tell(ui, (path, typed), search.rect, told);
    match pressed.or(enter.then_some(lit)).map(|at| lines.get(at)) {
        Some(Some(HomeLine::Offer(offer))) => {
            ui.data_mut(|data| data.insert_temp(home_of(id), offer.clone()));
            leave(ui, id);
        }
        Some(Some(HomeLine::NewList)) => {
            ui.data_mut(|data| {
                data.insert_temp(names(id), true);
                data.remove::<usize>(lit_of(id));
            });
            clear_draft(ui, typed_in(id));
            search.request_focus();
        }
        Some(None) | None if escape => leave(ui, id),
        Some(None) | None => {}
    }
}

/// A line of the lists to pick among.
enum HomeLine {
    Offer(HomeOffer),
    NewList,
}

impl HomeLine {
    fn title(&self) -> &str {
        match self {
            HomeLine::Offer(offer) => &offer.title,
            HomeLine::NewList => memories::NEW_LIST,
        }
    }
}

fn line(ui: &mut Ui, title: &str, lit: bool) -> egui::Response {
    let size = Vec2::new(ui.available_width(), super::LINE);
    ui.add(controls::lit_line(lit, face::body(title)).min_size(size))
}

fn told_as(name: &str, lit: bool, rect: Rect) -> ShownPickerRow {
    ShownPickerRow {
        group: None,
        name: name.to_owned(),
        apart: None,
        file: None,
        lit,
        rect,
    }
}

fn tell(ui: &Ui, (path, typed): (&str, &str), search: Rect, rows: Vec<ShownPickerRow>) {
    if !shown::probed(ui.ctx()) {
        return;
    }
    let picker = ShownPicker {
        pointer: plain_pointer(path),
        rect: ui.min_rect(),
        search,
        typed: typed.to_owned(),
        new: None,
        groups: Vec::new(),
        rows,
    };
    shown::picker(ui.ctx(), picker);
}

fn home_of(id: egui::Id) -> egui::Id {
    id.with("home")
}

fn asks(id: egui::Id) -> egui::Id {
    id.with("asks for a home")
}

fn names(id: egui::Id) -> egui::Id {
    id.with("names a new list")
}

fn lit_of(id: egui::Id) -> egui::Id {
    id.with("lit home")
}

fn typed_in(id: egui::Id) -> egui::Id {
    id.with("home search")
}
