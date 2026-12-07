//! Global hotkey engine — **INTERFACE DRAFT, NOT IMPLEMENTED**.
//!
//! This module is a placeholder for the self-hosted replacement of
//! `tauri-plugin-global-shortcut`. Nothing here works yet; every function
//! body is `unimplemented!()` and exists only to pin down the API shape the
//! shell will code against.
//!
//! What the real implementation must do (from the Tauri app's
//! `global_shortcut.rs`, whose *business logic* — scanning preset/group
//! `meta.shortcut` bindings, batch table-group binds, the EDIT_MODE gate —
//! stays in the shell/core side and is NOT part of this engine):
//!
//! 1. Spawn a dedicated thread that calls Win32 `RegisterHotKey` for each
//!    binding and runs a `GetMessageW` pump.
//! 2. On `WM_HOTKEY`, look up the binding id and deliver it to the shell
//!    through the callback/channel the shell registered — the engine itself
//!    must not know about presets. The shell then applies the foreground
//!    gate (`foreground::is_osu_focused() || foreground::is_self_focused()`)
//!    and the edit-mode gate before applying anything, exactly like the
//!    Tauri version's `on_trigger`.
//! 3. `reload` atomically swaps the whole binding set (unregister all,
//!    register the new set) — the Tauri version's semantics.
//! 4. Dropping the engine (or calling `shutdown`) unregisters everything
//!    and joins the thread.
//!
//! The draft API below mirrors those semantics. It will likely change once
//! the GPUI event-loop integration (how the callback reaches the UI thread)
//! is designed; treat it as a sketch, not a contract.

/// One accelerator binding. `id` is an opaque key owned by the shell
/// (the Tauri version used `preset:<id>` / `group:<id>` strings).
pub struct HotkeyBinding {
    pub id: String,
    /// Win32 virtual-key code.
    pub vk: u32,
    /// Win32 MOD_* modifier mask.
    pub modifiers: u32,
}

/// Opaque handle to the (future) hotkey thread. Draft only.
pub struct HotkeyEngine {
    _private: (),
}

impl HotkeyEngine {
    /// Start the hotkey thread. `on_trigger` is called on the hotkey thread
    /// with the triggered binding's id; the shell is responsible for
    /// hopping to its UI thread from there.
    pub fn start(_on_trigger: Box<dyn Fn(String) + Send + Sync>) -> HotkeyEngine {
        unimplemented!("draft only — see module docs")
    }

    /// Replace the full binding set atomically.
    pub fn reload(&self, _bindings: Vec<HotkeyBinding>) {
        unimplemented!("draft only — see module docs")
    }

    /// Unregister all hotkeys and stop the thread.
    pub fn shutdown(self) {
        unimplemented!("draft only — see module docs")
    }
}
