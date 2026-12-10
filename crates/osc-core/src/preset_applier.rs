// Apply presets to a skin: merge skin.ini edits, copy/delete files inside the
// skin dir. Faithful port of preset-applier.js. SECURITY: double-gated path
// containment (reject '..' / absolute, then normalize + starts_with skin dir).
// Uses lexical normalization (not canonicalize) to match JS path.normalize and
// to work on not-yet-created destination dirs.

use crate::preset_manager::{path_matches_case, Group};
use indexmap::IndexMap;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// No-hyphen sequence-frame allowlist, generated from the single source
// seq-nohyphen.json in the crate root (mirrors the renderer's
// window.__SEQ_NOHYPHEN__). See build.rs. The frontend's OpTable.SEQ_NOHYPHEN
// must stay byte-identical to this.
include!(concat!(env!("OUT_DIR"), "/seq_nohyphen.rs"));

fn normalize_lexical(p: &str) -> String {
    // emulate Node path.normalize for our containment check: collapse separators,
    // resolve ".." and "." segments. Good enough for starts_with comparison.
    let mut segs: Vec<String> = Vec::new();
    let mut root = String::new();
    let p_norm_sep = p.replace('\\', "/");
    if p_norm_sep.starts_with('/') {
        root.push('/');
    } else if p_norm_sep.len() >= 2 {
        let b = p_norm_sep.as_bytes();
        if b[1] == b':' {
            root.push_str(&p_norm_sep[..2]);
            if p_norm_sep.len() > 2 && p_norm_sep.as_bytes()[2] == b'/' {
                root.push('/');
            }
        }
    }
    for part in p_norm_sep.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s.to_string()),
        }
    }
    let joined = segs.join("/");
    if root.is_empty() {
        joined
    } else if root.ends_with('/') {
        format!("{}{}", root, joined)
    } else if joined.is_empty() {
        root
    } else {
        format!("{}/{}", root, joined)
    }
}

/// True if `dest` is within `skin_root` (lexical). Mirrors the JS check
/// `normalizedDest.startsWith(normalizedSkin + sep) || === normalizedSkin`.
fn is_within(dest: &str, skin_root: &str) -> bool {
    let n_dest = normalize_lexical(dest);
    let n_root = normalize_lexical(skin_root);
    // An empty skin_root would make starts_with("") trivially true for every
    // dest, defeating the path-containment check. Treat it as "not contained".
    if n_root.is_empty() {
        return false;
    }
    if n_dest == n_root {
        return true;
    }
    let with_sep = if n_root.ends_with('/') || n_root.is_empty() {
        format!("{}{}", n_root, "")
    } else {
        format!("{}/", n_root)
    };
    // accept both '/' separator (our normalized form) — n_dest starts with n_root + "/"
    n_dest.starts_with(&with_sep)
}

fn is_absolute_js(p: &str) -> bool {
    let p2 = p.replace('\\', "/");
    p2.starts_with('/') || (p2.len() >= 2 && p2.as_bytes()[1] == b':')
}

// If the filename has an "@2x" HD suffix right before the extension
// (e.g. "cursor@2x.png"), return the path with "@2x" dropped ("cursor.png").
// Used to fall back to the non-HD variant when the @2x file is missing and
// the operation is not in "exact" mode.
fn without_2x(p: &Path) -> Option<PathBuf> {
    let fname = p.file_name()?.to_str()?;
    let i = fname.rfind("@2x.")?; // index of the '@' in "@2x."
    let new_fname = format!("{}{}", &fname[..i], &fname[i + 3..]); // drop "@2x", keep the '.'
    Some(p.with_file_name(new_fname))
}

// The trailing suffix of a source filename to carry onto a non-directory
// destination: the "@2x" HD marker (if present) plus the extension (if present).
//   "cursor@2x.png" → "@2x.png"
//   "cursor.png"    → ".png"
//   "cursor@2x"     → "@2x"
//   "cursor"        → ""   (no suffix — don't append anything)
// Used so a copy/tint destination keeps the source's HD marker and format
// (a byte copy to a stem with no extension is useless to osu!). Returns "" when
// the source has neither, so callers append nothing.
fn source_suffix(source_name: &str) -> String {
    let base = Path::new(source_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(source_name);
    // Start of the suffix = earliest of the "@2x" marker or the first '.'.
    let at = base.rfind("@2x");
    let dot = base.find('.');
    let start = match (at, dot) {
        (Some(a), Some(d)) => a.min(d),
        (Some(a), None) => a,
        (None, Some(d)) => d,
        (None, None) => return String::new(),
    };
    base[start..].to_string()
}

// Apply the source's suffix (@2x + ext) to a non-directory destination stem.
// `dest_rel` is the stored stem (e.g. "mania/custom" or "mania/sub/custom");
// returns "mania/custom@2x.png". If the source has no suffix, the stem is
// returned unchanged. Directory dests (trailing '/') are returned as-is.
fn apply_source_suffix(dest_rel: &str, source_name: &str) -> String {
    if dest_rel.is_empty() || dest_rel.ends_with('/') || dest_rel.ends_with('\\') {
        return dest_rel.to_string();
    }
    let suffix = source_suffix(source_name);
    if suffix.is_empty() {
        return dest_rel.to_string();
    }
    // Strip any user-typed suffix from the last segment before re-attaching the
    // source's, so "custom.gif" + source "x@2x.png" → "custom@2x.png".
    let p = PathBuf::from(dest_rel);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| dest_rel.to_string());
    // file_stem already strips "@2x"/extension, so just re-attach the suffix.
    let base = format!("{}{}", stem, suffix);
    match p.parent().filter(|pp| !pp.as_os_str().is_empty()) {
        Some(pp) => pp.join(base).to_string_lossy().to_string(),
        None => base,
    }
}

// Append the source's sequence index, then re-attach its @2x + extension — the
// shared dest-stem computation used by both copy and tint. Returns the dest
// relative path with both transforms applied (no skin_path prefix). Callers
// that need a guaranteed extension (tint's image::save) add a .png fallback on
// top; byte copy doesn't need one.
fn apply_index_and_suffix(dest_rel: &str, use_src_name: &str) -> String {
    let with_index = apply_seq_index(dest_rel, use_src_name);
    apply_source_suffix(&with_index, use_src_name)
}

// Parse a sequence-frame index out of a source filename, returning
// (style, index) where style is "-" ("-N" form, e.g. "sliderb-0") or "" (no-
// hyphen "N" form, e.g. "sliderb0"). Returns None when the name is not a frame.
// Mirrors the renderer's OpTable.parseFrame: only "-N" style is universal; the
// no-hyphen style is recognized only for a fixed allowlist of osu! animation
// names (so "menu0" is never misread as a frame). @2x/extension/format suffix
// are ignored, and the no-hyphen match requires the FULL non-digit base to be in
// the allowlist (no prefix matching).
fn parse_seq_index(source_name: &str) -> Option<(&'static str, i64)> {
    // Operate on the file NAME, then strip extension + @2x + format suffix.
    let base_full = Path::new(source_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(source_name);
    let mut b = match base_full.rfind('.') {
        Some(dot) => &base_full[..dot],
        None => base_full,
    };
    if let Some(stripped) = b.strip_suffix("@2x") {
        b = stripped;
    }
    // Strip an osu! format suffix ("-x"/"-dot"/"-comma"/"-percent") so e.g.
    // "sliderb-0-dot" still classifies as frame index 0.
    for suf in ["-x", "-dot", "-comma", "-percent"] {
        if let Some(stripped) = b.strip_suffix(suf) {
            b = stripped;
            break;
        }
    }
    // "-N" style (hyphenated): any base, e.g. "sliderb-0".
    if let Some(idx) = b.rfind('-') {
        if let Ok(n) = b[idx + 1..].parse::<i64>() {
            // Make sure there's a base before the hyphen (not "-0" alone).
            if idx > 0 {
                return Some(("-", n));
            }
        }
    }
    // "N" style (no hyphen): ONLY for the fixed allowlist, e.g. "sliderb0".
    // Find the trailing digit run; the entire non-digit prefix must be allowlisted.
    let digits_start = b
        .bytes()
        .rposition(|c| !c.is_ascii_digit())
        .map(|p| p + 1)
        .unwrap_or(0);
    if digits_start > 0 && digits_start < b.len() {
        let prefix = &b[..digits_start];
        let digits = &b[digits_start..];
        const NOHYPHEN: &[&str] = SEQ_NOHYPHEN.as_slice();
        if NOHYPHEN.contains(&prefix) {
            if let Ok(n) = digits.parse::<i64>() {
                return Some(("", n));
            }
        }
    }
    None
}

// Append the source's own sequence index to the destination stem, in the
// source's style, so a group destination applied to each member produces a
// distinct file: "mania/sliderb" + "sliderb-3.png" → "mania/sliderb-3", and a
// dest carrying a USER suffix like "mania/N#0" + "fade-3.png" → "mania/N#0-3".
// The index is appended UNCONDITIONALLY (even when the dest already ends in a
// digit) — that trailing digit is a user suffix, not a frame index, and skipping
// it would collapse every group member onto one file. Empty/directory dests are
// returned unchanged (can't append to a folder). Non-frame sources are left as
// typed. The osu! no-hyphen style is preserved (sliderb3). Used by copy + tint
// before apply_source_suffix re-attaches @2x/ext.
fn apply_seq_index(dest_rel: &str, source_name: &str) -> String {
    if dest_rel.is_empty() || dest_rel.ends_with('/') || dest_rel.ends_with('\\') {
        return dest_rel.to_string();
    }
    let (style, index) = match parse_seq_index(source_name) {
        Some(v) => v,
        None => return dest_rel.to_string(), // source isn't a frame → leave dest as typed
    };
    // Append unconditionally (see the doc comment above for why a trailing user
    // digit must not cause a skip).
    let sep = if style == "-" { "-" } else { "" };
    format!("{}{}{}", dest_rel, sep, index)
}

// Parse a "r,g,b[,a]" color string into (r,g,b,a) u8. Missing r/g/b default
// to 0, missing alpha to 255 (opaque); out-of-range values clamp to 0..255
// (NOT the `as u8` wraparound, e.g. 300→255 not 44). This rule MIRRORS the
// renderer's TintPipeline.parseColorUniforms so live preview and applied PNG
// agree on every input. Backend is the canonical source — see [[tint-action-field-whitelist]].
fn parse_color(s: &str) -> (u8, u8, u8, u8) {
    let parts: Vec<f64> = s
        .split(',')
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .collect();
    let chan = |i: usize, default: u8| -> u8 {
        parts
            .get(i)
            .map(|v| v.round().clamp(0.0, 255.0) as u8)
            .unwrap_or(default)
    };
    (chan(0, 0), chan(1, 0), chan(2, 0), chan(3, 255))
}

// sRGB <-> HSL helper (0..1 floats) for the lightness-preserving mode.
fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < 1e-9 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + (if g < b { 6.0 } else { 0.0 })
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}
fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    if s.abs() < 1e-9 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to = |t: f64| {
        let t = if t < 0.0 {
            t + 1.0
        } else if t > 1.0 {
            t - 1.0
        } else {
            t
        };
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 0.5 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    };
    (hue_to(h + 1.0 / 3.0), hue_to(h), hue_to(h - 1.0 / 3.0))
}

// Decode PNG at src, apply the tint blend, write PNG to dest.
// All parameters for one image-edit operation (tint → crop → darken stages).
pub struct TintOp {
    pub tint_enabled: bool,
    pub color: String,
    pub mode: String,
    pub crop_enabled: bool,
    pub crop_a: f64,
    pub crop_b: f64,
    pub crop_c: f64,
    pub crop_d: f64,
    pub crop_tile: bool,
    pub crop_tile_dir: String,
    #[allow(dead_code)] // kept for deserializing older presets; darken is now derived
    pub darken_enabled: bool,
    pub darken_d: f64,
    pub darken_opacity: f64,
    // PS-style Hue/Saturation adjustment offsets (hue-shift mode).
    // hue_shift -180..180 (deg), sat_shift/light_shift -100..100 (percent).
    // Identity at 0; ignored by every mode except "hue-shift".
    pub hue_shift: f64,
    pub sat_shift: f64,
    pub light_shift: f64,
}

/// Build a [`TintOp`] from a stored `fileTints` entry — or from a
/// layer's tint fields, which use the same key set. Defaults mirror
/// preset-editor.js's `normalizeTint` (compact storage omits them).
pub fn tint_op_from_value(v: &Value) -> TintOp {
    TintOp {
        tint_enabled: v
            .get("tintEnabled")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        color: v
            .get("color")
            .and_then(|x| x.as_str())
            .unwrap_or("255,255,255,255")
            .to_string(),
        mode: v
            .get("mode")
            .and_then(|x| x.as_str())
            .unwrap_or("replace")
            .to_string(),
        crop_enabled: v
            .get("cropEnabled")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        crop_a: v.get("cropA").and_then(|x| x.as_f64()).unwrap_or(0.0),
        crop_b: v.get("cropB").and_then(|x| x.as_f64()).unwrap_or(0.0),
        crop_c: v.get("cropC").and_then(|x| x.as_f64()).unwrap_or(32768.0),
        crop_d: v.get("cropD").and_then(|x| x.as_f64()).unwrap_or(0.0),
        crop_tile: v.get("cropTile").and_then(|x| x.as_bool()).unwrap_or(false),
        crop_tile_dir: v
            .get("cropTileDir")
            .and_then(|x| x.as_str())
            .unwrap_or("down")
            .to_string(),
        darken_enabled: v
            .get("darkenEnabled")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        darken_d: v.get("darkenD").and_then(|x| x.as_f64()).unwrap_or(0.0),
        darken_opacity: v
            .get("darkenOpacity")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0),
        hue_shift: v.get("hueShift").and_then(|x| x.as_f64()).unwrap_or(0.0),
        sat_shift: v.get("satShift").and_then(|x| x.as_f64()).unwrap_or(0.0),
        light_shift: v.get("lightShift").and_then(|x| x.as_f64()).unwrap_or(0.0),
    }
}

