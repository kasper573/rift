//! Naming the land: an area's regions drawn from its land, as a file of names lays them out.
//! Each region grows from a spot over the land, crossing liquid and steep ground at a cost, so
//! the borders between neighbours settle in seas, along rivers and over ridges; siblings that
//! cover their parent share its land as the file balances it, and the line between two
//! neighbours is one line both borders follow point for point. The same file names the same
//! land the same way every time, so a designer changes it and names the land again until the
//! regions are as they want them.

mod grow;
mod trace;

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{ContentFile, ContentId, FolderReader, Nearby, RowCheck, serial};
use crate::core::math::{Pos, Rect};
use crate::core::units::{MeterSize, Meters};
use crate::systems::area::scene::{Holes, ModuleNode, SceneFolder, SceneNode};
use crate::systems::area::{AreaDef, AreaModule};
use crate::systems::region::{MapIndicator, RegionDef, RegionKey};

pub use grow::Land;
use grow::Seeding;

pub type LandNamesId = ContentId<LandNamesDef>;

/// How the regions of a land are laid out: its outermost regions, which cover all of the area
/// that names the file.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandNamesDef {
    /// How the outermost regions share the area.
    #[schemars(extend("default" = Balance::default()))]
    #[serde(default, skip_serializing_if = "Balance::is_land")]
    pub balance: Balance,
    pub regions: Vec<NamedLand>,
}

/// One region of a land: what it is named by and called, where it grows from, and the regions
/// within it. A region with a reach grows only that far from its spot, walked over the land at
/// its cost; without one, it and its siblings cover their parent between them. Siblings are all
/// one or all the other.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedLand {
    pub key: RegionKey,
    /// What players read.
    pub name: String,
    /// The spot it grows from: without one, the middle of the land it is given.
    #[schemars(with = "Option<serial::PosRow>")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serial::opt_pos",
        deserialize_with = "serial::opt_pos_from"
    )]
    pub at: Option<Pos<Meters>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<Meters>,
    /// How the map shows it.
    #[schemars(extend("default" = MapIndicator::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub map_indicator: MapIndicator,
    /// How the regions within it share it.
    #[schemars(extend("default" = Balance::default()))]
    #[serde(default, skip_serializing_if = "Balance::is_land")]
    pub balance: Balance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<NamedLand>,
}

/// How siblings that cover their parent share it: each as much land as the others, or each as
/// far as the land lets it grow.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Balance {
    #[default]
    Land,
    None,
}

impl Balance {
    fn is_land(&self) -> bool {
        *self == Balance::Land
    }
}

impl ContentFile for LandNamesDef {
    const TABLE: &'static str = "land_names";

    fn fresh(_: &Nearby) -> Result<LandNamesDef, String> {
        Ok(LandNamesDef {
            balance: Balance::Land,
            regions: Vec::new(),
        })
    }

    fn check(&self, cx: &mut RowCheck) {
        let mut keys = Vec::new();
        check_siblings(&self.regions, "/regions", &mut keys, cx);
    }
}

/// Holds the regions at `pointer` to one way of growing, each key to one region of the file,
/// and each reach to more than nothing.
fn check_siblings<'a>(
    regions: &'a [NamedLand],
    pointer: &str,
    keys: &mut Vec<&'a RegionKey>,
    cx: &mut RowCheck,
) {
    let reaching = regions
        .iter()
        .filter(|region| region.reach.is_some())
        .count();
    if reaching != 0 && reaching != regions.len() {
        cx.error(
            pointer,
            "siblings grown two ways",
            format!("{reaching} of {} with a reach", regions.len()),
            "regions that all have a reach, or none",
        );
    }
    for (index, region) in regions.iter().enumerate() {
        let at = format!("{pointer}/{index}");
        if keys.contains(&&region.key) {
            cx.error(
                format!("{at}/key"),
                "duplicate name",
                &region.key.0,
                "a key no other region of the file has",
            );
        }
        keys.push(&region.key);
        if let Some(reach) = region.reach.filter(|reach| reach.0 <= 0.0) {
            cx.error(
                format!("{at}/reach"),
                "out of range",
                reach.0,
                "more than 0 m",
            );
        }
        check_siblings(&region.regions, &format!("{at}/regions"), keys, cx);
    }
}

/// The folder of an area's scene the regions named from its land are written into, replaced
/// every time the land is named.
pub const NAMED_FOLDER: &str = "Regions";

/// The regions drawn of a land, each with how deep it lies in the tree of them, and the keys
/// of those left out because they had no land to grow on.
pub struct NamedRegions {
    pub drawn: Vec<(usize, RegionDef)>,
    pub left_out: Vec<RegionKey>,
}

