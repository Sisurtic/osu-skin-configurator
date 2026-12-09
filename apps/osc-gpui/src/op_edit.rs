//! Pure helpers for the edit-mode operation tables — ports of the
//! shared utilities in the original's `js/utils/op-table.js` and
//! the path/colour handling inside `ini-editor.js` /
//! `file-copy-editor.js`. No GPUI state lives here.

use serde_json::Value;

use crate::ini_defs::{base_key, find_field};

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

/// Parse a colour in any of the forms the original's colour box
/// accepts (ColorPicker.parseColor, reduced to the forms reachable
/// from stored INI values and hand typing): `r,g,b[,a]`, `#rgb`,
/// `#rrggbb`, `#rrggbbaa`, `rgb(r,g,b)`, `rgba(r,g,b,a)`.
/// Returns `(r, g, b, a)` with alpha in 0..=255.
pub fn parse_color(raw: &str) -> Option<(u8, u8, u8, u8)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        let h: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..(i + 2).min(hex.len())], 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        return match hex.len() {
            3 => {
                let nib = |c: char| u8::from_str_radix(&c.to_string(), 16).ok().map(|v| v * 17);
                let mut it = s[1..].chars();
                Some((nib(it.next()?)?, nib(it.next()?)?, nib(it.next()?)?, 255))
            }
            6 => Some((h[0], h[1], h[2], 255)),
            8 => Some((h[0], h[1], h[2], h[3])),
            _ => None,
        };
    }
    let inner = if s.to_ascii_lowercase().starts_with("rgb") {
        let open = s.find('(')?;
        let close = s.rfind(')')?;
        &s[open + 1..close]
    } else {
        s
    };
    let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
    if parts.len() < 3 {
        return None;
    }
    let chan = |p: &str| -> Option<u8> {
        // rgb() allows percentages; the comma form is plain ints.
        if let Some(pct) = p.strip_suffix('%') {
            pct.parse::<f64>()
                .ok()
                .map(|v| (v * 255. / 100.).round() as u8)
        } else {
            p.parse::<f64>().ok().map(|v| v.round() as u8)
        }
    };
    let r = chan(parts[0])?;
    let g = chan(parts[1])?;
    let b = chan(parts[2])?;
    let a = if parts.len() >= 4 {
        let p = parts[3];
        if let Some(pct) = p.strip_suffix('%') {
            pct.parse::<f64>()
                .ok()
                .map(|v| (v * 255. / 100.).round() as u8)?
        } else {
            let v: f64 = p.parse().ok()?;
            // rgba() alpha is 0..=1; the comma form is 0..=255.
            if v <= 1. {
                (v * 255.).round() as u8
            } else {
                v.round() as u8
            }
        }
    } else {
        255
    };
    Some((r, g, b, a))
}

/// Normalise a colour to the canonical `r,g,b[,a]` string the INI
/// stores (ini-editor.js colour commit path).
pub fn normalize_color(raw: &str, rgba: bool) -> Option<String> {
    let (r, g, b, a) = parse_color(raw)?;
    Some(if rgba {
        format!("{r},{g},{b},{a}")
    } else {
        format!("{r},{g},{b}")
    })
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
