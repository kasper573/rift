use engine::systems::area::AreaModuleKind;
use ui::controls;
use ui::egui;
use ui::egui::{Color32, FontId, Rect, Response, RichText, Sense, Ui, Vec2};
use ui::glyph;
use ui::ink;

use crate::app::Editor;
use crate::findings;
use crate::icons::{self, IconTone, KindFamily, KindIcon};
use crate::keymap::EditorKey;

pub(crate) fn shortcut_button<'a>(
    label: impl Into<egui::WidgetText>,
    key: EditorKey,
) -> egui::Button<'a> {
    egui::Button::new(label).shortcut_text(key.name())
}

/// A line of a list to pick from, reading `label` after a kind's icon.
pub(crate) fn kind_option(ui: &mut Ui, kind: KindIcon, label: &str, selected: bool) -> Response {
    let id = ui.id().with(("kind option", label));
    let button = controls::lit_line(
        selected,
        (egui::Atom::custom(id, Vec2::splat(KIND_ICON)), label),
    );
    let laid = button.atom_ui(ui);
    paint_kind(ui, kind, id, laid)
}

/// What stands for a kind: a file kind's icon, or the lettered badge of a module kind.
#[derive(Clone, Copy)]
pub(crate) enum KindMark {
    Icon(KindIcon),
    Badge(Badge),
}

impl KindMark {
    fn paint(self, painter: &egui::Painter, rect: Rect) {
        match self {
            KindMark::Icon(icon) => icon.paint(painter, rect, IconTone::Normal),
            KindMark::Badge(badge) => paint_badge(painter, rect, badge),
        }
    }
}

const KIND_ICON: f32 = 14.0;

fn paint_kind(ui: &Ui, kind: KindIcon, id: egui::Id, laid: egui::AtomLayoutResponse) -> Response {
    if let Some(rect) = laid.rect(id) {
        let tone = if ui.is_enabled() {
            IconTone::Normal
        } else {
            IconTone::Dim
        };
        kind.paint(ui.painter(), rect, tone);
    }
    laid.response
}

const BADGE_SIZE: f32 = 16.0;

pub(crate) fn badge(ui: &mut Ui, badge: Badge) {
    mark(ui, KindMark::Badge(badge));
}

/// What stands for a kind, at a badge's size.
pub(crate) fn mark(ui: &mut Ui, mark: KindMark) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(BADGE_SIZE), Sense::hover());
    mark.paint(ui.painter(), rect);
}

/// What stands for the content files of `table`: their icon.
pub(crate) fn table_mark(ui: &mut Ui, table: &str) {
    mark(ui, KindMark::Icon(icons::of_table(table)));
}

/// A letter in a coloured square, as the editor marks a kind of module or step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badge {
    pub letter: char,
    pub color: Color32,
}

impl Badge {
    /// The badge of a kind of area module.
    pub(crate) fn of_module(kind: AreaModuleKind) -> Badge {
        let (letter, color) = match kind {
            AreaModuleKind::Thing => ('T', ink::VERDIGRIS),
            AreaModuleKind::Group => ('G', ink::AZURE),
            AreaModuleKind::Life => ('N', ink::OCHRE),
            AreaModuleKind::Place => ('R', ink::AZURE),
            AreaModuleKind::Building => ('W', ink::INK2),
            AreaModuleKind::Floor => ('F', ink::INK2),
            AreaModuleKind::Wall => ('|', ink::INK2),
            AreaModuleKind::Way => ('=', ink::OCHRE),
        };
        Badge { letter, color }
    }

    /// The badge of a kind only its schema's tag names, among those of the content files of
    /// `table`: its first letter, in the colour of the table's family.
    pub(crate) fn of_tag(tag: &str, table: Option<&str>) -> Badge {
        Badge {
            letter: tag
                .chars()
                .next()
                .map_or(' ', |first| first.to_ascii_uppercase()),
            color: table
                .and_then(KindFamily::of_table)
                .map_or(ink::INK3, KindFamily::color),
        }
    }
}

fn paint_badge(painter: &egui::Painter, rect: Rect, badge: Badge) {
    painter.rect_filled(rect, 3.0, badge.color);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        badge.letter,
        FontId::monospace(rect.height() * 0.7),
        ink::CREAM,
    );
}

/// Says why the thing at `key` can't be shown, in the sentence the list of problems says of it.
pub fn unreadable(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let said = match findings::of_thing(editor, key) {
        Some(found) => format!("{}.", found.sentence()),
        None => format!("{} doesn't read.", editor.name_of(key)),
    };
    ui.horizontal_top(|ui| {
        glyph::alert(ui.painter(), ui.cursor().min + Vec2::new(8.0, 9.0), 7.0);
        ui.add_space(20.0);
        ui.add(egui::Label::new(RichText::new(said).strong()).wrap());
    });
}

/// The gutter every tab's content keeps from the tab body's edge, so views line up.
pub(crate) const VIEW_PADDING: egui::Margin = egui::Margin::symmetric(12, 8);
