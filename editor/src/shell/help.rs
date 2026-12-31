//! The help page: every key of the editor, under where it works, and a filter over them.

use strum::VariantArray;
use ui::egui::{self, Id, Ui};
use ui::find::Sought;
use ui::{controls, face, input, sheet, space, theme};

use crate::keymap::{EditorKey, KeyScope};

const COLUMN: f32 = 380.0;
const MOST_COLUMNS: usize = 3;

pub(super) fn show(ui: &mut Ui) {
    let id = Id::new("filter the keys");
    let mut filter = ui
        .data(|data| data.get_temp::<String>(id))
        .unwrap_or_default();
    ui.scope(|ui| {
        ui.set_max_width(COLUMN);
        input::clearable_search(ui, &mut filter, "Filter the keys", "Clear the filter");
    });
    space::group(ui);
    let needle = filter.trim().to_owned();
    ui.data_mut(|data| data.insert_temp(id, filter));
    let keys = EditorKey::VARIANTS;
    let said: Vec<String> = keys
        .iter()
        .map(|key| format!("{} {}", key.about(), key.name()))
        .collect();
    let found = Sought::of(&needle).in_order(said.iter().map(String::as_str));
    let found: Vec<EditorKey> = found.into_iter().map(|place| keys[place]).collect();
    let shown = |key: &EditorKey| found.contains(key);
    let count = ((ui.available_width() / COLUMN) as usize).clamp(1, MOST_COLUMNS);
    let columns = columns(count, &shown);
    if columns.iter().all(Vec::is_empty) {
        ui.label(theme::muted(format!("No key does '{needle}'.")));
        return;
    }
    ui.columns(count, |uis| {
        for (ui, scopes) in uis.iter_mut().zip(&columns) {
            for (scope, keys) in scopes {
                sheet::section(ui, scope.title());
                egui::Grid::new(("keys", scope.title()))
                    .num_columns(2)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        for key in keys {
                            controls::key_hint(ui, &key.cap());
                            ui.add(egui::Label::new(face::body(key.about())).wrap());
                            ui.end_row();
                        }
                    });
                space::group(ui);
            }
        }
    });
}

type ScopeKeys = (KeyScope, Vec<EditorKey>);

/// The scopes with a key `shown`, over `count` columns about as long as one another.
fn columns(count: usize, shown: &dyn Fn(&EditorKey) -> bool) -> Vec<Vec<ScopeKeys>> {
    let mut columns: Vec<(usize, Vec<ScopeKeys>)> = vec![(0, Vec::new()); count];
    for scope in KeyScope::VARIANTS {
        let keys: Vec<EditorKey> = scope.keys().filter(shown).collect();
        if keys.is_empty() {
            continue;
        }
        if let Some((rows, scopes)) = columns.iter_mut().min_by_key(|(rows, _)| *rows) {
            *rows += keys.len() + 1;
            scopes.push((*scope, keys));
        }
    }
    columns.into_iter().map(|(_, scopes)| scopes).collect()
}
