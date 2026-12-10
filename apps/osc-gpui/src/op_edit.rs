//! Pure helpers for the edit-mode operation tables — ports of the
//! shared utilities in the original's `js/utils/op-table.js` and
//! the path/colour handling inside `ini-editor.js` /
//! `file-copy-editor.js`. No GPUI state lives here.

use serde_json::Value;

use crate::ini_defs::{base_key, find_field};

/// Colour parsing lives in osc-core (`osc_core::color_value`) so
/// the flush decision built on it is covered by `cargo test`;
/// re-exported here for the existing call sites.
pub use osc_core::color_value::parse_color;

/// Names allowed to use the no-hyphen sequence style — the fixed
/// allowlist from `crates/osc-core/seq-nohyphen.json` (the same file
/// the original's build.rs emitted to JS as `__SEQ_NOHYPHEN__`).
pub const SEQ_NOHYPHEN: [&str; 5] = [
    "sliderb",
    "pippidonclear",
    "pippidonfail",
    "pippidonidle",
    "pippidonkiai",
];

/// A parsed animation-frame suffix (op-table.js `parseFrame`).
#[derive(Clone, Debug, PartialEq)]
pub struct FrameInfo {
    pub base: String,
    /// `"-"` for the `-N` style, `""` for the no-hyphen `N` style.
    pub style: &'static str,
    pub index: i64,
}

/// Classify a file name's stem (op-table.js `parseFrame`): the
/// extension and `@2x` marker are ignored, as is a trailing
/// `-x`/`-dot`/`-comma`/`-percent` format suffix.
pub fn parse_frame(name: &str) -> Option<FrameInfo> {
    let mut b = name.replace('\\', "/");
    b = b.rsplit('/').next().unwrap_or("").to_string();
    if let Some(dot) = b.rfind('.') {
        b.truncate(dot);
    }
    if let Some(stripped) = b.to_ascii_lowercase().strip_suffix("@2x") {
        // strip_suffix on the lowercased copy only tells us the
        // length; cut the same length from the original.
        let keep = stripped.len();
        b.truncate(keep);
    }
    for suf in ["-x", "-dot", "-comma", "-percent"] {
        if b.to_ascii_lowercase().ends_with(suf) {
            b.truncate(b.len() - suf.len());
            break;
        }
    }
    // "-N" style (hyphenated).
    if let Some(pos) = b.rfind('-') {
        if pos > 0 {
            if let Ok(n) = b[pos + 1..].parse::<i64>() {
                return Some(FrameInfo {
                    base: b[..pos].to_string(),
                    style: "-",
                    index: n,
                });
            }
        }
    }
    // "N" style (no hyphen): ONLY for the fixed allowlist.
    let digits_start = b
        .bytes()
        .rposition(|c| !c.is_ascii_digit())
        .map(|p| p + 1)
        .unwrap_or(0);
    if digits_start > 0 && digits_start < b.len() {
        let prefix = &b[..digits_start];
        if SEQ_NOHYPHEN.contains(&prefix) {
            if let Ok(n) = b[digits_start..].parse::<i64>() {
                return Some(FrameInfo {
                    base: prefix.to_string(),
                    style: "",
                    index: n,
                });
            }
        }
    }
    None
}

/// Sequence-group key for a file name (op-table.js `seqKey`): type
/// prefix (copies and deletes never merge) + base name. Empty for
/// non-frames.
pub fn seq_key(name: &str, type_prefix: &str) -> String {
    match parse_frame(name) {
        Some(f) => format!("{type_prefix}|{}", f.base),
        None => String::new(),
    }
}

/// Whether the path ends in an `@2x` HD suffix (file-copy-editor.js
/// `has2x`): the exact/@2x toggle only applies to these.
pub fn has_2x(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    match lower.rfind('.') {
        Some(dot) => lower[..dot].ends_with("@2x"),
        None => false,
    }
}

/// Basename of a path (op-table.js `pathBasename`).
pub fn path_basename(p: &str) -> String {
    p.rsplit(['/', '\\']).next().unwrap_or(p).to_string()
}

