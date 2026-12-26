use editor::app::Editor;
use editor::row_form;
use serde_json::json;
use testkit::{chain, path};
use ui::egui;

use crate::support::{self, Frames};

const WIDTH: f32 = 300.0;
const GUARD: &str = "world/areas/island/npcs/a_rather_long_named_harbour_guard";

fn open(scratch: &tempfile::TempDir) -> Editor {
    let by = path("npc", GUARD);
    let long = "A line long enough that it has to wrap to stay inside the card it is written in, twice over at least.";
    let answer = "A choice long enough that it has to wrap to stay inside its card as well.";
    let game = support::game().npc(
        GUARD,
        10.0,
        json!({
            "script": chain(json!({ "when_talked_to": { "reach": 2.0 } }), json!([
                { "dialogue": { "text": "Short.", "by": by } },
                { "dialogue": { "text": long, "by": by, "answers": [{ "label": answer }] } },
            ])),
        }),
    );
    support::open(game, scratch)
}

/// How wide `body` lays itself out when it is given [`WIDTH`], once remembered sizes settle.
fn laid_out_width(editor: &mut Editor, body: impl Fn(&mut Editor, &mut egui::Ui)) -> f32 {
    let mut frames = Frames::new(egui::vec2(900.0, 1200.0));
    support::settle(editor, |editor| {
        let mut width = 0.0;
        frames.run(Vec::new(), |ui| {
            ui.allocate_ui(egui::vec2(WIDTH, 1200.0), |ui| {
                ui.set_max_width(WIDTH);
                body(editor, ui);
                width = ui.min_rect().width();
            });
        });
        width
    })
}

#[test]
fn a_row_naming_a_long_path_fits_the_width_it_is_given() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open(&scratch);
    let width = laid_out_width(&mut editor, |editor, ui| {
        row_form::show_row(editor, ui, "npc", &path("npc", GUARD));
    });
    assert!(width <= WIDTH, "a row naming a long path: {width}");
}