/// Resolve a stored source for PREVIEW purposes: the absolute path
/// of the file that apply would read (with the `@2x` fallback when
/// `exact` is off), or `None` when apply would skip the source
/// (missing / case-mismatched). Thin wrapper over `resolve_source`
/// with no destination and no warnings sink.
pub fn resolve_preview_source(skin_path: &str, source: &str, exact: bool) -> Option<String> {
    resolve_source(skin_path, source, "", exact, "", &mut Vec::new()).map(|(p, _)| p)
}

fn apply_tint(src: &str, dest: &str, op: &TintOp) -> Result<(), String> {
    let img = image::open(src).map_err(|e| e.to_string())?;
    let rgba = process_tint_image(img.to_rgba8(), op);
    let (w, h) = rgba.dimensions();
    write_image_by_ext(dest, &rgba, w, h)
}

/// The full tint pipeline (stage 1 tint → stage 2 crop → stage 3
/// darken) on an in-memory image — the exact transform `apply_tint`
/// performs between decode and encode, exposed so the GPUI tint
/// preview renders precisely what apply will write (the original's
/// preview used a WebGL approximation of the same math). Callers
/// previewing a downscaled copy scale the crop/darken parameters
/// first (they are in source pixels).
pub fn process_tint_image(mut rgba: image::RgbaImage, op: &TintOp) -> image::RgbaImage {
    // Stage 1: tint (parallelized across pixel rows via rayon).
    apply_tint_stage1(&mut rgba, op);

    // Stage 2: crop — split at row tail_h; compose blank + tail + body-extended to out_h.
    if op.crop_enabled {
        let (w, h) = rgba.dimensions();
        let tail_h = ((op.crop_a.round() as u64).min(h as u64)) as usize;
        let blank = (op.crop_b.round().max(0.0) as u64) as usize;
        let out_h = ((op.crop_c.round() as u64).max(1)) as usize;
        let body_src_h = (h as usize).saturating_sub(tail_h);
        let stride = w as usize * 4;
        // Output buffer (zero-initialized → blank region stays transparent).
        let mut out = vec![0u8; out_h * stride].into_boxed_slice();
        let out_buf = &mut out;
        let src_buf = rgba.as_raw();
        let y0 = blank + tail_h; // body starts at this output row
        let tile = op.crop_tile;
        let tile_up = op.crop_tile_dir == "up";
        // Three-segment model. The source is split into TOP (LN tail, height tail_h),
        // MIDDLE (stretch source, height b = cropD), BOTTOM (the rest). The output places
        // TOP 1:1 at the top, BOTTOM 1:1 anchored to the output bottom, and
        // STRETCHES the middle to fill the gap between them. cropD is the SOURCE
        // height of the stretched middle (NOT the output gap); the gap is implicit.
        // cropD==0 means "no explicit stretch range" → stretch the WHOLE body
        // (mirrors the pre-cropD behaviour: one linear stretch of the entire body,
        // no 1:1 bottom). So b=0 only when the body itself is empty.
        let crop_d = op.crop_d.round().max(0.0) as u64;
        let b = (if crop_d > 0 {
            crop_d.min(body_src_h as u64)
        } else {
            body_src_h as u64
        }) as usize;
        let mid_bot = tail_h + b; // middle source bottom
        let bot_src = (h as usize).saturating_sub(mid_bot); // bottom source span (1:1)
        let pin_out_top = out_h.saturating_sub(bot_src); // bottom output start
        let stretch_out = pin_out_top.saturating_sub(y0); // stretched output span

        // Fill each output row in parallel: tail (1:1) or body (stretch/tile).
        out_buf
            .par_chunks_mut(stride)
            .enumerate()
            .for_each(|(oy, orow)| {
                if oy < blank {
                    return;
                } // blank → leave zeroed
                let src_row_bytes: &[u8] = if oy < y0 {
                    // Tail: 1:1 from source top.
                    let sy = oy - blank;
                    &src_buf[sy * stride..sy * stride + stride]
                } else if body_src_h == 0 {
                    return;
                } else {
                    // Body region.
                    let into = oy - y0;
                    let sy = if tile {
                        if tile_up {
                            // Tile upward from the bottom edge.
                            let from_bottom = out_h - 1 - oy;
                            body_src_h - (from_bottom % body_src_h) - 1
                        } else {
                            tail_h + (into % body_src_h)
                        }
                    } else {
                        // Three-segment fill: stretched middle [y0, pin_out_top),
                        // 1:1 bottom [pin_out_top, out_h).
                        if oy >= pin_out_top && bot_src > 0 {
                            // 1:1 bottom: anchored to source/source-bottom.
                            mid_bot + (oy - pin_out_top)
                        } else if b > 0 && stretch_out > 0 {
                            // Stretched middle: map output row into the middle source [tail_h, mid_bot).
                            tail_h + into * b / stretch_out
                        } else {
                            // Degenerate gap (empty body, no stretch source): copy the
                            // tail's last source row so the gap isn't zeroed/black.
                            tail_h.saturating_sub(1)
                        }
                    };
                    let sy = sy.min(h as usize - 1);
                    &src_buf[sy * stride..sy * stride + stride]
                };
                orow[..stride].copy_from_slice(src_row_bytes);
            });
        // Wrap into RgbaImage (dimensions = w × out_h).
        rgba = image::ImageBuffer::from_raw(w, out_h as u32, out.into_vec()).unwrap_or(rgba);
    }

    // Stage 3: darken — single parallel pass. For each output row y:
    //   ghost   = source[y] * alpha          (translucent, at original position)
    //   opaque  = source[y - shift]          (full-opacity, shifted down by `shift`)
    // Composite opaque OVER ghost. The top `shift` rows show ghost only. This
    // matches the old two-overlay pipeline but avoids 3 full-image allocations
    // (scale_alpha clone + 2 overlays into a fresh buffer).
    // Darkening is a derived sub-state: active when crop is on AND opacity > 0
    // (matches the frontend's isDarkening — darkenD just controls the shift).
    if op.crop_enabled && op.darken_opacity > 0.0 {
        let shift = op.darken_d.round() as i64;
        let (w, h) = rgba.dimensions();
        let alpha = (255.0 * (op.darken_opacity / 100.0))
            .round()
            .clamp(0.0, 255.0) as u8;
        let af = alpha as f64 / 255.0;
        let src = rgba.clone();
        let mut out = image::RgbaImage::new(w, h);
        let stride = (w as usize) * 4;
        let src_buf: &[u8] = src.as_raw();
        let out_buf: &mut [u8] = out.as_mut();
        // Pair each output row with its source row index for the parallel iter.
        out_buf
            .par_chunks_mut(stride)
            .enumerate()
            .for_each(|(y, orow)| {
                let sy_opaque = y as i64 - shift;
                for (ox, opx) in orow.chunks_exact_mut(4).enumerate() {
                    let gi = y * stride + ox * 4;
                    let (gr, gg, gb, ga) = (
                        src_buf[gi],
                        src_buf[gi + 1],
                        src_buf[gi + 2],
                        src_buf[gi + 3],
                    );
                    let ga_f = ga as f64 * af;
                    if sy_opaque < 0 || sy_opaque >= h as i64 {
                        // Top strip: ghost only.
                        opx[0] = gr;
                        opx[1] = gg;
                        opx[2] = gb;
                        opx[3] = ga_f.round() as u8;
                        continue;
                    }
                    let oi = sy_opaque as usize * stride + ox * 4;
                    let (orr, org, orb, oa) = (
                        src_buf[oi],
                        src_buf[oi + 1],
                        src_buf[oi + 2],
                        src_buf[oi + 3],
                    );
                    // over-composite opaque (top) over ghost (bottom).
                    let oa_f = oa as f64;
                    let out_a = oa_f + ga_f * (1.0 - oa_f / 255.0);
                    if out_a <= 0.0 {
                        opx[3] = 0;
                        continue;
                    }
                    let s = 1.0 / out_a;
                    let ng = 1.0 - oa_f / 255.0;
                    opx[0] = ((orr as f64 * oa_f + gr as f64 * ga_f * ng) * s).round() as u8;
                    opx[1] = ((org as f64 * oa_f + gg as f64 * ga_f * ng) * s).round() as u8;
                    opx[2] = ((orb as f64 * oa_f + gb as f64 * ga_f * ng) * s).round() as u8;
                    opx[3] = out_a.round() as u8;
                }
            });
        rgba = out;
    }

    // Clear the bottom row of the final image (transparent). Done AFTER darken
    // because darken shifts content down by `shift` rows and would otherwise
    // re-fill a row cleared at crop time. osu! draws the LN body up to but not
    // including the very last row; this keeps the body exactly at cropC height.
    // Only applies when crop is enabled AND the output height is at the max LN
    // body height (≥ 32768): smaller outputs are regular cropped images that
    // should keep their bottom row.
    if op.crop_enabled && op.crop_c >= 32768.0 {
        let (cw, ch) = rgba.dimensions();
        if ch > 0 {
            let stride = (cw as usize) * 4;
            let last = (ch as usize - 1) * stride;
            let buf = rgba.as_mut();
            for b in &mut buf[last..last + stride] {
                *b = 0;
            }
        }
    }

    rgba
}

// Write an RGBA buffer to `dest`, picking the encoder by the destination path's
// extension. `.jpg`/`.jpeg` → JpegEncoder (quality 90); anything else → PNG
// (flate2 deflate, Fast). Shared by apply_tint and apply_layers so the encoded
// format always matches the filename extension (a `.jpg` path gets JPEG bytes).
//
// JPEG has no alpha channel: the alpha byte of each pixel is dropped (no
// background compositing). osu!'s JPEG elements (menu-background.jpg, etc.) are
// opaque, so this is lossless for the typical case; only a deliberately
// transparent composite exported as JPEG would show artefacts.
fn write_image_by_ext(dest: &str, rgba: &image::RgbaImage, w: u32, h: u32) -> Result<(), String> {
    use image::ImageEncoder;
    let ext = Path::new(dest)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    let raw = rgba.as_raw();
    let f = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    if ext == "jpg" || ext == "jpeg" {
        // JpegEncoder rejects Rgba8 (JPEG has no alpha) — strip to RGB first.
        let rgb: Vec<u8> = raw
            .chunks_exact(4)
            .flat_map(|px| &px[..3])
            .copied()
            .collect();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(f, 90);
        enc.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())
    } else {
        // PNG path (also the fallback for extensionless dest). zune-png was faster
        // but crashed (STATUS_STACK_BUFFER_OVERRUN) on very tall outputs under
        // debug builds, so we use the stable flate2 encoder.
        let enc = image::codecs::png::PngEncoder::new_with_quality(
            f,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        );
        enc.write_image(raw, w, h, image::ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())
    }
}

