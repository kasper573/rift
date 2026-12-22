//! `rift regions`: names the land of an area, as the file of land names it names lays out,
//! and tells what each region drawn holds.

mod land;
mod stills;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use engine::core::content::{FilesystemFolder, FolderReader};
use engine::core::units::MeterSize;
use engine::systems::area::{AreaDef, ClimateDef};
use engine::systems::region::naming::{self, Land};
use engine::systems::registry;

pub fn run(game: &Path, area_path: &str, stills: Option<&Path>) {
    let reader = FolderReader::new(registry(), Arc::new(FilesystemFolder(game.to_path_buf())));
    let mut area: AreaDef = reader
        .read(area_path)
        .unwrap_or_else(|errors| panic!("{area_path} does not read as an area: {errors:?}"));
    let air = reader
        .path_of(area.climate)
        .and_then(|climate| reader.read::<ClimateDef>(climate).ok())
        .and_then(|climate| climate.air);
    let named =
        naming::name_named(&reader, &mut area).unwrap_or_else(|why| panic!("{area_path}: {why}"));
    for key in &named.left_out {
        eprintln!("{}: no land to grow on, left out", key.0);
    }
    if let Some(stills) = stills {
        stills::stills(
            &Land::of(&area),
            area.size.meters().bounds(),
            &named.drawn,
            stills,
        );
    }
    for (depth, region) in &named.drawn {
        let ground = land::Ground::of(&area, air, &region.border);
        println!(
            "{}{}: {ground}",
            "  ".repeat(*depth),
            region.name.as_deref().unwrap_or_default()
        );
    }
    let written = reader
        .write(area_path, &area)
        .unwrap_or_else(|error| panic!("{area_path} does not write: {error}"));
    for (file, bytes) in &written.files {
        let target = game.join(file);
        let unchanged = fs::read(&target).is_ok_and(|held| held == *bytes);
        if !unchanged {
            fs::write(&target, bytes).expect("a file of the area written");
        }
    }
    println!("{area_path}: {} regions drawn", named.drawn.len());
}
