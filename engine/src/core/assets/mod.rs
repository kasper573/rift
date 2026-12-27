pub mod loader;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use bevy::asset::io::{
    AssetReader, AssetReaderError, AssetSourceBuilder, AssetSourceId, ErasedAssetReader,
    PathStream, Reader, VecReader,
};
use bevy::asset::{AssetApp, AssetPath, AssetServer, RenderAssetUsages};
use bevy::gltf::{Gltf, GltfAssetLabel, GltfLoaderSettings};
use bevy::prelude::{App, Handle, Resource, World};
use bevy::world_serialization::WorldAsset;

use crate::core::content::gltf;
use crate::core::content::sync::SyncedAssets;
use crate::core::gui;
use crate::core::render::world::gpu::arena::PropModels;
use crate::core::work::{Work, WorkKind, WorkStep};

/// Models loading: what a view shows is drawn from them, so it waits on them.
pub static MODELS: WorkKind = WorkKind::new("Loading models", WorkStep::Loading);
/// Pictures the world is drawn with loading: the ground's and the materials'.
pub static TEXTURES: WorkKind = WorkKind::new("Loading textures", WorkStep::Loading);
/// Pictures the interface shows loading: icons, cursors, the reliefs of cards.
pub static INTERFACE_PICTURES: WorkKind =
    WorkKind::new("Loading interface pictures", WorkStep::Loading);
pub static SOUNDS: WorkKind = WorkKind::new("Loading sounds", WorkStep::Loading);
pub static ANIMATIONS: WorkKind = WorkKind::new("Loading animations", WorkStep::Loading);

/// A model's scene as a prop, an item or what a figure holds is drawn: its textures stand on the
/// GPU alone, as nothing reads them back, where a skin's are read for its paint.
pub fn model_scene(
    work: &Work,
    assets: &AssetServer,
    model: impl Into<AssetPath<'static>>,
) -> Handle<WorldAsset> {
    work.loads(assets, &MODELS)
        .with_settings(drawn_only)
        .load(GltfAssetLabel::Scene(0).from_asset(model))
}

/// A model as a whole, for the props the arenas draw: they read its meshes once, into their own
/// buffers, so its meshes stay off the GPU, and its textures stand there alone as
/// [`model_scene`]'s do. It loads through a source of its own, so a scene of the same model, which
/// bevy draws from those meshes, loads apart from it.
pub fn model(
    work: &Work,
    assets: &AssetServer,
    model: impl Into<AssetPath<'static>>,
) -> Handle<Gltf> {
    work.loads(assets, &MODELS)
        .with_settings(read_into_arenas)
        .load(model.into().with_source(ARENA_SOURCE))
}

/// Has `app` load every asset from the game folder at `folder`, from each source the engine
/// loads from.
pub fn serve_folder(app: &mut App, folder: &Path) {
    let folder = folder.display().to_string();
    for source in sources() {
        app.register_asset_source(source, AssetSourceBuilder::platform_default(&folder, None));
    }
}

/// Has `world` read the file at `path` again, wherever it was loaded from.
pub fn reload(world: &mut World, path: &str) {
    gui::forget_picture(world, path);
    let assets = world.resource::<AssetServer>().clone();
    for source in sources() {
        let path = AssetPath::from(path.to_owned()).with_source(source);
        if assets.get_path_id(path.clone()).is_none() {
            continue;
        }
        if let Some(model) = assets.get_handle::<Gltf>(path.clone())
            && let Some(mut models) = world.get_resource_mut::<PropModels>()
        {
            models.read_again(&model);
        }
        assets.reload(path);
    }
}

const ARENA_SOURCE: &str = "arena";

/// Every source the engine loads assets from.
fn sources() -> [AssetSourceId<'static>; 2] {
    [AssetSourceId::Default, AssetSourceId::from(ARENA_SOURCE)]
}