// Stage 1 of the tint pipeline: a per-pixel solid-color blend OR a hue-shift
// self-adjustment, applied in place. Shared by apply_tint (standalone tint op)
// and apply_layers (per-layer tint pre-pass). No-op when op.tint_enabled is
// false. Alpha is preserved (the picker alpha is blend STRENGTH, not opacity).
//
// `pub` in osc-core (with `pub TintOp`): the GPUI preview path calls this
// directly on the displayed image — it is the one deliberate API widening made
// during extraction; the math is untouched.
//
// This math MIRRORS the JS tintCanvas (tint-pipeline.js) — they must stay
// algebraically identical. Pinned to tests/fixtures/tint-blend-golden.json by
// blend_drift_tests below; regenerate via that test's `regenerate_golden` case
// after an intentional change, then re-verify JS matches.
pub fn apply_tint_stage1(rgba: &mut image::RgbaImage, op: &TintOp) {
    if !op.tint_enabled {
        return;
    }
    let (cr, cg, cb, ca) = parse_color(&op.color);
    let cf = |c: u8| c as f64 / 255.0;
    let crf = cf(cr);
    let cgf = cf(cg);
    let cbf = cf(cb);
    let t = cf(ca);
    let lerp = |orig: f64, blended: f64| orig + (blended - orig) * t;
    let mode = op.mode.clone();
    let (w, _h) = rgba.dimensions();
    let stride = (w as usize) * 4;
    let buf: &mut [u8] = rgba.as_mut();
    buf.par_chunks_mut(stride).for_each(|row| {
        for px in row.chunks_exact_mut(4) {
            let pa = px[3];
            if pa == 0 {
                continue;
            }
            let (prf, pgf, pbf) = (px[0] as f64, px[1] as f64, px[2] as f64);
            let (nr, ng, nb) = match mode.as_str() {
                "multiply" => {
                    let m = |p: f64, c: f64| p * c;
                    (
                        lerp(prf, m(prf, crf)),
                        lerp(pgf, m(pgf, cgf)),
                        lerp(pbf, m(pbf, cbf)),
                    )
                }
                "screen" => {
                    let s = |p: f64, c: f64| 255.0 - (255.0 - p) * (255.0 - c * 255.0) / 255.0;
                    (
                        lerp(prf, s(prf, crf)),
                        lerp(pgf, s(pgf, cgf)),
                        lerp(pbf, s(pbf, cbf)),
                    )
                }
                "overlay" => {
                    let o = |p: f64, c: f64| {
                        if p < 128.0 {
                            2.0 * p * (c * 255.0) / 255.0
                        } else {
                            255.0 - 2.0 * (255.0 - p) * (255.0 - c * 255.0) / 255.0
                        }
                    };
                    (
                        lerp(prf, o(prf, crf)),
                        lerp(pgf, o(pgf, cgf)),
                        lerp(pbf, o(pbf, cbf)),
                    )
                }
                "darken" => {
                    let d = |p: f64, c: f64| p.min(c) * 255.0;
                    (
                        lerp(prf, d(prf / 255.0, crf)),
                        lerp(pgf, d(pgf / 255.0, cgf)),
                        lerp(pbf, d(pbf / 255.0, cbf)),
                    )
                }
                "lighten" => {
                    let l = |p: f64, c: f64| p.max(c) * 255.0;
                    (
                        lerp(prf, l(prf / 255.0, crf)),
                        lerp(pgf, l(pgf / 255.0, cgf)),
                        lerp(pbf, l(pbf / 255.0, cbf)),
                    )
                }
                "soft-light" => {
                    let sl = |a: f64, b: f64| {
                        if b <= 0.5 {
                            2.0 * a * b + a * a * (1.0 - 2.0 * b)
                        } else {
                            2.0 * a * (1.0 - b) + a * a * (2.0 * b - 1.0)
                        }
                    };
                    (
                        lerp(prf, sl(prf / 255.0, crf) * 255.0),
                        lerp(pgf, sl(pgf / 255.0, cgf) * 255.0),
                        lerp(pbf, sl(pbf / 255.0, cbf) * 255.0),
                    )
                }
                "hard-light" => {
                    let hl = |a: f64, b: f64| {
                        if b <= 0.5 {
                            2.0 * a * b
                        } else {
                            1.0 - 2.0 * (1.0 - a) * (1.0 - b)
                        }
                    };
                    (
                        lerp(prf, hl(prf / 255.0, crf) * 255.0),
                        lerp(pgf, hl(pgf / 255.0, cgf) * 255.0),
                        lerp(pbf, hl(pbf / 255.0, cbf) * 255.0),
                    )
                }
                "difference" => (
                    lerp(prf, (prf / 255.0 - crf).abs() * 255.0),
                    lerp(pgf, (pgf / 255.0 - cgf).abs() * 255.0),
                    lerp(pbf, (pbf / 255.0 - cbf).abs() * 255.0),
                ),
                "exclusion" => {
                    let ex = |a: f64, b: f64| a + b - 2.0 * a * b;
                    (
                        lerp(prf, ex(prf / 255.0, crf) * 255.0),
                        lerp(pgf, ex(pgf / 255.0, cgf) * 255.0),
                        lerp(pbf, ex(pbf / 255.0, cbf) * 255.0),
                    )
                }
                "hue" => {
                    let (ch, _, _) = rgb_to_hsl(crf, cgf, cbf);
                    let (_, ps, pl) = rgb_to_hsl(cf(px[0]), cf(px[1]), cf(px[2]));
                    let (rr, rg, rb) = hsl_to_rgb(ch, ps, pl);
                    (
                        lerp(prf, rr * 255.0),
                        lerp(pgf, rg * 255.0),
                        lerp(pbf, rb * 255.0),
                    )
                }
                "hue-shift" => {
                    let (ph, ps, pl) = rgb_to_hsl(cf(px[0]), cf(px[1]), cf(px[2]));
                    let h = ((ph + op.hue_shift / 360.0) % 1.0 + 1.0) % 1.0;
                    let s = (ps + op.sat_shift / 100.0).clamp(0.0, 1.0);
                    let l = (pl + op.light_shift / 100.0).clamp(0.0, 1.0);
                    let (rr, rg, rb) = hsl_to_rgb(h, s, l);
                    (
                        lerp(prf, rr * 255.0),
                        lerp(pgf, rg * 255.0),
                        lerp(pbf, rb * 255.0),
                    )
                }
                "saturation" => {
                    let (_, cs, _) = rgb_to_hsl(crf, cgf, cbf);
                    let (ph, _, pl) = rgb_to_hsl(cf(px[0]), cf(px[1]), cf(px[2]));
                    let (rr, rg, rb) = hsl_to_rgb(ph, cs, pl);
                    (
                        lerp(prf, rr * 255.0),
                        lerp(pgf, rg * 255.0),
                        lerp(pbf, rb * 255.0),
                    )
                }
                "color" => {
                    let (ch, cs, _) = rgb_to_hsl(crf, cgf, cbf);
                    let (_, _, pl) = rgb_to_hsl(cf(px[0]), cf(px[1]), cf(px[2]));
                    let (rr, rg, rb) = hsl_to_rgb(ch, cs, pl);
                    (
                        lerp(prf, rr * 255.0),
                        lerp(pgf, rg * 255.0),
                        lerp(pbf, rb * 255.0),
                    )
                }
                "luminosity" => {
                    let (_, _, cl) = rgb_to_hsl(crf, cgf, cbf);
                    let (ph, ps, _) = rgb_to_hsl(cf(px[0]), cf(px[1]), cf(px[2]));
                    let (rr, rg, rb) = hsl_to_rgb(ph, ps, cl);
                    (
                        lerp(prf, rr * 255.0),
                        lerp(pgf, rg * 255.0),
                        lerp(pbf, rb * 255.0),
                    )
                }
                _ => (
                    lerp(prf, cr as f64),
                    lerp(pgf, cg as f64),
                    lerp(pbf, cb as f64),
                ),
            };
            px[0] = nr.round() as u8;
            px[1] = ng.round() as u8;
            px[2] = nb.round() as u8;
            // px[3] (alpha) preserved
        }
    });
}

// Compose a layer stack into one output PNG. Each `stack` value carries
// destination, canvasMode ('bottom'|'max'), and a layers[] (top→bottom: layers[0]
// = highest). Compositing iterates in reverse (lowest first). Each
// layer: source/exact/blendMode/opacity/offsetX/offsetY. Resolves each layer's
// source via resolve_source, computes the canvas (bottom layer size, or max
// width×max height across layers), over-composites per blend+opacity+offset,
// then writes PNG via PngEncoder (like apply_tint).
//
// Blend math: each mode is "base B vs source S" (PS convention — the active
// layer is the source). The blended result is then over-composited onto the
// accumulator with strength = layerOpacity * layerPixelAlpha. 'normal' = plain
// alpha-over (no blend).
fn compose_layer_stack(skin_path: &str, stack: &Value) -> Result<image::RgbaImage, String> {
    let dest_rel = stack
        .get("destination")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let canvas_mode = stack
        .get("canvasMode")
        .and_then(|v| v.as_str())
        .unwrap_or("bottom");
    let layers = stack
        .get("layers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if layers.is_empty() {
        return Err("no layers".to_string());
    }

    // Resolve every layer's source PNG (skin-relative, @2x fallback). Keep their
    // RGBA buffers + sizes + per-layer params; skip layers that fail to load.
    let mut resolved: Vec<(image::RgbaImage, u32, u32, &Value)> = Vec::new();
    for l in &layers {
        let source = l.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let exact = l.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
        let origin = stack.get("origin").and_then(|v| v.as_str()).unwrap_or("");
        let (use_src, _name) =
            match resolve_source(skin_path, source, dest_rel, exact, origin, &mut Vec::new()) {
                Some(v) => v,
                None => continue,
            };
        let mut img = match image::open(&use_src) {
            Ok(i) => i.to_rgba8(),
            Err(_) => continue,
        };
        // Per-layer tint pre-pass: when the layer's tint is enabled, run Stage-1
        // (solid blend or hue-shift) on the layer's own pixels BEFORE compositing.
        // Crop/darken are not part of layers — their TintOp fields stay default.
        let tint_enabled = l
            .get("tintEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if tint_enabled {
            // Same key set as a fileTints entry; crop/darken fields
            // are inert here (stage 1 reads only the tint fields).
            // 'replace' is the tint-mode default (mirrors
            // normalizeTint). Note 'normal' is a BLENDMODE, not a
            // tint mode — legacy presets may carry it here; stage
            // 1's fallback arm is replace-equivalent.
            let top = tint_op_from_value(l);
            apply_tint_stage1(&mut img, &top);
        }
        let (w, h) = img.dimensions();
        resolved.push((img, w, h, l));
    }
    if resolved.is_empty() {
        return Err("no resolvable layers".to_string());
    }

    // Canvas size: 'bottom' = lowest layer (resolved[last]); 'max' = max w×h.
    let (cw, ch) = if canvas_mode == "max" {
        let mw = resolved.iter().map(|(_, w, _, _)| *w).max().unwrap_or(1);
        let mh = resolved.iter().map(|(_, _, h, _)| *h).max().unwrap_or(1);
        (mw.max(1), mh.max(1))
    } else {
        let b = resolved.last().unwrap(); // resolved non-empty (checked above)
        (b.1.max(1), b.2.max(1))
    };

    // Accumulator (fully transparent starts). Over-composite layers bottom→top:
    // layers[N-1] (list bottom = lowest) first, layers[0] (list top = highest)
    // last, so layers[0] ends up on top — matching the visual list order.
    let mut acc = image::RgbaImage::new(cw, ch);
    for (limg, lw, lh, l) in resolved.iter().rev() {
        let mode = l
            .get("blendMode")
            .and_then(|v| v.as_str())
            .unwrap_or("normal");
        let opacity = l.get("opacity").and_then(|v| v.as_f64()).unwrap_or(100.0) / 100.0;
        let ox = l
            .get("offsetX")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .round() as i64;
        let oy = l
            .get("offsetY")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .round() as i64;
        let strength = opacity.clamp(0.0, 1.0);
        // For each layer pixel, find the accumulator pixel under it and blend.
        for ly in 0..*lh {
            let ay = oy + ly as i64;
            if ay < 0 || ay >= ch as i64 {
                continue;
            }
            for lx in 0..*lw {
                let ax = ox + lx as i64;
                if ax < 0 || ax >= cw as i64 {
                    continue;
                }
                let lp = limg.get_pixel(lx, ly);
                let la = lp[3] as f64 / 255.0;
                if la == 0.0 {
                    continue;
                }
                let bp = acc.get_pixel_mut(ax as u32, ay as u32);
                // blended RGB per the active mode (B = base, S = layer).
                let (br, bg, bb) = blend_rgb(bp, lp, mode, strength * la);
                // over-composite the blended color onto the base with alpha = strength*la.
                let sa = (strength * la).clamp(0.0, 1.0);
                let ba = bp[3] as f64 / 255.0;
                let out_a = sa + ba * (1.0 - sa);
                if out_a <= 0.0 {
                    continue;
                }
                let or = (br * sa + bp[0] as f64 * ba * (1.0 - sa)) / out_a;
                let og = (bg * sa + bp[1] as f64 * ba * (1.0 - sa)) / out_a;
                let ob = (bb * sa + bp[2] as f64 * ba * (1.0 - sa)) / out_a;
                bp[0] = or.round() as u8;
                bp[1] = og.round() as u8;
                bp[2] = ob.round() as u8;
                bp[3] = (out_a * 255.0).round() as u8;
            }
        }
    }

    Ok(acc)
}

/// Render a layer stack to its composite image — the exact pixels
/// `apply_layers` would write, for the GPUI layer preview (the
/// original's preview composited with canvas2D blend operations,
/// which approximate this math).
pub fn render_layer_stack(skin_path: &str, stack: &Value) -> Result<image::RgbaImage, String> {
    compose_layer_stack(skin_path, stack)
}

