//! Row activation (行激活) — pure-function port of the recompute engine in
//! the Tauri frontend's `preset-selector.js`.
//!
//! In the original app this logic lived ONLY in JavaScript: the backend
//! (`preset_applier::apply_group`) reads the persisted
//! `tableRowSelection[rowKey]` verbatim and never recomputes anything
//! (see `docs/row-activation-design.md` §2.2). The GPUI shell has no JS
//! runtime, so the recompute moves here, next to the data it operates
//! on. Everything in this module is a pure function over the persisted
//! table state — no I/O, no framework types.
//!
//! Storage format (as written by the JS `set_table_state` path and
//! remapped by `preset_manager::compact_ids`):
//!   tableActivations = { srcGid: { srcOptionKey: [
//!       { dstRowKey, dstOption, effect? } ] } }
//!   srcOptionKey / dstOption: a preset id (number) or 'group:<gid>'.
//!   effect: 'select' (default) or 'disable'.
//! Bindings live entirely inside one OUTERMOST table group (the
//! "scope", `srcGid`): the editor's `findOptionContext`
//! (preset-editor.js) resolves every source to the outermost table
//! group containing it, so cross-scope edges do not exist in stored
//! data and are not handled here.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::preset_manager::Group;

// ── Value types ──────────────────────────────────────────────────────

/// One row option's identity, mirroring the JS `optionKey()` result and
/// the way `sel[rowKey]` stores a choice: a preset id, or a nested
/// table group ('group:<gid>' in JSON).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptKey {
    Preset(i64),
    Group(i64),
}

impl OptKey {
    /// Parse a stored selection value: number → preset, 'group:<gid>'
    /// string → group. A numeric string is also accepted as a preset
    /// (the JS state passes ids through `dataset` strings and coerces
    /// with String() comparisons; accepting both keeps the port total).
    pub fn from_value(v: &Value) -> Option<OptKey> {
        match v {
            Value::Number(n) => n.as_i64().map(OptKey::Preset),
            Value::String(s) => OptKey::from_key_string(s),
            _ => None,
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            OptKey::Preset(id) => Value::Number((*id).into()),
            OptKey::Group(id) => Value::String(format!("group:{}", id)),
        }
    }

    /// Canonical string form: JS keys `tableActivations[srcGid]` by
    /// `String(selValue)` and records fired sources the same way, so a
    /// preset 12 is `"12"` and a group is `"group:12"`.
    pub fn key_string(&self) -> String {
        match self {
            OptKey::Preset(id) => id.to_string(),
            OptKey::Group(id) => format!("group:{}", id),
        }
    }

    pub fn from_key_string(s: &str) -> Option<OptKey> {
        if let Some(rest) = s.strip_prefix("group:") {
            rest.parse::<i64>().ok().map(OptKey::Group)
        } else {
            s.parse::<i64>().ok().map(OptKey::Preset)
        }
    }
}

/// What a fired activation edge does to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationEffect {
    /// Force the target row's selection to `dstOption` and disable its
    /// siblings (the row becomes locked).
    Select,
    /// Disable only `dstOption`; the rest of the row stays editable.
    Disable,
}

/// One activation edge target (one entry of a source's target list).
#[derive(Debug, Clone, PartialEq)]
pub struct ActivationTarget {
    pub dst_row_key: String,
    pub dst_option: OptKey,
    pub effect: ActivationEffect,
}

/// All activation edges of one scope: source option key string →
/// targets. Mirrors `activations[srcGid]` in the JS state.
pub type ActivationBucket = HashMap<String, Vec<ActivationTarget>>;
/// The whole persisted `tableActivations` value, decoded: scope gid →
/// bucket.
pub type Activations = HashMap<i64, ActivationBucket>;

/// Expanded child table groups per owner table group:
/// `tableExpandedChildren` decoded ({gid: [childGid]} in JSON).
pub type ExpandedMap = HashMap<i64, HashSet<i64>>;
/// One scope's row selections: rowKey → chosen option. This is one
/// bucket of `tableRowSelection` ({scopeGid: {rowKey: value}} in JSON);
/// every nested row of the scope lives in the scope's bucket under its
/// full-path rowKey (the backend reads them exactly this way —
/// `preset_applier::collect_units`' `root_sel`).
pub type SelMap = HashMap<String, OptKey>;
/// All `tableRowSelection` buckets: scope gid → its SelMap.
pub type SelBuckets = HashMap<i64, SelMap>;

// ── JSON decoding / encoding ─────────────────────────────────────────

pub fn activations_from_value(v: &Value) -> Activations {
    let mut out = Activations::new();
    let Some(obj) = v.as_object() else { return out };
    for (gid_key, bucket_val) in obj {
        let Ok(gid) = gid_key.parse::<i64>() else {
            continue;
        };
        let Some(bucket_obj) = bucket_val.as_object() else {
            continue;
        };
        let mut bucket = ActivationBucket::new();
        for (src_key, targets_val) in bucket_obj {
            let Some(arr) = targets_val.as_array() else {
                continue;
            };
            let targets: Vec<ActivationTarget> = arr
                .iter()
                .filter_map(|t| {
                    let dst_row_key = t.get("dstRowKey")?.as_str()?.to_string();
                    let dst_option = OptKey::from_value(t.get("dstOption")?)?;
                    let effect = match t.get("effect").and_then(|e| e.as_str()) {
                        Some("disable") => ActivationEffect::Disable,
                        _ => ActivationEffect::Select,
                    };
                    Some(ActivationTarget {
                        dst_row_key,
                        dst_option,
                        effect,
                    })
                })
                .collect();
            if !targets.is_empty() {
                bucket.insert(src_key.clone(), targets);
            }
        }
        out.insert(gid, bucket);
    }
    out
}

