use std::cell::Cell;
use std::collections::BTreeMap;

use engine::core::content::{Content, ContentFile, FolderReader, table_of};
use engine::core::math::{Offset, Pos, Rect, Rng, Size};
use engine::core::script::{Behaviour, LoweredOwners, Node, NodeDoes, Vocabulary};
use engine::core::units::{Degrees, Meters, PerSquareKm, Seconds, Storey};
use engine::field;
use engine::systems::GameSettings;
use engine::systems::actor::Pose;
use engine::systems::area::life::{
    ComesBack, EndlessRound, Life, LifeKind, LifeRound, LifeShare, LifeWaves, RoundCount,
};
use engine::systems::area::prop::PropDef;
use engine::systems::area::{AreaDef, AreaModule, AreaReads};
use engine::systems::npc::NpcDef;
use engine::systems::population::{SpawnShare, Spawns};
use engine::systems::spawner::{Schedule, Stocked, WakeLife, WhenRoundCleared, round_named};
use engine::systems::stat::StatKind;
use ui::egui::{self, Ui};
use ui::field::{self, FieldRoom, FieldRow, FieldState};
use ui::form;
use ui::input::{InputField, NumberField};
use ui::{chip, face, sheet, space, theme};

use super::draw::box_outline;
use super::{nodes, shapes};
use crate::does;
use crate::does::wiring::{self, Wiring};
use crate::forms::{
    self, EntryAt, EntryPart, FormAction, FormChange, FormCx, ListEdit, OwnEntries, OwnLook,
    PageCategory, Standing,
};
use crate::landing::PagePlace;
use crate::picker;
use crate::project::Project;
use crate::project::files::content_holding;
use crate::scene_graph::node_pointer;
use crate::schema;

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
    let mut rounds = None;
    let mut changed = false;
    cx.in_category(
        ui,
        Some(PageCategory::titled("Creatures")),
        false,
        |ui, cx| {
            if life.waves.is_none() {
                changed |= who_lives(ui, cx, life, path).is_some();
            }
            changed |= comes_back(ui, cx, life, path);
        },
    );
    let harvested = life
        .shares()
        .any(|(_, share)| matches!(share.what, Some(LifeKind::Prop(_))));
    let creature = matches!(
        life.who.as_slice(),
        [LifeShare {
            what: Some(LifeKind::Npc(_)),
            ..
        }]
    );
    let stands = creature && (next || life.at.is_some());
    if stands || life.when.is_some() {
        changed |= forms::of_type_only(ui, cx, life, path, &[field!(Life, when)]).is_some();
    }
    if !next {
        cx.in_category(
            ui,
            Some(PageCategory::titled("Position")),
            false,
            |ui, cx| {
                changed |= where_they_live(ui, cx, life, path, ground);
            },
        );
    }
    let mut rest = vec![field!(Life, lives_on)];
    // Its rounds are all that begin its script.
    if life.waves.is_some() || life.script.is_some() {
        rest.push(field!(Life, script));
    }
    if harvested || life.on_water {
        rest.push(field!(Life, on_water));
    }
    if life.waves.is_none() {
        rest.push(field!(Life, waves));
    }
    if let Some(waves) = &mut life.waves {
        cx.in_category(ui, Some(PageCategory::titled("Waves")), false, |ui, cx| {
            let path = format!("{path}{}", field!(Life, waves));
            changed |= in_rounds(ui, cx, waves, life.name.as_deref(), &path, &mut rounds);
        });
    }
    changed |= forms::of_type_only(ui, cx, life, path, &rest).is_some();
    if let Some(edit) = rounds {
        follow_rounds(cx.project, life, edit);
    }
    if changed {
        keep_rounds(life, &before, ground);
    }
    changed
}

/// Who lives by a life without rounds.
fn who_lives(ui: &mut Ui, cx: &mut FormCx, life: &mut Life, path: &str) -> FormChange {
    // One who stands says when by itself, beside where.
    let by_the_sky = life.at.is_none();
    let who = field!(Life, who);
    let listed = format!("{path}{who}");
    call_shares(cx, &life.who, &listed);
    let come = Come::of(ui, cx, &life.who, &listed);
    let beside = match come {
        Come::Alone | Come::Alike => Beside::Nothing,
        Come::ByShare => Beside::Share,
    };
    let line = ShareLine {
        beside: &beside,
        come,
        by_the_sky,
    };
    let own = OwnEntries {
        look: beside.look(),
        draws: &mut |ui, cx, entry, at| {
            forms::as_type(ui, cx, entry, at.path, |ui, cx, share| {
                a_share(ui, cx, share, at, &line)
            })
        },
        beside_adder: None,
        edited: None,
    };
    let mut changed = forms::list_in(ui, cx, life, (path, who), own);
    changed |= how_they_come(ui, cx, &mut life.who, &listed, come);
    space::group(ui);
    changed
}

