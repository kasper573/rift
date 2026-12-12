use engine::core::content::Content;
use engine::core::content::ContentFile;
use engine::core::math::{Pos, Rng};
use engine::core::units::Meters;
use engine::field;
use engine::systems::area::{self, AreaModuleKind};
use engine::systems::npc::{NpcDef, NpcModule};
use engine::systems::population::{PopulationDef, PopulationId, SpawnShare, Spawns};
use engine::systems::spawner::{Spawner, SpawnerWave, Stocked};
use engine::systems::stat::StatKind;
use ui::chip;
use ui::controls;
use ui::egui::{Align, Layout, Ui};
use ui::form;
use ui::sheet;
use ui::theme;

use super::placement::short_value;
use super::{AreaFrame, pick};
use crate::app::Editor;
use crate::forms::{self, FormAction, FormCx};
use crate::tabs::shown_path;

/// A way to open the population file a module keeps.
pub(super) fn from_population(ui: &mut Ui, cx: &mut FormCx, population: PopulationId) {
    let reader = cx.project.reader();
    let Some(path) = reader.path_of(population) else {
        return;
    };
    ui.add_space(4.0);
    if chip::colored(
        ui,
        format!("{} →", shown_path(path)),
        theme::INPUT,
        theme::CODE,
    )
    .clicked()
    {
        cx.actions.push(FormAction::OpenRow {
            table: PopulationDef::TABLE.to_owned(),
            key: path.to_owned(),
        });
    }
}

/// What the npc at `npc` brings to every module placing it: its scripts and its health, and a way
/// to open it.
pub(super) fn from_npc(ui: &mut Ui, cx: &mut FormCx, npc: &str) {
    let Ok(row) = cx.project.read::<NpcDef>(npc) else {
        return;
    };
    let reader = cx.project.reader();
    sheet::section(ui, &format!("From {}", shown_path(npc)));
    let scripts: Vec<String> = row
        .modules
        .iter()
        .filter_map(|module| match module {
            NpcModule::Script(script) => Some(script),
            _ => None,
        })
        .map(|script| {
            let named = shown_path(reader.path_of(script.script).unwrap_or_default());
            let values: Vec<String> = script
                .values
                .iter()
                .map(|(name, value)| format!("{name} {}", short_value(value, cx.project)))
                .collect();
            if values.is_empty() {
                named.to_owned()
            } else {
                format!("{named} · {}", values.join(" · "))
            }
        })
        .collect();
    form::kv_text(
        ui,
        "script",
        if scripts.is_empty() {
            "none".to_owned()
        } else {
            scripts.join(", ")
        },
    );
    if let Some(health) = row.stats.0.get(&StatKind::Health) {
        form::kv_text(ui, "health", health.to_string());
    }
    ui.add_space(4.0);
    if chip::colored(
        ui,
        format!("{} →", shown_path(npc)),
        theme::INPUT,
        theme::CODE,
    )
    .clicked()
    {
        cx.actions.push(FormAction::OpenRow {
            table: NpcDef::TABLE.to_owned(),
            key: npc.to_owned(),
        });
    }
}

/// Whether a file of `table` dragged over the map lays something that lives there.
pub(super) fn lays_table(table: &str) -> bool {
    table == PopulationDef::TABLE
}

/// A population file dragged from the content tree and let go of over the map at `ground`: a
/// lair of it there.
pub(super) fn drop_file(editor: &mut Editor, frame: &AreaFrame, key: &str, ground: Pos<Meters>) {
    pick::add_picked(
        editor,
        &frame.bundle,
        AreaModuleKind::Population,
        Some(crate::views::snap(ground, false)),
        key,
    );
}

/// Every wave of `spawner`, each under its number with the population it keeps and how many, a
/// way to take one away while others are left, and a way to add another.
pub(super) fn populations_card(
    ui: &mut Ui,
    cx: &mut FormCx,
    spawner: &mut Spawner,
    path: &str,
) -> bool {
    let mut changed = false;
    let mut remove = None;
    let alone = spawner.populations.len() == 1;
    for (index, wave) in spawner.populations.iter_mut().enumerate() {
        let wave_path = format!("{path}{}/{index}", field!(Spawner, populations));
        ui.horizontal(|ui| {
            sheet::section(ui, &format!("Population {}", index + 1));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !alone
                    && controls::remove(ui, "Remove")
                        .on_hover_text("Take this population away")
                        .clicked()
                {
                    remove = Some(index);
                }
            });
        });
        ui.push_id(("population", index), |ui| {
            changed |= forms::of_type(ui, cx, wave, &wave_path).is_some();
        });
    }
    if let Some(index) = remove {
        spawner.populations.remove(index);
        changed = true;
    }
    if controls::button(ui, "+ population")
        .on_hover_text("Another population, to take its turn after the ones before it")
        .clicked()
    {
        let copied = spawner.populations.last().copied();
        spawner.populations.extend(copied.map(|wave| SpawnerWave {
            size: wave.size.or(Some(wave.max_spawned_at_once)),
            ..wave
        }));
        changed = true;
    }
    changed
}

/// What a preview of something stocked stands, and where.
#[derive(Clone, Copy)]
pub(crate) struct PreviewPlace {
    pub what: Spawns,
    pub at: Pos<Meters>,
}

/// What a preview of `stocked` stands in `area` and where, as its first population takes its
/// turn: rolled from `seed` among the shares `holds` says the sky has now, each as likely as its
/// weight, on ground the population can live on.
pub(crate) fn preview_places(
    content: &Content,
    area: &area::Area,
    stocked: &Stocked,
    seed: u64,
    holds: impl Fn(&SpawnShare) -> bool,
) -> Vec<PreviewPlace> {
    let Some(wave) = stocked.spawner.populations.first() else {
        return Vec::new();
    };
    let population = wave.population.get(content);
    let count = wave.max_spawned_at_once;
    let mut rng = Rng::new(
        seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(count as u64),
    );
    (0..count)
        .filter_map(|_| {
            let what = population
                .draw(&mut rng, |share| f32::from(u8::from(holds(share))))?
                .of(population)
                .what;
            let ground = match what {
                Spawns::Npc { .. } => area.walk_for(true, false),
                Spawns::Resource { .. } => area.walk(),
            };
            let at = ground.random_point_within(&mut rng, stocked.ground.bounds, |at| {
                population.suits(area, &stocked.ground, at)
            })?;
            Some(PreviewPlace { what, at })
        })
        .collect()
}
