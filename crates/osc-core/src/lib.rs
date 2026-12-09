//! osu! Skin Configurator — framework-free core library.
//!
//! Extracted from the Tauri app's `src-tauri/src` (see PREP.md in the parent
//! directory for the extraction notes). Everything here is plain Rust: no
//! Tauri, no GPUI, no IPC. The app shell (whichever framework) calls these
//! APIs directly with typed values.
//!
//! Data-format promise: `config.osp` (SQLite schema owned by
//! [`preset_manager`]) and `config.json` (owned by [`config_store`]) stay
//! byte-compatible with the Tauri v1.2.0 release.

pub mod color_value;
pub mod config_store;
pub mod i18n;
pub mod ini_reader;
pub mod osu_path;
pub mod preset_applier;
pub mod preset_manager;
pub mod row_activation;
pub mod skin_scanner;
