//! The editor's probe: answers a driver's questions about the editor as it runs, each with a frame
//! after it, as the client's probe answers about the game.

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
    self, DrawnUi, EditorCard, EditorCatalogue, EditorDrawing, EditorFrameQuestion,
    EditorHotbarSlot, EditorPanel, EditorScenery, EditorShelf, EditorSnapshot, EditorStage,
    EditorStageGlance, EditorStageMark, EditorTree, EditorTreeRow, EditorTrees, FrameSamples,
    ProbeGlance, ProbeInput, ProbeInputSeen, ProbeInterfacePlugin, ReadsUi,
};

use crate::app::{DrawnPasses, Editor, keep_pass, primary_context};
use crate::shown;

/// Marks an editor a probe watches: whether the probe asked this frame for what the stage shows,
/// which only a probe reads of the interface's pass, so the pass works that out only then, and
/// the spots of the ground it asked the stage to place in the window.
#[derive(Resource, Default)]
pub struct Probed {
    pub stage_asked: bool,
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
    probed.stage_asked = snapshot_asked
        || !probed.spots.is_empty()
        || probe
            .asked
            .iter()
            .any(|question| matches!(question, EditorFrameQuestion::Stage));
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
                stage: shown::pass(&ctx).stage.map(editor_stage),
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
                    .map(|_| placed.next().flatten().map(|at| Pos::new(at.x, at.y)))
                    .collect();
                to_json(&shown)
            }
            EditorFrameQuestion::Measures { systems } => to_json(&probe::measures(world, systems)),
        };
        answers.give(&answer);
    }
}

/// The input the editor read this frame.
fn input(world: &mut World, ctx: &ui::egui::Context) -> ProbeInput {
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

fn snapshot(world: &mut World, ctx: &ui::egui::Context) -> EditorSnapshot {
    let input = input(world, ctx);
    let window = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()
        .cloned();
    let latest = world.resource::<DrawnPasses>().latest().cloned();
    let editor = world.resource::<Editor>();
    let unsaved = editor
        .project
        .as_ref()
        .map_or(0, |project| project.unsaved().len());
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
    let shown = shown::pass(ctx);
    let ui = world
        .resource::<DrawnUi>()
        .tree()
        .map(|tree| probe::interface_elements(ctx, tree, |_| false))
        .unwrap_or_default();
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
            .chain(shown.covers.iter().copied().map(gui::window_rect))
            .collect(),
        menu_open: ui::egui::Popup::is_any_open(ctx),
        panels: shown
            .panels
            .iter()
            .map(|&(name, rect)| EditorPanel {
                name: name.to_owned(),
                rect: gui::window_rect(rect),
            })
            .collect(),
        tab: latest.as_ref().and_then(|pass| pass.tab.clone()),
        stage: shown.stage.map(editor_stage),
        catalogue: shown.catalogue.map(editor_catalogue),
        scenery: latest
            .as_ref()
            .map_or(EditorScenery::None, |pass| pass.scenery),
        sceneries_standing: latest.as_ref().map_or(0, |pass| pass.sceneries_standing),
        on_its_way: latest.as_ref().map_or_default(|pass| pass.on_its_way),
        work: world.resource::<WorkUnderWay>().told(),
        busy,
        checking,
        laying: editor.views.area.views.values().any(|view| view.laying()),
        told: editor.toast.as_ref().map(|(text, _)| text.clone()),
        selected,
        undoable,
        redoable,
        unsaved,
        gpu_memory: probe::gpu_memory(world),
    }
}

fn editor_stage(stage: shown::ShownStage) -> EditorStage {
    EditorStage {
        viewport: gui::window_rect(stage.rect),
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
                at: Pos::new(at.x, at.y),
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

fn editor_catalogue(catalogue: shown::ShownCatalogue) -> EditorCatalogue {
    EditorCatalogue {
        shelf: catalogue.shelf.to_owned(),
        shelves: catalogue
            .shelves
            .into_iter()
            .map(|(name, rect)| EditorShelf {
                name: name.to_owned(),
                rect: gui::window_rect(rect),
            })
            .collect(),
        search: gui::window_rect(catalogue.search),
        cards: catalogue
            .cards
            .into_iter()
            .map(|card| EditorCard {
                kind: card.kind,
                name: card.name,
                rect: gui::window_rect(card.rect),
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
                rect: gui::window_rect(slot.rect),
            })
            .collect(),
    }
}

fn trees(ctx: &ui::egui::Context) -> EditorTrees {
    EditorTrees {
        trees: shown::pass(ctx)
            .trees
            .into_iter()
            .map(|tree| EditorTree {
                name: tree.name.to_owned(),
                rect: gui::window_rect(tree.rect),
                rows: tree
                    .rows
                    .into_iter()
                    .map(|row| EditorTreeRow {
                        id: row.id,
                        rect: gui::window_rect(row.rect),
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