pub fn activations_to_value(a: &Activations) -> Value {
    let mut obj = serde_json::Map::new();
    let mut gids: Vec<i64> = a.keys().copied().collect();
    gids.sort_unstable();
    for gid in gids {
        let bucket = &a[&gid];
        let mut bucket_obj = serde_json::Map::new();
        let mut src_keys: Vec<&String> = bucket.keys().collect();
        src_keys.sort();
        for src_key in src_keys {
            let arr: Vec<Value> = bucket[src_key]
                .iter()
                .map(|t| {
                    let mut o = serde_json::Map::new();
                    o.insert("dstRowKey".into(), Value::String(t.dst_row_key.clone()));
                    o.insert("dstOption".into(), t.dst_option.to_value());
                    if t.effect == ActivationEffect::Disable {
                        o.insert("effect".into(), Value::String("disable".into()));
                    }
                    Value::Object(o)
                })
                .collect();
            bucket_obj.insert(src_key.clone(), Value::Array(arr));
        }
        obj.insert(gid.to_string(), Value::Object(bucket_obj));
    }
    Value::Object(obj)
}

pub fn expanded_from_value(v: &Value) -> ExpandedMap {
    let mut out = ExpandedMap::new();
    let Some(obj) = v.as_object() else { return out };
    for (gid_key, val) in obj {
        let Ok(gid) = gid_key.parse::<i64>() else {
            continue;
        };
        let set: HashSet<i64> = match val {
            Value::Array(arr) => arr.iter().filter_map(|x| x.as_i64()).collect(),
            // The JS state normaliser also tolerates object-shaped sets
            // (Set serialised by value); the backend's expanded_set does
            // the same.
            Value::Object(o) => o.values().filter_map(|x| x.as_i64()).collect(),
            _ => HashSet::new(),
        };
        out.insert(gid, set);
    }
    out
}

pub fn expanded_to_value(e: &ExpandedMap) -> Value {
    let mut obj = serde_json::Map::new();
    let mut gids: Vec<i64> = e.keys().copied().collect();
    gids.sort_unstable();
    for gid in gids {
        let mut ids: Vec<i64> = e[&gid].iter().copied().collect();
        ids.sort_unstable();
        obj.insert(
            gid.to_string(),
            Value::Array(ids.into_iter().map(Value::from).collect()),
        );
    }
    Value::Object(obj)
}

pub fn sel_buckets_from_value(v: &Value) -> SelBuckets {
    let mut out = SelBuckets::new();
    let Some(obj) = v.as_object() else { return out };
    for (gid_key, bucket_val) in obj {
        let Ok(gid) = gid_key.parse::<i64>() else {
            continue;
        };
        let Some(bucket_obj) = bucket_val.as_object() else {
            continue;
        };
        let mut bucket = SelMap::new();
        for (row_key, val) in bucket_obj {
            if let Some(k) = OptKey::from_value(val) {
                bucket.insert(row_key.clone(), k);
            }
        }
        out.insert(gid, bucket);
    }
    out
}

pub fn sel_buckets_to_value(b: &SelBuckets) -> Value {
    let mut obj = serde_json::Map::new();
    let mut gids: Vec<i64> = b.keys().copied().collect();
    gids.sort_unstable();
    for gid in gids {
        let bucket = &b[&gid];
        let mut bucket_obj = serde_json::Map::new();
        let mut keys: Vec<&String> = bucket.keys().collect();
        keys.sort();
        for k in keys {
            bucket_obj.insert(k.clone(), bucket[k].to_value());
        }
        obj.insert(gid.to_string(), Value::Object(bucket_obj));
    }
    Value::Object(obj)
}

// ── Row collection (preset-selector.js collectTableRows) ────────────

/// One option of a table row. `name` is filled for group options (the
/// child table group's name); preset names are presentation data the
/// caller resolves from the preset list, as the JS renderer does via
/// its presetMap.
#[derive(Debug, Clone, PartialEq)]
pub struct TableOption {
    pub key: OptKey,
    pub name: String,
}

/// One visible row of a table group. Mirrors the JS row objects:
/// `{ rowKey, label, labelId, depth, options }`.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub row_key: String,
    pub label: String,
    pub label_id: Option<i64>,
    pub depth: usize,
    pub options: Vec<TableOption>,
}

fn group_by_id(groups: &[Group], id: i64) -> Option<&Group> {
    groups.iter().find(|g| g.id == id)
}

fn is_table(g: &Group) -> bool {
    g.kind == "table"
}

/// The flat, expansion-aware row list of a table group rooted at
/// `group` (rowKeys are prefixed with `group.id`, matching the
/// persisted `tableRowSelection` keys). Port of `collectTableRows`
/// (preset-selector.js:995) with the default path prefix.
pub fn collect_table_rows(
    group: &Group,
    groups: &[Group],
    expanded: &ExpandedMap,
) -> Vec<TableRow> {
    collect_table_rows_prefixed(group, groups, expanded, 0, &format!("{}:", group.id))
}

