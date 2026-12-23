use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, FileShape, Loading, RowCheck, SchemaMark,
};
use crate::core::text::LineText;
use crate::systems::actor::held::ToolInHand;
use crate::systems::actor::skeleton::{Declared, MoveName};
use crate::systems::area::PropId;
use crate::systems::equipment::category::EquipmentCategoryDef;
use crate::systems::interface::CursorPicture;
use crate::systems::item::Grip;
use crate::systems::messages;

pub type WorkId = ContentId<WorkDef>;

/// A labour, such as felling, mining, brewing or carving: how it looks and sounds whoever does it
/// and whatever is worked, so harvests, recipes and tools all name the same few.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkDef {
    /// The move its worker makes over and over.
    #[serde(rename = "move")]
    pub makes: MoveName,
    /// What is seen in the worker's hand meanwhile.
    #[schemars(transform = SchemaMark::Blank.with("what is in hand already"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<PropId>,
    /// How what is held sits in the hand.
    #[schemars(extend("default" = Grip::default()))]
    #[serde(default, skip_serializing_if = "Grip::is_identity")]
    pub grip: Grip,
    /// The cursor over what is harvested by it.
    #[schemars(transform = SchemaMark::Blank.with("the hand"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<CursorPicture>,
    /// Heard as each move of the work lands, in place of the sounds of the move's clip.
    #[schemars(transform = SchemaMark::Blank.with("the clip's own"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lands_sound: Option<SfxId>,
    /// Heard as the last of what is harvested is taken.
    #[schemars(transform = SchemaMark::Blank.with("silent"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran_out_sound: Option<SfxId>,
}

impl WorkDef {
    /// What its worker holds in place of what is in hand.
    pub fn tool(&self) -> Option<ToolInHand> {
        self.holds.map(|prop| ToolInHand {
            prop,
            grip: self.grip,
        })
    }
}

impl ContentFile for WorkDef {
    const TABLE: &'static str = "work";
    const SHAPE: FileShape = FileShape::Row;
}

impl WorkId {
    /// Whether bare hands do it: no category of tools does.
    pub fn by_hand(self, content: &Content) -> bool {
        self.tools(content).next().is_none()
    }

    /// The tools that do it as a player reads them, each name once.
    pub fn tools_named(self, content: &Content) -> LineText {
        let mut names: Vec<&str> = Vec::new();
        for tool in self.tools(content) {
            if !names.contains(&tool.name.as_str()) {
                names.push(&tool.name);
            }
        }
        let names = names.into_iter().map(LineText::plain).collect();
        messages::of(content).interface.either(names)
    }

    fn tools(self, content: &Content) -> impl Iterator<Item = &EquipmentCategoryDef> {
        content
            .table::<EquipmentCategoryDef>()
            .rows()
            .filter(move |category| category.work == Some(self))
    }
}

/// Every labour's move is one some skeleton declares, and its cursor points with its own picture.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let declared = content.built::<Declared>();
    for (id, work) in loading.rows::<WorkDef>(&content) {
        if !declared.moves.contains(&work.makes) {
            let problem = ContentProblem::new(
                "undeclared move",
                work.makes.as_str(),
                "a move some skeleton's set declares",
            );
            loading.row_error(id, "/move", problem);
        }
        if let Some(cursor) = &work.cursor {
            let mut check = RowCheck::default();
            cursor.check(&content, "/cursor", &mut check);
            loading.row_errors(id, check);
        }
    }
}
