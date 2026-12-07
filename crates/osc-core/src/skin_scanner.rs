// List installed skins under osu!/Skins. For each: folder name, has skin.ini,
// preset count (from config.osp in that skin dir), absolute path.
// Sort using Windows natural sort (StrCmpLogicalW) to match osu! + Explorer.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinInfo {
    pub name: String,
    #[serde(rename = "hasSkinIni")]
    pub has_skin_ini: bool,
    #[serde(rename = "presetCount")]
    pub preset_count: i64,
    pub path: String,
}

/// Compare two strings using Windows natural sort (StrCmpLogicalW), matching
/// osu! and Windows Explorer ordering. Falls back to byte sort on non-Windows.
#[cfg(windows)]
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    type StrCmpLogicalW = unsafe extern "system" fn(*const u16, *const u16) -> i32;
    static CMP: std::sync::OnceLock<Option<StrCmpLogicalW>> = std::sync::OnceLock::new();
    let func = *CMP.get_or_init(|| {
        // Dynamically load StrCmpLogicalW from shlwapi.dll (avoid hard dep).
        extern "system" {
            fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
            fn GetProcAddress(h: *mut std::ffi::c_void, name: *const u8) -> *mut std::ffi::c_void;
        }
        let dll: Vec<u16> = "shlwapi.dll\0".encode_utf16().collect();
        let h = unsafe { LoadLibraryW(dll.as_ptr()) };
        if h.is_null() {
            return None;
        }
        let proc = b"StrCmpLogicalW\0";
        let f = unsafe { GetProcAddress(h, proc.as_ptr()) };
        if f.is_null() {
            return None;
        }
        Some(unsafe { std::mem::transmute::<*mut std::ffi::c_void, StrCmpLogicalW>(f) })
    });
    match func {
        Some(f) => {
            let wa: Vec<u16> = OsStr::new(a)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let wb: Vec<u16> = OsStr::new(b)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let r = unsafe { f(wa.as_ptr(), wb.as_ptr()) };
            r.cmp(&0)
        }
        None => a.cmp(b),
    }
}

#[cfg(not(windows))]
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.cmp(b)
}

pub fn scan_skins(osu_path: &str) -> Vec<SkinInfo> {
    let skins_dir = crate::osu_path::get_skins_path(osu_path);
    let mut out: Vec<SkinInfo> = Vec::new();
    let Ok(rd) = std::fs::read_dir(&skins_dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let ft = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let dir = entry.path();
        let has_skin_ini = dir.join("skin.ini").exists();
        let preset_count = count_presets(&dir);
        let path = dir.to_string_lossy().to_string();
        out.push(SkinInfo {
            name,
            has_skin_ini,
            preset_count,
            path,
        });
    }
    out.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    out
}

/// Count presets in a skin dir. Format-aware via preset_manager: reads the
/// SQLite count on a modern .osp, or parses legacy JSON. Returns 0 on any error
/// (missing/corrupt file). Does NOT trigger the JSON→SQLite migration — this is
/// a cheap read-only listing call.
pub fn count_presets(skin_dir: &Path) -> i64 {
    crate::preset_manager::count_presets_in_skin(skin_dir)
}

/// Resolve a skin name to its absolute path under osu!/Skins.
///
/// Returns the skin directory's REAL filesystem casing, not the casing of the
/// configured osu_path + skin_name. The UI strips this prefix from
/// dialog-chosen absolute paths with a CASE-SENSITIVE compare; if the path's
/// casing drifted from the disk's, either the prefix fails to strip (path
/// looks "outside" the skin) or it strips with foreign casing (same file
/// stored as two divergent strings → dedup/drift). Reading the actual dir
/// entry gives the canonical casing both sides agree on. Falls back to the
/// joined path if the skin folder can't be read (e.g. just deleted).
///
/// (Moved from the Tauri lib.rs helper `skin_path_from_name`, minus its
/// config_store lookup — the caller supplies `osu_path`.)
pub fn resolve_skin_path(osu_path: &str, skin_name: &str) -> String {
    let skins_dir = crate::osu_path::get_skins_path(osu_path);
    let target_lc = skin_name.to_lowercase();
    if let Ok(rd) = std::fs::read_dir(&skins_dir) {
        for entry in rd.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            if entry.file_name().to_string_lossy().to_lowercase() == target_lc {
                return entry.path().to_string_lossy().to_string();
            }
        }
    }
    crate::osu_path::get_skin_path(osu_path, skin_name)
        .to_string_lossy()
        .to_string()
}
