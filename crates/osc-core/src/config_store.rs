// Global app config (osu path, last skin, shortcut bindings, plus user prefs
// previously scattered across WebView2 localStorage).
// Stored as config.json in the OS *local* app-data dir — on Windows that's
// %LOCALAPPDATA%, so config.json sits next to the WebView2 EBWebView folder and
// all app data lives in one place. NOTE: app_data_dir() and app_config_dir()
// BOTH resolve to %APPDATA% (Roaming) on Windows via the dirs crate; only
// app_local_data_dir() is %LOCALAPPDATA% (where the WebView2 data lives).
// Earlier versions used app_config_dir / Roaming; migrate_to_data_dir relocates
// those. Hand-rolled (serde + std::fs) rather than pulling in a config crate,
// to keep the on-disk format stable.
//
// osc-core adaptation: the original took a Tauri `AppHandle` and resolved the
// directories through Tauri's path API. Here the caller (the app shell) passes
// the directories in directly:
//   load(dir) / save(dir, ..)        — `dir` is the app-local-data dir
//   migrate_to_data_dir(new, old)    — `new` is the app-local-data dir,
//                                      `old` is the legacy app-config dir
// On Windows those are the dirs Tauri resolved as %LOCALAPPDATA%\<app> and
// %APPDATA%\<app>. The on-disk format and all behaviors are unchanged.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub osu_path: Option<String>,
    #[serde(default)]
    pub last_skin: Option<String>,
    #[serde(default)]
    pub shortcut_bindings: serde_json::Value,
    // User prefs, formerly held in WebView2 localStorage and migrated here so all
    // settings live in config.json.
    #[serde(default)]
    pub mute_ini_comment_warn: bool,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub user_colors: Vec<String>,
    // Audio playback level (0-100). Muting preserves this value (effective
    // volume becomes 0 while muted, restored on unmute). Named audio_muted to
    // avoid confusion with the unrelated mute_ini_comment_warn flag.
    #[serde(default = "default_volume")]
    pub volume: u32,
    #[serde(default)]
    pub audio_muted: bool,
}

fn default_volume() -> u32 {
    25
}

impl Default for Config {
    fn default() -> Self {
        Config {
            osu_path: None,
            last_skin: None,
            shortcut_bindings: serde_json::json!({}),
            mute_ini_comment_warn: false,
            locale: None,
            user_colors: vec![],
            volume: 25,
            audio_muted: false,
        }
    }
}

fn config_path(config_dir: &Path) -> PathBuf {
    let _ = fs::create_dir_all(config_dir);
    config_dir.join("config.json")
}

// One-time move: older versions stored config.json in the app-config dir
// (Roaming on Windows). Relocate it to the app-local-data dir (Local, next to
// the WebView2 EBWebView folder) so all app data lives in one place. Idempotent:
// no-op once the new file exists. Non-fatal — a failure just retries next launch.
pub fn migrate_to_data_dir(new_dir: &Path, old_dir: &Path) {
    let new_path = config_path(new_dir);
    // Already at the new location (or already migrated) — nothing to do.
    if new_path.exists() {
        return;
    }
    let old_path = old_dir.join("config.json");
    if !old_path.exists() {
        return;
    }
    // Ensure the new parent exists (config_path already create_dir_all's it,
    // but be defensive).
    let _ = fs::create_dir_all(new_path.parent().unwrap_or(Path::new("")));
    // Move atomically: rename across the same volume is fine (both under AppData).
    // A cross-volume rename could fail on exotic setups; fall back to copy+delete.
    if fs::rename(&old_path, &new_path).is_err() {
        if fs::copy(&old_path, &new_path).is_ok() {
            let _ = fs::remove_file(&old_path);
        }
    }
    // Best-effort: remove the now-empty legacy dir. remove_dir (not _all)
    // only succeeds on an empty dir, so we never clobber anything unexpected.
    let _ = fs::remove_dir(old_dir);
}

pub fn load(config_dir: &Path) -> Config {
    let p = config_path(config_dir);
    match fs::read_to_string(&p) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => Config::default(),
    }
}

pub fn save(config_dir: &Path, cfg: &Config) {
    let p = config_path(config_dir);
    if let Ok(s) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(&p, s);
    }
}
