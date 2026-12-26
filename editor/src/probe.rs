//! The editor's probe: answers a driver's questions about the editor as it runs, each with a frame
//! after it, as the client's probe answers about the game.

use std::collections::HashMap;
use std::net::SocketAddr;

use bevy::diagnostic::FrameCount;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::window::{CursorOptions, PrimaryWindow};
use bevy_egui::{EguiContext, EguiPostUpdateSet, PrimaryEguiContext};
use engine::core::gui;
use engine::core::math::{Pos, Size};
use engine::core::units::{HourOfDay, Meters, Seconds, WindowPx};
use engine::core::work::WorkUnderWay;
use engine::systems::probe::socket::ProbeSocket;
use engine::systems::probe::{
    self, DrawnUi, EditorAddGroup, EditorAddMenu, EditorAddRow, EditorAppearance,
    EditorAppearsGroup, EditorBasedOn, EditorBehaviourPlayer, EditorCard, EditorCatalogue,
    EditorConversation, EditorDefaultUse, EditorDragged, EditorDrawing, EditorDrop,
    EditorDropGroup, EditorField, EditorFieldList, EditorFieldListRow, EditorFieldState,
    EditorFilterForm, EditorFilterTest, EditorFormulaLine, EditorFrameQuestion, EditorGhostWater,
    EditorHandle, EditorHotbarSlot, EditorImportSheet, EditorKeyboard, EditorLegendEntry,
    EditorLine, EditorLineButton, EditorLinePlace, EditorLookPaste, EditorMarkedPlace, EditorMenu,
    EditorMenuRow, EditorModelCard, EditorModelChange, EditorModelChoice, EditorModelChoiceShown,
    EditorModelFile, EditorModelFiles, EditorModelSaid, EditorMoment, EditorNaming,
    EditorNarrowing, EditorOpenAppearance, EditorPasteAnswer, EditorPastedName, EditorPicker,
    EditorPickerRow, EditorPlace, EditorPlayerButton, EditorPreview, EditorPreviewRun,
    EditorPreviewWay, EditorProblem, EditorRegionShown, EditorScenery, EditorSearch,
    EditorSearchAnswer, EditorSearchBox, EditorSearchGroup, EditorSectionShown, EditorSeveral,
    EditorSheetLine, EditorShelf, EditorSkillNode, EditorSkillTree, EditorSnapshot, EditorSounding,
    EditorSpell, EditorSpellArrow, EditorSpells, EditorStage, EditorStageGlance, EditorStageMark,
    EditorStagePin, EditorStepRow, EditorStrip, EditorStripControl, EditorStripMark, EditorTab,
    EditorTable, EditorTableCell, EditorTableColumn, EditorTableFilter, EditorTableRow,
    EditorTalkLine, EditorThing, EditorTimeline, EditorTimelineBar, EditorTimelineKey,
    EditorTimelineRow, EditorTimelineSpan, EditorTree, EditorTreeRow, EditorTrees, EditorTryThis,
    EditorWrittenText, EditorWrongStretch, FrameSamples, ProbeGlance, ProbeInput, ProbeInputSeen,
    ProbeInterfacePlugin, ReadsUi,
};
use ui::egui::{self, accesskit};

use crate::app::{DrawnPasses, Editor, keep_pass, primary_context};
use crate::drops::FileDrop;
use crate::forms::Standing;
use crate::import::repair::PartChoice;
use crate::landing::PagePlace;
use crate::shown::{
    ShownAppears, ShownField, ShownModelCard, ShownModelState, ShownPasteAnswer, ShownPicker,
    ShownPickerRow, ShownSkillTree, ShownStrip, ShownTable, ShownThing, ShownTimeline,
};
use crate::{drops, lists, shell, shown};

/// Marks an editor a probe watches: whether the probe asked this frame for what only a probe reads
/// of the interface's pass, such as what the stage shows, so the pass works that out only then, and
/// the spots of the ground it asked the stage to place in the window.
#[derive(Resource, Default)]
pub struct Probed {
    pub pass_asked: bool,
    pub spots: Vec<Pos<Meters>>,
}

/// Answers the driver at `driver`, a frame after each question.
pub fn install(app: &mut App, driver: SocketAddr) {
    let socket = ProbeSocket::<EditorFrameQuestion>::connect(driver, |_| {
        Err("the editor's probe doesn't answer that".to_owned())
    });
    app.insert_non_send(EditorProbe {
        socket,
        asked: Vec::new(),
    })
    .init_resource::<Probed>()
    .add_plugins(ProbeInterfacePlugin)
    .add_systems(First, take_questions)
    .add_systems(
        PostUpdate,
        count_clicks.after(EguiPostUpdateSet::ProcessOutput),
    )
    .add_systems(Last, answer.after(keep_pass));
}

/// The probe's socket, and the questions asked since the last frame, answered at its end.
struct EditorProbe {
    socket: ProbeSocket<EditorFrameQuestion>,
    asked: Vec<EditorFrameQuestion>,
}