fn collect_table_rows_prefixed(
    group: &Group,
    groups: &[Group],
    expanded: &ExpandedMap,
    depth: usize,
    prefix: &str,
) -> Vec<TableRow> {
    let gid = group.id;
    let expanded_here: HashSet<i64> = expanded.get(&gid).cloned().unwrap_or_default();
    let mut rows: Vec<TableRow> = Vec::new();
    // Direct presets + nested table groups form ONE __direct__ row at
    // the top; plain sub-groups each become one labeled row.
    let mut direct_opts: Vec<TableOption> = Vec::new();
    for c in &group.children {
        match c.kind.as_str() {
            "preset" => direct_opts.push(TableOption {
                key: OptKey::Preset(c.id),
                name: String::new(),
            }),
            "group" => {
                if let Some(g) = group_by_id(groups, c.id) {
                    if is_table(g) {
                        direct_opts.push(TableOption {
                            key: OptKey::Group(g.id),
                            name: g.name.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    if !direct_opts.is_empty() {
        rows.push(TableRow {
            row_key: format!("{}__direct__", prefix),
            label: String::new(),
            label_id: None,
            depth,
            options: direct_opts,
        });
    }
    for c in &group.children {
        if c.kind != "group" {
            continue;
        }
        let Some(g) = group_by_id(groups, c.id) else {
            continue;
        };
        if is_table(g) {
            continue;
        }
        let mut sub_opts: Vec<TableOption> = Vec::new();
        for sc in &g.children {
            match sc.kind.as_str() {
                "preset" => sub_opts.push(TableOption {
                    key: OptKey::Preset(sc.id),
                    name: String::new(),
                }),
                "group" => {
                    if let Some(sg) = group_by_id(groups, sc.id) {
                        if is_table(sg) {
                            sub_opts.push(TableOption {
                                key: OptKey::Group(sg.id),
                                name: sg.name.clone(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        if !sub_opts.is_empty() {
            rows.push(TableRow {
                row_key: format!("{}{}", prefix, c.id),
                label: g.name.clone(),
                label_id: Some(c.id),
                depth,
                options: sub_opts,
            });
        }
    }
    // Splice expanded child-table rows in right after the row that
    // holds the expanded group option.
    let mut out: Vec<TableRow> = Vec::new();
    for row in rows {
        let splice: Vec<(i64, &Group)> = row
            .options
            .iter()
            .filter_map(|opt| match opt.key {
                OptKey::Group(child_id) if expanded_here.contains(&child_id) => {
                    group_by_id(groups, child_id).map(|cg| (child_id, cg))
                }
                _ => None,
            })
            .collect();
        out.push(row);
        for (child_id, child_group) in splice {
            let child_prefix = format!("{}{}:", prefix, child_id);
            out.extend(collect_table_rows_prefixed(
                child_group,
                groups,
                expanded,
                depth + 1,
                &child_prefix,
            ));
        }
    }
    out
}

/// Port of `collectAllRowsFor` (preset-selector.js:2485): the scope's
/// full subtree with every nested table group force-expanded. Used to
/// decide scope membership exactly like the editor does.
pub fn collect_all_rows(gid: i64, groups: &[Group]) -> Vec<TableRow> {
    let Some(g) = group_by_id(groups, gid) else {
        return Vec::new();
    };
    let mut expanded = ExpandedMap::new();
    for tg in groups.iter().filter(|g| is_table(g)) {
        let mut set = HashSet::new();
        for c in &tg.children {
            if c.kind == "group" {
                if let Some(cg) = group_by_id(groups, c.id) {
                    if is_table(cg) {
                        set.insert(cg.id);
                    }
                }
            }
        }
        for c in &tg.children {
            if c.kind != "group" {
                continue;
            }
            let Some(pg) = group_by_id(groups, c.id) else {
                continue;
            };
            if is_table(pg) {
                continue;
            }
            for sc in &pg.children {
                if sc.kind == "group" {
                    if let Some(sg) = group_by_id(groups, sc.id) {
                        if is_table(sg) {
                            set.insert(sg.id);
                        }
                    }
                }
            }
        }
        expanded.insert(tg.id, set);
    }
    collect_table_rows(g, groups, &expanded)
}

/// A table group is a binding SCOPE when no other table group's rows
/// contain it as a group option (preset-editor.js `isScopeTable`).
/// Scope groups own a `tableRowSelection` bucket and an
/// `tableActivations` bucket; nested table groups are options inside
/// their scope.
pub fn is_scope_table(gid: i64, groups: &[Group]) -> bool {
    for g in groups.iter().filter(|g| is_table(g) && g.id != gid) {
        let rows = collect_all_rows(g.id, groups);
        if rows
            .iter()
            .any(|r| r.options.iter().any(|o| o.key == OptKey::Group(gid)))
        {
            return false;
        }
    }
    true
}

/// Port of `parseOwnerGid` (preset-selector.js:1290): the table group
/// that directly owns `row_key` — scan path segments from the
/// second-to-last backwards for the nearest table-group id.
pub fn parse_owner_gid(row_key: &str, groups: &[Group], default_gid: i64) -> i64 {
    let parts: Vec<&str> = row_key.split(':').collect();
    if parts.len() < 2 {
        return default_gid;
    }
    for i in (0..=parts.len() - 2).rev() {
        let p = parts[i];
        if p == "__direct__" {
            continue;
        }
        if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(candidate) = p.parse::<i64>() {
                if let Some(cg) = group_by_id(groups, candidate) {
                    if is_table(cg) {
                        return candidate;
                    }
                }
            }
        }
    }
    default_gid
}

// ── Activation recompute (computeActivationTargets) ──────────────────

/// The result of one activation pass over a scope. Mirrors the object
/// returned by `computeActivationTargets` (preset-selector.js:1102).
#[derive(Debug, Default)]
pub struct ActivationTargets {
    /// Rows whose selection is forced by a fired 'select' edge.
    pub locked_value: HashMap<String, OptKey>,
    /// Per locked row: the sibling options to disable (all options
    /// except the forced one).
    pub disabled_options: HashMap<String, HashSet<OptKey>>,
    /// Individually disabled options from 'disable' edges, per row.
    pub disabled_singles: HashMap<String, HashSet<OptKey>>,
    /// Rows whose current selection is individually disabled; the
    /// fixed-point loop clears them so the seed pass refills a default.
    pub needs_reset: HashSet<String>,
    /// Source option keys (canonical string form) currently firing.
    pub fired_src_options: HashSet<String>,
}

/// Port of `computeActivationTargets` (preset-selector.js:1102). Pure:
/// does not mutate `sel` or `expanded`. A source fires when ANY
/// visible row's selection equals one of the scope bucket's source
/// keys; a target applies only when its row is currently rendered.
pub fn compute_activation_targets(
    gid: i64,
    groups: &[Group],
    expanded: &ExpandedMap,
    sel: &SelMap,
    activations: &Activations,
) -> ActivationTargets {
    let mut out = ActivationTargets::default();
    let Some(g) = group_by_id(groups, gid) else {
        return out;
    };
    let Some(by_src) = activations.get(&gid) else {
        return out;
    };
    let rows = collect_table_rows(g, groups, expanded);
    let rendered_set: HashSet<&str> = rows.iter().map(|r| r.row_key.as_str()).collect();
    let row_by_key: HashMap<&str, &TableRow> =
        rows.iter().map(|r| (r.row_key.as_str(), r)).collect();
    // Fired sources, in row order (the JS uses a Set built by scanning
    // rows top to bottom; when several fired sources hit the same
    // target row the last write wins).
    let mut fired_order: Vec<String> = Vec::new();
    for r in &rows {
        let Some(v) = sel.get(&r.row_key) else {
            continue;
        };
        let ks = v.key_string();
        if by_src.contains_key(&ks) && !out.fired_src_options.contains(&ks) {
            out.fired_src_options.insert(ks.clone());
            fired_order.push(ks);
        }
    }
    for src_key in &fired_order {
        for t in &by_src[src_key] {
            if !rendered_set.contains(t.dst_row_key.as_str()) {
                continue;
            }
            match t.effect {
                ActivationEffect::Disable => {
                    out.disabled_singles
                        .entry(t.dst_row_key.clone())
                        .or_default()
                        .insert(t.dst_option);
                }
                ActivationEffect::Select => {
                    out.locked_value.insert(t.dst_row_key.clone(), t.dst_option);
                }
            }
        }
    }
    for (row_key, opt_key) in &out.locked_value {
        let Some(row) = row_by_key.get(row_key.as_str()) else {
            continue;
        };
        let dis: HashSet<OptKey> = row
            .options
            .iter()
            .map(|o| o.key)
            .filter(|k| k != opt_key)
            .collect();
        out.disabled_options.insert(row_key.clone(), dis);
    }
    for r in &rows {
        let Some(v) = sel.get(&r.row_key) else {
            continue;
        };
        if let Some(sing) = out.disabled_singles.get(&r.row_key) {
            if sing.contains(v) {
                out.needs_reset.insert(r.row_key.clone());
            }
        }
    }
    out
}

// ── Fixed-point driver (runActivationFixedPoint) ─────────────────────

/// What the fixed-point loop settled on, for rendering. Mirrors the
/// `{ actRows, curDisabled, curSingles, curSrcOptions }` the JS
/// returns (preset-selector.js:1165).
#[derive(Debug, Default)]
pub struct FixedPointOutcome {
    /// Rows currently owned (locked) by activation.
    pub act_rows: HashSet<String>,
    pub disabled_options: HashMap<String, HashSet<OptKey>>,
    pub disabled_singles: HashMap<String, HashSet<OptKey>>,
    pub src_options: HashSet<String>,
}

/// Port of `runActivationFixedPoint` (preset-selector.js:1165). Mutates
/// `sel` and `expanded` in place, iterating seed + expand + activation
/// until stable (guard: 60 passes, as in the JS). `prev_locked` is the
/// locked-row set from before the interaction; released rows KEEP
/// their current selection (the shipped JS deliberately preserves it —
/// step (b) of the loop — superseding the design doc's "reset to
/// first option" sketch).
pub fn run_activation_fixed_point(
    gid: i64,
    groups: &[Group],
    expanded: &mut ExpandedMap,
    sel: &mut SelMap,
    activations: &Activations,
    prev_locked: &HashSet<String>,
) -> FixedPointOutcome {
    let mut act_rows: HashSet<String> = prev_locked.clone();
    let mut cur_disabled: HashMap<String, HashSet<OptKey>> = HashMap::new();
    let mut cur_singles: HashMap<String, HashSet<OptKey>> = HashMap::new();
    let mut cur_src_options: HashSet<String> = HashSet::new();
    let mut changed = true;
    let mut guard = 0;
    while changed {
        guard += 1;
        if guard > 60 {
            break;
        }
        changed = false;
        let act = compute_activation_targets(gid, groups, expanded, sel, activations);
        let want = &act.locked_value;
        // (a2) A row whose current selection is individually disabled →
        // clear sel (+ fold its group) so seed refills the default.
        if !act.needs_reset.is_empty() {
            for rk in &act.needs_reset {
                let old = sel.remove(rk);
                if old.is_some() {
                    changed = true;
                }
                if let Some(OptKey::Group(child_id)) = old {
                    let owner = parse_owner_gid(rk, groups, gid);
                    if let Some(set) = expanded.get_mut(&owner) {
                        if set.remove(&child_id) {
                            changed = true;
                        }
                    }
                }
            }
        }
        // (b) Rows released by activation keep their sel + expand
        // state; they only leave `act_rows` (recomputed below).
        // (c) Force activation targets, exactly like a user pick
        // (same mutex on the owner's expanded set).
        for (rk, opt_key) in want {
            if sel.get(rk) != Some(opt_key) {
                let owner = parse_owner_gid(rk, groups, gid);
                // (The mutex adjustments need no `changed` flag of
                // their own — the sel write below sets it.)
                match opt_key {
                    OptKey::Group(new_gid) => {
                        if let Some(set) = expanded.get_mut(&owner) {
                            set.retain(|eg| eg == new_gid);
                        }
                    }
                    OptKey::Preset(_) => {
                        if let Some(set) = expanded.get_mut(&owner) {
                            set.clear();
                        }
                    }
                }
                sel.insert(rk.clone(), *opt_key);
                changed = true;
            }
        }
        act_rows = want.keys().cloned().collect();
        cur_disabled = act.disabled_options;
        cur_singles = act.disabled_singles;
        cur_src_options = act.fired_src_options;
        // (d) Seed + expand derivation.
        let Some(g) = group_by_id(groups, gid) else {
            break;
        };
        let rows = collect_table_rows(g, groups, expanded);
        for row in &rows {
            if !sel.contains_key(&row.row_key) && !act_rows.contains(&row.row_key) {
                let sing = cur_singles.get(&row.row_key);
                let row_dis = cur_disabled.get(&row.row_key);
                let first = row.options.iter().find(|o| {
                    !(sing.is_some_and(|s| s.contains(&o.key))
                        || row_dis.is_some_and(|s| s.contains(&o.key)))
                });
                if let Some(first) = first {
                    sel.insert(row.row_key.clone(), first.key);
                    changed = true;
                }
            }
            if let Some(OptKey::Group(child_id)) = sel.get(&row.row_key) {
                let child_id = *child_id;
                let row_owner = parse_owner_gid(&row.row_key, groups, gid);
                if expanded.entry(row_owner).or_default().insert(child_id) {
                    changed = true;
                }
            }
        }
    }
    FixedPointOutcome {
        act_rows,
        disabled_options: cur_disabled,
        disabled_singles: cur_singles,
        src_options: cur_src_options,
    }
}

// ── Seed on activate (header handler's restoreExpanded) ─────────────

/// Port of the seed half of the table-header click handler
/// (`restoreExpanded`, preset-selector.js:466): loop until stable —
/// every visible row with a missing or stale selection is filled with
/// its leftmost option, and rows that selected a child table group
/// expand it. Activation is NOT applied here (the JS activate path
/// does not run the fixed point either); callers that need the
/// apply state to match the rendered state should follow with
/// [`run_activation_fixed_point`].
pub fn seed_table_defaults(
    gid: i64,
    groups: &[Group],
    expanded: &mut ExpandedMap,
    sel: &mut SelMap,
) {
    let Some(g) = group_by_id(groups, gid) else {
        return;
    };
    let g = g.clone();
    let mut changed = true;
    while changed {
        changed = false;
        let rows = collect_table_rows(&g, groups, expanded);
        for row in &rows {
            let cur = sel.get(&row.row_key);
            let valid = cur.is_some_and(|c| row.options.iter().any(|o| o.key == *c));
            if !valid {
                if let Some(first) = row.options.first() {
                    sel.insert(row.row_key.clone(), first.key);
                    changed = true;
                }
            }
            if let Some(OptKey::Group(child_id)) = sel.get(&row.row_key) {
                let child_id = *child_id;
                let owner = parse_owner_gid(&row.row_key, groups, gid);
                if expanded.entry(owner).or_default().insert(child_id) {
                    changed = true;
                }
            }
        }
    }
}

// ── Apply units (collectApplyUnits, backend semantics) ──────────────

/// The units one active scope table group will apply: itself plus
/// every group reached through group selections, and every preset
/// chosen in a visible row.
///
/// NOTE on provenance: the JS `collectApplyUnits`
/// (preset-selector.js:2444) recurses with a PER-GROUP selection
/// bucket, which misses rows spliced into an ancestor's table (their
/// selections live in the scope bucket under full-path rowKeys). The
/// backend `preset_applier::collect_units` instead walks ONE root
/// bucket with accumulating path prefixes — that traversal defines
/// what actually gets applied, so this port follows the backend.
#[derive(Debug, Default, PartialEq)]
pub struct ApplyUnits {
    pub preset_ids: HashSet<i64>,
    pub group_ids: HashSet<i64>,
}

pub fn collect_apply_units(
    root_gid: i64,
    groups: &[Group],
    expanded: &ExpandedMap,
    root_sel: &SelMap,
) -> ApplyUnits {
    let mut units = ApplyUnits::default();
    collect_units_rec(
        root_gid,
        &format!("{}:", root_gid),
        groups,
        expanded,
        root_sel,
        &mut units,
    );
    units
}

fn collect_units_rec(
    gid: i64,
    prefix: &str,
    groups: &[Group],
    expanded: &ExpandedMap,
    root_sel: &SelMap,
    units: &mut ApplyUnits,
) {
    if !units.group_ids.insert(gid) {
        return; // cycle guard
    }
    let Some(g) = group_by_id(groups, gid) else {
        return;
    };
    let rows = collect_table_rows_prefixed(g, groups, expanded, 0, prefix);
    for row in &rows {
        match root_sel.get(&row.row_key) {
            Some(OptKey::Preset(id)) => {
                units.preset_ids.insert(*id);
            }
            Some(OptKey::Group(child_id)) => {
                let child_prefix = format!("{}{}:", prefix, child_id);
                collect_units_rec(*child_id, &child_prefix, groups, expanded, root_sel, units);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_manager::ChildRef;

    // ── Fixtures ─────────────────────────────────────────────────────
    // Group builder shorthand. `kind`: "" plain, "table" table.
    fn grp(id: i64, name: &str, kind: &str, children: &[(bool, i64)]) -> Group {
        Group {
            id,
            name: name.to_string(),
            collapsed: false,
            children: children
                .iter()
                .map(|(is_group, cid)| ChildRef {
                    kind: if *is_group { "group" } else { "preset" }.to_string(),
                    id: *cid,
                })
                .collect(),
            kind: kind.to_string(),
            shortcut: None,
            description: None,
            preview_path: None,
            preview_kind: None,
            preview_frames: None,
            preview_fps: None,
            actions: None,
        }
    }

    /// Design-doc §13 scenario 1 shape ("mania"): scope table 1 with
    /// plain row-groups Style (presets 10=C, 11=D, 12=S) and LN-Style
    /// (presets 20=C, 21=D, 22=S).
    fn mania_groups() -> Vec<Group> {
        vec![
            grp(1, "mania", "table", &[(true, 2), (true, 3)]),
            grp(2, "Style", "", &[(false, 10), (false, 11), (false, 12)]),
            grp(3, "LN-Style", "", &[(false, 20), (false, 21), (false, 22)]),
        ]
    }

    fn mania_activations() -> Activations {
        // Selecting Style=C (10) forces LN-Style=C (20); D (11) → 21.
        let mut bucket = ActivationBucket::new();
        bucket.insert(
            "10".to_string(),
            vec![ActivationTarget {
                dst_row_key: "1:3".to_string(),
                dst_option: OptKey::Preset(20),
                effect: ActivationEffect::Select,
            }],
        );
        bucket.insert(
            "11".to_string(),
            vec![ActivationTarget {
                dst_row_key: "1:3".to_string(),
                dst_option: OptKey::Preset(21),
                effect: ActivationEffect::Select,
            }],
        );
        let mut acts = Activations::new();
        acts.insert(1, bucket);
        acts
    }

    fn sel_of(pairs: &[(&str, OptKey)]) -> SelMap {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    // ── collect_table_rows ───────────────────────────────────────────
    // Mirrors collectTableRows (preset-selector.js:995): __direct__ row
    // first (direct presets + table-group options), then one labeled
    // row per plain sub-group; expanded child rows splice in after the
    // row holding the group option, with the full-path prefix.
    #[test]
    fn collect_rows_direct_and_labeled() {
        let groups = mania_groups();
        let rows = collect_table_rows(&groups[0], &groups, &ExpandedMap::new());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].row_key, "1:2");
        assert_eq!(rows[0].label, "Style");
        assert_eq!(rows[0].label_id, Some(2));
        assert_eq!(rows[1].row_key, "1:3");
        assert_eq!(
            rows[0].options.iter().map(|o| o.key).collect::<Vec<_>>(),
            vec![OptKey::Preset(10), OptKey::Preset(11), OptKey::Preset(12)]
        );
    }

    #[test]
    fn collect_rows_splices_expanded_child() {
        // Scope 1 has a direct table-group option (child 100) plus a
        // direct preset; child 100 has one labeled row (group 101).
        let groups = vec![
            grp(1, "root", "table", &[(false, 10), (true, 100)]),
            grp(100, "child", "table", &[(true, 101)]),
            grp(101, "RowA", "", &[(false, 20), (false, 21)]),
        ];
        let mut expanded = ExpandedMap::new();
        expanded.insert(1, HashSet::from([100]));
        let rows = collect_table_rows(&groups[0], &groups, &expanded);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].row_key, "1:__direct__");
        assert_eq!(rows[1].row_key, "1:100:101");
        assert_eq!(rows[1].depth, 1);
        // Collapsed: only the __direct__ row remains.
        let rows = collect_table_rows(&groups[0], &groups, &ExpandedMap::new());
        assert_eq!(rows.len(), 1);
    }

    // ── compute_activation_targets ───────────────────────────────────
    // Rule (preset-selector.js:1102): a source fires iff some visible
    // row's sel string-matches a bucket key; targets land only on
    // rendered rows; 'select' locks the row (siblings disabled),
    // 'disable' disables just the one option.
    #[test]
    fn compute_select_locks_row_and_disables_siblings() {
        let groups = mania_groups();
        let sel = sel_of(&[("1:2", OptKey::Preset(10))]);
        let act =
            compute_activation_targets(1, &groups, &ExpandedMap::new(), &sel, &mania_activations());
        assert_eq!(
            act.locked_value.get("1:3"),
            Some(&OptKey::Preset(20)),
            "selecting Style=C forces LN-Style=C (design §13 scenario 1)"
        );
        let dis = &act.disabled_options["1:3"];
        assert_eq!(dis.len(), 2);
        assert!(dis.contains(&OptKey::Preset(21)));
        assert!(dis.contains(&OptKey::Preset(22)));
        assert!(act.fired_src_options.contains("10"));
        assert!(act.disabled_singles.is_empty());
        assert!(act.needs_reset.is_empty());
    }

    #[test]
    fn compute_no_fire_when_source_not_selected() {
        let groups = mania_groups();
        // 12 (S) has no binding.
        let sel = sel_of(&[("1:2", OptKey::Preset(12))]);
        let act =
            compute_activation_targets(1, &groups, &ExpandedMap::new(), &sel, &mania_activations());
        assert!(act.locked_value.is_empty());
        assert!(act.fired_src_options.is_empty());
    }

    #[test]
    fn compute_disable_effect_and_needs_reset() {
        // A 'disable' edge: selecting Style=C disables LN-Style=D only.
        let mut acts = Activations::new();
        let mut bucket = ActivationBucket::new();
        bucket.insert(
            "10".to_string(),
            vec![ActivationTarget {
                dst_row_key: "1:3".to_string(),
                dst_option: OptKey::Preset(21),
                effect: ActivationEffect::Disable,
            }],
        );
        acts.insert(1, bucket);
        let groups = mania_groups();
        // LN-Style currently has the soon-disabled option selected.
        let sel = sel_of(&[("1:2", OptKey::Preset(10)), ("1:3", OptKey::Preset(21))]);
        let act = compute_activation_targets(1, &groups, &ExpandedMap::new(), &sel, &acts);
        assert!(act.locked_value.is_empty(), "disable never locks");
        assert!(act.disabled_singles["1:3"].contains(&OptKey::Preset(21)));
        assert!(
            act.needs_reset.contains("1:3"),
            "a row whose selection is disabled must be flagged for reset"
        );
    }

    // Design §5 / §13 scenario 4: a target whose row is not rendered
    // (its sub-table is not expanded) does not engage.
    #[test]
    fn compute_target_skipped_when_row_not_rendered() {
        let groups = vec![
            grp(1, "root", "table", &[(true, 100), (true, 200)]),
            grp(100, "A", "table", &[(true, 101)]),
            grp(101, "RowA", "", &[(false, 20), (false, 21)]),
            grp(200, "B", "table", &[(true, 201)]),
            grp(201, "RowB", "", &[(false, 30), (false, 31)]),
        ];
        // Source = selecting group A itself ('group:100' as the
        // __direct__ selection); target = A's first row → preset 20.
        let mut acts = Activations::new();
        let mut bucket = ActivationBucket::new();
        bucket.insert(
            "group:100".to_string(),
            vec![ActivationTarget {
                dst_row_key: "1:100:101".to_string(),
                dst_option: OptKey::Preset(20),
                effect: ActivationEffect::Select,
            }],
        );
        acts.insert(1, bucket);
        // B selected instead: A's rows are not rendered → no lock.
        let mut expanded = ExpandedMap::new();
        expanded.insert(1, HashSet::from([200]));
        let sel = sel_of(&[("1:__direct__", OptKey::Group(200))]);
        let act = compute_activation_targets(1, &groups, &expanded, &sel, &acts);
        assert!(act.locked_value.is_empty());
        // A selected + expanded: the lock engages.
        let mut expanded = ExpandedMap::new();
        expanded.insert(1, HashSet::from([100]));
        let sel = sel_of(&[("1:__direct__", OptKey::Group(100))]);
        let act = compute_activation_targets(1, &groups, &expanded, &sel, &acts);
        assert_eq!(act.locked_value.get("1:100:101"), Some(&OptKey::Preset(20)));
    }

    // ── run_activation_fixed_point ───────────────────────────────────
    // Design §13 scenario 1 end-to-end: seed fills both rows, the
    // source's seeded value fires the edge, target is forced.
    #[test]
    fn fixed_point_seeds_and_forces() {
        let groups = mania_groups();
        let mut expanded = ExpandedMap::new();
        let mut sel = SelMap::new();
        let out = run_activation_fixed_point(
            1,
            &groups,
            &mut expanded,
            &mut sel,
            &mania_activations(),
            &HashSet::new(),
        );
        assert_eq!(sel.get("1:2"), Some(&OptKey::Preset(10)), "seed: leftmost");
        assert_eq!(
            sel.get("1:3"),
            Some(&OptKey::Preset(20)),
            "activation forces LN-Style=C once Style seeds to C"
        );
        assert!(out.act_rows.contains("1:3"));
        assert_eq!(out.disabled_options["1:3"].len(), 2);
    }

    // Design §13 scenario 2: switching the source re-locks the target
    // to the new value; the previously disabled option is usable again.
    #[test]
    fn fixed_point_switch_source_relocks() {
        let groups = mania_groups();
        let mut expanded = ExpandedMap::new();
        let mut sel = sel_of(&[("1:2", OptKey::Preset(11)), ("1:3", OptKey::Preset(20))]);
        let prev_locked = HashSet::from(["1:3".to_string()]);
        let out = run_activation_fixed_point(
            1,
            &groups,
            &mut expanded,
            &mut sel,
            &mania_activations(),
            &prev_locked,
        );
        assert_eq!(sel.get("1:3"), Some(&OptKey::Preset(21)));
        assert!(out.act_rows.contains("1:3"));
        let dis = &out.disabled_options["1:3"];
        assert!(dis.contains(&OptKey::Preset(20)) && dis.contains(&OptKey::Preset(22)));
    }

    // Shipped release semantics (preset-selector.js:1184 step (b)):
    // when the source stops firing, the target row KEEPS its current
    // selection and merely becomes user-editable again. (The design
    // doc's §6 step 3 sketched resetting to the first option; the
    // shipped code deliberately does not.)
    #[test]
    fn fixed_point_release_keeps_selection() {
        let groups = mania_groups();
        let mut expanded = ExpandedMap::new();
        // Source = S (12, unbound); target still holds the forced C.
        let mut sel = sel_of(&[("1:2", OptKey::Preset(12)), ("1:3", OptKey::Preset(20))]);
        let prev_locked = HashSet::from(["1:3".to_string()]);
        let out = run_activation_fixed_point(
            1,
            &groups,
            &mut expanded,
            &mut sel,
            &mania_activations(),
            &prev_locked,
        );
        assert!(!out.act_rows.contains("1:3"), "row released");
        assert_eq!(
            sel.get("1:3"),
            Some(&OptKey::Preset(20)),
            "released row keeps its selection"
        );
    }

    // needsReset path: the fixed point clears a selection that a
    // 'disable' edge disables, and the seed step refills the first
    // non-disabled option (preset-selector.js:1178 (a2) + (d)).
    #[test]
    fn fixed_point_needs_reset_reseeds_first_enabled() {
        let mut acts = Activations::new();
        let mut bucket = ActivationBucket::new();
        bucket.insert(
            "10".to_string(),
            vec![ActivationTarget {
                dst_row_key: "1:3".to_string(),
                dst_option: OptKey::Preset(21),
                effect: ActivationEffect::Disable,
            }],
        );
        acts.insert(1, bucket);
        let groups = mania_groups();
        let mut expanded = ExpandedMap::new();
        let mut sel = sel_of(&[("1:2", OptKey::Preset(10)), ("1:3", OptKey::Preset(21))]);
        run_activation_fixed_point(1, &groups, &mut expanded, &mut sel, &acts, &HashSet::new());
        assert_eq!(
            sel.get("1:3"),
            Some(&OptKey::Preset(20)),
            "disabled selection cleared, seed refills first enabled option"
        );
    }

    // Mutex + expand derivation: selecting a group option expands it
    // and collapses the owner's other expanded groups; a locked group
    // target behaves the same (fixed-point step (c)).
    #[test]
    fn fixed_point_group_target_mutex_expands() {
        let groups = vec![
            grp(1, "root", "table", &[(true, 2), (true, 3)]),
            grp(2, "Src", "", &[(false, 10), (false, 11)]),
            grp(3, "Dst", "", &[(true, 100), (true, 200)]),
            grp(100, "Sub1", "table", &[(false, 20)]),
            grp(200, "Sub2", "table", &[(false, 21)]),
        ];
        // Source preset 10 forces row "1:3" to group:200.
        let mut acts = Activations::new();
        let mut bucket = ActivationBucket::new();
        bucket.insert(
            "10".to_string(),
            vec![ActivationTarget {
                dst_row_key: "1:3".to_string(),
                dst_option: OptKey::Group(200),
                effect: ActivationEffect::Select,
            }],
        );
        acts.insert(1, bucket);
        let mut expanded = ExpandedMap::new();
        expanded.insert(1, HashSet::from([100])); // Sub1 expanded before
        let mut sel = sel_of(&[("1:2", OptKey::Preset(10)), ("1:3", OptKey::Group(100))]);
        run_activation_fixed_point(1, &groups, &mut expanded, &mut sel, &acts, &HashSet::new());
        assert_eq!(sel.get("1:3"), Some(&OptKey::Group(200)));
        assert_eq!(
            expanded.get(&1),
            Some(&HashSet::from([200])),
            "mutex: forcing group:200 collapses the owner's other group (100)"
        );
    }

    // Design §13 scenario 5: collapse keeps the (now invisible) forced
    // selection harmless; re-expanding re-evaluates and re-locks.
    #[test]
    fn fixed_point_reexpand_relocks() {
        let groups = mania_groups();
        let mut expanded = ExpandedMap::new();
        let mut sel = sel_of(&[("1:2", OptKey::Preset(10)), ("1:3", OptKey::Preset(22))]);
        let out = run_activation_fixed_point(
            1,
            &groups,
            &mut expanded,
            &mut sel,
            &mania_activations(),
            &HashSet::new(),
        );
        assert_eq!(sel.get("1:3"), Some(&OptKey::Preset(20)));
        assert!(out.act_rows.contains("1:3"));
    }

    // ── seed_table_defaults ──────────────────────────────────────────
    // Header-handler restoreExpanded (preset-selector.js:466): stale
    // selections (option no longer in the row) are re-seeded.
    #[test]
    fn seed_defaults_repairs_stale_and_expands() {
        let groups = vec![
            grp(1, "root", "table", &[(false, 10), (true, 100)]),
            grp(100, "child", "table", &[(false, 20), (false, 21)]),
        ];
        let mut expanded = ExpandedMap::new();
        let mut sel = sel_of(&[("1:__direct__", OptKey::Preset(999))]); // stale
        seed_table_defaults(1, &groups, &mut expanded, &mut sel);
        assert_eq!(sel.get("1:__direct__"), Some(&OptKey::Preset(10)));
        // Selecting the group option instead expands the child and
        // seeds its rows.
        let mut expanded = ExpandedMap::new();
        let mut sel = sel_of(&[("1:__direct__", OptKey::Group(100))]);
        seed_table_defaults(1, &groups, &mut expanded, &mut sel);
        assert!(expanded.get(&1).is_some_and(|s| s.contains(&100)));
        assert_eq!(sel.get("1:100:__direct__"), Some(&OptKey::Preset(20)));
    }

    // ── collect_apply_units ──────────────────────────────────────────
    // Backend semantics (preset_applier::collect_units): one root
    // bucket, full-path rowKeys; a group choice recurses by prefix.
    #[test]
    fn apply_units_follow_backend_traversal() {
        let groups = vec![
            grp(1, "root", "table", &[(false, 10), (true, 100)]),
            grp(100, "child", "table", &[(true, 101)]),
            grp(101, "RowA", "", &[(false, 20), (false, 21)]),
        ];
        let mut expanded = ExpandedMap::new();
        expanded.insert(1, HashSet::from([100]));
        let root_sel = sel_of(&[
            ("1:__direct__", OptKey::Group(100)),
            ("1:100:101", OptKey::Preset(21)),
        ]);
        let units = collect_apply_units(1, &groups, &expanded, &root_sel);
        assert_eq!(units.group_ids, HashSet::from([1, 100]));
        assert_eq!(units.preset_ids, HashSet::from([21]));
        // Choosing the direct preset instead: child group not applied.
        let root_sel = sel_of(&[("1:__direct__", OptKey::Preset(10))]);
        let units = collect_apply_units(1, &groups, &expanded, &root_sel);
        assert_eq!(units.group_ids, HashSet::from([1]));
        assert_eq!(units.preset_ids, HashSet::from([10]));
    }

    // ── scope detection ──────────────────────────────────────────────
    // preset-editor.js isScopeTable: a table group contained as an
    // option in another table is not a scope.
    #[test]
    fn scope_detection() {
        let groups = vec![
            grp(1, "root", "table", &[(true, 100)]),
            grp(100, "child", "table", &[(false, 20)]),
            grp(200, "plain", "", &[(true, 300)]),
            grp(300, "intable", "table", &[(false, 30)]),
        ];
        assert!(is_scope_table(1, &groups));
        assert!(!is_scope_table(100, &groups), "nested in a table row");
        assert!(
            is_scope_table(300, &groups),
            "inside a PLAIN group: still a scope (only table ancestry matters)"
        );
    }

    // ── owner resolution ─────────────────────────────────────────────
    #[test]
    fn owner_gid_resolution() {
        let groups = mania_groups();
        assert_eq!(parse_owner_gid("1:3", &groups, 99), 1);
        assert_eq!(parse_owner_gid("1:__direct__", &groups, 99), 1);
        let groups = vec![
            grp(1, "root", "table", &[(true, 100)]),
            grp(100, "child", "table", &[(true, 101)]),
            grp(101, "RowA", "", &[(false, 20)]),
        ];
        assert_eq!(parse_owner_gid("1:100:101", &groups, 99), 100);
        assert_eq!(parse_owner_gid("1:100:__direct__", &groups, 99), 100);
    }

    // ── JSON roundtrip ───────────────────────────────────────────────
    // The persisted format written by the JS set_table_state path:
    // numbers stay numbers, groups are 'group:<gid>', effect omitted
    // for 'select' on the JS side too (it stores the field only when
    // set — our decoder defaults missing effect to Select either way).
    #[test]
    fn activations_json_roundtrip() {
        let v = serde_json::json!({
            "1": {
                "10": [{ "dstRowKey": "1:3", "dstOption": 20 }],
                "group:100": [{ "dstRowKey": "1:3", "dstOption": "group:200", "effect": "disable" }]
            }
        });
        let acts = activations_from_value(&v);
        let bucket = &acts[&1];
        assert_eq!(bucket["10"][0].dst_option, OptKey::Preset(20));
        assert_eq!(bucket["10"][0].effect, ActivationEffect::Select);
        assert_eq!(bucket["group:100"][0].dst_option, OptKey::Group(200));
        assert_eq!(bucket["group:100"][0].effect, ActivationEffect::Disable);
        let back = activations_to_value(&acts);
        assert_eq!(back["1"]["10"][0]["dstOption"], serde_json::json!(20));
        assert_eq!(
            back["1"]["group:100"][0]["dstOption"],
            serde_json::json!("group:200")
        );
        assert_eq!(
            back["1"]["group:100"][0]["effect"],
            serde_json::json!("disable")
        );
    }

    #[test]
    fn sel_and_expanded_json_roundtrip() {
        let sel_v = serde_json::json!({ "1": { "1:2": 10, "1:__direct__": "group:100" } });
        let buckets = sel_buckets_from_value(&sel_v);
        assert_eq!(buckets[&1]["1:2"], OptKey::Preset(10));
        assert_eq!(buckets[&1]["1:__direct__"], OptKey::Group(100));
        assert_eq!(sel_buckets_to_value(&buckets), sel_v);
        let exp_v = serde_json::json!({ "1": [100, 200] });
        let exp = expanded_from_value(&exp_v);
        assert_eq!(exp[&1], HashSet::from([100, 200]));
        assert_eq!(expanded_to_value(&exp), exp_v);
    }
}
