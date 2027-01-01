use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::shader::{Shader, ShaderLoader};
use engine::core::text::LineText;
use engine::core::time::UnixMillis;
use engine::core::vfx::VfxParams;
use engine::core::vfx::render::{VfxMaterialsPlugin, screen_piece};
use engine::systems::notification::pop::{PopFrom, PopSubject, Pops};
use engine::systems::notification::{Notification, NotificationKind};
use serde_json::json;
use testkit::{Game, Map};

#[test]
fn a_pop_is_drawn_over_the_pops_that_burst_before_it() {
    let content = Game::new()
        .area("yard", &Map::open(4, 4), json!([]))
        .hero("yard", 1.0, 1.0)
        .engine_rows()
        .load();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::mesh::MeshPlugin,
    ))
    .init_asset::<Shader>()
    .init_asset_loader::<ShaderLoader>()
    .init_asset::<Image>()
    .add_plugins(VfxMaterialsPlugin)
    .insert_resource(content);
    app.finish();
    app.cleanup();
    app.update();

    let actor = app.world_mut().spawn_empty().id();
    let from = PopFrom {
        actor,
        struck_foe: false,
        plate_over: None,
    };
    let mut pops = Pops::default();
    let mut pieces = Vec::new();
    for text in ["18", "Burning", "18"] {
        let pop = Notification::new(
            NotificationKind::Pop {
                shader: None,
                params: VfxParams::default(),
                subject: PopSubject::Words,
                at: UnixMillis(0),
            },
            LineText::plain(text),
        );
        pops.burst(app.world_mut(), &from, &pop, &mut |world| {
            let piece = screen_piece(world);
            pieces.push(piece);
            piece
        });
    }

    for frame in 0..3 {
        app.update();
        let window = Some(Vec2::new(800.0, 600.0));
        pops.draw(app.world_mut(), window, &mut |_, _| {
            Some(Vec2::new(400.0, 300.0))
        });
        let depths: Vec<f32> = pieces
            .iter()
            .map(|&piece| {
                let piece = app.world().entity(piece);
                assert_eq!(
                    piece.get::<Visibility>(),
                    Some(&Visibility::Inherited),
                    "a pop in the air is drawn"
                );
                piece
                    .get::<Transform>()
                    .expect("a piece is placed")
                    .translation
                    .z
            })
            .collect();
        assert!(
            depths.windows(2).all(|pair| pair[0] < pair[1]),
            "pops at one depth are drawn in an order that changes from frame to frame, \
             yet in frame {frame} the pops lie at {depths:?} in the order they burst"
        );
    }
}