fn apply_layers(skin_path: &str, stack: &Value) -> Result<(), String> {
    let acc = compose_layer_stack(skin_path, stack)?;
    let (cw, ch) = acc.dimensions();
    let dest_rel = stack
        .get("destination")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let layers = stack
        .get("layers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    // Destination path (mirrors tint's three-branch resolution). Uses the
    // LOWEST layer (last in the array) for the source filename + in-place output.
    let bottom = layers.last().unwrap(); // layers non-empty (checked above)
    let src_filename = bottom
        .get("source")
        .and_then(|v| v.as_str())
        .map(|s| {
            Path::new(s)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let dest_path = if dest_rel.is_empty() {
        // Empty destination = overwrite the bottom layer's resolved source in place.
        let s0 = bottom.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let e0 = bottom
            .get("exact")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        match resolve_source(skin_path, s0, "", e0, "", &mut Vec::new()) {
            Some((p, _)) => p,
            None => return Err("cannot resolve bottom source for in-place output".to_string()),
        }
    } else {
        let is_dir = dest_rel.ends_with('/') || dest_rel.ends_with('\\');
        let dest_name = if is_dir {
            PathBuf::from(dest_rel)
                .join(&src_filename)
                .to_string_lossy()
                .to_string()
        } else {
            let with_suffix = apply_index_and_suffix(dest_rel, &src_filename);
            if Path::new(&with_suffix).extension().is_some() {
                with_suffix
            } else {
                format!("{}.png", with_suffix)
            }
        };
        PathBuf::from(skin_path)
            .join(dest_name)
            .to_string_lossy()
            .to_string()
    };
    if !is_within(&dest_path, skin_path) {
        return Err("destination outside skin".to_string());
    }
    if let Some(parent) = Path::new(&dest_path).parent() {
        if !parent.exists() {
            let _ = std::fs::create_dir_all(parent);
        }
    }

    write_image_by_ext(&dest_path, &acc, cw, ch)
}

// Blend base pixel B with source pixel S per PS `mode`, return blended RGB in 0..255.
// `t` = blend strength (layer opacity × layer alpha) — the blend is lerped by t.
fn blend_rgb(b: &image::Rgba<u8>, s: &image::Rgba<u8>, mode: &str, t: f64) -> (f64, f64, f64) {
    let f = |c: u8| c as f64;
    // A fully-transparent base carries no color (its RGB is 0,0,0). Feeding that
    // into multiply/darken/hue/… would pull every translucent source pixel toward
    // black. Treat a transparent base as "no backdrop" → the layer shows its own
    // color, same as 'normal'. (normal already ignores base RGB, so this is a
    // no-op for it, but unifies the path for every other mode.)
    if b[3] == 0 {
        return (f(s[0]), f(s[1]), f(s[2]));
    }
    let bf = (f(b[0]), f(b[1]), f(b[2])); // base 0..255
    let n = |v: f64| v / 255.0; // → 0..1
    let bn = (n(bf.0), n(bf.1), n(bf.2));
    let sn = (n(f(s[0])), n(f(s[1])), n(f(s[2])));
    let lerp = |o: f64, bl: f64| o + (bl - o) * t;
    let out255 = |v: f64| v * 255.0;
    let m = match mode {
        "normal" => (f(s[0]), f(s[1]), f(s[2])),
        "multiply" => (
            out255(bn.0 * sn.0),
            out255(bn.1 * sn.1),
            out255(bn.2 * sn.2),
        ),
        "screen" => (
            out255(1.0 - (1.0 - bn.0) * (1.0 - sn.0)),
            out255(1.0 - (1.0 - bn.1) * (1.0 - sn.1)),
            out255(1.0 - (1.0 - bn.2) * (1.0 - sn.2)),
        ),
        "overlay" => {
            let o = |b: f64, s: f64| {
                if b < 0.5 {
                    2.0 * b * s
                } else {
                    1.0 - 2.0 * (1.0 - b) * (1.0 - s)
                }
            };
            (
                out255(o(bn.0, sn.0)),
                out255(o(bn.1, sn.1)),
                out255(o(bn.2, sn.2)),
            )
        }
        "darken" => (
            out255(bn.0.min(sn.0)),
            out255(bn.1.min(sn.1)),
            out255(bn.2.min(sn.2)),
        ),
        "lighten" => (
            out255(bn.0.max(sn.0)),
            out255(bn.1.max(sn.1)),
            out255(bn.2.max(sn.2)),
        ),
        "soft-light" => {
            let sl = |b: f64, s: f64| {
                if s <= 0.5 {
                    2.0 * b * s + b * b * (1.0 - 2.0 * s)
                } else {
                    2.0 * b * (1.0 - s) + b * b * (2.0 * s - 1.0)
                }
            };
            (
                out255(sl(bn.0, sn.0)),
                out255(sl(bn.1, sn.1)),
                out255(sl(bn.2, sn.2)),
            )
        }
        "hard-light" => {
            let hl = |b: f64, s: f64| {
                if s <= 0.5 {
                    2.0 * b * s
                } else {
                    1.0 - 2.0 * (1.0 - b) * (1.0 - s)
                }
            };
            (
                out255(hl(bn.0, sn.0)),
                out255(hl(bn.1, sn.1)),
                out255(hl(bn.2, sn.2)),
            )
        }
        "difference" => (
            out255((bn.0 - sn.0).abs()),
            out255((bn.1 - sn.1).abs()),
            out255((bn.2 - sn.2).abs()),
        ),
        "exclusion" => (
            out255(bn.0 + sn.0 - 2.0 * bn.0 * sn.0),
            out255(bn.1 + sn.1 - 2.0 * bn.1 * sn.1),
            out255(bn.2 + sn.2 - 2.0 * bn.2 * sn.2),
        ),
        "hue" | "saturation" | "color" | "luminosity" => {
            let (bh, bs, bl) = rgb_to_hsl(bf.0, bf.1, bf.2);
            let (sh, ss, sl) = rgb_to_hsl(f(s[0]), f(s[1]), f(s[2]));
            let (h, s, l) = match mode {
                "hue" => (sh, bs, bl),
                "saturation" => (bh, ss, bl),
                "color" => (sh, ss, bl),
                _ => (bh, bs, sl), // luminosity
            };
            let (r, g, b) = hsl_to_rgb(h, s, l);
            (r * 255.0, g * 255.0, b * 255.0)
        }
        _ => (f(s[0]), f(s[1]), f(s[2])), // unknown → source-over
    };
    (lerp(bf.0, m.0), lerp(bf.1, m.1), lerp(bf.2, m.2))
}

// Shared source-resolution for copy + tint: validate the dest path, resolve the
// (possibly skin-relative) source to absolute, fall back to the non-@2x variant
// when the @2x source is missing and not exact-match, and compute the final
// source filename to drive destination suffixing. Returns None (after pushing a
// warning) when the op should be skipped — invalid path or missing source.
// `origin` labels the owning preset/group so the emitted warning can be grouped
// by source in the warnings detail dialog.
fn resolve_source(
    skin_path: &str,
    source: &str,
    dest_rel: &str,
    exact: bool,
    origin: &str,
    warnings: &mut Vec<Value>,
) -> Option<(String, String)> {
    let source_name = Path::new(source)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if dest_rel.contains("..") || is_absolute_js(dest_rel) {
        push_warn(
            warnings,
            origin,
            crate::i18n::t("warn.copy_invalid_path", &[("name", &source_name)]),
        );
        return None;
    }
    // Source is stored as a skin-relative path; resolve to absolute.
    let source_abs = if is_absolute_js(source) || Path::new(source).is_absolute() {
        source.to_string()
    } else {
        PathBuf::from(skin_path)
            .join(source)
            .to_string_lossy()
            .to_string()
    };
    // Fallback: if the @2x source is missing and not exact-match, try the non-@2x variant.
    let mut use_src = source_abs.clone();
    if !Path::new(&use_src).exists() && !exact {
        if let Some(alt) = without_2x(Path::new(&use_src)) {
            if alt.exists() {
                use_src = alt.to_string_lossy().to_string();
            }
        }
    }
    let use_src_path = Path::new(&use_src);
    // Existence alone is not enough on Windows (case-insensitive FS): a stored
    // `SOUND\...` still "exists" after the folder became `Sound\...`. Require the
    // on-disk casing to match every segment of the stored path exactly, else
    // treat it as a missing source rather than silently applying a stale path.
    if !use_src_path.exists() || !path_matches_case(use_src_path) {
        push_warn(
            warnings,
            origin,
            crate::i18n::t("warn.copy_source_missing", &[("name", &source_name)]),
        );
        return None;
    }
    // Destination suffix follows the ACTUAL source used (use_src), so a fallback
    // to the non-@2x variant produces a non-@2x output (not an @2x-named file
    // with SD content).
    let use_src_name = Path::new(&use_src)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| source_name.clone());
    Some((use_src, use_src_name))
}

// Push a warning tagged with its owning preset/group (`origin`), so the frontend
// can group warnings by source in the details dialog.
fn push_warn(warnings: &mut Vec<Value>, origin: &str, msg: String) {
    warnings.push(json!({ "origin": origin, "msg": msg }));
}

/// Resolve `var:<kind>:<name>` references in the three color-bearing action
/// lists, in place, dropping any action whose reference can't be resolved.
/// Runs once at the top of apply_one_set so every apply entry point inherits it.
///
/// For ini edits: only `value` is rewritten (kind must be rgb/rgba).
/// For tint/layer: `color` is rewritten AND `mode`/`hueShift`/`satShift`/
/// `lightShift` are copied from the variable (overwriting the existing keys —
/// no new field name, so the tint whitelist never sees a new site). Unresolved
/// refs push a warning and the action is dropped (never write a literal `var:`).
fn resolve_vars(
    skin_path: &str,
    skin_ini: &mut Vec<Value>,
    tints: &mut Vec<Value>,
    layers: &mut Vec<Value>,
    warnings: &mut Vec<Value>,
) {
    let vars = match crate::preset_manager::load_color_vars_map(skin_path) {
        Ok(m) => m,
        Err(_) => return, // no color_vars table / unreadable → leave as-is
    };
    if vars.is_empty() {
        return;
    }

    // ini edit: resolve value (rgb/rgba) in place; drop the edit on miss.
    let mut i = 0;
    while i < skin_ini.len() {
        let val = match skin_ini[i].get("value").and_then(|v| v.as_str()) {
            Some(s) => s.to_string(),
            None => {
                i += 1;
                continue;
            } // non-string value — leave untouched
        };
        let Some((kind, name)) = crate::preset_manager::parse_var_ref(&val) else {
            i += 1;
            continue;
        };
        let origin = skin_ini[i]
            .get("origin")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        match vars.get(&(kind.to_string(), name.to_string())) {
            Some(var) => {
                if let Some(obj) = skin_ini[i].as_object_mut() {
                    obj.insert("value".into(), Value::String(var.value.clone()));
                }
                i += 1;
            }
            None => {
                push_warn(
                    warnings,
                    &origin,
                    crate::i18n::t("warn.var_unresolved", &[("ref", &val)]),
                );
                skin_ini.swap_remove(i); // unordered remove is fine — order is irrelevant
            }
        }
    }

    // tint: resolve color + mode/HSL. Drop on miss.
    let mut i = 0;
    while i < tints.len() {
        let color = match tints[i].get("color").and_then(|v| v.as_str()) {
            Some(s) => s.to_string(),
            None => {
                i += 1;
                continue;
            }
        };
        let Some((kind, name)) = crate::preset_manager::parse_var_ref(&color) else {
            i += 1;
            continue;
        };
        let origin = tints[i]
            .get("origin")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        match vars.get(&(kind.to_string(), name.to_string())) {
            Some(var) => {
                apply_tint_var(&mut tints[i], var);
                i += 1;
            }
            None => {
                push_warn(
                    warnings,
                    &origin,
                    crate::i18n::t("warn.var_unresolved", &[("ref", &color)]),
                );
                tints.swap_remove(i);
            }
        }
    }

    // layer: resolve each layer's tint color + mode/HSL. A layer-stack keeps
    // its frame even if one layer's var is unresolved — only that layer's tint
    // is left as-is (best-effort) and a warning is pushed.
    for stack in layers.iter_mut() {
        // Read origin BEFORE the mutable borrow of "layers" below (borrow checker).
        let origin = stack
            .get("origin")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let Some(layer_arr) = stack.get_mut("layers").and_then(|v| v.as_array_mut()) else {
            continue;
        };
        for l in layer_arr.iter_mut() {
            let color = match l.get("color").and_then(|v| v.as_str()) {
                Some(s) => s.to_string(),
                None => continue,
            };
            let Some((kind, name)) = crate::preset_manager::parse_var_ref(&color) else {
                continue;
            };
            let Some(var) = vars.get(&(kind.to_string(), name.to_string())) else {
                push_warn(
                    warnings,
                    &origin,
                    crate::i18n::t("warn.var_unresolved", &[("ref", &color)]),
                );
                continue;
            };
            apply_tint_var(l, var);
        }
    }
}

/// Overwrite a tint/layer action's color + mode + HSL offsets from a variable.
/// Reuses the EXISTING field names (color/mode/hueShift/satShift/lightShift)
/// so no new whitelist site is introduced.
fn apply_tint_var(action: &mut Value, var: &crate::preset_manager::ColorVar) {
    let Some(obj) = action.as_object_mut() else {
        return;
    };
    obj.insert("color".into(), Value::String(var.value.clone()));
    if let Some(mode) = &var.mode {
        obj.insert("mode".into(), Value::String(mode.clone()));
    }
    if let Some(h) = var.hue_shift {
        obj.insert("hueShift".into(), json!(h));
    }
    if let Some(s) = var.sat_shift {
        obj.insert("satShift".into(), json!(s));
    }
    if let Some(l) = var.light_shift {
        obj.insert("lightShift".into(), json!(l));
    }
}

fn apply_one_set(
    skin_path: &str,
    skin_ini_edits: &[Value],
    file_copies: &[Value],
    file_deletes: &[Value],
    file_tints: &[Value],
    file_layers: &[Value],
) -> Value {
    let mut warnings: Vec<Value> = Vec::new();
    let mut skin_ini_changes = 0i64;
    let mut files_copied = 0i64;
    let mut files_deleted = 0i64;
    let mut files_tinted = 0i64;
    let mut files_layered = 0i64;

    // Resolve `var:<kind>:<name>` references into concrete values before any
    // section runs. The three color-bearing lists become owned Vecs (the param
    // slices are &[Value]); unresolved refs warn + drop here. Rebind to the
    // SAME names so the section code below is unchanged.
    let mut skin_ini_edits: Vec<Value> = skin_ini_edits.to_vec();
    let mut file_tints: Vec<Value> = file_tints.to_vec();
    let mut file_layers: Vec<Value> = file_layers.to_vec();
    resolve_vars(
        skin_path,
        &mut skin_ini_edits,
        &mut file_tints,
        &mut file_layers,
        &mut warnings,
    );

    // skin.ini merge
    if !skin_ini_edits.is_empty() {
        let mut sections = crate::ini_reader::read_skin_ini(skin_path);
        let edits: Vec<crate::ini_reader::IniEdit> = skin_ini_edits
            .iter()
            .filter_map(|e| serde_json::from_value(e.clone()).ok())
            .collect();
        crate::ini_reader::merge_ini_edits(&mut sections, &edits);
        crate::ini_reader::write_skin_ini(skin_path, &sections);
        skin_ini_changes = skin_ini_edits.len() as i64;
    }

    // copies
    for copy in file_copies {
        let origin = copy.get("origin").and_then(|v| v.as_str()).unwrap_or("");
        let source = copy.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let dest_rel = copy
            .get("destination")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let exact = copy.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
        let source_name = Path::new(source)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let (use_src, use_src_name) =
            match resolve_source(skin_path, source, dest_rel, exact, origin, &mut warnings) {
                Some(v) => v,
                None => continue,
            };
        let is_dir_only =
            dest_rel.is_empty() || dest_rel.ends_with('/') || dest_rel.ends_with('\\');
        let dest_path = if is_dir_only {
            PathBuf::from(skin_path).join(dest_rel).join(&use_src_name)
        } else {
            // Append the source's own sequence index, then re-attach @2x + ext
            // (so "mania/sliderb" + sliderb-3 → mania/sliderb-3, and "mania/N#0"
            // + fade-3 → mania/N#0-3).
            PathBuf::from(skin_path).join(apply_index_and_suffix(dest_rel, &use_src_name))
        };
        let dest_str = dest_path.to_string_lossy().to_string();
        if !is_within(&dest_str, skin_path) {
            push_warn(
                &mut warnings,
                origin,
                crate::i18n::t("warn.copy_outside_skin", &[("name", &source_name)]),
            );
            continue;
        }
        if let Some(parent) = dest_path.parent() {
            if !parent.exists() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        if std::fs::copy(&use_src, &dest_path).is_ok() {
            files_copied += 1;
        }
    }

    // deletes
    let mut deleted_paths: std::collections::HashSet<String> = std::collections::HashSet::new();
    for del in file_deletes {
        let origin = del.get("origin").and_then(|v| v.as_str()).unwrap_or("");
        let del_path = del.get("path").and_then(|v| v.as_str()).unwrap_or("");
        if del_path.contains("..") || is_absolute_js(del_path) {
            push_warn(
                &mut warnings,
                origin,
                crate::i18n::t("warn.del_invalid_path", &[("path", del_path)]),
            );
            continue;
        }
        let full = PathBuf::from(skin_path).join(del_path);
        let full_str = full.to_string_lossy().to_string();
        if !is_within(&full_str, skin_path) {
            push_warn(
                &mut warnings,
                origin,
                crate::i18n::t("warn.del_outside_skin", &[("path", del_path)]),
            );
            continue;
        }
        let exact = del.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
        // Fallback: if the @2x target is missing and not exact-match, try the non-@2x variant.
        let mut target = full.clone();
        if !target.exists() && !exact {
            if let Some(alt) = without_2x(&target) {
                if alt.exists() {
                    target = alt;
                }
            }
        }
        // Dedup by resolved physical path (case-insensitive: Windows FS ignores
        // casing, and @2x fallback can collapse two path strings onto one file).
        // Without this, a second entry for an already-deleted file would hit the
        // `else` below and falsely warn "target does not exist".
        let key = target.to_string_lossy().to_lowercase();
        if !deleted_paths.insert(key) {
            continue; // already handled by an earlier delete entry
        }
        // Existence alone is not enough on Windows (case-insensitive FS): a
        // stored `SOUND\...` still "exists" after the folder became `Sound\...`.
        // Require exact casing so a stale path is skipped (warned) rather than
        // silently deleting the renamed file.
        if !target.exists() || !path_matches_case(&target) {
            push_warn(
                &mut warnings,
                origin,
                crate::i18n::t("warn.del_missing", &[("path", del_path)]),
            );
        } else {
            if std::fs::remove_file(&target).is_ok() {
                files_deleted += 1;
            }
        }
    }

    // tints (recolor)
    for tint in &file_tints {
        let origin = tint.get("origin").and_then(|v| v.as_str()).unwrap_or("");
        let source = tint.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let source_name = Path::new(source)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let dest_rel = tint
            .get("destination")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let exact = tint.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
        let (use_src, use_src_name) =
            match resolve_source(skin_path, source, dest_rel, exact, origin, &mut warnings) {
                Some(v) => v,
                None => continue,
            };
        let op = tint_op_from_value(tint);

        let is_dir_only =
            dest_rel.is_empty() || dest_rel.ends_with('/') || dest_rel.ends_with('\\');
        let dest_name = if is_dir_only {
            use_src_name
        } else {
            // Append the source's own sequence index, then re-attach @2x + ext.
            let with_suffix = apply_index_and_suffix(dest_rel, &use_src_name);
            if Path::new(&with_suffix).extension().is_some() {
                with_suffix
            } else {
                // Source had no extension: tint still needs one for image::save.
                let p = PathBuf::from(&with_suffix);
                let base = format!(
                    "{}.png",
                    p.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&with_suffix)
                );
                match p.parent().filter(|pp| !pp.as_os_str().is_empty()) {
                    Some(pp) => pp.join(base).to_string_lossy().to_string(),
                    None => base,
                }
            }
        };
        let dest_path = if dest_rel.is_empty() {
            // Empty destination = overwrite the (actual) SOURCE file in place.
            PathBuf::from(&use_src)
        } else if is_dir_only {
            PathBuf::from(skin_path).join(dest_rel).join(&dest_name)
        } else {
            PathBuf::from(skin_path).join(&dest_name)
        };
        let dest_str = dest_path.to_string_lossy().to_string();
        if !is_within(&dest_str, skin_path) {
            push_warn(
                &mut warnings,
                origin,
                crate::i18n::t("warn.copy_outside_skin", &[("name", &source_name)]),
            );
            continue;
        }
        if let Some(parent) = dest_path.parent() {
            if !parent.exists() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        match apply_tint(&use_src, &dest_str, &op) {
            Ok(()) => files_tinted += 1,
            Err(msg) => push_warn(
                &mut warnings,
                origin,
                crate::i18n::t("warn.tint_failed", &[("name", &source_name), ("msg", &msg)]),
            ),
        }
    }

    // Layer compositing (file_layers): each entry is a layer stack → one output
    // PNG. Delegated to apply_layers (multi-source over-composite).
    for stack in &file_layers {
        let origin = stack.get("origin").and_then(|v| v.as_str()).unwrap_or("");
        match apply_layers(skin_path, stack) {
            Ok(()) => files_layered += 1,
            Err(msg) => {
                let name = stack
                    .get("destination")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                push_warn(
                    &mut warnings,
                    origin,
                    crate::i18n::t("warn.tint_failed", &[("name", &name), ("msg", &msg)]),
                );
            }
        }
    }

    json!({
        "skinIniChanges": skin_ini_changes,
        "filesCopied": files_copied,
        "filesDeleted": files_deleted,
        "filesTinted": files_tinted,
        "filesLayered": files_layered,
        "warnings": warnings,
    })
}

// Resolve the full ancestor group NAME chain (root → the group directly
// containing `preset_id`) by DFS-ing the group forest. Returns names in
// root→leaf order; empty if the preset lives at the root level. Used to label
// apply-warning `origin` for every apply path (apply_preset,
// apply_multiple_presets, collect_units), so a warning always shows the
// preset's complete location in the group tree regardless of how deep or
// through how many plain/table groups it is nested.
fn preset_group_path(cfg: &crate::preset_manager::Config, preset_id: i64) -> Vec<String> {
    use crate::preset_manager::ChildRef;
    let by_id: HashMap<i64, &Group> = cfg.groups.iter().map(|g| (g.id, g)).collect();
    // DFS from each root group; return the first path whose subtree contains preset_id.
    fn walk(
        gid: i64,
        by_id: &HashMap<i64, &Group>,
        preset_id: i64,
        trail: &mut Vec<String>,
    ) -> bool {
        let g = match by_id.get(&gid) {
            Some(g) => g,
            None => return false,
        };
        trail.push(if g.name.is_empty() {
            crate::i18n::t("group.unnamed", &[])
        } else {
            g.name.clone()
        });
        // Does THIS group directly contain the preset?
        if g.children
            .iter()
            .any(|c: &ChildRef| c.kind == "preset" && c.id == preset_id)
        {
            return true;
        }
        // Otherwise recurse into child groups.
        for c in &g.children {
            if c.kind == "group" && walk(c.id, by_id, preset_id, trail) {
                return true;
            }
        }
        trail.pop();
        false
    }
    for c in &cfg.root_children {
        if c.kind == "group" {
            let mut trail = Vec::new();
            if walk(c.id, &by_id, preset_id, &mut trail) {
                return trail;
            }
        }
        // A root-level preset (kind=="preset") is not inside any group → no path.
    }
    Vec::new()
}

pub fn apply_preset(skin_path: &str, preset_id: i64) -> Result<Value, String> {
    let preset = crate::preset_manager::load_preset(skin_path, preset_id)
        .ok_or_else(|| crate::i18n::t("err.preset_not_found", &[("id", &preset_id.to_string())]))?;
    let preset_name = preset
        .get("meta")
        .and_then(|m| m.get("name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            crate::i18n::t("preset.fallback_name", &[("id", &preset_id.to_string())])
        });
    // Prefix the preset name with its enclosing plain-group path (root → leaf),
    // so a warning's origin locates the preset within the group tree.
    let mut path = preset_group_path(&crate::preset_manager::load_config(skin_path), preset_id);
    path.push(preset_name);
    let origin = path.join(" / ");
    let actions = preset.get("actions").cloned().unwrap_or_else(|| json!({}));
    // Stamp the preset name onto each action so emitted warnings carry `origin`.
    let tag = |key: &str| -> Vec<Value> {
        actions
            .get(key)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .cloned()
                    .map(|mut a| {
                        if let Some(o) = a.as_object_mut() {
                            o.insert("origin".to_string(), Value::String(origin.clone()));
                        }
                        a
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let skin_ini = tag("skinIni");
    let copies = tag("fileCopies");
    let deletes = tag("fileDeletes");
    let tints = tag("fileTints");
    let layers = tag("fileLayers");
    Ok(apply_one_set(
        skin_path, &skin_ini, &copies, &deletes, &tints, &layers,
    ))
}

pub fn apply_multiple_presets(skin_path: &str, preset_ids: &[i64]) -> Value {
    let mut all_ini: Vec<Value> = Vec::new();
    let mut all_copies: Vec<Value> = Vec::new();
    let mut all_deletes: Vec<Value> = Vec::new();
    let mut all_tints: Vec<Value> = Vec::new();
    let mut all_layers: Vec<Value> = Vec::new();
    let mut warnings: Vec<Value> = Vec::new();
    // Load config once to resolve each preset's enclosing plain-group path.
    let cfg = crate::preset_manager::load_config(skin_path);

    for id in preset_ids {
        match crate::preset_manager::load_preset(skin_path, *id) {
            Some(preset) => {
                // Origin = enclosing plain-group path (root → leaf) + preset name,
                // so a warning locates the preset within the group tree.
                let preset_name = preset
                    .get("meta")
                    .and_then(|m| m.get("name"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        crate::i18n::t("preset.fallback_name", &[("id", &id.to_string())])
                    });
                let mut path = preset_group_path(&cfg, *id);
                path.push(preset_name);
                let origin = path.join(" / ");
                let actions = preset.get("actions").cloned().unwrap_or_else(|| json!({}));
                // Helper: clone each action and stamp `origin` onto it.
                let tag = |target: &mut Vec<Value>, key: &str| {
                    if let Some(arr) = actions.get(key).and_then(|v| v.as_array()) {
                        for mut a in arr.iter().cloned() {
                            if let Some(o) = a.as_object_mut() {
                                o.insert("origin".to_string(), Value::String(origin.clone()));
                            }
                            target.push(a);
                        }
                    }
                };
                tag(&mut all_copies, "fileCopies");
                tag(&mut all_deletes, "fileDeletes");
                tag(&mut all_tints, "fileTints");
                tag(&mut all_layers, "fileLayers");
                tag(&mut all_ini, "skinIni");
            }
            None => push_warn(
                &mut warnings,
                &id.to_string(),
                crate::i18n::t("err.preset_not_found", &[("id", &id.to_string())]),
            ),
        }
    }

    // Dedup INI edits by section + maniaKeys + key, last-wins (preserve order of last occurrence)
    let mut merged_map: IndexMap<String, Value> = IndexMap::new();
    for edit in &all_ini {
        let section = edit.get("section").and_then(|v| v.as_str()).unwrap_or("");
        let mania_keys = edit
            .get("maniaKeys")
            .map(|v| v.to_string())
            .unwrap_or_default();
        let key = edit.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let k = format!("{}◆{}◆{}", section, mania_keys, key);
        merged_map.insert(k, edit.clone());
    }
    let merged_ini: Vec<Value> = merged_map.values().cloned().collect();

    let mut result = apply_one_set(
        skin_path,
        &merged_ini,
        &all_copies,
        &all_deletes,
        &all_tints,
        &all_layers,
    );
    // prepend load warnings (already Vec<Value>)
    if let Some(obj) = result.as_object_mut() {
        if let Some(w) = obj.get_mut("warnings").and_then(|v| v.as_array_mut()) {
            warnings.append(w);
            obj.insert("warnings".to_string(), Value::Array(warnings));
        }
    }
    result
}

/// Apply a table group's OWN actions + all its descendant presets' actions.
/// The subtree is applied exactly once (each preset id visited once — the group
/// tree is a tree, not a graph). INI edits are deduped by section+maniaKeys+key.
///
/// `own_actions_only` = true limits the apply to the group node's own actions,
/// skipping the per-row subtree recursion. Used by edit-mode apply, where the
/// user applies the selected checkbox GROUP itself (its direct actions) — not
/// every preset selected within it. Use-mode passes false (apply the subtree,
/// mirroring collectApplyUnits + tableRowSelection).
pub fn apply_group(
    skin_path: &str,
    group_id: i64,
    _preset_ids: Option<&[i64]>,
    own_actions_only: bool,
) -> Result<Value, String> {
    let cfg = crate::preset_manager::load_config(skin_path);
    let g = cfg
        .groups
        .iter()
        .find(|g| g.id == group_id)
        .ok_or_else(|| crate::i18n::t("err.group_not_found", &[("id", &group_id.to_string())]))?;

    let mut all_ini: Vec<Value> = Vec::new();
    let mut all_copies: Vec<Value> = Vec::new();
    let mut all_deletes: Vec<Value> = Vec::new();
    let mut all_tints: Vec<Value> = Vec::new();
    let mut all_layers: Vec<Value> = Vec::new();
    let mut warnings: Vec<Value> = Vec::new();

    // Clone each action from `a[key]` and stamp `origin` (owning preset/group
    // name) onto it so warnings can be grouped by source.
    let push_actions = |target: &mut Vec<Value>, a: &Value, key: &str, origin: &str| {
        if let Some(arr) = a.get(key).and_then(|v| v.as_array()) {
            for mut act in arr.iter().cloned() {
                if let Some(o) = act.as_object_mut() {
                    o.insert("origin".to_string(), Value::String(origin.to_string()));
                }
                target.push(act);
            }
        }
    };

    // Edit-mode apply: the user applies the selected checkbox GROUP node itself,
    // so only its direct actions count — NOT the presets selected in its rows.
    // Skip the subtree recursion entirely and apply just the group's own actions.
    if own_actions_only {
        let group_origin = if g.name.is_empty() {
            crate::i18n::t("group.unnamed", &[])
        } else {
            g.name.clone()
        };
        let mut ini: Vec<Value> = Vec::new();
        let mut copies: Vec<Value> = Vec::new();
        let mut deletes: Vec<Value> = Vec::new();
        let mut tints: Vec<Value> = Vec::new();
        let mut layers: Vec<Value> = Vec::new();
        if let Some(ga) = &g.actions {
            push_actions(&mut ini, ga, "skinIni", &group_origin);
            push_actions(&mut copies, ga, "fileCopies", &group_origin);
            push_actions(&mut deletes, ga, "fileDeletes", &group_origin);
            push_actions(&mut tints, ga, "fileTints", &group_origin);
            push_actions(&mut layers, ga, "fileLayers", &group_origin);
        }
        let mut merged_map: IndexMap<String, Value> = IndexMap::new();
        for edit in &ini {
            let section = edit.get("section").and_then(|v| v.as_str()).unwrap_or("");
            let mania_keys = edit
                .get("maniaKeys")
                .map(|v| v.to_string())
                .unwrap_or_default();
            let key = edit.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let k = format!("{}◆{}◆{}", section, mania_keys, key);
            merged_map.insert(k, edit.clone());
        }
        let merged_ini: Vec<Value> = merged_map.values().cloned().collect();
        return Ok(apply_one_set(
            skin_path,
            &merged_ini,
            &copies,
            &deletes,
            &tints,
            &layers,
        ));
    }

    // Recursively collect apply units for this checkbox (table) group, mirroring
    // the frontend collectTableRows + the user's apply semantics:
    //   - the group itself applies its own actions (counts as 1 unit);
    //   - each visible row's selected item: a preset → apply that preset;
    //     a child table group → recurse into it (its own actions + its rows).
    // A row's selection is read from tableRowSelection[rowKey]; visible rows
    // (including expanded child-table rows) come from collect_table_rows.
    let by_id: HashMap<i64, &Group> = cfg.groups.iter().map(|g| (g.id, g)).collect();
    let mut applied_presets: HashSet<i64> = HashSet::new();
    let mut applied_groups: HashSet<i64> = HashSet::new();

    fn expanded_set(cfg_expanded: &Value, gid: i64) -> HashSet<i64> {
        match cfg_expanded.get(gid.to_string()) {
            Some(Value::Array(arr)) => arr.iter().filter_map(|v| v.as_i64()).collect(),
            Some(Value::Object(o)) => o.values().filter_map(|v| v.as_i64()).collect(),
            _ => HashSet::new(),
        }
    }

    // Returns the flat list of visible rows (rowKey + options) for a table group,
    // splicing in expanded child-table-group rows at depth+1 (mirrors
    // collectTableRows in preset-selector.js).
    fn collect_table_rows(
        group: &Group,
        by_id: &HashMap<i64, &Group>,
        expanded: &Value,
        path_prefix: &str,
    ) -> Vec<(String, Vec<(String, i64)>)> {
        // options: Vec of (kind, id) where kind is "preset" or "group"
        let prefix = if path_prefix.is_empty() {
            format!("{}:", group.id)
        } else {
            path_prefix.to_string()
        };
        let ex = expanded_set(expanded, group.id);
        let mut rows: Vec<(String, Vec<(String, i64)>)> = Vec::new();
        // __direct__ row: direct presets + nested table sub-groups.
        let mut direct_opts: Vec<(String, i64)> = Vec::new();
        for c in &group.children {
            if c.kind == "preset" {
                direct_opts.push(("preset".to_string(), c.id));
            } else if c.kind == "group" {
                if let Some(sg) = by_id.get(&c.id) {
                    if sg.kind == "table" {
                        direct_opts.push(("group".to_string(), sg.id));
                    }
                }
            }
        }
        if !direct_opts.is_empty() {
            rows.push((format!("{}__direct__", prefix), direct_opts));
        }
        // Labeled rows: one per plain (non-table) sub-group.
        for c in &group.children {
            if c.kind != "group" {
                continue;
            }
            let sg = match by_id.get(&c.id) {
                Some(g) => g,
                None => continue,
            };
            if sg.kind == "table" {
                continue;
            }
            let mut sub_opts: Vec<(String, i64)> = Vec::new();
            for sc in &sg.children {
                if sc.kind == "preset" {
                    sub_opts.push(("preset".to_string(), sc.id));
                } else if sc.kind == "group" {
                    if let Some(ssg) = by_id.get(&sc.id) {
                        if ssg.kind == "table" {
                            sub_opts.push(("group".to_string(), ssg.id));
                        }
                    }
                }
            }
            if !sub_opts.is_empty() {
                rows.push((format!("{}{}", prefix, c.id), sub_opts));
            }
        }
        // Splice expanded child-table rows after each row whose options include
        // an expanded child table group.
        let mut out: Vec<(String, Vec<(String, i64)>)> = Vec::new();
        for row in &rows {
            out.push(row.clone());
            for opt in &row.1 {
                if opt.0 == "group" && ex.contains(&opt.1) {
                    if let Some(cg) = by_id.get(&opt.1) {
                        let child_prefix = format!("{}{}:", prefix, opt.1);
                        let child_rows = collect_table_rows(cg, by_id, expanded, &child_prefix);
                        for cr in child_rows {
                            out.push(cr);
                        }
                    }
                }
            }
        }
        out
    }

    // Recursive apply-unit collection. `root_sel` is the TOP-LEVEL group's
    // row-selection map (all nested row keys live here, keyed by full path like
    // "49:50:28"). `path_prefix` is the accumulating path from the root group
    // (e.g. "49:" or "49:50:") so collect_table_rows builds keys that match
    // root_sel.
    fn collect_units(
        gid: i64,
        path_prefix: String,
        by_id: &HashMap<i64, &Group>,
        cfg: &crate::preset_manager::Config,
        expanded: &Value,
        root_sel: &Value,
        applied_presets: &mut HashSet<i64>,
        applied_groups: &mut HashSet<i64>,
        ini: &mut Vec<Value>,
        copies: &mut Vec<Value>,
        deletes: &mut Vec<Value>,
        tints: &mut Vec<Value>,
        layers: &mut Vec<Value>,
        warnings: &mut Vec<Value>,
        push_actions: &impl Fn(&mut Vec<Value>, &Value, &str, &str),
    ) {
        let g = match by_id.get(&gid) {
            Some(g) => g,
            None => return,
        };
        if !applied_groups.insert(gid) {
            return;
        } // guard against cycles
          // Resolve path_prefix (colon-separated ancestor group ids, root → current
          // group inclusive) into a "A / B / C" name chain for the origin label.
        let ancestor_names: Vec<String> = path_prefix
            .split(':')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<i64>().ok())
            .filter_map(|id| by_id.get(&id))
            .map(|grp| {
                if grp.name.is_empty() {
                    crate::i18n::t("group.unnamed", &[])
                } else {
                    grp.name.clone()
                }
            })
            .collect();
        let join_path = |mut names: Vec<String>| {
            if names.is_empty() {
                crate::i18n::t("group.unnamed", &[])
            } else {
                names.dedup_by(|a, b| a == b);
                names.join(" / ")
            }
        };
        // Group's own actions — origin is the full group path (root → this group).
        let group_origin = join_path(ancestor_names.clone());
        if let Some(ga) = &g.actions {
            push_actions(ini, ga, "skinIni", &group_origin);
            push_actions(copies, ga, "fileCopies", &group_origin);
            push_actions(deletes, ga, "fileDeletes", &group_origin);
            push_actions(tints, ga, "fileTints", &group_origin);
            push_actions(layers, ga, "fileLayers", &group_origin);
        }
        let rows = collect_table_rows(g, by_id, expanded, &path_prefix);
        for (row_key, _opts) in &rows {
            let chosen = root_sel.get(row_key);
            match chosen {
                Some(Value::Number(n)) => {
                    if let Some(id) = n.as_i64() {
                        if applied_presets.insert(id) {
                            match cfg
                                .presets
                                .iter()
                                .find(|p| p.get("id").and_then(|v| v.as_i64()) == Some(id))
                            {
                                Some(preset) => {
                                    // Descendant preset — origin is the preset's full
                                    // group ancestry (root → the group directly containing
                                    // it, resolved via DFS over the whole tree so EVERY
                                    // enclosing group is included — including plain
                                    // "row" sub-groups and groups outside this table group)
                                    // + the preset name. We DFS the tree by preset id
                                    // rather than parsing row_key, because row_key only
                                    // encodes the table-group-internal id chain and drops
                                    // intermediate plain-group layers.
                                    let preset_name = preset
                                        .get("meta")
                                        .and_then(|m| m.get("name"))
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.is_empty())
                                        .map(|s| s.to_string())
                                        .unwrap_or_else(|| {
                                            crate::i18n::t(
                                                "preset.fallback_name",
                                                &[("id", &id.to_string())],
                                            )
                                        });
                                    let mut path = preset_group_path(cfg, id);
                                    path.push(preset_name);
                                    let preset_origin = join_path(path);
                                    if let Some(a) = preset.get("actions") {
                                        push_actions(ini, a, "skinIni", &preset_origin);
                                        push_actions(copies, a, "fileCopies", &preset_origin);
                                        push_actions(deletes, a, "fileDeletes", &preset_origin);
                                        push_actions(tints, a, "fileTints", &preset_origin);
                                        push_actions(layers, a, "fileLayers", &preset_origin);
                                    }
                                }
                                None => push_warn(
                                    warnings,
                                    &id.to_string(),
                                    crate::i18n::t(
                                        "err.preset_not_found",
                                        &[("id", &id.to_string())],
                                    ),
                                ),
                            }
                        }
                    }
                }
                Some(Value::String(s)) if s.starts_with("group:") => {
                    if let Ok(child_gid) = s[6..].parse::<i64>() {
                        let child_prefix = format!("{}{}:", path_prefix, child_gid);
                        collect_units(
                            child_gid,
                            child_prefix,
                            by_id,
                            cfg,
                            expanded,
                            root_sel,
                            applied_presets,
                            applied_groups,
                            ini,
                            copies,
                            deletes,
                            tints,
                            layers,
                            warnings,
                            push_actions,
                        );
                    }
                }
                _ => {}
            }
        }
    }

    // The root group's selection map holds ALL nested row keys (keyed by full
    // path like "49:50:28"). Pass it as root_sel so collect_units can recurse
    // with the correct path prefix and still look up nested selections.
    let root_sel = cfg
        .table_row_selection
        .get(group_id.to_string())
        .unwrap_or(&Value::Null);
    let root_prefix = format!("{}:", group_id);
    collect_units(
        group_id,
        root_prefix,
        &by_id,
        &cfg,
        &cfg.table_expanded_children,
        root_sel,
        &mut applied_presets,
        &mut applied_groups,
        &mut all_ini,
        &mut all_copies,
        &mut all_deletes,
        &mut all_tints,
        &mut all_layers,
        &mut warnings,
        &push_actions,
    );

    // Dedup INI edits (same as apply_multiple_presets).
    let mut merged_map: IndexMap<String, Value> = IndexMap::new();
    for edit in &all_ini {
        let section = edit.get("section").and_then(|v| v.as_str()).unwrap_or("");
        let mania_keys = edit
            .get("maniaKeys")
            .map(|v| v.to_string())
            .unwrap_or_default();
        let key = edit.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let k = format!("{}◆{}◆{}", section, mania_keys, key);
        merged_map.insert(k, edit.clone());
    }
    let merged_ini: Vec<Value> = merged_map.values().cloned().collect();

    let mut result = apply_one_set(
        skin_path,
        &merged_ini,
        &all_copies,
        &all_deletes,
        &all_tints,
        &all_layers,
    );
    if let Some(obj) = result.as_object_mut() {
        if let Some(w) = obj.get_mut("warnings").and_then(|v| v.as_array_mut()) {
            warnings.append(w);
            obj.insert("warnings".to_string(), Value::Array(warnings));
        }
    }
    Ok(result)
}

#[cfg(test)]
mod seq_tests {
    use super::{apply_seq_index, apply_source_suffix, parse_seq_index};

    #[test]
    fn parse_hyphen_style() {
        assert_eq!(parse_seq_index("sliderb-0.png"), Some(("-", 0)));
        assert_eq!(parse_seq_index("sliderb-9@2x.png"), Some(("-", 9)));
        assert_eq!(parse_seq_index("hitcircle-3.png"), Some(("-", 3)));
        assert_eq!(parse_seq_index("followpoint-2.png"), Some(("-", 2)));
    }

    #[test]
    fn parse_no_hyphen_allowlist_only() {
        assert_eq!(parse_seq_index("sliderb0.png"), Some(("", 0)));
        assert_eq!(parse_seq_index("pippidonidle5.png"), Some(("", 5)));
        assert_eq!(parse_seq_index("pippidonkiai12@2x.png"), Some(("", 12)));
        // Not in allowlist → not a frame.
        assert_eq!(parse_seq_index("menu0.png"), None);
        assert_eq!(parse_seq_index("hitcircle0.png"), None);
        assert_eq!(parse_seq_index("cursor.png"), None);
    }

    #[test]
    fn apply_appends_when_missing() {
        // Hyphen style: bare stem → source index appended.
        assert_eq!(
            apply_seq_index("mania/sliderb", "sliderb-3.png"),
            "mania/sliderb-3"
        );
        // No-hyphen style.
        assert_eq!(
            apply_seq_index("mania/sliderb", "sliderb7.png"),
            "mania/sliderb7"
        );
        // A dest that already ends in a digit is treated as a USER suffix, not a
        // frame index — the source's own index is STILL appended, so every group
        // member gets a distinct file (the whole-group-collapses bug).
        assert_eq!(
            apply_seq_index("mania/sliderb-5", "sliderb-3.png"),
            "mania/sliderb-5-3"
        );
        assert_eq!(
            apply_seq_index("mania/sliderb5", "sliderb7.png"),
            "mania/sliderb57"
        );
    }

    #[test]
    fn group_dest_with_hash_suffix_gets_distinct_per_member() {
        // The actual reported case: dest "Add-ons/.../N#0" (user "#0" suffix) +
        // sources fade-0..fade-25 → each member must get its OWN index appended,
        // not all collapse onto "N#0".
        let dest = "Add-ons/MNA/Note/4K/animation/N#0";
        let d0 = apply_seq_index(dest, "fade-0@2x.png");
        let d1 = apply_seq_index(dest, "fade-1@2x.png");
        let d25 = apply_seq_index(dest, "fade-25@2x.png");
        assert_eq!(d0, "Add-ons/MNA/Note/4K/animation/N#0-0");
        assert_eq!(d1, "Add-ons/MNA/Note/4K/animation/N#0-1");
        assert_eq!(d25, "Add-ons/MNA/Note/4K/animation/N#0-25");
        // Critically: all distinct (the bug was all → "N#0").
        let mut set = std::collections::HashSet::new();
        for i in 0..26 {
            set.insert(apply_seq_index(dest, &format!("fade-{i}@2x.png")));
        }
        assert_eq!(set.len(), 26);
    }

    #[test]
    fn full_dest_path_for_hash_suffix_group_is_distinct() {
        // End-to-end (apply_seq_index + apply_source_suffix): the FULL destination
        // each member resolves to must be distinct. The old bug produced the SAME
        // "N#0@2x.png" for all members because apply_seq_index returned the dest
        // unchanged (the "#0" digit fooled the "already indexed" skip).
        let dest = "Add-ons/MNA/Note/4K/animation/N#0";
        let norm =
            |src: &str| apply_source_suffix(&apply_seq_index(dest, src), src).replace('\\', "/");
        assert_eq!(
            norm("fade-0@2x.png"),
            "Add-ons/MNA/Note/4K/animation/N#0-0@2x.png"
        );
        assert_eq!(
            norm("fade-1@2x.png"),
            "Add-ons/MNA/Note/4K/animation/N#0-1@2x.png"
        );
        assert_eq!(
            norm("fade-25@2x.png"),
            "Add-ons/MNA/Note/4K/animation/N#0-25@2x.png"
        );
        let mut set = std::collections::HashSet::new();
        for i in 0..26 {
            set.insert(norm(&format!("fade-{i}@2x.png")));
        }
        assert_eq!(set.len(), 26);
    }

    #[test]
    fn hyphen_at2x_group_members_get_distinct_dests() {
        // Reproduce the reported "whole -N @2x group copies to one file" case.
        // Three members share the bare stem "mania/sliderb"; each source should
        // produce a DISTINCT destination after index re-attachment + suffix.
        let stem = "mania/sliderb";
        let d0 = apply_source_suffix(
            &apply_seq_index(stem, "sliderb-0@2x.png"),
            "sliderb-0@2x.png",
        );
        let d1 = apply_source_suffix(
            &apply_seq_index(stem, "sliderb-1@2x.png"),
            "sliderb-1@2x.png",
        );
        let d2 = apply_source_suffix(
            &apply_seq_index(stem, "sliderb-2@2x.png"),
            "sliderb-2@2x.png",
        );
        assert_ne!(d0, d1);
        assert_ne!(d1, d2);
        assert_ne!(d0, d2);
        // Separator is platform-dependent (PathBuf on Windows); normalize for the check.
        assert_eq!(d0.replace('\\', "/"), "mania/sliderb-0@2x.png");
        assert_eq!(d1.replace('\\', "/"), "mania/sliderb-1@2x.png");
        assert_eq!(d2.replace('\\', "/"), "mania/sliderb-2@2x.png");
    }

    #[test]
    fn apply_skips_directory_and_nonframe() {
        // Directory dest → unchanged (can't unify a column across a folder).
        assert_eq!(apply_seq_index("mania/sub/", "sliderb-3.png"), "mania/sub/");
        assert_eq!(apply_seq_index("", "sliderb-3.png"), "");
        // Source not a frame → leave dest as typed.
        assert_eq!(
            apply_seq_index("mania/cursor", "cursor.png"),
            "mania/cursor"
        );
    }
}

#[cfg(test)]
mod color_tests {
    use super::parse_color;

    #[test]
    fn full_tuple_passes_through() {
        // The only path real data takes (ColorPicker always emits r,g,b,a).
        assert_eq!(parse_color("200,100,50,128"), (200, 100, 50, 128));
        assert_eq!(parse_color("0,0,0,0"), (0, 0, 0, 0));
        assert_eq!(parse_color("255,255,255,255"), (255, 255, 255, 255));
    }

    #[test]
    fn missing_alpha_defaults_opaque() {
        assert_eq!(parse_color("200,100,50"), (200, 100, 50, 255));
    }

    #[test]
    fn missing_rgb_defaults_zero() {
        // Mirrors the renderer (p[0] || 0). Drift here = preview/apply mismatch
        // on partial input, even though real data never produces it.
        assert_eq!(parse_color("200,100"), (200, 100, 0, 255));
        assert_eq!(parse_color("200"), (200, 0, 0, 255));
        assert_eq!(parse_color(""), (0, 0, 0, 255));
    }

    #[test]
    fn out_of_range_clamps_not_wraps() {
        // `as u8` would wrap 300→44; clamp to 255 to match the renderer.
        assert_eq!(parse_color("300,0,0,255"), (255, 0, 0, 255));
        assert_eq!(parse_color("-50,0,0,255"), (0, 0, 0, 255));
        // Fractional rounds before clamp.
        assert_eq!(parse_color("200.7,0,0,255"), (201, 0, 0, 255));
    }
}

// Golden fixture test for the tint blend math. The 16 PS blend modes are
// ALGORITHM duplicated across the JS preview (tintCanvas in tint-pipeline.js)
// and the Rust apply (apply_tint_stage1 above); they can't share code (canvas
// vs disk). Rather than keep a browser-based paired test (Playwright was
// rejected as too heavy for this project's zero-frontend-deps style), we pin
// apply_tint_stage1 to a committed golden of representative inputs → outputs.
//
// The golden was generated from a state where Rust and JS were PROVEN
// algebraically equivalent (both mix 0..255 pixel × color with identical
// branch conditions — verified by reading both function bodies). So:
//   - This test catches Rust blend regressions directly (red on change).
//   - It indirectly guards JS: the golden's `expected` values are the agreed
//     output; if you change tintCanvas you must re-confirm it still produces
//     these exact values (a manual cross-check, documented here).
// Regenerate the golden after an INTENTIONAL Rust blend change:
//   cargo test --manifest-path src-tauri/Cargo.toml blend_drift_tests::regenerate_golden -- --ignored
// then re-verify tint-pipeline.js tintCanvas still matches by hand.
// Tolerance is ±1/channel for the rare f64↔JS-Number rounding at HSL boundaries.
#[cfg(test)]
mod blend_drift_tests {
    use super::{apply_tint_stage1, TintOp};

    // Embed the golden at compile time so the check test is hermetic.
    const GOLDEN: &str = include_str!("../tests/fixtures/tint-blend-golden.json");

    fn default_op() -> TintOp {
        TintOp {
            tint_enabled: true,
            color: String::new(),
            mode: String::new(),
            crop_enabled: false,
            crop_a: 0.0,
            crop_b: 0.0,
            crop_c: 32768.0,
            crop_d: 0.0,
            crop_tile: false,
            crop_tile_dir: String::new(),
            darken_enabled: false,
            darken_d: 0.0,
            darken_opacity: 0.0,
            hue_shift: 0.0,
            sat_shift: 0.0,
            light_shift: 0.0,
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        mode: String,
        pixel: [u8; 4],
        color: String,
        hue_shift: f64,
        sat_shift: f64,
        light_shift: f64,
        expected: [u8; 3],
    }

    // The canonical case matrix. Defined once here; the golden is its output.
    // Pixels deliberately hit branch boundaries: 0/127/128/255 (overlay split),
    // near-0.5 color (soft/hard-light split), white/black/mid-gray, saturated
    // primaries, low alpha. Colors span opaque/half/zero strength.
    fn build_cases() -> Vec<Case> {
        const MODES: &[&str] = &[
            "replace",
            "multiply",
            "screen",
            "overlay",
            "darken",
            "lighten",
            "soft-light",
            "hard-light",
            "difference",
            "exclusion",
            "hue",
            "saturation",
            "color",
            "luminosity",
        ];
        const PIXELS: &[[u8; 4]] = &[
            [255, 255, 255, 255],
            [0, 0, 0, 255],
            [128, 128, 128, 255],
            [127, 127, 127, 255],
            [200, 100, 50, 255],
            [50, 200, 100, 255],
            [255, 0, 0, 255],
            [10, 20, 30, 255],
            [200, 100, 50, 128],
            [240, 240, 240, 1],
        ];
        const COLORS: &[&str] = &[
            "255,0,0,255",
            "0,0,255,255",
            "127,127,127,255",
            "128,128,128,255",
            "255,0,0,128",
            "255,0,0,0",
        ];
        const HUE_SHIFTS: &[(f64, f64, f64)] = &[
            (180.0, 0.0, 0.0),
            (-90.0, 0.0, 0.0),
            (0.0, 50.0, 0.0),
            (0.0, 0.0, 30.0),
            (120.0, -30.0, 20.0),
        ];
        let mut out = Vec::new();
        for &mode in MODES {
            for &pixel in PIXELS {
                for &color in COLORS {
                    out.push(Case {
                        mode: mode.to_string(),
                        pixel,
                        color: color.to_string(),
                        hue_shift: 0.0,
                        sat_shift: 0.0,
                        light_shift: 0.0,
                        expected: [0, 0, 0],
                    });
                }
            }
        }
        // hue-shift is parameterized by offsets; color is unused by the math.
        for &(h, s, l) in HUE_SHIFTS {
            for &pixel in PIXELS {
                out.push(Case {
                    mode: "hue-shift".to_string(),
                    pixel,
                    color: "255,0,0,255".to_string(),
                    hue_shift: h,
                    sat_shift: s,
                    light_shift: l,
                    expected: [0, 0, 0],
                });
            }
        }
        out
    }

    // Run each case through apply_tint_stage1 and stamp the output pixel.
    fn compute_expected(cases: &mut [Case]) {
        for c in cases.iter_mut() {
            let mut img = image::RgbaImage::new(1, 1);
            img.put_pixel(0, 0, image::Rgba(c.pixel));
            let mut op = default_op();
            op.color = c.color.clone();
            op.mode = c.mode.clone();
            op.hue_shift = c.hue_shift;
            op.sat_shift = c.sat_shift;
            op.light_shift = c.light_shift;
            apply_tint_stage1(&mut img, &op);
            let px = img.get_pixel(0, 0);
            c.expected = [px[0], px[1], px[2]];
        }
    }

    #[test]
    fn matches_golden() {
        let mut cases: Vec<Case> =
            serde_json::from_str(GOLDEN).expect("golden fixture must be valid JSON");
        assert!(!cases.is_empty(), "golden fixture is empty — regenerate it");
        // Recompute and compare every case against the committed expected.
        let committed: Vec<[u8; 3]> = cases.iter().map(|c| c.expected).collect();
        compute_expected(&mut cases);
        let mut mismatches = 0;
        for (i, (c, exp)) in cases.iter().zip(&committed).enumerate() {
            let diff = [
                (c.expected[0] as i32 - exp[0] as i32).abs(),
                (c.expected[1] as i32 - exp[1] as i32).abs(),
                (c.expected[2] as i32 - exp[2] as i32).abs(),
            ];
            if diff.iter().any(|&d| d > 1) {
                mismatches += 1;
                if mismatches <= 10 {
                    eprintln!(
                        "mismatch case {i} {} pixel={:?} color={}: committed={:?} now={:?}",
                        c.mode, c.pixel, c.color, exp, c.expected
                    );
                }
            }
        }
        assert_eq!(
            mismatches, 0,
            "{} blend cases drifted from golden",
            mismatches
        );
    }

    // Regenerate the golden. Ignored by default so `cargo test` doesn't rewrite
    // files. Run explicitly after an intentional blend-math change:
    //   cargo test --manifest-path src-tauri/Cargo.toml blend_drift_tests::regenerate_golden -- --ignored
    #[test]
    #[ignore]
    fn regenerate_golden() {
        let mut cases = build_cases();
        compute_expected(&mut cases);
        // One case per line (compact JSON via serde) — diff-friendly.
        let mut out = String::from("[\n");
        for (i, c) in cases.iter().enumerate() {
            out.push_str("  ");
            out.push_str(&serde_json::to_string(c).unwrap());
            out.push_str(if i + 1 < cases.len() { ",\n" } else { "\n" });
        }
        out.push_str("]\n");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tint-blend-golden.json");
        std::fs::write(&path, out).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        eprintln!("regenerated {} cases → {}", cases.len(), path.display());
    }
}

// resolve_vars rewrites `var:<kind>:<name>` references into concrete values
// before apply. These tests cover the three branches (ini/tint/layer), the
// "drop unresolved + warn" contract, tint pulling mode+HSL, and the no-table /
// empty-table no-op. They build a real fresh DB so the resolver reads through
// load_color_vars_map exactly as apply_one_set does.
#[cfg(test)]
mod resolve_vars_tests {
    use super::resolve_vars;
    use crate::preset_manager::{fresh_test_skin, upsert_color_var, ColorVar};
    use serde_json::json;

    fn rgb_var(sp: &str, name: &str, value: &str) {
        upsert_color_var(
            sp,
            &ColorVar {
                id: 0,
                kind: "rgb".into(),
                name: name.into(),
                value: value.into(),
                mode: None,
                hue_shift: None,
                sat_shift: None,
                light_shift: None,
            },
        )
        .unwrap();
    }

    fn tint_var(sp: &str, name: &str, value: &str, mode: &str, h: f64, s: f64, l: f64) {
        upsert_color_var(
            sp,
            &ColorVar {
                id: 0,
                kind: "tint".into(),
                name: name.into(),
                value: value.into(),
                mode: Some(mode.into()),
                hue_shift: Some(h),
                sat_shift: Some(s),
                light_shift: Some(l),
            },
        )
        .unwrap();
    }

    #[test]
    fn resolves_ini_tint_and_layer_refs() {
        let (_dir, sp) = fresh_test_skin();
        let sp = sp.as_str();
        rgb_var(sp, "brand", "10,20,30");
        tint_var(sp, "warm", "200,100,50,255", "multiply", 12.0, -8.0, 5.0);

        let mut ini = vec![json!({ "value": "var:rgb:brand" })];
        let mut tints = vec![json!({
            "color": "var:tint:warm", "mode": "replace", "hueShift": 0, "satShift": 0, "lightShift": 0
        })];
        let mut layers = vec![json!({
            "origin": "cursor.png",
            "layers": [ { "color": "var:tint:warm", "mode": "screen" } ]
        })];
        let mut warns = Vec::new();
        resolve_vars(sp, &mut ini, &mut tints, &mut layers, &mut warns);

        assert_eq!(ini[0]["value"], "10,20,30", "ini ref → concrete value");
        assert!(warns.is_empty(), "no warnings for resolved refs");
        // tint ref overwrites the EXISTING keys (color/mode/hueShift/satShift/lightShift)
        assert_eq!(tints[0]["color"], "200,100,50,255");
        assert_eq!(tints[0]["mode"], "multiply");
        assert_eq!(tints[0]["hueShift"], 12.0);
        assert_eq!(tints[0]["satShift"], -8.0);
        assert_eq!(tints[0]["lightShift"], 5.0);
        // layer: same overwrite on the inner layer object; stack frame preserved.
        assert_eq!(layers[0]["layers"][0]["color"], "200,100,50,255");
        assert_eq!(layers[0]["layers"][0]["mode"], "multiply");
        assert_eq!(layers[0]["layers"][0]["hueShift"], 12.0);
    }

    #[test]
    fn unresolved_ref_drops_and_warns() {
        let (_dir, sp) = fresh_test_skin();
        let sp = sp.as_str();
        // Define ONE unrelated var so the resolver's map is non-empty (an empty
        // map short-circuits the whole resolver — see no_table_or_empty_is_noop).
        // The refs below target names that DON'T exist → they're unresolved.
        rgb_var(sp, "exists", "9,9,9");

        let mut ini = vec![
            json!({ "value": "var:rgb:missing", "origin": "ComboColour" }),
            json!({ "value": "1,2,3" }), // literal, untouched
        ];
        let mut tints = vec![json!({ "color": "var:tint:ghost", "origin": "cursor.png" })];
        // A layer stack with TWO layers: first unresolved, second literal.
        // The unresolved layer's tint is left as-is + warned; the stack stays.
        let mut layers = vec![json!({
            "origin": "hitcircle.png",
            "layers": [
                { "color": "var:tint:ghost" },
                { "color": "5,6,7,255" }
            ]
        })];
        let mut warns = Vec::new();
        resolve_vars(sp, &mut ini, &mut tints, &mut layers, &mut warns);

        // ini: unresolved entry dropped; literal kept.
        assert_eq!(ini.len(), 1);
        assert_eq!(ini[0]["value"], "1,2,3");
        // tint: unresolved → whole action dropped.
        assert!(tints.is_empty());
        // layer: stack survives with both layers; the unresolved one's color
        // stays as the raw ref string (best-effort), the literal is intact.
        assert_eq!(layers.len(), 1, "layer stack not dropped on per-layer miss");
        assert_eq!(layers[0]["layers"].as_array().unwrap().len(), 2);

        // 3 warnings total: 1 ini + 1 tint + 1 layer. Each carries the origin
        // and a localized message that includes the raw ref.
        assert_eq!(warns.len(), 3, "one warning per unresolved ref");
        let ini_w = warns.iter().find(|w| w["origin"] == "ComboColour").unwrap();
        assert!(ini_w["msg"].as_str().unwrap().contains("var:rgb:missing"));
        let layer_w = warns
            .iter()
            .find(|w| w["origin"] == "hitcircle.png")
            .unwrap();
        assert!(layer_w["msg"].as_str().unwrap().contains("var:tint:ghost"));
    }

    #[test]
    fn no_table_or_empty_is_noop() {
        // fresh_test_skin builds a DB with the color_vars table but zero rows.
        let (_dir, sp) = fresh_test_skin();
        let sp = sp.as_str();
        let mut ini = vec![json!({ "value": "var:rgb:x" })];
        let mut tints = vec![json!({ "color": "var:tint:y" })];
        let mut layers = vec![json!({ "layers": [ { "color": "var:tint:y" } ] })];
        let mut warns = Vec::new();
        resolve_vars(sp, &mut ini, &mut tints, &mut layers, &mut warns);
        // Empty vars map → resolver returns early: nothing dropped, no warnings.
        assert_eq!(ini.len(), 1);
        assert!(!tints.is_empty());
        assert!(warns.is_empty());
    }
}

#[cfg(test)]
mod preview_pipeline_tests {
    //! Phase-3 (tint/layer editor) preview plumbing: the in-memory
    //! pipeline must be the apply pipeline, not an approximation.
    use super::*;
    use serde_json::json;

    fn blank_op() -> TintOp {
        TintOp {
            tint_enabled: false,
            color: "255,255,255,255".into(),
            mode: "replace".into(),
            crop_enabled: false,
            crop_a: 0.0,
            crop_b: 0.0,
            crop_c: 32768.0,
            crop_d: 0.0,
            crop_tile: false,
            crop_tile_dir: "down".into(),
            darken_enabled: false,
            darken_d: 0.0,
            darken_opacity: 0.0,
            hue_shift: 0.0,
            sat_shift: 0.0,
            light_shift: 0.0,
        }
    }

    #[test]
    fn tint_op_from_value_defaults_and_fields() {
        // Compact storage: only the fields a save wrote.
        let op = tint_op_from_value(&json!({"source": "a.png"}));
        assert!(!op.tint_enabled && !op.crop_enabled);
        assert_eq!(op.color, "255,255,255,255");
        assert_eq!(op.mode, "replace");
        assert_eq!(op.crop_c, 32768.0);
        let op = tint_op_from_value(&json!({
            "tintEnabled": true, "mode": "hue-shift", "color": "1,2,3,4",
            "hueShift": -30, "cropEnabled": true, "cropA": 5, "cropC": 900
        }));
        assert!(op.tint_enabled && op.crop_enabled);
        assert_eq!(op.hue_shift, -30.0);
        assert_eq!(op.crop_a, 5.0);
        assert_eq!(op.crop_c, 900.0);
    }

    #[test]
    fn process_tint_image_crop_geometry() {
        // 2x4 source, distinct rows. Crop: tail 1, blank 1, out 6,
        // no stretch range (whole body stretches): body rows are
        // source rows 1..4 mapped over output rows 2..6.
        let mut img = image::RgbaImage::new(2, 4);
        for y in 0..4 {
            for x in 0..2 {
                img.put_pixel(x, y, image::Rgba([10 * (y as u8 + 1), 0, 0, 255]));
            }
        }
        let mut op = blank_op();
        op.crop_enabled = true;
        op.crop_a = 1.0;
        op.crop_b = 1.0;
        op.crop_c = 6.0;
        let out = process_tint_image(img, &op);
        assert_eq!(out.dimensions(), (2, 6));
        assert_eq!(out.get_pixel(0, 0)[3], 0, "blank row is transparent");
        assert_eq!(out.get_pixel(0, 1)[0], 10, "tail row 1:1 from source row 0");
        // Stretch rows: sy = tail + into*b/stretch_out (integer div)
        // with b=3, stretch_out=4 → output rows 2..6 map to source
        // rows 1,1,2,3 (values 20,20,30,40).
        assert_eq!(out.get_pixel(0, 2)[0], 20);
        assert_eq!(out.get_pixel(0, 3)[0], 20);
        assert_eq!(out.get_pixel(0, 4)[0], 30);
        assert_eq!(out.get_pixel(0, 5)[0], 40);
    }

    #[test]
    fn process_tint_image_darken_ghost() {
        // Opaque 1x2 image, crop on with out = source height, darken
        // shift 1 at 50%: row 0 shows ghost only (alpha halved),
        // row 1 shows opaque row 0 over ghost of row 1.
        let mut img = image::RgbaImage::new(1, 2);
        img.put_pixel(0, 0, image::Rgba([100, 0, 0, 255]));
        img.put_pixel(0, 1, image::Rgba([0, 0, 200, 255]));
        let mut op = blank_op();
        op.crop_enabled = true;
        op.crop_c = 2.0;
        op.darken_d = 1.0;
        op.darken_opacity = 50.0;
        let out = process_tint_image(img, &op);
        assert_eq!(out.get_pixel(0, 0)[3], 128, "ghost alpha = 255*0.5 rounded");
        assert_eq!(out.get_pixel(0, 0)[0], 100, "ghost keeps straight rgb");
        assert_eq!(out.get_pixel(0, 1)[3], 255);
        assert_eq!(out.get_pixel(0, 1)[0], 100, "opaque copy of row 0 on top");
    }

    fn write_png(dir: &std::path::Path, name: &str, px: [u8; 4]) {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba(px));
        img.save(dir.join(name)).unwrap();
    }

    #[test]
    fn layer_stack_render_and_source_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let sp = dir.path().to_str().unwrap().to_string();
        write_png(dir.path(), "base.png", [0, 0, 255, 255]);
        write_png(dir.path(), "top.png", [255, 0, 0, 128]);
        // @2x fallback: only the SD variant exists, exact off.
        write_png(dir.path(), "hd.png", [0, 255, 0, 255]);

        let resolved = resolve_preview_source(&sp, "hd@2x.png", false)
            .expect("falls back to the non-@2x file");
        assert!(resolved.ends_with("hd.png"));
        assert!(resolve_preview_source(&sp, "hd@2x.png", true).is_none());
        assert!(resolve_preview_source(&sp, "nope.png", false).is_none());

        let stack = json!({
            "destination": "out.png", "canvasMode": "bottom",
            "layers": [
                {"source": "top.png", "blendMode": "normal", "opacity": 100},
                {"source": "base.png", "blendMode": "normal", "opacity": 100}
            ]
        });
        let out = render_layer_stack(&sp, &stack).unwrap();
        assert_eq!(out.dimensions(), (2, 2));
        // Half-transparent red over opaque blue, in the backend's
        // own semantics: blend_rgb first lerps base→source by
        // strength*alpha (≈0.502), then the over-comp applies the
        // same factor again → (64, 0, 191). The preview must match
        // apply exactly, not the naive single-over result.
        let p = out.get_pixel(0, 0);
        assert_eq!((p[0], p[1], p[2], p[3]), (64, 0, 191, 255));

        // A stack whose sources are all missing errors like apply.
        let bad = json!({"destination": "x.png",
            "layers": [{"source": "gone.png", "blendMode": "normal", "opacity": 100}]});
        assert!(render_layer_stack(&sp, &bad).is_err());
    }
}
