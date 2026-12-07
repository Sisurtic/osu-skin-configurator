//! Single instance + `.osp` argv forwarding — **INTERFACE DRAFT, NOT
//! IMPLEMENTED**.
//!
//! Placeholder for the replacement of `tauri-plugin-single-instance`.
//! Nothing here works yet; the function body is `unimplemented!()` and
//! exists only to pin down the API shape.
//!
//! Semantics to reproduce (from the Tauri app's `lib.rs`):
//!
//! - The first process instance creates a named mutex (e.g.
//!   `Local\osu-skin-configurator-single-instance`) and a listener (named
//!   pipe) for forwarded arguments.
//! - A second launch fails to acquire the mutex, writes its argv to the
//!   pipe, and exits. The first instance receives the argv, scans it for a
//!   `.osp` path (the pure helper for that — `skin_name_from_osp` in the
//!   Tauri `lib.rs` — is shell logic and will live in the shell or be
//!   down-sunk into osc-core later), and surfaces it to the UI as an
//!   "open this skin" event.
//! - Cold start: the first instance must also scan its *own* argv for a
//!   `.osp` path (the Tauri version's `PendingOsp` one-shot slot).

/// Guard for the primary instance; dropping it releases the mutex.
/// Draft only — fields will change with the real implementation.
pub struct InstanceGuard {
    _private: (),
}

/// Outcome of attempting to become the primary instance.
pub enum AcquireOutcome {
    /// We are the primary instance; keep the guard alive for the process
    /// lifetime. Incoming forwarded argv arrive via the callback passed to
    /// [`try_acquire`].
    Primary(InstanceGuard),
    /// Another instance is already running and our argv was forwarded to
    /// it; the caller should exit.
    Forwarded,
}

/// Try to become the primary instance. `on_forwarded_argv` is invoked
/// (on an internal listener thread) with the argv of each subsequent
/// launch. Draft signature — will change with the real implementation.
pub fn try_acquire(_on_forwarded_argv: Box<dyn Fn(Vec<String>) + Send + Sync>) -> AcquireOutcome {
    unimplemented!("draft only — see module docs")
}
