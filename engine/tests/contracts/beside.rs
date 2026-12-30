use engine::core::par;
use rayon::prelude::*;

/// However much work is begun beside the tick at once, as every area of a crowded server begins
/// holding its ground, each piece runs to its end, its own parallel passes and all, never piled
/// on the stack of another that waits on a pass of its own.
#[test]
fn work_begun_beside_the_tick_runs_to_its_end_however_much_is_begun_at_once() {
    let jobs: Vec<_> = (0..JOBS)
        .map(|job| par::begin_beside(move |_| deep(job)))
        .collect();
    let done: Vec<u64> = jobs.into_iter().map(|job| job.wait()).collect();
    let expected: Vec<u64> = (0..JOBS).map(|job| job + PARTS * (PARTS - 1) / 2).collect();
    assert_eq!(done, expected, "every job ends with what it worked out");
}

/// A job that holds a deep frame of its own while it waits on a parallel pass.
fn deep(job: u64) -> u64 {
    let frame = std::hint::black_box([job as u8; FRAME]);
    let parts: u64 = (0..PARTS)
        .into_par_iter()
        .map(|part| {
            std::thread::sleep(std::time::Duration::from_micros(200));
            part
        })
        .sum();
    parts + job + u64::from(std::hint::black_box(frame)[FRAME - 1]) - (job as u8) as u64
}

const JOBS: u64 = 100;
const PARTS: u64 = 16;
const FRAME: usize = 64 * 1024;
