use std::sync::atomic::{AtomicU32, Ordering};

/// What a node of a scene goes by for as long as it stands, wherever in the scene it is moved to:
/// in the document that gave it out and in every one led from that by the edits of the scene. No
/// other document finds a node by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId {
    pub(super) index: u32,
    pub(super) scene: u32,
}

/// What tells the ids of one document, and of those led from it, from any other's.
pub(super) fn next_scene() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