/// Format a destination path (op-table.js `appendSrcExt`): strip
/// the file extension and trailing `@2x` from the basename, keeping
/// only directory + stem. The source's full suffix is re-attached
/// by the backend at apply time. A sequence index is NOT stripped.
pub fn append_src_ext(val: &str) -> String {
    if val.is_empty() || val.ends_with('/') {
        return val.to_string();
    }
    let slash = val.rfind('/').map(|i| i as i64).unwrap_or(-1);
    let base = if slash >= 0 {
        &val[(slash as usize) + 1..]
    } else {
        val
    };
    let stem = match base.find('.') {
        Some(dot) => &base[..dot],
        None => base,
    };
    let stem = if stem.to_ascii_lowercase().ends_with("@2x") {
        &stem[..stem.len() - 3]
    } else {
        stem
    };
    let dir = if slash >= 0 {
        &val[..(slash as usize) + 1]
    } else {
        ""
    };
    format!("{dir}{stem}")
}

/// Convert a picked absolute path into a skin.ini path value
/// (ini-editor.js `convertToSkinIniPath`): skin-relative, then the
/// basename loses its extension, `@2x`, frame number and format
/// suffix.
pub fn convert_to_skin_ini_path(full_path: &str, skin_path: &str) -> String {
    let mut rel = full_path.to_string();
    if !skin_path.is_empty() && full_path.starts_with(skin_path) {
        rel = full_path[skin_path.len()..]
            .trim_start_matches(['/', '\\'])
            .to_string();
    }
    let last_sep = rel.rfind(['/', '\\']).map(|i| i as i64).unwrap_or(-1);
    let (dir, mut basename) = if last_sep >= 0 {
        (
            rel[..last_sep as usize].to_string(),
            rel[last_sep as usize + 1..].to_string(),
        )
    } else {
        (String::new(), rel.clone())
    };
    if let Some(dot) = basename.rfind('.') {
        basename.truncate(dot);
    }
    if basename.to_ascii_lowercase().ends_with("@2x") {
        basename.truncate(basename.len() - 3);
    }
    // Strip an animation frame number (-0, -1, ...).
    if let Some(pos) = basename.rfind('-') {
        if pos > 0 && basename[pos + 1..].chars().all(|c| c.is_ascii_digit()) {
            basename.truncate(pos);
        }
    }
    for suf in ["-x", "-dot", "-comma", "-percent"] {
        if basename.to_ascii_lowercase().ends_with(suf) {
            basename.truncate(basename.len() - suf.len());
            break;
        }
    }
    if dir.is_empty() {
        basename
    } else {
        format!("{}/{basename}", dir.replace('\\', "/"))
    }
}

/// Split a `var:<kind>:<name>` reference into (kind, name)
/// (var-ref.js `parseVarRef` shape).
pub fn parse_var_ref(v: &str) -> Option<(&str, &str)> {
    let mut it = v.splitn(3, ':');
    if it.next()? != "var" {
        return None;
    }
    let kind = it.next()?;
    if !matches!(kind, "rgb" | "rgba" | "tint") {
        return None;
    }
    let name = it.next()?;
    if name.is_empty() {
        return None;
    }
    Some((kind, name))
}

/// The row plan of the INI table (ini-editor.js
/// `renderIniTableBody`): consecutive per-column entries of one
/// base key + key count collapse into a group when there are at
/// least two of them.
#[derive(Clone, Debug, PartialEq)]
pub enum IniRow {
    Single(usize),
    Group {
        indices: Vec<usize>,
        base: String,
        mania_keys: i64,
    },
}

