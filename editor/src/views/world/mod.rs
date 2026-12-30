//! The pages of what land and air are made of: a terrain, a liquid and a weather. Each kind says
//! what its page begins with, what waits to be added by name, and which of its fields it draws
//! itself.

pub(crate) mod areas;
mod liquid;
pub(crate) mod run;
mod spells;
mod terrain;
pub(crate) mod weather;
pub(crate) mod words;

use engine::core::content::ContentFile;
use engine::systems::area::terrain::TerrainDef;
use engine::systems::area::weather::WeatherDef;
use engine::systems::liquid::LiquidDef;
use serde_json::Value;
use ui::controls;
use ui::egui::{self, Ui};
use ui::menu;
use ui::menu::SteadyPopup;

use crate::forms::{FieldOf, LaidFields, PageTerms};
use crate::project::Project;
use crate::schema;

/// What the page of a thing of `table` knows of its fields, where it is a terrain, a liquid or a
/// weather: `value` is what it has, and `laid` tells which of its files states each of its values.
pub(crate) fn terms_of(
    project: &Project,
    table: &str,
    value: &Value,
    laid: Option<&LaidFields>,
) -> Option<PageTerms> {
    match table {
        TerrainDef::TABLE => Some(terrain::terms()),
        LiquidDef::TABLE => Some(liquid::terms(project, value, laid)),
        WeatherDef::TABLE => Some(weather::terms()),
        _ => None,
    }
}

/// Whether the list of the things of `table` says a line under each name.
pub(crate) fn tells_in_lists(table: &str) -> bool {
    table == WeatherDef::TABLE
}

/// What its list says under the name of the thing of `table` at `path`: how many spells a weather
/// turns through.
pub(crate) fn told_in_lists(project: &Project, table: &str, path: &str) -> Option<String> {
    if table != WeatherDef::TABLE {
        return None;
    }
    let weather = project.read::<WeatherDef>(path).ok()?;
    Some(ui::words::counted(weather.spells.len(), "spell"))
}

/// The field `name` of the thing `shape` describes.
fn field_of<'s>(shape: &'s Value, name: &'s str) -> FieldOf<'s> {
    FieldOf {
        name,
        schema: schema::property(shape, name),
        required: schema::required(shape).contains(&name),
    }
}

/// The hour of the game's day a preview is lit at, picked among the day's hours.
pub(crate) fn hour_of_day(ui: &mut Ui, hour: &mut f32) {
    let said = format!("Hour: {:02}:00", hour.round() as u32 % 24);
    let button = controls::dropdown(ui, said);
    egui::Popup::menu(&button).show_steady(|ui| {
        menu::list(260.0).show(ui, |ui| {
            for at in 0..24_u8 {
                let lit = hour.round() as u8 % 24 == at;
                if ui.selectable_label(lit, format!("{at:02}:00")).clicked() {
                    *hour = f32::from(at);
                    ui.close();
                }
            }
        });
    });
}
