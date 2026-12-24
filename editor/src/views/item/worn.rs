//! The worn page of an item worn in a slot: every body it has a look for, and each that takes that
//! look over from the one it is based on, standing side by side with the item on over what it wears
//! of itself.

use std::collections::BTreeMap;

use engine::core::content::Content;
use engine::core::geometry::Capsule;
use engine::core::math::Offset;
use engine::core::render::WorldPlace;
use engine::core::units::Meters;
use engine::systems::actor::appearance;
use engine::systems::actor::{ActorModel, Appearance, BodyDef, BodyId, LookDef, LookRow};
use engine::systems::area::Pictured;
use engine::systems::item::{ItemDef, ItemId, Wear};
use ui::egui::{self, Ui, Vec2};
use ui::{chip, face, form, theme};

use crate::app::Editor;
use crate::names::in_words;
use crate::views::area::viewport::StandingActor;
use crate::views::stage::{self, StageState};

/// The worn page's stage, framed for the bodies it first shows.
#[derive(Default)]
pub struct WornView {
    pub stage: Option<StageState>,
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        form::hint(ui, "The stage stands once the content loads.");
        return;
    };
    let Some(item) = content.by_path::<ItemDef>(key) else {
        form::hint(
            ui,
            "It shows here once what is wrong with the item is mended.",
        );
        return;
    };
    let Some(Wear::Worn { looks, .. }) = item.get(&content).wear(&content) else {
        return;
    };
    if looks.is_empty() {
        form::hint(
            ui,
            "Add a look under Worn look for each body that should show the item. Without one it \
             counts all the same and is never drawn.",
        );
        return;
    }
    let bodies = shown_on(&content, looks);
    if bodies.is_empty() {
        form::hint(ui, "It shows here once a body it has a look for loads.");
        return;
    }
    stand(editor, ui, key, &content, &bodies, item);
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .id_salt(("worn", key))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for look in looks {
                laid(ui, &content, look);
            }
        });
}

/// The bodies `looks` have for, and those based on them that no look is for.
fn shown_on(content: &Content, looks: &[LookDef]) -> Vec<BodyId> {
    let table = content.table::<BodyDef>();
    let laid = looks.iter().filter_map(|look| look.laid(content));
    let own: Vec<BodyId> = laid.map(|laid| laid.body).collect();
    let taken_over = |id: &BodyId| table.based_on(*id).is_some_and(|base| own.contains(&base));
    let shown = table.ids().filter(|id| own.contains(id) || taken_over(id));
    shown
        .filter(|id| ActorModel::loaded(content, *id).is_some())
        .collect()
}

/// `bodies` side by side, each wearing `item`.
fn stand(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    content: &Content,
    bodies: &[BodyId],
    item: ItemId,
) {
    let models = bodies.iter().map(|body| ActorModel::get(content, *body));
    let apart = models
        .clone()
        .map(|model| model.hitbox().radius.0)
        .fold(0.4, f64::max)
        * 2.5;
    let tall = models
        .map(|model| model.hitbox().height.0)
        .fold(1.0, f64::max);
    let across = apart * bodies.len() as f64;
    let size = Vec2::new(
        ui.available_width(),
        (ui.available_height() * 0.62).max(200.0),
    );
    let mut state = editor
        .views
        .item
        .view_mut(key)
        .worn
        .stage
        .take()
        .unwrap_or_else(|| {
            StageState::framing_body(Capsule {
                radius: Meters(across / 2.0),
                height: Meters(tall),
            })
        });
    let turntable = stage::turntable(
        editor,
        ui,
        &format!("worn:{key}"),
        size,
        &mut state,
        Pictured::Stage,
    );
    editor.views.item.view_mut(key).worn.stage = Some(state);
    let Some(turntable) = turntable else {
        return;
    };
    let worn = match item.get(content).wear(content) {
        Some(Wear::Worn { slot, .. }) => BTreeMap::from([(slot.clone(), item)]),
        _ => BTreeMap::new(),
    };
    let middle = (bodies.len() - 1) as f64 / 2.0;
    let cast = bodies.iter().enumerate().map(|(index, body)| {
        let model = ActorModel::get(content, *body);
        let look = appearance::look(content, &Appearance::of(*body), &worn);
        let aside = Offset::<Meters>::new((index as f64 - middle) * apart, 0.0);
        let stands = stage::standing(
            model,
            model.dressed(&look),
            Some(stage::model_idle_clip(model)),
            None,
            Vec::new(),
            Vec::new(),
        );
        StandingActor {
            place: WorldPlace::at(stage::center() + aside, Meters(0.0)),
            ..stands
        }
    });
    let cast = cast.collect();
    turntable.stand(editor, ui, cast, stage::StageLight::default());
}

/// What the look lays over a body: each piece with what it covers and hides, and the colours it
/// paints them in over the wearer's.
fn laid(ui: &mut Ui, content: &Content, look: &LookDef) {
    let shared = look.based_on.map(|id| id.get(content) as &LookRow);
    let Some(over) = look.laid(content) else {
        return;
    };
    ui.label(face::small_faint(match shared {
        Some(shared) => format!("{}, as {}", over.body.name(content), shared.name),
        None => over.body.name(content).to_owned(),
    }));
    let def = over.body.get(content);
    egui::Grid::new(("worn-laid", over.body.raw()))
        .num_columns(3)
        .spacing(Vec2::new(12.0, 4.0))
        .show(ui, |ui| {
            for key in &over.wears {
                let piece = def.pieces().find(|(_, known, _)| *known == key);
                let Some((group, _, piece)) = piece else {
                    continue;
                };
                let group = &def.wardrobe[group];
                let covers = piece.covers.as_ref().unwrap_or(&group.covers);
                let hides = piece.hides.as_ref().unwrap_or(&group.hides);
                ui.label(face::mono(key.as_str()).size(13.0));
                ui.label(theme::muted(format!("covers {}", words(covers))));
                ui.label(theme::muted(if hides.is_empty() {
                    String::new()
                } else {
                    format!("hides {}", words(hides))
                }));
                ui.end_row();
            }
        });
    if over.colours.is_empty() {
        ui.label(theme::faint("painted in the wearer's colours").size(12.0));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(theme::muted("paints"));
        for (paint, colour) in &over.colours.0 {
            chip::swatch(ui, in_words(paint.as_str()), (*colour).into());
        }
    });
}

fn words(regions: &[engine::systems::actor::skeleton::BodyRegion]) -> String {
    let names: Vec<String> = regions
        .iter()
        .map(|region| in_words(region.as_str()))
        .collect();
    if names.is_empty() {
        "nothing".to_owned()
    } else {
        names.join(", ").to_lowercase()
    }
}
