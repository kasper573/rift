use std::collections::HashMap;

use bevy_ecs::message::Message;
use bevy_ecs::prelude::*;
use bevy_replication::FromClient;
use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::time::{UnixMillis, WallClock};
use engine::core::units::{Meters, Storey};
use engine::systems::account::{AccountId, AccountIdentity};
use engine::systems::area::CharacterPlaceIndex;
use engine::systems::area::transition::{self, Crossing, Traveler};
use engine::systems::area::{self, AreaDef};
use engine::systems::item::{Inventory, ItemStack};
use engine::systems::mail::InboxView;
use engine::systems::memory::{self, MemoryDef};
use engine::systems::npc::{self, Pack};
use engine::systems::player::characters::{CharacterId, SavedAs};
use engine::systems::player::roster::ServerRoster;
use engine::systems::player::snapshot::{CharacterSnapshot, JoinAs, JoinOrigin, SavedCharacter};
use engine::systems::player::{
    self, AreaDrawn, ClientId, JoinRequest, Players, SpawnPolicy, SpawnRules,
};
use engine::systems::worlds::{self, AboveWorlds};
use engine::systems::{GameSettings, WorldArea, from_client};
use engine::systems::{held_ground, identity};

use crate::Sim;

#[derive(Resource, Default)]
struct Packs(HashMap<u32, Pack>);

/// Has the servers of several areas confer, as a game server's worlds do between ticks: each
/// learns who plays in the others, and what one asked be done to a player of another is done.
pub fn confer(sims: &mut [&mut Sim]) {
    let now = sims
        .first()
        .map(|sim| sim.world.resource::<WallClock>().now)
        .expect("a world to confer");
    let roster = sims[0].world.resource::<ServerRoster>().clone();
    let mut above = AboveWorlds {
        roster,
        ..AboveWorlds::unsaved()
    };
    let mut views: Vec<Option<&mut World>> =
        sims.iter_mut().map(|sim| Some(&mut sim.world)).collect();
    worlds::confer(&mut views, &mut above, now);
}

impl Sim {
    /// Makes this world the server of the area under `key`, ready for players of the game's
    /// settings to join it.
    pub fn serve(&mut self, key: &str) -> &mut Sim {
        let area = self.id::<AreaDef>(key);
        let settings = self
            .world
            .resource::<Content>()
            .built::<GameSettings>()
            .clone();
        let world = &mut self.world;
        world.insert_resource(held_ground::HeldGround::of(world.resource::<Content>()));
        world.insert_resource(settings);
        world.insert_resource(WorldArea(area));
        world.insert_resource(identity::Names::for_world(0));
        world.insert_resource(SpawnRules {
            policy: SpawnPolicy::Map,
            immortal: true,
        });
        self
    }

    /// The pack a test labels `label`, drawn from the world's names the first time it's named, so
    /// npcs spawned under one label stand together.
    pub fn pack(&mut self, label: u32) -> Pack {
        if let Some(&pack) = self.world.get_resource_or_init::<Packs>().0.get(&label) {
            return pack;
        }
        let pack = npc::next_pack(&mut self.world);
        self.world.resource_mut::<Packs>().0.insert(label, pack);
        pack
    }

    /// A client connected, joined, and drew the area it arrived in, the way anyone joins: its
    /// character, ready to take commands.
    pub fn join(&mut self, client: u32) -> Entity {
        let conn = self.connect(client);
        self.enter(client, conn)
    }

    /// A client joined as a character it brought along, the way a server hands one over to
    /// another: that character.
    pub fn join_as(&mut self, client: u32, join_as: JoinAs) -> Entity {
        let conn = self.connect(client);
        self.world.entity_mut(conn).insert(join_as);
        self.enter(client, conn)
    }

    /// A client signed in as `account` connected and joined, as the character it brought along,
    /// or else as a saved character just made of the game's character def, named for the
    /// account: its character, which a client of the account that connects while it is in the
    /// world plays on.
    pub fn sign_in(&mut self, client: u32, account: &str, join_as: Option<JoinAs>) -> Entity {
        let join_as = join_as.unwrap_or_else(|| self.made(account));
        let conn = self.connect(client);
        let mut signed_in = self.world.entity_mut(conn);
        signed_in.insert(AccountIdentity {
            id: AccountId(account.to_owned()),
            name: account.to_owned(),
            roles: Vec::new(),
        });
        signed_in.insert(join_as);
        self.enter(client, conn)
    }

    /// A character of the game's character def named `name`, just made and saved, at the
    /// game's initial spawn.
    pub fn made(&self, name: &str) -> JoinAs {
        let content = self.world.resource::<Content>();
        JoinAs {
            snapshot: CharacterSnapshot::of_def(content, name, player::def(content)),
            start: content.built::<GameSettings>().start,
            origin: JoinOrigin::Saved {
                saved: saved_as(),
                at: self.world.resource::<WallClock>().now,
                told: Vec::new(),
            },
        }
    }

