//! How strong a status is and how long it lasts, which whoever gives it says: what one of those
//! who do comes to on its page, worked out and never typed.

use std::collections::BTreeMap;

use bevy::prelude::{Entity, World};
use engine::core::content::Content;
use engine::core::script::{
    Behaving, BehavingRow, Facts, Formula, Named, NodeDoes, Stands, StepDef, ValueType, Vocabulary,
    condition, lower_formula,
};
use engine::core::units::Seconds;
use engine::systems::GameSettings;
use engine::systems::area::steps::WhenStarted;
use engine::systems::combat::steps::{BlowType, DamageStep};
use engine::systems::item::ItemDef;
use engine::systems::player::ClientId;
use engine::systems::player::snapshot::CharacterSnapshot;
use engine::systems::skill::SkillDef;
use engine::systems::stat::Vital;
use engine::systems::status::aspect::beats_within;
use engine::systems::status::steps::{ApplyStep, Every, LastsFor, WhenEnded};
use engine::systems::status::{self, Applied, StatusEffectDef, StatusEffectId};
use ui::egui::Ui;
use ui::field::{self, Beside, Choice};
use ui::glyph::{self, Mark};
use ui::{controls, face, ink, sheet};

use super::ranks::{SkillUser, by_rank, scene};
use crate::expression::result_typed;
use crate::forms::{self, FormAction, FormCx, Standing};
use crate::landing::PagePlace;
use crate::names::called;
use crate::stage::live;

const TITLE: &str = "How strong, how long";
const GIVER: f32 = 180.0;

/// Those who give each status whose page was shown, as the game loaded last.
#[derive(Default)]
pub(crate) struct StatusGivers {
    generation: u64,
    of: BTreeMap<String, Givers>,
}

struct Givers {
    all: Vec<Giver>,
    picked: usize,
}

struct Giver {
    path: String,
    step: ApplyStep,
    by_skill: bool,
    /// What it comes to, once that was asked for.
    comes_to: Option<Told>,
}

#[derive(Clone)]
struct Told {
    says: String,
    /// What it all adds up to, where that can be told before it is given.
    in_all: Option<String>,
}

/// What giving a status once comes to.
struct Given {
    power: f64,
    /// None for one that lasts until something ends it.
    lasts: Option<Seconds>,
    /// What is taken in all, each sort of it by its name.
    takes: Option<Vec<(String, f64)>>,
}

/// Draws the part on the page of a status that a skill or an item gives.
pub(super) fn show(ui: &mut Ui, cx: &mut FormCx) {
    let (Some(content), Some(key)) = (cx.content.clone(), cx.row_key.clone()) else {
        return;
    };
    let Some(status) = content.by_path::<StatusEffectDef>(&key) else {
        return;
    };
    let known = &mut cx.state.given;
    if known.generation != cx.project.content_generation {
        let picked = std::mem::take(&mut known.of);
        known.generation = cx.project.content_generation;
        known.of = picked
            .into_iter()
            .map(|(status, givers)| (status, givers.path_picked()))
            .filter_map(|(path, picked)| {
                let status = content.by_path::<StatusEffectDef>(&path)?;
                Some((path, Givers::of(&content, status, picked.as_deref())))
            })
            .collect();
    }
    let givers = (known.of)
        .entry(key)
        .or_insert_with(|| Givers::of(&content, status, None));
    let Some(giver) = givers.all.get_mut(givers.picked) else {
        return;
    };
    let told = match &giver.comes_to {
        Some(told) => told.clone(),
        None => giver.told(&content, status),
    };
    giver.comes_to = Some(told.clone());
    let (path, at) = (giver.path.clone(), givers.picked);
    let names: Vec<String> = (givers.all.iter())
        .map(|giver| called(cx.project, &giver.path))
        .collect();
    let mut picked = None;
    let top = ui.cursor().min;
    sheet::section(ui, TITLE);
    cx.heading(TITLE, top);
    ui.horizontal_wrapped(|ui| {
        ui.set_min_height(controls::CONTROL_HEIGHT);
        if names.len() > 1 {
            let choice = |name| Choice {
                title: name,
                about: None,
            };
            let choices: Vec<Choice> = names.iter().map(|name| choice(name.as_str())).collect();
            let shown = face::body(&names[at]);
            picked = field::dropdown(ui, "Given by", shown, GIVER, &choices, Some(at)).1;
        } else {
            ui.label(face::body(&names[at]));
        }
        let ends = if told.in_all.is_some() { ":" } else { "" };
        ui.label(face::body(format!("{}{ends}", told.says)));
        if let Some(in_all) = &told.in_all {
            ui.label(face::bold(in_all));
        }
        let open = format!("Open {}", names[at]);
        let arrow = glyph::button(ui, Mark::Arrow, 14.0, ink::INK2, &open);
        cx.leads(&arrow, || {
            FormAction::OpenPlace(PagePlace {
                file: path.clone(),
                pointer: String::new(),
            })
        });
    });
    let whole = match &told.in_all {
        Some(in_all) => format!("{}: {in_all}", told.says),
        None => told.says,
    };
    let stands = Standing::Inherited {
        from: "worked out".to_owned(),
        off: false,
    };
    let said = format!("{}: {whole}", names[at]);
    let told = (TITLE, &stands, "#given");
    forms::tell_field(ui, cx, told, Some(said), top, Beside::default());
    if let Some(picked) = picked
        && let Some(givers) = cx
            .row_key
            .as_ref()
            .and_then(|key| cx.state.given.of.get_mut(key))
    {
        givers.picked = picked;
    }
}

