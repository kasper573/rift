use engine::core::content::ContentFile;
use engine::core::math::{Offset, Pos, Rect, Rng, Size};
use engine::core::script::{Node, ScriptDef, VarValue};
use engine::core::units::{Degrees, Meters, PerSquareKm, Seconds, Storey};
use engine::field;
use engine::systems::GameSettings;
use engine::systems::actor::Pose;
use engine::systems::area::life::{ComesBack, Life, LifeKind, LifeRound, LifeShare, RoundCount};
use engine::systems::area::{self};
use engine::systems::npc::{NpcDef, NpcModule};
use engine::systems::population::{SpawnShare, Spawns};
use engine::systems::spawner::{Stocked, WakeLife};
use engine::systems::stat::StatKind;
use ui::chip;
use ui::egui::{self, Ui};
use ui::form;
use ui::input::InputField;
use ui::sheet;
use ui::theme;

use super::draw::box_outline;
use crate::forms::{self, FormAction, FormCx};
use crate::project::Project;

/// The fields of a life, at `path` of the form: who lives, where, when they are back, and what else
/// it has. `ground` is the ground of the area it stands in, for a life that stands already: none
/// for the next one, whose gesture says where.
pub(super) fn fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    life: &mut Life,
    path: &str,
    ground: Option<Rect<Meters>>,
    next: bool,
) -> bool {
    let before = life.clone();
    let first = match life.waves {
        Some(_) => field!(Life, waves),
        None => field!(Life, who),
    };
    let mut changed = forms::of_type_only(ui, cx, life, path, &[first]).is_some();
    if !next {
        changed |= where_they_live(ui, cx, life, path, ground);
    }
    changed |= comes_back(ui, cx, life, path);

    let harvested = life
        .shares()
        .any(|(_, share)| matches!(share.what, LifeKind::Prop(_)));
    let creature = matches!(
        life.who.as_slice(),
        [LifeShare {
            what: LifeKind::Npc(_),
            ..
        }]
    );
    let stands = creature && (next || life.at.is_some());
    let mut rest = vec![field!(Life, lives_on)];
    if harvested || life.on_water {
        rest.push(field!(Life, on_water));
    }
    if stands || life.when.is_some() {
        rest.push(field!(Life, when));
    }
    if life.waves.is_none() {
        rest.push(field!(Life, waves));
    }
    changed |= forms::of_type_only(ui, cx, life, path, &rest).is_some();
    if changed {
        keep_rounds(life, &before, ground);
    }
    changed
}

/// The switch of where a life lives, with what each place of it asks.
fn where_they_live(
    ui: &mut Ui,
    cx: &mut FormCx,
    life: &mut Life,
    path: &str,
    ground: Option<Rect<Meters>>,
) -> bool {
    let now = Where::of(life);
    let mut to = now;
    ui.horizontal_wrapped(|ui| {
        for place in [Where::Here, Where::Outline, Where::Everywhere] {
            let can = match place {
                Where::Here => life.waves.is_none() && life.who.len() <= 1,
                Where::Outline => true,
                Where::Everywhere => ground.is_some(),
            };
            ui.add_enabled_ui(can || place == now, |ui| {
                if chip::mode(ui, place.says(), place == now).clicked() {
                    to = place;
                }
            });
        }
    });
    let mut changed = to != now;
    if changed {
        move_to(life, to, ground);
    }
    let mut shown = Vec::new();
    match Where::of(life) {
        Where::Here => {
            let creature = life
                .shares()
                .all(|(_, share)| matches!(share.what, LifeKind::Npc(_)));
            if creature {
                shown.extend([field!(Life, facing), field!(Life, pose)]);
            }
        }
        _ if life.waves.is_some() => {}
        Where::Everywhere => shown.push(field!(Life, per_square_km)),
        Where::Outline => {
            let thick = life.per_square_km.is_some();
            let mut by_thickness = thick;
            ui.horizontal(|ui| {
                for (says, thick_one) in [("in all", false), ("a km²", true)] {
                    if chip::mode(ui, says, thick == thick_one).clicked() {
                        by_thickness = thick_one;
                    }
                }
            });
            if by_thickness != thick {
                let area = km2(Rect::from_points(life.outline.iter().copied()));
                match life.per_square_km.take() {
                    Some(PerSquareKm(each)) => {
                        life.count = Some((f64::from(each) * area).round().max(1.0) as u32);
                    }
                    None => {
                        let count = life.count.take().unwrap_or(1);
                        life.per_square_km = Some(thickness(count, area));
                    }
                }
                changed = true;
            }
            shown.push(match life.per_square_km {
                Some(_) => field!(Life, per_square_km),
                None => field!(Life, count),
            });
        }
    }
    if !shown.is_empty() {
        changed |= forms::of_type_only(ui, cx, life, path, &shown).is_some();
    }
    changed
}

