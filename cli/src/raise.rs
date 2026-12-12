use std::fs;
use std::path::Path;
use std::sync::Arc;

use engine::core::content::{FilesystemFolder, FolderReader};
use engine::systems::area::AreaDef;
use engine::systems::area::landform::{self, LandDef};
use engine::systems::registry;

/// Raises each of `lands`, named by its path in the game folder, over the area it names, and
/// writes the area back as the editor writes it.
pub fn run(game: &Path, lands: &[String]) {
    let reader = FolderReader::new(registry(), Arc::new(FilesystemFolder(game.to_path_buf())));
    for path in lands {
        let land: LandDef = reader
            .read(path)
            .unwrap_or_else(|errors| panic!("{path} does not read as a land: {errors:?}"));
        let area_path = reader
            .path_of(land.area)
            .unwrap_or_else(|| panic!("{path} names an area the game doesn't hold"))
            .to_owned();
        let mut area: AreaDef = reader
            .read(&area_path)
            .unwrap_or_else(|errors| panic!("{area_path} does not read as an area: {errors:?}"));
        landform::raise(&land, &mut area);
        let written = reader
            .write(&area_path, &area)
            .unwrap_or_else(|error| panic!("{area_path} does not write: {error}"));
        for (file, bytes) in &written.files {
            let target = game.join(file);
            if let Some(folder) = target.parent() {
                fs::create_dir_all(folder).expect("a folder of the area made");
            }
            fs::write(&target, bytes).expect("a file of the area written");
        }
        for file in &written.removed {
            fs::remove_file(game.join(file)).expect("a part of the area the land replaced removed");
        }
        println!(
            "{area_path}: raised from {path}, {} files written",
            written.files.len()
        );
    }
}
