//! What is built, as it stands: a piece of a wall, a floor, a way or a house of its kind, and for a
//! material the things that are made of it.

use engine::core::content::{Content, ContentFile, table_of};
use engine::core::math::Pos;
use engine::systems::area::material::MaterialDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{BUILT_STAGE, BuiltKind, Pictured};
use engine::systems::build::{BuildingDef, FloorDef, WallDef};
use engine::systems::way::WayDef;
use ui::egui::{Ui, Vec2};
use ui::{chip, sheet, theme};

use super::grounds::{lights, stand, turntable};
use crate::app::Editor;
use crate::project::files::content_holding;
use crate::tabs::file_title;
use crate::views::stage;

/// How many of the things made of a material its page shows by name.
const NAMED: usize = 24;

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview stands once the content loads"));
        return;
    };
    let shown = match table {
        MaterialDef::TABLE => made_of(editor, ui, key),
        _ => Some(key.to_owned()),
    };
    let Some(pictured) = shown.as_deref().and_then(|path| pictured(&content, path)) else {
        ui.label(theme::muted(match table {
            MaterialDef::TABLE => "Nothing is made of it yet",
            _ => "the preview stands once it says what it is made of",
        }));
        return;
    };
    lights(editor, ui);
    let (at, across) = match pictured {
        Pictured::Prop(_) => (stage::center(), 5.0),
        _ => {
            let side = f64::from(BUILT_STAGE.width);
            let across = match pictured {
                Pictured::Built(BuiltKind::Building(_)) => 24.0,
                Pictured::Built(BuiltKind::Way(_)) => 14.0,
                _ => 11.0,
            };
            (Pos::new(side / 2.0, side / 2.0), across)
        }
    };
    let width = ui.available_width();
    let view_key = format!("preview:{}", shown.unwrap_or_default());
    let turntable = turntable(
        editor,
        ui,
        view_key,
        Vec2::new(width, (width * 0.7).min(420.0)),
        (at, across),
        pictured,
    );
    if let Some(turntable) = turntable {
        stand(editor, ui, turntable);
    }
}

/// The sample of the thing at `path`, once the game loaded it.
fn pictured(content: &Content, path: &str) -> Option<Pictured> {
    let built = match table_of(path)? {
        PropDef::TABLE => return content.by_path::<PropDef>(path).map(Pictured::Prop),
        WallDef::TABLE => BuiltKind::Wall(content.by_path::<WallDef>(path)?),
        FloorDef::TABLE => BuiltKind::Floor(content.by_path::<FloorDef>(path)?),
        WayDef::TABLE => BuiltKind::Way(content.by_path::<WayDef>(path)?),
        BuildingDef::TABLE => BuiltKind::Building(content.by_path::<BuildingDef>(path)?),
        _ => return None,
    };
    Some(Pictured::Built(built))
}

/// The things made of the material at `key` as chips to pick one by: the one picked, the first
/// until then.
fn made_of(editor: &mut Editor, ui: &mut Ui, key: &str) -> Option<String> {
    let project = editor.project.as_ref()?;
    let mut things: Vec<String> = Vec::new();
    for usage in project.usages.of_content(key) {
        let thing = content_holding(&usage.file).filter(|thing| {
            let shows = [
                PropDef::TABLE,
                WallDef::TABLE,
                FloorDef::TABLE,
                WayDef::TABLE,
                BuildingDef::TABLE,
            ];
            table_of(thing).is_some_and(|table| shows.contains(&table))
        });
        if let Some(thing) = thing.filter(|thing| things.iter().all(|known| known != thing)) {
            things.push(thing.to_owned());
        }
    }
    let state = &mut editor.views.preview.made_of;
    let picked = state.clone().filter(|picked| things.contains(picked));
    let picked = picked.or_else(|| things.first().cloned());
    sheet::section(ui, "made of it");
    ui.horizontal_wrapped(|ui| {
        for thing in things.iter().take(NAMED) {
            let on = picked.as_ref() == Some(thing);
            if chip::mode(ui, file_title(thing), on).clicked() {
                *state = Some(thing.clone());
            }
        }
        if things.len() > NAMED {
            ui.label(theme::muted(format!("and {} more", things.len() - NAMED)));
        }
    });
    picked
}