impl Givers {
    /// The skills and the items that give `status`, the one at the path `picked` picked where it
    /// still does.
    fn of(content: &Content, status: StatusEffectId, picked: Option<&str>) -> Givers {
        let mut all = giving::<SkillDef>(content, status, true);
        all.extend(giving::<ItemDef>(content, status, false));
        let picked = all
            .iter()
            .position(|giver| Some(giver.path.as_str()) == picked);
        Givers {
            all,
            picked: picked.unwrap_or_default(),
        }
    }

    fn path_picked(&self) -> Option<String> {
        self.all.get(self.picked).map(|giver| giver.path.clone())
    }
}

fn giving<Row: BehavingRow>(
    content: &Content,
    status: StatusEffectId,
    by_skill: bool,
) -> Vec<Giver> {
    let gives = |step: &&ApplyStep| matches!(step.status, Named::Thing(it) if it == status);
    let rows = content.ids::<Row>();
    rows.filter_map(|row| {
        let script = row.get(content).behaviour().script?;
        let mut steps = script.nodes.values().filter_map(|node| step_of(&node.does));
        Some(Giver {
            path: row.path(content).to_owned(),
            step: steps.find(gives)?.clone(),
            by_skill,
            comes_to: None,
        })
    })
    .collect()
}

fn step_of<S: StepDef>(does: &NodeDoes) -> Option<&S> {
    match does {
        NodeDoes::Step(step) => step.downcast_ref(),
        NodeDoes::Trigger(_) => None,
    }
}

impl Giver {
    /// What its step comes to for a new character who uses it: at each rank of a skill.
    fn told(&self, content: &Content, status: StatusEffectId) -> Told {
        let given = if self.by_skill {
            by_a_skill(content, status, &self.path, &self.step)
        } else {
            by_an_item(content, status, &self.path, &self.step).map(|given| vec![given])
        };
        given.and_then(|given| said(&given)).unwrap_or(Told {
            says: "how strong and for how long is known only as it is given".to_owned(),
            in_all: None,
        })
    }
}

fn by_a_skill(
    content: &Content,
    status: StatusEffectId,
    path: &str,
    step: &ApplyStep,
) -> Option<Vec<Given>> {
    let mut user = SkillUser::in_scene(content, path)?;
    let holder = user.target.unwrap_or(user.actor);
    let skill = content.by_path::<SkillDef>(path)?;
    let ranks = user.ranks(content).into_iter();
    ranks
        .map(|rank| {
            user.learn(rank);
            let by = Behaving::of_row(content, skill, Facts::default());
            let people = (user.actor, holder);
            given(&mut user.world, &by, people, status, step)
        })
        .collect()
}

fn by_an_item(
    content: &Content,
    status: StatusEffectId,
    path: &str,
    step: &ApplyStep,
) -> Option<Given> {
    let item = content.by_path::<ItemDef>(path)?;
    let settings = content.built::<GameSettings>();
    let (mut world, start) = scene(content);
    let snapshot = CharacterSnapshot::of_def(content, "Giver", &settings.player);
    let user = live::join(&mut world, snapshot, start, ClientId(1)).ok()?;
    let by = Behaving::of_row(content, item, Facts::default());
    given(&mut world, &by, (user.actor, user.actor), status, step)
}

/// What `step` of the thing `by` comes to once `giver` gives `holder` the status by it.
fn given(
    world: &mut World,
    by: &Behaving,
    (giver, holder): (Entity, Entity),
    status: StatusEffectId,
    step: &ApplyStep,
) -> Option<Given> {
    let power = match &step.power {
        Some(power) => worked_out(world, by, giver, power)?,
        None => 1.0,
    };
    let lasts = match &step.r#for {
        LastsFor::Seconds(seconds) => Some(Seconds(worked_out(world, by, giver, seconds)? as f32)),
        LastsFor::UntilRemoved => None,
    };
    let took = status::apply_by(world, holder, Some(giver), status, power as f32, lasts);
    if !matches!(took, Applied::Took) {
        return None;
    }
    Some(Given {
        power,
        lasts,
        takes: lasts.and_then(|lasts| taken_in_all(world, by.content, holder, status, lasts)),
    })
}