fn take_questions(
    mut probe: NonSendMut<EditorProbe>,
    mut probed: ResMut<Probed>,
    mut reads: ResMut<ReadsUi>,
    mut exit: MessageWriter<AppExit>,
) {
    exit.write_batch(probe.socket.ended());
    let asked = probe.socket.asked();
    probe.asked.extend(asked);
    let snapshot_asked = probe
        .asked
        .iter()
        .any(|question| matches!(question, EditorFrameQuestion::Snapshot));
    probed.spots = probe
        .asked
        .iter()
        .filter_map(|question| match question {
            EditorFrameQuestion::Spots { spots } => Some(spots),
            _ => None,
        })
        .flatten()
        .copied()
        .collect();
    probed.pass_asked = snapshot_asked
        || !probed.spots.is_empty()
        || probe.asked.iter().any(|question| {
            matches!(
                question,
                EditorFrameQuestion::Stage | EditorFrameQuestion::TreeRows
            )
        });
    reads.0 = snapshot_asked;
}

fn count_clicks(
    mut contexts: Query<&mut EguiContext, With<PrimaryEguiContext>>,
    mut seen: ResMut<ProbeInputSeen>,
) {
    if let Ok(mut context) = contexts.single_mut() {
        probe::count_click_run(context.get_mut(), &mut seen);
    }
}

fn answer(world: &mut World) {
    let asked = std::mem::take(&mut world.non_send_mut::<EditorProbe>().asked);
    if asked.is_empty() {
        return;
    }
    let answers = world.non_send::<EditorProbe>().socket.answers();
    let Some(ctx) = primary_context(world) else {
        return;
    };
    let mut placed = shown::pass(&ctx)
        .stage
        .map(|stage| stage.spots)
        .unwrap_or_default()
        .into_iter();
    for question in asked {
        let answer = match question {
            EditorFrameQuestion::Snapshot => to_json(&snapshot(world, &ctx)),
            EditorFrameQuestion::Glance => to_json(&ProbeGlance {
                frame: world.resource::<FrameCount>().0,
                input: input(world, &ctx),
                view: None,
            }),
            EditorFrameQuestion::Stage => to_json(&EditorStageGlance {
                frame: world.resource::<FrameCount>().0,
                input: input(world, &ctx),
                stage: shown::pass(&ctx)
                    .stage
                    .map(|stage| editor_stage(&ctx, stage)),
                scenery: world
                    .resource::<DrawnPasses>()
                    .latest()
                    .map_or(EditorScenery::None, |pass| pass.scenery),
            }),
            EditorFrameQuestion::Frames { since } => {
                to_json(&world.resource::<FrameSamples>().since(since))
            }
            EditorFrameQuestion::TreeRows => to_json(&trees(&ctx)),
            EditorFrameQuestion::Spots { spots } => {
                let shown: Vec<Option<Pos<WindowPx>>> = spots
                    .iter()
                    .map(|_| placed.next().flatten().map(|at| window_pos(&ctx, at)))
                    .collect();
                to_json(&shown)
            }
            EditorFrameQuestion::Measures { systems } => to_json(&probe::measures(world, systems)),
        };
        answers.give(&answer);
    }
}

/// The input the editor read this frame.
fn input(world: &mut World, ctx: &egui::Context) -> ProbeInput {
    let cursor = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()
        .and_then(Window::cursor_position)
        .map(|at| Pos::new(at.x, at.y));
    let system_cursor = world
        .query_filtered::<&CursorOptions, With<PrimaryWindow>>()
        .single(world)
        .is_ok_and(|options| options.visible);
    ProbeInput {
        cursor,
        system_cursor,
        game_cursor: None,
        click_run_open: probe::click_run_still_open(ctx),
        seen: *world.resource::<ProbeInputSeen>(),
    }
}

