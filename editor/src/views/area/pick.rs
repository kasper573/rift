use crate::tabs::file_title;
use engine::core::content::ContentFile;
use engine::core::math::Pos;
use engine::core::script::ScriptDef;
use engine::core::units::Meters;
use engine::systems::area::AreaModuleKind;
use engine::systems::area::blueprint::BlueprintDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::scene::{ModuleNode, SceneNode};
use engine::systems::build::{BuildingStyleDef, ClimbDef, FloorDef, WallDef};
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::population::PopulationDef;
use engine::systems::way::WayDef;

use super::{AreaFrame, modules, nodes, shapes};
use crate::app::{BottomTab, Editor};
use crate::modal::{ModalDialog, PickRowDialog, PickRowThen};
use crate::schema;
use crate::views::sound;

/// The type of file a module of `kind` names, picked when one is added: whose npc, which blueprint.
pub(crate) fn named_table(kind: AreaModuleKind) -> Option<&'static str> {
    match kind {
        AreaModuleKind::Spawner | AreaModuleKind::Population => Some(PopulationDef::TABLE),
        AreaModuleKind::Resident => Some(NpcDef::TABLE),
        AreaModuleKind::Blueprint => Some(BlueprintDef::TABLE),
        AreaModuleKind::Script => Some(ScriptDef::TABLE),
        AreaModuleKind::Prop | AreaModuleKind::Strewn => Some(PropDef::TABLE),
        AreaModuleKind::Building => Some(BuildingStyleDef::TABLE),
        AreaModuleKind::Liquid => Some(LiquidDef::TABLE),
        AreaModuleKind::Floor => Some(FloorDef::TABLE),
        AreaModuleKind::Wall => Some(WallDef::TABLE),
        AreaModuleKind::Way => Some(WayDef::TABLE),
        AreaModuleKind::Climb => Some(ClimbDef::TABLE),
        AreaModuleKind::Object
        | AreaModuleKind::Fog
        | AreaModuleKind::Light
        | AreaModuleKind::CharacterPlace
        | AreaModuleKind::Overlook
        | AreaModuleKind::Region => None,
    }
}

/// Asks which file a new module of `kind` names, then adds it at `at`, or area-wide without one, to
/// `bundle`'s insertion folder.
pub(crate) fn pick_then_add(
    editor: &mut Editor,
    bundle: &str,
    kind: AreaModuleKind,
    at: Option<Pos<Meters>>,
) {
    let Some(table) = named_table(kind) else {
        return;
    };
    editor.dialogs.push(ModalDialog::PickRow(PickRowDialog {
        title: format!("Pick a {table} for the new {}", schema::title(kind.tag())),
        table: table.to_owned(),
        search: String::new(),
        picked: None,
        options: Vec::new(),
        then: PickRowThen::AddModule {
            area: bundle.to_owned(),
            kind,
            at,
        },
    }));
}

/// Adds a module of `kind` at `at`, or area-wide without one, to `area`, naming the file at
/// `picked`.
pub(crate) fn add_picked(
    editor: &mut Editor,
    area: &str,
    kind: AreaModuleKind,
    at: Option<Pos<Meters>>,
    picked: &str,
) {
    let Some(reader) = editor.reader() else {
        return;
    };
    let module = match modules::module_template(&reader, kind, at, Some(picked)) {
        Ok(module) => module,
        Err(why) => {
            editor.toast(why);
            return;
        }
    };
    let label = format!(
        "Add {} to {}",
        shapes::label(&module, reader.as_ref()),
        file_title(area)
    );
    nodes::add(
        editor,
        area,
        vec![SceneNode::Module(ModuleNode::new(module))],
        &label,
    );
}

pub fn listen(editor: &mut Editor, frame: &AreaFrame, ground: Pos<Meters>) {
    let Some(area) = frame.area_id() else {
        return;
    };
    let sky = super::shown_sky(editor, frame);
    sound::listen(editor, &frame.content, area, ground, &sky);
    editor.bottom_tab = BottomTab::Listen;
}
