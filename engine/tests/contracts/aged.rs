use std::sync::Arc;

use engine::core::aged::{Aged, Ages, Kept};
use engine::core::budget::{Held, Pool, Taken};
use engine::core::units::Bytes;

/// A pool keeps what was read lately of what nobody holds, and all of what someone holds for as
/// long as they do: a player who stands still finds the ground under them at hand when they
/// move, however much was read elsewhere meanwhile.
#[test]
fn what_someone_holds_stays_at_hand_through_every_age_and_what_nobody_holds_goes_as_the_pool_fills()
{
    static ROOMY: Pool = Pool::new("lumps with room", Held::Memory);
    static ROOMY_AGES: Ages = Ages::new(&ROOMY);
    ROOMY.bound(Bytes(64 * LUMP));
    let lumps: Arc<Aged<u32, Lump>> = Aged::new(&ROOMY_AGES);
    let lump = || Arc::new(Lump(ROOMY.hold(LUMP)));
    // One lump is kept before it is held, the other held before it is kept.
    lumps.insert(0, lump());
    let held = lumps.hold([0, 1]);
    lumps.insert(1, lump());
    let held_twice = lumps.hold([1]);
    let read_much = |from: u32| {
        for key in from..from + 1000 {
            lumps.insert(key, lump());
        }
    };
    read_much(1000);
    assert!(
        lumps.contains(0) && lumps.contains(1),
        "what is held stays at hand"
    );
    assert!(!lumps.contains(1000), "what nobody holds goes");
    assert!(
        ROOMY.held().0 <= 65 * LUMP,
        "the held and the rest together keep to the pool, give or take the lump read last: {}",
        ROOMY.held().0
    );
    drop(held);
    read_much(2000);
    assert!(lumps.contains(1), "held for as long as anyone holds it");
    assert!(!lumps.contains(0), "what is let go goes with the rest");
    drop(held_twice);
    read_much(3000);
    assert!(!lumps.contains(1));
    assert_eq!(lumps.held(), 0);

    // A pool too small for what is held is exceeded by it, and still keeps what it is asked
    // for from one read to the next.
    static SMALL: Pool = Pool::new("lumps without room", Held::Memory);
    static SMALL_AGES: Ages = Ages::new(&SMALL);
    SMALL.bound(Bytes(8 * LUMP));
    let lumps: Arc<Aged<u32, Lump>> = Aged::new(&SMALL_AGES);
    let lump = || Arc::new(Lump(SMALL.hold(LUMP)));
    let held = lumps.hold(0..32);
    for key in 0..32 {
        lumps.insert(key, lump());
    }
    for key in 1000..2000 {
        lumps.insert(key, lump());
        assert!(lumps.contains(key), "what was just read is at hand");
    }
    assert!((0..32).all(|key| lumps.contains(key)), "all of it is held");
    assert!(SMALL.over(), "the pool tells it holds more than it may");
    assert!(
        SMALL.held().0 <= (32 + 3) * LUMP,
        "what nobody holds keeps to its share of the pool: {}",
        SMALL.held().0
    );
    drop(held);
}

const LUMP: u64 = 1024;

struct Lump(Taken);

impl Kept for Lump {
    fn bytes(&self) -> Bytes {
        self.0.bytes()
    }
}
