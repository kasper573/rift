// A number in 0..1 drawn from a seed, the same on every device: hashed on the seed's bits, where
// a hash built on sin() breaks into blocks wherever a device computes sin() loosely.
fn hash1(seed: f32) -> f32 {
    return f32(hash_bits(bitcast<u32>(seed))) / 4294967295.0;
}

// A number in 0..1 drawn from a point, the same on every device.
fn hash2(point: vec2<f32>) -> f32 {
    return f32(hash_bits(bitcast<u32>(point.x) ^ hash_bits(bitcast<u32>(point.y)))) / 4294967295.0;
}

// A number in 0..1 drawn from the cell `cell` of a pattern of cells `span` metres wide laid over
// the world, the cell counted from where the views tell positions from. The pattern repeats every
// WORLD_REPEAT metres, the step between the places they may tell them from, so it reads alike
// from any of them as long as a whole number of its cells fills the repeat.
fn world_hash(cell: vec2<f32>, span: f32) -> f32 {
    let cells = round(WORLD_REPEAT / span);
    return hash2(cell - cells * floor(cell / cells));
}

fn hash_bits(bits: u32) -> u32 {
    var state = bits * 747796405u + 2891336453u;
    state = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (state >> 22u) ^ state;
}