fn drawn_only(settings: &mut GltfLoaderSettings) {
    settings.load_materials = RenderAssetUsages::RENDER_WORLD;
}

fn read_into_arenas(settings: &mut GltfLoaderSettings) {
    drawn_only(settings);
    settings.load_meshes = RenderAssetUsages::MAIN_WORLD;
}

/// The reader bevy loads every asset through: the assets of the latest sync, swapped whole when
/// the content syncs again. A model naming an image whose bytes another file holds too names
/// that file instead, the first of those bytes, so an image many models share, each bundle with
/// its copy, loads once.
#[derive(Resource, Clone, Default)]
pub struct SyncedAssetReader {
    assets: Arc<RwLock<SyncedAssets>>,
    /// Each model read, by path, and the images it names.
    named: Arc<Mutex<HashMap<String, Vec<NamedImage>>>>,
}

/// An image a model names, and the file holding the same bytes it was read as, where it was read
/// as another.
struct NamedImage {
    image: String,
    read_as: Option<String>,
}

impl SyncedAssetReader {
    /// Has `app` load every asset through these files, from each source the engine loads from.
    pub fn register(&self, app: &mut App) {
        for source in sources() {
            app.register_asset_source(source, self.source());
        }
    }

    /// Reads every asset through `assets` from now on, and tells each model read already that
    /// names an image `assets` reads as another file than before: a model reads its images as
    /// it is read, so it is read again for them.
    pub fn replace(&self, assets: SyncedAssets) -> Vec<String> {
        let mut held = self.assets.write().expect("synced assets lock");
        let renamed = self
            .named
            .lock()
            .expect("named images lock")
            .iter()
            .filter(|(_, images)| {
                images
                    .iter()
                    .any(|named| assets.copy_of(&named.image) != named.read_as.as_deref())
            })
            .map(|(model, _)| model.clone())
            .collect();
        *held = assets;
        renamed
    }

    fn source(&self) -> AssetSourceBuilder {
        let files = self.clone();
        AssetSourceBuilder::new(move || Box::new(files.clone()) as Box<dyn ErasedAssetReader>)
    }

    /// The assets of the latest sync, held apart from the lock: a read may wait on the network, and
    /// the next sync's take over on a frame.
    fn latest(&self) -> SyncedAssets {
        self.assets.read().expect("synced assets lock").clone()
    }

    async fn get(&self, path: &Path) -> Option<Arc<[u8]>> {
        let file = path.to_str()?;
        let bytes = self.latest().read(file).await?;
        if path.extension().is_none_or(|extension| extension != "glb") {
            return Some(bytes);
        }
        // Those a sync brought while the model was fetched say which file its images are read as.
        let assets = self.latest();
        let model = AssetPath::from_path(path);
        let named = RefCell::new(Vec::new());
        let shared = |uri: &str| {
            let image = model.resolve_embed_str(uri).ok()?;
            let image = image.path().to_str()?;
            let first = assets.copy_of(image);
            named.borrow_mut().push(NamedImage {
                image: image.to_owned(),
                read_as: first.map(str::to_owned),
            });
            Some(format!("/{}", first?))
        };
        let read = gltf::with_images_renamed(&bytes, shared).map_or(bytes, Arc::from);
        self.named
            .lock()
            .expect("named images lock")
            .insert(file.to_owned(), named.into_inner());
        Some(read)
    }
}

impl AssetReader for SyncedAssetReader {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        self.get(path)
            .await
            .map(|bytes| VecReader::new(bytes.to_vec()))
            .ok_or_else(|| AssetReaderError::NotFound(path.to_path_buf()))
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        Err::<VecReader, _>(AssetReaderError::NotFound(path.to_path_buf()))
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        Err(AssetReaderError::NotFound(path.to_path_buf()))
    }

    async fn is_directory<'a>(&'a self, _path: &'a Path) -> Result<bool, AssetReaderError> {
        Ok(false)
    }
}
