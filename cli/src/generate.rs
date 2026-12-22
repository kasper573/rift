use std::fs;
use std::path::Path;
use std::sync::Arc;

use engine::core::content::{FilesystemFolder, FolderReader};
use engine::systems::area::AreaDef;
use engine::systems::area::landform;
use engine::systems::registry;

/// Generates over each of `areas`, named by its path in the game folder, the land it names, and
/// writes the area back as the editor writes it.
pub fn run(game: &Path, areas: &[String]) {
    let reader = FolderReader::new(registry(), Arc::new(FilesystemFolder(game.to_path_buf())));
    for path in areas {
        let mut area: AreaDef = reader
            .read(path)
            .unwrap_or_else(|errors| panic!("{path} does not read as an area: {errors:?}"));
        landform::generate_named(&reader, &mut area)
            .unwrap_or_else(|refused| panic!("{path}: {}", refused.why));
        let written = reader
            .write(path, &area)
            .unwrap_or_else(|error| panic!("{path} does not write: {error}"));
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
        println!("{path}: generated, {} files written", written.files.len());
    }
}
