//! `rift regions`: draws an area's regions from its land, as a spec lays them out. Each region
//! grows from a spot over the land, crossing liquid and steep ground at a cost, so the borders
//! between neighbours settle in seas, along rivers and over ridges; siblings that cover their
//! parent share its land as the spec balances it, and the line between two neighbours is one line
//! both borders follow point for point. The same spec draws the same regions every run, so a
//! designer changes the spec and runs it again until the regions are as they want them.

mod grow;
mod land;
mod trace;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use engine::core::content::{FilesystemFolder, FolderReader};
use engine::core::math::{Pos, Rect};
use engine::core::units::Meters;
use engine::systems::area::scene::{Holes, ModuleNode, SceneFolder, SceneNode};
use engine::systems::area::{AreaDef, AreaModule, ClimateDef};
use engine::systems::region::{MapIndicator, RegionDef, RegionKey};
use engine::systems::registry;
use serde::Deserialize;

use grow::{Land, Seeding};

/// How the regions of an area are laid out: the area, by its path in the game folder, and its
/// outermost regions, which cover all of it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionsSpec {
    pub area: String,
    #[serde(default)]
    pub balance: Balance,
    pub regions: Vec<RegionSpec>,
}

/// One region: what it is named by and called, where it grows from, and the regions within it.
/// A region with a reach grows only that far from its spot, walked over the land at its cost;
/// without one, it and its siblings cover their parent between them. Siblings are all one or
/// all the other.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionSpec {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub at: Option<Spot>,
    #[serde(default)]
    pub reach: Option<f64>,
    /// How the map shows it.
    #[serde(default)]
    pub map_indicator: MapIndicator,
    /// How the regions within it share it.
    #[serde(default)]
    pub balance: Balance,
    #[serde(default)]
    pub regions: Vec<RegionSpec>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
}

/// How siblings that cover their parent share it: each as much land as the others, or each as
/// far as the land lets it grow.
#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Balance {
    #[default]
    Land,
    None,
}

/// The folder of the area's scene the regions are written into, replaced on every run.
const FOLDER: &str = "Regions";

pub fn run(game: &Path, spec: &Path, stills: Option<&Path>) {
    let text = fs::read_to_string(spec)
        .unwrap_or_else(|error| panic!("{} does not read: {error}", spec.display()));
    let spec: RegionsSpec = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is not a regions spec: {error}", spec.display()));
    let reader = FolderReader::new(registry(), Arc::new(FilesystemFolder(game.to_path_buf())));
    let mut area: AreaDef = reader
        .read(&spec.area)
        .unwrap_or_else(|errors| panic!("{} does not read as an area: {errors:?}", spec.area));
    let air = reader
        .path_of(area.climate)
        .and_then(|climate| reader.read::<ClimateDef>(climate).ok())
        .and_then(|climate| climate.air);
    let land = Land::of(&area);
    let whole = area.size.bounds();
    let ring = rect_ring(whole);
    let mut drawn: Vec<(usize, RegionDef)> = Vec::new();
    divide(
        &land,
        &ring,
        None,
        &spec.regions,
        spec.balance,
        0,
        &mut drawn,
    );
    if let Some(stills) = stills {
        trace::stills(&land, whole, &drawn, stills);
    }
    for (depth, region) in &drawn {
        let ground = land::Ground::of(&area, air, &region.border);
        println!("{}{}: {ground}", "  ".repeat(*depth), name_of(region));
    }
    let regions = drawn.len();
    let mut scene: Vec<SceneNode> = area
        .scene
        .iter()
        .filter(|node| !matches!(node, SceneNode::Folder(folder) if folder.label == FOLDER))
        .cloned()
        .collect();
    scene.push(SceneNode::Folder(SceneFolder {
        label: FOLDER.to_owned(),
        hidden: false,
        locked: false,
        children: nest(&drawn, None),
    }));
    area.scene = Arc::new(scene);
    let written = reader
        .write(&spec.area, &area)
        .unwrap_or_else(|error| panic!("{} does not write: {error}", spec.area));
    for (file, bytes) in &written.files {
        let target = game.join(file);
        let unchanged = fs::read(&target).is_ok_and(|held| held == *bytes);
        if !unchanged {
            fs::write(&target, bytes).expect("a file of the area written");
        }
    }
    println!("{}: {regions} regions drawn", spec.area);
}

/// Draws `parts` within `parent`, whose border is `ring`, at `depth`, and the regions within
/// each in turn.
fn divide(
    land: &Land,
    ring: &[Pos<Meters>],
    parent: Option<&RegionKey>,
    parts: &[RegionSpec],
    balance: Balance,
    depth: usize,
    drawn: &mut Vec<(usize, RegionDef)>,
) {
    if parts.is_empty() {
        return;
    }
    let reaching = parts.iter().filter(|part| part.reach.is_some()).count();
    assert!(
        reaching == 0 || reaching == parts.len(),
        "the regions within {} either all have a reach or none does",
        parent.map_or("the area", |key| key.0.as_str())
    );
    let seeding: Vec<Seeding> = parts
        .iter()
        .map(|part| Seeding {
            at: part.at.map(|spot| Pos::new(spot.x, spot.y)),
            reach: part.reach.map(Meters),
        })
        .collect();
    let borders = if reaching == 0 {
        grow::cover(land, ring, &seeding, balance)
    } else {
        grow::around(land, ring, &seeding)
    };
    for (part, border) in parts.iter().zip(borders) {
        let Some(border) = border else {
            eprintln!("{}: no land to grow on, left out", part.key);
            continue;
        };
        let key = RegionKey(part.key.clone());
        drawn.push((
            depth,
            RegionDef {
                within: parent.cloned(),
                map_indicator: part.map_indicator,
                ..RegionDef::named(key.clone(), part.name.clone(), border.clone())
            },
        ));
        divide(
            land,
            &border,
            Some(&key),
            &part.regions,
            part.balance,
            depth + 1,
            drawn,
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
        nodes.push(SceneNode::Module(ModuleNode {
            label: region.name.clone(),
            hidden: false,
            locked: false,
            module: AreaModule::Region(region.clone()),
            holes: Holes::default(),
        }));
        let within = nest(drawn, region.key.as_ref());
        if !within.is_empty() {
            nodes.push(SceneNode::Folder(SceneFolder {
                label: format!("Within {}", name_of(region)),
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

fn name_of(region: &RegionDef) -> &str {
    region.name.as_deref().unwrap_or_default()
}
