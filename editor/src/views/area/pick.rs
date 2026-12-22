use engine::core::math::Pos;
use engine::core::units::StoreyPos;
use engine::core::units::{Meters, Storey};
use engine::systems::area::AreaModule;
use engine::systems::area::blueprint::Flattened;
use engine::systems::area::soundscape::ZoneSource;
use engine::systems::liquid::LiquidLaid;

use super::{AreaFrame, StagePart};
use crate::app::Editor;
use crate::views::sound::{self, SourcePick};

/// Hears what a player standing at `ground` on `storey` hears, and shows it.
pub fn listen(editor: &mut Editor, frame: &AreaFrame, ground: Pos<Meters>, storey: Storey) {
    hear(editor, frame, StoreyPos::new(ground, storey));
    editor.views.area.under = StagePart::Listening;
}

/// Hears the area of `frame` from `at`, under the sky the stage shows.
pub(super) fn hear(editor: &mut Editor, frame: &AreaFrame, at: StoreyPos) {
    let Some(area) = frame.area_id() else {
        return;
    };
    let sky = super::shown_sky(editor, frame);
    sound::listen(editor, &frame.content, area, at, &sky, |source| {
        source_pick(frame, source)
    });
}

/// What a click on the name of what makes a sound picks: the node of the scene that lays it, or
/// the file of the terrain that sounds.
fn source_pick(frame: &AreaFrame, source: &ZoneSource) -> Option<SourcePick> {
    let placed = &frame.picture.placed;
    let node =
        |found: Option<&Flattened>| found.map(|placed| SourcePick::Node(placed.origin.clone()));
    match source {
        ZoneSource::Region { soundscape, border } => node(placed.iter().find(|placed| {
            matches!(&placed.module, AreaModule::Region(region)
                if region.soundscape == Some(*soundscape) && *region.border == **border)
        })),
        ZoneSource::Prop { prop, at } => node(placed.iter().find(|placed| {
            matches!(&placed.module, AreaModule::Prop(placement)
                if placement.prop == *prop && placement.at == *at)
        }))
        .or_else(|| frame.hit(*at).map(SourcePick::Node)),
        ZoneSource::Liquid(heard) => {
            let off = |laid: &LiquidLaid| {
                laid.points()
                    .iter()
                    .map(|point| (*point - heard.nearest).length())
                    .fold(f64::INFINITY, f64::min)
            };
            let liquids = placed.iter().filter_map(|placed| match &placed.module {
                AreaModule::Liquid(
                    laid @ (LiquidLaid::Body { liquid, .. } | LiquidLaid::Path { liquid, .. }),
                ) if *liquid == heard.liquid => Some((off(laid), placed)),
                _ => None,
            });
            node(
                liquids
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, placed)| placed),
            )
        }
        ZoneSource::Ground { terrain, .. } => {
            Some(SourcePick::File(terrain.path(&frame.content).to_owned()))
        }
    }
}
