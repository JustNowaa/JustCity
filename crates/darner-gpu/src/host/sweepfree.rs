//! Non-blocking retirement from the sweep (upstream vodka b766927, V17).
//!
//! The sweep lets go of host copies, staging buffers and other D3D12 objects
//! from its own thread (`crate::host::sweeper`) or inline on the submitting
//! thread. Objects retired there are captured into one batch tagged
//! `started + lag` (`DARNER_BURY_LAG`, 64 by default, 16 on a limited host,
//! [`super::bury_lag`]) and dropped by [`super::bury`] once every submission
//! up to that tag has finished, outside the sweep's lock and off its thread.
//!
//! JustCity's [`super::retire`] already defers every retirement by
//! [`super::bury_lag`]; this module keeps the sweep's own retirements in one
//! batch so the sweep thread never drops a D3D12 object itself, and the
//! batch is buried with the rest.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{
    AtomicBool,
    Ordering::{Acquire, Release},
};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::Retired;

/// Whether the sweep's retirements are captured (`DARNER_SWEEP=0`: the
/// sweep is off, as in [`super::sweep`]).
pub(super) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("DARNER_SWEEP").is_none_or(|v| v != "0"))
}

fn lag() -> u64 {
    super::bury_lag()
}

thread_local! {
    static SWEEP_RETIRED: RefCell<Option<Vec<Retired>>> = const { RefCell::new(None) };
}

struct Deferred {
    /// Wait for this submission, including its copy-back, to finish.
    tag: u64,
    objects: Vec<Retired>,
}
static PENDING: Mutex<VecDeque<Deferred>> = Mutex::new(VecDeque::new());
static HAS_PENDING: AtomicBool = AtomicBool::new(false);

/// Capture retirements from this thread's sweep before the normal
/// retirement path can drop them or hand them to the reaper.
pub(super) fn capture<T: 'static>(object: T) -> Option<T> {
    let mut object = Some(object);
    let _ = SWEEP_RETIRED.try_with(|retired| {
        if let Some(retired) = retired.borrow_mut().as_mut() {
            retired.push(Retired::Any(Box::new(
                object.take().expect("the object being retired"),
            )));
        }
    });
    object
}

/// [`capture`] for a resource, without a box each.
pub(super) fn capture_resource(object: ID3D12Resource) -> Option<ID3D12Resource> {
    let mut object = Some(object);
    let _ = SWEEP_RETIRED.try_with(|retired| {
        if let Some(retired) = retired.borrow_mut().as_mut() {
            retired.push(Retired::Resource(
                object.take().expect("the resource being retired"),
            ));
        }
    });
    object
}

/// Runs `sweep` with its retirements captured: they are kept behind the
/// current flights and [`lag`] more submissions, then dropped by [`bury`].
/// Called on the sweep's thread and on the submitting thread when the sweep
/// runs inline.
pub(super) fn sweep(sweep: impl FnOnce()) {
    if !enabled() {
        sweep();
        return;
    }
    SWEEP_RETIRED.with(|retired| *retired.borrow_mut() = Some(Vec::new()));
    sweep();
    let objects = SWEEP_RETIRED.with(|retired| retired.borrow_mut().take().unwrap_or_default());
    if objects.is_empty() {
        return;
    }
    let tag = super::started().saturating_add(lag());
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    pending.push_back(Deferred { tag, objects });
    HAS_PENDING.store(true, Release);
}

/// Take fence-complete batches under the lock and release them outside it.
pub(super) fn bury(finished: u64) {
    if !HAS_PENDING.load(Acquire) {
        return;
    }
    let due = {
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let count = pending
            .iter()
            .take_while(|batch| batch.tag <= finished)
            .count();
        let due: Vec<_> = pending.drain(..count).collect();
        HAS_PENDING.store(!pending.is_empty(), Release);
        due
    };
    super::drop_retired(due.into_iter().flat_map(|batch| batch.objects));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn a_retirement_outside_a_sweep_is_left_to_the_normal_path() {
        let flag = Arc::new(AtomicBool::new(false));
        let kept = capture(Flag(flag.clone()));
        assert!(kept.is_some());
        drop(kept);
        assert!(flag.load(Ordering::Acquire));
    }

    #[test]
    fn a_sweeps_retirements_wait_behind_the_lag_and_are_buried_together() {
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = Flag(dropped.clone());
        sweep(move || {
            assert!(capture(flag).is_none(), "captured by the sweep");
        });
        assert!(HAS_PENDING.load(Ordering::Acquire));
        assert!(!dropped.load(Ordering::Acquire), "not dropped on the sweep's thread");
        bury(0);
        assert!(!dropped.load(Ordering::Acquire), "not before the lag");
        bury(u64::MAX);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !dropped.load(Ordering::Acquire) {
            assert!(
                std::time::Instant::now() < deadline,
                "the sweep's retired object was not dropped by bury"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}