/// The rounds of the life called `name`: what holds for all of them, then a card for each. What is
/// done to the list of them is told in `edited`.
fn in_rounds(
    ui: &mut Ui,
    cx: &mut FormCx,
    waves: &mut LifeWaves,
    name: Option<&str>,
    path: &str,
    edited: &mut Option<ListEdit>,
) -> bool {
    let mut changed = forms::of_type_only(ui, cx, waves, path, &[field!(LifeWaves, waits)]);
    if waves.waits {
        woken_by(ui, cx, name);
    }
    for settled in [
        field!(LifeWaves, pause),
        field!(LifeWaves, order),
        field!(LifeWaves, again),
    ] {
        changed |= forms::of_type_only(ui, cx, waves, path, &[settled]);
    }
    space::group(ui);
    let rounds = field!(LifeWaves, rounds);
    for (at, round) in waves.rounds.iter().enumerate() {
        let line = said_round(cx.project, round);
        cx.lines.insert(format!("{path}{rounds}/{at}"), line);
    }
    let own = OwnEntries {
        look: OwnLook::Card,
        draws: &mut |ui, cx, entry, at| {
            forms::as_type(ui, cx, entry, at.path, |ui, cx, round| {
                a_round(ui, cx, round, at.path)
            })
        },
        beside_adder: None,
        edited: Some(edited),
    };
    changed |= forms::list_in(ui, cx, waves, (path, rounds), own);
    space::group(ui);
    changed.is_some()
}

/// Who comes in a round and how many of them.
fn a_round(ui: &mut Ui, cx: &mut FormCx, round: &mut LifeRound, path: &str) -> FormChange {
    let count_at = format!("{path}{}", field!(LifeRound, count));
    let at_once_at = format!("{path}{}", field!(LifeRound, at_once));
    let count = Cell::new(match round.count {
        RoundCount::Of(count) => Some(count),
        RoundCount::Without(EndlessRound::Endless) => None,
    });
    let at_once = Cell::new(round.at_once);
    let how_many = |ui: &mut Ui, cx: &mut FormCx| {
        count_box(
            ui,
            cx,
            ("How many", &count_at),
            &count,
            ("endless", ENDLESS),
        )
    };
    let who = field!(LifeRound, who);
    let listed = format!("{path}{who}");
    call_shares(cx, &round.who, &listed);
    let come = Come::of(ui, cx, &round.who, &listed);
    let beside = match come {
        Come::Alone => Beside::HowMany(&how_many),
        Come::Alike => Beside::Nothing,
        Come::ByShare => Beside::Share,
    };
    let line = ShareLine {
        beside: &beside,
        come,
        by_the_sky: true,
    };
    let own = OwnEntries {
        look: beside.look(),
        draws: &mut |ui, cx, entry, at| {
            forms::as_type(ui, cx, entry, at.path, |ui, cx, share| {
                a_share(ui, cx, share, at, &line)
            })
        },
        beside_adder: Some(&mut |ui, cx| {
            let mut changed = count_box(ui, cx, ("At once", &at_once_at), &at_once, ("all", COUNT));
            ui.label(face::small_faint("at once"));
            if come != Come::Alone {
                changed |= how_many(ui, cx);
                ui.label(face::small_faint("×"));
            }
            changed
        }),
        edited: None,
    };
    let mut changed = forms::list_in(ui, cx, round, (path, who), own);
    changed |= how_they_come(ui, cx, &mut round.who, &listed, come);
    round.count = match count.get() {
        Some(count) => RoundCount::Of(count),
        None => RoundCount::Without(EndlessRound::Endless),
    };
    round.at_once = at_once.get();
    for at in [&count_at, &at_once_at] {
        forms::error_line(ui, cx, at);
    }
    changed
}

/// Has the form call each of `who`, listed at `path`, by its name.
fn call_shares(cx: &mut FormCx, who: &[LifeShare], path: &str) {
    for (index, share) in who.iter().enumerate() {
        let name = name_of_share(cx.project, share);
        cx.lines.insert(format!("{path}/{index}"), name);
    }
}

