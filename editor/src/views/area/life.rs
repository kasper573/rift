use engine::core::content::ContentFile;
use engine::core::math::{Pos, Rng};
use engine::core::script::VarValue;
use engine::core::units::Meters;
use engine::systems::area::life::{Life, LifeShare};
use engine::systems::area::{self};
use engine::systems::npc::{NpcDef, NpcModule};
use engine::systems::population::{SpawnShare, Spawns};
use engine::systems::spawner::Stocked;
use engine::systems::stat::StatKind;
use ui::chip;
use ui::egui::Ui;
use ui::form;
use ui::sheet;
use ui::theme;

use crate::forms::{FormAction, FormCx};
use crate::project::Project;
use crate::tabs::shown_path;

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

/// The entries of a scene nobody is left in once every entry `gone` names is taken out of it: the
/// rounds of `life`, which stands at `at`, or the life itself.
pub(crate) fn emptied(life: &Life, at: &str, gone: &dyn Fn(&str) -> bool) -> Vec<String> {
    let nobody = |who: &[LifeShare], at: &str| {
        !who.is_empty() && (0..who.len()).all(|index| gone(&format!("{at}/who/{index}")))
    };
    let Some(waves) = &life.waves else {
        let whole = nobody(&life.who, at).then(|| at.to_owned());
        return whole.into_iter().collect();
    };
    let rounds: Vec<String> = (waves.rounds.iter().enumerate())
        .map(|(index, round)| (format!("{at}/waves/rounds/{index}"), round))
        .filter(|(at, round)| nobody(&round.who, at))
        .map(|(at, _)| at)
        .collect();
    if !rounds.is_empty() && rounds.len() == waves.rounds.len() {
        vec![at.to_owned()]
    } else {
        rounds
    }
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
    area: &area::Area,
    stocked: &Stocked,
    seed: u64,
    holds: impl Fn(&SpawnShare) -> bool,
) -> Vec<PreviewPlace> {
    let Some(wave) = stocked.spawner.populations.first() else {
        return Vec::new();
    };
    let population = &wave.population;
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

/// A value in a line: text as it is, a place by its area and ground, a condition as it reads.
fn short_value(value: &VarValue, project: &Project) -> String {
    let text = match value {
        VarValue::Str(text) => return text.clone(),
        VarValue::Place(place) => {
            let place = crate::views::script::nodes::place_of(place);
            return format!(
                "{} {}, {}",
                project.reader().path_of(place.area).unwrap_or_default(),
                place.at.x,
                place.at.y
            );
        }
        VarValue::Integer(number) => number.to_string(),
        VarValue::Number(number) => number.to_string(),
        VarValue::Boolean(on) => on.to_string(),
        VarValue::Condition(held) => project.describe(held),
    };
    if text.chars().count() > 40 {
        format!("{}…", text.chars().take(40).collect::<String>())
    } else {
        text
    }
}