fn snapshot(world: &mut World, ctx: &egui::Context) -> EditorSnapshot {
    let input = input(world, ctx);
    let window = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()
        .cloned();
    let latest = world.resource::<DrawnPasses>().latest().cloned();
    let editor = world.resource::<Editor>();
    let (undoable, redoable) = editor.project.as_ref().map_or((0, 0), |project| {
        let applied = project.history.applied();
        (applied, project.history.steps().len() - applied)
    });
    let selected = if editor.selection.parts.is_empty() {
        editor.selection.keys.clone()
    } else {
        editor.selection.parts.clone()
    };
    let busy = editor.busy.is_busy();
    let checking = editor
        .project
        .as_ref()
        .is_some_and(|project| project.loading());
    let steps = editor.project.as_ref().map_or_default(|project| {
        let steps = project.history.steps().iter();
        steps.map(|step| step.words.clone()).collect()
    });
    let list = lists::told(editor, ctx);
    let sounding = editor.views.sound.told();
    let dragged = drops::dragged(ctx).map(|files| EditorDragged {
        drop: match FileDrop::on(editor, &files) {
            FileDrop::Model { prop } => EditorDrop::ReplacesModel { prop },
            FileDrop::Body { body } => EditorDrop::MakesUpBody { body },
            FileDrop::BodyOf { creature } => EditorDrop::BecomesBodyOf { creature },
            FileDrop::Letters { folder } => EditorDrop::FillsLetters { folder },
            FileDrop::Clip { sound } => EditorDrop::BecomesClipOf { sound },
            FileDrop::Reading => EditorDrop::Read,
            FileDrop::NewBody => EditorDrop::BecomesBody,
            FileDrop::NewProps => EditorDrop::BecomesProps,
            FileDrop::Refused { count, name, why } => EditorDrop::Refused { count, name, why },
            FileDrop::Import { folder } => EditorDrop::ComesIn { folder },
        },
        files,
    });
    let top_bar = shell::top_bar::told(editor);
    let game = shell::top_bar::game_name(editor);
    let shown = shown::pass(ctx);
    let drawn = world.resource::<DrawnUi>().tree();
    let ui = drawn
        .map(|tree| probe::interface_elements(ctx, tree, |_| false))
        .unwrap_or_default();
    let menu = drawn.and_then(|tree| open_menu(ctx, tree));
    let keyboard = EditorKeyboard {
        region: shown::keyboard_region(ctx),
        control: ui
            .iter()
            .find(|element| element.focused)
            .and_then(|element| element.text.clone()),
    };
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    // What several things hold is told of them, and of no one thing.
    let (thing, several) = match shown.several {
        Some(several) => {
            let page = shown.thing.unwrap_or_default();
            let told = EditorSeveral {
                kind: several.kind,
                title: several.title,
                files: several.files,
                delete: at(several.delete),
                duplicate: at(several.duplicate),
                paste_look: several.paste_look.map(at),
                add: page.add.map(at),
                fields: (page.fields.into_iter())
                    .map(|field| editor_field(ctx, field))
                    .collect(),
            };
            (None, Some(told))
        }
        None => (shown.thing.map(|thing| editor_thing(ctx, thing)), None),
    };
    EditorSnapshot {
        frame: world.resource::<FrameCount>().0,
        input,
        screen: window
            .as_ref()
            .map(|window| Size::new(window.width(), window.height())),
        adapter: world
            .get_resource::<RenderAdapterInfo>()
            .map(|adapter| adapter.name.clone()),
        ui,
        covered: probe::interface_covers(ctx)
            .into_iter()
            .chain(shown.covers.iter().copied().map(at))
            .collect(),
        menu_open: ui::menu::any_open(ctx),
        regions: shown
            .regions
            .iter()
            .map(|&(region, rect)| EditorRegionShown {
                region,
                rect: at(rect),
            })
            .collect(),
        tabs: shown
            .tabs
            .into_iter()
            .map(|tab| EditorTab {
                title: tab.title,
                file: tab.file,
                front: tab.front,
                rect: at(tab.rect),
            })
            .collect(),
        sections: shown
            .sections
            .iter()
            .map(|section| EditorSectionShown {
                title: section.title.to_owned(),
                lit: section.lit,
                rect: at(section.rect),
            })
            .collect(),
        list,
        top_bar,
        thing,
        several,
        table: shown.table.map(|table| editor_table(ctx, table)),
        tree: shown.skill_tree.map(|tree| skill_tree(ctx, tree)),
        picker: shown.picker.map(|picker| editor_picker(ctx, picker)),
        formulas: shown
            .formulas
            .into_iter()
            .map(|formula| EditorFormulaLine {
                pointer: formula.pointer,
                text: formula.text,
                rect: in_sight(ctx, formula.rect),
                help: in_sight(ctx, formula.help),
                typing: formula.typing,
                offers: formula.offers,
                result: formula.result,
                wrong: formula
                    .wrong
                    .map(|(from, to, said)| EditorWrongStretch { from, to, said }),
            })
            .collect(),
        talk_lines: shown
            .talk_lines
            .into_iter()
            .map(|line| EditorTalkLine {
                pointer: line.pointer,
                text: line.text,
                pauses: line.pauses.into_iter().map(at).collect(),
            })
            .collect(),
        player: shown.player.map(|player| EditorBehaviourPlayer {
            buttons: player
                .buttons
                .iter()
                .map(|button| EditorPlayerButton {
                    label: button.label.to_owned(),
                    rect: at(button.rect),
                    shows: button.shows,
                })
                .collect(),
            at: player.at,
            conversation: player.conversation.map(|conversation| EditorConversation {
                speaker: conversation.speaker,
                line: conversation.line,
                typing: conversation.typing,
                answers: conversation.answers,
                has_keys: conversation.has_keys,
            }),
        }),
        search_box: shown.search_box.map(|search_box| EditorSearchBox {
            rect: at(search_box.rect),
            text: search_box.text,
            open: search_box.open,
        }),
        game,
        text_size: editor.settings.text_size.0,
        line: shown.line.map(|line| EditorLine {
            text: line.text,
            alarming: line.alarming,
            buttons: line
                .buttons
                .iter()
                .map(|&(label, rect)| EditorLineButton {
                    label: label.to_owned(),
                    rect: at(rect),
                })
                .collect(),
            waiting: line.waiting,
            places: line
                .places
                .into_iter()
                .map(|place| EditorLinePlace {
                    file: place.file,
                    name: place.name,
                    left: place.left,
                    rect: at(place.rect),
                })
                .collect(),
        }),
        naming: shown.naming.map(|naming| EditorNaming {
            name: naming.name,
            path: naming.path,
            problem: naming.problem,
            rect: at(naming.rect),
            path_rect: naming.path_rect.map(at),
        }),
        needs: shown.needs,
        problems: shown
            .problems
            .into_iter()
            .map(|problem| EditorProblem {
                thing: problem.thing,
                name: problem.name,
                fields: problem.fields,
                sentence: problem.sentence,
                stops: problem.stops,
                rect: at(problem.rect),
                button: problem.button.map(|(label, rect)| EditorLineButton {
                    label: label.to_owned(),
                    rect: at(rect),
                }),
            })
            .collect(),
        menu,
        search: shown.search.map(|search| EditorSearch {
            text: search.text,
            groups: search
                .groups
                .into_iter()
                .map(|group| EditorSearchGroup {
                    name: group.title.to_owned(),
                    count: group.count,
                })
                .collect(),
            answers: search
                .answers
                .into_iter()
                .map(|answer| EditorSearchAnswer {
                    group: answer.group.to_owned(),
                    name: answer.name,
                    said: answer.said,
                    detail: answer.detail,
                    kind: answer.kind.clone(),
                    place: answer.place.as_ref().map(editor_place),
                    lit: answer.lit,
                    rect: at(answer.rect),
                })
                .collect(),
        }),
        marked: editor
            .form
            .landing
            .marked()
            .map(|(place, rect)| EditorMarkedPlace {
                place: editor_place(place),
                rect: rect.map(at),
            }),
        keyboard,
        stage: shown.stage.map(|stage| editor_stage(ctx, stage)),
        catalogue: shown
            .catalogue
            .map(|catalogue| editor_catalogue(ctx, catalogue)),
        timelines: shown
            .timelines
            .into_iter()
            .map(|timeline| editor_timeline(ctx, timeline))
            .collect(),
        spells: shown.spells.map(|spells| EditorSpells {
            pointer: spells.pointer,
            rect: at(spells.rect),
            spells: (spells.spells.into_iter())
                .map(|spell| EditorSpell {
                    name: spell.name,
                    rect: at(spell.rect),
                    chosen: spell.chosen,
                    remove: spell.remove.map(at),
                })
                .collect(),
            arrows: (spells.arrows.into_iter())
                .map(|arrow| EditorSpellArrow {
                    to: arrow.to,
                    share: arrow.share,
                    percent: arrow.percent,
                    rect: at(arrow.rect),
                })
                .collect(),
            add: at(spells.add),
            focused: spells.focused,
        }),
        sounding: sounding
            .into_iter()
            .map(|(path, since)| EditorSounding { path, since })
            .collect(),
        dragged,
        preview: shown.preview.map(|preview| EditorPreview {
            viewport: at(preview.rect),
            plays: preview.plays,
            handles: (preview.handles.into_iter())
                .map(|handle| editor_handle(ctx, handle))
                .collect(),
            pieces: (preview.pieces.into_iter())
                .map(|at| window_pos(ctx, at))
                .collect(),
            run: preview.run.map(|run| EditorPreviewRun {
                said: run.said,
                running: run.running,
                button: at(run.button),
                ways: (run.ways.into_iter())
                    .map(|way| EditorPreviewWay {
                        name: way.name,
                        picked: way.picked,
                        refused: way.refused,
                        rect: at(way.rect),
                    })
                    .collect(),
            }),
        }),
        strip: shown.strip.map(|strip| editor_strip(ctx, strip)),
        model_files: shown.edited_elsewhere.map(|models| EditorModelFiles {
            button: at(models.button),
            arrow: models.arrow.map(at),
            files: models.files,
            listed: (models.rows.into_iter())
                .map(|(file, rect)| EditorModelFile {
                    file,
                    rect: at(rect),
                })
                .collect(),
        }),
        model_cards: (shown.model_cards.into_iter())
            .map(|card| editor_model_card(ctx, card))
            .collect(),
        import_sheet: shown.import_sheet.map(|sheet| EditorImportSheet {
            rect: at(sheet.rect),
            lines: (sheet.lines.into_iter())
                .map(|(label, value, rect)| EditorSheetLine {
                    label,
                    value,
                    rect: at(rect),
                })
                .collect(),
            create: at(sheet.create),
            cancel: at(sheet.cancel),
        }),
        paste_asked: (shown.paste_asked.into_iter().flatten())
            .map(|name| EditorPastedName {
                text: name.text,
                of: name.of,
                answer: name.answer.map(|answer| match answer {
                    ShownPasteAnswer::Another(stands) => EditorPasteAnswer::Another(stands),
                    ShownPasteAnswer::LeftOut => EditorPasteAnswer::LeftOut,
                }),
                answers: name.answers.into_iter().map(at).collect(),
            })
            .collect(),
        look_paste: shown.look_paste.map(|look| EditorLookPaste {
            copy: at(look.copy),
            paste: at(look.paste),
        }),
        drop_groups: (shown.drop_groups.into_iter())
            .map(|(group, rect)| EditorDropGroup {
                group,
                rect: at(rect),
            })
            .collect(),
        scenery: latest
            .as_ref()
            .map_or(EditorScenery::None, |pass| pass.scenery),
        sceneries_standing: latest.as_ref().map_or(0, |pass| pass.sceneries_standing),
        on_its_way: latest.as_ref().map_or_default(|pass| pass.on_its_way),
        work: world.resource::<WorkUnderWay>().told(),
        busy,
        checking,
        laying: editor.views.area.views.values().any(|view| view.laying()),
        selected,
        steps,
        undoable,
        redoable,
        gpu_memory: probe::gpu_memory(world),
    }
}

