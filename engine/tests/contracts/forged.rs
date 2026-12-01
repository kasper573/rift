use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_replication::{
    AppMessageExt, ClientLink, ClientReplicationPlugin, FromClient, ServerLink,
    ServerReplicationPlugin,
};
use engine::core::content::{Content, ContentId};
use engine::systems::client_decode_scope;
use engine::systems::skill::hotbar::AssignHotbarRequest;
use engine::systems::skill::{HotbarEntry, HotbarSlot};
use serde_json::json;
use testkit::{Game, path};

#[test]
fn a_client_naming_a_file_the_game_lacks_is_marked_and_its_message_never_reaches_the_game() {
    let content = Game::new()
        .item("tusk", json!({ "kind": { "type": "resource" } }))
        .load();
    let tusk = content.by_path(&path("item", "tusk")).expect("the tusk");
    for (entry, forged) in [
        (HotbarEntry::Item(tusk), false),
        (HotbarEntry::Item(ContentId::new(u32::MAX)), true),
    ] {
        let (heard, marked) = send(&content, entry);
        assert_eq!(
            (heard, marked),
            (!forged, forged),
            "{entry:?} is heard only when the game has what it names"
        );
    }
}

/// What a server on `content` makes of a client asking to put `entry` on its bar: whether the
/// request reached the game, and whether the client was marked.
fn send(content: &Content, entry: HotbarEntry) -> (bool, bool) {
    let mut server = App::new();
    server.add_plugins(ServerReplicationPlugin::default());
    server.add_client_message::<AssignHotbarRequest>();
    server.insert_resource(client_decode_scope(content));
    let link = server.world_mut().spawn(ClientLink::default()).id();
    let mut client = App::new();
    client.add_plugins(ClientReplicationPlugin);
    client.add_client_message::<AssignHotbarRequest>();
    client.init_resource::<ServerLink>();
    client.world_mut().write_message(AssignHotbarRequest {
        slot: HotbarSlot(0),
        entry,
    });
    client.update();
    let sent = client
        .world_mut()
        .resource_mut::<ServerLink>()
        .take_outgoing();
    let mut received = server
        .world_mut()
        .get_mut::<ClientLink>(link)
        .expect("the link");
    for bytes in sent {
        received.receive(bytes);
    }
    server.update();
    let heard = !server
        .world()
        .resource::<Messages<FromClient<AssignHotbarRequest>>>()
        .is_empty();
    let marked = server
        .world()
        .get::<ClientLink>(link)
        .expect("the link")
        .misbehaved();
    (heard, marked)
}
