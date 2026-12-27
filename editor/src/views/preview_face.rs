//! What a page's preview shows of a thing that has a card: the card, or the thing itself.

use engine::systems::probe::EditorRegion;
use ui::egui::Ui;
use ui::{field, sheet};

use crate::shell;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewFace {
    Card,
    Model,
}

const FACES: [PreviewFace; 2] = [PreviewFace::Card, PreviewFace::Model];

impl PreviewFace {
    fn label(self) -> &'static str {
        match self {
            PreviewFace::Card => "Card",
            PreviewFace::Model => "Model",
        }
    }

    /// Heads the preview with the choice between the two.
    pub(crate) fn heading(&mut self, ui: &mut Ui) {
        shell::region(ui, EditorRegion::Preview, ui.available_rect_before_wrap());
        sheet::section_with(ui, "Preview", |ui| {
            field::kind_of(ui, "Preview", &FACES, PreviewFace::label, self)
        });
    }
}
