//! What things not laid on an area yet would stand there, by the code that stands them once they
//! are: what a view shows of what is about to be laid.

use std::sync::Arc;

use super::group;
use super::standing::from_foot;
use super::{AreaReads, LaidModule, PlacedModule, PlacedModules, PropPlacement, SceneNode};
use crate::core::content::Content;
use crate::core::units::{MeterSize, Meters};
use crate::systems::build::{BuiltPiece, LaidOn, LaidWork, WallGap};
use crate::systems::spawner::Stocked;

/// What the buildings, the walls and the lives of some nodes would stand.
#[derive(Default)]
pub struct InHand {
    /// What the engine builds of its buildings and walls.
    pub pieces: Vec<BuiltPiece>,
    /// The props of its buildings and walls: what is set in them, their gates and their lengths.
    pub props: Vec<PropPlacement>,
    /// The things it would place by themselves.
    pub things: Vec<PropPlacement>,
    /// What it would keep stocked by a count.
    pub stocked: Vec<Stocked>,
}

impl AreaReads<'_> {
    /// The modules `nodes` would lay on the area as it lies.
    pub fn laid_in_hand(self, content: &Content, nodes: &[SceneNode]) -> PlacedModules {
        let bounds = self.area().size.bounds();
        let mut laid = group::flatten(content, nodes, bounds, &mut Vec::new()).modules;
        let files = self.area().shapes.files();
        let files = (self.off).map_or_else(|| files.at_hand(), |off| files.whole(off));
        for placed in laid.modules.iter_mut() {
            if placed.foot.is_some() {
                let stands = Arc::make_mut(&mut placed.laid);
                from_foot(files, stands);
                stands.foot = None;
            }
        }
        laid
    }

    /// What `laid` would stand on the area as it lies. A wall opens for the ways of `beside`, those
    /// of the area's own modules that may cross it, and for those laid with it.
    pub fn stands_in_hand<'a>(
        self,
        content: &Content,
        beside: impl Iterator<Item = &'a PlacedModule> + Clone,
        laid: &PlacedModules,
    ) -> InHand {
        let area = self.area();
        let on = LaidOn {
            content,
            upon: &self,
            max_slope: area.max_slope,
        };
        let mut held = InHand::default();
        for hand in laid {
            match &hand.module {
                LaidModule::Building(building) => {
                    let foot = building.foot(self.heights);
                    let stood = building.stand(content, foot, None, |at| Meters(on.under(at)));
                    held.pieces.extend(stood.pieces);
                    let openings = stood.openings.into_iter().map(|opening| opening.placed);
                    held.props.extend(openings);
                    let lengths = stood.lengths.into_iter().map(|(_, length)| length);
                    held.props.extend(lengths);
                }
                LaidModule::Wall(run) => {
                    let gaps: Vec<WallGap> = beside
                        .clone()
                        .map(|other| &other.module)
                        .chain(laid.iter().map(|other| &other.module))
                        .filter_map(|module| match module {
                            LaidModule::Way(way) => Some(way.gaps_in(content, &run.points)),
                            _ => None,
                        })
                        .flatten()
                        .collect();
                    let mut work = LaidWork::default();
                    run.lay(&on, &gaps, &mut work);
                    held.pieces.extend(work.pieces);
                    held.props
                        .extend(work.props.into_iter().map(|laid| laid.placed));
                }
                LaidModule::Object(object) => held.things.extend(object.standing()),
                LaidModule::Prop(placed) => held.things.push(placed.clone()),
                module => held
                    .stocked
                    .extend(Stocked::of(module, || area.size.bounds())),
            }
        }
        held
    }
}
