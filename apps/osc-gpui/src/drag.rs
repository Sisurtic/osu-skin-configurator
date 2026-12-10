//! Drag & drop for edit mode — the original's two drag systems,
//! ported as pure planning logic (no GPUI state lives here; the
//! view executes the returned steps through osc-core).
//!
//! 1. The preset tree (preset-list.js's unified drag & drop): one
//!    delegated system for preset and group rows. Zone model, per
//!    the *code* (the file's header comment says 40/20/40, the
//!    handlers use these numbers): upper 25% of a row = insert
//!    before, lower 25% = insert after, middle 50% of a GROUP row
//!    = nest into it. The middle of a preset row counts as
//!    "after" (the drop handler's `before` flag is simply false
//!    there). Cross-parent drops move first (movePreset/moveGroup)
//!    and only then reorder, because `reorderChildren` sorts an
//!    existing child list and cannot adopt items from elsewhere.
//!    Dropping a plain group into table scope (a table group or
//!    one of its rows) goes through the flatten-confirm flow.
//!    Blank list space drops to the root, appended at the end.
//!
//! 2. The operation tables (op-table.js): the drag payload is the
//!    current selection; dropping on a row's upper half inserts
//!    before its anchor, lower half after its last member. Group
//!    MEMBER rows are neither drag sources nor drop targets.

use serde_json::Value;

// ── Payloads (gpui drag values) ────────────────────────────────

/// A dragged edit-tree row (this shell has no multi-select in the
/// tree, so the payload is the single grabbed row).
#[derive(Clone)]
pub struct TreeDrag {
    pub target: Ref,
}

/// A dragged INI-table payload: the member indices carried by
/// the drag (the selection, or the grabbed row alone).
#[derive(Clone)]
pub struct IniDrag {
    pub members: Vec<usize>,
    pub label: String,
}

/// Same, for the unified file table.
#[derive(Clone)]
pub struct FileDrag {
    pub members: Vec<usize>,
    pub label: String,
}

/// Same, for the tint table.
#[derive(Clone)]
pub struct TintDrag {
    pub members: Vec<usize>,
    pub label: String,
}

/// Same, for the layer-stack table (whole stacks).
#[derive(Clone)]
pub struct LayerDrag {
    pub members: Vec<usize>,
    pub label: String,
}

/// Same, for the layer sub-list. Members are REAL array indices
/// — the sub-list renders in array order, unlike the
/// sequence-grouped outer tables.
#[derive(Clone)]
pub struct LayerRowDrag {
    pub members: Vec<usize>,
    pub label: String,
}

/// A child reference in the tree (mirrors the scan JSON's
/// `{type, id}` children entries and osc-core's `ChildRef`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Ref {
    pub group: bool,
    pub id: i64,
}

impl Ref {
    pub fn preset(id: i64) -> Self {
        Ref { group: false, id }
    }
    pub fn group(id: i64) -> Self {
        Ref { group: true, id }
    }
    fn from_json(c: &Value) -> Option<Self> {
        let id = c["id"].as_i64()?;
        match c["type"].as_str() {
            Some("preset") => Some(Ref::preset(id)),
            Some("group") => Some(Ref::group(id)),
            _ => None,
        }
    }
    pub fn to_core(self) -> osc_core::preset_manager::ChildRef {
        osc_core::preset_manager::ChildRef {
            kind: if self.group { "group" } else { "preset" }.to_string(),
            id: self.id,
        }
    }
}

// ── Hint claiming ─────────────────────────────────────────────

/// gpui 0.2.2's `Interactivity::on_drag_move` (div.rs) fires the
/// listener for EVERY element that registered one whenever a drag
/// of that type is active — capture phase, in paint order, with
/// NO hitbox/hover test. A hint-claiming handler must therefore
/// check itself whether the pointer is inside its own element's
/// bounds; without this guard every claimant overwrites the
/// shared hint on every mouse-move and the last-painted one wins
/// (for the tree that was the delete zone, painted after the
/// list, so row drops were always discarded — see PREP2.md
/// 「修复：预设拖拽排序」). Bounds are (x, y, w, h), the point is
/// (px, py), all in window coordinates; the far edges are
/// exclusive, matching `Bounds::contains`.
pub fn pointer_inside(x: f32, y: f32, w: f32, h: f32, px: f32, py: f32) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