pub fn ini_row_plan(entries: &[Value]) -> Vec<IniRow> {
    let plan_entry = |e: &Value| {
        let section = e["section"].as_str().unwrap_or("");
        let key = e["key"].as_str().unwrap_or("");
        let field = find_field(section, key);
        let mk = e["maniaKeys"].as_i64();
        let is_pc = matches!(field, Some(f) if f.per_column)
            && section == "Mania"
            && matches!(mk, Some(m) if m > 1);
        (field, mk, is_pc)
    };
    let mut plan = Vec::new();
    let mut i = 0;
    while i < entries.len() {
        let (field, mk, is_pc) = plan_entry(&entries[i]);
        if is_pc {
            let base = base_key(entries[i]["key"].as_str().unwrap_or(""), field);
            let mut indices = vec![i];
            let mut j = i + 1;
            while j < entries.len() {
                let e2 = &entries[j];
                let (f2, mk2, pc2) = plan_entry(e2);
                if pc2
                    && e2["section"].as_str() == entries[i]["section"].as_str()
                    && mk2 == mk
                    && base_key(e2["key"].as_str().unwrap_or(""), f2) == base
                {
                    indices.push(j);
                    j += 1;
                } else {
                    break;
                }
            }
            if indices.len() > 1 {
                plan.push(IniRow::Group {
                    indices,
                    base,
                    mania_keys: mk.unwrap_or(0),
                });
                i = j;
                continue;
            }
        }
        plan.push(IniRow::Single(i));
        i += 1;
    }
    plan
}

/// One row of the unified file table (file-copy-editor.js
/// `renderFilesTableBody` plan): consecutive frames of one base +
/// style, strictly ascending by 1, collapse into a group of ≥ 2.
#[derive(Clone, Debug, PartialEq)]
pub enum FileRow {
    Single(usize),
    Group { indices: Vec<usize>, key: String },
}

/// `ops` is the unified view (copies first, then deletes); each
/// entry exposes its file path via `file_of`.
pub fn file_row_plan(ops: &[Value], file_of: impl Fn(&Value) -> &str) -> Vec<FileRow> {
    let mut plan = Vec::new();
    let mut i = 0;
    while i < ops.len() {
        let f0 = parse_frame(file_of(&ops[i]));
        if let Some(f0) = f0 {
            let key = seq_key(
                file_of(&ops[i]),
                if ops[i]["_type"].as_str() == Some("delete") {
                    "d"
                } else {
                    "c"
                },
            );
            let mut j = i + 1;
            let mut prev = f0.index;
            while j < ops.len() {
                let fj = parse_frame(file_of(&ops[j]));
                let kj = seq_key(
                    file_of(&ops[j]),
                    if ops[j]["_type"].as_str() == Some("delete") {
                        "d"
                    } else {
                        "c"
                    },
                );
                match fj {
                    Some(fj) if kj == key && fj.style == f0.style && fj.index == prev + 1 => {
                        prev = fj.index;
                        j += 1;
                    }
                    _ => break,
                }
            }
            if j - i >= 2 {
                let indices = (i..j).collect();
                plan.push(FileRow::Group { indices, key });
                i = j;
                continue;
            }
        }
        plan.push(FileRow::Single(i));
        i += 1;
    }
    plan
}

/// Move the items at `from_indices` so they land at `to_index`
/// ("insert before this row" semantics in original positions) —
/// op-table.js `reorderArray`. Returns the new array and the start
/// index of the moved block.
///
/// Called by the op tables' drag-to-reorder (the arrow-button
/// substitute was removed in the phase-2 comparison pass).
pub fn reorder_array<T: Clone>(
    arr: &[T],
    from_indices: &[usize],
    to_index: usize,
) -> (Vec<T>, usize) {
    let set: std::collections::HashSet<usize> = from_indices.iter().copied().collect();
    let moved: Vec<T> = arr
        .iter()
        .enumerate()
        .filter(|(i, _)| set.contains(i))
        .map(|(_, v)| v.clone())
        .collect();
    let mut rest: Vec<T> = arr
        .iter()
        .enumerate()
        .filter(|(i, _)| !set.contains(i))
        .map(|(_, v)| v.clone())
        .collect();
    let mut sorted = from_indices.to_vec();
    sorted.sort_unstable();
    let removed_before = sorted.iter().take_while(|f| **f < to_index).count();
    let mut target = to_index.saturating_sub(removed_before);
    if target > rest.len() {
        target = rest.len();
    }
    let insert_at = target;
    for (k, v) in moved.into_iter().enumerate() {
        rest.insert(insert_at + k, v);
    }
    (rest, insert_at)
}

