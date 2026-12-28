use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};

/// What `hold` comes to with each of `cases`, held at once on as many threads as there are cores. Each
/// is held on a thread of its own and never on a pool's, where one that waits for the engine's work
/// would hold up the very work its thread left off to take it. What such a thread panics with is
/// printed for no test, so each case that panics is told here.
pub fn at_once<C, T>(cases: Vec<C>, hold: impl Fn(&C) -> T + Sync) -> Vec<T>
where
    C: Debug + Send + Sync,
    T: Send,
{
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    let mut held: Vec<(usize, Result<T, String>)> = std::thread::scope(|scope| {
        let hold_some = || {
            let some = std::iter::from_fn(|| {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let case = cases.get(at)?;
                Some((at, told_of(case, || hold(case))))
            });
            some.collect::<Vec<_>>()
        };
        let started = (0..threads.min(cases.len())).map(|_| scope.spawn(hold_some));
        let started: Vec<_> = started.collect();
        let held = started.into_iter();
        held.flat_map(|thread| thread.join().expect("a case's panic is told"))
            .collect()
    });
    held.sort_unstable_by_key(|(at, _)| *at);
    let (mut came_to, mut panicked) = (Vec::new(), Vec::new());
    for (_, held) in held {
        match held {
            Ok(held) => came_to.push(held),
            Err(told) => panicked.push(told),
        }
    }
    assert!(panicked.is_empty(), "{}", panicked.join("\n"));
    came_to
}

/// What `work` comes to: a panic in it says that it came of `what`.
pub fn during<T>(what: impl Debug, work: impl FnOnce() -> T) -> T {
    told_of(&what, work).unwrap_or_else(|told| panic!("{told}"))
}

fn told_of<T>(what: &impl Debug, work: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|panic| {
        let said = panic.downcast_ref::<String>().map(String::as_str);
        let said = said.or_else(|| panic.downcast_ref::<&str>().copied());
        format!("{what:?}: {}", said.unwrap_or("it panicked"))
    })
}
