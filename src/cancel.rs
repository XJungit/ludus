//! Cooperative cancellation for the single background worker.
//!
//! The UI sets an `AtomicBool`; long operations call [`check`] at safe points.
//! Checks are deliberately placed before destructive phases (commit/push/move),
//! so cancelling never leaves a half-written commit or moved save behind.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Error text used to signal a user-requested cancellation (not a failure).
pub const CANCELLED: &str = "已取消";

thread_local! {
    static CURRENT: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// RAII guard that installs the cancellation token for the current worker task.
pub struct Scope;

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|cell| *cell.borrow_mut() = None);
    }
}

/// Install `token` for the current thread until the returned guard is dropped.
pub fn enter(token: Arc<AtomicBool>) -> Scope {
    CURRENT.with(|cell| *cell.borrow_mut() = Some(token));
    Scope
}

/// Returns `Err(CANCELLED)` when the current task has been asked to stop.
pub fn check() -> Result<(), String> {
    let cancelled = CURRENT.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|flag| flag.load(Ordering::Relaxed))
            .unwrap_or(false)
    });
    if cancelled {
        Err(CANCELLED.to_string())
    } else {
        Ok(())
    }
}