fn name_of_share(project: &Project, share: &LifeShare) -> String {
    let reader = project.reader();
    path_of_share(&reader, share)
        .map_or_else(String::new, |path| forms::name_of_thing(project, path))
}

fn path_of_share<'r>(reader: &'r FolderReader, share: &LifeShare) -> Option<&'r str> {
    match share.what? {
        LifeKind::Npc(npc) => reader.path_of(npc),
        LifeKind::Prop(prop) => reader.path_of(prop),
    }
}

/// How often each of those who live by a life or come in a round is the one who comes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Come {
    /// It is the only one.
    Alone,
    Alike,
    /// As often as its share says.
    ByShare,
}

impl Come {
    fn of(ui: &Ui, cx: &FormCx, who: &[LifeShare], path: &str) -> Come {
        let [first, others @ ..] = who else {
            return Come::Alone;
        };
        if others.is_empty() {
            return Come::Alone;
        }
        let asked = ui.data(|data| data.get_temp(by_share(cx, path)));
        let differ = others.iter().any(|other| other.share != first.share);
        if differ || asked == Some(true) {
            Come::ByShare
        } else {
            Come::Alike
        }
    }

    fn name(self) -> &'static str {
        match self {
            Come::Alone => "alone",
            Come::Alike => "equally often",
            Come::ByShare => "by share",
        }
    }
}

/// Where it is kept that those listed at `path` are to have shares, though none differs yet.
fn by_share(cx: &FormCx, path: &str) -> egui::Id {
    egui::Id::new(("by share", cx.row_key.as_deref().unwrap_or_default(), path))
}

/// What tells whether the several `who`, listed at `path`, come equally often or each by a share.
fn how_they_come(
    ui: &mut Ui,
    cx: &FormCx,
    who: &mut [LifeShare],
    path: &str,
    come: Come,
) -> FormChange {
    if come == Come::Alone {
        return FormChange::default();
    }
    let mut now = come;
    let kinds = [Come::Alike, Come::ByShare];
    let (_, picked) = field::kind_of(ui, "How often each comes", &kinds, Come::name, &mut now);
    if !picked {
        return FormChange::default();
    }
    ui.data_mut(|data| data.insert_temp(by_share(cx, path), now == Come::ByShare));
    if now == Come::ByShare || who.iter().all(|share| share.share == 1) {
        return FormChange::default();
    }
    for share in who {
        share.share = 1;
    }
    FormChange::at(path)
}

/// How the line of one of those who live by a life or come in a round is drawn.
struct ShareLine<'d> {
    beside: &'d Beside<'d>,
    come: Come,
    /// Whether they may come and go by the sky.
    by_the_sky: bool,
}

/// What stands beside one of those who live by a life or come in a round.
enum Beside<'d> {
    /// How many come, for the only one of a round.
    HowMany(&'d dyn Fn(&mut Ui, &mut FormCx) -> FormChange),
    /// Its share among the others.
    Share,
    Nothing,
}

impl Beside<'_> {
    fn look(&self) -> OwnLook {
        let beside = match self {
            Beside::HowMany(_) => ENDLESS + forms::IN_LINE_GAP,
            Beside::Share => SHARE + COUNT + 2.0 * forms::IN_LINE_GAP + forms::REMOVES,
            Beside::Nothing => forms::REMOVES,
        };
        OwnLook::InLine { beside }
    }
}

/// The room the word before a share takes.
const SHARE: f32 = 32.0;

/// One of those who live by a life or come in a round: which creature with what stands beside it, and
/// the sky it is out under.
fn a_share(
    ui: &mut Ui,
    cx: &mut FormCx,
    share: &mut LifeShare,
    at: EntryAt,
    line: &ShareLine,
) -> FormChange {
    let what = format!("{}{}", at.path, field!(LifeShare, what));
    match at.part {
        EntryPart::Whole | EntryPart::InLine => {
            who_and_how_many(ui, cx, share, (at.path, &what), line.beside)
        }
        EntryPart::Under { at_hand } => {
            forms::error_line(ui, cx, &what);
            let when = (at.path, field!(LifeShare, when));
            if share.when.is_none() && !(line.by_the_sky && at_hand) {
                return FormChange::default();
            }
            let said = if line.come == Come::Alone {
                "only when".to_owned()
            } else {
                format!("{} only when", name_of_share(cx.project, share))
            };
            ui.horizontal_top(|ui| {
                ui.label(face::small_faint(said));
                ui.vertical(|ui| forms::control_in(ui, cx, share, when, "always"))
                    .inner
            })
            .inner
        }
    }
}