fn editor_timeline(ctx: &egui::Context, timeline: ShownTimeline) -> EditorTimeline {
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    EditorTimeline {
        pointer: timeline.pointer,
        lasts: Seconds(timeline.lasts),
        playhead: Seconds(timeline.playhead),
        rect: at(timeline.rect),
        playhead_rect: at(timeline.playhead_rect),
        rows: timeline
            .rows
            .into_iter()
            .map(|row| EditorTimelineRow {
                pointer: row.pointer,
                name: row.name,
                open: row.open,
                seen: row.seen,
                rect: at(row.rect),
                eye: row.eye.map(at),
                bar: row.bar.map(|(from, to, rect)| EditorTimelineBar {
                    from: Seconds(from),
                    to: Seconds(to),
                    rect: at(rect),
                }),
                keys: row
                    .keys
                    .into_iter()
                    .map(|(moment, rect)| EditorTimelineKey {
                        at: Seconds(moment),
                        rect: at(rect),
                    })
                    .collect(),
                spans: (row.spans.into_iter())
                    .map(|(from, to, said, rect)| EditorTimelineSpan {
                        from: Seconds(from),
                        to: Seconds(to),
                        said,
                        rect: at(rect),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn editor_thing(ctx: &egui::Context, thing: ShownThing) -> EditorThing {
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    EditorThing {
        path: thing.path,
        kind: thing.kind,
        name: thing.name,
        based_on: thing.based_on.map(|based_on| EditorBasedOn {
            path: based_on.path,
            text: based_on.text,
            rect: at(based_on.rect),
            off: based_on.off.map(at),
        }),
        bases: thing.bases,
        inherits: thing.inherits,
        add: thing.add.map(at),
        legend: thing
            .legend
            .into_iter()
            .map(|(title, in_view, rect)| EditorLegendEntry {
                title,
                in_view,
                rect: at(rect),
            })
            .collect(),
        legend_button: thing.legend_button.map(at),
        fields: thing
            .fields
            .into_iter()
            .map(|field| editor_field(ctx, field))
            .collect(),
        lists: thing
            .lists
            .into_iter()
            .map(|list| EditorFieldList {
                pointer: list.pointer,
                heading: list.heading,
                rows: list
                    .rows
                    .into_iter()
                    .map(|row| EditorFieldListRow {
                        pointer: row.pointer,
                        said: row.said,
                        rect: in_sight(ctx, row.rect),
                        open: row.open,
                        marked: row.marked,
                        grip: row.marks.grip.map(at),
                        copy: row.marks.copy.map(at),
                        remove: row.marks.remove.map(at),
                        step: row.step.map(|step| EditorStepRow {
                            depth: step.depth,
                            kind: step.kind,
                            beside: step.beside,
                            lacks: step.lacks,
                            refused: step.refused,
                            running: step.running,
                        }),
                    })
                    .collect(),
                add: list.add.map(at),
            })
            .collect(),
        starts: thing.starts,
        appears: thing
            .appears
            .into_iter()
            .map(|group| editor_appears(ctx, group))
            .collect(),
        try_this: thing.tries.map(|tries| EditorTryThis {
            rect: at(tries.rect),
            refused: tries.refused,
        }),
    }
}

fn editor_appears(ctx: &egui::Context, group: ShownAppears) -> EditorAppearsGroup {
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    EditorAppearsGroup {
        title: group.title,
        said: group.none,
        rows: (group.rows.into_iter())
            .map(|row| EditorAppearance {
                path: row.path,
                name: row.name,
                note: row.note,
                rect: in_sight(ctx, row.rect),
                open: row.open.map(|open| EditorOpenAppearance {
                    pick: at(open.pick),
                    count: open.count.map(|(count, _)| count),
                    count_box: open.count.map(|(_, rect)| at(rect)),
                    chance: open.chance.map(|(chance, _)| chance),
                    chance_box: open.chance.map(|(_, rect)| at(rect)),
                    lasts: open.lasts.and_then(|(lasts, _)| lasts.map(Seconds)),
                    lasts_box: open.lasts.map(|(_, rect)| at(rect)),
                    remove: at(open.remove),
                }),
            })
            .collect(),
        adds: (group.adds.into_iter())
            .map(|(label, rect)| EditorLineButton {
                label: label.to_owned(),
                rect: in_sight(ctx, rect),
            })
            .collect(),
    }
}

fn editor_model_card(ctx: &egui::Context, card: ShownModelCard) -> EditorModelCard {
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    let told = |choice| match choice {
        PartChoice::AsItWas => EditorModelChoice::AsItWas,
        PartChoice::New => EditorModelChoice::New,
        PartChoice::NewAtItsOldLength => EditorModelChoice::NewAtItsOldLength,
    };
    let says = match card.state {
        ShownModelState::Changed(changes) => EditorModelSaid::Changed(
            (changes.into_iter())
                .map(|change| EditorModelChange {
                    says: change.says,
                    detail: change.detail,
                    chosen: told(change.chosen),
                    choices: (change.choices.into_iter())
                        .map(|(choice, rect)| EditorModelChoiceShown {
                            choice: told(choice),
                            rect: at(rect),
                        })
                        .collect(),
                })
                .collect(),
        ),
        ShownModelState::Refused(reason) => EditorModelSaid::Refused(reason),
        ShownModelState::Unknown => EditorModelSaid::Unknown,
    };
    EditorModelCard {
        model: card.model,
        rect: at(card.rect),
        says,
        buttons: card.buttons.into_iter().map(at).collect(),
    }
}

fn editor_strip(ctx: &egui::Context, strip: ShownStrip) -> EditorStrip {
    let moment = |time, at| EditorMoment {
        time,
        at: window_pos(ctx, at),
    };
    EditorStrip {
        rect: gui::zoomed_window_rect(ctx, strip.rect),
        clip: strip.clip,
        lasts: strip.lasts,
        playing: strip.playing,
        playhead: moment(strip.playhead.0, strip.playhead.1),
        marks: (strip.marks.into_iter())
            .map(|mark| EditorStripMark {
                kind: mark.kind.to_owned(),
                picked: mark.picked,
                moment: moment(mark.time, mark.at),
            })
            .collect(),
    }
}

/// Where `rect`, clipped to what shows, stands: with no area where none of it shows.
fn in_sight(ctx: &egui::Context, rect: egui::Rect) -> engine::core::math::Rect<WindowPx> {
    let shows = rect.is_positive();
    gui::zoomed_window_rect(ctx, if shows { rect } else { egui::Rect::ZERO })
}

fn editor_field(ctx: &egui::Context, field: ShownField) -> EditorField {
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    EditorField {
        pointer: field.pointer,
        label: field.label,
        rect: in_sight(ctx, field.rect),
        state: match field.stands {
            Standing::Set { .. } | Standing::Added { .. } => EditorFieldState::Own,
            Standing::Changed { back } => EditorFieldState::Changed { back },
            Standing::Inherited { from, .. } => EditorFieldState::Inherited { from },
            Standing::TakenOff { gone } | Standing::Barred { why: gone } => {
                EditorFieldState::TakenOff { gone }
            }
            Standing::Needed => EditorFieldState::Needed,
            Standing::Empty => EditorFieldState::Empty,
            Standing::Mixed { said } => EditorFieldState::Mixed { said },
            Standing::HeldBySome { said, mixed } => EditorFieldState::HeldBySome {
                said,
                mixed: mixed.is_some(),
            },
            Standing::Lacking { offered } => EditorFieldState::Lacking { offered },
            Standing::EachItsOwn { said } => EditorFieldState::EachItsOwn { said },
        },
        value: field.value,
        uses: field.uses.map(|uses| EditorDefaultUse {
            taken: uses.taken,
            own: uses.own,
        }),
        refused: field.refused,
        mark: field.mark.map(at),
        offer: field.offer.map(at),
    }
}

fn editor_picker(ctx: &egui::Context, picker: ShownPicker) -> EditorPicker {
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    let row = |row: ShownPickerRow| EditorPickerRow {
        group: row.group,
        name: row.name,
        apart: row.apart,
        file: row.file,
        lit: row.lit,
        refused: row.refused,
        rect: at(row.rect),
    };
    EditorPicker {
        pointer: picker.pointer,
        rect: at(picker.rect),
        search: at(picker.search),
        typed: picker.typed,
        new: picker.new.map(row),
        groups: picker
            .groups
            .into_iter()
            .map(|(name, count)| EditorSearchGroup { name, count })
            .collect(),
        rows: picker.rows.into_iter().map(row).collect(),
    }
}

/// The menu opened last of those open, with the rows of it in sight.
fn open_menu(ctx: &egui::Context, tree: &accesskit::TreeUpdate) -> Option<EditorMenu> {
    let menu = ui::menu::topmost(ctx)?;
    let room = egui::AreaState::load(ctx, menu.id)?.rect();
    let nodes: HashMap<accesskit::NodeId, &accesskit::Node> =
        tree.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let widgets: Vec<egui::WidgetRect> = ctx.viewport(|viewport| {
        viewport
            .prev_pass
            .widgets
            .get_layer(menu)
            .copied()
            .collect()
    });
    let rows = widgets
        .iter()
        .filter_map(|widget| {
            let node = nodes.get(&widget.id.accesskit_id())?;
            if node.role() != accesskit::Role::Button || !widget.interact_rect.is_positive() {
                return None;
            }
            let response = ctx.read_response(widget.id)?;
            Some(EditorMenuRow {
                text: node.label()?.to_owned(),
                lit: response.hovered()
                    || response.has_focus()
                    || node.toggled() == Some(accesskit::Toggled::True),
                refused: node
                    .is_disabled()
                    .then(|| node.description().unwrap_or_default().to_owned()),
                rect: gui::zoomed_window_rect(ctx, response.rect),
            })
        })
        .collect();
    let adds = shown::pass(ctx).menu.map(|menu| EditorAddMenu {
        list: menu.list,
        groups: menu
            .groups
            .into_iter()
            .map(|group| EditorAddGroup {
                title: group.title,
                rows: group
                    .rows
                    .into_iter()
                    .map(|row| EditorAddRow {
                        title: row.title,
                        about: row.about,
                        rect: in_sight(ctx, row.rect),
                        grey: row.grey,
                    })
                    .collect(),
            })
            .collect(),
    });
    Some(EditorMenu {
        rect: gui::zoomed_window_rect(ctx, room),
        rows,
        adds,
    })
}

fn window_pos(ctx: &egui::Context, at: egui::Pos2) -> Pos<WindowPx> {
    let at = at * ctx.zoom_factor();
    Pos::new(at.x, at.y)
}

fn editor_stage(ctx: &egui::Context, stage: shown::ShownStage) -> EditorStage {
    let strip = shown::pass(ctx).stage_strip.unwrap_or_default();
    EditorStage {
        viewport: gui::zoomed_window_rect(ctx, stage.rect),
        view_proj: stage.view_proj,
        origin: stage.camera.origin().at(),
        target: stage.camera.target,
        yaw: stage.camera.yaw,
        pitch: stage.camera.pitch,
        distance: stage.camera.distance,
        farthest: stage.farthest,
        marks: stage
            .marks
            .into_iter()
            .map(|(row, at)| EditorStageMark {
                row,
                at: window_pos(ctx, at),
            })
            .collect(),
        picked: stage.picked,
        pointer: stage.pointer,
        drawing: EditorDrawing {
            armed: stage.drawing.armed,
            tip: stage.drawing.tip,
            refused: stage.drawing.refused,
            notes: stage.drawing.notes,
            amount: stage.drawing.amount,
            takes_away: stage.drawing.takes_away,
            takes: stage.drawing.takes,
            water: (stage.drawing.water).map(|(level, depth)| EditorGhostWater { level, depth }),
            ghost: (stage.drawing.ghost).map(|rect| gui::zoomed_window_rect(ctx, rect)),
            storey: stage.drawing.storey,
            inside: stage.drawing.inside,
        },
        handles: stage
            .handles
            .into_iter()
            .map(|handle| editor_handle(ctx, handle))
            .collect(),
        pins: stage
            .pins
            .into_iter()
            .map(|(name, at)| EditorStagePin {
                name,
                at: window_pos(ctx, at),
            })
            .collect(),
        strip: strip_controls(ctx, strip.controls),
        shows: stage.ticks.iter().map(|&tick| tick.to_owned()).collect(),
        show_ticks: strip_controls(ctx, strip.ticks),
        hour: stage.hour.map(HourOfDay),
        spell: stage.spell,
        hidden: stage.hidden,
        readout: stage.readout,
    }
}

fn editor_handle(ctx: &egui::Context, handle: shown::ShownHandle) -> EditorHandle {
    EditorHandle {
        moves: handle.moves,
        picked: handle.picked,
        at: window_pos(ctx, handle.at),
    }
}

fn strip_controls(
    ctx: &egui::Context,
    controls: Vec<shown::ShownControl>,
) -> Vec<EditorStripControl> {
    controls
        .into_iter()
        .map(|control| EditorStripControl {
            name: control.name,
            on: control.on,
            rect: gui::zoomed_window_rect(ctx, control.rect),
        })
        .collect()
}

fn editor_catalogue(ctx: &egui::Context, catalogue: shown::ShownCatalogue) -> EditorCatalogue {
    EditorCatalogue {
        shelf: catalogue.shelf.to_owned(),
        shelves: catalogue
            .shelves
            .into_iter()
            .map(|(name, rect)| EditorShelf {
                name: name.to_owned(),
                rect: gui::zoomed_window_rect(ctx, rect),
            })
            .collect(),
        search: gui::zoomed_window_rect(ctx, catalogue.search),
        cards: catalogue
            .cards
            .into_iter()
            .map(|card| EditorCard {
                kind: card.kind,
                name: card.name,
                rect: gui::zoomed_window_rect(ctx, card.rect),
                armed: card.armed,
                refused: card.refused,
            })
            .collect(),
        hotbar: catalogue
            .hotbar
            .into_iter()
            .map(|slot| EditorHotbarSlot {
                digit: slot.digit,
                kind: slot.kind,
                kept: slot.kept,
                armed: slot.armed,
                rect: gui::zoomed_window_rect(ctx, slot.rect),
            })
            .collect(),
        narrowing: catalogue.narrowing.map(|(choice, rect)| EditorNarrowing {
            choice,
            rect: gui::zoomed_window_rect(ctx, rect),
        }),
        browse_all: catalogue.browse_all.map(|(on, rect)| EditorStripControl {
            name: "Browse all".to_owned(),
            on,
            rect: gui::zoomed_window_rect(ctx, rect),
        }),
        keep: (catalogue.keep).map(|rect| gui::zoomed_window_rect(ctx, rect)),
    }
}

fn trees(ctx: &egui::Context) -> EditorTrees {
    EditorTrees {
        trees: shown::pass(ctx)
            .trees
            .into_iter()
            .map(|tree| EditorTree {
                name: tree.name.to_owned(),
                rect: gui::zoomed_window_rect(ctx, tree.rect),
                rows: tree
                    .rows
                    .into_iter()
                    .map(|row| EditorTreeRow {
                        id: row.id,
                        name: row.name,
                        marks: row.marks.iter().map(|&mark| mark.to_owned()).collect(),
                        rect: gui::zoomed_window_rect(ctx, row.rect),
                        folder: row.folder,
                        open: row.open,
                        count: row.count,
                        detail: row.detail,
                        hidden: row.hidden,
                    })
                    .collect(),
                selected: tree.selected,
                cursor: tree.cursor,
            })
            .collect(),
    }
}

fn to_json(answer: &impl serde::Serialize) -> String {
    serde_json::to_string(answer).expect("a serializable answer")
}

fn editor_place(place: &PagePlace) -> EditorPlace {
    EditorPlace {
        file: place.file.clone(),
        pointer: place.pointer.clone(),
    }
}

fn skill_tree(ctx: &egui::Context, tree: ShownSkillTree) -> EditorSkillTree {
    let nodes = tree.nodes.into_iter().map(|node| EditorSkillNode {
        name: node.name,
        cell: node.cell,
        picked: node.picked,
        rect: node.rect.map(|rect| gui::zoomed_window_rect(ctx, rect)),
    });
    EditorSkillTree {
        nodes: nodes.collect(),
        cells: tree.cells.map(|at| window_pos(ctx, at)),
    }
}

fn editor_table(ctx: &egui::Context, table: ShownTable) -> EditorTable {
    let at = |rect| gui::zoomed_window_rect(ctx, rect);
    EditorTable {
        kind: table.kind,
        title: table.title,
        shown: table.rows,
        total: table.total,
        columns: (table.columns.into_iter())
            .map(|(id, title, rect)| EditorTableColumn {
                id,
                title,
                rect: at(rect),
            })
            .collect(),
        rows: (table.names.into_iter())
            .map(|(path, name, rect)| EditorTableRow {
                path,
                name,
                rect: at(rect),
            })
            .collect(),
        cells: (table.cells.into_iter())
            .map(|cell| EditorTableCell {
                row: cell.row,
                column: cell.column,
                text: cell.text,
                becomes: cell.becomes,
                inherited: cell.inherited,
                marked: cell.marked,
                rect: at(cell.rect),
            })
            .collect(),
        handle: table.handle.map(at),
        foot: table.foot,
        filters: (table.filters.into_iter())
            .map(|(said, rect, cross)| EditorTableFilter {
                said,
                rect: at(rect),
                cross: at(cross),
            })
            .collect(),
        add_filter: table.add_filter.map(at),
        filter_form: table.filter_form.map(|form| EditorFilterForm {
            column: form.column,
            columns: at(form.columns),
            tests: (form.tests.into_iter())
                .map(|(said, picked, rect)| EditorFilterTest {
                    said,
                    picked,
                    rect: at(rect),
                })
                .collect(),
            value: form.value.map(at),
            take: at(form.take),
        }),
        pick_columns: table.columns_button.map(at),
        work_out: table.work_out.map(at),
        formula: table.formula.map(at),
        new: table.new.map(at),
        also_written: (table.also_written.into_iter())
            .map(|(text, ticked, tick)| EditorWrittenText {
                text,
                ticked,
                tick: at(tick),
            })
            .collect(),
        change_ticked: table.change_ticked.map(at),
    }
}
