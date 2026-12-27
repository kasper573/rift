//! What things not laid on an area yet would stand there, by the code that stands them once they
//! are: what a view shows of what is about to be laid.

use super::group::{self, FlattenedOnto};
use super::{AreaReads, Flattened, LaidModule, PropPlacement, SceneNode, stand_from_ground};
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
    /// What `nodes` would stand were they laid on the area as it lies, whose own modules are
    /// `placed`. A wall opens for the ways of both.
    pub fn in_hand(self, content: &Content, placed: &[Flattened], nodes: &[SceneNode]) -> InHand {
        self.stands_in_hand(content, placed, &self.laid_in_hand(content, nodes))
    }

    /// The modules `nodes` would lay on the area as it lies.
    pub fn laid_in_hand(self, content: &Content, nodes: &[SceneNode]) -> Vec<Flattened> {
        let onto = FlattenedOnto {
            bounds: self.area().size.bounds(),
            terrains: None,
        };
        let mut laid = group::flatten(content, nodes, onto, &mut Vec::new()).modules;
        stand_from_ground(self.heights, &mut laid);
        laid
    }

    /// What `laid` would stand on the area as it lies, whose own modules are `placed`.
    pub fn stands_in_hand(
        self,
        content: &Content,
        placed: &[Flattened],
        laid: &[Flattened],
    ) -> InHand {
        let area = self.area();
        let on = LaidOn {
            content,
            heights: self.heights,
            liquid: self.liquid,
            stood: &area.stood_on,
            max_slope: area.max_slope,
        };
        let mut held = InHand::default();
        for hand in laid {
            match &hand.module {
                LaidModule::Building(building) => {
                    let foot = building.foot(self.heights);
                    let stood = building.stand(content, foot, 0, |at| Meters(on.under(at)));
                    held.pieces.extend(stood.pieces);
                    let openings = stood.openings.into_iter().map(|opening| opening.placed);
                    held.props.extend(openings);
                    let lengths = stood.lengths.into_iter().map(|(_, length)| length);
                    held.props.extend(lengths);
                }
                LaidModule::Wall(run) => {
                    let gaps: Vec<WallGap> = placed
                        .iter()
                        .chain(laid)
                        .filter_map(|other| match &other.module {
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
                module => held.stocked.extend(Stocked::of(module, area.size.bounds())),
            }
        }
        held
    }
}