fn who_and_how_many(
    ui: &mut Ui,
    cx: &mut FormCx,
    share: &mut LifeShare,
    (path, what): (&str, &str),
    beside: &Beside,
) -> FormChange {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = forms::IN_LINE_GAP;
        let mut changed = match beside {
            Beside::HowMany(how_many) => how_many(ui, cx),
            Beside::Share | Beside::Nothing => FormChange::default(),
        };
        let reader = cx.project.reader();
        let mut key = path_of_share(&reader, share).unwrap_or_default().to_owned();
        let tables = [NpcDef::TABLE, PropDef::TABLE];
        let after = match beside {
            Beside::Share => SHARE + COUNT + 2.0 * forms::IN_LINE_GAP,
            Beside::HowMany(_) | Beside::Nothing => 0.0,
        };
        let room = (ui.available_width() - after).max(0.0);
        let repicked = ui.scope(|ui| {
            ui.set_max_width(room);
            picker::row_of_either(ui, cx, &tables, &mut key, what)
        });
        let stands = if share.what.is_some() {
            Standing::Set { off: false }
        } else {
            field::refuse(ui, repicked.response.rect);
            Standing::Needed
        };
        let named = share.what.map(|_| name_of_share(cx.project, share));
        let label = schema::title(&field!(LifeShare, what)[1..]);
        let told = (label.as_str(), &stands, what);
        forms::tell_shown(ui, cx, told, named, repicked.response.rect);
        if repicked.inner
            && let Ok(picked) = reader.from_json(&key.into())
        {
            share.what = Some(picked);
            changed |= FormChange::at(what);
        }
        if let Beside::Share = beside {
            ui.label(face::small_faint("share"));
            let shares = Cell::new(Some(share.share));
            let of = format!("{path}{}", field!(LifeShare, share));
            changed |= count_box(ui, cx, ("Share", &of), &shares, ("1", COUNT));
            share.share = shares.get().unwrap_or(1);
        }
        changed
    })
    .inner
}

/// How wide the box of a count stands.
const COUNT: f32 = 48.0;
/// How wide the box of a count stands that may read *endless*.
const ENDLESS: f32 = 64.0;

/// The box of a count from 1 up, called `name`, which holds none while it reads `empty`.
fn count_box(
    ui: &mut Ui,
    cx: &mut FormCx,
    (name, path): (&str, &str),
    count: &Cell<Option<u32>>,
    (empty, width): (&str, f32),
) -> FormChange {
    let held = count.get().map(|count| count.to_string());
    let id = egui::Id::new(("count", cx.row_key.as_deref().unwrap_or_default(), path));
    let drawn = ui.scope(|ui| {
        let held = held.as_deref().unwrap_or_default();
        forms::boxed(ui, cx, id, held, path, |ui, draft| {
            InputField::new(draft).hint(empty).width(width).show(ui)
        })
    });
    let told = (name, &Standing::Set { off: false }, path);
    let said = held.unwrap_or_else(|| empty.to_owned());
    forms::tell_shown(ui, cx, told, Some(said), drawn.response.rect);
    let Some(typed) = drawn.inner else {
        return FormChange::default();
    };
    let now = match typed.trim() {
        none if none.is_empty() || none == empty => None,
        number => match number.parse() {
            Ok(number) if number > 0 => Some(number),
            _ => {
                cx.state
                    .refuse(path, typed, "must be an integer from 1 up".to_owned());
                return FormChange::default();
            }
        },
    };
    cx.state.accept(path);
    if now == count.get() {
        return FormChange::default();
    }
    count.set(now);
    FormChange::at(path)
}

/// A round in a line: *6 × Vault Leech*.
fn said_round(project: &Project, round: &LifeRound) -> String {
    let who: Vec<String> = (round.who.iter())
        .filter(|share| share.what.is_some())
        .map(|share| name_of_share(project, share))
        .collect();
    let who = who.join(", ");
    match round.count {
        _ if who.is_empty() => "nobody yet".to_owned(),
        RoundCount::Of(count) => format!("{count} × {who}"),
        RoundCount::Without(_) => format!("endless {who}"),
    }
}