// ── Zone model ─────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    Before,
    Nest,
    After,
}

/// preset-list.js dragover/drop zone split. `rel_y` is the
/// pointer's offset from the row's top, `height` the row height.
pub fn zone_of(rel_y: f32, height: f32, is_group_row: bool) -> Zone {
    if height <= 0. {
        return Zone::After;
    }
    if rel_y < height * 0.25 {
        Zone::Before
    } else if rel_y > height * 0.75 {
        Zone::After
    } else if is_group_row {
        Zone::Nest
    } else {
        // Middle of a preset row: the original's `before` flag is
        // false, so the drop line shown is "after" and the insert
        // lands after the row.
        Zone::After
    }
}

// ── Tree data helpers (over the scan JSON) ────────────────────

fn group<'a>(data: &'a Value, id: i64) -> Option<&'a Value> {
    data["groups"]
        .as_array()?
        .iter()
        .find(|g| g["id"].as_i64() == Some(id))
}

pub fn is_table(data: &Value, group_id: i64) -> bool {
    group(data, group_id).and_then(|g| g["type"].as_str()) == Some("table")
}

/// The children of a parent (`None` = root), in stored order.
pub fn children_of(data: &Value, parent: Option<i64>) -> Vec<Ref> {
    let arr = match parent {
        None => data["rootChildren"].as_array(),
        Some(pid) => group(data, pid).and_then(|g| g["children"].as_array()),
    };
    arr.map(|a| a.iter().filter_map(Ref::from_json).collect())
        .unwrap_or_default()
}

/// The parent group of a child (`None` = root, `Some(None)` is
/// impossible; unknown items yield `None` too — callers only ask
/// about refs taken from the data itself).
pub fn parent_of(data: &Value, child: Ref) -> Option<i64> {
    if children_of(data, None).contains(&child) {
        return None;
    }
    if let Some(groups) = data["groups"].as_array() {
        for g in groups {
            if let Some(gid) = g["id"].as_i64() {
                if children_of(data, Some(gid)).contains(&child) {
                    return Some(gid);
                }
            }
        }
    }
    None
}

/// preset-list.js `isDescendantOfGroup`: is `target` inside
/// `ancestor`'s subtree?
pub fn is_descendant(data: &Value, ancestor: i64, target: i64) -> bool {
    for c in children_of(data, Some(ancestor)) {
        if c.group {
            if c.id == target || is_descendant(data, c.id, target) {
                return true;
            }
        }
    }
    false
}

/// preset-list.js `isPlainRowInTable`: a plain (non-table) group
/// whose parent is a table group — already the one allowed plain
/// level inside table scope.
pub fn is_plain_row_in_table(data: &Value, group_id: i64) -> bool {
    let Some(g) = group(data, group_id) else {
        return false;
    };
    if g["type"].as_str() == Some("table") {
        return false;
    }
    match parent_of(data, Ref::group(group_id)) {
        Some(pid) => is_table(data, pid),
        None => false,
    }
}

/// preset-list.js `hasNestedSubGroups`: any DIRECT plain
/// (non-table) sub-group.
pub fn has_nested_subgroups(data: &Value, group_id: i64) -> bool {
    children_of(data, Some(group_id))
        .iter()
        .any(|c| c.group && !is_table(data, c.id))
}

/// preset-list.js `needsFlattenBeforeNest`: placing the plain
/// group `child_id` under `parent_id` requires flattening the
/// child's own plain sub-groups first, because the destination
/// is in table scope (a table, or a plain row of one).
pub fn needs_flatten_before_nest(data: &Value, parent_id: i64, child_id: i64) -> bool {
    let Some(child) = group(data, child_id) else {
        return false;
    };
    if child["type"].as_str() == Some("table") {
        return false;
    }
    if !has_nested_subgroups(data, child_id) {
        return false;
    }
    if group(data, parent_id).is_none() {
        return false;
    }
    is_table(data, parent_id) || is_plain_row_in_table(data, parent_id)
}

// ── Drop planning ─────────────────────────────────────────────