/// What `status`, held by `holder` for `lasts`, takes of them in all: none where what it takes
/// depends on more than the time that goes by.
fn taken_in_all(
    world: &World,
    content: &Content,
    holder: Entity,
    status: StatusEffectId,
    lasts: Seconds,
) -> Option<Vec<(String, f64)>> {
    let does = status.get(content).behaviour();
    let of = Behaving::of_row(content, status, Facts::default());
    if !does.routines.is_empty() {
        return None;
    }
    let mut in_all: Vec<(String, f64)> = Vec::new();
    let Some(script) = &does.script else {
        return Some(in_all);
    };
    for (key, trigger) in script.triggers() {
        let mut blows: Vec<&DamageStep> = Vec::new();
        let mut always = true;
        for (at, node) in script.nodes.iter() {
            if at == key || !script.reached_from(key).contains(at) {
                continue;
            }
            blows.extend(step_of::<DamageStep>(&node.does));
            // Whether what comes after a node that leads on more ways than one is done depends on
            // more than time.
            always &= node.leads_to().count() <= 1;
        }
        if blows.is_empty() {
            continue;
        }
        if !always || !blows.iter().all(|blow| falls_on_bearer(blow)) {
            return None;
        }
        let once = trigger.downcast_ref::<WhenStarted>().is_some()
            || trigger.downcast_ref::<WhenEnded>().is_some();
        let times = match trigger.downcast_ref::<Every>() {
            Some(every) => beats_within(every.seconds, lasts)?,
            None if once => 1,
            None => return None,
        };
        for blow in blows {
            let sort = sort_of(content, blow);
            let amount = worked_out(world, &of, holder, &blow.amount)? * times as f64;
            match in_all.iter_mut().find(|(known, _)| *known == sort) {
                Some((_, sum)) => *sum += amount,
                None => in_all.push((sort, amount)),
            }
        }
    }
    Some(in_all)
}

fn falls_on_bearer(blow: &DamageStep) -> bool {
    matches!(&*blow.who, Formula::Word(word) if Vocabulary::get().names_owner(word.name()))
}

fn sort_of(content: &Content, blow: &DamageStep) -> String {
    let typed = match blow.r#type {
        Some(BlowType::Typed(kind)) if blow.by_weapon != Some(true) => Some(kind),
        _ => None,
    };
    match (blow.takes.unwrap_or_default(), typed) {
        (Vital::Mana, _) => "mana lost".to_owned(),
        (Vital::Health, Some(kind)) => {
            format!("{} damage", kind.get(content).name.to_lowercase())
        }
        (Vital::Health, None) => "damage".to_owned(),
    }
}

fn worked_out(world: &World, of: &Behaving, whom: Entity, formula: &Formula) -> Option<f64> {
    let asked = lower_formula(of, "", formula, Stands::AsSubject, Vec::new()).ok()?;
    Some(condition::eval_of(world, of.row, whom, &asked, ValueType::Number)?.as_num())
}

/// `given`, one a rank, as the page says it.
fn said(given: &[Given]) -> Option<Told> {
    let each = |of: &dyn Fn(&Given) -> Option<String>| -> Option<(String, Option<String>)> {
        let said: Option<Vec<String>> = given.iter().map(of).collect();
        by_rank(&said?)
    };
    let (power, power_ranks) = each(&|given| Some(result_typed(given.power)))?;
    let until_removed = given.iter().any(|given| given.lasts.is_none());
    let (lasts, lasts_ranks) = if until_removed {
        ("until removed".to_owned(), None)
    } else {
        let seconds = |given: &Given| Some(result_typed(f64::from(given.lasts?.0)));
        let (seconds, ranks) = each(&seconds)?;
        (format!("for {seconds} s"), ranks)
    };
    let mut ranks = power_ranks.or(lasts_ranks);
    let sorts: Vec<&String> = (given.first()?.takes.iter().flatten())
        .map(|(sort, _)| sort)
        .collect();
    let mut sums = Vec::new();
    for (at, sort) in sorts.into_iter().enumerate() {
        let sum = |given: &Given| Some(result_typed(given.takes.as_ref()?.get(at)?.1));
        let Some((sum, of_ranks)) = each(&sum) else {
            sums.clear();
            break;
        };
        ranks = ranks.or(of_ranks);
        sums.push(format!("{sum} {sort}"));
    }
    let mut says = format!("power {power}, {lasts}");
    let mut in_all = (!sums.is_empty()).then(|| format!("{} in all", ui::words::join_and(&sums)));
    if let Some(ranks) = ranks {
        let end = in_all.as_mut().unwrap_or(&mut says);
        end.push_str(&format!(" {ranks}"));
    }
    Some(Told { says, in_all })
}