/// Where a life lives, of the places it can, with what each asks.
fn where_they_live(
    ui: &mut Ui,
    cx: &mut FormCx,
    life: &mut Life,
    path: &str,
    ground: Option<Rect<Meters>>,
) -> bool {
    let now = Where::of(life);
    let mut to = now;
    let can_be = |place: &Where| match place {
        Where::Here => life.waves.is_none() && life.who.len() <= 1,
        Where::Outline => true,
        Where::Everywhere => ground.is_some(),
    };
    let places = [Where::Here, Where::Outline, Where::Everywhere];
    let places: Vec<Where> = (places.into_iter())
        .filter(|place| *place == now || can_be(place))
        .collect();
    form::kv(ui, "Where", |ui| {
        field::kind_of(ui, "Where", &places, Where::says, &mut to);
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
                .all(|(_, share)| !matches!(share.what, Some(LifeKind::Prop(_))));
            if creature {
                shown.extend([field!(Life, facing), field!(Life, pose)]);
            }
        }
        _ if life.waves.is_some() => {}
        Where::Everywhere => shown.push(field!(Life, per_square_km)),
        Where::Outline => {
            changed |= how_many(ui, cx, life, path);
        }
    }
    if !shown.is_empty() {
        changed |= forms::of_type_only(ui, cx, life, path, &shown).is_some();
    }
    changed
}

