use engine::core::math::Pos;
use engine::core::units::Meters;

use crate::views::area::nodes::CopiedNodes;
use crate::views::look_paste::LookClip;
pub use crate::views::spreadsheet::TableClip;

/// What was copied last: nodes of a scene, cells of a table, or what somebody looks like.
#[derive(Clone)]
pub enum Clipboard {
    Scene(SceneClip),
    Table(TableClip),
    Look(LookClip),
}

/// Nodes copied out of the scene of the area or saved group `from`, moved so what they cover starts
/// at the map's top-left; `origin` is where it started.
#[derive(Clone)]
pub struct SceneClip {
    pub from: String,
    pub nodes: CopiedNodes,
    pub count: usize,
    pub origin: Pos<Meters>,
}

impl Clipboard {
    pub fn scene(&self) -> Option<&SceneClip> {
        match self {
            Clipboard::Scene(clip) => Some(clip),
            Clipboard::Table(_) | Clipboard::Look(_) => None,
        }
    }
}