    pub fn fill_bag(&mut self, character: Entity, stacks: &[ItemStack]) {
        let mut bag = self.world.get_mut::<Inventory>(character).expect("a bag");
        bag.slots.fill(None);
        for (slot, stack) in bag.slots.iter_mut().zip(stacks) {
            *slot = Some(*stack);
        }
    }

    pub fn inbox(&self, character: Entity) -> InboxView {
        let inbox = self.world.get::<InboxView>(character);
        inbox.cloned().unwrap_or_default()
    }

    /// Which saved character `character` is.
    pub fn saved_as(&self, character: Entity) -> CharacterId {
        self.world
            .get::<SavedAs>(character)
            .expect("a saved character")
            .id
            .clone()
    }

    pub fn connect(&mut self, client: u32) -> Entity {
        self.world.spawn(ClientId(client)).id()
    }

    /// The connection of `client` closes, however it did.
    pub fn disconnect(&mut self, client: u32) {
        let conn = self.conn(client);
        self.world.despawn(conn);
        self.world.flush();
    }

    /// Lets clients send `M`, so a system answering it may run before any client has.
    pub fn accept<M: Message>(&mut self) -> &mut Sim {
        self.message::<FromClient<M>>()
    }

    /// Writes `message` as sent by the client on `conn`, for the system that answers it.
    pub fn send<M: Message>(&mut self, conn: Entity, message: M) {
        self.accept::<M>();
        from_client(&mut self.world, conn, message);
    }

    /// Hands `player` over from this area's server to `to`'s, the way a crossing does, landing at
    /// `at` and drawing the area there: the character as it arrived.
    pub fn cross(&mut self, player: Entity, to: &mut Sim, at: Pos<Meters>) -> Entity {
        let dest_area = to.world.resource::<WorldArea>().0;
        self.world.entity_mut(player).insert(Crossing {
            dest_area,
            dest: at,
            storey: Storey::GROUND,
            instance: None,
        });
        self.hand_over(to)
    }

    /// Takes `traveler` into this world as its server does, put down where they arrive in the
    /// same step: the character they arrive as.
    pub fn arrive(&mut self, traveler: Traveler) -> Entity {
        let arrived = transition::arrive(&mut self.world, traveler);
        held_ground::hold_asked_at_once(&mut self.world);
        area::warp::landings(&mut self.world);
        arrived
    }

    /// Hands everyone on their way out of this area over to `to`'s server, the area they are
    /// bound for, where each draws what they arrive to: the first of them as they arrived, a
    /// driver before their passengers. Each is connected there and no longer here.
    pub fn hand_over(&mut self, to: &mut Sim) -> Entity {
        let travelers = transition::departing(&mut self.world);
        let arrived: Vec<Entity> = travelers
            .into_iter()
            .map(|traveler| {
                assert_eq!(
                    traveler.dest_area,
                    to.world.resource::<WorldArea>().0,
                    "the traveler is bound for the area they are handed to"
                );
                let client = traveler.played.client;
                self.disconnect(client.0);
                to.connect(client.0);
                let arrived = to.arrive(traveler);
                let conn = to.conn(client.0);
                to.send(conn, AreaDrawn);
                arrived
            })
            .collect();
        *arrived.first().expect("a traveler")
    }

    pub fn player(&self, client: u32) -> Entity {
        self.world.resource::<Players>().0[&ClientId(client)]
    }

    /// Whether `player` remembers the boolean memory under `key`.
    pub fn remembers(&self, player: Entity, key: &str) -> bool {
        memory::get(&self.world, player, self.id::<MemoryDef>(key)).truthy()
    }

    pub fn conn(&mut self, client: u32) -> Entity {
        let mut conns = self.world.query::<(Entity, &ClientId)>();
        conns
            .iter(&self.world)
            .find(|(_, id)| id.0 == client)
            .map(|(conn, _)| conn)
            .expect("a connected client")
    }

    fn enter(&mut self, client: u32, conn: Entity) -> Entity {
        self.send(conn, JoinRequest);
        player::join(&mut self.world);
        held_ground::hold_asked_at_once(&mut self.world);
        area::warp::landings(&mut self.world);
        self.send(conn, AreaDrawn);
        player::arrival_holds(&mut self.world);
        self.player(client)
    }
}

pub fn saved(account: &str, character: CharacterSnapshot) -> SavedCharacter {
    let SavedAs { id, place } = saved_as();
    SavedCharacter {
        id,
        place,
        account: AccountId(account.to_owned()),
        saved_at: UnixMillis(1_000_000_000),
        character,
        told: Vec::new(),
    }
}

/// A new saved character's own id, at the first place of the character select scene.
pub fn saved_as() -> SavedAs {
    SavedAs {
        id: CharacterId::draw(),
        place: CharacterPlaceIndex(0),
    }
}
