//! The page of the game's settings: every setting under the part of the game it is of.

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::serial::json_of;
use engine::core::content::{ContentFile, SETTINGS_FILE, word_for};
use engine::systems::GameSettings;
use engine::systems::account::{AccountRole, RoleWord};
use engine::systems::chat::ChatSettings;
use engine::systems::command::TerminalCommandDef;
use engine::systems::friend::FriendSettings;
use engine::systems::mail::MailSettings;
use engine::systems::market::MarketSettings;
use engine::systems::notification::pop::{DamageNumber, DamageTakenNumber};
use engine::systems::stat::bars::VitalBarStyles;
use engine::{field, field_name, field_names};
use serde::Deserialize;
use serde_json::Value;
use ui::egui::Ui;

use crate::app::Editor;
use crate::day;
use crate::forms::{self, FormChange, FormCx, LaidFields, PageTerms, name_in};
use crate::project::{ContentEdit, Project};
use crate::schema;

/// A part of the page: what it is called, the settings that stand in it, and those of its settings
/// whose own fields stand in it with no heading between.
struct SettingsPart {
    title: &'static str,
    holds: &'static [&'static str],
    opened: &'static [&'static str],
}

const fn part(title: &'static str, holds: &'static [&'static str]) -> SettingsPart {
    SettingsPart {
        title,
        holds,
        opened: &[],
    }
}

const PARTS: [SettingsPart; 11] = [
    part(
        "Game",
        field_names!(GameSettings, name, start, names, roles),
    ),
    SettingsPart {
        opened: field_names!(GameSettings, player),
        ..part("Player", field_names!(GameSettings, player))
    },
    part(
        "Fighting",
        field_names!(
            GameSettings,
            claims_last,
            corpses_linger,
            respawn,
            relations,
            resistance,
            armor
        ),
    ),
    part("Things", field_names!(GameSettings, slots, drops)),
    part(
        "Day and night",
        field_names!(GameSettings, daylight, absence_sign),
    ),
    part(
        "Together",
        field_names!(
            GameSettings,
            friends,
            mail,
            party,
            trade,
            market,
            requests,
            chat
        ),
    ),
    part(
        "Camera and light",
        field_names!(GameSettings, look, dialogue_shots, hearing),
    ),
    part(
        "Reading and voices",
        field_names!(GameSettings, reading, notices, typing, lettering, speech),
    ),
    part(
        "Bars and numbers",
        field_names!(
            GameSettings,
            vital_bars,
            damage_numbers,
            damage_taken,
            cards
        ),
    ),
    SettingsPart {
        opened: field_names!(GameSettings, reach),
        ..part(
            "Reach",
            field_names!(
                GameSettings,
                sight,
                walk_destination_radius,
                walk_distance_cap,
                map_reaches,
                lingers_for,
                reach
            ),
        )
    },
    part(
        LIMITS,
        field_names!(
            GameSettings,
            suggestions,
            search_letters,
            unsaved_told_after,
            history
        ),
    ),
];

const LIMITS: &str = "Limits";
/// The fields of a group that stand under the limits, apart from the rest of the group.
const LIMITS_WITHIN: [(&str, &[&str]); 4] = [
    (
        field_name!(GameSettings, chat),
        field_names!(ChatSettings, kept_lines),
    ),
    (
        field_name!(GameSettings, market),
        field_names!(MarketSettings, page_rows),
    ),
    (
        field_name!(GameSettings, mail),
        field_names!(MailSettings, a_minute, title_length, notice_title_length),
    ),
    (
        field_name!(GameSettings, friends),
        field_names!(FriendSettings, requests),
    ),
];

pub fn show_game(editor: &mut Editor, ui: &mut Ui) {
    page(editor, ui, "The settings", |ui, cx, value| {
        let project = cx.project;
        let terms = cx.state.terms(project, SETTINGS_FILE, |_| terms_of(value));
        cx.terms = terms;
        let mut changed = FormChange::default();
        for part in &PARTS {
            forms::page_part(ui, cx, part.title, |ui, cx| {
                changed |= part_of(ui, cx, part, value);
            });
        }
        changed
    });
}

/// What of the settings has pages of its own, or is the engine's to write.
const APART: [&str; 3] = [
    field!(GameSettings, content_version),
    field!(GameSettings, interface),
    field!(GameSettings, controls),
];

/// How much of the settings the game states for itself, unlike the game it starts from.
pub(crate) fn differs(project: &Project) -> Option<String> {
    let laid = LaidFields::of(project, SETTINGS_FILE)?;
    let value = project.laid_json(SETTINGS_FILE)?;
    let (own, of) = laid.count_unlike(&value, &APART);
    Some(format!("{own} of {of} values differ from the starter"))
}

/// Draws a page about the game's settings, or a part of them, with `draw` and writes what it
/// changes.
pub(crate) fn page(
    editor: &mut Editor,
    ui: &mut Ui,
    called: &str,
    draw: impl FnOnce(&mut Ui, &mut FormCx, &mut Value) -> FormChange,
) {
    super::with_legend(editor, ui, (SETTINGS_FILE, called), |editor, ui| {
        fields(editor, ui, called, draw);
    });
}

fn fields(
    editor: &mut Editor,
    ui: &mut Ui,
    called: &str,
    draw: impl FnOnce(&mut Ui, &mut FormCx, &mut Value) -> FormChange,
) {
    let Some(before) = editor
        .project
        .as_ref()
        .and_then(|project| project.laid_json(SETTINGS_FILE))
    else {
        return;
    };
    let mut value = (*before).clone();
    let shapes = editor.shapes;
    let mut actions = Vec::new();
    let changed = {
        let Editor {
            project,
            form,
            shapes: known,
            ..
        } = editor;
        let project = project.as_ref().expect("a project");
        let mut cx = FormCx::new(project, &shapes.settings, known, form, &mut actions)
            .editing("", Some(SETTINGS_FILE))
            .page_of(SETTINGS_FILE, ui.available_width());
        ui.push_id("game", |ui| draw(ui, &mut cx, &mut value)).inner
    };
    if changed.is_some() {
        name_roles(&mut value);
        let label = changed.label(called).unwrap_or_default();
        write(editor, label, &before, &value);
    }
    for action in actions {
        super::act(editor, action, "", SETTINGS_FILE);
    }
}

fn part_of(ui: &mut Ui, cx: &mut FormCx, part: &SettingsPart, value: &mut Value) -> FormChange {
    let root = cx.root;
    let known: Vec<&str> = schema::properties(root)
        .into_iter()
        .map(|(name, _)| name.as_str())
        .collect();
    let hidden: Vec<&str> = known
        .iter()
        .copied()
        .filter(|name| !part.holds.contains(name) || part.opened.contains(name))
        .collect();
    let mut changed = forms::object_without(ui, cx, root, value, "", &hidden);
    let mut within = |ui: &mut Ui, cx: &mut FormCx, group: &str, shown: &dyn Fn(&str) -> bool| {
        let schema = schema::non_null(root, schema::property(root, group));
        let Some(held) = value.get_mut(group).filter(|held| held.is_object()) else {
            return;
        };
        let hidden: Vec<&str> = schema::properties(schema)
            .into_iter()
            .map(|(name, _)| name.as_str())
            .filter(|name| !shown(name))
            .collect();
        changed |= forms::object_without(ui, cx, schema, held, &format!("/{group}"), &hidden);
    };
    for group in part.opened {
        within(ui, cx, group, &|_| true);
    }
    if part.title == LIMITS {
        let around = std::mem::replace(&mut cx.terms, Arc::new(limits_terms()));
        for (group, limits) in LIMITS_WITHIN {
            within(ui, cx, group, &|name| limits.contains(&name));
        }
        cx.terms = around;
    }
    changed
}

fn limits_terms() -> PageTerms {
    PageTerms {
        whole: true,
        ..PageTerms::default()
    }
}

fn terms_of(settings: &Value) -> PageTerms {
    let is_on = |group: &str| settings.get(group).is_some_and(|held| !held.is_null());
    let mut kept_on = HashMap::new();
    let mailed: Vec<&str> = [
        (field_name!(GameSettings, trade), "Trade"),
        (field_name!(GameSettings, market), "Market"),
    ]
    .into_iter()
    .filter(|(group, _)| is_on(group))
    .map(|(_, title)| title)
    .collect();
    if !mailed.is_empty() {
        let said = format!(
            "On while {} is: what a bag has no room for comes by mail",
            mailed.join(" or ")
        );
        kept_on.insert(field!(GameSettings, mail), said);
    }
    PageTerms {
        first: field_names!(
            GameSettings,
            name,
            claims_last,
            daylight,
            friends,
            mail,
            party,
            trade,
            market,
            reading,
            notices
        ),
        whole: true,
        apart: LIMITS_WITHIN
            .iter()
            .flat_map(|(group, limits)| limits.iter().map(move |limit| format!("/{group}/{limit}")))
            .collect(),
        kept_on,
        begins: beginnings(settings),
        ..PageTerms::default()
    }
}

/// What each part begins as that starts as a copy of the one it stands in for.
fn beginnings(settings: &Value) -> HashMap<String, Value> {
    let mut begins = HashMap::new();
    let bars = field!(GameSettings, vital_bars);
    for side in [
        field!(VitalBarStyles, enemies),
        field!(VitalBarStyles, allies),
    ] {
        for own in [
            field!(VitalBarStyles, mana),
            field!(VitalBarStyles, lost),
            field!(VitalBarStyles, shield),
        ] {
            if let Some(held) = settings.pointer(&format!("{bars}{own}")) {
                begins.insert(format!("{bars}{side}{own}"), held.clone());
            }
        }
    }
    let dealt = settings.pointer(field!(GameSettings, damage_numbers));
    let dealt = dealt.and_then(|dealt| Vec::<DamageNumber>::deserialize(dealt).ok());
    let taken: Vec<DamageTakenNumber> = dealt
        .into_iter()
        .flatten()
        .map(|step| DamageTakenNumber {
            from: step.from,
            size: step.size,
            color: step.taken,
        })
        .collect();
    if let Ok(taken) = json_of(&taken) {
        begins.insert(field!(GameSettings, damage_taken).to_owned(), taken);
    }
    begins
}

/// Gives each role just added the word commands name it by, made from its name, and has the sign-in
/// list it where it lists the one before it.
fn name_roles(settings: &mut Value) {
    let Some(held) = settings.pointer_mut(field!(GameSettings, roles)) else {
        return;
    };
    let Ok(mut roles) = Vec::<AccountRole>::deserialize(&*held) else {
        return;
    };
    let mut taken: Vec<String> = roles.iter().map(|role| role.word.0.clone()).collect();
    let listed = roles.iter().rev().find(|role| !role.claim.is_empty());
    let listed = listed.map(|role| role.claim.clone()).unwrap_or_default();
    for role in roles.iter_mut().filter(|role| role.word.0.is_empty()) {
        role.word = RoleWord(word_for(&role.name, &taken));
        role.claim.clone_from(&listed);
        role.value.clone_from(&role.word.0);
        taken.push(role.word.0.clone());
    }
    if let Ok(told) = json_of(&roles) {
        *held = told;
    }
}

fn write(editor: &mut Editor, label: String, before: &Value, value: &Value) {
    let mut edit = ContentEdit::new(label.clone());
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    edit.write_laid(project, SETTINGS_FILE, value);
    let brings = std::mem::take(&mut editor.form.brings);
    // A file brought again is the last change made otherwise, not another change.
    if brings.iter().any(|(file, _)| project.files.contains(file)) {
        edit = edit.amending(&label);
    }
    for (file, bytes) in brings {
        edit.write(file, bytes);
    }
    let mut said = Vec::new();
    if let Ok(before) = project.settings()
        && let Ok(after) = project.reader().from_json::<GameSettings>(value)
    {
        let times = |settings: &GameSettings| {
            let cycle = settings.daylight.as_ref();
            cycle.map_or_else(Vec::new, |cycle| cycle.times.clone())
        };
        let places = day::carry_names(project, &mut edit, &times(&before), &times(&after));
        if places > 0 {
            said.push(format!(
                "The time of day was changed in {places} places that name it"
            ));
        }
    }
    said.extend(named_by_commands(project, before, value));
    if !said.is_empty() {
        editor.form.status = said;
    }
    editor.apply(edit);
}

/// The commands that name each role of `before` that `after` has no more.
fn named_by_commands(project: &Project, before: &Value, after: &Value) -> Vec<String> {
    let roles_of = |settings: &Value| {
        let roles = settings.pointer(field!(GameSettings, roles));
        let roles = roles.and_then(|roles| Vec::<AccountRole>::deserialize(roles).ok());
        roles.unwrap_or_default()
    };
    let left = roles_of(after);
    roles_of(before)
        .into_iter()
        .filter(|role| !left.iter().any(|kept| kept.word == role.word))
        .filter_map(|gone| {
            let naming: Vec<String> = project
                .files
                .paths_of(TerminalCommandDef::TABLE)
                .into_iter()
                .filter(|path| {
                    let command = project.read::<TerminalCommandDef>(path);
                    let roles = command.ok().and_then(|command| command.roles.clone());
                    roles.is_some_and(|roles| roles.contains(&gone.word))
                })
                .map(|path| name_in(project, TerminalCommandDef::TABLE, &path))
                .collect();
            (!naming.is_empty())
                .then(|| format!("{} is still named by {}", gone.name, naming.join(", ")))
        })
        .collect()
}
