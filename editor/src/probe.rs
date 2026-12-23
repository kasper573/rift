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
use engine::core::units::{Meters, WindowPx};
use engine::core::work::WorkUnderWay;
use engine::systems::probe::socket::ProbeSocket;
use engine::systems::probe::{
    self, DrawnUi, EditorBasedOn, EditorCard, EditorCatalogue, EditorDrawing, EditorField,
    EditorFieldState, EditorFrameQuestion, EditorHotbarSlot, EditorKeyboard, EditorLegendEntry,
    EditorLine, EditorLineButton, EditorLinePlace, EditorMarkedPlace, EditorMenu, EditorMenuRow,
    EditorNaming, EditorPlace, EditorProblem, EditorRegionShown, EditorScenery, EditorSearch,
    EditorSearchAnswer, EditorSearchGroup, EditorSectionShown, EditorShelf, EditorSnapshot,
    EditorStage, EditorStageGlance, EditorStageMark, EditorTab, EditorThing, EditorTree,
    EditorTreeRow, EditorTrees, FrameSamples, ProbeGlance, ProbeInput, ProbeInputSeen,
    ProbeInterfacePlugin, ReadsUi,
};
use ui::egui::{self, accesskit};

use crate::app::{DrawnPasses, Editor, keep_pass, primary_context};
use crate::forms::Standing;
use crate::landing::PagePlace;
use crate::shown::ShownThing;
use crate::{lists, shell, shown};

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
    let socket = ProbeSocket::<EditorFrameQuestion>::connect(driver, |line| {
        bevy::log::error!("the editor's probe was asked {line}, which it doesn't answer");
        std::process::exit(1);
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
) {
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
    let top_bar = shell::top_bar::told(editor);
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
        menu_open: egui::Popup::is_any_open(ctx),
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
        thing: shown.thing.map(|thing| editor_thing(ctx, thing)),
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
                    left: place.left.to_owned(),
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
                    kind: answer.kind.map(str::to_owned),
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
        fields: thing
            .fields
            .into_iter()
            .map(|field| EditorField {
                pointer: field.pointer,
                label: field.label,
                rect: at(if field.rect.is_positive() {
                    field.rect
                } else {
                    egui::Rect::ZERO
                }),
                state: match field.stands {
                    Standing::Set { .. } => EditorFieldState::Own,
                    Standing::Changed { back } => EditorFieldState::Changed { back },
                    Standing::Inherited { from, .. } => EditorFieldState::Inherited { from },
                    Standing::TakenOff { gone } => EditorFieldState::TakenOff { gone },
                    Standing::Needed => EditorFieldState::Needed,
                    Standing::Empty => EditorFieldState::Empty,
                },
                refused: field.refused,
                mark: field.mark.map(at),
            })
            .collect(),
    }
}

/// The menu opened last of those open, with the rows of it in sight.
fn open_menu(ctx: &egui::Context, tree: &accesskit::TreeUpdate) -> Option<EditorMenu> {
    let layers: Vec<egui::LayerId> = ctx.memory(|memory| memory.layer_ids().collect());
    let menu = layers.into_iter().rev().find(|layer| {
        layer.order == egui::Order::Foreground && egui::Popup::is_id_open(ctx, layer.id)
    })?;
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
    Some(EditorMenu {
        rect: gui::zoomed_window_rect(ctx, room),
        rows,
    })
}

fn window_pos(ctx: &egui::Context, at: egui::Pos2) -> Pos<WindowPx> {
    let at = at * ctx.zoom_factor();
    Pos::new(at.x, at.y)
}

fn editor_stage(ctx: &egui::Context, stage: shown::ShownStage) -> EditorStage {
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
            points: stage.drawing.points,
            storey: stage.drawing.storey,
            inside: stage.drawing.inside,
        },
    }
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
                pinned: slot.pinned,
                armed: slot.armed,
                rect: gui::zoomed_window_rect(ctx, slot.rect),
            })
            .collect(),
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
                    })
                    .collect(),
                selected: tree.selected,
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