/// Where a life lives: what of its spot and its outline it states.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Where {
    Here,
    Outline,
    Everywhere,
}

impl Where {
    fn of(life: &Life) -> Where {
        match life.at {
            Some(_) => Where::Here,
            None if life.outline.is_empty() => Where::Everywhere,
            None => Where::Outline,
        }
    }

    fn says(self) -> &'static str {
        match self {
            Where::Here => "One, here",
            Where::Outline => "In this outline",
            Where::Everywhere => "Everywhere in the area",
        }
    }
}

/// Has `life` live `to`, as many as before where that says how many, and without what only the
/// place it leaves could have.
fn move_to(life: &mut Life, to: Where, ground: Option<Rect<Meters>>) {
    let middle = (life.anchor())
        .or_else(|| ground.map(|ground| ground.center()))
        .unwrap_or(Pos::new(0.0, 0.0));
    let count = life.count.take().unwrap_or(1);
    let thick = life.per_square_km.take();
    life.at = None;
    match to {
        Where::Here => {
            life.at = Some(middle);
            life.outline.clear();
        }
        Where::Outline => {
            if life.outline.is_empty() {
                life.outline = box_round(middle, ground);
            }
            if life.waves.is_none() {
                life.per_square_km = thick;
                life.count = thick.is_none().then_some(count);
            }
        }
        Where::Everywhere => {
            life.outline.clear();
            if life.waves.is_none()
                && let Some(ground) = ground
            {
                life.per_square_km = Some(thick.unwrap_or_else(|| thickness(count, km2(ground))));
            }
        }
    }
    if to != Where::Here {
        life.facing = Degrees(0.0);
        life.pose = Pose::default();
        life.storey = Storey::GROUND;
        life.when = None;
    }
}

/// How far to each side of its middle the outline reaches that a life is given.
const HALF_OUTLINE: f64 = 5.0;

/// The box a life is given round `middle`, as far as `ground` reaches.
fn box_round(middle: Pos<Meters>, ground: Option<Rect<Meters>>) -> Vec<Pos<Meters>> {
    let half = Offset::new(HALF_OUTLINE, HALF_OUTLINE);
    let round = Rect::new(
        middle - half,
        Size::new(2.0 * HALF_OUTLINE, 2.0 * HALF_OUTLINE),
    );
    let on_ground = ground.and_then(|ground| round.intersection(&ground));
    box_outline(on_ground.unwrap_or(round))
}

fn km2(ground: Rect<Meters>) -> f64 {
    ground.size.width * ground.size.height / 1_000_000.0
}

fn thickness(count: u32, km2: f64) -> PerSquareKm {
    let each = f64::from(count) / km2.max(f64::EPSILON);
    PerSquareKm(((each * 100.0).round() / 100.0).max(0.01) as f32)
}

/// Turns who lives into the first round when *Rounds* is added, and the last round back into who
/// lives when the rounds are taken off.
fn keep_rounds(life: &mut Life, before: &Life, ground: Option<Rect<Meters>>) {
    let emptied = life
        .waves
        .as_ref()
        .is_some_and(|waves| waves.rounds.is_empty());
    match (&before.waves, &mut life.waves) {
        (None, Some(waves)) if waves.rounds.is_empty() => {
            waves.rounds.push(LifeRound {
                who: std::mem::take(&mut life.who),
                count: RoundCount::Of(life.count.unwrap_or(1)),
                at_once: None,
            });
            if life.at.is_some() {
                move_to(life, Where::Outline, ground);
            }
            life.count = None;
            life.per_square_km = None;
        }
        (Some(had), now) if now.is_none() || emptied => {
            *now = None;
            let Some(last) = had.rounds.last() else {
                return;
            };
            life.who = last.who.clone();
            if !life.outline.is_empty() {
                life.count = Some(match last.count {
                    RoundCount::Of(count) => count,
                    RoundCount::Without(_) => 1,
                });
            } else if let Some(ground) = ground {
                life.per_square_km = Some(thickness(1, km2(ground)));
            }
        }
        _ => {}
    }
}

