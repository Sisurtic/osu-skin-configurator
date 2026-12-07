//! osu! Skin Configurator — platform layer (Windows).
//!
//! Houses the Win32-specific pieces the app shell needs, kept out of
//! `osc-core` (which stays framework- *and* platform-free):
//!
//! - [`foreground`] — is osu! / this app the foreground window? (moved from
//!   the Tauri app's `foreground.rs`, logic unchanged)
//! - [`file_assoc`] — runtime `.osp` file association in HKCU (moved from
//!   the Tauri app's `file_assoc.rs`; the Tauri `package_info` gate became
//!   an explicit `enabled` parameter)
//! - [`global_shortcut`] — **draft only, not implemented**: interface sketch
//!   for the self-hosted RegisterHotKey engine that will replace
//!   tauri-plugin-global-shortcut.
//! - [`single_instance`] — **draft only, not implemented**: interface sketch
//!   for single-instance + `.osp` argv forwarding (replaces
//!   tauri-plugin-single-instance).
//!
//! All implemented code is `#[cfg(windows)]`; on other platforms the public
//! functions are no-op stubs so the crate (and anything depending on it)
//! still compiles.

pub mod file_assoc;
pub mod foreground;
pub mod global_shortcut;
pub mod single_instance;