/// One executable step of a drop, run in order by the view
/// through osc-core. `ReorderAt` / `RootAppend` compute their
/// final order from a FRESH scan at execution time (the original
/// refreshes state between the move phase and the reorder).
#[derive(Clone, PartialEq, Debug)]
pub enum DragStep {
    FlattenSubgroups(i64),
    MovePreset {
        id: i64,
        parent: Option<i64>,
    },
    MoveGroup {
        id: i64,
        parent: Option<i64>,
    },
    /// Nest-into-row composite: flatten the group, move each of
    /// its (post-flatten) children into `parent`, delete the
    /// emptied shell.
    HoistGroup {
        id: i64,
        parent: Option<i64>,
    },
    /// Line-drop-into-row composite: `HoistGroup`, then reorder
    /// `parent`'s children so the hoisted block lands at the
    /// target row's position.
    HoistReorder {
        id: i64,
        parent: Option<i64>,
        target: Ref,
        before: bool,
    },
    /// Reorder `parent`'s children so `drag` lands before/after
    /// `target` (order computed from fresh data).
    ReorderAt {
        parent: Option<i64>,
        target: Ref,
        before: bool,
        drag: Ref,
    },
    /// Move-to-root ordering: root children minus `drag`, with
    /// `drag` appended at the end.
    RootAppend(Ref),
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct DropOutcome {
    /// The flatten-confirm dialog must be shown first; the steps
    /// run only if the user confirms.
    pub confirm_flatten: bool,
    pub steps: Vec<DragStep>,
}

impl DropOutcome {
    fn none() -> Self {
        DropOutcome::default()
    }
    fn plain(steps: Vec<DragStep>) -> Self {
        DropOutcome {
            confirm_flatten: false,
            steps,
        }
    }
}

pub enum TreeTarget {
    Row { target: Ref, zone: Zone },
    RootBlank,
}

fn move_step(r: Ref, parent: Option<i64>) -> DragStep {
    if r.group {
        DragStep::MoveGroup { id: r.id, parent }
    } else {
        DragStep::MovePreset { id: r.id, parent }
    }
}

/// The full drop decision for the edit tree, mirroring
/// preset-list.js's drop handler branch by branch.
pub fn plan_tree_drop(data: &Value, drag: Ref, target: TreeTarget) -> DropOutcome {
    match target {
        TreeTarget::RootBlank => {
            // Move to root (if not already there), then root
            // order = the rest + the dragged item at the end.
            let mut steps = Vec::new();
            if parent_of(data, drag).is_some() {
                steps.push(move_step(drag, None));
            }
            steps.push(DragStep::RootAppend(drag));
            DropOutcome::plain(steps)
        }
        TreeTarget::Row { target, zone } => match zone {
            Zone::Nest => plan_nest(data, drag, target),
            Zone::Before => plan_line(data, drag, target, true),
            Zone::After => plan_line(data, drag, target, false),
        },
    }
}

fn plan_nest(data: &Value, drag: Ref, target: Ref) -> DropOutcome {
    // Nest is only produced for group rows.
    let target_gid = target.id;
    if drag == target {
        return DropOutcome::none(); // dropped onto itself
    }
    if drag.group && is_descendant(data, drag.id, target_gid) {
        return DropOutcome::none(); // the original's move loop skips these
    }
    let into_table_row = drag.group && is_plain_row_in_table(data, target_gid);
    let needs_flatten = drag.group && needs_flatten_before_nest(data, target_gid, drag.id);
    if into_table_row || needs_flatten {
        if is_table(data, target_gid) {
            // Into the table itself: the dragged group becomes a
            // row (one legal level); only ITS nested plain
            // sub-groups are flattened, the shell is kept.
            let mut steps = Vec::new();
            if has_nested_subgroups(data, drag.id) {
                steps.push(DragStep::FlattenSubgroups(drag.id));
            }
            steps.push(DragStep::MoveGroup {
                id: drag.id,
                parent: Some(target_gid),
            });
            return DropOutcome {
                confirm_flatten: true,
                steps,
            };
        }
        // Into a plain row of a table: hoist the group's contents
        // into the row, delete the shell.
        return DropOutcome {
            confirm_flatten: true,
            steps: vec![DragStep::HoistGroup {
                id: drag.id,
                parent: Some(target_gid),
            }],
        };
    }
    DropOutcome::plain(vec![move_step(drag, Some(target_gid))])
}

fn plan_line(data: &Value, drag: Ref, target: Ref, before: bool) -> DropOutcome {
    if drag == target {
        return DropOutcome::none();
    }
    let parent = parent_of(data, target);
    if drag.group {
        // Never land a group inside its own subtree (the
        // original's dragover guard covers group headers; core
        // would reject the move anyway).
        if parent == Some(drag.id) || parent.map_or(false, |p| is_descendant(data, drag.id, p)) {
            return DropOutcome::none();
        }
    }
    let children = children_of(data, parent);
    let already_here = children.contains(&drag);
    let mut steps = Vec::new();
    let mut confirm = false;
    if !already_here {
        // Cross-parent: the flatten check lives inside this
        // branch in the original (same-parent reorders skip it).
        let into_table_row = drag.group && parent.map_or(false, |p| is_plain_row_in_table(data, p));
        let need_flatten =
            drag.group && parent.map_or(false, |p| needs_flatten_before_nest(data, p, drag.id));
        if into_table_row || need_flatten {
            confirm = true;
            if need_flatten {
                steps.push(DragStep::FlattenSubgroups(drag.id));
            }
            if into_table_row {
                steps.push(DragStep::HoistReorder {
                    id: drag.id,
                    parent,
                    target,
                    before,
                });
                return DropOutcome {
                    confirm_flatten: confirm,
                    steps,
                };
            }
            steps.push(move_step(drag, parent));
        } else {
            steps.push(move_step(drag, parent));
        }
    }
    steps.push(DragStep::ReorderAt {
        parent,
        target,
        before,
        drag,
    });
    DropOutcome {
        confirm_flatten: confirm,
        steps,
    }
}

/// The final ordering for a `ReorderAt` step, computed against
/// fresh data (the original re-reads the children after the move
/// phase). `None` = nothing to do (dragged item or target gone,
/// or the order already matches).
pub fn reorder_order(
    data: &Value,
    parent: Option<i64>,
    target: Ref,
    before: bool,
    drag: Ref,
) -> Option<Vec<Ref>> {
    let children = children_of(data, parent);
    if !children.contains(&drag) {
        return None;
    }
    let depleted: Vec<Ref> = children.iter().copied().filter(|c| *c != drag).collect();
    let idx = depleted.iter().position(|c| *c == target)?;
    let insert = if before { idx } else { idx + 1 };
    let mut order = Vec::with_capacity(children.len());
    order.extend_from_slice(&depleted[..insert]);
    order.push(drag);
    order.extend_from_slice(&depleted[insert..]);
    if order == children {
        None
    } else {
        Some(order)
    }
}

/// The final ordering for a `RootAppend` step, against fresh data.
pub fn root_append_order(data: &Value, drag: Ref) -> Option<Vec<Ref>> {
    let children = children_of(data, None);
    if !children.contains(&drag) {
        return None;
    }
    let mut order: Vec<Ref> = children.iter().copied().filter(|c| *c != drag).collect();
    order.push(drag);
    if order == children {
        None
    } else {
        Some(order)
    }
}

// ── Operation-table planning ──────────────────────────────────

/// op-table.js drop-to-reorder: the insert position (in original
/// indices) for dropping `payload` on a row. Upper half → before
/// the row's anchor; lower half → after its last member. `None`
/// when the drop is a no-op (the anchor is inside the payload).
pub fn plan_op_reorder(
    payload: &[usize],
    anchor: usize,
    anchor_members_len: usize,
    before: bool,
) -> Option<usize> {
    if payload.is_empty() || payload.contains(&anchor) {
        return None;
    }
    Some(if before {
        anchor
    } else {
        anchor + anchor_members_len
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Root: preset 1, group 10 (plain; children preset 2, group
    /// 11 (plain; child preset 3)), group 20 (table; children:
    /// group 21 (plain row; child preset 4), preset 5).
    fn data() -> Value {
        json!({
            "rootChildren": [
                { "type": "preset", "id": 1 },
                { "type": "group", "id": 10 },
                { "type": "group", "id": 20 }
            ],
            "groups": [
                { "id": 10, "type": "normal", "children": [
                    { "type": "preset", "id": 2 },
                    { "type": "group", "id": 11 }
                ]},
                { "id": 11, "type": "normal", "children": [
                    { "type": "preset", "id": 3 }
                ]},
                { "id": 20, "type": "table", "children": [
                    { "type": "group", "id": 21 },
                    { "type": "preset", "id": 5 }
                ]},
                { "id": 21, "type": "normal", "children": [
                    { "type": "preset", "id": 4 }
                ]}
            ],
            "presets": []
        })
    }

    #[test]
    fn zone_split_quarter_half_quarter() {
        // Group rows: middle is nest.
        assert_eq!(zone_of(10., 100., true), Zone::Before);
        assert_eq!(zone_of(24.9, 100., true), Zone::Before);
        assert_eq!(zone_of(25., 100., true), Zone::Nest);
        assert_eq!(zone_of(50., 100., true), Zone::Nest);
        assert_eq!(zone_of(75., 100., true), Zone::Nest);
        assert_eq!(zone_of(75.1, 100., true), Zone::After);
        // Preset rows: middle counts as after.
        assert_eq!(zone_of(10., 100., false), Zone::Before);
        assert_eq!(zone_of(50., 100., false), Zone::After);
        assert_eq!(zone_of(90., 100., false), Zone::After);
    }

    #[test]
    fn reorder_same_parent() {
        let d = data();
        let out = plan_tree_drop(
            &d,
            Ref::preset(1),
            TreeTarget::Row {
                target: Ref::group(20),
                zone: Zone::After,
            },
        );
        assert!(!out.confirm_flatten);
        assert_eq!(
            out.steps,
            vec![DragStep::ReorderAt {
                parent: None,
                target: Ref::group(20),
                before: false,
                drag: Ref::preset(1),
            }]
        );
        // And the fresh-data order computation lands it at the end.
        let order = reorder_order(&d, None, Ref::group(20), false, Ref::preset(1)).unwrap();
        assert_eq!(order, vec![Ref::group(10), Ref::group(20), Ref::preset(1)]);
    }

    #[test]
    fn reorder_onto_self_is_noop() {
        let d = data();
        let out = plan_tree_drop(
            &d,
            Ref::preset(1),
            TreeTarget::Row {
                target: Ref::preset(1),
                zone: Zone::Before,
            },
        );
        assert_eq!(out, DropOutcome::none());
    }

    #[test]
    fn reorder_cross_parent_moves_first() {
        let d = data();
        let out = plan_tree_drop(
            &d,
            Ref::preset(3),
            TreeTarget::Row {
                target: Ref::preset(1),
                zone: Zone::Before,
            },
        );
        assert_eq!(
            out.steps,
            vec![
                DragStep::MovePreset {
                    id: 3,
                    parent: None
                },
                DragStep::ReorderAt {
                    parent: None,
                    target: Ref::preset(1),
                    before: true,
                    drag: Ref::preset(3),
                },
            ]
        );
    }

    #[test]
    fn nest_preset_into_group() {
        let d = data();
        let out = plan_tree_drop(
            &d,
            Ref::preset(1),
            TreeTarget::Row {
                target: Ref::group(10),
                zone: Zone::Nest,
            },
        );
        assert_eq!(
            out.steps,
            vec![DragStep::MovePreset {
                id: 1,
                parent: Some(10)
            }]
        );
    }

    #[test]
    fn nest_group_into_own_descendant_is_noop() {
        let d = data();
        let out = plan_tree_drop(
            &d,
            Ref::group(10),
            TreeTarget::Row {
                target: Ref::group(11),
                zone: Zone::Nest,
            },
        );
        assert_eq!(out, DropOutcome::none());
    }

    #[test]
    fn line_drop_group_before_own_child_is_noop() {
        let d = data();
        // Dropping group 10 before preset 3 (which lives inside
        // group 11 inside group 10) must not move it into itself.
        let out = plan_tree_drop(
            &d,
            Ref::group(10),
            TreeTarget::Row {
                target: Ref::preset(3),
                zone: Zone::Before,
            },
        );
        assert_eq!(out, DropOutcome::none());
    }

    #[test]
    fn nest_group_into_table_row_needs_confirm_and_hoists() {
        let d = data();
        // Group 10 (plain) nested onto group 21 (a plain row of
        // table 20): hoisted into the row, shell deleted.
        let out = plan_tree_drop(
            &d,
            Ref::group(10),
            TreeTarget::Row {
                target: Ref::group(21),
                zone: Zone::Nest,
            },
        );
        assert!(out.confirm_flatten);
        assert_eq!(
            out.steps,
            vec![DragStep::HoistGroup {
                id: 10,
                parent: Some(21)
            }]
        );
    }

    #[test]
    fn nest_group_with_subgroups_into_table_flattens_keeps_shell() {
        let d = data();
        // Group 10 has plain sub-group 11; nesting it into table
        // 20 keeps the shell as a row but flattens 11 first.
        let out = plan_tree_drop(
            &d,
            Ref::group(10),
            TreeTarget::Row {
                target: Ref::group(20),
                zone: Zone::Nest,
            },
        );
        assert!(out.confirm_flatten);
        assert_eq!(
            out.steps,
            vec![
                DragStep::FlattenSubgroups(10),
                DragStep::MoveGroup {
                    id: 10,
                    parent: Some(20)
                },
            ]
        );
    }

    #[test]
    fn root_blank_moves_and_appends() {
        let d = data();
        let out = plan_tree_drop(&d, Ref::preset(3), TreeTarget::RootBlank);
        assert_eq!(
            out.steps,
            vec![
                DragStep::MovePreset {
                    id: 3,
                    parent: None
                },
                DragStep::RootAppend(Ref::preset(3)),
            ]
        );
        // Already at root: no move step, just the append order.
        let out = plan_tree_drop(&d, Ref::preset(1), TreeTarget::RootBlank);
        assert_eq!(out.steps, vec![DragStep::RootAppend(Ref::preset(1))]);
        let order = root_append_order(&d, Ref::preset(1)).unwrap();
        assert_eq!(order, vec![Ref::group(10), Ref::group(20), Ref::preset(1)]);
    }

    /// A flat root of presets only: 1, 2, 3.
    fn flat_data() -> Value {
        json!({
            "rootChildren": [
                { "type": "preset", "id": 1 },
                { "type": "preset", "id": 2 },
                { "type": "preset", "id": 3 }
            ],
            "groups": [],
            "presets": []
        })
    }

    #[test]
    fn preset_before_preset_same_parent() {
        let d = flat_data();
        let out = plan_tree_drop(
            &d,
            Ref::preset(3),
            TreeTarget::Row {
                target: Ref::preset(1),
                zone: Zone::Before,
            },
        );
        assert!(!out.confirm_flatten);
        assert_eq!(
            out.steps,
            vec![DragStep::ReorderAt {
                parent: None,
                target: Ref::preset(1),
                before: true,
                drag: Ref::preset(3),
            }]
        );
        let order = reorder_order(&d, None, Ref::preset(1), true, Ref::preset(3)).unwrap();
        assert_eq!(order, vec![Ref::preset(3), Ref::preset(1), Ref::preset(2)]);
    }

    #[test]
    fn preset_after_preset_same_parent() {
        let d = flat_data();
        let out = plan_tree_drop(
            &d,
            Ref::preset(1),
            TreeTarget::Row {
                target: Ref::preset(2),
                zone: Zone::After,
            },
        );
        assert_eq!(
            out.steps,
            vec![DragStep::ReorderAt {
                parent: None,
                target: Ref::preset(2),
                before: false,
                drag: Ref::preset(1),
            }]
        );
        let order = reorder_order(&d, None, Ref::preset(2), false, Ref::preset(1)).unwrap();
        assert_eq!(order, vec![Ref::preset(2), Ref::preset(1), Ref::preset(3)]);
    }

    #[test]
    fn pointer_inside_claim_guard() {
        // Row box (10, 20) size 100×24.
        assert!(pointer_inside(10., 20., 100., 24., 10., 20.));
        assert!(pointer_inside(10., 20., 100., 24., 60., 32.));
        assert!(pointer_inside(10., 20., 100., 24., 109.9, 43.9));
        // Outside on each side, and the exclusive far edges.
        assert!(!pointer_inside(10., 20., 100., 24., 9.9, 32.));
        assert!(!pointer_inside(10., 20., 100., 24., 110., 32.));
        assert!(!pointer_inside(10., 20., 100., 24., 60., 19.9));
        assert!(!pointer_inside(10., 20., 100., 24., 60., 44.));
    }

    #[test]
    fn op_reorder_positions() {
        // Before the anchor row.
        assert_eq!(plan_op_reorder(&[0], 3, 1, true), Some(3));
        // After a group header = past its last member.
        assert_eq!(plan_op_reorder(&[0], 3, 4, false), Some(7));
        // Anchor inside the payload → no-op.
        assert_eq!(plan_op_reorder(&[2, 3], 3, 1, true), None);
        assert_eq!(plan_op_reorder(&[], 3, 1, true), None);
    }
}