/// Format a number the way JS `String(number)` renders the
/// values these editors hold: integers without a decimal point.
pub fn fmt_num(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// The tint table's row plan — the same sequence-collapse as the
/// file table, keyed on each entry's `source` (tint-editor.js uses
/// the shared OpTable grouping over the source column).
pub fn tint_row_plan(ops: &[Value]) -> Vec<FileRow> {
    file_row_plan(ops, |e| {
        e.get("source").and_then(|v| v.as_str()).unwrap_or("")
    })
}

/// Port of tint-editor.js `normalizeOp`: clamp the crop numbers
/// against the output height and (when the source's natural
/// height is known) the source height, at numeric-commit time.
/// Only an enabled crop stage is normalized; the darken numbers
/// are deliberately unclamped (they may overflow the canvas).
pub fn normalize_tint_entry(e: &mut Value, src_h: Option<f64>) {
    let Some(obj) = e.as_object_mut() else { return };
    if obj.get("cropEnabled").and_then(|v| v.as_bool()) != Some(true) {
        return;
    }
    let get = |o: &serde_json::Map<String, Value>, k: &str| {
        o.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0)
    };
    let mut a = get(obj, "cropA");
    let mut d = get(obj, "cropD");
    let mut c = get(obj, "cropC");
    if c == 0.0 {
        c = 32768.0;
    }
    let out_h = c.max(1.0);
    if let Some(src_h) = src_h {
        if src_h > 0.0 {
            a = a.min((src_h - d).max(0.0));
            d = d.min((src_h - a).max(0.0));
        }
    }
    a = a.min(out_h);
    d = d.min((out_h - a).max(0.0));
    c = c.max(a);
    let put = |o: &mut serde_json::Map<String, Value>, k: &str, v: f64| {
        if let Some(n) = serde_json::Number::from_f64(v) {
            o.insert(k.to_string(), Value::Number(n));
        }
    };
    put(obj, "cropA", a);
    put(obj, "cropD", d);
    put(obj, "cropC", c);
}

/// Scale a TintOp's pixel-space parameters (crop geometry,
/// darken shift) by `k` — the preview renders a downscaled copy
/// of the source, and the crop/darken parameters are in source
/// pixels.
pub fn scale_tint_op(op: &mut osc_core::preset_applier::TintOp, k: f64) {
    op.crop_a *= k;
    op.crop_b *= k;
    op.crop_c *= k;
    op.crop_d *= k;
    op.darken_d *= k;
}

/// Tint modes in the original's dropdown grouping order
/// (tint-editor.js `MODE_GROUPS`): replace stands alone, then
/// darken/lighten pairs, the light-blend trio, difference pair,
/// and the HSL family ending in hue-shift.
pub const TINT_MODE_GROUPS: [&[&str]; 6] = [
    &["replace"],
    &["darken", "multiply"],
    &["lighten", "screen"],
    &["overlay", "soft-light", "hard-light"],
    &["difference", "exclusion"],
    &["hue", "saturation", "color", "luminosity", "hue-shift"],
];

/// The same modes flattened (click-cycle order for layer tint).
pub const TINT_MODES_FLAT: [&str; 15] = [
    "replace",
    "darken",
    "multiply",
    "lighten",
    "screen",
    "overlay",
    "soft-light",
    "hard-light",
    "difference",
    "exclusion",
    "hue",
    "saturation",
    "color",
    "luminosity",
    "hue-shift",
];

/// Layer blend modes (layer-editor.js `BLEND_MODES`): the tint
/// family minus replace/hue-shift, plus `normal`.
pub const LAYER_BLEND_MODES: [&str; 14] = [
    "normal",
    "darken",
    "multiply",
    "lighten",
    "screen",
    "overlay",
    "soft-light",
    "hard-light",
    "difference",
    "exclusion",
    "hue",
    "saturation",
    "color",
    "luminosity",
];
