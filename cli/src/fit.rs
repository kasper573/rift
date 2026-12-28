use std::fs;
use std::path::Path;
use std::sync::Arc;

use engine::core::content::gltf;
use engine::core::content::{AssetKind, ContentFolder, FilesystemFolder, FolderReader};
use engine::core::units::Meters;
use engine::systems::area::prop::{Footprint, PropDef};
use engine::systems::{player, registry};

/// Shapes the outline of each of `props`, named by its path in the game folder, round all of its
/// model that whoever stands `tall` would meet, and signs the model: the game's player, unless a
/// height is given.
pub fn run(game: &Path, tall: Option<Meters>, props: &[String]) {
    let folder = Folder::open(game);
    let tall = tall.unwrap_or_else(|| {
        player::stature_in_folder(&folder.reader)
            .unwrap_or_else(|errors| panic!("the game's character does not read: {errors:?}"))
    });
    for prop in props {
        let (row, model, bytes) = folder.model_of(prop);
        let triangles =
            gltf::triangles(&bytes).unwrap_or_else(|error| panic!("{prop}'s model: {error}"));
        let Some(footprint) = Footprint::fitted(&triangles, tall) else {
            eprintln!("{prop}: its model has no ground to stand on");
            std::process::exit(1);
        };
        let fitted = PropDef { footprint, ..row };
        let (file, fields) = folder
            .reader
            .write_fields(prop, &fitted)
            .unwrap_or_else(|error| panic!("{prop}: {error}"));
        fs::write(game.join(&file), fields).expect("a prop of the game written");
        write_signed(game, &model, &bytes);
        println!("{file}: fitted");
    }
}

/// Signs each of `models` as taken in as it is: a glTF binary by its path in the game folder, or
/// the one beside the thing at that path.
pub fn sign(game: &Path, models: &[String]) {
    for named in models {
        let beside = AssetKind::of(named) != Some(AssetKind::Model);
        let model = if beside {
            format!("{named}.glb")
        } else {
            named.clone()
        };
        let bytes = fs::read(game.join(&model)).unwrap_or_else(|error| panic!("{model}: {error}"));
        write_signed(game, &model, &bytes);
        println!("{model}: signed");
    }
}

fn write_signed(game: &Path, model: &str, bytes: &[u8]) {
    let signed = gltf::sign(bytes).unwrap_or_else(|| panic!("{model} is no glTF binary"));
    fs::write(game.join(model), signed).expect("a model of the game written");
}

struct Folder {
    files: Arc<FilesystemFolder>,
    reader: FolderReader,
}

impl Folder {
    fn open(game: &Path) -> Folder {
        let files = Arc::new(FilesystemFolder(game.to_path_buf()));
        Folder {
            reader: FolderReader::new(registry(), files.clone()),
            files,
        }
    }

    /// The prop at `prop`, with the path and the bytes of its model.
    fn model_of(&self, prop: &str) -> (PropDef, String, Vec<u8>) {
        let row: Arc<PropDef> = self
            .reader
            .read(prop)
            .unwrap_or_else(|errors| panic!("{prop} does not read as a prop: {errors:?}"));
        let model = row
            .model
            .as_ref()
            .unwrap_or_else(|| panic!("{prop} has no model"))
            .path();
        let bytes = self
            .files
            .read(&model)
            .unwrap_or_else(|error| panic!("{prop}'s model: {error}"));
        (Arc::unwrap_or_clone(row), model, bytes)
    }
}