/// Names the land of `area` as the file it names lays out, read through `reader`: the regions
/// drawn into its scene in place of those drawn before.
pub fn name_named(reader: &FolderReader, area: &mut AreaDef) -> Result<NamedRegions, String> {
    let names = area.names.ok_or("the area names no file of land names")?;
    let path = reader
        .path_of(names)
        .ok_or("the area's land names are no file")?;
    let names: LandNamesDef = reader
        .read(path)
        .map_err(|errors| format!("{path} does not read as land names: {errors:?}"))?;
    Ok(name(&names, area))
}

/// Draws the regions `names` lays out from the land of `area` into its scene, in a locked
/// folder of their own that replaces the one drawn before. A region whose key a region outside
/// that folder has is left as it is drawn there: a designer took it over. One whose key the
/// area leaves unnamed is left out.
pub fn name(names: &LandNamesDef, area: &mut AreaDef) -> NamedRegions {
    let kept: Vec<SceneNode> = area
        .scene
        .iter()
        .filter(|node| !matches!(node, SceneNode::Folder(folder) if folder.label == NAMED_FOLDER))
        .cloned()
        .collect();
    let mut not_drawn = area.unnamed.clone();
    keys_of(&kept, &mut not_drawn);
    let mut named = NamedRegions {
        drawn: Vec::new(),
        left_out: Vec::new(),
    };
    let land = Land::of(area);
    let ring = rect_ring(area.size.meters().bounds());
    divide(
        &land,
        &ring,
        None,
        (&names.regions, names.balance),
        0,
        &mut named,
    );
    let laid: Vec<(usize, RegionDef)> = named
        .drawn
        .iter()
        .filter(|(_, region)| {
            region
                .key
                .as_ref()
                .is_none_or(|key| !not_drawn.contains(key))
        })
        .cloned()
        .collect();
    let mut scene = kept;
    scene.push(SceneNode::Folder(SceneFolder {
        label: NAMED_FOLDER.to_owned(),
        hidden: false,
        locked: true,
        children: nest(&laid, None),
    }));
    area.scene = Arc::new(scene);
    named
}

/// The keys of every region among `nodes` and the folders in them.
fn keys_of(nodes: &[SceneNode], keys: &mut Vec<RegionKey>) {
    for node in nodes {
        match node {
            SceneNode::Folder(folder) => keys_of(&folder.children, keys),
            node => {
                if let Some(AreaModule::Region(region)) = node.as_module() {
                    keys.extend(region.key.clone());
                }
            }
        }
    }
}

/// Draws `parts` within `parent`, whose border is `ring`, at `depth`, and the regions within
/// each in turn.
fn divide(
    land: &Land,
    ring: &[Pos<Meters>],
    parent: Option<&RegionKey>,
    (parts, balance): (&[NamedLand], Balance),
    depth: usize,
    named: &mut NamedRegions,
) {
    if parts.is_empty() {
        return;
    }
    let seeding: Vec<Seeding> = parts
        .iter()
        .map(|part| Seeding {
            at: part.at,
            reach: part.reach,
        })
        .collect();
    let borders = if parts.iter().all(|part| part.reach.is_none()) {
        grow::cover(land, ring, &seeding, balance)
    } else {
        grow::around(land, ring, &seeding)
    };
    for (part, border) in parts.iter().zip(borders) {
        let Some(border) = border else {
            named.left_out.push(part.key.clone());
            continue;
        };
        named.drawn.push((
            depth,
            RegionDef {
                within: parent.cloned(),
                map_indicator: part.map_indicator,
                ..RegionDef::named(part.key.clone(), part.name.clone(), border.clone())
            },
        ));
        divide(
            land,
            &border,
            Some(&part.key),
            (&part.regions, part.balance),
            depth + 1,
            named,
        );
    }
}

/// The scene nodes of the regions within `parent`: each one's module, and a folder of the
/// regions within it after it.
fn nest(drawn: &[(usize, RegionDef)], parent: Option<&RegionKey>) -> Vec<SceneNode> {
    let mut nodes = Vec::new();
    for (_, region) in drawn
        .iter()
        .filter(|(_, region)| region.within.as_ref() == parent)
    {
        nodes.push(SceneNode::module(ModuleNode {
            label: region.name.clone(),
            hidden: false,
            locked: false,
            module: AreaModule::Region(region.clone()),
            holes: Holes::default(),
        }));
        let within = nest(drawn, region.key.as_ref());
        if !within.is_empty() {
            nodes.push(SceneNode::Folder(SceneFolder {
                label: format!("Within {}", region.name.as_deref().unwrap_or_default()),
                hidden: false,
                locked: false,
                children: within,
            }));
        }
    }
    nodes
}

fn rect_ring(rect: Rect<Meters>) -> Vec<Pos<Meters>> {
    vec![
        Pos::new(rect.min_x(), rect.min_y()),
        Pos::new(rect.max_x(), rect.min_y()),
        Pos::new(rect.max_x(), rect.max_y()),
        Pos::new(rect.min_x(), rect.max_y()),
    ]
}
