//! Use-mode preview panel support (the port of preset-selector.js's
//! `showPreview` machinery): target description, the async decode
//! pipeline, and the variables-section row model.
//!
//! The original fetches preview bytes through the backend
//! `image_get_preview` command (which refuses paths whose on-disk
//! casing does not match exactly) and hands the browser a data URL.
//! Here the same bytes are decoded on a background thread into a
//! single-frame [`RenderImage`] — the FlyingPan `wallpaper.rs`
//! pattern — and cached in an LRU keyed by the preview's relative
//! path, exactly like the original's cap-60 `previewCache`.

use std::path::Path;
use std::sync::Arc;

use gpui::RenderImage;
use image::Frame;
use osc_core::preset_applier::TintOp;
use serde_json::Value;
use smallvec::SmallVec;

/// Decode cap for preview images. The panel is 40% of the main area
/// (≈350–600 CSS px wide depending on window size, ≈900 device px on
/// a maximised 1080p screen at 150%); 1024 keeps hi-dpi headroom
/// while bounding decode time and texture memory. It is also the
/// size the phase-1 tint bench measured (PREP.md §3).
pub const PREVIEW_MAX_DIM: u32 = 1024;

/// Entry cap of the preview cache — the original's
/// `OpTable.createLruMap(60)`.
pub const PREVIEW_CACHE_CAP: usize = 60;

/// What the panel is showing for one target. `key` is the original's
/// `lastPreviewId` (a preset id, or `group:<gid>`), prefixed here so
/// the two namespaces can never collide in one string.
#[derive(Clone)]
pub struct PreviewTarget {
    pub key: String,
    pub name: String,
    pub desc: String,
    /// `"sequence"` for frame-cycling previews, `"image"` otherwise
    /// (the original's `previewKind`, defaulted the same way).
    pub kind: String,
    /// Relative preview path (single image; for sequences this is
    /// also the first frame's path, mirroring the stored meta).
    pub path: Option<String>,
    /// Sequence frames (relative paths); empty for single images.
    pub frames: Vec<String>,
    /// Sequence frame rate; −1 means "cycle all frames in 1s".
    pub fps: i64,
    /// Presets whose actions feed the variables section: the hovered
    /// preset itself, or every selected preset for the
    /// selection-driven preview. Empty for group targets (the
    /// original gives group previews no vars section).
    pub var_ids: Vec<i64>,
}

fn meta_str(meta: &Value, key: &str) -> Option<String> {
    meta.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Build the preview target for a preset from the scan result.
pub fn preset_target(data: &Value, pid: i64) -> Option<PreviewTarget> {
    let p = data["presets"]
        .as_array()?
        .iter()
        .find(|p| p["id"].as_i64() == Some(pid))?;
    let meta = &p["meta"];
    let frames: Vec<String> = meta["previewFrames"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|f| f.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(PreviewTarget {
        key: format!("preset:{pid}"),
        name: meta_str(meta, "name").unwrap_or_else(|| {
            osc_core::i18n::t("preset.fallback_name", &[("id", &pid.to_string())])
        }),
        desc: meta["description"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string(),
        kind: meta_str(meta, "previewKind").unwrap_or_else(|| "image".into()),
        path: meta_str(meta, "previewPath"),
        frames,
        fps: meta["previewFps"].as_i64().unwrap_or(12),
        var_ids: vec![pid],
    })
}

/// Build the preview target for a group (plain header, table header,
/// table option tag, or table row label) from the scan result.
pub fn group_target(data: &Value, gid: i64) -> Option<PreviewTarget> {
    let g = data["groups"]
        .as_array()?
        .iter()
        .find(|g| g["id"].as_i64() == Some(gid))?;
    let frames: Vec<String> = g["previewFrames"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|f| f.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(PreviewTarget {
        key: format!("group:{gid}"),
        name: g["name"].as_str().unwrap_or("").to_string(),
        desc: g["description"].as_str().unwrap_or("").trim().to_string(),
        kind: meta_str(g, "previewKind").unwrap_or_else(|| "image".into()),
        path: meta_str(g, "previewPath"),
        frames,
        fps: g["previewFps"].as_i64().unwrap_or(12),
        var_ids: Vec::new(),
    })
}

/// Decode one preview image into a single-frame `RenderImage`
/// (BGRA), downscaling to [`PREVIEW_MAX_DIM`]. Runs the existence +
/// exact-case check the original's backend applies, so a stored path
/// whose folder was renamed only in casing reports missing, exactly
/// like `get_preview_data_url`. An animated file contributes its
/// first frame only (`image::load_from_memory` semantics) — the
/// panel's sequence kind is the original's only multi-frame form.
///
/// `tint` applies osc-core's stage-1 CPU tint to the downscaled
/// pixels before the BGRA swap — the same call the future edit-mode
/// tint preview will make. The use-mode panel passes `None`: the
/// original's use-mode preview is the stored image, untinted (its
/// WebGL tint preview exists only in the edit-mode tint tab).
pub fn decode_preview_image(abs: &Path, tint: Option<&TintOp>) -> Option<Arc<RenderImage>> {
    if !abs.exists() || !osc_core::preset_manager::path_matches_case(abs) {
        return None;
    }
    let bytes = std::fs::read(abs).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let img = if img.width() > PREVIEW_MAX_DIM || img.height() > PREVIEW_MAX_DIM {
        img.thumbnail(PREVIEW_MAX_DIM, PREVIEW_MAX_DIM)
    } else {
        img
    };
    let mut rgba = img.to_rgba8();
    if rgba.width() == 0 || rgba.height() == 0 {
        return None;
    }
    if let Some(op) = tint {
        osc_core::preset_applier::apply_tint_stage1(&mut rgba, op);
    }
    for px in rgba.pixels_mut() {
        px.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(SmallVec::from_elem(
        Frame::new(rgba),
        1,
    ))))
}

/// One row of the variables section under the preview image
/// (`.preset-preview-panel__vars`): a colour swatch, a kind tag (or,
/// for tint vars, the mode's localised name — the original shows an
/// editable dropdown there; editing belongs to the colour-variables
/// manager, so the shell renders the same slot read-only), the
/// variable name, and the reference count when above one.
#[derive(Clone)]
pub struct VarRow {
    /// Swatch colour as (r, g, b, a) in 0..1.
    pub rgba: (f32, f32, f32, f32),
    pub tag: String,
    pub name: String,
    /// Localised "×n references" label; empty when referenced once.
    pub refs_label: String,
    /// Tint rows render after the rgb/rgba rows, below a divider.
    pub is_tint: bool,
}

/// Wrap an in-memory RGBA image as a GPUI render image (R/B swap
/// to BGRA, as `decode_preview_image` does) — the tint/layer
/// editor previews compose their pixels in osc-core and hand the
/// result over here.
pub fn rgba_to_render_image(mut rgba: image::RgbaImage) -> Arc<RenderImage> {
    for px in rgba.pixels_mut() {
        px.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(SmallVec::from_elem(Frame::new(rgba), 1)))
}