/// How many live in the outline of a life: so many in all, or so many a square kilometre.
fn how_many(ui: &mut Ui, cx: &mut FormCx, life: &mut Life, path: &str) -> bool {
    let mut thick = life.per_square_km.is_some();
    let mut changed = false;
    form::kv(ui, "How many", |ui| {
        let title = |thick| if thick { "a km²" } else { "in all" };
        if field::kind_of(ui, "How many", &[false, true], title, &mut thick).1 {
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
        let held = if thick {
            field!(Life, per_square_km)
        } else {
            field!(Life, count)
        };
        ui.vertical(|ui| {
            ui.set_max_width(NUMBER);
            changed |= forms::control_in(ui, cx, life, (path, held), "").is_some();
        });
    });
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

/// Has the script of `life` follow its rounds after `edit` of the list of them: what is told of one
/// is told of it where it stands now, and what begins as one that is gone goes with it.
fn follow_rounds(project: &Project, life: &mut Life, edit: ListEdit) {
    let mut told: Vec<(String, String, Option<usize>)> = Vec::new();
    for (key, node) in life.script.iter().flat_map(|script| &script.nodes) {
        let NodeDoes::Trigger(trigger) = &node.does else {
            continue;
        };
        let stood = round_named(trigger).and_then(|round| (round as usize).checked_sub(1));
        if let Some(stood) = stood.filter(|stood| edit.lands(*stood) != Some(*stood)) {
            let round = field!(WhenRoundCleared, round);
            let at = format!("/{}{round}", trigger.name());
            told.push((key.0.clone(), at, edit.lands(stood)));
        }
    }
    if told.is_empty() {
        return;
    }
    let reader = project.reader();
    let Ok(mut written) = reader.to_json(life) else {
        return;
    };
    if let Some(mut script) = Wiring::of(&mut written) {
        for (key, at, now) in told {
            match now {
                Some(index) => script.put(&key, &at, Some((index + 1).into())),
                None => script.take_off(&key),
            }
        }
    }
    wiring::settle(&mut written);
    if let Ok(followed) = reader.from_json(&written) {
        *life = followed;
    }
}

/// Turns who lives into the first round when *Rounds* is added, and the last round back into who
/// lives when the rounds are taken off.
pub(super) fn keep_rounds(life: &mut Life, before: &Life, ground: Option<Rect<Meters>>) {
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
            // Its rounds are all that begin its script.
            life.script = None;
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

/// What an edit of a life did to its rounds, as the list of steps says it: none where it left them
/// as they were, or did more than one thing to them.
pub(super) fn rounds_step(project: &Project, was: &AreaModule, now: &AreaModule) -> Option<String> {
    let (AreaModule::Life(was), AreaModule::Life(now)) = (was, now) else {
        return None;
    };
    let (was, now) = match (&was.waves, &now.waves) {
        (Some(was), Some(now)) => (was, now),
        (None, Some(_)) => return Some("Rounds added".to_owned()),
        (Some(_), None) => return Some("Rounds removed".to_owned()),
        (None, None) => return None,
    };
    let reader = project.reader();
    let alike =
        |one: &LifeRound, other: &LifeRound| reader.to_json(one).ok() == reader.to_json(other).ok();
    let (before, after) = (&was.rounds, &now.rounds);
    let first = (before.iter().zip(after)).position(|(was, now)| !alike(was, now));
    let at = first.unwrap_or(before.len().min(after.len()));
    let mut told = Vec::new();
    if after.len() > before.len() {
        told.push("+ Round".to_owned());
    } else if after.len() < before.len() {
        told.push(format!("Round {} removed", at + 1));
    } else if first.is_some() {
        let apart = (before.iter().zip(after)).filter(|(was, now)| !alike(was, now));
        if apart.count() > 1 {
            told.push(moved(before, at, after, &alike));
        } else {
            let said = round_step(project, &before[at], &after[at])?;
            told.push(format!("Round {} · {said}", at + 1));
        }
    }
    let ticked = |on: bool, says: &str| format!("{says} {}", if on { "on" } else { "off" });
    if was.waits != now.waits {
        told.push(ticked(now.waits, "Waits to be woken"));
    }
    if was.pause != now.pause {
        let seconds = |pause: Seconds| forms::metres(f64::from(pause.0));
        let (was, now) = (seconds(was.pause), seconds(now.pause));
        told.push(format!("Pause between {was} → {now} s"));
    }
    if was.order != now.order {
        told.push(match now.order {
            Schedule::Listed => "Order → In order".to_owned(),
            Schedule::Random => "Order → At random".to_owned(),
        });
    }
    if was.again != now.again {
        told.push(ticked(now.again, "Again and again"));
    }
    match <[String; 1]>::try_from(told) {
        Ok([one]) => Some(one),
        Err(many) => (!many.is_empty()).then(|| "Rounds changed".to_owned()),
    }
}

/// How the round that went elsewhere is told, `first` being where the rounds first differ: it was
/// taken from there, or put there.
fn moved(
    before: &[LifeRound],
    first: usize,
    after: &[LifeRound],
    alike: &dyn Fn(&LifeRound, &LifeRound) -> bool,
) -> String {
    let last = (before.iter().zip(after))
        .rposition(|(was, now)| !alike(was, now))
        .unwrap_or(first);
    let (from, to) = if alike(&before[first], &after[last]) {
        (first, last)
    } else {
        (last, first)
    };
    format!("Round {} moved to {}", from + 1, to + 1)
}

/// What an edit did to one round: none where it left it as it was.
fn round_step(project: &Project, was: &LifeRound, now: &LifeRound) -> Option<String> {
    let mut told = Vec::new();
    let reader = project.reader();
    let named = |share: &LifeShare| name_of_share(project, share);
    if reader.to_json(&was.who).ok() != reader.to_json(&now.who).ok() {
        let without = |held: &[LifeShare], others: &[LifeShare]| -> Vec<String> {
            let new = held
                .iter()
                .filter(|share| share.what.is_some())
                .filter(|share| !others.iter().any(|other| other.what == share.what));
            new.map(&named).collect()
        };
        let (gone, came) = (without(&was.who, &now.who), without(&now.who, &was.who));
        told.push(match (&gone[..], &came[..]) {
            ([], [came]) => format!("+ {came}"),
            ([gone], []) => format!("{gone} removed"),
            ([gone], [came]) => format!("{gone} → {came}"),
            _ if now.who.len() > was.who.len() => "+ Creature".to_owned(),
            _ => "Who".to_owned(),
        });
    }
    if was.count != now.count {
        let many = |count: RoundCount| match count {
            RoundCount::Of(count) => count.to_string(),
            RoundCount::Without(EndlessRound::Endless) => "endless".to_owned(),
        };
        told.push(format!(
            "How many {} → {}",
            many(was.count),
            many(now.count)
        ));
    }
    if was.at_once != now.at_once {
        let many = |count: Option<u32>| count.map_or("all".to_owned(), |count| count.to_string());
        told.push(format!(
            "At once {} → {}",
            many(was.at_once),
            many(now.at_once)
        ));
    }
    (!told.is_empty()).then(|| ui::words::join_and(&told))
}

/// How wide the box of a number beside its kind stands.
const NUMBER: f32 = 84.0;

/// Whether one that is gone comes back, and when: after the game's own time until the life says its
/// own.
fn comes_back(ui: &mut Ui, cx: &mut FormCx, life: &mut Life, path: &str) -> bool {
    let game = (cx.content.as_ref())
        .and_then(|content| content.try_built::<GameSettings>())
        .map(|settings| settings.respawn);
    let before = life.respawn;
    let games = |game: Seconds| format!("{} s, the game's", forms::metres(f64::from(game.0)));
    let games = game.map_or("the game's".to_owned(), games);
    let state = match before {
        ComesBack::AsGame => FieldState::Inherited {
            from: "the game's, from the settings",
            off: false,
        },
        ComesBack::After(_) | ComesBack::Never => FieldState::Changed { back: &games },
    };
    let row = FieldRow {
        label: "Once gone",
        about: None,
        state,
        refused: None,
        width: None,
        room: match cx.room {
            FieldRoom::Narrow => FieldRoom::Named,
            room => room,
        },
    };
    let shown = row.show(ui, |ui| {
        ui.horizontal(|ui| {
            let mut never = before == ComesBack::Never;
            let title = |never| {
                if never {
                    "doesn't respawn"
                } else {
                    "respawns after"
                }
            };
            let after = before.after(|| game).or(game).unwrap_or_default();
            if field::kind_of(ui, "Once gone", &[false, true], title, &mut never).1 {
                life.respawn = if never {
                    ComesBack::Never
                } else {
                    ComesBack::After(after)
                };
            }
            if !never {
                let mut seconds = after.0;
                let number = NumberField::new((path, "comes back"), &mut seconds)
                    .range(0.0..=f32::MAX)
                    .unit("s")
                    .width(NUMBER);
                if number.show(ui) {
                    life.respawn = ComesBack::After(Seconds(seconds));
                }
            }
        });
    });
    if shown.beside.act.is_some() {
        life.respawn = ComesBack::AsGame;
    }
    forms::error_line(ui, cx, &format!("{path}{}", field!(Life, respawn)));
    life.respawn != before
}

/// What the npc at `npc` brings to every module placing it: its health, and a way to open it.
pub(super) fn from_npc(ui: &mut Ui, cx: &mut FormCx, npc: &str) {
    let Ok(row) = cx.project.read::<NpcDef>(npc) else {
        return;
    };
    sheet::section(
        ui,
        &format!("From {}", forms::name_of_thing(cx.project, npc)),
    );
    if let Some(health) = row.stats.0.get(&StatKind::Health) {
        form::kv_text(ui, "health", health.to_string());
    }
    space::group(ui);
    let name = forms::name_of_thing(cx.project, npc);
    let link = chip::colored(ui, format!("{name} →"), theme::INPUT, theme::CODE)
        .on_hover_text(format!("Open {name}"));
    cx.leads(&link, || FormAction::OpenRow {
        table: NpcDef::TABLE.to_owned(),
        key: npc.to_owned(),
    });
}

/// Says what wakes the life called `name`, each thing a way to the step that does: the line of a
/// life that waits to be woken.
fn woken_by(ui: &mut Ui, cx: &mut FormCx, name: Option<&str>) {
    let wakers = match (&cx.content, name) {
        (Some(content), Some(name)) => wakers(cx.project, content, name),
        _ => BTreeMap::new(),
    };
    if wakers.is_empty() {
        ui.label(theme::muted("Nothing wakes this yet"));
        return;
    }
    ui.horizontal_top(|ui| {
        forms::label_column(ui, cx.room).label("Woken by");
        ui.vertical(|ui| {
            for (waker, step) in wakers {
                let told = waker.told(cx.project);
                let link = chip::colored(ui, format!("{told} →"), theme::INPUT, theme::CODE)
                    .on_hover_text(format!("Open {told}"));
                cx.leads(&link, || FormAction::OpenPlace(step));
            }
        });
    });
}

/// What wakes a life: a thing, or what stands at `node` of its scene, and what begins the script of
/// it that does.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Waker {
    thing: String,
    node: Option<String>,
    when: Option<&'static str>,
}

impl Waker {
    /// Every way the step written at `pointer` of `file`, a file of `thing`, comes to wake it.
    fn all_of(project: &Project, thing: &str, file: &str, pointer: &str) -> Vec<Waker> {
        let node = (table_of(thing) == Some(AreaDef::TABLE))
            .then(|| node_pointer(pointer))
            .filter(|node| !node.is_empty());
        let waker = |when| Waker {
            thing: thing.to_owned(),
            node: node.clone(),
            when,
        };
        let held = project.files.json(file);
        let begun = does::node_of(pointer).and_then(|(of, key)| {
            let script = held
                .as_ref()?
                .pointer(&format!("{of}{}", field!(Behaviour, script)))?;
            Some(does::wiring::begun_by(script, &key))
        });
        let known = Vocabulary::get();
        let begun = begun.into_iter().flatten();
        let mut wakers: Vec<Waker> = begun
            .map(|trigger| waker(Some(known.trigger_says(trigger).name)))
            .collect();
        if wakers.is_empty() {
            wakers.push(waker(None));
        }
        wakers
    }

    fn told(&self, project: &Project) -> String {
        let reader = project.reader();
        let scene = nodes::bundle_in(project, &self.thing);
        let node = (scene.as_ref().zip(self.node.as_deref()))
            .and_then(|(scene, node)| nodes::node(scene.nodes(), node))
            .map(|node| shapes::node_label(node, reader.as_ref(), project));
        let who = node.unwrap_or_else(|| forms::name_of_thing(project, &self.thing));
        match self.when {
            Some(when) => format!("{who} · {when}"),
            None => who,
        }
    }
}

/// What of the game wakes the life called `name`, each with the first step of it that does.
fn wakers(project: &Project, content: &Content, name: &str) -> BTreeMap<Waker, PagePlace> {
    let mut wakers = BTreeMap::new();
    let Some(lowered) = content.try_built::<LoweredOwners>() else {
        return wakers;
    };
    for step in lowered.nodes() {
        let wakes = matches!(step.node, Node::Effect(effect)
            if effect.downcast_ref::<WakeLife>().is_some_and(|wake| wake.life == name));
        let Some(site) = step.site.filter(|_| wakes) else {
            continue;
        };
        if let Some(thing) = content_holding(&site.file) {
            let pointer = site.pointer(content);
            for waker in Waker::all_of(project, thing, &site.file, &pointer) {
                wakers.entry(waker).or_insert_with(|| PagePlace {
                    file: site.file.clone(),
                    pointer: pointer.clone(),
                });
            }
        }
    }
    wakers
}

/// An entry of a scene nobody is left in.
pub(crate) struct Emptied {
    pub pointer: String,
    /// Whether it is a round the life's script counts on: the number of it, or of one after it,
    /// would be another's without it.
    pub counted: bool,
}

/// The entries of a scene nobody is left in once every entry `gone` names is taken out of it: the
/// rounds of `life`, which stands at `at`, or the life itself.
pub(crate) fn emptied(life: &Life, at: &str, gone: &dyn Fn(&str) -> bool) -> Vec<Emptied> {
    let whole = || Emptied {
        pointer: at.to_owned(),
        counted: false,
    };
    let nobody = |who: &[LifeShare], at: &str| {
        !who.is_empty() && (0..who.len()).all(|index| gone(&format!("{at}/who/{index}")))
    };
    let Some(waves) = &life.waves else {
        return nobody(&life.who, at).then(whole).into_iter().collect();
    };
    let last_named = last_round_named(life);
    let rounds: Vec<Emptied> = (waves.rounds.iter().enumerate())
        .map(|(index, round)| (index, format!("{at}/waves/rounds/{index}"), round))
        .filter(|(_, at, round)| nobody(&round.who, at))
        .map(|(index, pointer, _)| Emptied {
            pointer,
            counted: last_named > index,
        })
        .collect();
    if !rounds.is_empty() && rounds.len() == waves.rounds.len() {
        vec![whole()]
    } else {
        rounds
    }
}

/// The greatest number of a round the script of `life` names, from 1 up: none is 0.
fn last_round_named(life: &Life) -> usize {
    let nodes = life.script.iter().flat_map(|script| script.nodes.values());
    nodes
        .filter_map(|node| match &node.does {
            NodeDoes::Trigger(trigger) => round_named(trigger),
            _ => None,
        })
        .max()
        .map_or(0, |round| round as usize)
}

/// What a preview of something stocked stands, and where.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct PreviewPlace {
    pub what: Spawns,
    pub at: Pos<Meters>,
}

/// What a preview of `stocked` stands in the area `on` reads and where, as its first population takes its
/// turn: one roll among the shares `holds` says the sky has now, each as likely as its weight, on
/// ground the population can live on.
pub(crate) fn preview_places(
    on: AreaReads<'_>,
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
                Spawns::Npc { .. } => on.walk_for(true, false),
                Spawns::Resource { .. } => on.walk(),
            };
            let at = ground.random_point_within(&mut rng, stocked.ground.bounds, |at| {
                population.suits(&on, &stocked.ground, at)
            })?;
            Some(PreviewPlace { what, at })
        })
        .collect()
}