/// *Comes back after*: the game's own time in grey until the life says its own, or *never*.
fn comes_back(ui: &mut Ui, cx: &mut FormCx, life: &mut Life, path: &str) -> bool {
    let game = (cx.content.as_ref())
        .and_then(|content| content.try_built::<GameSettings>())
        .map(|settings| settings.respawn);
    let before = life.respawn;
    let alone = life.at.is_some();
    form::kv(ui, "Comes back after", |ui| {
        let id = egui::Id::new(("comes back", path));
        let mut typed = ui::draft::draft_of(ui, id).unwrap_or_else(|| match life.respawn {
            ComesBack::After(after) => forms::metres(f64::from(after.0)),
            ComesBack::AsGame | ComesBack::Never => String::new(),
        });
        let hint = match (life.respawn, game) {
            (ComesBack::AsGame, Some(game)) => {
                format!("{} s, the game's", forms::metres(f64::from(game.0)))
            }
            _ => String::new(),
        };
        let field = InputField::new(&mut typed)
            .hint(hint.as_str())
            .unit("s")
            .width(130.0)
            .show(ui);
        if field.changed() {
            ui::draft::set_draft(ui, id, &typed);
        }
        if field.lost_focus() {
            ui::draft::clear_draft(ui, id);
            let typed = typed.trim();
            if typed.is_empty() {
                if life.respawn != ComesBack::Never {
                    life.respawn = ComesBack::AsGame;
                }
            } else if let Ok(after) = typed.parse() {
                life.respawn = ComesBack::After(Seconds(after));
            }
        }
        let never = life.respawn == ComesBack::Never;
        if chip::mode(ui, "never", never).clicked() {
            ui::draft::clear_draft(ui, id);
            life.respawn = if never {
                ComesBack::AsGame
            } else {
                ComesBack::Never
            };
        }
    });
    if life.respawn == ComesBack::Never && !alone {
        ui.label(theme::muted("not while anyone keeps the ground awake").size(12.5));
    }
    life.respawn != before
}

/// What the npc at `npc` brings to every module placing it: its scripts and its health, and a way
/// to open it.
pub(super) fn from_npc(ui: &mut Ui, cx: &mut FormCx, npc: &str) {
    let Ok(row) = cx.project.read::<NpcDef>(npc) else {
        return;
    };
    let reader = cx.project.reader();
    sheet::section(
        ui,
        &format!("From {}", forms::name_of_thing(cx.project, npc)),
    );
    let scripts: Vec<String> = row
        .modules
        .iter()
        .filter_map(|module| match module {
            NpcModule::Script(script) => Some(script),
            _ => None,
        })
        .map(|script| {
            let script_path = reader.path_of(script.script).unwrap_or_default();
            let named = forms::name_of_thing(cx.project, script_path);
            let values: Vec<String> = script
                .values
                .iter()
                .map(|(name, value)| format!("{name} {}", short_value(value, cx.project)))
                .collect();
            if values.is_empty() {
                named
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
        format!("{} →", forms::name_of_thing(cx.project, npc)),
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

/// Says which scripts wake `life` by its name, each a way to its page: the line of a life that
/// waits to be woken.
pub(super) fn woken_by(ui: &mut Ui, cx: &mut FormCx, life: &Life) {
    if !life.waves.as_ref().is_some_and(|waves| waves.waits) {
        return;
    }
    let scripts: Vec<String> = match (&cx.content, &life.name) {
        (Some(content), Some(name)) => (content.table::<ScriptDef>().iter())
            .filter(|(_, script)| {
                script.nodes.values().any(|node| {
                    matches!(node, Node::Effect(effect)
                        if effect.downcast_ref::<WakeLife>().is_some_and(|wake| wake.life == *name))
                })
            })
            .map(|(script, _)| script.path(content).to_owned())
            .collect(),
        _ => Vec::new(),
    };
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if scripts.is_empty() {
            ui.label(theme::muted("Nothing wakes this yet"));
            return;
        }
        ui.label(theme::muted("Woken by"));
        for script in scripts {
            let shown = format!("{} →", forms::name_of_thing(cx.project, &script));
            if chip::colored(ui, shown, theme::INPUT, theme::CODE).clicked() {
                cx.actions.push(FormAction::OpenRow {
                    table: ScriptDef::TABLE.to_owned(),
                    key: script,
                });
            }
        }
    });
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
/// turn: one roll among the shares `holds` says the sky has now, each as likely as its weight, on
/// ground the population can live on.
pub(crate) fn preview_places(
    area: &area::Area,
    stocked: &Stocked,
    holds: impl Fn(&SpawnShare) -> bool,
) -> Vec<PreviewPlace> {
    let Some(wave) = stocked.spawner.populations.first() else {
        return Vec::new();
    };
    let population = &wave.population;
    let count = wave.max_spawned_at_once;
    let mut rng = Rng::new(count as u64);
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
