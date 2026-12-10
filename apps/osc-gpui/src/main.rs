#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! osu! Skin Configurator — GPUI shell, milestone 1 (use mode only).
//!
//! Startup mirrors the Tauri app's boot order (PREP.md §1.7 item 11):
//! migrate config → load config → init i18n → resolve osu! path
//! (config value, else auto-detect) → scan skins → preselect last skin.
//!
//! Scope of the first milestones: skin list, preset/group tree,
//! preset selection, apply (single / multiple / group) with text
//! status feedback.
//!
//! Edit-mode milestone (phase 1): the mode toggle and Ctrl+E enter a
//! real edit mode — sidebar becomes the current-skin header + preset
//! tree + bottom actions (preset-list.js), the main area becomes the
//! five-tab editor (preset-editor.js). Phase 1 covers structure
//! editing (create / delete; reordering is drag-only in the
//! original and lands with the phase-4 drag work), the basic
//! fields (name / description / preview path) and the full save path
//! through osc-core, with the original's unsaved-changes guard. The
//! four action tabs list existing actions read-only; editing them is
//! a later phase (see PREP2.md, edit-mode section). Drag reordering
//! (edit tree + the INI/file op tables) landed ahead of phase 4 —
//! see drag.rs and PREP2.md's drag section.
//!
//! Preview milestone: the right panel is a real preview — hovering a
//! preset row, group header, table chip or table label shows that
//! target's name/description/image (or sequence) plus its colour-
//! variable rows, and leaving restores the selected preset's preview
//! after the original's 1s delay. Decoding is async and LRU-cached;
//! see `preview.rs`.
//!
//! Row-activation milestone: table groups render their real table
//! (label + option chips) when active, and the activation recompute
//! lives in `osc_core::row_activation` (a port of the frontend's
//! preset-selector.js engine) — locked rows show the original
//! activated/source/disabled chip states and cannot be clicked, and
//! applying includes the active table groups exactly as the original
//! did (loose presets minus the ones the groups cover).

mod assets;
mod color_pop;
mod drag;
mod file_dialog;
mod ini_defs;
mod op_edit;
mod preview;
mod ui_text;
mod window_native;

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use drag::{
    plan_op_reorder, plan_tree_drop, reorder_order, root_append_order, DragStep, DropOutcome,
    FileDrag, IniDrag, LayerDrag, LayerRowDrag, Ref as DragRef, TintDrag, TreeDrag, TreeTarget,
    Zone,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, img, point, px, relative, size, svg, uniform_list, App, AppContext, Application,
    Bounds, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, ParentElement, Pixels, Point, RenderImage, ScrollHandle, Size,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    v_virtual_list, Root, Theme, ThemeMode, VirtualListScrollHandle,
};
use osc_core::row_activation::{
    self, ActivationEffect, ActivationTarget, Activations, ExpandedMap, OptKey, SelBuckets,
};
use osc_core::skin_scanner::SkinInfo;
use osc_core::{config_store, i18n, osu_path, preset_applier, skin_scanner};
use preview::{PreviewTarget, VarRow};
use serde_json::Value;

/// App identifier — must stay identical to the Tauri app's
/// `tauri.conf.json` identifier so the config directories resolve to the
/// same place and existing users keep their config.json (PREP.md §4.5).
const APP_IDENTIFIER: &str = "com.citrusis.osu-skin-configurator";

/// Directory Tauri's `app_config_dir()` resolved to (the *old* config
/// location, source of the one-time migration).
fn legacy_config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(APP_IDENTIFIER)
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(APP_IDENTIFIER)
    }
}

/// Directory Tauri's `app_local_data_dir()` resolved to (the current
/// config location, where config.json lives).
fn data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(APP_IDENTIFIER)
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(APP_IDENTIFIER)
    }
}

/// Everything prepared before the window opens, handed to the root view.
struct Startup {
    config_dir: PathBuf,
    cfg: config_store::Config,
}

/// Use/edit mode (app.js `appMode`).
#[derive(Clone, Copy, PartialEq)]
enum AppMode {
    Use,
    Edit,
}

/// What the editor is editing (preset-editor.js `editData.kind`,
/// plus the `'__new__'` sentinel for an unsaved preset).
#[derive(Clone, PartialEq)]
enum EditTarget {
    None,
    New,
    Preset(i64),
    Group(i64),
}

/// Editor tabs (preset-editor.js: basic / ini / files / tint / layer).
#[derive(Clone, Copy, PartialEq)]
enum EditTab {
    Basic,
    Ini,
    Files,
    Tint,
    Layer,
}

/// One row of the edit-mode preset tree (preset-list.js renders the
/// same flattened walk of rootChildren + groups).
#[derive(Clone)]
struct EditRow {
    target: EditTarget, // Preset | Group only
    depth: usize,
    name: String,
    is_table: bool,
    count: usize,
    collapsed: bool,
}

/// What a tree drag is hovering: a row (with its zone) or the
/// list's blank space (drop to root).
#[derive(Clone, Copy)]
enum TreeDropHint {
    Row { target: DragRef, zone: Zone },
    Root,
    DeleteZone,
}

/// The drag ghost view (gpui's `on_drag` renders this entity
/// following the cursor). The original's HTML5 drag image is a
/// snapshot of the dragged row(s); this is the close equivalent:
/// a small chip carrying the row's name, slightly transparent.
struct DragGhostView {
    label: String,
    hue: f32,
}

impl gpui::Render for DragGhostView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .max_w(px(240.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(bg_tertiary())
            .border_1()
            .border_color(accent_dim(self.hue))
            .shadow_lg()
            .opacity(0.9)
            .child(
                div()
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(accent(self.hue)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(text_primary())
                    .child(self.label.clone()),
            )
    }
}

/// `on_drag` ghost constructor shared by every drag source.
fn drag_ghost<T: Clone>(
    label: String,
    hue: f32,
) -> impl Fn(&T, Point<Pixels>, &mut Window, &mut App) -> Entity<DragGhostView> {
    move |_value, _offset, _window, cx| {
        let label = label.clone();
        cx.new(|_| DragGhostView { label, hue })
    }
}

/// A navigation the unsaved-changes guard may have to ask about
/// first (preset-list.js `confirmSwitchIfDirty`; the app.js mode
/// switch has the same three-way dialog).
#[derive(Clone)]
enum PendingNav {
    Select(EditTarget),
    NewPreset { parent: Option<i64> },
    ExitToUse,
}

/// View-level modal (the original's dialogs): the new-group name
/// prompt, the unsaved-changes guard, the preset delete confirm.
enum Modal {
    NamePrompt {
        table: bool,
        input: Entity<InputState>,
    },
    ConfirmDirty {
        pending: PendingNav,
    },
    ConfirmDeletePreset {
        id: i64,
        name: String,
    },
    /// The tree drop's flatten-confirm (preset-list.js
    /// `group.flattenConfirm`): the planned steps run only on
    /// confirm; cancelling drops them unexecuted.
    ConfirmFlatten {
        steps: Vec<DragStep>,
    },
    /// Sequence frame-rate prompt (preview-upload.js `promptFps`,
    /// minus its live frame-cycling preview). The frames apply
    /// only on confirm: cancelling a fresh sequence pick leaves
    /// the preview untouched, like the original.
    FpsPrompt {
        input: Entity<InputState>,
        frames: Vec<String>,
    },
    /// ColumnStart centering prompt (ini-editor.js
    /// `promptCenterValues`): ratio / ColumnWidth / ColumnSpacing,
    /// all pre-filled and all required. `ix` is the skinIni index
    /// of the ColumnStart entry being centered.
    CenterPrompt {
        inputs: Vec<Entity<InputState>>,
        ix: usize,
    },
    /// Layer property popover (layer-editor.js `.layer-props-pop`):
    /// 9-grid alignment + opacity/offset numeric inputs for one
    /// layer of the selected stack.
    LayerProps {
        layer_ix: usize,
        inputs: Vec<Entity<InputState>>,
    },
}

/// Run one planned drag step (drag.rs) through osc-core. The
/// composite steps re-scan between their phases, mirroring the
/// original's refresh-then-continue drop handler.
fn execute_drag_step(sp: &str, step: &DragStep) -> Result<(), String> {
    use osc_core::preset_manager as pm;
    match step {
        DragStep::FlattenSubgroups(id) => pm::flatten_group_subgroups(sp, *id),
        DragStep::MovePreset { id, parent } => pm::move_preset(sp, *id, *parent, None),
        DragStep::MoveGroup { id, parent } => pm::move_group(sp, *id, *parent, None),
        DragStep::HoistGroup { id, parent } => hoist_group(sp, *id, *parent, None),
        DragStep::HoistReorder {
            id,
            parent,
            target,
            before,
        } => hoist_group(sp, *id, *parent, Some((*target, *before))),
        DragStep::ReorderAt {
            parent,
            target,
            before,
            drag,
        } => {
            let data = pm::scan_skin(sp);
            match reorder_order(&data, *parent, *target, *before, *drag) {
                Some(order) => {
                    let order: Vec<pm::ChildRef> = order.iter().map(|r| r.to_core()).collect();
                    pm::reorder_children(sp, *parent, order)
                }
                None => Ok(()),
            }
        }
        DragStep::RootAppend(drag) => {
            let data = pm::scan_skin(sp);
            match root_append_order(&data, *drag) {
                Some(order) => {
                    let order: Vec<pm::ChildRef> = order.iter().map(|r| r.to_core()).collect();
                    pm::reorder_children(sp, None, order)
                }
                None => Ok(()),
            }
        }
    }
}

/// Hoist a plain group's contents into `parent` and delete the
/// emptied shell (preset-list.js's flatten-into-row sequence:
/// flatten internal sub-groups → move every child over → remove
/// the shell). With `reorder`, the hoisted block is then placed
/// at the target row's position inside `parent`.
fn hoist_group(
    sp: &str,
    id: i64,
    parent: Option<i64>,
    reorder: Option<(DragRef, bool)>,
) -> Result<(), String> {
    use osc_core::preset_manager as pm;
    pm::flatten_group_subgroups(sp, id)?;
    let data = pm::scan_skin(sp);
    let children = drag::children_of(&data, Some(id));
    for c in &children {
        match c.group {
            true => pm::move_group(sp, c.id, parent, None)?,
            false => pm::move_preset(sp, c.id, parent, None)?,
        }
    }
    pm::remove_group(sp, id)?;
    if let Some((target, before)) = reorder {
        if !children.is_empty() {
            let data = pm::scan_skin(sp);
            let siblings = drag::children_of(&data, parent);
            let hoisted: HashSet<DragRef> = children.iter().copied().collect();
            let depleted: Vec<DragRef> = siblings
                .iter()
                .copied()
                .filter(|c| !hoisted.contains(c))
                .collect();
            if let Some(idx) = depleted.iter().position(|c| *c == target) {
                let insert = if before { idx } else { idx + 1 };
                let mut order = Vec::with_capacity(siblings.len());
                order.extend_from_slice(&depleted[..insert]);
                order.extend_from_slice(&children);
                order.extend_from_slice(&depleted[insert..]);
                if order != siblings {
                    let core_order: Vec<pm::ChildRef> = order.iter().map(|r| r.to_core()).collect();
                    pm::reorder_children(sp, parent, core_order)?;
                }
            }
        }
    }
    Ok(())
}

/// The five empty action arrays (preset-editor.js `emptyActions()`).
fn empty_actions() -> Value {
    serde_json::json!({
        "skinIni": [], "fileCopies": [], "fileDeletes": [],
        "fileTints": [], "fileLayers": []
    })
}

/// Display label of a sequence group header (file-copy-editor.js
/// `seqGroupLabel`): base name + the LAST frame's number in the
/// group's own style + the first name's remaining suffix.
fn seq_group_label(first_name: &str, last_name: &str) -> String {
    let base_name = op_edit::path_basename(first_name);
    let Some(f0) = op_edit::parse_frame(&base_name) else {
        return base_name;
    };
    let last_idx = op_edit::parse_frame(&op_edit::path_basename(last_name))
        .map(|f| f.index)
        .unwrap_or(f0.index);
    let skip = f0.base.len()
        + if f0.style == "-" {
            f0.index.to_string().len() + 1
        } else {
            f0.index.to_string().len()
        };
    let ext = base_name.get(skip..).unwrap_or("");
    if f0.style == "-" {
        format!("{}-{}{}", f0.base, last_idx, ext)
    } else {
        format!("{}{}{}", f0.base, last_idx, ext)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum OpTagKind {
    Default,
    Accent,
    Danger,
    Group,
}

/// `.tag` (components.css): 11px/500 pill. Variants map to the
/// accent / danger / group-tag colour pairs.
fn op_tag(label: String, kind: OpTagKind, hue: f32) -> gpui::Div {
    let (bg, fg) = match kind {
        OpTagKind::Default => (bg_secondary(), text_secondary()),
        OpTagKind::Accent => (accent_bg(hue), accent(hue)),
        OpTagKind::Danger => (danger_bg(), danger()),
        OpTagKind::Group => (hsla(hue + 60., 60., 60., 0.10), hsl(hue + 60., 60., 75.)),
    };
    div()
        .flex_none()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(10.))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .bg(bg)
        .text_color(fg)
        .child(label)
}

/// `.toggle` visual (components.css): 40×22 track; the knob is
/// 16px/accent-track when on, 12px/border-coloured when off.
fn op_toggle_visual(on: bool, hue: f32, _disabled: bool) -> gpui::Div {
    let (kw, kh, kx, ky, kbg) = if on {
        (16., 16., 20., 2., bg_primary())
    } else {
        (12., 12., 4., 4., border_color())
    };
    div()
        .relative()
        .flex_none()
        .w(px(40.))
        .h(px(22.))
        .rounded(px(11.))
        .border_1()
        .border_color(border_color())
        .bg(if on { accent(hue) } else { bg_primary() })
        .child(
            div()
                .absolute()
                .left(px(kx))
                .top(px(ky))
                .w(px(kw))
                .h(px(kh))
                .rounded_full()
                .bg(kbg),
        )
}

/// The 28px border-box text field used across the operation
/// tables (the edit form's name-box pattern: fixed-height wrapper,
/// vertically centred borderless input).
fn op_input_box(input: &Entity<InputState>, disabled: bool) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(28.))
        .flex()
        .items_center()
        .px(px(10.))
        .bg(bg_primary())
        .border_1()
        .border_color(border_color())
        .rounded(px(4.))
        .when(disabled, |d| d.opacity(0.5))
        .child(
            Input::new(input)
                .appearance(false)
                .text_size(px(14.))
                .h(px(18.))
                .px(px(0.))
                .disabled(disabled),
        )
}

/// `.btn--sm` for the operation tables (12px/500, py 4px).
fn op_sm_btn(
    id: &'static str,
    label: String,
    hue: f32,
    primary: bool,
    danger_style: bool,
) -> gpui::Stateful<gpui::Div> {
    let d = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer();
    let d = if primary {
        d.bg(accent(hue)).text_color(on_accent())
    } else if danger_style {
        // `.btn--danger`: transparent fill, danger border + text;
        // the danger tint only appears on hover.
        d.bg(gpui::transparent_black())
            .border_1()
            .border_color(danger())
            .text_color(danger())
            .hover(|el| el.bg(danger_bg()))
    } else {
        d.bg(bg_tertiary())
            .border_1()
            .border_color(border_color())
            .text_color(text_primary())
    };
    if label.is_empty() {
        d
    } else {
        d.child(label)
    }
}

/// Sticky-header heading block of an operation tab (`h3` 14/600 +
/// muted 12px description).
fn op_heading(heading: String, desc: String) -> gpui::Div {
    div()
        .mb(px(8.))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .mb(px(4.))
                .child(heading),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(text_muted())
                .child(desc),
        )
}

/// The shared drag-to-delete zone, as a click target: with a
/// selection it deletes the selected rows (the original deletes by
/// dragging rows onto it, with no confirmation either way).
fn op_delete_zone<F>(
    id: &'static str,
    active: bool,
    label: String,
    cx: &mut Context<UseModeView>,
    handler: F,
) -> gpui::Stateful<gpui::Div>
where
    F: Fn(&mut UseModeView, &mut Window, &mut Context<UseModeView>) + 'static,
{
    div()
        .id(id)
        .w_full()
        .py(px(8.))
        .border_2()
        .border_color(danger())
        .rounded(px(8.))
        .text_size(px(12.))
        .text_color(danger())
        .text_center()
        .opacity(if active { 1. } else { 0.5 })
        .when(active, |d| {
            d.cursor_pointer().hover(|el| el.bg(danger_bg()))
        })
        .on_click(cx.listener(move |this, _ev, window, cx| handler(this, window, cx)))
        .child(label)
}

/// The operation grid's sticky header row (bg-tertiary, 12/500).
/// Columns are `(label, fixed width, _)`; `None` width = flexible
/// with the tables' 120px minimum.
fn op_head_row(cols: Vec<(String, Option<f32>, bool)>) -> gpui::Div {
    let mut row = div()
        .flex()
        .w_full()
        .bg(bg_tertiary())
        .border_b_1()
        .border_color(border_light())
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text_secondary());
    for (label, w, _grow) in cols {
        let cell = div().px(px(12.)).py(px(8.)).child(label);
        let cell = match w {
            Some(w) => cell.w(px(w)).flex_none(),
            None => cell.flex_1().min_w(px(120.)),
        };
        row = row.child(cell);
    }
    row
}

/// The file a unified file-table op acts on (copies: `source`,
/// deletes: `path`).
fn unified_file_of(op: &Value) -> &str {
    if op["_type"].as_str() == Some("delete") {
        op["path"].as_str().unwrap_or("")
    } else {
        op["source"].as_str().unwrap_or("")
    }
}

/// Row selection shared by both operation tables — a port of
/// op-table.js `selectRow` over display rows (`rows` = member index
/// lists in display order). Plain click selects exactly the row
/// (clicking the solely-selected row clears), Ctrl toggles the
/// row, Shift selects the span from the anchor (endpoint rows go
/// in whole, matching the original's rowAnchor handling).
fn op_select_click(
    sel: &mut HashSet<usize>,
    anchor: &mut Option<usize>,
    rows: &[Vec<usize>],
    clicked: &[usize],
    ctrl: bool,
    shift: bool,
) {
    if clicked.is_empty() {
        return;
    }
    if shift {
        if let Some(a) = *anchor {
            if !ctrl {
                sel.clear();
            }
            for m in clicked {
                sel.insert(*m);
            }
            if let Some(arow) = rows.iter().find(|r| r.contains(&a)) {
                for m in arow {
                    sel.insert(*m);
                }
            }
            let (lo, hi) = (a.min(clicked[0]), a.max(clicked[0]));
            for i in lo..=hi {
                sel.insert(i);
            }
            return;
        }
    }
    if ctrl {
        if clicked.iter().all(|m| sel.contains(m)) {
            for m in clicked {
                sel.remove(m);
            }
        } else {
            for m in clicked {
                sel.insert(*m);
            }
        }
        *anchor = Some(clicked[0]);
    } else if clicked.iter().all(|m| sel.contains(m)) && sel.len() == clicked.len() {
        sel.clear();
        *anchor = None;
    } else {
        sel.clear();
        for m in clicked {
            sel.insert(*m);
        }
        *anchor = Some(clicked[0]);
    }
}

/// Flatten the scan data into edit-tree rows, honouring the local
/// collapsed set (preset-list.js's recursive tree render).
fn build_edit_rows(data: &Value, collapsed: &HashSet<i64>) -> Vec<EditRow> {
    let groups: HashMap<i64, &Value> = data["groups"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|g| g["id"].as_i64().map(|id| (id, g)))
                .collect()
        })
        .unwrap_or_default();
    let pnames: HashMap<i64, String> = data["presets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    p["id"].as_i64().map(|id| {
                        let name = p["meta"]["name"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                osc_core::i18n::t(
                                    "preset.fallback_name",
                                    &[("id", &id.to_string())],
                                )
                            });
                        (id, name)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // preset-list.js `countAllPresetsRecursive`: presets in the whole
    // subtree (a table group adds 1 for itself at the call site).
    fn count_presets(children: &Value, groups: &HashMap<i64, &Value>, depth: usize) -> usize {
        if depth > 64 {
            return 0;
        }
        let Some(arr) = children.as_array() else {
            return 0;
        };
        let mut n = 0;
        for c in arr {
            match c["type"].as_str() {
                Some("preset") => n += 1,
                Some("group") => {
                    if let Some(g) = c["id"].as_i64().and_then(|id| groups.get(&id)) {
                        n += count_presets(&g["children"], groups, depth + 1);
                    }
                }
                _ => {}
            }
        }
        n
    }
    fn walk(
        children: &Value,
        depth: usize,
        groups: &HashMap<i64, &Value>,
        pnames: &HashMap<i64, String>,
        collapsed: &HashSet<i64>,
        out: &mut Vec<EditRow>,
    ) {
        let Some(arr) = children.as_array() else {
            return;
        };
        for c in arr {
            let Some(id) = c["id"].as_i64() else { continue };
            match c["type"].as_str() {
                Some("preset") => out.push(EditRow {
                    target: EditTarget::Preset(id),
                    depth,
                    name: pnames.get(&id).cloned().unwrap_or_default(),
                    is_table: false,
                    count: 0,
                    collapsed: false,
                }),
                Some("group") => {
                    let Some(g) = groups.get(&id) else { continue };
                    let kids = &g["children"];
                    let is_table = g["type"].as_str() == Some("table");
                    // .preset-tree__group-count shows the recursive
                    // preset count (table groups count themselves, +1);
                    // the pill renders only when that total is > 0.
                    let count = count_presets(kids, groups, 0) + usize::from(is_table);
                    let is_collapsed = collapsed.contains(&id);
                    out.push(EditRow {
                        target: EditTarget::Group(id),
                        depth,
                        name: g["name"].as_str().unwrap_or("").to_string(),
                        is_table,
                        count,
                        collapsed: is_collapsed,
                    });
                    if !is_collapsed {
                        walk(kids, depth + 1, groups, pnames, collapsed, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &data["rootChildren"],
        0,
        &groups,
        &pnames,
        collapsed,
        &mut out,
    );
    out
}

#[derive(Clone, Copy, PartialEq)]
enum RowKind {
    Group,
    Preset,
    /// Blank band reproducing the original's container spacing
    /// (`.preset-group__children` padding-top 4px / `.preset-group`
    /// margin-bottom 4px). `depth` carries the shade depth of the
    /// region the band belongs to, not a tree depth.
    Spacer,
    /// One row of an active table group: a label plus its option
    /// chips (`.preset-group__table-row`). `depth` is the veil depth
    /// of the table's children container (table group depth + 1) —
    /// the original renders all table rows, including spliced nested
    /// ones, in that one flat container.
    TableRow,
}

/// One option chip of a table row, with the visual state the
/// original's classes encode (preset-selector.js renderTableGroup):
/// `--selected`, `--activated` (forced by an activation edge),
/// `--source` (this pick fires an edge), `--disabled`.
#[derive(Clone)]
struct Chip {
    key: OptKey,
    name: String,
    is_group: bool,
    selected: bool,
    activated: bool,
    source: bool,
    disabled: bool,
    /// Group-tag chips only: the tag is selected AND its sub-table is
    /// expanded (`--group-tag--expanded`).
    tag_expanded: bool,
}

#[derive(Clone)]
struct Row {
    kind: RowKind,
    depth: usize,
    id: i64,
    name: String,
    /// Slot height in the virtualised list, fixed at build time (the
    /// list cannot measure). Table-row heights are estimated from the
    /// chip layout — see `estimate_table_row_height`.
    slot: f32,
    /// Groups only: `"table"` for table groups, `""` for plain groups.
    group_kind: String,
    /// Groups only: the group carries its own actions. Not rendered in
    /// use mode (the original has no per-group apply entry); carried
    /// for completeness.
    #[allow(dead_code)]
    has_actions: bool,
    /// Groups only: number of preset descendants.
    preset_count: usize,
    /// Presets only: action counts. The original preset row shows no
    /// counts (they appear in the apply dialog); carried for that dialog.
    #[allow(dead_code)]
    ini_count: usize,
    #[allow(dead_code)]
    file_count: usize,
    /// Keyboard shortcut bound to this preset / group (may be empty);
    /// rendered as the small badge the original selector shows.
    shortcut: String,
    /// Table rows only: the stable rowKey ("" otherwise).
    row_key: String,
    /// Table rows only: the scope (outermost table group) that owns
    /// this row's selection bucket.
    scope_gid: i64,
    /// Table rows only: the option chips, in row order.
    chips: Vec<Chip>,
    /// Table rows only: false for the last row of a table body (the
    /// original drops its bottom border, `:last-child`).
    table_row_border: bool,
}

impl Row {
    fn blank(kind: RowKind, depth: usize, slot: f32) -> Row {
        Row {
            kind,
            depth,
            id: 0,
            name: String::new(),
            slot,
            group_kind: String::new(),
            has_actions: false,
            preset_count: 0,
            ini_count: 0,
            file_count: 0,
            shortcut: String::new(),
            row_key: String::new(),
            scope_gid: 0,
            chips: Vec::new(),
            table_row_border: true,
        }
    }
}

/// Per-rowKey activation display state, merged across all scopes (the
/// JS keeps the same three flat maps, keyed by the globally-unique
/// rowKey).
#[derive(Default, Clone)]
struct RowVis {
    locked: bool,
    disabled: std::collections::HashSet<OptKey>,
    singles: std::collections::HashSet<OptKey>,
}

/// The table state `build_rows` needs beyond the scan data itself.
struct TableCtx<'a> {
    expanded: &'a ExpandedMap,
    sel: &'a SelBuckets,
    active: &'a std::collections::HashSet<i64>,
    vis: &'a std::collections::HashMap<String, RowVis>,
    src_options: &'a std::collections::HashSet<String>,
    /// Width available to the preset list (for table-row height
    /// estimation).
    list_w: f32,
}

fn bump_var_ref(counts: &mut HashMap<String, i64>, v: Option<&Value>) {
    if let Some((kind, name)) = v
        .and_then(|v| v.as_str())
        .and_then(osc_core::preset_manager::parse_var_ref)
    {
        *counts.entry(format!("{kind}:{name}")).or_insert(0) += 1;
    }
}

/// The variables-section rows for a set of presets — a port of
/// preset-selector.js `buildVarsHtml` on top of color-vars-manager.js
/// `collectVarRefs`: count the `var:` references inside the presets'
/// actions (skinIni values, fileTints colours, fileLayers colours),
/// then join with the skin's variable list in its stored order,
/// rgb/rgba rows first and tint rows after the divider. Runs on a
/// background thread; the caller caches the result per skin.
fn compute_var_rows(skin_path: &str, preset_ids: &[i64]) -> Vec<VarRow> {
    let mut counts: HashMap<String, i64> = HashMap::new();
    for id in preset_ids {
        let Some(p) = osc_core::preset_manager::load_preset(skin_path, *id) else {
            continue;
        };
        let actions = &p["actions"];
        if let Some(arr) = actions["skinIni"].as_array() {
            for e in arr {
                bump_var_ref(&mut counts, e.get("value"));
            }
        }
        if let Some(arr) = actions["fileTints"].as_array() {
            for e in arr {
                bump_var_ref(&mut counts, e.get("color"));
            }
        }
        if let Some(arr) = actions["fileLayers"].as_array() {
            for stack in arr {
                if let Some(layers) = stack["layers"].as_array() {
                    for l in layers {
                        bump_var_ref(&mut counts, l.get("color"));
                    }
                }
            }
        }
    }
    if counts.is_empty() {
        return Vec::new();
    }
    let Ok(vars) = osc_core::preset_manager::list_color_vars(skin_path) else {
        return Vec::new();
    };
    let mut rows: Vec<VarRow> = Vec::new();
    for v in &vars {
        let Some(&n) = counts.get(&format!("{}:{}", v.kind, v.name)) else {
            continue;
        };
        let parts: Vec<f32> = v
            .value
            .split(',')
            .map(|p| p.trim().parse::<f32>().unwrap_or(0.))
            .collect();
        let rgba = if parts.len() >= 3 {
            (
                parts[0] / 255.,
                parts[1] / 255.,
                parts[2] / 255.,
                if parts.len() >= 4 {
                    parts[3] / 255.
                } else {
                    1.
                },
            )
        } else {
            (0., 0., 0., 0.)
        };
        rows.push(VarRow {
            rgba,
            tag: if v.kind == "tint" {
                ui_text::text(&format!(
                    "tint.mode_{}",
                    v.mode.as_deref().unwrap_or("replace")
                ))
            } else {
                v.kind.to_uppercase()
            },
            name: v.name.clone(),
            refs_label: if n > 1 {
                ui_text::text_with("vars.refs", &[("n", &n.to_string())])
            } else {
                String::new()
            },
            is_tint: v.kind == "tint",
        });
    }
    // rgb/rgba first, tint last (stable partition — list order is
    // preserved inside each half, the divider sits between them).
    rows.sort_by_key(|r| r.is_tint);
    rows
}

/// What a hoverable row points at, for the preview panel.
#[derive(Clone, Copy)]
enum HoverSrc {
    Preset(i64),
    Group(i64),
}

/// Build the `on_hover` handler routing row hovers into the preview
/// panel — the FlyingPan pattern (a plain closure updating the view
/// through a captured entity handle, as in its workshop cards). The
/// target is rebuilt from the current scan data on entry, so a stale
/// row can never show a deleted preset.
fn preview_hover(
    entity: Entity<UseModeView>,
    src: HoverSrc,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let key = match src {
        HoverSrc::Preset(pid) => format!("preset:{pid}"),
        HoverSrc::Group(gid) => format!("group:{gid}"),
    };
    move |hovered: &bool, _window, cx| {
        let hovered = *hovered;
        let key = key.clone();
        let _ = entity.update(cx, |this, cx| {
            if hovered {
                let target = this.skin_data.as_ref().and_then(|d| match src {
                    HoverSrc::Preset(pid) => preview::preset_target(d, pid),
                    HoverSrc::Group(gid) => preview::group_target(d, gid),
                });
                if let Some(t) = target {
                    this.hover_enter(t, cx);
                }
            } else {
                this.hover_leave(&key, cx);
            }
        });
    }
}

/// Parse the scan result's groups into typed core groups.
fn core_groups(data: &Value) -> Vec<osc_core::preset_manager::Group> {
    data["groups"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|g| serde_json::from_value(g.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The editor's activation-binding context for a target
/// (preset-editor.js `findOptionContext`): `Some((scope gid, source
/// option key))` when the target is an option inside an outermost
/// table group — a preset appearing in some table's rows, or a table
/// group nested as another table's row option. Plain groups, row
/// groups, scope tables themselves and unsaved presets have none.
fn find_option_context(
    target: &EditTarget,
    groups: &[osc_core::preset_manager::Group],
) -> Option<(i64, OptKey)> {
    let tables: Vec<&osc_core::preset_manager::Group> =
        groups.iter().filter(|g| g.kind == "table").collect();
    match target {
        EditTarget::Preset(pid) => {
            for g in &tables {
                let rows = row_activation::collect_all_rows(g.id, groups);
                if rows
                    .iter()
                    .any(|r| r.options.iter().any(|o| o.key == OptKey::Preset(*pid)))
                {
                    return Some((g.id, OptKey::Preset(*pid)));
                }
            }
            None
        }
        EditTarget::Group(gid) => {
            let g = groups.iter().find(|g| g.id == *gid)?;
            if g.kind != "table" || row_activation::is_scope_table(*gid, groups) {
                return None;
            }
            for t in &tables {
                if t.id == *gid {
                    continue;
                }
                let rows = row_activation::collect_all_rows(t.id, groups);
                if rows
                    .iter()
                    .any(|r| r.options.iter().any(|o| o.key == OptKey::Group(*gid)))
                {
                    return Some((t.id, OptKey::Group(*gid)));
                }
            }
            None
        }
        _ => None,
    }
}

/// Full ancestry label of an activation target (preset-editor.js
/// `fullPathLabel`): the scope table's name, then each rowKey
/// segment's row label (or the sub-table-group's name for expanded
/// group segments), then the option's name — joined with " / ".
fn activation_path_label(
    src_gid: i64,
    target: &ActivationTarget,
    groups: &[osc_core::preset_manager::Group],
    preset_names: &std::collections::HashMap<i64, String>,
) -> String {
    let rows = row_activation::collect_all_rows(src_gid, groups);
    let row_by_key: std::collections::HashMap<&str, &row_activation::TableRow> =
        rows.iter().map(|r| (r.row_key.as_str(), r)).collect();
    let mut parts: Vec<String> = Vec::new();
    if let Some(top) = groups.iter().find(|g| g.id == src_gid) {
        if !top.name.is_empty() {
            parts.push(top.name.clone());
        }
    }
    let segs: Vec<&str> = target.dst_row_key.split(':').collect();
    let mut acc = String::new();
    for (i, seg) in segs.iter().enumerate() {
        if i > 0 {
            acc.push(':');
        }
        acc.push_str(seg);
        if i == 0 || *seg == "__direct__" {
            continue;
        }
        if let Some(rr) = row_by_key.get(acc.as_str()) {
            if !rr.label.is_empty() {
                parts.push(rr.label.clone());
                continue;
            }
        }
        if let Ok(gid) = seg.parse::<i64>() {
            if let Some(gg) = groups.iter().find(|g| g.id == gid) {
                if !gg.name.is_empty() {
                    parts.push(gg.name.clone());
                }
            }
        }
    }
    let opt_name = match target.dst_option {
        OptKey::Group(gid) => groups
            .iter()
            .find(|g| g.id == gid)
            .map(|g| g.name.clone())
            .unwrap_or_else(|| format!("#{gid}")),
        OptKey::Preset(pid) => preset_names
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| format!("#{pid}")),
    };
    parts.push(opt_name);
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// Estimated ink width of a chip label at the original's 12px chip
/// font (Microsoft YaHei UI): wide glyphs (CJK et al.) take the full
/// 12px em, Latin roughly 6.7px on average.
fn est_text_w(s: &str) -> f32 {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x1100..=0x11FF).contains(&u)
                || (0x2E80..=0xA4CF).contains(&u)
                || (0xAC00..=0xD7A3).contains(&u)
                || (0xF900..=0xFAFF).contains(&u)
                || (0xFE30..=0xFE6F).contains(&u)
                || (0xFF00..=0xFF60).contains(&u)
                || u >= 0x1F300
            {
                12.
            } else {
                6.7
            }
        })
        .sum()
}

/// Estimate a table row's slot height. The original row is
/// `padding: 4px 0` + the taller of the 18px label line and the
/// wrapping chips block + a 1px bottom border (dropped on the last
/// row). A chip is 22px tall (12px font × 1.5 line-height + 2px×2
/// padding) and `text + 16px` wide; wrapped lines are 4px apart and
/// chips within a line 12px apart. The chips area is the list width
/// minus the rows container's 32px left padding, the 60px label and
/// the 8px row gap. This is an estimate — the virtual list needs
/// heights before layout — and errs on the roomy side.
fn estimate_table_row_height(chips: &[Chip], list_w: f32, border: bool) -> f32 {
    let area = (list_w - 32. - 60. - 8.).max(60.);
    let mut lines = 1usize;
    let mut line_w = 0f32;
    for chip in chips {
        let w = est_text_w(&chip.name) + 16.;
        let add = if line_w > 0. { w + 12. } else { w };
        if line_w > 0. && line_w + add > area {
            lines += 1;
            line_w = w;
        } else {
            line_w += add;
        }
    }
    let options_h = lines as f32 * 22. + (lines - 1) as f32 * 4.;
    4. + options_h.max(18.) + 4. + if border { 1. } else { 0. }
}

/// Flatten the scan_skin tree (rootChildren → groups/presets) into display
/// rows, honouring the collapsed set. Returns rows in display order.
/// Table groups are NOT tree-walked: the original renders them as a
/// header plus (when active) the flat table produced by
/// `row_activation::collect_table_rows`.
fn build_rows(data: &Value, collapsed: &HashSet<i64>, ctx: &TableCtx) -> Vec<Row> {
    let presets: HashMap<i64, &Value> = data["presets"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p["id"].as_i64().map(|id| (id, p)))
                .collect()
        })
        .unwrap_or_default();
    let preset_names: HashMap<i64, String> = presets
        .iter()
        .map(|(id, p)| {
            (
                *id,
                p["meta"]["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| i18n::t("preset.fallback_name", &[("id", &id.to_string())])),
            )
        })
        .collect();
    let groups: HashMap<i64, &Value> = data["groups"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|g| g["id"].as_i64().map(|id| (id, g)))
                .collect()
        })
        .unwrap_or_default();
    let typed_groups = core_groups(data);

    fn spacer(shade_depth: usize) -> Row {
        Row::blank(RowKind::Spacer, shade_depth, 4.)
    }

    // Emit the table body of an ACTIVE table group: the flat rows of
    // collect_table_rows, converted to display rows with their chip
    // states. The body sits in the group's children container
    // (`.preset-group__table-rows` adds 4px top / 8px bottom padding
    // on top of the children's own 4px top padding).
    fn emit_table_body(
        gid: i64,
        depth: usize,
        typed_groups: &[osc_core::preset_manager::Group],
        preset_names: &HashMap<i64, String>,
        ctx: &TableCtx,
        rows: &mut Vec<Row>,
    ) {
        let Some(g) = typed_groups.iter().find(|g| g.id == gid) else {
            return;
        };
        let core_rows = row_activation::collect_table_rows(g, typed_groups, ctx.expanded);
        if core_rows.is_empty() {
            return; // an empty table group draws no table body
        }
        // .preset-group__children { padding-top: 4px } +
        // .preset-group__table-rows { padding-top: 4px }
        rows.push(spacer(depth + 1));
        rows.push(spacer(depth + 1));
        let sel_bucket = ctx.sel.get(&gid);
        let last = core_rows.len() - 1;
        for (i, crow) in core_rows.iter().enumerate() {
            let vis = ctx.vis.get(&crow.row_key);
            let chips: Vec<Chip> = crow
                .options
                .iter()
                .map(|opt| {
                    let selected = sel_bucket.and_then(|b| b.get(&crow.row_key)) == Some(&opt.key);
                    let disabled = vis.is_some_and(|v| {
                        v.disabled.contains(&opt.key) || v.singles.contains(&opt.key)
                    });
                    let tag_expanded = matches!(opt.key, OptKey::Group(child)
                        if selected
                            && ctx
                                .expanded
                                .get(&row_activation::parse_owner_gid(
                                    &crow.row_key,
                                    typed_groups,
                                    gid,
                                ))
                                .is_some_and(|s| s.contains(&child)));
                    Chip {
                        key: opt.key,
                        name: match opt.key {
                            OptKey::Preset(pid) => {
                                preset_names.get(&pid).cloned().unwrap_or_else(|| {
                                    i18n::t("preset.fallback_name", &[("id", &pid.to_string())])
                                })
                            }
                            OptKey::Group(_) => opt.name.clone(),
                        },
                        is_group: matches!(opt.key, OptKey::Group(_)),
                        selected,
                        activated: selected && vis.is_some_and(|v| v.locked),
                        source: selected && ctx.src_options.contains(&opt.key.key_string()),
                        disabled,
                        tag_expanded,
                    }
                })
                .collect();
            let border = i != last;
            let slot = estimate_table_row_height(&chips, ctx.list_w, border);
            let mut row = Row::blank(RowKind::TableRow, depth + 1, slot);
            row.name = crow.label.clone();
            row.row_key = crow.row_key.clone();
            row.scope_gid = gid;
            row.chips = chips;
            row.table_row_border = border;
            rows.push(row);
        }
        // .preset-group__table-rows { padding-bottom: 8px }
        rows.push(spacer(depth + 1));
        rows.push(spacer(depth + 1));
    }

    // Returns the original's countAllPresets() value for this children
    // list: presets count 1; a subgroup contributes its own count, plus
    // 1 extra when it is a table group (it counts itself). Counting
    // always recurses (the original counts collapsed subtrees too);
    // rows are only emitted for the visible part of the tree.
    #[allow(clippy::too_many_arguments)]
    fn walk(
        children: &Value,
        depth: usize,
        visible: bool,
        groups: &HashMap<i64, &Value>,
        presets: &HashMap<i64, &Value>,
        collapsed: &HashSet<i64>,
        typed_groups: &[osc_core::preset_manager::Group],
        preset_names: &HashMap<i64, String>,
        ctx: &TableCtx,
        rows: &mut Vec<Row>,
    ) -> usize {
        let mut preset_count = 0;
        let Some(children) = children.as_array() else {
            return 0;
        };
        for child in children {
            let Some(id) = child["id"].as_i64() else {
                continue;
            };
            match child["type"].as_str() {
                Some("group") => {
                    let Some(g) = groups.get(&id) else { continue };
                    let is_table = g["type"].as_str() == Some("table");
                    let name = g["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| i18n::t("group.unnamed", &[]));
                    let slot = if visible {
                        let mut row = Row::blank(
                            RowKind::Group,
                            depth,
                            if is_table {
                                32.
                            } else if collapsed.contains(&id) {
                                29.
                            } else {
                                31.
                            },
                        );
                        row.id = id;
                        row.name = name;
                        row.group_kind = g["type"].as_str().unwrap_or("").to_string();
                        row.has_actions = g.get("actions").map(|a| !a.is_null()).unwrap_or(false);
                        row.shortcut = g["shortcut"].as_str().unwrap_or("").to_string();
                        rows.push(row);
                        Some(rows.len() - 1)
                    } else {
                        None
                    };
                    let expanded = !collapsed.contains(&id);
                    let n = if is_table {
                        // Table groups are never tree-walked; their
                        // body is the flat table (only when active).
                        if visible && ctx.active.contains(&id) {
                            emit_table_body(id, depth, typed_groups, preset_names, ctx, rows);
                        }
                        walk(
                            &g["children"],
                            depth + 1,
                            false,
                            groups,
                            presets,
                            collapsed,
                            typed_groups,
                            preset_names,
                            ctx,
                            rows,
                        )
                    } else {
                        if visible && expanded {
                            // .preset-group__children { padding-top: 4px }
                            rows.push(spacer(depth + 1));
                        }
                        walk(
                            &g["children"],
                            depth + 1,
                            visible && expanded,
                            groups,
                            presets,
                            collapsed,
                            typed_groups,
                            preset_names,
                            ctx,
                            rows,
                        )
                    };
                    // renderTableGroup shows countAllPresets + 1 (the
                    // group counts itself); plain groups show the plain
                    // descendant count.
                    let own = n + usize::from(is_table);
                    if let Some(slot) = slot {
                        rows[slot].preset_count = own;
                        // .preset-group { margin-bottom: 4px }
                        rows.push(spacer(depth));
                    }
                    preset_count += own;
                }
                Some("preset") => {
                    let Some(p) = presets.get(&id) else { continue };
                    if visible {
                        let name = p["meta"]["name"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                i18n::t("preset.fallback_name", &[("id", &id.to_string())])
                            });
                        let mut row = Row::blank(RowKind::Preset, depth, 32.);
                        row.id = id;
                        row.name = name;
                        row.ini_count = p["skinIniCount"].as_u64().unwrap_or(0) as usize;
                        row.file_count = p["fileCopyCount"].as_u64().unwrap_or(0) as usize;
                        row.shortcut = p["meta"]["shortcut"].as_str().unwrap_or("").to_string();
                        rows.push(row);
                    }
                    preset_count += 1;
                }
                _ => {}
            }
        }
        preset_count
    }

    let mut rows = Vec::new();
    walk(
        &data["rootChildren"],
        0,
        true,
        &groups,
        &presets,
        collapsed,
        &typed_groups,
        &preset_names,
        ctx,
        &mut rows,
    );
    rows
}

// ── Original palette (src/renderer/css/variables.css) ──────────────────
// The shell reproduces the Tauri UI's colours directly instead of using
// the gpui-component theme, so the two builds look the same. The accent
// hue is the CSS default (140°, osu!lazer green); per-skin accent hues
// are a later milestone.
/// CSS default (`--accent-hue: 140`, osu!lazer green). A skin can
/// override it via its stored meta (`accentHue` in the scan_skin
/// result — the same value the renderer's applyAccent() consumed).
const DEFAULT_ACCENT_HUE: f32 = 140.;

fn hsl(h: f32, s: f32, l: f32) -> gpui::Hsla {
    gpui::hsla(h / 360., s / 100., l / 100., 1.)
}
fn hsla(h: f32, s: f32, l: f32, a: f32) -> gpui::Hsla {
    gpui::hsla(h / 360., s / 100., l / 100., a)
}

/// One of the original UI's sprite icons (see assets.rs), rendered at
/// `size` px in `color` — the FlyingPan `app_icon` pattern.
fn icon(name: &'static str, size: f32, color: gpui::Hsla) -> impl IntoElement {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .text_color(color)
        .flex_none()
}
fn bg_primary() -> gpui::Hsla {
    hsl(0., 0., 10.)
}
fn bg_secondary() -> gpui::Hsla {
    hsl(240., 5., 15.)
}
fn bg_tertiary() -> gpui::Hsla {
    hsl(240., 8., 20.)
}
fn bg_hover() -> gpui::Hsla {
    hsl(240., 6., 22.)
}
fn text_primary() -> gpui::Hsla {
    hsl(0., 0., 91.)
}
fn text_secondary() -> gpui::Hsla {
    hsl(0., 0., 69.)
}
fn text_muted() -> gpui::Hsla {
    hsl(0., 0., 44.)
}
fn border_color() -> gpui::Hsla {
    hsl(240., 4., 24.)
}
/// `--border-light` (op-table cell separators).
fn border_light() -> gpui::Hsla {
    hsl(240., 5., 28.)
}
fn accent(hue: f32) -> gpui::Hsla {
    hsl(hue, 60., 65.)
}
/// `--accent-hover`.
fn accent_hover(hue: f32) -> gpui::Hsla {
    hsl(hue, 60., 75.)
}
fn accent_bg(hue: f32) -> gpui::Hsla {
    hsla(hue, 60., 65., 0.10)
}
/// `--accent-bg-strong` (selected table chip background).
fn accent_bg_strong(hue: f32) -> gpui::Hsla {
    hsla(hue, 60., 65., 0.20)
}
/// `--accent-bg-hover` (selected op-row background while hovered;
/// components.css `.op-row.row--selected:hover .op-cell`).
fn accent_bg_hover(hue: f32) -> gpui::Hsla {
    hsl(hue, 15., 18.)
}
/// `--accent-dim` (activation-forced chip background).
fn accent_dim(hue: f32) -> gpui::Hsla {
    hsl(hue, 80., 75.)
}
/// `--source` (activation source chip background, accent hue − 20°).
fn source_bg(hue: f32) -> gpui::Hsla {
    hsl(hue - 20., 80., 75.)
}
/// `--group-tag` (checkbox-group tag text, accent hue + 60°).
fn group_tag(hue: f32) -> gpui::Hsla {
    hsl(hue + 60., 60., 75.)
}
/// `--group-tag-bg` (checkbox-group tag background).
fn group_tag_bg(hue: f32) -> gpui::Hsla {
    hsla(hue + 60., 60., 75., 0.10)
}
/// `--on-accent` (text on accent-dim / source chips).
fn on_accent() -> gpui::Hsla {
    hsl(0., 0., 10.)
}
/// `--overlay-soft`: white at 5% (group-tag chip background, chip
/// hover).
fn overlay_soft() -> gpui::Hsla {
    gpui::hsla(0., 0., 1., 0.05)
}
fn danger() -> gpui::Hsla {
    hsl(0., 80., 65.)
}
/// `--danger-bg`.
fn danger_bg() -> gpui::Hsla {
    hsla(0., 80., 65., 0.10)
}
/// `--danger-important` (the close button's hover background).
fn danger_important() -> gpui::Hsla {
    hsl(0., 90., 55.)
}
/// `--overlay-hover`: white at 8%, composited over what is beneath
/// (the caption buttons' hover background).
fn overlay_hover() -> gpui::Hsla {
    gpui::hsla(0., 0., 1., 0.08)
}
fn success() -> gpui::Hsla {
    hsl(120., 80., 65.)
}

/// Background of the container a row at `depth` sits in. The original
/// `.preset-group__children` darkens with a black veil of (depth+1)*17%
/// per nesting level, veils stacking across levels, over the 10% main
/// background: L = 10% * Π_{d<depth} (1 - (d+1)*0.17).
fn depth_shade(depth: usize) -> gpui::Hsla {
    let mut l = 0.10f32;
    for d in 0..depth {
        l *= 1.0 - (d as f32 + 1.0) * 0.17;
    }
    gpui::hsla(0., 0., l, 1.)
}

/// One entry of the preview cache (keyed by relative path — the
/// original keys by relPath because preset ids are compacted on
/// delete while the path travels with the preset).
enum PvEntry {
    /// A decode is in flight (the original's `null` marker). A hover
    /// treats this like "not loaded" and starts its own delayed load,
    /// exactly as the JS does.
    Loading,
    Ready(Arc<RenderImage>),
    /// Load failed / file missing (the original's `false`).
    Missing,
}

/// The media state of the currently displayed preview target.
enum PvMedia {
    /// Nothing to show — the target carries no preview path, or the
    /// media is still on its way (the original renders the same
    /// "no preview" placeholder in both cases while loading).
    Placeholder,
    Image(Arc<RenderImage>),
    /// The preview file is missing on disk.
    Missing,
}

/// The tint stage panel's parallel input state: the colour text
/// box, the six crop/darken number boxes (cropA, cropB, cropC,
/// cropD, darkenD, darkenOpacity) and the three hue-shift boxes
/// (hue, sat, light). The stage inputs edit the SELECTION's anchor
/// entry; discrete edits fan out to every edit target.
#[derive(Clone)]
struct TintStageInputs {
    color: Entity<InputState>,
    nums: Vec<Entity<InputState>>,
    hues: Vec<Entity<InputState>>,
}

struct UseModeView {
    config_dir: PathBuf,
    cfg: config_store::Config,
    skins: Vec<SkinInfo>,
    selected_skin: Option<String>,
    skin_path: Option<String>,
    skin_data: Option<Value>,
    rows: Vec<Row>,
    collapsed: HashSet<i64>,
    selected_presets: HashSet<i64>,
    /// Decoded persisted table state (scan_skin's three table maps).
    table_expanded: ExpandedMap,
    table_sel: SelBuckets,
    table_activations: Activations,
    /// Session-only set of active table groups (the original's
    /// `activeTableGroups` — reset on every skin load, never
    /// persisted). Active ⇔ the table body is shown.
    active_tables: HashSet<i64>,
    /// Activation display state merged across scopes, refreshed by
    /// `refresh_activation_view` after every table-state change.
    row_vis: HashMap<String, RowVis>,
    src_options: HashSet<String>,
    /// RowKeys currently locked by activation (clicks blocked).
    locked_rows: HashSet<String>,
    /// Total apply units (loose presets + active table units),
    /// recomputed by `refresh_apply_units` on selection changes;
    /// drives the Apply button's label and enabled state.
    apply_units: usize,
    /// Current width of the preset-list content area, tracked in
    /// render() from the viewport size; table-row slot heights are
    /// estimated against it.
    preset_list_w: f32,
    status: String,
    status_is_error: bool,
    /// Per-skin accent hue (scan_skin `accentHue`, else the CSS
    /// default 140) — drives every accent-coloured element.
    accent_hue: f32,
    /// Per-skin custom header texts (scan_skin `customText1/2`, set
    /// in the original via its skin-meta dialog; not skin.ini data).
    custom_text1: String,
    custom_text2: String,
    skin_search: gpui::Entity<InputState>,
    skin_query: String,
    /// Indices into `skins` passing the search filter. Recomputed only
    /// when the skin list or the query changes (rescan / keystroke),
    /// never per frame — render() used to re-run the lowercase substring
    /// filter over every skin on every render, which (stacked on the
    /// debug build) was a visible chunk of the round-3 lag.
    filtered_skins: Vec<usize>,
    /// Slot sizes for the virtualised preset list, kept in sync with
    /// `rows` by rebuild_rows().
    row_sizes: Rc<Vec<Size<Pixels>>>,
    // ── Edit mode (preset-list.js + preset-editor.js) ────────────
    mode: AppMode,
    edit_target: EditTarget,
    edit_tab: EditTab,
    /// Full loaded blob of the target: for a preset, `load_preset`'s
    /// return; for a group, a synthesized `{meta, actions}` value.
    /// Saves merge the basic fields into it so unknown fields
    /// survive, and the read-only action tabs render from it.
    edit_loaded: Option<Value>,
    /// Whether the group target is a table group (full tab set);
    /// plain groups get the basic tab only. Unused for presets.
    edit_is_table: bool,
    /// Parent group for a not-yet-saved preset (`None` = root).
    edit_new_parent: Option<i64>,
    edit_name: Entity<InputState>,
    edit_desc: Entity<InputState>,
    edit_preview_path: Entity<InputState>,
    /// (name, description, previewPath) as loaded / last saved.
    /// Dirty ⇔ the inputs differ from this snapshot — comparing
    /// values instead of flagging every Change event makes
    /// programmatic loads clean by construction.
    edit_snapshot: (String, String, String),
    edit_dirty: bool,
    edit_rows: Vec<EditRow>,
    edit_collapsed: HashSet<i64>,
    /// Decoded thumbnail of the target's preview image (basic tab).
    edit_thumb: Option<Arc<RenderImage>>,
    /// The thumbnail load finished and found nothing decodable —
    /// the original's `#preview-missing` state.
    edit_thumb_missing: bool,
    edit_thumb_gen: u64,
    modal: Option<Modal>,
    // ── Operation tables (edit mode phase 2: ini-editor.js +
    // file-copy-editor.js) ─────────────────────────────────────
    /// Set when any action array changed; the basic-field snapshot
    /// cannot see action edits, so `refresh_edit_dirty` ORs this in.
    edit_actions_dirty: bool,
    /// INI add bar: chosen section ("" = none), dropdown open flags
    /// (the lists expand in-flow — see the phase-2 notes), the key
    /// combo input and the Mania key-count input.
    ini_section: String,
    ini_section_open: bool,
    ini_key_open: bool,
    ini_key_input: Entity<InputState>,
    ini_keys_input: Entity<InputState>,
    /// Per-row value inputs, parallel to `actions.skinIni`. Text-ish
    /// controls commit through these states (flushed on save and
    /// before structural ops); they are rebuilt on target load and
    /// after every structural change so indices stay parallel.
    ini_inputs: Vec<Entity<InputState>>,
    ini_sel: HashSet<usize>,
    ini_anchor: Option<usize>,
    /// Expanded per-column groups, keyed `base@maniaKeys` (the
    /// original keys by a minted per-instance gid; two groups with
    /// the same base + key count share expansion state here).
    ini_expanded: HashSet<String>,
    /// File table: per-row destination inputs, parallel to the
    /// unified ops view (copies first, then deletes; delete rows
    /// hold an unused input so indices stay parallel).
    file_inputs: Vec<Entity<InputState>>,
    file_sel: HashSet<usize>,
    file_anchor: Option<usize>,
    /// Expanded sequence groups, keyed like `ini_expanded` by
    /// seqKey (same-base groups share expansion state here).
    file_expanded: HashSet<String>,
    /// Decoded source thumbnails for the file table, by raw path;
    /// `None` = probed, nothing decodable (icon placeholder).
    file_thumbs: HashMap<String, Option<Arc<RenderImage>>>,
    file_thumbs_busy: HashSet<String>,
    /// Resolved colour-variable values (`"rgb:name"` → value) for
    /// displaying var-mode INI rows; editing variables is phase 4.
    edit_var_values: HashMap<String, String>,
    /// Set by async file-dialog completions that changed the action
    /// arrays; the next render rebuilds the row inputs (those
    /// completions have no window handle to do it themselves).
    pending_ini_resync: bool,
    pending_file_resync: bool,
    // ── Operation tables (edit mode phase 3: tint-editor.js +
    // layer-editor.js) ────────────────────────────────────────
    tint_inputs: Vec<Entity<InputState>>,
    tint_sel: HashSet<usize>,
    tint_anchor: Option<usize>,
    tint_expanded: HashSet<String>,
    tint_stage: Option<TintStageInputs>,
    /// The tint entry the stage inputs were last synced from.
    tint_stage_for: Option<usize>,
    tint_mode_open: bool,
    tint_var_open: bool,
    tint_preview: Option<Arc<RenderImage>>,
    tint_preview_missing: bool,
    tint_preview_seq: u64,
    layer_inputs: Vec<Entity<InputState>>,
    layer_sel: HashSet<usize>,
    layer_anchor: Option<usize>,
    layer_inner_sel: HashSet<usize>,
    layer_inner_anchor: Option<usize>,
    layer_tint_view: bool,
    pending_tint_resync: bool,
    /// Per-layer tint colour boxes for the CURRENT stack (the
    /// sub-list's tint view); rebuilt when the current stack
    /// changes (`layer_tint_for` tracks which stack they mirror).
    layer_tint_inputs: Vec<Entity<InputState>>,
    layer_tint_for: Option<usize>,
    /// The layer row whose var-binding list is open, if any.
    layer_var_for: Option<usize>,
    layer_preview: Option<Arc<RenderImage>>,
    layer_preview_missing: bool,
    layer_preview_seq: u64,
    /// All colour variables (tint/layer var binding + display
    /// resolution); `edit_var_values` keeps only rgb/rgba values.
    edit_tint_vars: Vec<osc_core::preset_manager::ColorVar>,
    /// The colour popover (color-picker.js), when open. Root-level
    /// overlay; sits at the top of the Escape layer chain.
    color_pop: Option<color_pop::ColorPop>,
    // ── Drag & drop (edit mode; see drag.rs) ───────────────────
    /// Scroll handles for the edit tree and the two operation
    /// tables — tracked so a drag near a list edge can auto-scroll
    /// by nudging the offset (the original scrolls the container
    /// from its dragover handler).
    edit_scroll: UniformListScrollHandle,
    ini_scroll: ScrollHandle,
    file_scroll: ScrollHandle,
    tint_scroll: ScrollHandle,
    layer_scroll: ScrollHandle,
    layer_inner_scroll: ScrollHandle,
    /// The tree drop the pointer is currently over (updated by
    /// rows' `on_drag_move`; the row that receives `on_drop`
    /// executes it). `Root` = blank list space.
    tree_drop: Option<TreeDropHint>,
    /// The tree row currently being dragged (its row renders at
    /// the original's 0.3 dragging opacity).
    tree_dragging: Option<DragRef>,
    /// The table row a table drag is over: (row anchor index,
    /// insert before it). The overlay line itself is `drop_line`.
    ini_drop: Option<(usize, bool)>,
    file_drop: Option<(usize, bool)>,
    tint_drop: Option<(usize, bool)>,
    layer_drop: Option<(usize, bool)>,
    layer_inner_drop: Option<(usize, bool)>,
    /// The shared 2px accent drop line in WINDOW coordinates
    /// (left, top, width), rendered by the root as an overlay —
    /// the original draws the op tables' line the same way (a
    /// fixed-position overlay, never inserted into the layout).
    drop_line: Option<(f32, f32, f32)>,
    /// Persistent scroll handle for the preset list. This MUST live
    /// in the view and be bound via `track_scroll`: gpui-component's
    /// `v_virtual_list` constructor creates a throwaway handle per
    /// render, and a tracked handle is the scroll offset's only
    /// source of truth in gpui (the element-state fallback is skipped
    /// when a handle is tracked) — without this binding the offset
    /// reset to zero every frame and the list could not scroll at
    /// all. gpui-component's own `List` stores the handle in its
    /// state the same way.
    preset_scroll: VirtualListScrollHandle,
    // ── Preview panel state (preset-selector.js showPreview) ───────
    /// The target currently displayed in the panel; `None` is the
    /// empty hint state.
    pv_target: Option<PreviewTarget>,
    pv_media: PvMedia,
    /// Decoded frames of the current sequence target and the frame
    /// currently shown; the cycling task advances the index under
    /// the generation guard.
    pv_seq: Vec<Arc<RenderImage>>,
    pv_seq_ix: usize,
    /// Variable rows for the current target (empty until the async
    /// build lands, and for group targets).
    pv_vars: Vec<VarRow>,
    /// The row target the pointer is currently over, if any. While
    /// set, selection changes do not move the panel (the original's
    /// hover path wins over the selection path).
    pv_hover: Option<PreviewTarget>,
    /// Pointer is over the preview panel itself.
    pv_panel_hover: bool,
    /// Generation guard for media loads and sequence cycling: bumped
    /// whenever the displayed target changes, so a late decode can
    /// never paint over a newer target.
    pv_gen: u64,
    /// Separate guard for the 1s restore timer, so entering a row
    /// can cancel a pending restore without invalidating an
    /// in-flight load for the current target.
    pv_restore_seq: u64,
    /// Decoded previews, LRU-capped at the original's 60 entries.
    pv_cache: HashMap<String, PvEntry>,
    pv_cache_order: VecDeque<String>,
    /// Paths a preload was started for — the original's
    /// `preloadedPaths` guard against re-fetching evicted entries on
    /// every render (an IPC storm there; a decode storm here).
    pv_requested: HashSet<String>,
    /// Skin the preview caches were populated for; a different skin
    /// clears them (the original's `previewCacheSkin` check).
    pv_cache_skin: Option<String>,
    /// Variable rows per var-id set ("vars:1,2"), computed once per
    /// skin — variable values cannot change inside the shell (the
    /// editor lives in the colour-variables manager milestone).
    pv_vars_cache: HashMap<String, Vec<VarRow>>,
    /// Root focus handle: the original routed all program shortcuts
    /// through a document-level keydown listener; here the root view
    /// holds focus (when no input does) and does the same routing.
    focus_handle: FocusHandle,
    /// Last titlebar drag-area press, for the self-maintained
    /// double-click detection (450 ms / 8 px) that FlyingPan's
    /// titlebar runs alongside the platform click count (round 6).
    last_titlebar_click: Option<(Instant, Point<Pixels>)>,
    _subscriptions: Vec<Subscription>,
}

impl UseModeView {
    fn new(startup: Startup, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        // One-time install of the WM_NCLBUTTONDOWN interception the
        // titlebar drag relies on (round 7, see window_native.rs).
        window_native::ensure_titlebar_subclass(window);
        let skin_search = cx
            .new(|cx| InputState::new(window, cx).placeholder(ui_text::text("sidebar.searchSkin")));
        let edit_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(ui_text::text("preset.namePlaceholder"))
        });
        let edit_desc = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .placeholder(ui_text::text("preset.descPlaceholder"))
        });
        let edit_preview_path = cx.new(|cx| InputState::new(window, cx));
        let ini_key_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(ui_text::text("ini.keySearchPlaceholder"))
        });
        let ini_keys_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(ui_text::text("ini.keysPlaceholder"))
        });
        let subscriptions = vec![
            cx.subscribe(&skin_search, |this, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.skin_query = state.read(cx).value().to_string();
                    this.refilter();
                    cx.notify();
                }
            }),
            // Any real edit of a basic field re-evaluates the dirty
            // flag against the loaded snapshot (see `edit_snapshot`).
            cx.subscribe(&edit_name, |this, _state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_edit_dirty(cx);
                }
            }),
            cx.subscribe(&edit_desc, |this, _state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_edit_dirty(cx);
                }
            }),
            cx.subscribe(
                &edit_preview_path,
                |this, _state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.refresh_edit_dirty(cx);
                    }
                },
            ),
            // Typing in the INI key combo re-filters its dropdown.
            cx.subscribe(&ini_key_input, |this, _state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.ini_key_open {
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            config_dir: startup.config_dir,
            cfg: startup.cfg,
            skins: Vec::new(),
            selected_skin: None,
            skin_path: None,
            skin_data: None,
            rows: Vec::new(),
            collapsed: HashSet::new(),
            selected_presets: HashSet::new(),
            table_expanded: ExpandedMap::new(),
            table_sel: SelBuckets::new(),
            table_activations: Activations::new(),
            active_tables: HashSet::new(),
            row_vis: HashMap::new(),
            src_options: HashSet::new(),
            locked_rows: HashSet::new(),
            apply_units: 0,
            // 1280px window: (1280-280-32) main/body, 40% panel,
            // 4px divider, 12px list right padding → ≈565px.
            preset_list_w: 565.,
            status: String::new(),
            status_is_error: false,
            accent_hue: DEFAULT_ACCENT_HUE,
            custom_text1: String::new(),
            custom_text2: String::new(),
            skin_search,
            skin_query: String::new(),
            filtered_skins: Vec::new(),
            row_sizes: Rc::new(Vec::new()),
            mode: AppMode::Use,
            edit_target: EditTarget::None,
            edit_tab: EditTab::Basic,
            edit_loaded: None,
            edit_is_table: false,
            edit_new_parent: None,
            edit_name,
            edit_desc,
            edit_preview_path,
            edit_snapshot: (String::new(), String::new(), String::new()),
            edit_dirty: false,
            edit_rows: Vec::new(),
            edit_collapsed: HashSet::new(),
            edit_thumb: None,
            edit_thumb_missing: false,
            edit_thumb_gen: 0,
            modal: None,
            edit_actions_dirty: false,
            ini_section: String::new(),
            ini_section_open: false,
            ini_key_open: false,
            ini_key_input,
            ini_keys_input,
            ini_inputs: Vec::new(),
            ini_sel: HashSet::new(),
            ini_anchor: None,
            ini_expanded: HashSet::new(),
            file_inputs: Vec::new(),
            file_sel: HashSet::new(),
            file_anchor: None,
            file_expanded: HashSet::new(),
            file_thumbs: HashMap::new(),
            file_thumbs_busy: HashSet::new(),
            edit_var_values: HashMap::new(),
            pending_ini_resync: false,
            edit_scroll: UniformListScrollHandle::new(),
            ini_scroll: ScrollHandle::new(),
            file_scroll: ScrollHandle::new(),
            tree_drop: None,
            tree_dragging: None,
            ini_drop: None,
            file_drop: None,
            drop_line: None,
            pending_file_resync: false,
            tint_inputs: Vec::new(),
            tint_sel: HashSet::new(),
            tint_anchor: None,
            tint_expanded: HashSet::new(),
            tint_stage: None,
            tint_stage_for: None,
            tint_mode_open: false,
            tint_var_open: false,
            tint_preview: None,
            tint_preview_missing: false,
            tint_preview_seq: 0,
            pending_tint_resync: false,
            layer_inputs: Vec::new(),
            layer_sel: HashSet::new(),
            layer_anchor: None,
            layer_inner_sel: HashSet::new(),
            layer_inner_anchor: None,
            layer_tint_view: false,
            layer_tint_inputs: Vec::new(),
            layer_tint_for: None,
            layer_var_for: None,
            layer_preview: None,
            layer_preview_missing: false,
            layer_preview_seq: 0,
            edit_tint_vars: Vec::new(),
            color_pop: None,
            tint_scroll: ScrollHandle::new(),
            layer_scroll: ScrollHandle::new(),
            layer_inner_scroll: ScrollHandle::new(),
            tint_drop: None,
            layer_drop: None,
            layer_inner_drop: None,
            preset_scroll: VirtualListScrollHandle::new(),
            pv_target: None,
            pv_media: PvMedia::Placeholder,
            pv_seq: Vec::new(),
            pv_seq_ix: 0,
            pv_vars: Vec::new(),
            pv_hover: None,
            pv_panel_hover: false,
            pv_gen: 0,
            pv_restore_seq: 0,
            pv_cache: HashMap::new(),
            pv_cache_order: VecDeque::new(),
            pv_requested: HashSet::new(),
            pv_cache_skin: None,
            pv_vars_cache: HashMap::new(),
            focus_handle,
            last_titlebar_click: None,
            _subscriptions: subscriptions,
        };
        if let Some(osu_path) = this.cfg.osu_path.clone() {
            this.skins = skin_scanner::scan_skins(&osu_path);
            this.refilter();
            let initial = this
                .cfg
                .last_skin
                .clone()
                .filter(|n| this.skins.iter().any(|s| &s.name == n))
                .or_else(|| this.skins.first().map(|s| s.name.clone()));
            if let Some(name) = initial {
                this.load_skin(&name, cx);
            }
        } else {
            this.status = ui_text::text("app.pathUnset");
            this.status_is_error = true;
        }
        this
    }

    /// Titlebar drag-area press (round 6, mirroring FlyingPan's
    /// `handle_titlebar_mouse_down`): a double-click toggles
    /// maximise, a single press starts the native caption drag
    /// (Aero Snap included). The double-click test accepts the
    /// platform's second click or a self-timed repeat (450 ms,
    /// 8 px), because the platform click count keeps incrementing
    /// past two for repeated clicks at the same spot. The top 7 px
    /// stay with the platform's top-edge resize handling while the
    /// window is not maximised. Round 7: the posted caption press
    /// can no longer re-enter this handler as a synthetic second
    /// click — `window_native`'s subclass forwards it to
    /// `DefWindowProcW` before GPUI can re-dispatch it — so one
    /// physical press reaches this handler exactly once.
    fn handle_titlebar_mouse_down(&mut self, ev: &MouseDownEvent, window: &Window) {
        if !window_native::is_native_maximized(window) && f32::from(ev.position.y) <= 7.0 {
            return;
        }
        let now = Instant::now();
        let is_double = ev.click_count == 2
            || self.last_titlebar_click.is_some_and(|(prev_t, prev_pos)| {
                let dt_ms = now.duration_since(prev_t).as_millis();
                let dx = (f32::from(ev.position.x) - f32::from(prev_pos.x)).abs();
                let dy = (f32::from(ev.position.y) - f32::from(prev_pos.y)).abs();
                dt_ms <= 450 && dx <= 8.0 && dy <= 8.0
            });
        if is_double {
            self.last_titlebar_click = None;
            window_native::toggle_native_maximize(window);
        } else {
            self.last_titlebar_click = Some((now, ev.position));
            window_native::start_native_drag(window);
        }
    }

    /// Recompute the search-filtered skin index list. Called only on
    /// skin-list or query changes; render() reads the cache.
    fn refilter(&mut self) {
        let query = self.skin_query.trim().to_lowercase();
        self.filtered_skins = self
            .skins
            .iter()
            .enumerate()
            .filter(|(_, s)| query.is_empty() || s.name.to_lowercase().contains(&query))
            .map(|(ix, _)| ix)
            .collect();
    }

    fn set_status(&mut self, msg: String, is_error: bool) {
        self.status = msg;
        self.status_is_error = is_error;
    }

    fn load_skin(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(osu_path) = self.cfg.osu_path.clone() else {
            return;
        };
        // A freshly loaded skin's preset list starts at the top (the
        // original's selector re-renders from scratch on skin load).
        self.preset_scroll.set_offset(point(px(0.), px(0.)));
        let skin_path = skin_scanner::resolve_skin_path(&osu_path, name);
        let data = osc_core::preset_manager::scan_skin(&skin_path);
        // Per-skin meta the original renderer consumed from the same
        // scan result (app.js: applyAccent + skinMeta state).
        self.accent_hue = data["accentHue"]
            .as_f64()
            .map(|h| h as f32)
            .unwrap_or(DEFAULT_ACCENT_HUE);
        self.custom_text1 = data["customText1"].as_str().unwrap_or("").to_string();
        self.custom_text2 = data["customText2"].as_str().unwrap_or("").to_string();
        // Seed collapsed state from the stored group flags (plain
        // groups only — a table group's expansion is its ACTIVE
        // state, and the original ignores its collapsed flag in use
        // mode).
        self.collapsed = data["groups"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|g| {
                        g["collapsed"].as_bool() == Some(true)
                            && g["type"].as_str() != Some("table")
                    })
                    .filter_map(|g| g["id"].as_i64())
                    .collect()
            })
            .unwrap_or_default();
        // Decode the persisted table state; active tables are
        // session-only and start empty (app.js resets
        // activeTableGroups on skin load).
        self.table_expanded = row_activation::expanded_from_value(&data["tableExpandedChildren"]);
        self.table_sel = row_activation::sel_buckets_from_value(&data["tableRowSelection"]);
        self.table_activations = row_activation::activations_from_value(&data["tableActivations"]);
        self.active_tables.clear();
        self.skin_data = Some(data);
        self.refresh_activation_view();
        self.rebuild_rows();
        self.skin_path = Some(skin_path);
        self.selected_skin = Some(name.to_string());
        self.selected_presets.clear();
        self.refresh_apply_units();
        // Preview: a skin load resets the panel to the empty state
        // and invalidates the caches (the original clears them when
        // the skin changes), then warms the cache in the background.
        self.reset_preview();
        self.preload_previews(cx);
        self.set_status(String::new(), false);
        // Mirror the Tauri app: selecting a skin records it as last skin.
        if self.cfg.last_skin.as_deref() != Some(name) {
            self.cfg.last_skin = Some(name.to_string());
            config_store::save(&self.config_dir, &self.cfg);
        }
    }

    /// Rebuild the flattened row list — and the virtual list's slot
    /// sizes — from the current scan data and collapsed set.
    fn rebuild_rows(&mut self) {
        let rows = match &self.skin_data {
            Some(data) => {
                let ctx = TableCtx {
                    expanded: &self.table_expanded,
                    sel: &self.table_sel,
                    active: &self.active_tables,
                    vis: &self.row_vis,
                    src_options: &self.src_options,
                    list_w: self.preset_list_w,
                };
                build_rows(data, &self.collapsed, &ctx)
            }
            None => Vec::new(),
        };
        self.row_sizes = Rc::new(rows.iter().map(|r| size(px(0.), px(r.slot))).collect());
        self.rows = rows;
    }

    // ── Table groups / row activation ────────────────────────────────

    /// Recompute the activation display maps for every table group,
    /// mirroring the render-refresh in preset-selector.js (it runs
    /// `computeActivationTargets` per table group on a throwaway sel
    /// copy; ours is pure to begin with). Merged by rowKey, which is
    /// globally unique.
    fn refresh_activation_view(&mut self) {
        self.row_vis.clear();
        self.src_options.clear();
        self.locked_rows.clear();
        let Some(data) = &self.skin_data else { return };
        let groups = core_groups(data);
        for g in groups.iter().filter(|g| g.kind == "table") {
            let sel = self.table_sel.get(&g.id).cloned().unwrap_or_default();
            let act = row_activation::compute_activation_targets(
                g.id,
                &groups,
                &self.table_expanded,
                &sel,
                &self.table_activations,
            );
            for rk in act.locked_value.into_keys() {
                self.locked_rows.insert(rk.clone());
                self.row_vis.entry(rk).or_default().locked = true;
            }
            for (rk, set) in act.disabled_options {
                self.row_vis.entry(rk).or_default().disabled.extend(set);
            }
            for (rk, set) in act.disabled_singles {
                self.row_vis.entry(rk).or_default().singles.extend(set);
            }
            self.src_options.extend(act.fired_src_options);
        }
    }

    /// Recompute the Apply button's unit count: loose selected
    /// presets (excluding those an active table group will apply)
    /// plus each active table's own units (itself + reached groups +
    /// chosen presets), per app.js `updateToolbarButtons`.
    fn refresh_apply_units(&mut self) {
        let mut total = 0usize;
        let mut covered: HashSet<i64> = HashSet::new();
        if let Some(data) = &self.skin_data {
            let groups = core_groups(data);
            for gid in &self.active_tables {
                let sel = self.table_sel.get(gid).cloned().unwrap_or_default();
                let u =
                    row_activation::collect_apply_units(*gid, &groups, &self.table_expanded, &sel);
                total += u.preset_ids.len() + u.group_ids.len();
                covered.extend(u.preset_ids);
            }
        }
        total += self
            .selected_presets
            .iter()
            .filter(|id| !covered.contains(id))
            .count();
        self.apply_units = total;
    }

    /// Persist the table state (the original debounces this 500ms
    /// behind every change via `saveTableState`; the shell writes
    /// immediately — same end state, one less timer).
    fn persist_table_state(&self) {
        if let Some(skin_path) = &self.skin_path {
            let _ = osc_core::preset_manager::set_table_state(
                skin_path,
                &row_activation::expanded_to_value(&self.table_expanded),
                &row_activation::sel_buckets_to_value(&self.table_sel),
                &row_activation::activations_to_value(&self.table_activations),
            );
        }
    }

    /// Activate a table group (header handler's `activate()`): make
    /// sure its expanded set exists, seed defaults, then run the
    /// activation fixed point so the persisted selections match what
    /// the rows display. NOTE: the JS activate path does not run the
    /// fixed point (a pre-existing display/apply skew in the
    /// original, only healed by the next option click or an editor
    /// resync); running it here keeps "what is shown active is what
    /// gets applied" true from the first click.
    fn activate_table(&mut self, gid: i64) {
        self.active_tables.insert(gid);
        self.table_expanded.entry(gid).or_default();
        let Some(data) = &self.skin_data else { return };
        let groups = core_groups(data);
        let mut sel = self.table_sel.get(&gid).cloned().unwrap_or_default();
        row_activation::seed_table_defaults(gid, &groups, &mut self.table_expanded, &mut sel);
        let prev_locked = self.locked_rows.clone();
        row_activation::run_activation_fixed_point(
            gid,
            &groups,
            &mut self.table_expanded,
            &mut sel,
            &self.table_activations,
            &prev_locked,
        );
        self.table_sel.insert(gid, sel);
    }

    /// Deactivate a table group (header handler's `deactivate()`):
    /// drop it from the active set and clear the expanded state of
    /// the group and its nested table groups (direct children,
    /// recursing into table ones — as the JS does). Selections are
    /// preserved.
    fn deactivate_table(&mut self, gid: i64) {
        self.active_tables.remove(&gid);
        let Some(data) = &self.skin_data else { return };
        let groups = core_groups(data);
        fn clear_exp(
            gid: i64,
            groups: &[osc_core::preset_manager::Group],
            expanded: &mut ExpandedMap,
        ) {
            expanded.remove(&gid);
            let Some(g) = groups.iter().find(|g| g.id == gid) else {
                return;
            };
            for c in &g.children {
                if c.kind == "group" {
                    if let Some(sub) = groups.iter().find(|g| g.id == c.id) {
                        if sub.kind == "table" {
                            clear_exp(sub.id, groups, expanded);
                        }
                    }
                }
            }
        }
        clear_exp(gid, &groups, &mut self.table_expanded);
    }

    /// Table group header click (preset-selector.js header handler):
    /// Ctrl toggles just this group; a plain click makes it the sole
    /// active thing (clearing loose presets and other tables), or
    /// deactivates it when it already is the sole active thing.
    fn toggle_table(&mut self, gid: i64, ctrl: bool, cx: &mut Context<Self>) {
        let was_active = self.active_tables.contains(&gid);
        if ctrl {
            if was_active {
                self.deactivate_table(gid);
            } else {
                self.activate_table(gid);
            }
        } else {
            let sole =
                was_active && self.active_tables.len() == 1 && self.selected_presets.is_empty();
            if sole {
                self.deactivate_table(gid);
            } else {
                self.selected_presets.clear();
                self.active_tables.clear();
                self.activate_table(gid);
            }
        }
        self.refresh_activation_view();
        self.refresh_apply_units();
        self.rebuild_rows();
        self.persist_table_state();
        cx.notify();
    }

    /// Option chip click (preset-selector.js table-option handler):
    /// locked rows and disabled options ignore clicks. A preset pick
    /// collapses the row's group expansions (mutex); a group pick
    /// selects and expands it (mutex against the row's other groups).
    /// The activation fixed point then re-runs for the scope.
    fn click_chip(
        &mut self,
        scope_gid: i64,
        row_key: String,
        key: OptKey,
        disabled: bool,
        cx: &mut Context<Self>,
    ) {
        if disabled || self.locked_rows.contains(&row_key) {
            return;
        }
        let Some(data) = &self.skin_data else { return };
        let groups = core_groups(data);
        let Some(scope) = groups.iter().find(|g| g.id == scope_gid) else {
            return;
        };
        let owner = row_activation::parse_owner_gid(&row_key, &groups, scope_gid);
        let row = row_activation::collect_table_rows(scope, &groups, &self.table_expanded)
            .into_iter()
            .find(|r| r.row_key == row_key);
        let mut sel = self.table_sel.get(&scope_gid).cloned().unwrap_or_default();
        match key {
            OptKey::Preset(_) => {
                if let Some(row) = &row {
                    for o in &row.options {
                        if let OptKey::Group(gid) = o.key {
                            if let Some(set) = self.table_expanded.get_mut(&owner) {
                                set.remove(&gid);
                            }
                        }
                    }
                }
                sel.insert(row_key.clone(), key);
            }
            OptKey::Group(child) => {
                if sel.get(&row_key) == Some(&key) {
                    return; // already selected (the JS returns early)
                }
                if let Some(row) = &row {
                    for o in &row.options {
                        if let OptKey::Group(gid) = o.key {
                            if gid != child {
                                if let Some(set) = self.table_expanded.get_mut(&owner) {
                                    set.remove(&gid);
                                }
                            }
                        }
                    }
                }
                sel.insert(row_key.clone(), key);
                self.table_expanded.entry(owner).or_default().insert(child);
            }
        }
        let prev_locked = self.locked_rows.clone();
        row_activation::run_activation_fixed_point(
            scope_gid,
            &groups,
            &mut self.table_expanded,
            &mut sel,
            &self.table_activations,
            &prev_locked,
        );
        self.table_sel.insert(scope_gid, sel);
        self.refresh_activation_view();
        self.refresh_apply_units();
        self.rebuild_rows();
        self.persist_table_state();
        cx.notify();
    }

    // ── Preview panel (preset-selector.js showPreview) ─────────────

    /// Back to the empty hint state: invalidate pending loads,
    /// restores and sequence cycles, and drop the per-skin caches
    /// (the original clears them when the skin changes).
    fn reset_preview(&mut self) {
        self.pv_gen += 1;
        self.pv_restore_seq += 1;
        self.pv_target = None;
        self.pv_media = PvMedia::Placeholder;
        self.pv_vars = Vec::new();
        self.pv_seq.clear();
        self.pv_hover = None;
        self.pv_panel_hover = false;
        self.pv_cache.clear();
        self.pv_cache_order.clear();
        self.pv_requested.clear();
        self.pv_cache_skin = self.selected_skin.clone();
        self.pv_vars_cache.clear();
    }

    /// Cache lookup with LRU touch. `Some(Some(img))` = decoded,
    /// `Some(None)` = known missing, `None` = not resolved yet
    /// (absent or still loading).
    fn pv_cached(&mut self, rel: &str) -> Option<Option<Arc<RenderImage>>> {
        if !self.pv_cache.contains_key(rel) {
            return None;
        }
        if let Some(pos) = self.pv_cache_order.iter().position(|k| k == rel) {
            let k = self.pv_cache_order.remove(pos).expect("position found");
            self.pv_cache_order.push_back(k);
        }
        match self.pv_cache.get(rel) {
            Some(PvEntry::Ready(img)) => Some(Some(img.clone())),
            Some(PvEntry::Missing) => Some(None),
            _ => None,
        }
    }

    fn pv_cache_put(&mut self, rel: String, entry: PvEntry) {
        if self.pv_cache.insert(rel.clone(), entry).is_none() {
            self.pv_cache_order.push_back(rel);
        }
        while self.pv_cache_order.len() > preview::PREVIEW_CACHE_CAP {
            if let Some(old) = self.pv_cache_order.pop_front() {
                self.pv_cache.remove(&old);
            }
        }
    }

    /// Display `target` in the panel (preset-selector.js
    /// `showPreview`): same-target calls are dropped; name and
    /// description land immediately; cached media renders at once;
    /// uncached media starts loading behind the original's delay
    /// (200 ms single image, 100 ms sequence) with the "no preview"
    /// placeholder showing meanwhile — the original's exact staging.
    fn show_preview(&mut self, target: PreviewTarget, cx: &mut Context<Self>) {
        // The original dedupes on the target alone; the shell also
        // compares the variable set, because a selection change can
        // keep the target while widening the vars section.
        if self
            .pv_target
            .as_ref()
            .is_some_and(|t| t.key == target.key && t.var_ids == target.var_ids)
        {
            return;
        }
        self.pv_restore_seq += 1;
        self.pv_gen += 1;
        let gen = self.pv_gen;
        self.pv_seq.clear();
        if target.kind == "sequence" && !target.frames.is_empty() {
            self.pv_media = PvMedia::Placeholder;
            self.start_sequence_load(target.clone(), gen, cx);
        } else if let Some(rel) = target.path.clone() {
            match self.pv_cached(&rel) {
                Some(Some(img)) => self.pv_media = PvMedia::Image(img),
                Some(None) => self.pv_media = PvMedia::Missing,
                None => {
                    self.pv_media = PvMedia::Placeholder;
                    self.start_image_load(rel, gen, 200, cx);
                }
            }
        } else {
            self.pv_media = PvMedia::Placeholder;
        }
        // Variables section: instant from the per-skin cache, else
        // built on a background thread (the original awaits an IPC
        // round-trip for the same data).
        self.pv_vars = Vec::new();
        if !target.var_ids.is_empty() {
            let vkey = format!(
                "vars:{}",
                target
                    .var_ids
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            );
            if let Some(rows) = self.pv_vars_cache.get(&vkey) {
                self.pv_vars = rows.clone();
            } else if let Some(skin_path) = self.skin_path.clone() {
                let ids = target.var_ids.clone();
                cx.spawn(async move |this, cx| {
                    let rows = cx
                        .background_executor()
                        .spawn(async move { compute_var_rows(&skin_path, &ids) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.pv_gen == gen {
                            this.pv_vars_cache.insert(vkey, rows.clone());
                            this.pv_vars = rows;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        self.pv_target = Some(target);
        cx.notify();
    }

    /// Delayed single-image decode (the original's hoverTimer
    /// path): the wait comes first — a superseding target cancels
    /// the load before it starts, like clearTimeout — then the
    /// decode runs on the background executor. The result always
    /// lands in the cache, and in the panel only if this target is
    /// still current (generation guard).
    fn start_image_load(&mut self, rel: String, gen: u64, delay_ms: u64, cx: &mut Context<Self>) {
        let Some(skin_path) = self.skin_path.clone() else {
            return;
        };
        let abs = PathBuf::from(&skin_path).join(&rel);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay_ms))
                .await;
            let alive = this
                .update(cx, |this, _cx| this.pv_gen == gen)
                .unwrap_or(false);
            if !alive {
                return;
            }
            let decoded = cx
                .background_executor()
                .spawn(async move { preview::decode_preview_image(&abs, None) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pv_cache_put(
                    rel,
                    match &decoded {
                        Some(img) => PvEntry::Ready(img.clone()),
                        None => PvEntry::Missing,
                    },
                );
                if this.pv_gen == gen {
                    this.pv_media = match decoded {
                        Some(img) => PvMedia::Image(img),
                        None => PvMedia::Missing,
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Sequence preview: after the original's 100 ms delay, decode
    /// every frame; show the first, then cycle the rest at the
    /// stored frame rate (−1 cycles the whole set in one second).
    /// Frames that fail to decode drop out, as in the original.
    fn start_sequence_load(&mut self, target: PreviewTarget, gen: u64, cx: &mut Context<Self>) {
        let Some(skin_path) = self.skin_path.clone() else {
            return;
        };
        let base = PathBuf::from(&skin_path);
        let frames = target.frames.clone();
        let fps = target.fps;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let alive = this
                .update(cx, |this, _cx| this.pv_gen == gen)
                .unwrap_or(false);
            if !alive {
                return;
            }
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    frames
                        .iter()
                        .filter_map(|f| preview::decode_preview_image(&base.join(f), None))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.pv_gen != gen {
                    return;
                }
                if decoded.is_empty() {
                    this.pv_media = PvMedia::Missing;
                    cx.notify();
                    return;
                }
                this.pv_seq = decoded;
                this.pv_seq_ix = 0;
                this.pv_media = PvMedia::Image(this.pv_seq[0].clone());
                cx.notify();
                if this.pv_seq.len() < 2 {
                    return;
                }
                let interval_ms = if fps == -1 {
                    1000 / this.pv_seq.len() as i64
                } else {
                    1000 / fps.max(1)
                }
                .max(5) as u64;
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(interval_ms))
                        .await;
                    let cont = this
                        .update(cx, |this, cx| {
                            if this.pv_gen != gen || this.pv_seq.len() < 2 {
                                return false;
                            }
                            this.pv_seq_ix = (this.pv_seq_ix + 1) % this.pv_seq.len();
                            this.pv_media = PvMedia::Image(this.pv_seq[this.pv_seq_ix].clone());
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !cont {
                        break;
                    }
                })
                .detach();
            });
        })
        .detach();
    }

    /// The selection-driven preview (preset-selector.js
    /// `showSelectedPreview`): the first selected preset, with the
    /// variables of ALL selected presets. Table-group selections
    /// are nested and intentionally land on the empty state, as in
    /// the original.
    fn restore_selected_preview(&mut self, cx: &mut Context<Self>) {
        match self.selected_preview_target() {
            Some(t) => self.show_preview(t, cx),
            None => {
                if self.pv_target.is_some() {
                    self.pv_restore_seq += 1;
                    self.pv_gen += 1;
                    self.pv_target = None;
                    self.pv_media = PvMedia::Placeholder;
                    self.pv_vars = Vec::new();
                    self.pv_seq.clear();
                    cx.notify();
                }
            }
        }
    }

    fn selected_preview_target(&self) -> Option<PreviewTarget> {
        let data = self.skin_data.as_ref()?;
        // The original scans its per-group selection buckets in
        // order; the shell's selection is a flat set, so the lowest
        // id stands in for "first" (the vars still cover them all).
        let pid = *self.selected_presets.iter().min()?;
        let mut t = preview::preset_target(data, pid)?;
        let mut ids: Vec<i64> = self.selected_presets.iter().copied().collect();
        ids.sort_unstable();
        t.var_ids = ids;
        Some(t)
    }

    /// Leaving a row (or the panel) schedules the fallback to the
    /// selected preset's preview after the original's 1 s delay —
    /// unless the pointer settles on the panel while the current
    /// preview carries media (a media-less hover is never held).
    fn schedule_restore(&mut self, cx: &mut Context<Self>) {
        self.pv_restore_seq += 1;
        let seq = self.pv_restore_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1000))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.pv_restore_seq != seq {
                    return;
                }
                let held = this.pv_panel_hover
                    && this.pv_target.as_ref().is_some_and(|t| t.path.is_some());
                if !held {
                    this.restore_selected_preview(cx);
                }
            });
        })
        .detach();
    }

    /// Pointer entered a preset row, group header, table chip or
    /// table label: cancel any pending restore and show that target
    /// (preset-selector.js mouseenter).
    fn hover_enter(&mut self, target: PreviewTarget, cx: &mut Context<Self>) {
        self.pv_restore_seq += 1;
        self.pv_hover = Some(target.clone());
        self.show_preview(target, cx);
    }

    /// Pointer left a hover target. A stale leave (a newer enter
    /// already replaced the hover) is ignored — DOM mouseleave
    /// ordering guarantees this in the browser; here it is checked
    /// explicitly by target key.
    fn hover_leave(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.pv_hover.as_ref().is_some_and(|t| t.key == key) {
            self.pv_hover = None;
            self.schedule_restore(cx);
        }
    }

    /// Pointer over the preview panel itself: entering holds a
    /// media-carrying preview (and re-arms the restore timer for a
    /// media-less one, as the JS does); leaving schedules the
    /// restore.
    fn panel_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.pv_panel_hover = hovered;
        if hovered {
            if self.pv_target.as_ref().is_some_and(|t| t.path.is_some()) {
                self.pv_restore_seq += 1;
            } else {
                self.schedule_restore(cx);
            }
        } else {
            self.schedule_restore(cx);
        }
    }

    /// Warm the preview cache for the current skin
    /// (preset-selector.js `preloadPreviews`): every preset's and
    /// group's previewPath decodes in the background so hovers
    /// render instantly. Guarded by `pv_requested`, so an evicted
    /// entry is never re-fetched on later renders.
    fn preload_previews(&mut self, cx: &mut Context<Self>) {
        let Some(data) = &self.skin_data else { return };
        let Some(skin_path) = self.skin_path.clone() else {
            return;
        };
        let mut rels: Vec<String> = Vec::new();
        if let Some(arr) = data["presets"].as_array() {
            for p in arr {
                if let Some(r) = p["meta"]["previewPath"].as_str().filter(|s| !s.is_empty()) {
                    rels.push(r.to_string());
                }
            }
        }
        if let Some(arr) = data["groups"].as_array() {
            for g in arr {
                if let Some(r) = g["previewPath"].as_str().filter(|s| !s.is_empty()) {
                    rels.push(r.to_string());
                }
            }
        }
        for rel in rels {
            if !self.pv_requested.insert(rel.clone()) {
                continue;
            }
            self.pv_cache_put(rel.clone(), PvEntry::Loading);
            let abs = PathBuf::from(&skin_path).join(&rel);
            cx.spawn(async move |this, cx| {
                let decoded = cx
                    .background_executor()
                    .spawn(async move { preview::decode_preview_image(&abs, None) })
                    .await;
                let _ = this.update(cx, |this, _cx| {
                    // Fill only the slot this preload opened; a hover
                    // load may have beaten it with a fresher result.
                    if matches!(this.pv_cache.get(&rel), Some(PvEntry::Loading)) {
                        this.pv_cache_put(
                            rel,
                            match decoded {
                                Some(img) => PvEntry::Ready(img),
                                None => PvEntry::Missing,
                            },
                        );
                    }
                });
            })
            .detach();
        }
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        if let Some(osu_path) = self.cfg.osu_path.clone() {
            self.skins = skin_scanner::scan_skins(&osu_path);
            self.refilter();
            if let Some(name) = self.selected_skin.clone() {
                if self.skins.iter().any(|s| s.name == name) {
                    self.load_skin(&name, cx);
                }
            }
            self.set_status(ui_text::text("toast.skinsRefreshed"), false);
        }
        cx.notify();
    }

    /// Feedback for controls whose feature is not implemented in the
    /// GPUI build yet. Round 2 shipped these as dead buttons (icon
    /// only, no handler); a click must at least say so.
    fn not_implemented(&mut self, cx: &mut Context<Self>) {
        self.set_status(ui_text::text("toast.notImplemented"), false);
        cx.notify();
    }

    /// Toolbar language button: real zh-CN ↔ en toggle. Language state
    /// lives in osc-core's i18n; the choice is persisted as cfg.locale
    /// (the same field the Tauri app stored) and the search box
    /// placeholder is re-localised in place.
    fn toggle_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if i18n::current() == "zh-CN" {
            "en"
        } else {
            "zh-CN"
        };
        i18n::set_locale(next);
        self.cfg.locale = Some(next.to_string());
        config_store::save(&self.config_dir, &self.cfg);
        self.skin_search.update(cx, |state, cx| {
            state.set_placeholder(ui_text::text("sidebar.searchSkin"), window, cx)
        });
        self.edit_name.update(cx, |state, cx| {
            state.set_placeholder(ui_text::text("preset.namePlaceholder"), window, cx)
        });
        self.edit_desc.update(cx, |state, cx| {
            state.set_placeholder(ui_text::text("preset.descPlaceholder"), window, cx)
        });
        cx.notify();
    }

    /// Escape layer 3 in the original (app.js): drop the skin
    /// selection and return to the welcome state, clearing last_skin.
    fn deselect_skin(&mut self, cx: &mut Context<Self>) {
        self.selected_skin = None;
        self.skin_path = None;
        self.skin_data = None;
        self.table_expanded.clear();
        self.table_sel.clear();
        self.table_activations.clear();
        self.active_tables.clear();
        self.row_vis.clear();
        self.src_options.clear();
        self.locked_rows.clear();
        self.apply_units = 0;
        self.rebuild_rows();
        self.selected_presets.clear();
        self.reset_preview();
        self.custom_text1.clear();
        self.custom_text2.clear();
        self.accent_hue = DEFAULT_ACCENT_HUE;
        if self.cfg.last_skin.is_some() {
            self.cfg.last_skin = None;
            config_store::save(&self.config_dir, &self.cfg);
        }
        cx.notify();
    }

    // ── Edit mode ────────────────────────────────────────────────

    fn rebuild_edit_rows(&mut self) {
        self.edit_rows = match &self.skin_data {
            Some(data) => build_edit_rows(data, &self.edit_collapsed),
            None => Vec::new(),
        };
    }

    /// Re-scan the current skin and rebuild every derived list,
    /// without touching selections (the post-save refresh; the
    /// original re-runs `scanPresets` the same way).
    fn refresh_skin_data(&mut self, cx: &mut Context<Self>) {
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        let data = osc_core::preset_manager::scan_skin(&sp);
        self.accent_hue = data["accentHue"]
            .as_f64()
            .map(|h| h as f32)
            .unwrap_or(DEFAULT_ACCENT_HUE);
        self.custom_text1 = data["customText1"].as_str().unwrap_or("").to_string();
        self.custom_text2 = data["customText2"].as_str().unwrap_or("").to_string();
        self.skin_data = Some(data);
        self.refresh_activation_view();
        self.rebuild_rows();
        self.rebuild_edit_rows();
        cx.notify();
    }

    fn edit_values(&self, cx: &Context<Self>) -> (String, String, String) {
        (
            self.edit_name.read(cx).value().to_string(),
            self.edit_desc.read(cx).value().to_string(),
            self.edit_preview_path.read(cx).value().to_string(),
        )
    }

    fn refresh_edit_dirty(&mut self, cx: &mut Context<Self>) {
        if self.edit_target != EditTarget::None {
            self.edit_dirty = self.edit_values(cx) != self.edit_snapshot || self.edit_actions_dirty;
        }
        cx.notify();
    }

    /// Load a target into the editor (preset-editor.js's
    /// loadPresetIntoEditor / loadGroupIntoEditor / resetNew). The
    /// snapshot is set BEFORE the input values so the loads read as
    /// clean. Only a new preset forces the basic tab; other targets
    /// keep the active tab, like the original's re-render.
    fn load_edit_target(
        &mut self,
        target: EditTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target == EditTarget::New {
            self.edit_tab = EditTab::Basic;
        }
        self.edit_target = target.clone();
        let (name, desc, pv) = match &target {
            EditTarget::None => {
                self.edit_loaded = None;
                self.edit_is_table = false;
                (String::new(), String::new(), String::new())
            }
            EditTarget::New => {
                self.edit_loaded = Some(serde_json::json!({
                    "meta": {}, "actions": empty_actions()
                }));
                self.edit_is_table = false;
                (String::new(), String::new(), String::new())
            }
            EditTarget::Preset(id) => {
                self.edit_is_table = false;
                match self
                    .skin_path
                    .clone()
                    .and_then(|sp| osc_core::preset_manager::load_preset(&sp, *id))
                {
                    Some(v) => {
                        let t = (
                            v["meta"]["name"].as_str().unwrap_or("").to_string(),
                            v["meta"]["description"].as_str().unwrap_or("").to_string(),
                            v["meta"]["previewPath"].as_str().unwrap_or("").to_string(),
                        );
                        self.edit_loaded = Some(v);
                        t
                    }
                    None => {
                        self.edit_loaded = None;
                        (String::new(), String::new(), String::new())
                    }
                }
            }
            EditTarget::Group(id) => {
                let g = self.skin_data.as_ref().and_then(|d| {
                    d["groups"]
                        .as_array()?
                        .iter()
                        .find(|g| g["id"].as_i64() == Some(*id))
                        .cloned()
                });
                match g {
                    Some(g) => {
                        self.edit_is_table = g["type"].as_str() == Some("table");
                        let mut meta = serde_json::Map::new();
                        meta.insert(
                            "name".into(),
                            Value::String(g["name"].as_str().unwrap_or("").to_string()),
                        );
                        meta.insert(
                            "description".into(),
                            Value::String(g["description"].as_str().unwrap_or("").to_string()),
                        );
                        meta.insert(
                            "previewPath".into(),
                            Value::String(g["previewPath"].as_str().unwrap_or("").to_string()),
                        );
                        for k in ["previewKind", "previewFrames", "previewFps"] {
                            if let Some(v) = g.get(k) {
                                if !v.is_null() {
                                    meta.insert(k.into(), v.clone());
                                }
                            }
                        }
                        let actions = if g["actions"].is_object() {
                            g["actions"].clone()
                        } else {
                            empty_actions()
                        };
                        let t = (
                            meta["name"].as_str().unwrap_or("").to_string(),
                            meta["description"].as_str().unwrap_or("").to_string(),
                            meta["previewPath"].as_str().unwrap_or("").to_string(),
                        );
                        self.edit_loaded = Some(Value::Object({
                            let mut m = serde_json::Map::new();
                            m.insert("meta".into(), Value::Object(meta));
                            m.insert("actions".into(), actions);
                            m
                        }));
                        t
                    }
                    None => {
                        self.edit_loaded = None;
                        self.edit_is_table = false;
                        (String::new(), String::new(), String::new())
                    }
                }
            }
        };
        self.edit_snapshot = (name.clone(), desc.clone(), pv.clone());
        self.edit_dirty = false;
        self.edit_name
            .update(cx, |s, cx| s.set_value(name, window, cx));
        self.edit_desc
            .update(cx, |s, cx| s.set_value(desc, window, cx));
        self.edit_preview_path
            .update(cx, |s, cx| s.set_value(pv.clone(), window, cx));
        // Phase 2: reset the operation-table state for the new
        // target and rebuild the row inputs from its actions.
        self.edit_actions_dirty = false;
        self.ini_sel.clear();
        self.ini_anchor = None;
        self.ini_expanded.clear();
        self.file_sel.clear();
        self.file_anchor = None;
        self.file_expanded.clear();
        self.ini_section = String::new();
        self.ini_section_open = false;
        self.ini_key_open = false;
        self.ini_key_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.ini_keys_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.sync_ini_inputs(window, cx);
        self.sync_file_inputs(window, cx);
        // Phase 3: same reset for the tint + layer tables.
        self.tint_sel.clear();
        self.tint_anchor = None;
        self.tint_expanded.clear();
        self.tint_stage = None;
        self.tint_stage_for = None;
        self.tint_mode_open = false;
        self.tint_var_open = false;
        self.tint_preview = None;
        self.tint_preview_missing = false;
        self.layer_sel.clear();
        self.layer_anchor = None;
        self.layer_inner_sel.clear();
        self.layer_inner_anchor = None;
        self.layer_tint_view = false;
        self.layer_tint_inputs = Vec::new();
        self.layer_tint_for = None;
        self.layer_var_for = None;
        self.layer_preview = None;
        self.layer_preview_missing = false;
        self.sync_tint_inputs(window, cx);
        self.sync_layer_inputs(window, cx);
        self.refresh_edit_var_values();
        // Basic-tab thumbnail of the preview image, decoded in the
        // background under a generation guard (preview.rs pipeline).
        self.refresh_edit_thumb(cx);
        cx.notify();
    }

    /// (Re)decode the basic tab's preview thumbnail for the path in
    /// the preview input (a sequence's first frame is stored as the
    /// path itself), guarded by the generation counter so a stale
    /// decode never lands. A finished load with no image is the
    /// original's `#preview-missing` state.
    fn refresh_edit_thumb(&mut self, cx: &mut Context<Self>) {
        self.edit_thumb = None;
        self.edit_thumb_missing = false;
        self.edit_thumb_gen += 1;
        let pv = self.edit_preview_path.read(cx).value().to_string();
        if pv.is_empty() {
            return;
        }
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        let gen = self.edit_thumb_gen;
        let abs = PathBuf::from(sp).join(&pv);
        cx.spawn(async move |this, cx| {
            let img = cx
                .background_executor()
                .spawn(async move { preview::decode_preview_image(&abs, None) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.edit_thumb_gen == gen {
                    this.edit_thumb_missing = img.is_none();
                    this.edit_thumb = img;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The current target's preview meta as the editor keeps it
    /// (mirrors `getPreviewMeta`): kind / frames / fps ride in
    /// `edit_loaded`'s meta next to the path input's value.
    fn edit_preview_meta(&self) -> (String, Vec<String>, i64) {
        let meta = self.edit_loaded.as_ref().map(|v| &v["meta"]);
        let kind = meta
            .and_then(|m| m["previewKind"].as_str())
            .unwrap_or("image")
            .to_string();
        let frames: Vec<String> = meta
            .and_then(|m| m["previewFrames"].as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|f| f.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let fps = meta.and_then(|m| m["previewFps"].as_i64()).unwrap_or(12);
        (kind, frames, fps)
    }

    /// Write preview meta (mirrors `setPreviewMeta`): the path goes
    /// to the path input (its Change event re-evaluates dirtiness
    /// against the snapshot), kind/frames/fps into the loaded blob
    /// so both save paths pick them up. An image kind drops the
    /// sequence fields, exactly like the original's setter.
    fn set_edit_preview_meta(
        &mut self,
        path: Option<&str>,
        kind: &str,
        frames: &[String],
        fps: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_preview_path.update(cx, |s, cx| {
            s.set_value(path.unwrap_or("").to_string(), window, cx)
        });
        if let Some(meta) = self
            .edit_loaded
            .as_mut()
            .and_then(|v| v["meta"].as_object_mut())
        {
            if kind == "sequence" && !frames.is_empty() {
                meta.insert("previewKind".into(), Value::String("sequence".into()));
                meta.insert(
                    "previewFrames".into(),
                    Value::Array(frames.iter().map(|f| Value::String(f.clone())).collect()),
                );
                meta.insert("previewFps".into(), Value::Number(fps.into()));
            } else {
                meta.remove("previewKind");
                meta.remove("previewFrames");
                meta.remove("previewFps");
            }
        }
        self.refresh_edit_thumb(cx);
        cx.notify();
    }

    /// Click on the preview upload zone / change button
    /// (preview-upload.js `doFileDialog`): native picker in the
    /// current preview's directory (else the skin root), results
    /// resolved to skin-relative paths; files outside the skin are
    /// rejected with the original's warning. One pick = an image,
    /// several = a sequence (which then asks for its frame rate).
    fn pick_preview_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sp) = self.skin_path.clone() else {
            self.set_status(ui_text::text("preview.selectSkinFirst"), true);
            cx.notify();
            return;
        };
        let cur = self.edit_preview_path.read(cx).value().to_string();
        let initial = {
            let cur_path = PathBuf::from(&cur);
            let abs = if cur_path.is_absolute() {
                cur_path
            } else {
                PathBuf::from(&sp).join(&cur_path)
            };
            abs.parent()
                .filter(|p| p.is_dir())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(sp.clone())
        };
        cx.spawn_in(window, async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { file_dialog::pick_image_files_native(Some(&initial)) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if picked.is_empty() {
                    return;
                }
                // Skin-relative resolution (backslash-normalised,
                // like the original's `toRel`).
                let sk = sp.replace('\\', "/");
                let rels: Vec<String> = picked
                    .iter()
                    .filter_map(|p| {
                        let norm = p.to_string_lossy().replace('\\', "/");
                        norm.strip_prefix(&sk)
                            .map(|r| r.trim_start_matches('/').to_string())
                            .filter(|r| !r.is_empty())
                    })
                    .collect();
                if rels.is_empty() {
                    this.set_status(ui_text::text("preview.outsideSkin"), true);
                    cx.notify();
                    return;
                }
                if rels.len() == 1 {
                    this.set_edit_preview_meta(Some(&rels[0]), "image", &[], 12, window, cx);
                } else {
                    // Sequence: ask for the rate first; the frames
                    // land only when the prompt confirms.
                    this.open_fps_prompt(rels, window, cx);
                }
            });
        })
        .detach();
    }

    fn open_fps_prompt(
        &mut self,
        frames: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, _, fps) = self.edit_preview_meta();
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(fps.to_string(), window, cx);
            s
        });
        let fh = input.read(cx).focus_handle(cx);
        window.focus(&fh);
        self.modal = Some(Modal::FpsPrompt { input, frames });
        cx.notify();
    }

    /// `promptFps`'s normalisation: 0 is invalid and clamps to −1
    /// ("all frames within one second"); anything else floors at 1.
    fn confirm_fps_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::FpsPrompt { input, frames }) = &self.modal else {
            return;
        };
        let raw: i64 = input.read(cx).value().trim().parse().unwrap_or(12);
        let frames = frames.clone();
        self.modal = None;
        let fps = if raw == 0 {
            -1
        } else if raw == -1 {
            -1
        } else {
            raw.max(1)
        };
        if let Some(first) = frames.first() {
            self.set_edit_preview_meta(Some(first), "sequence", &frames, fps, window, cx);
        }
        cx.notify();
    }

    /// Save the current target through osc-core (preset-editor.js
    /// `doSave` / `doSaveGroup`). The Input states are the source of
    /// truth, so the original's blur-to-commit step has no analogue
    /// here. Returns success so the dirty guard can proceed.
    // ── Operation tables (edit mode phase 2) ───────────────────
    // Ports of ini-editor.js / file-copy-editor.js. Row text inputs
    // live in `ini_inputs` / `file_inputs` and are flushed into the
    // loaded entry before every structural change and before save,
    // with the original's commit-time normalisation applied at
    // flush — the persisted result matches the original's
    // change-event commits.

    fn ini_entries(&self) -> Vec<Value> {
        self.edit_loaded
            .as_ref()
            .and_then(|e| e["actions"]["skinIni"].as_array().cloned())
            .unwrap_or_default()
    }

    fn set_ini_entries(&mut self, entries: Vec<Value>) {
        if let Some(e) = self.edit_loaded.as_mut() {
            e["actions"]["skinIni"] = Value::Array(entries);
        }
        self.edit_actions_dirty = true;
    }

    /// The file table's unified view (file-copy-editor.js
    /// `getUnifiedOps`): copies first, then deletes, each tagged
    /// with a runtime-only `_type`.
    fn unified_ops(&self) -> Vec<Value> {
        let mut ops = Vec::new();
        if let Some(e) = &self.edit_loaded {
            for c in e["actions"]["fileCopies"].as_array().into_iter().flatten() {
                ops.push(serde_json::json!({
                    "_type": "copy",
                    "source": c["source"].as_str().unwrap_or(""),
                    "destination": c["destination"].as_str().unwrap_or(""),
                    "exact": c["exact"].as_bool().unwrap_or(false),
                }));
            }
            for d in e["actions"]["fileDeletes"].as_array().into_iter().flatten() {
                ops.push(serde_json::json!({
                    "_type": "delete",
                    "path": d["path"].as_str().unwrap_or(""),
                    "exact": d["exact"].as_bool().unwrap_or(false),
                }));
            }
        }
        ops
    }

    /// Split the unified view back into the two stored arrays,
    /// order preserved within each bucket (file-copy-editor.js
    /// `applyFileOps`).
    fn set_unified_ops(&mut self, ops: &[Value]) {
        let mut copies = Vec::new();
        let mut deletes = Vec::new();
        for op in ops {
            if op["_type"].as_str() == Some("delete") {
                deletes.push(serde_json::json!({
                    "path": op["path"].as_str().unwrap_or(""),
                    "exact": op["exact"].as_bool().unwrap_or(false),
                }));
            } else {
                copies.push(serde_json::json!({
                    "source": op["source"].as_str().unwrap_or(""),
                    "destination": op["destination"].as_str().unwrap_or(""),
                    "exact": op["exact"].as_bool().unwrap_or(false),
                }));
            }
        }
        if let Some(e) = self.edit_loaded.as_mut() {
            e["actions"]["fileCopies"] = Value::Array(copies);
            e["actions"]["fileDeletes"] = Value::Array(deletes);
        }
        self.edit_actions_dirty = true;
    }

    fn refresh_edit_var_values(&mut self) {
        self.edit_var_values.clear();
        let Some(sp) = self.skin_path.as_deref() else {
            return;
        };
        if let Ok(vars) = osc_core::preset_manager::list_color_vars(sp) {
            self.edit_tint_vars = vars.clone();
            for v in vars {
                if v.kind == "rgb" || v.kind == "rgba" {
                    self.edit_var_values
                        .insert(format!("{}:{}", v.kind, v.name), v.value.clone());
                }
            }
        }
    }

    /// Rebuild the per-row inputs from the loaded entry. Called on
    /// target load and after every structural change so the input
    /// vectors stay parallel to their data arrays.
    fn sync_ini_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ini_inputs = self
            .ini_entries()
            .iter()
            .map(|e| {
                // The box always shows the stored string verbatim:
                // for a `var:` reference that is the reference
                // itself; the swatch beside it carries the resolved
                // colour. (An earlier version resolved the variable
                // into the box like ini-editor.js `displayColorVal`
                // does on a cache hit — that left a flush one
                // mistake away from writing the literal back over
                // the reference, and did not match the original's
                // un-resolved presentation of the same row.)
                let raw = e["value"].as_str().unwrap_or("").to_string();
                cx.new(|cx| {
                    let mut st = InputState::new(window, cx);
                    st.set_value(raw, window, cx);
                    st
                })
            })
            .collect();
    }

    fn sync_file_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_inputs = self
            .unified_ops()
            .iter()
            .map(|op| {
                let v = if op["_type"].as_str() == Some("copy") {
                    op["destination"].as_str().unwrap_or("").to_string()
                } else {
                    String::new()
                };
                cx.new(|cx| {
                    let mut st = InputState::new(window, cx)
                        .placeholder(ui_text::text("file.destPlaceholder"));
                    st.set_value(v, window, cx);
                    st
                })
            })
            .collect();
    }

    // ── Phase 3: tint + layer data access ─────────────────────

    fn tint_entries(&self) -> Vec<Value> {
        self.edit_loaded
            .as_ref()
            .and_then(|e| e["actions"]["fileTints"].as_array().cloned())
            .unwrap_or_default()
    }

    fn set_tint_entries(&mut self, entries: Vec<Value>) {
        if let Some(e) = self.edit_loaded.as_mut() {
            e["actions"]["fileTints"] = Value::Array(entries);
        }
        self.edit_actions_dirty = true;
    }

    fn layer_stacks(&self) -> Vec<Value> {
        self.edit_loaded
            .as_ref()
            .and_then(|e| e["actions"]["fileLayers"].as_array().cloned())
            .unwrap_or_default()
    }

    fn set_layer_stacks(&mut self, stacks: Vec<Value>) {
        if let Some(e) = self.edit_loaded.as_mut() {
            e["actions"]["fileLayers"] = Value::Array(stacks);
        }
        self.edit_actions_dirty = true;
    }

    /// The tint edit targets (tint-editor.js `getEditTargets`):
    /// the selection when non-empty, else the anchor row.
    fn tint_targets(&self) -> Vec<usize> {
        let n = self.tint_entries().len();
        if self.tint_sel.is_empty() {
            return self.tint_anchor.filter(|a| *a < n).into_iter().collect();
        }
        let mut v: Vec<usize> = self.tint_sel.iter().copied().filter(|i| *i < n).collect();
        v.sort_unstable();
        v
    }

    /// The selected layer stack's index, when exactly one stack
    /// is selected (the detail panel + preview work on one stack;
    /// a multi-selection shows the original's hint instead).
    fn layer_current(&self) -> Option<usize> {
        if self.layer_sel.len() == 1 {
            let i = *self.layer_sel.iter().next().unwrap();
            if i < self.layer_stacks().len() {
                return Some(i);
            }
        }
        None
    }

    fn sync_tint_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tint_inputs = self
            .tint_entries()
            .iter()
            .map(|e| {
                let v = e["destination"].as_str().unwrap_or("").to_string();
                cx.new(|cx| {
                    let mut st = InputState::new(window, cx)
                        .placeholder(ui_text::text("tint.destPlaceholder"));
                    st.set_value(v, window, cx);
                    st
                })
            })
            .collect();
    }

    fn sync_layer_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layer_inputs = self
            .layer_stacks()
            .iter()
            .map(|s| {
                let v = s["destination"].as_str().unwrap_or("").to_string();
                cx.new(|cx| {
                    let mut st = InputState::new(window, cx)
                        .placeholder(ui_text::text("layer.destPlaceholder"));
                    st.set_value(v, window, cx);
                    st
                })
            })
            .collect();
    }

    /// Rebuild the tint stage inputs from the anchor entry (the
    /// panel presents the anchor; see `tint_stage_for`).
    fn sync_tint_stage_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.tint_entries();
        let anchor = self.tint_anchor.filter(|a| *a < entries.len());
        self.tint_stage_for = anchor;
        let Some(anchor) = anchor else {
            self.tint_stage = None;
            return;
        };
        let e = &entries[anchor];
        let num = |k: &str, d: f64| e[k].as_f64().unwrap_or(d);
        let mut mk = |v: String, cx: &mut gpui::App| {
            cx.new(|cx| {
                let mut st = InputState::new(window, cx);
                st.set_value(v, window, cx);
                st
            })
        };
        let color = mk(
            e["color"].as_str().unwrap_or("255,255,255,255").to_string(),
            cx,
        );
        let nums = [
            ("cropA", 0.0),
            ("cropB", 0.0),
            ("cropC", 32768.0),
            ("cropD", 0.0),
            ("darkenD", 0.0),
            ("darkenOpacity", 0.0),
        ]
        .iter()
        .map(|(k, d)| mk(op_edit::fmt_num(num(k, *d)), cx))
        .collect();
        let hues = ["hueShift", "satShift", "lightShift"]
            .iter()
            .map(|k| mk(op_edit::fmt_num(num(k, 0.0)), cx))
            .collect();
        self.tint_stage = Some(TintStageInputs { color, nums, hues });
    }

    /// Rebuild the per-layer tint colour boxes for the stack
    /// they mirror (`layer_tint_for`).
    fn sync_layer_tint_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layer_tint_for = self.layer_current();
        let stacks = self.layer_stacks();
        let layers = self
            .layer_tint_for
            .and_then(|i| stacks.get(i))
            .and_then(|s| s["layers"].as_array().cloned())
            .unwrap_or_default();
        self.layer_tint_inputs = layers
            .iter()
            .map(|l| {
                let v = l["color"].as_str().unwrap_or("255,255,255,255").to_string();
                cx.new(|cx| {
                    let mut st = InputState::new(window, cx);
                    st.set_value(v, window, cx);
                    st
                })
            })
            .collect();
    }

    /// Commit the stage panel's text boxes. The fan-out rule: a
    /// box whose text still equals the ANCHOR's stored value is
    /// not an edit — it touches nothing (so merely selecting rows
    /// never rewrites the other targets); a changed box commits
    /// to every edit target, each through its own colour-flush
    /// decision. Returns whether anything changed.
    fn commit_tint_stage(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(stage), Some(anchor)) = (&self.tint_stage, self.tint_anchor) else {
            return false;
        };
        let mut entries = self.tint_entries();
        if anchor >= entries.len() {
            return false;
        }
        let targets = self.tint_targets();
        let mut changed = false;
        let mut need_resync = false;
        // Colour: per-target flush decision (varMode rows and
        // untouched references keep their stored string).
        let raw = stage.color.read(cx).value().to_string();
        let a_stored = entries[anchor]["color"]
            .as_str()
            .unwrap_or("255,255,255,255")
            .to_string();
        if raw != a_stored {
            for &t in &targets {
                let stored = entries[t]["color"]
                    .as_str()
                    .unwrap_or("255,255,255,255")
                    .to_string();
                let var_mode = entries[t]["varMode"].as_bool() == Some(true);
                match osc_core::color_value::color_flush(&stored, &raw, var_mode, true) {
                    osc_core::color_value::ColorFlush::Write(n) => {
                        if stored != n {
                            changed = true;
                        }
                        entries[t]["color"] = serde_json::json!(n);
                    }
                    osc_core::color_value::ColorFlush::Reset => {
                        // The anchor box now shows text that is
                        // not committable for some target; force
                        // a stage resync so the box snaps back
                        // (applied after this loop — `stage` is
                        // borrowed from self here).
                        need_resync = true;
                    }
                    osc_core::color_value::ColorFlush::Keep => {}
                }
            }
        }
        // Number boxes (crop/darken + hue-shift offsets).
        let num_keys = [
            "cropA",
            "cropB",
            "cropC",
            "cropD",
            "darkenD",
            "darkenOpacity",
        ];
        for (i, k) in num_keys.iter().enumerate() {
            let Some(input) = stage.nums.get(i) else {
                continue;
            };
            let Ok(v) = input.read(cx).value().trim().parse::<f64>() else {
                continue;
            };
            let a_stored =
                entries[anchor][k]
                    .as_f64()
                    .unwrap_or(if *k == "cropC" { 32768.0 } else { 0.0 });
            if v != a_stored {
                for &t in &targets {
                    entries[t][*k] = serde_json::json!(v);
                }
                changed = true;
            }
        }
        for (i, k) in ["hueShift", "satShift", "lightShift"].iter().enumerate() {
            let Some(input) = stage.hues.get(i) else {
                continue;
            };
            let Ok(v) = input.read(cx).value().trim().parse::<f64>() else {
                continue;
            };
            let a_stored = entries[anchor][k].as_f64().unwrap_or(0.0);
            if v != a_stored {
                for &t in &targets {
                    entries[t][*k] = serde_json::json!(v);
                }
                changed = true;
            }
        }
        if changed {
            self.set_tint_entries(entries);
        }
        if need_resync {
            self.tint_stage_for = None;
        }
        changed
    }

    /// Flush the tint + layer tables: destinations (same commit
    /// normalisation as the file table), the stage panel, and
    /// `normalizeOp` clamping for every tint entry. `window` is
    /// `None` on the detached path (input text is not rewritten
    /// and an outside-skin destination clears silently).
    fn flush_tint_layer(
        &mut self,
        mut window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = false;
        // Tint destinations.
        let mut tents = self.tint_entries();
        for (i, e) in tents.iter_mut().enumerate() {
            let Some(input) = self.tint_inputs.get(i).cloned() else {
                continue;
            };
            let raw = input.read(cx).value().to_string();
            let norm = match window.as_deref_mut() {
                Some(_) => self.normalize_dest(&raw),
                None => op_edit::append_src_ext(&raw.trim().trim_matches('"').replace('\\', "/")),
            };
            if e["destination"].as_str() != Some(norm.as_str()) {
                changed = true;
            }
            e["destination"] = serde_json::json!(norm);
            if norm != raw {
                if let Some(w) = window.as_deref_mut() {
                    input.update(cx, |s, cx| s.set_value(norm.clone(), w, cx));
                }
            }
        }
        if self.edit_loaded.is_some() {
            self.set_tint_entries(tents);
        }
        // Stage panel commit (reads the same boxes either way).
        if self.commit_tint_stage(cx) {
            changed = true;
        }
        // normalizeOp for every entry (needs the source height).
        if let Some(sp) = self.skin_path.clone() {
            let mut tents = self.tint_entries();
            let mut any = false;
            for e in tents.iter_mut() {
                let before = e.clone();
                let src = e["source"].as_str().unwrap_or("");
                let exact = e["exact"].as_bool().unwrap_or(false);
                let src_h = osc_core::preset_applier::resolve_preview_source(&sp, src, exact)
                    .and_then(|p| image::image_dimensions(p).ok())
                    .map(|(_, h)| h as f64);
                op_edit::normalize_tint_entry(e, src_h);
                if *e != before {
                    any = true;
                }
            }
            if any {
                self.set_tint_entries(tents);
                changed = true;
            }
        }
        // Layer tint colours (sub-list tint view boxes), committed
        // for the stack the boxes mirror — which may no longer be
        // the current selection if the flush was triggered by a
        // stack switch.
        if let Some(for_ix) = self.layer_tint_for {
            let mut stacks = self.layer_stacks();
            if for_ix < stacks.len() {
                let mut layers = stacks[for_ix]["layers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let mut lchanged = false;
                for (li, l) in layers.iter_mut().enumerate() {
                    let Some(input) = self.layer_tint_inputs.get(li) else {
                        continue;
                    };
                    let raw = input.read(cx).value().to_string();
                    let stored = l["color"].as_str().unwrap_or("255,255,255,255").to_string();
                    if raw == stored {
                        continue;
                    }
                    let var_mode = l["varMode"].as_bool() == Some(true);
                    match osc_core::color_value::color_flush(&stored, &raw, var_mode, true) {
                        osc_core::color_value::ColorFlush::Write(n) => {
                            l["color"] = serde_json::json!(n);
                            lchanged = true;
                        }
                        osc_core::color_value::ColorFlush::Reset => {
                            self.layer_tint_for = None;
                        }
                        osc_core::color_value::ColorFlush::Keep => {}
                    }
                }
                if lchanged {
                    stacks[for_ix]["layers"] = Value::Array(layers);
                    self.set_layer_stacks(stacks);
                    changed = true;
                }
            }
        }
        // Layer destinations.
        let mut stacks = self.layer_stacks();
        for (i, s) in stacks.iter_mut().enumerate() {
            let Some(input) = self.layer_inputs.get(i).cloned() else {
                continue;
            };
            let raw = input.read(cx).value().to_string();
            let norm = match window.as_deref_mut() {
                Some(_) => self.normalize_dest(&raw),
                None => op_edit::append_src_ext(&raw.trim().trim_matches('"').replace('\\', "/")),
            };
            if s["destination"].as_str() != Some(norm.as_str()) {
                changed = true;
            }
            s["destination"] = serde_json::json!(norm);
            if norm != raw {
                if let Some(w) = window.as_deref_mut() {
                    input.update(cx, |s2, cx| s2.set_value(norm.clone(), w, cx));
                }
            }
        }
        if self.edit_loaded.is_some() {
            self.set_layer_stacks(stacks);
        }
        changed
    }

    /// Write the row inputs back into the loaded entry, applying
    /// the original's commit-time normalisation (colours canonical,
    /// destinations extension-stripped). Unparseable colour text
    /// cancels back to the stored value instead of committing. The
    /// actions-dirty flag is raised only when a stored value
    /// actually changes.
    // ── Phase 3: tint operations ──────────────────────────────

    /// Apply a patch to every tint edit target's entry object.
    /// Callers flush first (the stage panel's pending text must
    /// land before a discrete edit rewrites the same fields).
    fn patch_tint_targets(
        &mut self,
        cx: &mut Context<Self>,
        f: impl Fn(&mut serde_json::Map<String, Value>),
    ) {
        let targets = self.tint_targets();
        if targets.is_empty() {
            return;
        }
        let mut entries = self.tint_entries();
        for t in targets {
            if let Some(o) = entries[t].as_object_mut() {
                f(o);
            }
        }
        self.set_tint_entries(entries);
        self.schedule_tint_preview(cx);
        cx.notify();
    }

    /// Add tint entries from the system picker (tint-editor.js
    /// `addTintImage`): PNG/JPG multi-select starting at the skin
    /// root; files outside the skin are skipped with a warning.
    fn add_tint_images(&mut self, cx: &mut Context<Self>) {
        let skin = self.skin_path.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let picked = bg
                .spawn(async move {
                    file_dialog::pick_files_native(skin.as_deref(), file_dialog::PickFilter::PngJpg)
                })
                .await;
            if picked.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                this.flush_inputs_detached(cx);
                let skin_norm = this
                    .skin_path
                    .as_deref()
                    .unwrap_or("")
                    .replace(char::from(92), "/");
                let mut entries = this.tint_entries();
                let mut added: Vec<usize> = Vec::new();
                let mut outside = false;
                for p in &picked {
                    let full = p.to_string_lossy().replace('\\', "/");
                    let Some(rel) = full
                        .strip_prefix(&skin_norm)
                        .map(|r| r.trim_start_matches('/').to_string())
                        .filter(|r| !r.is_empty())
                    else {
                        outside = true;
                        continue;
                    };
                    added.push(entries.len());
                    entries.push(serde_json::json!({
                        "source": rel, "destination": "", "exact": false,
                        "tintEnabled": false, "mode": "replace",
                        "color": "255,255,255,255",
                        "hueShift": 0, "satShift": 0, "lightShift": 0,
                        "cropEnabled": false, "cropA": 0, "cropB": 0,
                        "cropC": 32768, "cropD": 0, "cropTile": false,
                        "cropTileDir": "down", "darkenD": 0, "darkenOpacity": 0
                    }));
                }
                if outside {
                    this.set_status(ui_text::text("file.outsideSkin"), true);
                }
                if !added.is_empty() {
                    this.set_tint_entries(entries);
                    this.tint_sel = added.iter().copied().collect();
                    this.tint_anchor = added.last().copied();
                    this.pending_tint_resync = true;
                    this.refresh_edit_dirty(cx);
                    this.schedule_tint_preview(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_tint_payload(
        &mut self,
        payload: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        let mut entries = self.tint_entries();
        let mut idx = payload;
        idx.sort_unstable_by(|a, b| b.cmp(a));
        for i in idx {
            if i < entries.len() {
                entries.remove(i);
            }
        }
        self.set_tint_entries(entries);
        self.tint_sel.clear();
        self.tint_anchor = None;
        self.tint_stage_for = None;
        self.sync_tint_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.schedule_tint_preview(cx);
        cx.notify();
    }

    fn reorder_tint(
        &mut self,
        payload: Vec<usize>,
        to_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        let entries = self.tint_entries();
        let count = payload.len();
        let (entries, insert_at) = op_edit::reorder_array(&entries, &payload, to_index);
        self.set_tint_entries(entries);
        self.tint_sel = (insert_at..insert_at + count).collect();
        self.tint_anchor = Some(insert_at);
        self.tint_stage_for = None;
        self.sync_tint_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.schedule_tint_preview(cx);
        cx.notify();
    }

    /// Click a tint row's thumbnail to replace its source
    /// (tint-editor.js thumbnail click → source picker). A group
    /// header replaces the whole group: each picked file takes
    /// over one member's source, keeping that member's other
    /// parameters; extra picks clone the group head.
    fn pick_tint_source(&mut self, first_ix: usize, group: bool, cx: &mut Context<Self>) {
        let entries = self.tint_entries();
        let Some(head) = entries.get(first_ix).cloned() else {
            return;
        };
        let targets: Vec<usize> = if group {
            let plan = op_edit::tint_row_plan(&entries);
            plan.iter()
                .find_map(|r| match r {
                    op_edit::FileRow::Group { indices, .. } if indices.contains(&first_ix) => {
                        Some(indices.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| vec![first_ix])
        } else {
            vec![first_ix]
        };
        let cur = head["source"].as_str().unwrap_or("").to_string();
        let initial = PathBuf::from(self.skin_path.as_deref().unwrap_or(""))
            .join(&cur)
            .parent()
            .map(|p| p.to_string_lossy().to_string());
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let picked = bg
                .spawn(async move {
                    file_dialog::pick_files_native(
                        initial.as_deref(),
                        file_dialog::PickFilter::PngJpg,
                    )
                })
                .await;
            if picked.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                this.flush_inputs_detached(cx);
                let skin_norm = this
                    .skin_path
                    .as_deref()
                    .unwrap_or("")
                    .replace(char::from(92), "/");
                let mut rels: Vec<String> = Vec::new();
                let mut outside = false;
                for p in &picked {
                    let full = p.to_string_lossy().replace('\\', "/");
                    match full
                        .strip_prefix(&skin_norm)
                        .map(|r| r.trim_start_matches('/').to_string())
                        .filter(|r| !r.is_empty())
                    {
                        Some(rel) => rels.push(rel),
                        None => outside = true,
                    }
                }
                if outside {
                    this.set_status(ui_text::text("file.outsideSkin"), true);
                }
                if rels.is_empty() {
                    return;
                }
                let entries = this.tint_entries();
                let insert_at = targets[0].min(entries.len().saturating_sub(1));
                let mut fresh: Vec<Value> = Vec::new();
                for (k, rel) in rels.iter().enumerate() {
                    let base_ix = targets.get(k).copied().unwrap_or(targets[0]);
                    let mut e = entries.get(base_ix).cloned().unwrap_or(head.clone());
                    e["source"] = serde_json::json!(rel);
                    fresh.push(e);
                }
                let tset: HashSet<usize> = targets.iter().copied().collect();
                let mut next: Vec<Value> = Vec::new();
                for (i, e) in entries.into_iter().enumerate() {
                    if i == insert_at {
                        next.extend(fresh.iter().cloned());
                    }
                    if !tset.contains(&i) {
                        next.push(e);
                    }
                }
                this.tint_sel = (insert_at..insert_at + fresh.len()).collect();
                this.tint_anchor = Some(insert_at);
                this.tint_stage_for = None;
                this.set_tint_entries(next);
                this.pending_tint_resync = true;
                this.refresh_edit_dirty(cx);
                this.schedule_tint_preview(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Group-head Fill (tint-editor.js `fillTintGroup`): write
    /// the head member's parameters (everything but its source)
    /// onto every member of its sequence group.
    fn fill_tint_group(&mut self, first_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_inputs(window, cx);
        let entries = self.tint_entries();
        let plan = op_edit::tint_row_plan(&entries);
        let Some(indices) = plan.iter().find_map(|r| match r {
            op_edit::FileRow::Group { indices, .. } if indices.contains(&first_ix) => {
                Some(indices.clone())
            }
            _ => None,
        }) else {
            return;
        };
        let head = entries[indices[0]].clone();
        let mut entries = entries;
        for &ix in &indices[1..] {
            let src = entries[ix]["source"].clone();
            entries[ix] = head.clone();
            entries[ix]["source"] = src;
        }
        self.set_tint_entries(entries);
        self.sync_tint_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.schedule_tint_preview(cx);
        cx.notify();
    }

    /// Bind a tint variable to the edit targets (tint-editor.js
    /// `tintVarPartial`): the entry stores the reference plus a
    /// snapshot of the variable's mode/offsets. `None` unbinds:
    /// a still-referencing colour resets to the original's exit
    /// values (white / multiply / zero offsets).
    fn bind_tint_var(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_inputs(window, cx);
        self.tint_var_open = false;
        match name {
            Some(name) => {
                let var = self
                    .edit_tint_vars
                    .iter()
                    .find(|v| v.kind == "tint" && v.name == name)
                    .cloned();
                let Some(var) = var else { return };
                self.patch_tint_targets(cx, move |o| {
                    o.insert(
                        "color".into(),
                        serde_json::json!(format!("var:tint:{}", var.name)),
                    );
                    o.insert("varMode".into(), serde_json::json!(true));
                    if let Some(m) = &var.mode {
                        o.insert("mode".into(), serde_json::json!(m));
                    }
                    o.insert(
                        "hueShift".into(),
                        serde_json::json!(var.hue_shift.unwrap_or(0.0)),
                    );
                    o.insert(
                        "satShift".into(),
                        serde_json::json!(var.sat_shift.unwrap_or(0.0)),
                    );
                    o.insert(
                        "lightShift".into(),
                        serde_json::json!(var.light_shift.unwrap_or(0.0)),
                    );
                });
            }
            None => {
                self.patch_tint_targets(cx, |o| {
                    o.remove("varMode");
                    let is_ref = o
                        .get("color")
                        .and_then(|v| v.as_str())
                        .map(|c| osc_core::preset_manager::parse_var_ref(c).is_some())
                        .unwrap_or(false);
                    if is_ref {
                        o.insert("color".into(), serde_json::json!("255,255,255,255"));
                        o.insert("mode".into(), serde_json::json!("multiply"));
                        o.insert("hueShift".into(), serde_json::json!(0));
                        o.insert("satShift".into(), serde_json::json!(0));
                        o.insert("lightShift".into(), serde_json::json!(0));
                    }
                });
            }
        }
        // The stage colour box must show the new stored string.
        self.tint_stage_for = None;
    }

    // ── Phase 3: layer operations ─────────────────────────────

    /// Patch one layer inside one stack, then refresh the
    /// composite preview.
    fn patch_layer(
        &mut self,
        stack_ix: usize,
        layer_ix: usize,
        cx: &mut Context<Self>,
        f: impl Fn(&mut serde_json::Map<String, Value>),
    ) {
        let mut stacks = self.layer_stacks();
        let Some(stack) = stacks.get_mut(stack_ix) else {
            return;
        };
        let Some(layers) = stack["layers"].as_array_mut() else {
            return;
        };
        let Some(layer) = layers.get_mut(layer_ix) else {
            return;
        };
        if let Some(o) = layer.as_object_mut() {
            f(o);
        }
        self.set_layer_stacks(stacks);
        self.schedule_layer_preview(cx);
        cx.notify();
    }

    fn add_layer_stack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_inputs(window, cx);
        let mut stacks = self.layer_stacks();
        stacks.push(serde_json::json!({
            "destination": "", "canvasMode": "bottom", "layers": []
        }));
        let ix = stacks.len() - 1;
        self.set_layer_stacks(stacks);
        self.layer_sel = HashSet::from([ix]);
        self.layer_anchor = Some(ix);
        self.layer_inner_sel.clear();
        self.layer_inner_anchor = None;
        self.layer_tint_view = false;
        self.sync_layer_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.schedule_layer_preview(cx);
        cx.notify();
    }

    fn delete_layer_payload(
        &mut self,
        payload: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        let mut stacks = self.layer_stacks();
        let mut idx = payload;
        idx.sort_unstable_by(|a, b| b.cmp(a));
        for i in idx {
            if i < stacks.len() {
                stacks.remove(i);
            }
        }
        self.set_layer_stacks(stacks);
        self.layer_sel.clear();
        self.layer_anchor = None;
        self.layer_inner_sel.clear();
        self.layer_inner_anchor = None;
        self.sync_layer_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.schedule_layer_preview(cx);
        cx.notify();
    }

    fn reorder_layer(
        &mut self,
        payload: Vec<usize>,
        to_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        let stacks = self.layer_stacks();
        let count = payload.len();
        let (stacks, insert_at) = op_edit::reorder_array(&stacks, &payload, to_index);
        self.set_layer_stacks(stacks);
        self.layer_sel = (insert_at..insert_at + count).collect();
        self.layer_anchor = Some(insert_at);
        self.sync_layer_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.schedule_layer_preview(cx);
        cx.notify();
    }

    /// Add layers to the current stack (layer-editor.js add
    /// button): every picked file is UNSHIFTED onto the stack, so
    /// the final order is the reverse of the pick order — the
    /// original's exact behaviour.
    fn add_layers_to_stack(&mut self, cx: &mut Context<Self>) {
        let Some(stack_ix) = self.layer_current() else {
            return;
        };
        let skin = self.skin_path.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let picked = bg
                .spawn(async move {
                    file_dialog::pick_files_native(skin.as_deref(), file_dialog::PickFilter::PngJpg)
                })
                .await;
            if picked.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                this.flush_inputs_detached(cx);
                if this.layer_current() != Some(stack_ix) {
                    return;
                }
                let skin_norm = this
                    .skin_path
                    .as_deref()
                    .unwrap_or("")
                    .replace(char::from(92), "/");
                let mut rels: Vec<String> = Vec::new();
                let mut outside = false;
                for p in &picked {
                    let full = p.to_string_lossy().replace('\\', "/");
                    match full
                        .strip_prefix(&skin_norm)
                        .map(|r| r.trim_start_matches('/').to_string())
                        .filter(|r| !r.is_empty())
                    {
                        Some(rel) => rels.push(rel),
                        None => outside = true,
                    }
                }
                if outside {
                    this.set_status(ui_text::text("file.outsideSkin"), true);
                }
                if rels.is_empty() {
                    return;
                }
                let mut stacks = this.layer_stacks();
                let layers = stacks[stack_ix]["layers"]
                    .as_array_mut()
                    .expect("stack layers array");
                for rel in &rels {
                    layers.insert(
                        0,
                        serde_json::json!({
                            "source": rel, "exact": false, "blendMode": "normal",
                            "opacity": 100, "offsetX": 0, "offsetY": 0,
                            "tintEnabled": false, "mode": "replace",
                            "color": "255,255,255,255",
                            "hueShift": 0, "satShift": 0, "lightShift": 0
                        }),
                    );
                }
                let k = rels.len();
                this.set_layer_stacks(stacks);
                this.layer_inner_sel = (0..k).collect();
                this.layer_inner_anchor = Some(0);
                this.refresh_edit_dirty(cx);
                this.schedule_layer_preview(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_layer_inner_payload(
        &mut self,
        stack_ix: usize,
        payload: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let mut stacks = self.layer_stacks();
        let Some(stack) = stacks.get_mut(stack_ix) else {
            return;
        };
        let Some(layers) = stack["layers"].as_array_mut() else {
            return;
        };
        let mut idx = payload;
        idx.sort_unstable_by(|a, b| b.cmp(a));
        for i in idx {
            if i < layers.len() {
                layers.remove(i);
            }
        }
        self.set_layer_stacks(stacks);
        self.layer_inner_sel.clear();
        self.layer_inner_anchor = None;
        self.refresh_edit_dirty(cx);
        self.schedule_layer_preview(cx);
        cx.notify();
    }

    fn reorder_layer_inner(
        &mut self,
        stack_ix: usize,
        payload: Vec<usize>,
        to_index: usize,
        cx: &mut Context<Self>,
    ) {
        let stacks = self.layer_stacks();
        let Some(stack) = stacks.get(stack_ix) else {
            return;
        };
        let layers = stack["layers"].as_array().cloned().unwrap_or_default();
        let count = payload.len();
        let (layers, insert_at) = op_edit::reorder_array(&layers, &payload, to_index);
        let mut stacks = stacks;
        stacks[stack_ix]["layers"] = Value::Array(layers);
        self.set_layer_stacks(stacks);
        self.layer_inner_sel = (insert_at..insert_at + count).collect();
        self.layer_inner_anchor = Some(insert_at);
        self.refresh_edit_dirty(cx);
        self.schedule_layer_preview(cx);
        cx.notify();
    }

    /// Replace one layer's source via the picker.
    fn pick_layer_source(&mut self, stack_ix: usize, layer_ix: usize, cx: &mut Context<Self>) {
        let stacks = self.layer_stacks();
        let cur = stacks
            .get(stack_ix)
            .and_then(|s| s["layers"].as_array())
            .and_then(|ls| ls.get(layer_ix))
            .and_then(|l| l["source"].as_str())
            .unwrap_or("")
            .to_string();
        let initial = PathBuf::from(self.skin_path.as_deref().unwrap_or(""))
            .join(&cur)
            .parent()
            .map(|p| p.to_string_lossy().to_string());
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let picked = bg
                .spawn(async move {
                    file_dialog::pick_files_native(
                        initial.as_deref(),
                        file_dialog::PickFilter::PngJpg,
                    )
                })
                .await;
            let Some(p) = picked.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.flush_inputs_detached(cx);
                let skin_norm = this
                    .skin_path
                    .as_deref()
                    .unwrap_or("")
                    .replace(char::from(92), "/");
                let full = p.to_string_lossy().replace('\\', "/");
                let Some(rel) = full
                    .strip_prefix(&skin_norm)
                    .map(|r| r.trim_start_matches('/').to_string())
                    .filter(|r| !r.is_empty())
                else {
                    this.set_status(ui_text::text("file.outsideSkin"), true);
                    return;
                };
                this.patch_layer(stack_ix, layer_ix, cx, move |o| {
                    o.insert("source".into(), serde_json::json!(rel));
                });
            })
            .ok();
        })
        .detach();
    }

    /// Bind/unbind a tint variable on one layer (layer-editor.js
    /// `layerVarPartial`; the unbind reset uses mode `replace`,
    /// unlike the tint page's `multiply`).
    fn bind_layer_var(
        &mut self,
        stack_ix: usize,
        layer_ix: usize,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        self.layer_var_for = None;
        match name {
            Some(name) => {
                let var = self
                    .edit_tint_vars
                    .iter()
                    .find(|v| v.kind == "tint" && v.name == name)
                    .cloned();
                let Some(var) = var else { return };
                self.patch_layer(stack_ix, layer_ix, cx, move |o| {
                    o.insert(
                        "color".into(),
                        serde_json::json!(format!("var:tint:{}", var.name)),
                    );
                    o.insert("varMode".into(), serde_json::json!(true));
                    if let Some(m) = &var.mode {
                        o.insert("mode".into(), serde_json::json!(m));
                    }
                    o.insert(
                        "hueShift".into(),
                        serde_json::json!(var.hue_shift.unwrap_or(0.0)),
                    );
                    o.insert(
                        "satShift".into(),
                        serde_json::json!(var.sat_shift.unwrap_or(0.0)),
                    );
                    o.insert(
                        "lightShift".into(),
                        serde_json::json!(var.light_shift.unwrap_or(0.0)),
                    );
                });
            }
            None => {
                self.patch_layer(stack_ix, layer_ix, cx, |o| {
                    o.remove("varMode");
                    let is_ref = o
                        .get("color")
                        .and_then(|v| v.as_str())
                        .map(|c| osc_core::preset_manager::parse_var_ref(c).is_some())
                        .unwrap_or(false);
                    if is_ref {
                        o.insert("color".into(), serde_json::json!("255,255,255,255"));
                        o.insert("mode".into(), serde_json::json!("replace"));
                        o.insert("hueShift".into(), serde_json::json!(0));
                        o.insert("satShift".into(), serde_json::json!(0));
                        o.insert("lightShift".into(), serde_json::json!(0));
                    }
                });
            }
        }
    }

    // ── Phase 3: layer property popover ───────────────────────

    fn open_layer_props(
        &mut self,
        stack_ix: usize,
        layer_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        let stacks = self.layer_stacks();
        let Some(layer) = stacks
            .get(stack_ix)
            .and_then(|s| s["layers"].as_array())
            .and_then(|ls| ls.get(layer_ix))
        else {
            return;
        };
        let vals = [
            op_edit::fmt_num(layer["opacity"].as_f64().unwrap_or(100.0)),
            op_edit::fmt_num(layer["offsetX"].as_f64().unwrap_or(0.0)),
            op_edit::fmt_num(layer["offsetY"].as_f64().unwrap_or(0.0)),
        ];
        let inputs = vals
            .into_iter()
            .map(|v| {
                cx.new(|cx| {
                    let mut st = InputState::new(window, cx);
                    st.set_value(v, window, cx);
                    st
                })
            })
            .collect();
        self.modal = Some(Modal::LayerProps { layer_ix, inputs });
        // Remember which stack the popover belongs to via the
        // current selection (the popover only opens from it).
        let _ = stack_ix;
        cx.notify();
    }

    /// Canvas size of a stack from the layers' natural sizes
    /// (layer-editor.js `canvasSizeFor`): `max` takes the
    /// per-axis maximum, `bottom` the lowest layer's size;
    /// layers without a readable image count as 1×1.
    fn layer_canvas_size(&self, stack_ix: usize) -> (f64, f64) {
        let stacks = self.layer_stacks();
        let Some(stack) = stacks.get(stack_ix) else {
            return (1.0, 1.0);
        };
        let sp = self.skin_path.as_deref().unwrap_or("");
        let dims: Vec<(f64, f64)> = stack["layers"]
            .as_array()
            .map(|ls| {
                ls.iter()
                    .map(|l| {
                        let src = l["source"].as_str().unwrap_or("");
                        let exact = l["exact"].as_bool().unwrap_or(false);
                        osc_core::preset_applier::resolve_preview_source(sp, src, exact)
                            .and_then(|p| image::image_dimensions(p).ok())
                            .map(|(w, h)| (w as f64, h as f64))
                            .unwrap_or((1.0, 1.0))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if dims.is_empty() {
            return (1.0, 1.0);
        }
        if stack["canvasMode"].as_str() == Some("max") {
            let w = dims.iter().map(|d| d.0).fold(0.0, f64::max);
            let h = dims.iter().map(|d| d.1).fold(0.0, f64::max);
            (w.max(1.0), h.max(1.0))
        } else {
            dims.last().copied().unwrap_or((1.0, 1.0))
        }
    }

    fn layer_props_align(&mut self, pos: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stack_ix) = self.layer_current() else {
            return;
        };
        let Some(Modal::LayerProps { layer_ix, inputs }) = &self.modal else {
            return;
        };
        let layer_ix = *layer_ix;
        let inputs = inputs.clone();
        let (cw, ch) = self.layer_canvas_size(stack_ix);
        let stacks = self.layer_stacks();
        let (lw, lh) = stacks
            .get(stack_ix)
            .and_then(|s| s["layers"].as_array())
            .and_then(|ls| ls.get(layer_ix))
            .map(|l| {
                let src = l["source"].as_str().unwrap_or("");
                let exact = l["exact"].as_bool().unwrap_or(false);
                let sp = self.skin_path.as_deref().unwrap_or("");
                osc_core::preset_applier::resolve_preview_source(sp, src, exact)
                    .and_then(|p| image::image_dimensions(p).ok())
                    .map(|(w, h)| (w as f64, h as f64))
                    .unwrap_or((1.0, 1.0))
            })
            .unwrap_or((1.0, 1.0));
        let round2 = |v: f64| (v * 100.0).round() / 100.0;
        let x = round2(if pos.contains("left") {
            0.0
        } else if pos.contains("right") {
            cw - lw
        } else {
            (cw - lw) / 2.0
        });
        let y = round2(if pos.contains("top") {
            0.0
        } else if pos.contains("bottom") {
            ch - lh
        } else {
            (ch - lh) / 2.0
        });
        self.patch_layer(stack_ix, layer_ix, cx, move |o| {
            o.insert("offsetX".into(), serde_json::json!(x));
            o.insert("offsetY".into(), serde_json::json!(y));
        });
        if let Some(ix_in) = inputs.get(1) {
            ix_in.update(cx, |s, cx| s.set_value(op_edit::fmt_num(x), window, cx));
        }
        if let Some(iy_in) = inputs.get(2) {
            iy_in.update(cx, |s, cx| s.set_value(op_edit::fmt_num(y), window, cx));
        }
        cx.notify();
    }

    fn confirm_layer_props(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stack_ix) = self.layer_current() else {
            self.modal = None;
            return;
        };
        let Some(Modal::LayerProps { layer_ix, inputs }) = &self.modal else {
            return;
        };
        let layer_ix = *layer_ix;
        let inputs = inputs.clone();
        let parse = |i: usize, d: f64| {
            inputs
                .get(i)
                .and_then(|e| e.read(cx).value().trim().parse::<f64>().ok())
                .unwrap_or(d)
        };
        let round2 = |v: f64| (v * 100.0).round() / 100.0;
        let opacity = round2(parse(0, 100.0)).clamp(0.0, 100.0);
        let ox = round2(parse(1, 0.0));
        let oy = round2(parse(2, 0.0));
        self.modal = None;
        self.flush_inputs(window, cx);
        self.patch_layer(stack_ix, layer_ix, cx, move |o| {
            o.insert("opacity".into(), serde_json::json!(opacity));
            o.insert("offsetX".into(), serde_json::json!(ox));
            o.insert("offsetY".into(), serde_json::json!(oy));
        });
    }

    // ── Phase 3: previews ─────────────────────────────────────

    /// The entry as the preview must see it: a `var:` colour
    /// resolves through the variable snapshot (mode + offsets
    /// included for tint variables), like the original's
    /// `resolveTintForPreview`.
    fn effective_tint_entry(&self, e: &Value) -> Value {
        let mut eff = e.clone();
        let color = e["color"].as_str().unwrap_or("");
        if let Some((kind, name)) = osc_core::preset_manager::parse_var_ref(color) {
            if let Some(var) = self
                .edit_tint_vars
                .iter()
                .find(|v| v.kind == kind && v.name == name)
            {
                let mut val = var.value.clone();
                if val.matches(',').count() == 2 {
                    val.push_str(",255");
                }
                eff["color"] = serde_json::json!(val);
                if kind == "tint" {
                    if let Some(m) = &var.mode {
                        eff["mode"] = serde_json::json!(m);
                    }
                    eff["hueShift"] = serde_json::json!(var.hue_shift.unwrap_or(0.0));
                    eff["satShift"] = serde_json::json!(var.sat_shift.unwrap_or(0.0));
                    eff["lightShift"] = serde_json::json!(var.light_shift.unwrap_or(0.0));
                }
            }
        }
        eff
    }

    /// Tint preview: decode the anchor entry's source, run the
    /// FULL core pipeline (`process_tint_image` — exactly what
    /// apply writes). Two passes per the audit plan: a fast pass
    /// capped at 512px lands first (parameter edits stay
    /// responsive), a full pass capped at 1024px follows after a
    /// short settle delay; the sequence guard drops stale work.
    // ── Colour popover (color-picker.js) ──────────────────────

    fn make_hex_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, gpui::Subscription) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, state, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let text = state.read(cx).value().to_string();
                    this.apply_hex_input(text, window, cx);
                }
            },
        );
        (input, sub)
    }

    /// Tint stage swatch click (tint-editor.js swatch handler):
    /// stage off → nothing; var mode → the var list (the explicit
    /// button's list); hue-shift → the Adjust picker; otherwise the
    /// rgba Picker. Clicking again closes (popover toggle).
    fn open_tint_color_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.color_pop.as_ref().map(|p| p.target),
            Some(color_pop::ColorTarget::TintStage)
        ) {
            self.close_color_pop(cx);
            return;
        }
        let entries = self.tint_entries();
        let Some(anchor) = self.tint_anchor.filter(|a| *a < entries.len()) else {
            return;
        };
        let e = &entries[anchor];
        if e["tintEnabled"].as_bool() != Some(true) {
            return;
        }
        if e["varMode"].as_bool() == Some(true) {
            self.tint_var_open = !self.tint_var_open;
            if self.tint_var_open {
                self.tint_mode_open = false;
            }
            cx.notify();
            return;
        }
        let eff = self.effective_tint_entry(e);
        let rgba =
            op_edit::parse_color(eff["color"].as_str().unwrap_or("")).unwrap_or((0, 0, 0, 255));
        let (hex, sub) = self.make_hex_input(window, cx);
        let mut pop = if eff["mode"].as_str() == Some("hue-shift") {
            let num = |k: &str| e[k].as_f64().unwrap_or(0.) as i32;
            let adj = [
                num("hueShift"),
                num("satShift"),
                num("lightShift"),
                (rgba.3 as i32 * 100 + 127) / 255,
            ];
            color_pop::ColorPop::new_adjust(color_pop::ColorTarget::TintStage, adj, hex)
        } else {
            color_pop::ColorPop::new_picker(color_pop::ColorTarget::TintStage, rgba, hex)
        };
        pop._sub = Some(sub);
        self.color_pop = Some(pop);
        self.sync_hex_input(window, cx);
        cx.notify();
    }

    /// Layer tint swatch click (layer-editor.js): var mode → the
    /// row's var list (existing behaviour); otherwise the Picker.
    fn open_layer_color_pop(
        &mut self,
        layer_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.color_pop.as_ref().map(|p| p.target),
            Some(color_pop::ColorTarget::LayerTint(ix)) if ix == layer_ix
        ) {
            self.close_color_pop(cx);
            return;
        }
        let Some(cur) = self.layer_current() else {
            return;
        };
        let stacks = self.layer_stacks();
        let Some(layer) = stacks
            .get(cur)
            .and_then(|s| s["layers"].as_array())
            .and_then(|ls| ls.get(layer_ix))
        else {
            return;
        };
        if layer["varMode"].as_bool() == Some(true) {
            self.layer_var_for = if self.layer_var_for == Some(layer_ix) {
                None
            } else {
                Some(layer_ix)
            };
            cx.notify();
            return;
        }
        let eff = self.effective_tint_entry(layer);
        let rgba =
            op_edit::parse_color(eff["color"].as_str().unwrap_or("")).unwrap_or((0, 0, 0, 255));
        let (hex, sub) = self.make_hex_input(window, cx);
        let mut pop =
            color_pop::ColorPop::new_picker(color_pop::ColorTarget::LayerTint(layer_ix), rgba, hex);
        pop._sub = Some(sub);
        self.color_pop = Some(pop);
        self.sync_hex_input(window, cx);
        cx.notify();
    }

    /// INI colour swatch click (ini-editor.js): var-mode rows keep
    /// their read-only presentation (variable editing is phase 4);
    /// literal rows open the Picker (alpha 0..255 there).
    fn open_ini_color_pop(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.color_pop.as_ref().map(|p| p.target),
            Some(color_pop::ColorTarget::IniColor { ix: open_ix, .. }) if open_ix == ix
        ) {
            self.close_color_pop(cx);
            return;
        }
        let entries = self.ini_entries();
        let Some(e) = entries.get(ix) else {
            return;
        };
        let value = e["value"].as_str().unwrap_or("").to_string();
        if op_edit::parse_var_ref(&value).is_some() {
            return;
        }
        let field = ini_defs::find_field(
            e["section"].as_str().unwrap_or(""),
            e["key"].as_str().unwrap_or(""),
        );
        let alpha = matches!(field.map(|f| f.ty), Some(ini_defs::IniType::Rgba));
        let rgba = op_edit::parse_color(&value).unwrap_or((0, 0, 0, 255));
        let (hex, sub) = self.make_hex_input(window, cx);
        let mut pop = color_pop::ColorPop::new_picker(
            color_pop::ColorTarget::IniColor { ix, alpha },
            rgba,
            hex,
        );
        pop._sub = Some(sub);
        self.color_pop = Some(pop);
        self.sync_hex_input(window, cx);
        cx.notify();
    }

    fn sync_hex_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pop) = &self.color_pop {
            let hex = pop.hex.clone();
            let text = pop.hex_string();
            hex.update(cx, |st, cx| st.set_value(text, window, cx));
        }
    }

    fn apply_hex_input(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parsed) = color_pop::parse_hex_color(&text) else {
            self.sync_hex_input(window, cx);
            return;
        };
        if let Some(pop) = &mut self.color_pop {
            pop.set_rgb(parsed.0, parsed.1, parsed.2);
            if let Some(a) = parsed.3 {
                pop.a = a;
            }
        }
        self.apply_color_pop(window, cx);
    }

    /// Live-apply the popover's working values to its target (the
    /// original's onChange): tint fans out to all targets, layer
    /// patches the one layer, INI writes the entry value. The stage
    /// colour box / layer colour box are re-synced from storage.
    fn apply_color_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pop) = &self.color_pop else {
            return;
        };
        match pop.kind {
            color_pop::CpKind::Adjust => {
                let adj = pop.adj;
                self.patch_tint_targets(cx, move |o| {
                    o.insert("hueShift".into(), serde_json::json!(adj[0]));
                    o.insert("satShift".into(), serde_json::json!(adj[1]));
                    o.insert("lightShift".into(), serde_json::json!(adj[2]));
                    o.insert(
                        "color".into(),
                        serde_json::json!(format!("255,255,255,{}", (adj[3] * 255 + 50) / 100)),
                    );
                });
            }
            color_pop::CpKind::Picker => match pop.target {
                color_pop::ColorTarget::TintStage => {
                    let out = pop.output();
                    self.patch_tint_targets(cx, move |o| {
                        o.insert("color".into(), serde_json::json!(out));
                    });
                    // The stage colour box shows the stored string.
                    self.tint_stage_for = None;
                }
                color_pop::ColorTarget::LayerTint(layer_ix) => {
                    if let Some(cur) = self.layer_current() {
                        let out = pop.output();
                        self.patch_layer(cur, layer_ix, cx, move |o| {
                            o.insert("color".into(), serde_json::json!(out));
                        });
                        self.layer_tint_for = None;
                    }
                }
                color_pop::ColorTarget::IniColor { ix, .. } => {
                    let out = pop.output();
                    self.write_ini_value(ix, out, cx);
                }
            },
        }
        self.sync_hex_input(window, cx);
        cx.notify();
    }

    /// Close the popover; tint targets get the final full-quality
    /// preview recompute (the original's onClose).
    fn close_color_pop(&mut self, cx: &mut Context<Self>) {
        if self.color_pop.take().is_some() {
            self.schedule_tint_preview(cx);
            self.schedule_layer_preview(cx);
            cx.notify();
        }
    }

    fn schedule_tint_preview(&mut self, cx: &mut Context<Self>) {
        let Some(anchor) = self.tint_anchor else {
            self.tint_preview = None;
            self.tint_preview_missing = false;
            return;
        };
        let entries = self.tint_entries();
        let Some(entry) = entries.get(anchor) else {
            self.tint_preview = None;
            self.tint_preview_missing = false;
            return;
        };
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        let eff = self.effective_tint_entry(entry);
        self.tint_preview_seq += 1;
        let seq = self.tint_preview_seq;
        cx.spawn(async move |this, cx| {
            for (cap, settle_ms) in [(512u32, 0u64), (1024u32, 300u64)] {
                if settle_ms > 0 {
                    cx.background_executor()
                        .timer(Duration::from_millis(settle_ms))
                        .await;
                    let alive = this
                        .update(cx, |this, _cx| this.tint_preview_seq == seq)
                        .unwrap_or(false);
                    if !alive {
                        return;
                    }
                }
                let eff2 = eff.clone();
                let sp2 = sp.clone();
                let rendered = cx
                    .background_executor()
                    .spawn(async move {
                        let src = eff2["source"].as_str().unwrap_or("");
                        let exact = eff2["exact"].as_bool().unwrap_or(false);
                        let abs =
                            osc_core::preset_applier::resolve_preview_source(&sp2, src, exact)?;
                        let img = image::open(&abs).ok()?;
                        let (sw, sh) = (img.width(), img.height());
                        let img = if sw > cap || sh > cap {
                            img.thumbnail(cap, cap)
                        } else {
                            img
                        };
                        let kh = if sh > 0 {
                            img.height() as f64 / sh as f64
                        } else {
                            1.0
                        };
                        let mut op = osc_core::preset_applier::tint_op_from_value(&eff2);
                        op_edit::scale_tint_op(&mut op, kh);
                        let out = osc_core::preset_applier::process_tint_image(img.to_rgba8(), &op);
                        Some(preview::rgba_to_render_image(out))
                    })
                    .await;
                let stop = this
                    .update(cx, |this, cx| {
                        if this.tint_preview_seq != seq {
                            return true;
                        }
                        match rendered {
                            Some(img) => {
                                this.tint_preview = Some(img);
                                this.tint_preview_missing = false;
                            }
                            None => {
                                this.tint_preview = None;
                                this.tint_preview_missing = true;
                            }
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if stop {
                    return;
                }
            }
        })
        .detach();
    }

    /// Layer preview: composite the current stack with the core
    /// engine (`render_layer_stack` — exactly what apply writes),
    /// thumbnailed to the preview cap.
    fn schedule_layer_preview(&mut self, cx: &mut Context<Self>) {
        let Some(cur) = self.layer_current() else {
            self.layer_preview = None;
            self.layer_preview_missing = false;
            return;
        };
        let stacks = self.layer_stacks();
        let Some(stack) = stacks.get(cur).cloned() else {
            return;
        };
        if stack["layers"].as_array().map(|l| l.is_empty()) == Some(true) {
            self.layer_preview = None;
            self.layer_preview_missing = false;
            return;
        }
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        self.layer_preview_seq += 1;
        let seq = self.layer_preview_seq;
        cx.spawn(async move |this, cx| {
            let rendered = cx
                .background_executor()
                .spawn(async move {
                    let out = osc_core::preset_applier::render_layer_stack(&sp, &stack).ok()?;
                    let img = image::DynamicImage::ImageRgba8(out);
                    let img = if img.width() > 1024 || img.height() > 1024 {
                        img.thumbnail(1024, 1024)
                    } else {
                        img
                    };
                    Some(preview::rgba_to_render_image(img.to_rgba8()))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.layer_preview_seq != seq {
                    return;
                }
                match rendered {
                    Some(img) => {
                        this.layer_preview = Some(img);
                        this.layer_preview_missing = false;
                    }
                    None => {
                        this.layer_preview = None;
                        this.layer_preview_missing = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn flush_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty0 = self.edit_actions_dirty;
        let mut changed = false;
        // INI values.
        let mut entries = self.ini_entries();
        for (i, e) in entries.iter_mut().enumerate() {
            let Some(input) = self.ini_inputs.get(i) else {
                continue;
            };
            if e["_delete"].as_bool() == Some(true) {
                continue;
            }
            let raw = input.read(cx).value().to_string();
            let section = e["section"].as_str().unwrap_or("").to_string();
            let key = e["key"].as_str().unwrap_or("").to_string();
            let field = ini_defs::find_field(&section, &key);
            match field.map(|f| f.ty) {
                Some(ini_defs::IniType::Rgb) | Some(ini_defs::IniType::Rgba) => {
                    // The commit decision lives in osc-core so it
                    // is unit-tested: variable-mode rows and
                    // untouched `var:` references are never written
                    // back from the box.
                    let rgba = matches!(field.map(|f| f.ty), Some(ini_defs::IniType::Rgba));
                    let stored = e["value"].as_str().unwrap_or("").to_string();
                    let var_mode = e["varMode"].as_bool() == Some(true);
                    match osc_core::color_value::color_flush(&stored, &raw, var_mode, rgba) {
                        osc_core::color_value::ColorFlush::Keep => {}
                        osc_core::color_value::ColorFlush::Write(n) => {
                            if stored != n {
                                changed = true;
                            }
                            e["value"] = serde_json::json!(n);
                            if n != raw {
                                input.update(cx, |s, cx| s.set_value(n, window, cx));
                            }
                        }
                        osc_core::color_value::ColorFlush::Reset => {
                            if stored != raw {
                                input.update(cx, |s, cx| s.set_value(stored, window, cx));
                            }
                        }
                    }
                }
                _ => {
                    if e["value"].as_str() != Some(raw.as_str()) {
                        changed = true;
                    }
                    e["value"] = serde_json::json!(raw);
                }
            }
        }
        if self.edit_loaded.is_some() {
            if let Some(e0) = self.edit_loaded.as_mut() {
                e0["actions"]["skinIni"] = Value::Array(entries);
            }
        }
        // File destinations.
        let mut ops = self.unified_ops();
        for (i, op) in ops.iter_mut().enumerate() {
            if op["_type"].as_str() != Some("copy") {
                continue;
            }
            let Some(input) = self.file_inputs.get(i).cloned() else {
                continue;
            };
            let raw = input.read(cx).value().to_string();
            let norm = self.normalize_dest(&raw);
            if op["destination"].as_str() != Some(norm.as_str()) {
                changed = true;
            }
            op["destination"] = serde_json::json!(norm);
            if norm != raw {
                input.update(cx, |s, cx| s.set_value(norm, window, cx));
            }
        }
        if self.edit_loaded.is_some() {
            self.set_unified_ops(&ops);
        }
        if self.flush_tint_layer(Some(window), cx) {
            changed = true;
        }
        self.edit_actions_dirty = dirty0 || changed;
    }

    /// Flush variant usable from async completions (no window at
    /// hand): stored values normalise the same way; only the input
    /// text rewrite is skipped.
    fn flush_inputs_detached(&mut self, cx: &mut Context<Self>) {
        let dirty0 = self.edit_actions_dirty;
        let mut changed = false;
        let mut entries = self.ini_entries();
        for (i, e) in entries.iter_mut().enumerate() {
            let Some(input) = self.ini_inputs.get(i) else {
                continue;
            };
            if e["_delete"].as_bool() == Some(true) {
                continue;
            }
            let raw = input.read(cx).value().to_string();
            let section = e["section"].as_str().unwrap_or("").to_string();
            let key = e["key"].as_str().unwrap_or("").to_string();
            let field = ini_defs::find_field(&section, &key);
            let stored = e["value"].as_str().unwrap_or("").to_string();
            let var_mode = e["varMode"].as_bool() == Some(true);
            let newv = match field.map(|f| f.ty) {
                Some(ini_defs::IniType::Rgb) | Some(ini_defs::IniType::Rgba) => {
                    let rgba = matches!(field.map(|f| f.ty), Some(ini_defs::IniType::Rgba));
                    // Same decision as `flush_inputs`; Keep/Reset
                    // leave the stored value in place (the old
                    // `unwrap_or(raw)` fallback could persist
                    // unparseable text here).
                    match osc_core::color_value::color_flush(&stored, &raw, var_mode, rgba) {
                        osc_core::color_value::ColorFlush::Write(n) => n,
                        _ => stored.clone(),
                    }
                }
                _ => raw,
            };
            if stored != newv {
                changed = true;
            }
            e["value"] = serde_json::json!(newv);
        }
        if self.edit_loaded.is_some() {
            if let Some(e0) = self.edit_loaded.as_mut() {
                e0["actions"]["skinIni"] = Value::Array(entries);
            }
            let mut ops = self.unified_ops();
            for (i, op) in ops.iter_mut().enumerate() {
                if op["_type"].as_str() != Some("copy") {
                    continue;
                }
                if let Some(input) = self.file_inputs.get(i) {
                    let raw = input.read(cx).value().to_string();
                    let norm =
                        op_edit::append_src_ext(&raw.trim().trim_matches('"').replace('\\', "/"));
                    if op["destination"].as_str() != Some(norm.as_str()) {
                        changed = true;
                    }
                    op["destination"] = serde_json::json!(norm);
                }
            }
            self.set_unified_ops(&ops);
        }
        if self.flush_tint_layer(None, cx) {
            changed = true;
        }
        self.edit_actions_dirty = dirty0 || changed;
    }

    /// Destination commit normalisation (file-copy-editor.js
    /// `commitDest`): strip quotes, fold an absolute in-skin path
    /// to relative (outside → warn + clear), unify slashes, then
    /// strip the extension via `appendSrcExt`.
    fn normalize_dest(&mut self, raw: &str) -> String {
        let mut v = raw.trim().trim_matches('"').to_string();
        let lower = v.to_lowercase();
        if lower.len() >= 2 && lower.as_bytes()[1] == b':' {
            let skin = self.skin_path.as_deref().unwrap_or("").replace('\\', "/");
            let cand = v.replace('\\', "/");
            if !skin.is_empty()
                && cand.len() > skin.len()
                && cand[..skin.len()].eq_ignore_ascii_case(&skin)
                && cand.as_bytes()[skin.len()] == b'/'
            {
                v = cand[skin.len() + 1..].to_string();
            } else {
                self.set_status(ui_text::text("file.destOutsideSkin"), true);
                v = String::new();
            }
        }
        op_edit::append_src_ext(&v.replace('\\', "/"))
    }

    /// Add INI actions from the add bar (ini-editor.js `addIniOp`).
    fn add_ini(&mut self, delete_op: bool, window: &mut Window, cx: &mut Context<Self>) {
        let section = self.ini_section.clone();
        let key = self.ini_key_input.read(cx).value().trim().to_string();
        if section.is_empty() || key.is_empty() {
            let msg = if delete_op {
                "ini.selectDeleteTarget"
            } else {
                "ini.selectSectionKey"
            };
            self.set_status(ui_text::text(msg), true);
            return;
        }
        let Some(field) = ini_defs::find_field(&section, &key) else {
            self.set_status(ui_text::text("ini.invalidKey"), true);
            return;
        };
        let mania_keys: Option<i64> = if section == "Mania" {
            match self.ini_keys_input.read(cx).value().trim().parse::<i64>() {
                Ok(n) if (1..=18).contains(&n) => Some(n),
                _ => {
                    self.set_status(ui_text::text("ini.enterManiaKeys"), true);
                    return;
                }
            }
        } else {
            None
        };
        self.flush_inputs(window, cx);
        let mut entries = self.ini_entries();
        let label = ui_text::ini_field_label(&key);
        let default = field.default.map(|d| d.to_string()).unwrap_or_default();
        // Expand a per-column field into one entry per column;
        // every added entry carries `_cn`, the field's label at add
        // time (ini-editor.js addIniOp).
        let mut expanded: Vec<Value> = Vec::new();
        if field.per_column {
            if let Some(n) = mania_keys {
                for col in 0..n {
                    let mut e = serde_json::json!({
                        "section": section,
                        "maniaKeys": n,
                        "key": key.replace('#', &col.to_string()),
                        "value": default,
                    });
                    e["_cn"] = serde_json::json!(format!(
                        "{label} {}",
                        ui_text::text_with("ini.columnSuffix", &[("n", &col.to_string())])
                    ));
                    if delete_op {
                        e["_delete"] = serde_json::json!(true);
                    }
                    expanded.push(e);
                }
            }
        }
        if expanded.is_empty() {
            let mut e = serde_json::json!({
                "section": section,
                "key": key,
                "value": default,
                "_cn": label,
            });
            if let Some(n) = mania_keys {
                e["maniaKeys"] = serde_json::json!(n);
            }
            if delete_op {
                e["_delete"] = serde_json::json!(true);
            }
            expanded.push(e);
        }
        // Duplicate guard: same section + key + key count + delete
        // flag (ini-editor.js dedupeKey).
        let dup = |e: &Value| {
            (
                e["section"].as_str().unwrap_or("").to_string(),
                e["key"].as_str().unwrap_or("").to_string(),
                e["maniaKeys"].as_i64(),
                e["_delete"].as_bool().unwrap_or(false),
            )
        };
        let existing: HashSet<(String, String, Option<i64>, bool)> =
            entries.iter().map(&dup).collect();
        let mut skipped = 0usize;
        let mut added: Vec<usize> = Vec::new();
        for e in expanded {
            if existing.contains(&dup(&e)) {
                skipped += 1;
            } else {
                added.push(entries.len());
                entries.push(e);
            }
        }
        if added.is_empty() {
            let msg = if delete_op {
                "ini.delOpExists"
            } else {
                "ini.opExists"
            };
            self.set_status(ui_text::text(msg), true);
            return;
        }
        if skipped > 0 {
            self.set_status(
                ui_text::text_with("ini.skippedDup", &[("n", &skipped.to_string())]),
                false,
            );
        }
        self.set_ini_entries(entries);
        self.ini_sel = added.iter().copied().collect();
        self.ini_anchor = added.first().copied();
        self.sync_ini_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        cx.notify();
    }

    fn delete_ini_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ini_sel.is_empty() {
            return;
        }
        self.flush_inputs(window, cx);
        let mut entries = self.ini_entries();
        let n = self.ini_sel.len();
        let mut idx: Vec<usize> = self.ini_sel.iter().copied().collect();
        idx.sort_unstable_by(|a, b| b.cmp(a));
        for i in idx {
            if i < entries.len() {
                entries.remove(i);
            }
        }
        self.set_ini_entries(entries);
        self.ini_sel.clear();
        self.ini_anchor = None;
        self.sync_ini_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.set_status(
            ui_text::text_with("ini.deleted", &[("n", &n.to_string())]),
            false,
        );
        cx.notify();
    }

    /// Bool toggle / section-select cycle write (the control edits
    /// the row's own value; the original's multi-row syncField is
    /// not reproduced — see the phase-2 notes).
    fn write_ini_value(&mut self, ix: usize, value: String, cx: &mut Context<Self>) {
        let mut entries = self.ini_entries();
        if ix < entries.len() {
            entries[ix]["value"] = serde_json::json!(value);
            self.set_ini_entries(entries);
            self.refresh_edit_dirty(cx);
        }
        cx.notify();
    }

    fn fill_ini_group(&mut self, indices: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if indices.len() < 2 {
            return;
        }
        self.flush_inputs(window, cx);
        let mut entries = self.ini_entries();
        let v = entries
            .get(indices[0])
            .and_then(|e| e["value"].as_str().map(str::to_string))
            .unwrap_or_default();
        for &i in &indices[1..] {
            if i < entries.len() {
                entries[i]["value"] = serde_json::json!(v);
            }
        }
        let n = indices.len();
        self.set_ini_entries(entries);
        self.sync_ini_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.set_status(
            ui_text::text_with("ini.filled", &[("n", &n.to_string())]),
            false,
        );
        cx.notify();
    }

    /// "Fill all columns" on a list-typed Mania field
    /// (ini-editor.js `fillListAll`).
    fn fill_ini_list(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_inputs(window, cx);
        let mut entries = self.ini_entries();
        let Some(e) = entries.get(ix).cloned() else {
            return;
        };
        let section = e["section"].as_str().unwrap_or("");
        let key = e["key"].as_str().unwrap_or("");
        let Some(field) = ini_defs::find_field(section, key) else {
            return;
        };
        let mk = e["maniaKeys"].as_i64().unwrap_or(0);
        let count = match field.fill_count {
            ini_defs::FillCount::Keys => mk,
            ini_defs::FillCount::KeysMinus1 => (mk - 1).max(0),
            ini_defs::FillCount::KeysPlus1 => mk + 1,
        };
        if count <= 0 {
            return;
        }
        let raw = e["value"].as_str().unwrap_or("");
        let first = raw
            .split(',')
            .map(|p| p.trim())
            .find(|p| !p.is_empty())
            .unwrap_or("0")
            .to_string();
        let filled = vec![first; count as usize].join(",");
        entries[ix]["value"] = serde_json::json!(filled);
        self.set_ini_entries(entries);
        self.sync_ini_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.set_status(
            ui_text::text_with("ini.filledColumns", &[("n", &count.to_string())]),
            false,
        );
        cx.notify();
    }

    /// ColumnStart centering prompt (ini-editor.js
    /// `promptCenterValues` + `onCenterConfirm`).
    fn open_center_prompt(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_inputs(window, cx);
        let entries = self.ini_entries();
        let Some(e) = entries.get(ix) else {
            return;
        };
        let mk = e["maniaKeys"].as_i64().unwrap_or(0);
        // Value source: the preset's own same-count entries first,
        // then the skin's real skin.ini (ini-editor.js fallback).
        let from_entries = |k: &str| -> Option<String> {
            entries.iter().find_map(|x| {
                if x["section"].as_str() == Some("Mania")
                    && x["maniaKeys"].as_i64() == Some(mk)
                    && x["key"].as_str() == Some(k)
                {
                    x["value"].as_str().map(str::to_string)
                } else {
                    None
                }
            })
        };
        let mut width = from_entries("ColumnWidth");
        let mut spacing = from_entries("ColumnSpacing");
        if width.is_none() || spacing.is_none() {
            let sections =
                osc_core::ini_reader::read_skin_ini(self.skin_path.as_deref().unwrap_or(""));
            let mk_s = mk.to_string();
            if let Some(sec) = sections.iter().find(|s| {
                s.section == "Mania" && s.keys.get("Keys").map(|v| v.trim()) == Some(mk_s.as_str())
            }) {
                if width.is_none() {
                    width = sec.keys.get("ColumnWidth").cloned();
                }
                if spacing.is_none() {
                    spacing = sec.keys.get("ColumnSpacing").cloned();
                }
            }
        }
        let inputs: Vec<Entity<InputState>> = [
            "16/9",
            width.as_deref().unwrap_or(""),
            spacing.as_deref().unwrap_or(""),
        ]
        .iter()
        .map(|val| {
            cx.new(|cx| {
                let mut st = InputState::new(window, cx);
                st.set_value(val.to_string(), window, cx);
                st
            })
        })
        .collect();
        if let Some(first) = inputs.first() {
            first.update(cx, |s, cx| s.focus(window, cx));
        }
        self.modal = Some(Modal::CenterPrompt { inputs, ix });
        cx.notify();
    }

    fn confirm_center_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::CenterPrompt { inputs, ix }) = &self.modal else {
            return;
        };
        let ix = *ix;
        let vals: Vec<String> = inputs
            .iter()
            .map(|i| i.read(cx).value().trim().to_string())
            .collect();
        if vals.iter().any(|v| v.is_empty()) {
            self.set_status(ui_text::text("ini.centerEmpty"), true);
            return;
        }
        // Ratio: "16/9" fraction or a plain number; junk → 16/9.
        let ratio = if let Some((a, b)) = vals[0].split_once('/') {
            match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
                (Ok(a), Ok(b)) if b != 0. => a / b,
                _ => 16. / 9.,
            }
        } else {
            vals[0].parse::<f64>().unwrap_or(16. / 9.)
        };
        let entries = self.ini_entries();
        let mk = entries
            .get(ix)
            .and_then(|e| e["maniaKeys"].as_i64())
            .unwrap_or(0);
        let sum_field = |raw: &str| -> f64 {
            let parts: Vec<f64> = raw
                .split(',')
                .map(|p| p.trim().parse::<f64>().unwrap_or(0.))
                .collect();
            if parts.len() == 1 && mk > 1 {
                parts[0] * mk as f64
            } else {
                parts.iter().sum()
            }
        };
        let start = (480. * ratio - (sum_field(&vals[1]) + sum_field(&vals[2]))) / 2.;
        let start = (start * 100.).round() / 100.;
        let text = if start.fract() == 0. {
            format!("{}", start as i64)
        } else {
            format!("{start}")
        };
        let mut entries = entries;
        if ix < entries.len() {
            entries[ix]["value"] = serde_json::json!(text);
            self.set_ini_entries(entries);
        }
        self.modal = None;
        self.sync_ini_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        cx.notify();
    }

    /// Path field folder button (ini-editor.js path picker): pick a
    /// PNG inside the skin and store it as a skin.ini path value.
    fn pick_ini_path(&mut self, ix: usize, cx: &mut Context<Self>) {
        let skin = self.skin_path.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let picked = bg
                .spawn(async move {
                    file_dialog::pick_files_native(skin.as_deref(), file_dialog::PickFilter::Png)
                })
                .await;
            let Some(p) = picked.into_iter().next() else {
                return;
            };
            let full = p.to_string_lossy().replace('\\', "/");
            this.update(cx, |this, cx| {
                let converted = op_edit::convert_to_skin_ini_path(
                    &full,
                    &this
                        .skin_path
                        .as_deref()
                        .unwrap_or("")
                        .replace(char::from(92), "/"),
                );
                this.flush_inputs_detached(cx);
                let mut entries = this.ini_entries();
                if ix < entries.len() {
                    entries[ix]["value"] = serde_json::json!(converted);
                    this.set_ini_entries(entries);
                }
                this.pending_ini_resync = true;
                this.refresh_edit_dirty(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Pick source files for the file table (file-copy-editor.js
    /// add flows): "copy" appends copies, "delete" appends deletes;
    /// only files inside the skin are accepted.
    fn add_file_ops(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        let skin = self.skin_path.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let picked = bg
                .spawn(async move {
                    file_dialog::pick_files_native(
                        skin.as_deref(),
                        file_dialog::PickFilter::AllFiles,
                    )
                })
                .await;
            if picked.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                this.flush_inputs_detached(cx);
                let skin_norm = this
                    .skin_path
                    .as_deref()
                    .unwrap_or("")
                    .replace(char::from(92), "/");
                let mut ops = this.unified_ops();
                let copies_before = ops
                    .iter()
                    .filter(|o| o["_type"].as_str() == Some("copy"))
                    .count();
                let mut added: Vec<usize> = Vec::new();
                let mut added_copies = 0usize;
                let mut outside = false;
                for p in &picked {
                    let full = p.to_string_lossy().replace('\\', "/");
                    let Some(rel) = full
                        .strip_prefix(&skin_norm)
                        .map(|r| r.trim_start_matches('/').to_string())
                        .filter(|r| !r.is_empty())
                    else {
                        outside = true;
                        continue;
                    };
                    if kind == "copy" {
                        added.push(copies_before + added_copies);
                        added_copies += 1;
                        ops.push(serde_json::json!({
                            "_type": "copy", "source": rel,
                            "destination": "", "exact": false,
                        }));
                    } else {
                        added.push(ops.len());
                        ops.push(serde_json::json!({
                            "_type": "delete", "path": rel, "exact": false,
                        }));
                    }
                }
                if outside {
                    this.set_status(ui_text::text("file.outsideSkin"), true);
                }
                if !added.is_empty() {
                    this.set_unified_ops(&ops);
                    this.file_sel = added.iter().copied().collect();
                    this.file_anchor = added.first().copied();
                    this.pending_file_resync = true;
                    this.refresh_edit_dirty(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_file_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_sel.is_empty() {
            return;
        }
        self.flush_inputs(window, cx);
        let mut ops = self.unified_ops();
        let n = self.file_sel.len();
        let mut idx: Vec<usize> = self.file_sel.iter().copied().collect();
        idx.sort_unstable_by(|a, b| b.cmp(a));
        for i in idx {
            if i < ops.len() {
                ops.remove(i);
            }
        }
        self.set_unified_ops(&ops);
        self.file_sel.clear();
        self.file_anchor = None;
        self.sync_file_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.set_status(
            ui_text::text_with("file.deleted", &[("n", &n.to_string())]),
            false,
        );
        cx.notify();
    }

    /// Drop-to-reorder for the INI table (op-table.js): flush,
    /// move the payload block to `to_index`, and let the
    /// selection follow the moved block.
    fn reorder_ini(
        &mut self,
        payload: Vec<usize>,
        to_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        let entries = self.ini_entries();
        let count = payload.len();
        let (entries, insert_at) = op_edit::reorder_array(&entries, &payload, to_index);
        self.set_ini_entries(entries);
        self.ini_sel = (insert_at..insert_at + count).collect();
        self.ini_anchor = Some(insert_at);
        self.sync_ini_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        cx.notify();
    }

    /// Same for the unified file table (the split back into
    /// copies/deletes preserves order within each bucket, exactly
    /// like the original's `applyFileOps`).
    fn reorder_file(
        &mut self,
        payload: Vec<usize>,
        to_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_inputs(window, cx);
        let ops = self.unified_ops();
        let count = payload.len();
        let (ops, insert_at) = op_edit::reorder_array(&ops, &payload, to_index);
        self.set_unified_ops(&ops);
        self.file_sel = (insert_at..insert_at + count).collect();
        self.file_anchor = Some(insert_at);
        self.sync_file_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        cx.notify();
    }

    /// Delete an explicit payload (a drag onto the delete zone
    /// carries its own indices rather than the live selection).
    fn delete_ini_payload(
        &mut self,
        payload: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ini_sel = payload.into_iter().collect();
        self.delete_ini_selected(window, cx);
    }

    fn delete_file_payload(
        &mut self,
        payload: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_sel = payload.into_iter().collect();
        self.delete_file_selected(window, cx);
    }

    fn toggle_file_exact(&mut self, ix: usize, cx: &mut Context<Self>) {
        let mut ops = self.unified_ops();
        if ix < ops.len() {
            let cur = ops[ix]["exact"].as_bool().unwrap_or(false);
            ops[ix]["exact"] = serde_json::json!(!cur);
            self.set_unified_ops(&ops);
            self.refresh_edit_dirty(cx);
        }
        cx.notify();
    }

    fn fill_file_group(
        &mut self,
        indices: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if indices.len() < 2 {
            return;
        }
        self.flush_inputs(window, cx);
        let mut ops = self.unified_ops();
        let head = ops.get(indices[0]).cloned().unwrap_or(Value::Null);
        for &i in &indices[1..] {
            if i < ops.len() {
                if ops[i]["_type"].as_str() == Some("copy") {
                    ops[i]["destination"] = head["destination"].clone();
                }
                ops[i]["exact"] = head["exact"].clone();
            }
        }
        let n = indices.len();
        self.set_unified_ops(&ops);
        self.sync_file_inputs(window, cx);
        self.refresh_edit_dirty(cx);
        self.set_status(
            ui_text::text_with("file.filled", &[("n", &n.to_string())]),
            false,
        );
        cx.notify();
    }

    /// Re-source (file-copy-editor.js `resourceOp`): clicking a
    /// row's thumbnail re-picks its source; a group header re-picks
    /// the whole sequence at once. The original regenerates group
    /// member names from the first picked frame's index — picking
    /// the actual frame files directly reaches the same stored
    /// result. The row's destination / exact state is inherited.
    fn resource_file_op(&mut self, first_ix: usize, group: bool, cx: &mut Context<Self>) {
        let ops = self.unified_ops();
        let Some(head) = ops.get(first_ix).cloned() else {
            return;
        };
        let targets: Vec<usize> = if group {
            let plan = op_edit::file_row_plan(&ops, unified_file_of);
            plan.iter()
                .find_map(|r| match r {
                    op_edit::FileRow::Group { indices, .. } if indices.contains(&first_ix) => {
                        Some(indices.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| vec![first_ix])
        } else {
            vec![first_ix]
        };
        let cur_file = unified_file_of(&head).to_string();
        let initial = PathBuf::from(self.skin_path.as_deref().unwrap_or(""))
            .join(&cur_file)
            .parent()
            .map(|p| p.to_string_lossy().to_string());
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let picked = bg
                .spawn(async move {
                    file_dialog::pick_files_native(
                        initial.as_deref(),
                        file_dialog::PickFilter::AllFiles,
                    )
                })
                .await;
            if picked.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                this.flush_inputs_detached(cx);
                let skin_norm = this
                    .skin_path
                    .as_deref()
                    .unwrap_or("")
                    .replace(char::from(92), "/");
                let mut fresh: Vec<Value> = Vec::new();
                let mut outside = false;
                for p in &picked {
                    let full = p.to_string_lossy().replace('\\', "/");
                    let Some(rel) = full
                        .strip_prefix(&skin_norm)
                        .map(|r| r.trim_start_matches('/').to_string())
                        .filter(|r| !r.is_empty())
                    else {
                        outside = true;
                        continue;
                    };
                    if head["_type"].as_str() == Some("delete") {
                        fresh.push(serde_json::json!({
                            "_type": "delete", "path": rel,
                            "exact": head["exact"].clone(),
                        }));
                    } else {
                        fresh.push(serde_json::json!({
                            "_type": "copy", "source": rel,
                            "destination": head["destination"].clone(),
                            "exact": head["exact"].clone(),
                        }));
                    }
                }
                if outside {
                    this.set_status(ui_text::text("file.outsideSkin"), true);
                }
                if fresh.is_empty() {
                    return;
                }
                let ops_now = this.unified_ops();
                let insert_at = targets[0].min(ops_now.len().saturating_sub(1));
                let tset: HashSet<usize> = targets.iter().copied().collect();
                let mut next: Vec<Value> = Vec::new();
                for (i, op) in ops_now.into_iter().enumerate() {
                    if i == insert_at {
                        next.extend(fresh.iter().cloned());
                    }
                    if !tset.contains(&i) {
                        next.push(op);
                    }
                }
                this.file_sel = (insert_at..insert_at + fresh.len()).collect();
                this.file_anchor = Some(insert_at);
                this.set_unified_ops(&next);
                this.pending_file_resync = true;
                this.refresh_edit_dirty(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Decode a file-table source thumbnail in the background
    /// (image extensions only; other files show the file icon).
    fn ensure_file_thumb(&mut self, rel: &str, cx: &mut Context<Self>) {
        if self.file_thumbs.contains_key(rel) || self.file_thumbs_busy.contains(rel) {
            return;
        }
        let lower = rel.to_ascii_lowercase();
        if ![".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp"]
            .iter()
            .any(|x| lower.ends_with(x))
        {
            self.file_thumbs.insert(rel.to_string(), None);
            return;
        }
        self.file_thumbs_busy.insert(rel.to_string());
        let abs = PathBuf::from(self.skin_path.as_deref().unwrap_or("")).join(rel);
        let key = rel.to_string();
        cx.spawn(async move |this, cx| {
            let img = preview::decode_preview_image(&abs, None);
            this.update(cx, |this, cx| {
                this.file_thumbs_busy.remove(&key);
                this.file_thumbs.insert(key, img);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn do_save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(sp) = self.skin_path.clone() else {
            return false;
        };
        // Commit the operation-table row inputs first (phase 2) so
        // the branches below persist what the tables show.
        self.flush_inputs(window, cx);
        let (name_raw, desc, pv) = self.edit_values(cx);
        let name = name_raw.trim().to_string();
        let is_group = matches!(self.edit_target, EditTarget::Group(_));
        if name.is_empty() {
            self.set_status(
                ui_text::text(if is_group {
                    "group.nameRequired"
                } else {
                    "preset.nameRequired"
                }),
                true,
            );
            cx.notify();
            return false;
        }
        let target = self.edit_target.clone();
        let loaded = self.edit_loaded.clone();
        let new_parent = self.edit_new_parent;
        let result: Result<EditTarget, String> = (|| {
            match target {
                EditTarget::Preset(id) => {
                    let mut data = loaded.unwrap_or_else(|| serde_json::json!({}));
                    data["meta"]["name"] = Value::String(name);
                    data["meta"]["description"] = Value::String(desc);
                    if pv.is_empty() {
                        // Image kind drops stale sequence fields
                        // (doSave's explicit delete).
                        data["meta"]["previewPath"] = Value::String(String::new());
                        if let Some(m) = data["meta"].as_object_mut() {
                            m.remove("previewKind");
                            m.remove("previewFrames");
                            m.remove("previewFps");
                        }
                    } else {
                        data["meta"]["previewPath"] = Value::String(pv);
                    }
                    osc_core::preset_manager::save_preset(&sp, Some(id), &data)
                        .map(|_| EditTarget::Preset(id))
                }
                EditTarget::New => {
                    let mut meta = serde_json::json!({
                        "name": name, "description": desc, "previewPath": pv
                    });
                    // A sequence picked before the first save keeps
                    // its kind/frames/fps (they ride in edit_loaded).
                    if let Some(lm) = loaded.as_ref().map(|v| &v["meta"]) {
                        for k in ["previewKind", "previewFrames", "previewFps"] {
                            if let Some(v) = lm.get(k) {
                                if !v.is_null() {
                                    meta[k] = v.clone();
                                }
                            }
                        }
                    }
                    let data = serde_json::json!({
                        "meta": meta,
                        // Actions added before the first save (the
                        // INI/file tables are live for new presets)
                        // ride in edit_loaded — persist them, not an
                        // empty set.
                        "actions": loaded
                            .as_ref()
                            .and_then(|l| l.get("actions").cloned())
                            .unwrap_or_else(empty_actions)
                    });
                    let id = osc_core::preset_manager::save_preset(&sp, None, &data)?;
                    if let Some(parent) = new_parent {
                        osc_core::preset_manager::move_preset(&sp, id, Some(parent), None)?;
                    }
                    Ok(EditTarget::Preset(id))
                }
                EditTarget::Group(id) => {
                    let orig = loaded
                        .as_ref()
                        .and_then(|v| v["meta"]["name"].as_str())
                        .unwrap_or("")
                        .to_string();
                    if name != orig {
                        osc_core::preset_manager::rename_group(&sp, id, &name)?;
                    }
                    osc_core::preset_manager::set_group_description(&sp, id, &desc)?;
                    let meta = loaded.as_ref().map(|v| &v["meta"]);
                    let kind = meta
                        .and_then(|m| m["previewKind"].as_str())
                        .map(str::to_string);
                    let frames: Option<Vec<String>> = meta.and_then(|m| {
                        m["previewFrames"].as_array().map(|a| {
                            a.iter()
                                .filter_map(|f| f.as_str().map(str::to_string))
                                .collect()
                        })
                    });
                    let fps = meta
                        .and_then(|m| m["previewFps"].as_i64())
                        .map(|f| f as i32);
                    osc_core::preset_manager::set_group_preview(
                        &sp,
                        id,
                        if pv.is_empty() { None } else { Some(&pv) },
                        kind.as_deref(),
                        frames,
                        fps,
                    )?;
                    // Table groups own actions too (doSaveGroup's
                    // fourth step); plain groups have none to save.
                    let is_table =
                        loaded.as_ref().and_then(|v| v["meta"]["type"].as_str()) == Some("table");
                    if is_table {
                        if let Some(actions) = loaded.as_ref().and_then(|v| v.get("actions")) {
                            osc_core::preset_manager::set_group_actions(&sp, id, actions)?;
                        }
                    }
                    Ok(EditTarget::Group(id))
                }
                EditTarget::None => Ok(EditTarget::None),
            }
        })();
        match result {
            Ok(saved) => {
                self.set_status(
                    ui_text::text(if is_group {
                        "group.saved"
                    } else {
                        "preset.saved"
                    }),
                    false,
                );
                self.refresh_skin_data(cx);
                self.load_edit_target(saved, window, cx);
                true
            }
            Err(e) => {
                self.set_status(
                    ui_text::text_with(
                        if is_group {
                            "group.saveFailed"
                        } else {
                            "preset.saveFailed"
                        },
                        &[("msg", &e)],
                    ),
                    true,
                );
                cx.notify();
                false
            }
        }
    }

    /// The unsaved-changes guard (confirmSwitchIfDirty): an unsaved
    /// NEW preset has nothing on disk and is discarded silently;
    /// anything else dirty asks first.
    fn nav_with_guard(&mut self, nav: PendingNav, window: &mut Window, cx: &mut Context<Self>) {
        // Operation-table typing is only visible in the loaded
        // entry after a flush; flush first so the guard (and the
        // silent-discard rule for new presets) sees table edits.
        if self.edit_target != EditTarget::None {
            self.flush_inputs(window, cx);
            self.refresh_edit_dirty(cx);
        }
        if self.edit_dirty {
            if matches!(self.edit_target, EditTarget::New) {
                self.edit_dirty = false;
            } else {
                self.modal = Some(Modal::ConfirmDirty { pending: nav });
                cx.notify();
                return;
            }
        }
        self.execute_nav(nav, window, cx);
    }

    fn execute_nav(&mut self, nav: PendingNav, window: &mut Window, cx: &mut Context<Self>) {
        match nav {
            PendingNav::Select(t) => self.load_edit_target(t, window, cx),
            PendingNav::NewPreset { parent } => {
                self.edit_new_parent = parent;
                self.load_edit_target(EditTarget::New, window, cx);
            }
            PendingNav::ExitToUse => {
                self.mode = AppMode::Use;
                if let Some(name) = self.selected_skin.clone() {
                    self.load_skin(&name, cx);
                }
                cx.notify();
            }
        }
    }

    fn parent_of_preset(&self, pid: i64) -> Option<i64> {
        self.skin_data.as_ref()?["groups"]
            .as_array()?
            .iter()
            .find_map(|g| {
                g["children"].as_array().and_then(|kids| {
                    kids.iter()
                        .any(|c| {
                            c["type"].as_str() == Some("preset") && c["id"].as_i64() == Some(pid)
                        })
                        .then(|| g["id"].as_i64())
                        .flatten()
                })
            })
    }

    /// Where a new item goes (buildBottomActions' parent rule,
    /// phase-1 simplification — see PREP2.md): inside the selected
    /// group, at the selected preset's level, else root.
    fn current_parent_for_new(&self) -> Option<i64> {
        match self.edit_target {
            EditTarget::Group(g) => Some(g),
            EditTarget::Preset(p) => self.parent_of_preset(p),
            _ => None,
        }
    }

    fn request_new_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.current_parent_for_new();
        self.nav_with_guard(PendingNav::NewPreset { parent }, window, cx);
    }

    fn open_name_prompt(&mut self, table: bool, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(ui_text::text("group.namePlaceholder"))
        });
        let fh = input.read(cx).focus_handle(cx);
        window.focus(&fh);
        self.modal = Some(Modal::NamePrompt { table, input });
        cx.notify();
    }

    fn confirm_name_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NamePrompt { table, input }) = &self.modal else {
            return;
        };
        let table = *table;
        let name = input.read(cx).value().trim().to_string();
        self.modal = None;
        if name.is_empty() {
            cx.notify();
            return;
        }
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        let parent = self.current_parent_for_new();
        match osc_core::preset_manager::add_group(
            &sp,
            &name,
            parent,
            if table { "table" } else { "" },
        ) {
            Ok(id) => {
                self.set_status(
                    ui_text::text_with(
                        if table {
                            "group.createdTable"
                        } else {
                            "group.created"
                        },
                        &[("name", &name)],
                    ),
                    false,
                );
                self.refresh_skin_data(cx);
                self.load_edit_target(EditTarget::Group(id), window, cx);
            }
            Err(e) => {
                self.set_status(
                    ui_text::text_with("group.createFailed", &[("msg", &e)]),
                    true,
                );
                cx.notify();
            }
        }
    }

    /// Delete the current target. A preset asks first (doDelete's
    /// confirm); a group is deleted recursively at once, matching
    /// the sidebar delete zone's no-confirm behaviour, and reports
    /// the subtree counts.
    fn request_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        match self.edit_target.clone() {
            EditTarget::Preset(id) => {
                let name = self
                    .edit_loaded
                    .as_ref()
                    .and_then(|v| v["meta"]["name"].as_str().map(str::to_string))
                    .unwrap_or_else(|| {
                        osc_core::i18n::t("preset.fallback_name", &[("id", &id.to_string())])
                    });
                self.modal = Some(Modal::ConfirmDeletePreset { id, name });
                cx.notify();
            }
            EditTarget::Group(id) => {
                match osc_core::preset_manager::delete_group_recursive(&sp, id) {
                    Ok(res) => {
                        let presets = res["deletedPresets"].as_i64().unwrap_or(0).to_string();
                        let groups = res["deletedGroups"].as_i64().unwrap_or(0).to_string();
                        self.set_status(
                            ui_text::text_with(
                                "group.deletedRecursive",
                                &[("presets", &presets), ("groups", &groups)],
                            ),
                            false,
                        );
                        self.refresh_skin_data(cx);
                        self.load_edit_target(EditTarget::None, window, cx);
                    }
                    Err(e) => {
                        self.set_status(
                            ui_text::text_with("group.deleteFailed", &[("msg", &e)]),
                            true,
                        );
                        cx.notify();
                    }
                }
            }
            _ => {}
        }
    }

    fn confirm_delete_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::ConfirmDeletePreset { id, .. }) = &self.modal else {
            return;
        };
        let id = *id;
        self.modal = None;
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        osc_core::preset_manager::delete_presets(&sp, &[id]);
        self.set_status(ui_text::text("preset.deletedToast"), false);
        self.refresh_skin_data(cx);
        // The button path always deletes the edited preset; a
        // drag-delete may target another one — only reset the
        // editor when its target is actually gone (the original
        // clears the editor state in exactly that case).
        if !self.edit_target_alive() {
            self.load_edit_target(EditTarget::None, window, cx);
        }
    }

    /// Execute a planned tree drop (drag.rs). A flatten outcome
    /// detours through its confirm dialog first, exactly like the
    /// original's drop handler awaiting the dialog.
    fn start_tree_drop(
        &mut self,
        outcome: DropOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if outcome.steps.is_empty() {
            return;
        }
        if outcome.confirm_flatten {
            self.modal = Some(Modal::ConfirmFlatten {
                steps: outcome.steps,
            });
            cx.notify();
            return;
        }
        self.execute_drag_steps(outcome.steps, window, cx);
    }

    fn confirm_flatten(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::ConfirmFlatten { steps }) = self.modal.take() else {
            return;
        };
        self.execute_drag_steps(steps, window, cx);
    }

    /// Run a drop's steps through osc-core, in order, then refresh
    /// (the original refreshes after every drop). If the target
    /// being edited disappeared in the process (a hoisted group
    /// shell, a deleted subtree), the editor falls back to no
    /// target, like the original re-rendering an empty editor.
    fn execute_drag_steps(
        &mut self,
        steps: Vec<DragStep>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        let mut run: Result<(), String> = Ok(());
        for step in &steps {
            run = execute_drag_step(&sp, step);
            if run.is_err() {
                break;
            }
        }
        if let Err(e) = run {
            self.set_status(ui_text::text_with("group.moveFailed", &[("msg", &e)]), true);
        }
        self.refresh_skin_data(cx);
        if !self.edit_target_alive() {
            self.load_edit_target(EditTarget::None, window, cx);
        }
    }

    /// Drag the current tree selection (or a given target) onto
    /// the delete zone: the same rules as the phase-1 button —
    /// presets ask first, groups delete recursively at once.
    fn drag_delete(&mut self, target: DragRef, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sp) = self.skin_path.clone() else {
            return;
        };
        if target.group {
            match osc_core::preset_manager::delete_group_recursive(&sp, target.id) {
                Ok(res) => {
                    let presets = res["deletedPresets"].as_i64().unwrap_or(0).to_string();
                    let groups = res["deletedGroups"].as_i64().unwrap_or(0).to_string();
                    self.set_status(
                        ui_text::text_with(
                            "group.deletedRecursive",
                            &[("presets", &presets), ("groups", &groups)],
                        ),
                        false,
                    );
                    self.refresh_skin_data(cx);
                    if !self.edit_target_alive() {
                        self.load_edit_target(EditTarget::None, window, cx);
                    }
                }
                Err(e) => {
                    self.set_status(
                        ui_text::text_with("group.deleteFailed", &[("msg", &e)]),
                        true,
                    );
                    cx.notify();
                }
            }
        } else {
            let name = self
                .skin_data
                .as_ref()
                .and_then(|d| d["presets"].as_array())
                .and_then(|a| {
                    a.iter()
                        .find(|p| p["id"].as_i64() == Some(target.id))
                        .and_then(|p| p["meta"]["name"].as_str().map(str::to_string))
                })
                .unwrap_or_else(|| {
                    osc_core::i18n::t("preset.fallback_name", &[("id", &target.id.to_string())])
                });
            self.modal = Some(Modal::ConfirmDeletePreset {
                id: target.id,
                name,
            });
            cx.notify();
        }
    }

    /// Whether the editor's current target still exists in the
    /// (freshly scanned) skin data.
    fn edit_target_alive(&self) -> bool {
        let (arr_key, id) = match self.edit_target {
            EditTarget::Preset(id) => ("presets", id),
            EditTarget::Group(id) => ("groups", id),
            _ => return true,
        };
        self.skin_data
            .as_ref()
            .and_then(|d| d[arr_key].as_array())
            .map_or(false, |a| a.iter().any(|v| v["id"].as_i64() == Some(id)))
    }

    /// Toolbar button / Ctrl+E (app.js btnToggleMode handler):
    /// entering edit mode loads the single use-mode selection if
    /// there is one; leaving goes through the dirty guard.
    fn request_toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_skin.is_none() {
            return;
        }
        match self.mode {
            AppMode::Use => {
                self.mode = AppMode::Edit;
                self.rebuild_edit_rows();
                let initial = if self.selected_presets.len() == 1 {
                    EditTarget::Preset(*self.selected_presets.iter().next().unwrap())
                } else {
                    EditTarget::None
                };
                self.load_edit_target(initial, window, cx);
            }
            AppMode::Edit => self.nav_with_guard(PendingNav::ExitToUse, window, cx),
        }
    }

    fn handle_edit_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Escape is routed by the single ordered chain in
        // handle_escape (handle_key_down intercepts it first).
        let input_focused = self.any_input_focused(window, cx);
        if self.selected_skin.is_none() {
            return;
        }
        match self.match_action(ev) {
            Some("toggle-mode") => {
                if !input_focused {
                    self.request_toggle_mode(window, cx);
                }
            }
            Some("save") => {
                self.do_save_edit(window, cx);
            }
            Some("new-preset") => self.request_new_preset(window, cx),
            Some("new-group") => self.open_name_prompt(false, window, cx),
            Some("new-table-group") => self.open_name_prompt(true, window, cx),
            // "refresh" is inert in edit mode (actionRefresh), and
            // Space-apply reads saved state behind its own dirty
            // dialog in the original — not part of phase 1.
            _ => {}
        }
    }

    // ── In-app keyboard shortcuts ────────────────────────────────────
    // Verified against the original: shortcuts.js DEFAULTS (bindings
    // user-customisable via config shortcut_bindings) + the app.js
    // document keydown router. Use mode has exactly three program
    // shortcuts — refresh (Ctrl+R), toggle-mode (Ctrl+E), apply
    // (Space) — plus the layered Escape below. The preset/group badge
    // keys are NOT in-app shortcuts: the original registered them as
    // OS-level Tauri global shortcuts, which this build does not have
    // yet (osc-platform global_shortcut is still a draft).

    fn binding_for(&self, id: &str) -> Option<String> {
        if let Some(v) = self.cfg.shortcut_bindings.get(id).and_then(|v| v.as_str()) {
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
        match id {
            "refresh" => Some("Ctrl+R".to_string()),
            "toggle-mode" => Some("Ctrl+E".to_string()),
            "apply" => Some("Space".to_string()),
            "save" => Some("Ctrl+S".to_string()),
            "new-preset" => Some("Ctrl+N".to_string()),
            "new-group" => Some("Ctrl+G".to_string()),
            "new-table-group" => Some("Ctrl+Shift+G".to_string()),
            _ => None,
        }
    }

    /// shortcuts.js keyToString(): canonical "Ctrl+Shift+A"-style
    /// string for an event; None for bare modifier presses.
    fn key_event_string(ev: &KeyDownEvent) -> Option<String> {
        let ks = &ev.keystroke;
        match ks.key.to_lowercase().as_str() {
            "control" | "shift" | "alt" | "meta" => return None,
            _ => {}
        }
        let mut parts: Vec<&str> = Vec::new();
        if ks.modifiers.control || ks.modifiers.platform {
            parts.push("Ctrl");
        }
        if ks.modifiers.alt {
            parts.push("Alt");
        }
        if ks.modifiers.shift {
            parts.push("Shift");
        }
        let key_name = match ks.key.as_str() {
            " " | "space" => "Space".to_string(),
            k if k.chars().count() == 1 => k.to_uppercase(),
            k => k.to_string(),
        };
        let mut all: Vec<String> = parts.iter().map(|s| s.to_string()).collect();
        all.push(key_name);
        Some(all.join("+"))
    }

    /// shortcuts.js normalize(): order- and case-insensitive compare.
    fn normalize_binding(s: &str) -> String {
        let mut parts: Vec<String> = s
            .split('+')
            .map(|p| p.trim().to_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        parts.sort();
        parts.join("+")
    }

    fn match_action(&self, ev: &KeyDownEvent) -> Option<&'static str> {
        let norm = Self::normalize_binding(&Self::key_event_string(ev)?);
        let ids: &[&'static str] = match self.mode {
            AppMode::Use => &["refresh", "toggle-mode", "apply"],
            AppMode::Edit => &[
                "refresh",
                "toggle-mode",
                "save",
                "new-preset",
                "new-group",
                "new-table-group",
            ],
        };
        for id in ids {
            if let Some(bound) = self.binding_for(id) {
                if Self::normalize_binding(&bound) == norm {
                    return Some(*id);
                }
            }
        }
        None
    }

    /// True when any text input in the app holds focus.
    fn any_input_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        let mut all: Vec<&Entity<InputState>> = vec![
            &self.skin_search,
            &self.edit_name,
            &self.edit_desc,
            &self.edit_preview_path,
            &self.ini_key_input,
            &self.ini_keys_input,
        ];
        all.extend(self.ini_inputs.iter());
        all.extend(self.file_inputs.iter());
        all.extend(self.tint_inputs.iter());
        all.extend(self.layer_inputs.iter());
        all.extend(self.layer_tint_inputs.iter());
        if let Some(st) = &self.tint_stage {
            all.push(&st.color);
            all.extend(st.nums.iter());
            all.extend(st.hues.iter());
        }
        all.iter()
            .any(|e| e.read(cx).focus_handle(cx).is_focused(window))
    }

    /// The single ordered Escape chain (app.js: the popover guard,
    /// the modal guard, InputConfirm's blur, then the layered
    /// selection clearing). Every layer consumes the key — nothing
    /// falls through to the next layer on the same press.
    ///
    /// 1. Floating layers, topmost first: colour popover → inline
    ///    lists (mode/var/section/key, layer var list) → modal.
    /// 2. An in-flight drag is cancelled (no data changes).
    /// 3. A focused input blurs (focus returns to the root).
    /// 4. Mode level: edit mode clears the active tab's op-table
    ///    selection first, then the editor target (dirty-guarded);
    ///    use mode clears the preset selection, then the skin.
    fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 1 ── floating layers ────────────────────────────────
        if self.color_pop.is_some() {
            self.close_color_pop(cx);
            return;
        }
        if self.tint_mode_open
            || self.tint_var_open
            || self.ini_section_open
            || self.ini_key_open
            || self.layer_var_for.is_some()
        {
            self.tint_mode_open = false;
            self.tint_var_open = false;
            self.ini_section_open = false;
            self.ini_key_open = false;
            self.layer_var_for = None;
            cx.notify();
            return;
        }
        if self.modal.is_some() {
            self.modal = None;
            cx.notify();
            return;
        }
        // 2 ── drag cancel ────────────────────────────────────
        if cx.has_active_drag() {
            cx.stop_active_drag(window);
            self.tree_drop = None;
            self.ini_drop = None;
            self.file_drop = None;
            self.tint_drop = None;
            self.layer_drop = None;
            self.layer_inner_drop = None;
            self.drop_line = None;
            self.tree_dragging = None;
            cx.notify();
            return;
        }
        // 3 ── input blur ─────────────────────────────────────
        if self.any_input_focused(window, cx) {
            window.focus(&self.focus_handle);
            cx.notify();
            return;
        }
        // 4 ── mode level ─────────────────────────────────────
        match self.mode {
            AppMode::Edit => {
                // Innermost first: the active tab's op-table
                // selection (app.js: the active editor's
                // hasSelection/clearSelection precedes the preset
                // list's). The layer tab has two tables; the
                // sub-list is the inner one.
                let cleared = match self.edit_tab {
                    EditTab::Ini if !self.ini_sel.is_empty() => {
                        self.ini_sel.clear();
                        self.ini_anchor = None;
                        true
                    }
                    EditTab::Files if !self.file_sel.is_empty() => {
                        self.file_sel.clear();
                        self.file_anchor = None;
                        true
                    }
                    EditTab::Tint if !self.tint_sel.is_empty() => {
                        self.tint_sel.clear();
                        self.tint_anchor = None;
                        true
                    }
                    EditTab::Layer if !self.layer_inner_sel.is_empty() => {
                        self.layer_inner_sel.clear();
                        self.layer_inner_anchor = None;
                        true
                    }
                    EditTab::Layer if !self.layer_sel.is_empty() => {
                        self.layer_sel.clear();
                        self.layer_anchor = None;
                        true
                    }
                    _ => false,
                };
                if cleared {
                    cx.notify();
                    return;
                }
                if self.edit_target != EditTarget::None {
                    self.nav_with_guard(PendingNav::Select(EditTarget::None), window, cx);
                }
            }
            AppMode::Use => {
                if !self.selected_presets.is_empty() || !self.active_tables.is_empty() {
                    // Clears the whole selection: loose presets and
                    // active table groups alike (app.js Escape).
                    self.selected_presets.clear();
                    self.active_tables.clear();
                    self.refresh_activation_view();
                    self.refresh_apply_units();
                    self.rebuild_rows();
                    self.restore_selected_preview(cx);
                    cx.notify();
                } else if self.selected_skin.is_some() {
                    self.deselect_skin(cx);
                }
            }
        }
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Escape goes through the single ordered chain.
        if ev.keystroke.key == "escape" {
            self.handle_escape(window, cx);
            return;
        }
        // A modal swallows program keys (the prompt's input keeps
        // its own editing keys — those are handled by the input
        // before this routing sees them).
        if self.modal.is_some() {
            if ev.keystroke.key == "enter" && matches!(self.modal, Some(Modal::NamePrompt { .. })) {
                // The name prompt confirms on Enter (promptNewGroupName).
                self.confirm_name_prompt(window, cx);
            } else if ev.keystroke.key == "enter"
                && matches!(self.modal, Some(Modal::FpsPrompt { .. }))
            {
                self.confirm_fps_prompt(window, cx);
            } else if ev.keystroke.key == "enter"
                && matches!(self.modal, Some(Modal::CenterPrompt { .. }))
            {
                self.confirm_center_prompt(window, cx);
            }
            return;
        }
        if self.mode == AppMode::Edit {
            self.handle_edit_key_down(ev, window, cx);
            return;
        }
        let search_focused = self
            .skin_search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        // Program shortcuts are inert until a skin is selected (app.js
        // early return), and Space / Ctrl+E yield to a focused input
        // (the original's isInput guard); Ctrl+R fires regardless.
        if self.selected_skin.is_none() {
            return;
        }
        match self.match_action(ev) {
            Some("refresh") => self.rescan(cx),
            Some("apply") => {
                if !search_focused {
                    self.apply_selected(cx);
                }
            }
            Some("toggle-mode") => {
                if !search_focused {
                    self.request_toggle_mode(window, cx);
                }
            }
            _ => {}
        }
    }

    /// Preset row click (preset-selector.js item handler): Ctrl
    /// toggles within the selection; a plain click is a global
    /// single-select — it clears other presets AND active table
    /// groups — or deselects when this preset is the sole selection.
    fn toggle_preset(&mut self, id: i64, ctrl: bool, cx: &mut Context<Self>) {
        if ctrl {
            if !self.selected_presets.insert(id) {
                self.selected_presets.remove(&id);
            }
        } else {
            let sole = self.selected_presets.len() == 1
                && self.selected_presets.contains(&id)
                && self.active_tables.is_empty();
            self.selected_presets.clear();
            self.active_tables.clear();
            if !sole {
                self.selected_presets.insert(id);
            }
        }
        self.refresh_activation_view();
        self.refresh_apply_units();
        self.rebuild_rows();
        // Click-select refreshes the panel to the new selection at
        // once (preset-selector.js calls showSelectedPreview in the
        // item handler); a hovered row still wins while the pointer
        // stays over it.
        if self.pv_hover.is_none() {
            self.restore_selected_preview(cx);
        }
        cx.notify();
    }

    fn toggle_group(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.collapsed.insert(id) {
            self.collapsed.remove(&id);
        }
        self.rebuild_rows();
        cx.notify();
    }

    /// Aggregate several applier results into one status line.
    fn summarise_many(&mut self, results: &[Value], multi: bool) {
        let sum = |key: &str| -> u64 { results.iter().map(|r| r[key].as_u64().unwrap_or(0)).sum() };
        let ini = sum("skinIniChanges").to_string();
        let copy = sum("filesCopied").to_string();
        let del = sum("filesDeleted").to_string();
        let tint = sum("filesTinted").to_string();
        let warnings: usize = results
            .iter()
            .map(|r| r["warnings"].as_array().map(|a| a.len()).unwrap_or(0))
            .sum();
        let mut msg = if multi {
            ui_text::text_with(
                "apply.appliedMulti",
                &[
                    ("ini", &ini),
                    ("copy", &copy),
                    ("del", &del),
                    ("tint", &tint),
                ],
            )
        } else {
            ui_text::text_with(
                "apply.appliedSingle",
                &[("ini", &ini), ("copy", &copy), ("tint", &tint)],
            )
        };
        if warnings > 0 {
            msg = format!(
                "{} {}",
                msg.trim_end_matches(['.', '!', '。']),
                ui_text::text_with("apply.appliedWithWarnings", &[("n", &warnings.to_string())])
            );
        }
        self.set_status(msg, false);
    }

    /// Toolbar Apply (app.js `actionApply`, use mode): loose selected
    /// presets — excluding the ones active table groups cover — plus
    /// every active table group. The backend `apply_group` expands a
    /// group from the PERSISTED table state, so persist first. (The
    /// original routes this through its apply-confirmation dialog;
    /// that dialog is still a later milestone for the shell, as
    /// before.)
    fn apply_selected(&mut self, cx: &mut Context<Self>) {
        let Some(skin_path) = self.skin_path.clone() else {
            return;
        };
        if self.apply_units == 0 {
            self.set_status(ui_text::text("toast.selectPresetFirst"), true);
            cx.notify();
            return;
        }
        self.persist_table_state();
        // Covered presets: chosen inside active table groups (they
        // are applied by apply_group; re-applying them loose would
        // double-apply).
        let mut covered: HashSet<i64> = HashSet::new();
        if let Some(data) = &self.skin_data {
            let groups = core_groups(data);
            for gid in &self.active_tables {
                let sel = self.table_sel.get(gid).cloned().unwrap_or_default();
                covered.extend(
                    row_activation::collect_apply_units(*gid, &groups, &self.table_expanded, &sel)
                        .preset_ids,
                );
            }
        }
        let mut loose: Vec<i64> = self
            .selected_presets
            .iter()
            .copied()
            .filter(|id| !covered.contains(id))
            .collect();
        loose.sort_unstable();
        let mut groups_sorted: Vec<i64> = self.active_tables.iter().copied().collect();
        groups_sorted.sort_unstable();
        let multi = loose.len() + groups_sorted.len() > 1;
        let mut results: Vec<Value> = Vec::new();
        let mut first_err: Option<String> = None;
        if loose.len() == 1 {
            match preset_applier::apply_preset(&skin_path, loose[0]) {
                Ok(r) => results.push(r),
                Err(e) => first_err = Some(e),
            }
        } else if !loose.is_empty() {
            results.push(preset_applier::apply_multiple_presets(&skin_path, &loose));
        }
        for gid in &groups_sorted {
            match preset_applier::apply_group(&skin_path, *gid, None, false) {
                Ok(r) => results.push(r),
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        if let Some(e) = first_err {
            self.set_status(
                ui_text::text_with("apply.applyFailed", &[("msg", &e)]),
                true,
            );
        } else {
            self.summarise_many(&results, multi);
        }
        cx.notify();
    }
    /// One skin row (36px — the skin list is a uniform_list, so
    /// every row must share one height). The body is the
    /// pre-virtualisation row rendering, unchanged.
    fn render_edit_row(&mut self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let row = self.edit_rows[ix].clone();
        let hue = self.accent_hue;
        let selected = self.edit_target == row.target;
        let gid = match row.target {
            EditTarget::Group(g) => Some(g),
            _ => None,
        };
        let drag_ref = DragRef {
            group: gid.is_some(),
            id: match row.target {
                EditTarget::Preset(i) | EditTarget::Group(i) => i,
                // Tree rows are always presets/groups.
                _ => 0,
            },
        };
        // Drop-target states for THIS row (from the last drag_move):
        // nest = accent fill + accent-dim outline (the CSS uses a
        // dashed outline; GPUI has no dashed borders), being the
        // drag source = the original's 0.3 opacity.
        let nest_target = matches!(
            self.tree_drop,
            Some(TreeDropHint::Row { target, zone: Zone::Nest }) if target == drag_ref
        );
        let is_drag_source = self.tree_dragging == Some(drag_ref);
        // .preset-tree__group-header / .preset-tree__item: padding
        // 5px 8px, gap 6px, radius 4px. In the renderer the row box
        // itself starts at the accumulated nesting offset — each
        // ancestor's children container pads in by 20px — so the
        // selected background/outline box is inset by depth * 20px,
        // NOT stretched to the sidebar's left edge (pixel-measured
        // on the original: a depth-4 row's box starts at ≈80px).
        // The GPUI row is therefore an unstyled full-width outer
        // div carrying an inner box offset by that margin; hover,
        // selection and clicks live on the inner box, as in the
        // renderer (clicks on the indent margin hit the ancestors,
        // not the row). Selected state: --accent-bg-strong + the
        // CSS `outline: 1px solid --accent-dim; outline-offset:
        // -1px` (a transparent border stands in when unselected so
        // the row height never shifts). Text line heights are the
        // body's 1.5 factor made explicit — GPUI otherwise uses
        // YaHei UI's taller font metrics (≈1.69×), which inflated
        // every row and form section.
        let mut el = div()
            .id(("edit-row-box", ix))
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .ml(px(row.depth as f32 * 20.))
            .px(px(8.))
            .py(px(5.))
            .gap(px(6.))
            .rounded(px(4.))
            .border_1()
            .border_color(if selected || nest_target {
                accent_dim(hue)
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .when(is_drag_source, |el| el.opacity(0.3))
            .when(nest_target, |el| el.bg(accent_bg(hue)))
            .when(selected, |el| el.bg(accent_bg_strong(hue)))
            .when(!selected && !nest_target, |el| {
                el.hover(|el| el.bg(bg_hover()))
            });
        if let Some(g) = gid {
            // .preset-tree__collapse-icon: 16px slot, 14px context
            // (the glyph itself is 1.15em ≈ 16px), muted. Groups show
            // it whether or not they have children.
            let icon_name = if row.collapsed {
                "caret-right"
            } else {
                "caret-down"
            };
            el = el.child(
                div()
                    .id(("edit-caret", ix))
                    .flex_none()
                    .w(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        cx.stop_propagation();
                        if !this.edit_collapsed.remove(&g) {
                            this.edit_collapsed.insert(g);
                        }
                        this.rebuild_edit_rows();
                        cx.notify();
                    }))
                    .child(icon(icon_name, 16., text_muted())),
            );
            if row.is_table {
                // .preset-tree__table-badge: 10px/600, padding 1px 5px,
                // radius 3px, --group-tag on --group-tag-bg, before the
                // group name. Weight is MEDIUM: enlarged crops of both
                // builds show the original's badge glyphs at an
                // effective regular weight while GPUI's SEMIBOLD
                // renders them full bold (see the group name below).
                el = el.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(3.))
                        .bg(group_tag_bg(hue))
                        .text_size(px(10.))
                        .line_height(px(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(group_tag(hue))
                        .child(ui_text::text("group.tableGroup")),
                );
            }
            // .preset-tree__group-name: 11px/600, --text-secondary
            // (letter-spacing 0.3px has no GPUI 0.2.2 equivalent).
            // The colour already matches exactly (pixel-measured
            // 176 = 69% in both builds); the heavier look is the
            // weight: the renderer draws Segoe UI's true 600 face,
            // while Microsoft YaHei UI ships only 400/700, so
            // SEMIBOLD lands on the 700 face (measured stroke
            // coverage ≈3× the original's). MEDIUM has no YaHei
            // face either and falls back to the 400 face — the
            // closest available to Segoe UI Semibold. Revert to
            // SEMIBOLD if the font choice ever changes.
            el = el.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .line_height(px(16.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_secondary())
                    .child(row.name.clone()),
            );
            if row.count > 0 {
                // .preset-tree__group-count: 10px, muted on
                // --bg-tertiary, padding 1px 6px, radius 8px.
                el = el.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(8.))
                        .bg(bg_tertiary())
                        .text_size(px(10.))
                        .line_height(px(15.))
                        .text_color(text_muted())
                        .child(row.count.to_string()),
                );
            }
        } else {
            // .preset-tree__item-icon: 12px context (glyph 1.15em
            // ≈ 14px), inherits the row colour.
            el = el.child(icon("file", 14., text_secondary()));
            // .preset-tree__item-name: 12px, default weight/colour.
            el = el.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(text_primary())
                    .child(row.name.clone()),
            );
        }
        let target = row.target.clone();
        let payload = TreeDrag { target: drag_ref };
        let inner = el
            .on_drag(payload, drag_ghost::<TreeDrag>(row.name.clone(), hue))
            .on_drag_move::<TreeDrag>(cx.listener(
                move |this, ev: &DragMoveEvent<TreeDrag>, _window, cx| {
                    let b = ev.bounds;
                    // gpui 0.2.2 fires on_drag_move on EVERY
                    // registered element during a drag (no hover
                    // test) — claim the hint only when the pointer
                    // is actually inside this row, or the
                    // last-painted claimant overwrites it (see
                    // drag::pointer_inside).
                    if !drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        return;
                    }
                    let zone = drag::zone_of(
                        f32::from(ev.event.position.y) - f32::from(b.origin.y),
                        f32::from(b.size.height),
                        drag_ref.group,
                    );
                    this.tree_drop = Some(TreeDropHint::Row {
                        target: drag_ref,
                        zone,
                    });
                    // The before/after line is the shared overlay
                    // (window coords, from this row's real bounds);
                    // nest is shown on the row itself instead.
                    this.drop_line = match zone {
                        Zone::Before => Some((
                            f32::from(b.origin.x),
                            f32::from(b.origin.y),
                            f32::from(b.size.width),
                        )),
                        Zone::After => Some((
                            f32::from(b.origin.x),
                            f32::from(b.origin.y) + f32::from(b.size.height),
                            f32::from(b.size.width),
                        )),
                        Zone::Nest => None,
                    };
                    cx.notify();
                },
            ))
            .on_drop::<TreeDrag>(cx.listener(move |this, drag: &TreeDrag, window, cx| {
                let hint = this.tree_drop.take();
                this.drop_line = None;
                this.tree_dragging = None;
                if let Some(TreeDropHint::Row { target: t, zone }) = hint {
                    if t == drag_ref {
                        if let Some(data) = this.skin_data.clone() {
                            let outcome = plan_tree_drop(
                                &data,
                                drag.target,
                                TreeTarget::Row { target: t, zone },
                            );
                            this.start_tree_drop(outcome, window, cx);
                        }
                    }
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _ev, window, cx| {
                this.nav_with_guard(PendingNav::Select(target.clone()), window, cx);
            }));
        div()
            .id(usize::MAX - ix) // unique per row, disjoint from skin-row ids
            .flex()
            .w_full()
            .child(inner)
            .into_any_element()
    }

    fn render_edit_sidebar(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let skin_name = self.selected_skin.clone().unwrap_or_default();
        let preset_count = self
            .skin_data
            .as_ref()
            .and_then(|d| d["presets"].as_array().map(|a| a.len()))
            .unwrap_or(0);
        let save_enabled = self.edit_dirty || self.edit_target == EditTarget::New;
        let has_target = !matches!(self.edit_target, EditTarget::None | EditTarget::New);
        // #preset-bottom-actions (preset-list.js buildBottomActions):
        // container padding 8px 16px 12px + border-top. Every button
        // sits in its own slot div with inline `padding:4px 16px`, so
        // the rows' horizontal inset is 16 (container) + 16 (slot) =
        // 32px per side and adjacent buttons are 4+4 = 8px apart.
        // Buttons are .btn--sm (padding 4px 10px, 12px/500, radius
        // --radius-sm 4px): measured total height 24px (36 device px
        // @DPR 1.5), so they are built as fixed-height 24px border
        // boxes — GPUI's default line height (~1.69 for YaHei UI)
        // would inflate a padding-sized button to ~29px. Secondary =
        // --bg-tertiary + border; the save button is .btn--primary =
        // --accent fill, --on-accent text, 600 — .btn:disabled only
        // dims it to 0.4, it does NOT fall back to a grey style.
        let side_btn = |id: &'static str, label: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w_full()
                .h(px(24.))
                .px(px(10.))
                .rounded(px(4.))
                .bg(bg_tertiary())
                .border_1()
                .border_color(border_color())
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_primary())
                .cursor_pointer()
                .hover(|el| el.bg(bg_hover()))
                .child(label)
        };
        let mut save_btn = div()
            .id("btn-save-edit")
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(24.))
            .px(px(10.))
            .rounded(px(4.))
            .bg(accent(hue))
            .border_1()
            .border_color(accent(hue))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(on_accent())
            .cursor_pointer()
            .on_click(cx.listener(|this, _ev, window, cx| {
                this.do_save_edit(window, cx);
            }))
            .child(ui_text::text("group.savePreset"));
        if save_enabled {
            save_btn = save_btn.hover(|el| el.bg(accent_hover(hue)));
        } else {
            save_btn = save_btn.opacity(0.4);
        }
        // .preset-delete-zone (inline styles in buildBottomActions):
        // margin 4px 16px 12px, padding 12px, 2px dashed --danger,
        // radius var(--radius) = 8px, 12px text, opacity 0.5. The
        // margins are realised by the wrapper slot below (px 16,
        // pt 4, pb 12) on top of the container's own padding, so the
        // zone's edges land on the same 32px inset line as the
        // buttons and 8px below the save slot (its 4px bottom
        // padding + this 4px). Always rendered. It accepts tree
        // drags (drop = delete the dragged row, same rules as the
        // button) and also doubles as a click target for deleting
        // the selection (the original's zone is inert to clicks —
        // noted in PREP2.md). While a tree drag hovers it, it
        // lights up like the original's dragover state.
        let zone_hot = self.tree_dragging.is_some()
            && matches!(self.tree_drop, Some(TreeDropHint::DeleteZone));
        let mut delete_zone = div()
            .id("preset-delete-zone")
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .p(px(12.))
            .rounded(px(8.))
            .border_2()
            .border_color(danger())
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(danger())
            .opacity(if zone_hot { 1. } else { 0.5 })
            .when(zone_hot, |el| el.bg(danger_bg()))
            .on_drag_move::<TreeDrag>(cx.listener(
                |this, ev: &DragMoveEvent<TreeDrag>, _window, cx| {
                    // Same pointer-inside guard as the rows (see
                    // drag::pointer_inside): this zone is painted
                    // after the tree, so unguarded it would claim
                    // every tree drag.
                    let b = ev.bounds;
                    if !drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        return;
                    }
                    this.tree_drop = Some(TreeDropHint::DeleteZone);
                    this.drop_line = None;
                    cx.notify();
                },
            ))
            .on_drop::<TreeDrag>(cx.listener(|this, drag: &TreeDrag, window, cx| {
                this.tree_drop = None;
                this.tree_dragging = None;
                let target = drag.target;
                this.drag_delete(target, window, cx);
                cx.notify();
            }))
            .child(ui_text::text("group.deleteZone"));
        if has_target {
            delete_zone = delete_zone
                .cursor_pointer()
                .hover(|el| el.bg(danger_bg()))
                .on_click(cx.listener(|this, _ev, window, cx| this.request_delete(window, cx)));
        }
        // Slot wrapper: the original wraps every button row in a
        // div with inline `padding:4px 16px` — no container gap.
        let slot = |child: gpui::AnyElement| {
            div()
                .flex()
                .w_full()
                .px(px(16.))
                .py(px(4.))
                .child(child)
                .into_any_element()
        };
        let bottom =
            div()
                .flex()
                .flex_col()
                .flex_none()
                .px(px(16.))
                .pt(px(8.))
                .pb(px(12.))
                .border_t_1()
                .border_color(border_color())
                .child(slot(
                    side_btn("btn-new-preset-edit", ui_text::text("group.newPreset"))
                        .on_click(
                            cx.listener(|this, _ev, window, cx| {
                                this.request_new_preset(window, cx)
                            }),
                        )
                        .into_any_element(),
                ))
                .child(slot(
                    side_btn("btn-new-group-edit", ui_text::text("group.newGroup"))
                        .on_click(cx.listener(|this, _ev, window, cx| {
                            this.open_name_prompt(false, window, cx)
                        }))
                        .into_any_element(),
                ))
                .child(slot(
                    side_btn("btn-new-table-edit", ui_text::text("group.newTableGroup"))
                        .on_click(cx.listener(|this, _ev, window, cx| {
                            this.open_name_prompt(true, window, cx)
                        }))
                        .into_any_element(),
                ))
                // The save button is a full-width row of its own,
                // exactly like the original's buildBottomActions —
                // there is no reorder control here (the original
                // reorders by drag only — implemented in drag.rs).
                .child(slot(save_btn.into_any_element()))
                .child(
                    div()
                        .w_full()
                        .px(px(16.))
                        .pt(px(4.))
                        .pb(px(12.))
                        .child(delete_zone),
                );
        div()
            .flex()
            .flex_col()
            .w(px(280.))
            .flex_none()
            .h_full()
            .bg(bg_secondary())
            .border_r_1()
            .border_color(border_color())
            // .sidebar__section--skin-header .sidebar__header: one row,
            // height = --tab-height (39px) so it lines up with the
            // editor tab bar; padding 10px 14px, 11px/600 uppercase
            // muted label (letter-spacing 0.5px has no GPUI 0.2.2
            // equivalent). The skin name sits right-aligned via
            // space-between: .sidebar__skin-name is 13px/500 in
            // --accent, padding 2px 8px, max-width 65% — of the
            // header's 252px content box (280 − 2×14 padding) =
            // 164px, with ellipsis truncation (overflow hidden +
            // nowrap in the CSS; GPUI's truncate() is the same trio,
            // verified in gpui 0.2.2's styled.rs).
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .h(px(39.))
                    .px(px(14.))
                    .border_b_1()
                    .border_color(border_color())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon("folder", 13., text_muted()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_muted())
                                    .child(ui_text::text("sidebar.currentSkin").to_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .max_w(px(164.))
                            .truncate()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .text_size(px(13.))
                            .line_height(px(19.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent(hue))
                            .child(skin_name),
                    ),
            )
            // .sidebar__header for the presets section (same metrics),
            // with the #preset-count pill on the right (same pill as
            // .preset-tree__group-count).
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .px(px(14.))
                    .py(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon("file", 13., text_muted()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_muted())
                                    .child(ui_text::text("sidebar.presets").to_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(8.))
                            .bg(bg_tertiary())
                            .text_size(px(10.))
                            .text_color(text_muted())
                            .child(preset_count.to_string()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .py(px(4.))
                    // Blank-space handling for tree drags. Every
                    // on_drag_move listener runs on every move
                    // during a drag (gpui 0.2.2 does no hover
                    // filtering), so each claimant guards on the
                    // pointer being inside its own bounds (see
                    // drag::pointer_inside). This wrapper is
                    // painted before the rows, so its provisional
                    // root claim is overridden by the row under
                    // the pointer; on blank space it stands. It
                    // also drives the edge auto-scroll (the
                    // original nudges scrollTop from its list-level
                    // dragover: 50px edge zone, proportional speed).
                    .on_drag_move::<TreeDrag>(cx.listener(
                        |this, ev: &DragMoveEvent<TreeDrag>, _window, cx| {
                            let b = ev.bounds;
                            if !drag::pointer_inside(
                                f32::from(b.origin.x),
                                f32::from(b.origin.y),
                                f32::from(b.size.width),
                                f32::from(b.size.height),
                                f32::from(ev.event.position.x),
                                f32::from(ev.event.position.y),
                            ) {
                                return;
                            }
                            this.tree_dragging = Some(ev.drag(cx).target);
                            this.tree_drop = Some(TreeDropHint::Root);
                            this.drop_line = None;
                            let rel_y = f32::from(ev.event.position.y) - f32::from(b.origin.y);
                            let h = f32::from(b.size.height);
                            let edge = 50.;
                            let state = this.edit_scroll.0.borrow();
                            let handle = &state.base_handle;
                            let mut off = handle.offset();
                            let max_y = f32::from(handle.max_offset().height);
                            if rel_y < edge {
                                off.y =
                                    px((f32::from(off.y) + (edge - rel_y).max(2.) * 0.05).min(0.));
                            } else if rel_y > h - edge {
                                off.y = px((f32::from(off.y)
                                    - (rel_y - (h - edge)).max(2.) * 0.05)
                                    .max(-max_y));
                            }
                            handle.set_offset(off);
                            drop(state);
                            cx.notify();
                        },
                    ))
                    .on_drop::<TreeDrag>(cx.listener(|this, drag: &TreeDrag, window, cx| {
                        // Only fires when no row accepted the
                        // drop (a row takes the drag first) —
                        // i.e. blank space: move to root, end.
                        this.tree_drop = None;
                        this.tree_dragging = None;
                        if let Some(data) = this.skin_data.clone() {
                            let outcome = plan_tree_drop(&data, drag.target, TreeTarget::RootBlank);
                            this.start_tree_drop(outcome, window, cx);
                        }
                        cx.notify();
                    }))
                    .child(
                        uniform_list(
                            "edit-tree",
                            self.edit_rows.len(),
                            cx.processor(|this, range: Range<usize>, _window, cx| {
                                range
                                    .map(|ix| this.render_edit_row(ix, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.edit_scroll.clone())
                        .size_full(),
                    ),
            )
            .child(bottom)
            .into_any_element()
    }

    /// Read-only summary lines of one action array (phase 1: the
    /// action tabs show what a preset/group already contains;
    /// editing arrives in later phases).
    fn action_lines(&self, tab: EditTab) -> Vec<String> {
        let Some(loaded) = &self.edit_loaded else {
            return Vec::new();
        };
        let a = &loaded["actions"];
        let arr = |k: &str| a[k].as_array().cloned().unwrap_or_default();
        let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
        match tab {
            EditTab::Ini => arr("skinIni")
                .iter()
                .map(|e| {
                    let mut line =
                        format!("[{}] {} = {}", s(e, "section"), s(e, "key"), s(e, "value"));
                    if let Some(mk) = e["maniaKeys"].as_i64() {
                        line = format!("[Mania {mk}K] {} = {}", s(e, "key"), s(e, "value"));
                    }
                    if e["_delete"].as_bool() == Some(true) {
                        line = format!("{} — {}", line, ui_text::text("ini.tagDelete"));
                    }
                    line
                })
                .collect(),
            EditTab::Files => {
                let mut out: Vec<String> = arr("fileCopies")
                    .iter()
                    .map(|e| {
                        let dst = s(e, "destination");
                        if dst.is_empty() {
                            s(e, "source")
                        } else {
                            format!("{} → {}", s(e, "source"), dst)
                        }
                    })
                    .collect();
                out.extend(
                    arr("fileDeletes")
                        .iter()
                        .map(|e| format!("{} {}", ui_text::text("ini.tagDelete"), s(e, "path"))),
                );
                out
            }
            EditTab::Tint => arr("fileTints")
                .iter()
                .map(|e| {
                    let dst = s(e, "destination");
                    let mode = if e["tintEnabled"].as_bool() == Some(true) {
                        ui_text::text(&format!(
                            "tint.mode_{}",
                            if s(e, "mode").is_empty() {
                                "replace".to_string()
                            } else {
                                s(e, "mode")
                            }
                        ))
                    } else {
                        String::new()
                    };
                    let mut line = s(e, "source");
                    if !dst.is_empty() {
                        line = format!("{} → {}", line, dst);
                    }
                    if !mode.is_empty() {
                        line = format!("{} ({})", line, mode);
                    }
                    line
                })
                .collect(),
            EditTab::Layer => arr("fileLayers")
                .iter()
                .map(|e| {
                    let n = e["layers"].as_array().map_or(0, |a| a.len());
                    format!("{} ← {} layers", s(e, "destination"), n)
                })
                .collect(),
            EditTab::Basic => Vec::new(),
        }
    }

    fn render_edit_main(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let target_none = self.edit_target == EditTarget::None;
        let plain_group = matches!(self.edit_target, EditTarget::Group(_)) && !self.edit_is_table;
        let tabs: [(EditTab, &'static str, &'static str); 5] = [
            (EditTab::Basic, "basic", "preset.tabBasic"),
            (EditTab::Ini, "ini", "preset.tabIni"),
            (EditTab::Files, "files", "preset.tabFiles"),
            (EditTab::Tint, "tint", "preset.tabTint"),
            (EditTab::Layer, "layer", "preset.tabLayer"),
        ];
        // .tabs: padding 0 16px on --bg-secondary, bottom border.
        // .tab: height --tab-height (39px), padding 0 18px, 13px,
        // --text-muted; hover --text-secondary; .tab--active is
        // --accent text over a 2px --accent indicator that sits on
        // the bar's bottom border (each tab carries a transparent 2px
        // bottom border here; the active one paints it accent —
        // visually the .tabs__indicator without its slide animation).
        // .tabs--empty (nothing selected): every tab at opacity 0.4,
        // muted, indicator hidden, no clicks. .tabs--disabled (plain
        // group): non-basic tabs dimmed the same way.
        let mut tabs_el = div()
            .flex()
            .flex_none()
            .px(px(16.))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_color());
        for (tab_ix, (tab, _name, key)) in tabs.iter().enumerate() {
            let tab = *tab;
            let enabled = !target_none && (tab == EditTab::Basic || !plain_group);
            let active = self.edit_tab == tab;
            let mut t = div()
                .id(("etab", tab_ix))
                .flex()
                .items_center()
                .h(px(39.))
                .px(px(18.))
                .text_size(px(13.))
                .whitespace_nowrap()
                .child(ui_text::text(*key));
            if target_none {
                t = t.text_color(text_muted()).opacity(0.4);
            } else if active {
                t = t
                    .text_color(accent(hue))
                    .border_b_2()
                    .border_color(accent(hue));
            } else {
                t = t
                    .text_color(text_muted())
                    .border_b_2()
                    .border_color(gpui::transparent_black())
                    .hover(|el| el.text_color(text_secondary()));
            }
            if enabled {
                t = t
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _ev, window, cx| {
                        // Commit pending row/stage text before
                        // leaving the tab (same flush discipline
                        // as save); then the original's
                        // selectFirstIfNone for the two new tabs.
                        this.flush_inputs(window, cx);
                        this.edit_tab = tab;
                        match tab {
                            EditTab::Tint => {
                                if this.tint_anchor.is_none() {
                                    let n = this.tint_entries().len();
                                    if n > 0 {
                                        this.tint_sel = HashSet::from([0]);
                                        this.tint_anchor = Some(0);
                                        this.tint_stage_for = None;
                                    }
                                }
                                this.schedule_tint_preview(cx);
                            }
                            EditTab::Layer => {
                                if this.layer_current().is_none()
                                    && this.layer_sel.is_empty()
                                    && !this.layer_stacks().is_empty()
                                {
                                    this.layer_sel = HashSet::from([0]);
                                    this.layer_anchor = Some(0);
                                }
                                this.schedule_layer_preview(cx);
                            }
                            _ => {}
                        }
                        cx.notify();
                    }));
            } else if !target_none && !active {
                t = t.opacity(0.4);
            }
            tabs_el = tabs_el.child(t);
        }

        let content: gpui::AnyElement = match self.edit_tab {
            EditTab::Basic if !target_none => {
                let is_group = matches!(self.edit_target, EditTarget::Group(_));
                let id_tag = match self.edit_target {
                    EditTarget::Preset(id) | EditTarget::Group(id) => format!("[#{id}]"),
                    _ => String::new(),
                };
                // .form-label: 13px / 500 / --text-secondary; the
                // name, desc and activation labels carry an inline
                // font-weight:600 in preset-editor.js. The [#id] tag
                // is a separate span: 11px / 400 / --text-muted.
                // Labels in this tab: .form-label's baseline is
                // 13px/500/--text-secondary, but preset-editor.js
                // renders the name, description and activation
                // labels with an inline font-weight:600 (:430, :434,
                // :735), so SEMIBOLD stands — and pixel measurement
                // confirms these (mostly CJK) labels already render
                // at the original's coverage under it, unlike the
                // Latin tree text. Line heights are the inherited
                // 1.5 made explicit (see the tree-row comment:
                // YaHei UI's font metrics otherwise give ≈22px
                // for this text, which is where the form's
                // vertical drift came from). The [#id] tag is a
                // plain 11px/400 muted tail span.
                let field_label = |text: String, tag: String| {
                    let mut row = div().flex().items_baseline().gap(px(4.)).child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(19.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_secondary())
                            .child(text),
                    );
                    if !tag.is_empty() {
                        row = row.child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(16.5))
                                .text_color(text_muted())
                                .child(tag),
                        );
                    }
                    row
                };
                // .form-input is a 28px border-box (1px border +
                // 4px×2 padding + an 18px line box at the inherited
                // 14px font). The bordered wrapper is the height
                // authority: gpui-component's Input root insists on
                // its own Size height (Medium → 32px) over a user
                // `.h()` (measured: the use-mode search box is still
                // 46px total, not 32), so the input is centred in a
                // fixed 28px box and its invisible overflow (it has
                // no bg/border with appearance off) is harmless.
                let name_box = div()
                    .w_full()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .rounded(px(4.))
                    .child(
                        Input::new(&self.edit_name)
                            .appearance(false)
                            .text_size(px(14.))
                            .h(px(18.))
                            .px(px(0.)),
                    );
                // textarea.form-input: min-height 80px border-box,
                // padding 4px 10px, resize: vertical (no GPUI
                // analogue — the box is fixed at the default 80px).
                let desc_box = div()
                    .w_full()
                    .h(px(80.))
                    .flex()
                    .px(px(10.))
                    .py(px(4.))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .rounded(px(4.))
                    .child(
                        Input::new(&self.edit_desc)
                            .appearance(false)
                            .text_size(px(14.))
                            .h(px(70.))
                            .px(px(0.)),
                    );
                // .form-group: column, gap 6px, margin-bottom 16px —
                // the form's own 16px column gap plays the margin.
                // (The activation slot is the one exception below:
                // the preview slot has no bottom margin, so its
                // margin-top:14px stands alone there.)
                let mut form = div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .w_full()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label(
                                ui_text::text(if is_group {
                                    "group.nameLabel"
                                } else {
                                    "preset.nameLabel"
                                }),
                                id_tag.clone(),
                            ))
                            .child(name_box),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label(
                                ui_text::text(if is_group {
                                    "group.descLabel"
                                } else {
                                    "preset.descLabel"
                                }),
                                String::new(),
                            ))
                            .child(desc_box),
                    );
                // ── Preview slot (preview-upload.js) ────────────
                // Heading block: a wrapper div with margin-bottom
                // 8px around the h3 (13px / 600 / --text-secondary,
                // margin-bottom 2px) — so the content starts 10px
                // under the heading text: the h3's 2px here, the
                // wrapper's 8px as the content's top margin.
                let pv_path = self.edit_preview_path.read(cx).value().to_string();
                let (pv_kind, pv_frames, pv_fps) = self.edit_preview_meta();
                let mut pv_section = div().flex().flex_col().child(
                    div()
                        .mb(px(2.))
                        .text_size(px(13.))
                        .line_height(px(19.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_secondary())
                        .child(ui_text::text("preview.heading")),
                );
                if pv_path.is_empty() {
                    // .upload-zone with the renderer's inline
                    // padding:12px (the class's 36px is overridden):
                    // 2px dashed border (GPUI has no dashed style —
                    // solid 2px stands in, as in the previous
                    // round), icon--md (32px), 4px gap, 12px
                    // --text-secondary text; hover paints
                    // --accent-dim border over --accent-bg.
                    pv_section = pv_section.child(
                        div()
                            .id("upload-zone")
                            .w_full()
                            .mt(px(8.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.))
                            .py(px(12.))
                            .border_2()
                            .border_color(border_color())
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|el| el.border_color(accent_dim(hue)).bg(accent_bg(hue)))
                            .child(icon("image", 32., text_muted()))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(18.))
                                    .text_color(text_secondary())
                                    .child(ui_text::text("preview.pick")),
                            )
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.pick_preview_files(window, cx)
                            })),
                    );
                } else {
                    // Has-preview state: a centred block — image
                    // (max-height 160), missing note, path line,
                    // fps line for sequences, then the sm buttons.
                    let is_seq = pv_kind == "sequence";
                    let mut block = div().flex().flex_col().items_center().w_full().mt(px(8.));
                    if let Some(thumb) = &self.edit_thumb {
                        block = block.child(
                            div().w_full().h(px(160.)).mt(px(4.)).child(
                                img(thumb.clone())
                                    .object_fit(ObjectFit::Contain)
                                    .size_full(),
                            ),
                        );
                    } else if self.edit_thumb_missing {
                        block = block.child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(danger())
                                .child(ui_text::text("preview.previewMissing")),
                        );
                    }
                    block = block.child(
                        div()
                            .my(px(4.))
                            .text_size(px(11.))
                            .line_height(px(16.5))
                            .text_color(text_muted())
                            .child(if is_seq {
                                format!("{} frames", pv_frames.len())
                            } else {
                                pv_path.clone()
                            }),
                    );
                    if is_seq {
                        block = block.child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(16.5))
                                .text_color(text_muted())
                                .child(format!("{} {}", ui_text::text("preview.fpsLabel"), pv_fps)),
                        );
                    }
                    // .btn--sm: padding 4px 10px, 12px. Secondary =
                    // --bg-tertiary fill + --border; danger =
                    // transparent, --danger text + border.
                    let sm_btn = |id: &'static str, label: String, danger_btn: bool| {
                        let mut b = div()
                            .id(id)
                            .flex()
                            .items_center()
                            .justify_center()
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .border_1()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer();
                        if danger_btn {
                            b = b
                                .border_color(danger())
                                .text_color(danger())
                                .hover(|el| el.bg(danger_bg()));
                        } else {
                            b = b
                                .bg(bg_tertiary())
                                .border_color(border_color())
                                .text_color(text_primary())
                                .hover(|el| el.bg(bg_hover()));
                        }
                        b.child(label)
                    };
                    let mut btn_row = div().flex().gap(px(8.)).mt(px(8.)).child(
                        sm_btn("btn-change-preview", ui_text::text("preview.change"), false)
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.pick_preview_files(window, cx)
                            })),
                    );
                    if is_seq {
                        let fps_frames = pv_frames.clone();
                        btn_row = btn_row.child(
                            sm_btn("btn-edit-fps", ui_text::text("preview.editFps"), false)
                                .on_click(cx.listener(move |this, _ev, window, cx| {
                                    this.open_fps_prompt(fps_frames.clone(), window, cx)
                                })),
                        );
                    }
                    btn_row = btn_row.child(
                        sm_btn("btn-remove-preview", ui_text::text("preview.remove"), true)
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.set_edit_preview_meta(None, "image", &[], 12, window, cx)
                            })),
                    );
                    block = block.child(btn_row);
                    pv_section = pv_section.child(block);
                }
                form = form.child(pv_section);
                // ── Activation slot (preset-editor.js) ─────────
                // Only for options inside an outermost table
                // group. .form-group with margin-top:14px; hint 11px muted with
                // margin-bottom 6px (12px total with the group
                // gap); the list sits 8px below the delete zone
                // (14px with the gap). Drop editing is phase 4 —
                // the zones render only this round.
                let edit_groups = self
                    .skin_data
                    .as_ref()
                    .map(|d| core_groups(d))
                    .unwrap_or_default();
                if let Some((src_gid, src_key)) =
                    find_option_context(&self.edit_target, &edit_groups)
                {
                    let preset_names: std::collections::HashMap<i64, String> = self
                        .skin_data
                        .as_ref()
                        .and_then(|d| d["presets"].as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|p| {
                                    p["id"].as_i64().map(|id| {
                                        (id, p["meta"]["name"].as_str().unwrap_or("").to_string())
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let targets: Vec<ActivationTarget> = self
                        .table_activations
                        .get(&src_gid)
                        .and_then(|b| b.get(&src_key.key_string()))
                        .cloned()
                        .unwrap_or_default();
                    let mut slot = div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        // margin-top:14px, minus the form's 16px
                        // gap: 16 + (−2) = the original's 14px
                        // between preview content and this label.
                        .mt(px(-2.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(19.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_secondary())
                                .child(ui_text::text("preset.activation.title")),
                        )
                        .child(
                            div()
                                .mb(px(6.))
                                .text_size(px(11.))
                                .line_height(px(16.5))
                                .text_color(text_muted())
                                .child(ui_text::text("preset.activation.hint")),
                        )
                        // .act-drop: padding 10px, 12px text at the
                        // 1.5 line height, 2px border → 42px tall.
                        .child(
                            div()
                                .w_full()
                                .py(px(10.))
                                .border_2()
                                .border_color(border_color())
                                .rounded(px(4.))
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(text_muted())
                                .text_align(gpui::TextAlign::Center)
                                .child(ui_text::text("preset.activation.dropHere")),
                        )
                        // .act-delete-zone reuses .act-drop's box,
                        // danger-toned at opacity 0.5.
                        .child(
                            div()
                                .w_full()
                                .py(px(10.))
                                .border_2()
                                .border_color(danger())
                                .rounded(px(4.))
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(danger())
                                .text_align(gpui::TextAlign::Center)
                                .opacity(0.5)
                                .child(ui_text::text("preset.activation.deleteZone")),
                        );
                    let mut list = div().flex().flex_col().mt(px(8.));
                    if targets.is_empty() {
                        list = list.child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(16.5))
                                .text_color(text_muted())
                                .child(ui_text::text("preset.activation.empty")),
                        );
                    } else {
                        for t in &targets {
                            let is_disable = t.effect == ActivationEffect::Disable;
                            // .act-target: padding 6px 8px, margin
                            // 4px 0, radius 4px, 1px --border,
                            // background = overlay-soft at 60%
                            // (white ≈3%), 12px; the tag is 10px,
                            // padding 1px 5px, radius 2px.
                            let mut tag = div()
                                .flex_none()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(2.))
                                .text_size(px(10.))
                                .line_height(px(15.));
                            if is_disable {
                                tag = tag
                                    .bg(hsla(0., 80., 65., 0.18))
                                    .text_color(danger())
                                    .child(ui_text::text("preset.activation.disableTag"));
                            } else {
                                tag = tag
                                    .bg(accent_bg_strong(hue))
                                    .text_color(accent(hue))
                                    .child(ui_text::text("preset.activation.selectTag"));
                            }
                            list = list.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(8.))
                                    .py(px(6.))
                                    .my(px(4.))
                                    .rounded(px(4.))
                                    .bg(gpui::hsla(0., 0., 1., 0.03))
                                    .border_1()
                                    .border_color(border_color())
                                    .text_size(px(12.))
                                    .line_height(px(18.))
                                    .text_color(text_primary())
                                    .child(div().flex_1().min_w_0().truncate().child(
                                        activation_path_label(
                                            src_gid,
                                            t,
                                            &edit_groups,
                                            &preset_names,
                                        ),
                                    ))
                                    .child(tag),
                            );
                        }
                    }
                    slot = slot.child(list);
                    form = form.child(slot);
                }
                if is_group && self.edit_is_table {
                    form = form.child(
                        div()
                            .text_size(px(12.))
                            .text_color(text_muted())
                            .child(ui_text::text("group.tableGroup")),
                    );
                }
                form.into_any_element()
            }
            EditTab::Basic => {
                // .editor-empty__hint: 12px, line-height 1.6 (19.2px),
                // --text-muted, white-space: pre-line (the string's
                // own newlines; a blank line is one full line-height).
                // Bullet lines are laid out as a marker slot + text so
                // wrapped continuations hang under the text start.
                let mut col = div().flex().flex_col().w_full();
                for line in ui_text::text("editor.emptyHint").split('\n') {
                    if line.is_empty() {
                        col = col.child(div().h(px(19.2)));
                    } else if let Some(rest) = line.strip_prefix("▸ ") {
                        col = col.child(
                            div()
                                .flex()
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(12.))
                                        .text_size(px(12.))
                                        .line_height(px(19.2))
                                        .text_color(text_muted())
                                        .child("▸"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.))
                                        .line_height(px(19.2))
                                        .text_color(text_muted())
                                        .child(rest.to_string()),
                                ),
                        );
                    } else {
                        col = col.child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(19.2))
                                .text_color(text_muted())
                                .child(line.to_string()),
                        );
                    }
                }
                col.into_any_element()
            }
            EditTab::Ini => self.render_ini_tab(cx),
            EditTab::Files => self.render_files_tab(cx),
            EditTab::Tint if !target_none && !plain_group => self.render_tint_tab(cx),
            EditTab::Layer if !target_none && !plain_group => self.render_layer_tab(cx),
            tab => {
                // Tint / layer tabs stay read-only this phase
                // (phase 3 owns them).
                let lines = self.action_lines(tab);
                if lines.is_empty() {
                    let key = match tab {
                        EditTab::Tint => "tint.empty",
                        EditTab::Layer => "layer.empty",
                        _ => "preset.none",
                    };
                    div()
                        .text_size(px(12.))
                        .text_color(text_muted())
                        .child(ui_text::text(key))
                        .into_any_element()
                } else {
                    let mut col = div().flex().flex_col().gap(px(2.)).max_w(px(720.));
                    for line in lines {
                        col = col.child(
                            div()
                                .truncate()
                                .px(px(8.))
                                .py(px(5.))
                                .rounded(px(3.))
                                .text_size(px(12.))
                                .text_color(text_secondary())
                                .hover(|el| el.bg(bg_hover()))
                                .child(line),
                        );
                    }
                    col.into_any_element()
                }
            }
        };

        // .tab-content: padding 20px. The empty state looks centred
        // in the CSS at first glance — .editor-empty declares
        // `display:flex; align-items:center; justify-content:center`
        // — but that rule sits EARLIER in components.css than
        // `.tab-content--active { display:block }`, and at equal
        // specificity the later rule wins, so the effective layout
        // is a plain block: the hint starts at the top, .tab-content's
        // 20px padding outside the hint's own 24px/36px padding
        // (glyphs land 44px below the content top, 56px from its
        // left edge — confirmed by measuring the original's
        // screenshot: ≈48.7px / 58px including glyph bearings).
        let content_wrap = if target_none {
            div()
                .id("edit-content")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(20.))
                .child(div().w_full().px(px(36.)).py(px(24.)).child(content))
        } else if matches!(
            self.edit_tab,
            EditTab::Ini | EditTab::Files | EditTab::Tint | EditTab::Layer
        ) && !target_none
        {
            // The INI / file tabs run their own sticky header +
            // scrolling grid (the original's .tab-content.active is
            // a flex column whose grid scrolls internally), so the
            // outer area hands them the full height unscrolled.
            div()
                .id("edit-content")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .p(px(20.))
                .child(content)
        } else {
            div()
                .id("edit-content")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(20.))
                .child(content)
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(tabs_el)
            .child(content_wrap)
            .into_any_element()
    }

    /// Tint tab (tint-editor.js): a split view — the operation
    /// table on the left (file / destination / exact, sequence
    /// groups like the file table), the CPU preview + the two
    /// stage panels on the right.
    fn render_tint_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let entries = self.tint_entries();
        let plan = op_edit::tint_row_plan(&entries);
        let rows_members: Vec<Vec<usize>> = plan
            .iter()
            .map(|r| match r {
                op_edit::FileRow::Single(i) => vec![*i],
                op_edit::FileRow::Group { indices, .. } => indices.clone(),
            })
            .collect();

        // ── Left: table ────────────────────────────────────────
        let mut header = div()
            .flex()
            .flex_col()
            .flex_none()
            .pb(px(10.))
            .border_b_1()
            .border_color(border_color())
            .child(op_heading(
                ui_text::text("tint.heading"),
                ui_text::text("tint.desc"),
            ));
        header = header.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mb(px(8.))
                .child(
                    op_sm_btn("tint-add", ui_text::text("tint.addImage"), hue, true, false)
                        .on_click(cx.listener(|this, _ev, _window, cx| this.add_tint_images(cx))),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(text_muted())
                        .child(ui_text::text("edit.hintAddSelect")),
                ),
        );
        header = header.child(
            op_delete_zone(
                "tint-delete-zone",
                !self.tint_sel.is_empty(),
                ui_text::text("tint.deleteZone"),
                cx,
                |this, window, cx| {
                    let payload: Vec<usize> = this.tint_sel.iter().copied().collect();
                    this.delete_tint_payload(payload, window, cx);
                },
            )
            .on_drop::<TintDrag>(cx.listener(|this, drag: &TintDrag, window, cx| {
                this.tint_drop = None;
                this.drop_line = None;
                let payload = drag.members.clone();
                this.delete_tint_payload(payload, window, cx);
                cx.notify();
            })),
        );

        let mut grid = div().flex().flex_col().w_full().text_size(px(13.));
        if !entries.is_empty() {
            grid = grid.child(op_head_row(vec![
                (ui_text::text("tint.colFile"), None, true),
                (ui_text::text("tint.colDest"), None, true),
                (ui_text::text("file.colExact"), Some(120.), false),
            ]));
        } else {
            grid = grid.child(
                div()
                    .py(px(20.))
                    .text_size(px(13.))
                    .text_color(text_muted())
                    .text_center()
                    .child(ui_text::text("tint.empty")),
            );
        }
        for row in &plan {
            match row {
                op_edit::FileRow::Single(ix) => {
                    let ix = *ix;
                    grid = grid.child(self.render_tint_row(
                        ix,
                        vec![ix],
                        &rows_members,
                        None,
                        true,
                        cx,
                    ));
                }
                op_edit::FileRow::Group { indices, key } => {
                    let expanded = self.tint_expanded.contains(key);
                    grid = grid.child(self.render_tint_row(
                        indices[0],
                        indices.clone(),
                        &rows_members,
                        Some(key.clone()),
                        true,
                        cx,
                    ));
                    if expanded {
                        for &ix in indices {
                            grid = grid.child(self.render_tint_row(
                                ix,
                                vec![ix],
                                &rows_members,
                                None,
                                false,
                                cx,
                            ));
                        }
                    }
                }
            }
        }
        let body = div()
            .id("tint-grid-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.tint_scroll)
            .mt(px(6.))
            .on_drag_move::<TintDrag>(cx.listener(
                |this, ev: &DragMoveEvent<TintDrag>, window, cx| {
                    let members = ev.drag(cx).members.clone();
                    let focused_ix = this
                        .tint_inputs
                        .iter()
                        .position(|e| e.read(cx).focus_handle(cx).is_focused(window));
                    if let Some(fx) = focused_ix {
                        if members.contains(&fx) {
                            cx.stop_active_drag(window);
                            this.tint_drop = None;
                            this.drop_line = None;
                            cx.notify();
                            return;
                        }
                    }
                    let b = ev.bounds;
                    if drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        let rel_y = f32::from(ev.event.position.y) - f32::from(b.origin.y);
                        let h = f32::from(b.size.height);
                        let mut off = this.tint_scroll.offset();
                        let max_y = f32::from(this.tint_scroll.max_offset().height);
                        if rel_y < 60. {
                            off.y = px((f32::from(off.y) + 10.).min(0.));
                            this.tint_scroll.set_offset(off);
                        } else if rel_y > h - 60. {
                            off.y = px((f32::from(off.y) - 10.).max(-max_y));
                            this.tint_scroll.set_offset(off);
                        }
                    }
                },
            ))
            .child(grid);
        let left = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(body);

        // ── Right: preview + stages ────────────────────────────
        let mut preview_box = div()
            .flex_1()
            .min_h_0()
            .mb(px(8.))
            .rounded(px(4.))
            .bg(hsl(0., 0., 0.07))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden();
        if let Some(img_arc) = &self.tint_preview {
            preview_box = preview_box.child(
                img(img_arc.clone())
                    .w_full()
                    .h_full()
                    .object_fit(gpui::ObjectFit::Contain),
            );
        } else if self.tint_preview_missing {
            preview_box = preview_box.child(
                div()
                    .text_size(px(12.))
                    .text_color(text_muted())
                    .child(ui_text::text("edit.previewMissing")),
            );
        }
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(preview_box)
            .child(self.render_tint_stages(cx));

        div()
            .flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .child(left)
            .child(div().flex_none().w(px(4.)).mx(px(20.)))
            .child(right)
            .into_any_element()
    }

    /// One tint grid row (see `render_ini_row` for the shared
    /// conventions). A click flushes first — the stage panel is
    /// about to re-anchor, and its pending text belongs to the
    /// row being left.
    fn render_tint_row(
        &mut self,
        ix: usize,
        members: Vec<usize>,
        rows_members: &[Vec<usize>],
        group_key: Option<String>,
        draggable: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let hue = self.accent_hue;
        let entries = self.tint_entries();
        let e = entries.get(ix).cloned().unwrap_or(Value::Null);
        let is_group = group_key.is_some();
        let selected = members.iter().all(|m| self.tint_sel.contains(m)) && !members.is_empty();
        let source = e["source"].as_str().unwrap_or("").to_string();
        if let Some(first) = members.first() {
            if let Some(f0) = entries.get(*first) {
                let f0 = f0["source"].as_str().unwrap_or("").to_string();
                self.ensure_file_thumb(&f0, cx);
            }
        }

        // File cell: group tag (expansion) on headers, thumbnail
        // (click = re-source), name (+ member count on headers).
        let mut file_cell = div()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.));
        if let Some(gkey) = &group_key {
            let gkey = gkey.clone();
            file_cell = file_cell.child(
                div()
                    .id(("tint-group-tag", ix))
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        if !this.tint_expanded.remove(&gkey) {
                            this.tint_expanded.insert(gkey.clone());
                        }
                        cx.notify();
                    }))
                    .child(op_tag(ui_text::text("ini.tagGroup"), OpTagKind::Group, hue)),
            );
        }
        let thumb_img = self.file_thumbs.get(&source).cloned().flatten();
        let mut thumb = div()
            .id(("tint-thumb", ix))
            .flex_none()
            .w(px(28.))
            .h(px(28.))
            .rounded(px(3.))
            .border_1()
            .border_color(border_color())
            .bg(bg_secondary())
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.pick_tint_source(ix, is_group, cx);
            }));
        thumb = if let Some(arc_img) = thumb_img {
            thumb.child(
                img(arc_img)
                    .w(px(28.))
                    .h(px(28.))
                    .object_fit(gpui::ObjectFit::Cover),
            )
        } else {
            thumb.child(icon("file", 14., text_muted()))
        };
        file_cell = file_cell.child(thumb);
        let (name_label, count_suffix) = if is_group {
            let first = entries.get(members[0]).cloned().unwrap_or(Value::Null);
            let last = entries
                .get(*members.last().unwrap_or(&ix))
                .cloned()
                .unwrap_or(Value::Null);
            (
                seq_group_label(
                    first["source"].as_str().unwrap_or(""),
                    last["source"].as_str().unwrap_or(""),
                ),
                format!(" ({})", members.len()),
            )
        } else {
            (op_edit::path_basename(&source), String::new())
        };
        file_cell = file_cell.child(
            div()
                .flex()
                .items_baseline()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_color(if selected {
                            accent(hue)
                        } else {
                            text_primary()
                        })
                        .child(name_label.clone()),
                )
                .when(!count_suffix.is_empty(), |d| {
                    d.child(div().text_color(text_muted()).child(count_suffix))
                }),
        );
        // Destination cell: the head member's box on headers.
        let dest_cell = div()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(8.))
            .when_some(self.tint_inputs.get(ix).cloned(), |d, input| {
                d.child(op_input_box(&input, false))
            });

        // Exact cell: only `@2x` sources can be exact (the stored
        // value survives while the toggle is disabled, as in the
        // original). Headers bind the head member (phase-2 rule).
        let can_exact = op_edit::has_2x(&source);
        let exact_on = e["exact"].as_bool().unwrap_or(false);
        let mut exact_cell = div()
            .w(px(120.))
            .flex_none()
            .px(px(6.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id(("tint-exact", ix))
                    .flex_none()
                    .when(can_exact, |d| d.cursor_pointer())
                    .when(!can_exact, |d| d.opacity(0.4))
                    .on_click(cx.listener(move |this, _ev, window, cx| {
                        if !can_exact {
                            return;
                        }
                        this.flush_inputs(window, cx);
                        let mut entries = this.tint_entries();
                        if let Some(o) = entries.get_mut(ix).and_then(|e| e.as_object_mut()) {
                            let cur = o.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
                            o.insert("exact".into(), serde_json::json!(!cur));
                        }
                        this.set_tint_entries(entries);
                        this.schedule_tint_preview(cx);
                        cx.notify();
                    }))
                    .child(op_toggle_visual(exact_on && can_exact, hue, !can_exact)),
            );
        if is_group {
            exact_cell = exact_cell.child(
                op_sm_btn(
                    "tint-group-fill",
                    ui_text::text("file.fillAll"),
                    hue,
                    false,
                    false,
                )
                .on_click(
                    cx.listener(move |this, _ev, window, cx| this.fill_tint_group(ix, window, cx)),
                ),
            );
        }

        let members_click = members.clone();
        let rows_owned: Vec<Vec<usize>> = rows_members.to_vec();
        let payload = TintDrag {
            members: if selected && self.tint_sel.len() > members.len() {
                let mut v: Vec<usize> = self.tint_sel.iter().copied().collect();
                v.sort_unstable();
                v
            } else {
                members.clone()
            },
            label: name_label.clone(),
        };
        let anchor = members.first().copied().unwrap_or(ix);
        let members_len = members.len();
        let row_el = div()
            .id(("tint-row", ix))
            .flex()
            .w_full()
            .border_b_1()
            .border_color(border_light())
            .cursor_pointer()
            .when(selected, |el| el.bg(accent_bg(hue)))
            .hover(move |el| {
                el.bg(if selected {
                    accent_bg_hover(hue)
                } else {
                    bg_hover()
                })
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.flush_inputs(window, cx);
                let m = ev.modifiers();
                op_select_click(
                    &mut this.tint_sel,
                    &mut this.tint_anchor,
                    &rows_owned,
                    &members_click,
                    m.control,
                    m.shift,
                );
                this.schedule_tint_preview(cx);
                cx.notify();
            }))
            .child(file_cell)
            .child(dest_cell)
            .child(exact_cell);
        if !draggable {
            return row_el;
        }
        row_el
            .on_drag(
                payload.clone(),
                drag_ghost::<TintDrag>(payload.label.clone(), hue),
            )
            .on_drag_move::<TintDrag>(cx.listener(
                move |this, ev: &DragMoveEvent<TintDrag>, _window, cx| {
                    let b = ev.bounds;
                    if !drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        return;
                    }
                    let before = f32::from(ev.event.position.y) - f32::from(b.origin.y)
                        < f32::from(b.size.height) / 2.;
                    this.tint_drop = Some((anchor, before));
                    this.drop_line = Some((
                        f32::from(b.origin.x),
                        if before {
                            f32::from(b.origin.y)
                        } else {
                            f32::from(b.origin.y) + f32::from(b.size.height)
                        },
                        f32::from(b.size.width),
                    ));
                    cx.notify();
                },
            ))
            .on_drop::<TintDrag>(cx.listener(move |this, drag: &TintDrag, window, cx| {
                let hint = this.tint_drop.take();
                this.drop_line = None;
                if let Some((a, before)) = hint {
                    if a == anchor {
                        if let Some(to) =
                            plan_op_reorder(&drag.members, anchor, members_len, before)
                        {
                            let payload = drag.members.clone();
                            this.reorder_tint(payload, to, window, cx);
                        }
                    }
                }
                cx.notify();
            }))
    }

    /// The two stage panels under the tint preview. Stage bodies
    /// dim and disable while their stage is off (the parameters
    /// stay in memory and return when re-enabled — only the
    /// header click toggles, per the original).
    fn render_tint_stages(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let entries = self.tint_entries();
        let Some(anchor) = self.tint_anchor.filter(|a| *a < entries.len()) else {
            return div()
                .text_size(px(12.))
                .text_color(text_muted())
                .child(ui_text::text("tint.noSelection"))
                .into_any_element();
        };
        let e = &entries[anchor];
        let eff = self.effective_tint_entry(e);
        let tint_on = e["tintEnabled"].as_bool().unwrap_or(false);
        let crop_on = e["cropEnabled"].as_bool().unwrap_or(false);
        let mode = eff["mode"].as_str().unwrap_or("replace").to_string();
        let var_mode = e["varMode"].as_bool() == Some(true);
        let var_name = osc_core::preset_manager::parse_var_ref(e["color"].as_str().unwrap_or(""))
            .map(|(_, n)| n.to_string());
        let (cr, cg, cb, ca) =
            op_edit::parse_color(eff["color"].as_str().unwrap_or("")).unwrap_or((0, 0, 0, 255));
        let stage_inputs = self.tint_stage.clone();

        let stage_header = |id: &'static str, label: String, on: bool, key: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .px(px(10.))
                .py(px(6.))
                .bg(bg_secondary())
                .border_b_2()
                .border_color(if on {
                    accent(hue)
                } else {
                    gpui::transparent_black()
                })
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { accent(hue) } else { text_primary() })
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _ev, window, cx| {
                    this.flush_inputs(window, cx);
                    let cur = this
                        .tint_entries()
                        .get(this.tint_anchor.unwrap_or(0))
                        .and_then(|e| e[key].as_bool())
                        .unwrap_or(false);
                    this.patch_tint_targets(cx, move |o| {
                        o.insert(key.into(), serde_json::json!(!cur));
                    });
                }))
        };
        let num_field = |label: String, input: Option<Entity<InputState>>, disabled: bool| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(text_secondary())
                        .child(label),
                )
                .child(
                    div()
                        .w(px(84.))
                        .flex_none()
                        .when_some(input, |d, input| d.child(op_input_box(&input, disabled))),
                )
        };

        // ── Tint stage body ──
        let mut tint_body = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(8.))
            .when(!tint_on, |d| d.opacity(0.4));
        // Swatch + colour text + variable binding button.
        tint_body = tint_body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .id("tint-swatch")
                        .flex_none()
                        .w(px(24.))
                        .h(px(24.))
                        .rounded(px(4.))
                        .border_1()
                        // The open-picker state ring (`.cp-trigger
                        // --open` in the original): accent border.
                        .border_color(
                            if matches!(
                                self.color_pop.as_ref().map(|p| p.target),
                                Some(color_pop::ColorTarget::TintStage)
                            ) {
                                accent(hue)
                            } else {
                                border_color()
                            },
                        )
                        .bg(gpui::rgba(
                            ((cr as u32) << 24)
                                | ((cg as u32) << 16)
                                | ((cb as u32) << 8)
                                | ca as u32,
                        ))
                        .when(tint_on, |d| {
                            d.cursor_pointer()
                                .on_click(cx.listener(|this, _ev, window, cx| {
                                    this.open_tint_color_pop(window, cx)
                                }))
                        }),
                )
                .when_some(
                    stage_inputs.as_ref().map(|s| s.color.clone()),
                    |d, input| {
                        d.child(
                            div()
                                .w(px(150.))
                                .flex_none()
                                .child(op_input_box(&input, !tint_on)),
                        )
                    },
                )
                .child(
                    div()
                        .id("tint-var-btn")
                        .flex_none()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(border_color())
                        .bg(if var_mode {
                            accent_bg(hue)
                        } else {
                            bg_primary()
                        })
                        .text_size(px(12.))
                        .text_color(if var_mode {
                            accent(hue)
                        } else {
                            text_secondary()
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _ev, _window, cx| {
                            this.tint_var_open = !this.tint_var_open;
                            if this.tint_var_open {
                                this.tint_mode_open = false;
                            }
                            cx.notify();
                        }))
                        .child(match &var_name {
                            Some(n) => format!("var:tint:{n}"),
                            None => ui_text::text("edit.varMode"),
                        }),
                ),
        );
        // Mode box (disabled in var mode — the variable owns the
        // mode, as in the original).
        let mode_label = ui_text::text(&format!("tint.mode_{}", mode.replace('-', "_")));
        tint_body = tint_body.child(
            div()
                .id("tint-mode-box")
                .flex_none()
                .min_w(px(110.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .px(px(10.))
                .bg(bg_primary())
                .border_1()
                .border_color(border_color())
                .rounded(px(4.))
                .when(!tint_on || var_mode, |d| d.opacity(0.4))
                .when(tint_on && !var_mode, |d| {
                    d.cursor_pointer()
                        .on_click(cx.listener(|this, _ev, _window, cx| {
                            this.tint_mode_open = !this.tint_mode_open;
                            if this.tint_mode_open {
                                this.tint_var_open = false;
                            }
                            cx.notify();
                        }))
                })
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(text_primary())
                        .child(mode_label),
                )
                .child(icon("caret-down", 12., text_muted())),
        );
        // Hue-shift offsets.
        if mode == "hue-shift" {
            for (i, key) in ["tint.hueShift", "tint.satShift", "tint.lightShift"]
                .into_iter()
                .enumerate()
            {
                tint_body = tint_body.child(num_field(
                    ui_text::text(key),
                    stage_inputs.as_ref().and_then(|s| s.hues.get(i).cloned()),
                    !tint_on,
                ));
            }
        }
        let mut tint_stage = div()
            .flex()
            .flex_col()
            .flex_none()
            .mb(px(6.))
            .border_1()
            .border_color(border_color())
            .rounded(px(4.))
            .child(stage_header(
                "tint-stage-head",
                ui_text::text("tint.stageTint"),
                tint_on,
                "tintEnabled",
            ))
            .child(tint_body);
        if self.tint_mode_open && tint_on && !var_mode {
            let mut list = div()
                .flex()
                .flex_col()
                .mx(px(10.))
                .mb(px(8.))
                .bg(bg_secondary())
                .border_1()
                .border_color(border_color())
                .rounded(px(4.));
            let mut opt_ix = 0usize;
            for (gi, group) in op_edit::TINT_MODE_GROUPS.iter().enumerate() {
                if gi > 0 {
                    list = list.child(div().h(px(1.)).mx(px(8.)).bg(border_color()));
                }
                for m in *group {
                    let m = *m;
                    let is_cur = m == mode;
                    opt_ix += 1;
                    list = list.child(
                        div()
                            .id(("tint-mode-opt", opt_ix))
                            // components.css `.dd-menu__item.is-selected
                            // { color: var(--accent); font-weight: 600 }`.
                            .when(is_cur, |el| {
                                el.text_color(accent(hue)).font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!is_cur, |el| el.text_color(text_primary()))
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(13.))
                            .cursor_pointer()
                            .hover(|el| el.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _ev, window, cx| {
                                this.flush_inputs(window, cx);
                                this.tint_mode_open = false;
                                this.patch_tint_targets(cx, move |o| {
                                    o.insert("mode".into(), serde_json::json!(m));
                                });
                            }))
                            .child(ui_text::text(&format!("tint.mode_{}", m.replace('-', "_")))),
                    );
                }
            }
            tint_stage = tint_stage.child(list);
        }
        if self.tint_var_open && tint_on {
            let mut list = div()
                .flex()
                .flex_col()
                .mx(px(10.))
                .mb(px(8.))
                .bg(bg_secondary())
                .border_1()
                .border_color(border_color())
                .rounded(px(4.));
            list = list.child(
                div()
                    .id("tint-var-none")
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .text_color(text_primary())
                    .cursor_pointer()
                    .hover(|el| el.bg(bg_hover()))
                    .on_click(cx.listener(|this, _ev, window, cx| {
                        this.bind_tint_var(None, window, cx);
                    }))
                    .child(ui_text::text("tint.varLiteral")),
            );
            for var in self.edit_tint_vars.iter().filter(|v| v.kind == "tint") {
                let name = var.name.clone();
                // components.css `.cvm__row--selected { background:
                // var(--accent-bg-strong) }` (kept on hover too).
                let is_cur_var = var_name.as_deref() == Some(var.name.as_str());
                let label = format!(
                    "{} ({})",
                    var.name,
                    ui_text::text(&format!(
                        "tint.mode_{}",
                        var.mode.as_deref().unwrap_or("replace").replace('-', "_")
                    ))
                );
                list = list.child(
                    div()
                        .id(("tint-var-opt", var.id as usize))
                        .when(is_cur_var, |el| {
                            el.bg(accent_bg_strong(hue)).text_color(accent(hue))
                        })
                        .when(!is_cur_var, |el| el.text_color(text_primary()))
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(13.))
                        .cursor_pointer()
                        .hover(move |el| {
                            el.bg(if is_cur_var {
                                accent_bg_strong(hue)
                            } else {
                                bg_hover()
                            })
                        })
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            this.bind_tint_var(Some(name.clone()), window, cx);
                        }))
                        .child(label),
                );
            }
            tint_stage = tint_stage.child(list);
        }

        // ── Crop stage body ──
        let tile = e["cropTile"].as_bool().unwrap_or(false);
        let tile_dir = e["cropTileDir"].as_str().unwrap_or("down").to_string();
        let mut crop_body = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(8.))
            .when(!crop_on, |d| d.opacity(0.4));
        for (i, key) in ["edit.cropA", "edit.cropD", "edit.cropB", "edit.cropC"]
            .into_iter()
            .enumerate()
        {
            // nums order: cropA, cropB, cropC, cropD, darkenD,
            // darkenOpacity — map the field order A, D, B, C like
            // the original's stage layout.
            let num_ix = [0usize, 3, 1, 2][i];
            crop_body = crop_body.child(num_field(
                ui_text::text(key),
                stage_inputs
                    .as_ref()
                    .and_then(|s| s.nums.get(num_ix).cloned()),
                !crop_on,
            ));
        }
        crop_body = crop_body
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(text_secondary())
                            .child(ui_text::text("edit.cropTile")),
                    )
                    .child(
                        div()
                            .id("tint-tile-toggle")
                            .flex_none()
                            .when(crop_on, |d| {
                                d.cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, window, cx| {
                                        this.flush_inputs(window, cx);
                                        let cur = this
                                            .tint_entries()
                                            .get(this.tint_anchor.unwrap_or(0))
                                            .and_then(|e| e["cropTile"].as_bool())
                                            .unwrap_or(false);
                                        this.patch_tint_targets(cx, move |o| {
                                            o.insert("cropTile".into(), serde_json::json!(!cur));
                                        });
                                    }))
                            })
                            .child(op_toggle_visual(tile, hue, !crop_on)),
                    )
                    .child(
                        div()
                            .id("tint-tile-dir")
                            .flex_none()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(border_color())
                            .bg(bg_primary())
                            .text_size(px(12.))
                            .text_color(text_secondary())
                            .when(crop_on && tile, |d| {
                                d.cursor_pointer()
                                    .on_click(cx.listener(|this, _ev, window, cx| {
                                        this.flush_inputs(window, cx);
                                        let cur = this
                                            .tint_entries()
                                            .get(this.tint_anchor.unwrap_or(0))
                                            .and_then(|e| {
                                                e["cropTileDir"].as_str().map(str::to_string)
                                            })
                                            .unwrap_or_else(|| "down".to_string());
                                        let next = if cur == "down" { "up" } else { "down" };
                                        this.patch_tint_targets(cx, move |o| {
                                            o.insert("cropTileDir".into(), serde_json::json!(next));
                                        });
                                    }))
                            })
                            .when(!tile, |d| d.opacity(0.4))
                            .child(ui_text::text(if tile_dir == "up" {
                                "edit.tileUpHint"
                            } else {
                                "edit.tileDownHint"
                            })),
                    ),
            )
            .child(div().flex_none().w(px(1.)).h(px(20.)).bg(border_color()))
            .child(num_field(
                ui_text::text("edit.darkenD"),
                stage_inputs.as_ref().and_then(|s| s.nums.get(4).cloned()),
                !crop_on,
            ))
            .child(num_field(
                ui_text::text("edit.darkenOpacity"),
                stage_inputs.as_ref().and_then(|s| s.nums.get(5).cloned()),
                !crop_on,
            ));
        let crop_stage = div()
            .flex()
            .flex_col()
            .flex_none()
            .border_1()
            .border_color(border_color())
            .rounded(px(4.))
            .child(stage_header(
                "crop-stage-head",
                ui_text::text("edit.stagePercy"),
                crop_on,
                "cropEnabled",
            ))
            .child(crop_body);

        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(
                div()
                    .mb(px(6.))
                    .text_size(px(11.))
                    .text_color(text_muted())
                    .child(ui_text::text("edit.hintApply")),
            )
            .child(tint_stage)
            .child(crop_stage)
            .into_any_element()
    }

    /// Layer tab (layer-editor.js): the stack table on the left;
    /// on the right, the composite preview over the selected
    /// stack's detail panel (layer sub-list in row or tint view).
    fn render_layer_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let stacks = self.layer_stacks();

        // ── Left: stack table ──────────────────────────────────
        let mut header = div()
            .flex()
            .flex_col()
            .flex_none()
            .pb(px(10.))
            .border_b_1()
            .border_color(border_color())
            .child(op_heading(
                ui_text::text("layer.heading"),
                ui_text::text("layer.desc"),
            ));
        header = header.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mb(px(8.))
                .child(
                    op_sm_btn(
                        "layer-add",
                        ui_text::text("layer.addStack"),
                        hue,
                        true,
                        false,
                    )
                    .on_click(
                        cx.listener(|this, _ev, window, cx| this.add_layer_stack(window, cx)),
                    ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(text_muted())
                        .child(ui_text::text("edit.hintAddSelect")),
                ),
        );
        header = header.child(
            op_delete_zone(
                "layer-delete-zone",
                !self.layer_sel.is_empty(),
                ui_text::text("layer.deleteZone"),
                cx,
                |this, window, cx| {
                    let payload: Vec<usize> = this.layer_sel.iter().copied().collect();
                    this.delete_layer_payload(payload, window, cx);
                },
            )
            .on_drop::<LayerDrag>(cx.listener(|this, drag: &LayerDrag, window, cx| {
                this.layer_drop = None;
                this.drop_line = None;
                let payload = drag.members.clone();
                this.delete_layer_payload(payload, window, cx);
                cx.notify();
            })),
        );

        let mut grid = div().flex().flex_col().w_full().text_size(px(13.));
        if !stacks.is_empty() {
            grid = grid.child(op_head_row(vec![
                (ui_text::text("layer.colComposite"), None, true),
                (ui_text::text("tint.colDest"), None, true),
                (ui_text::text("layer.colCanvas"), Some(80.), false),
            ]));
        } else {
            grid = grid.child(
                div()
                    .py(px(20.))
                    .text_size(px(13.))
                    .text_color(text_muted())
                    .text_center()
                    .child(ui_text::text("layer.empty")),
            );
        }
        for ix in 0..stacks.len() {
            grid = grid.child(self.render_layer_row(ix, cx));
        }
        let body = div()
            .id("layer-grid-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.layer_scroll)
            .mt(px(6.))
            .on_drag_move::<LayerDrag>(cx.listener(
                |this, ev: &DragMoveEvent<LayerDrag>, window, cx| {
                    let members = ev.drag(cx).members.clone();
                    let focused_ix = this
                        .layer_inputs
                        .iter()
                        .position(|e| e.read(cx).focus_handle(cx).is_focused(window));
                    if let Some(fx) = focused_ix {
                        if members.contains(&fx) {
                            cx.stop_active_drag(window);
                            this.layer_drop = None;
                            this.drop_line = None;
                            cx.notify();
                            return;
                        }
                    }
                    let b = ev.bounds;
                    if drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        let rel_y = f32::from(ev.event.position.y) - f32::from(b.origin.y);
                        let h = f32::from(b.size.height);
                        let mut off = this.layer_scroll.offset();
                        let max_y = f32::from(this.layer_scroll.max_offset().height);
                        if rel_y < 60. {
                            off.y = px((f32::from(off.y) + 10.).min(0.));
                            this.layer_scroll.set_offset(off);
                        } else if rel_y > h - 60. {
                            off.y = px((f32::from(off.y) - 10.).max(-max_y));
                            this.layer_scroll.set_offset(off);
                        }
                    }
                },
            ))
            .child(grid);
        let left = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(body);

        // ── Right: preview + detail ────────────────────────────
        let multi = self.layer_sel.len() > 1;
        let cur = self.layer_current();
        let cur_layers = cur
            .and_then(|i| stacks.get(i))
            .and_then(|s| s["layers"].as_array().cloned())
            .unwrap_or_default();
        let mut preview_box = div()
            .flex_1()
            .min_h_0()
            .mb(px(8.))
            .rounded(px(4.))
            .bg(hsl(0., 0., 0.07))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden();
        if multi {
            preview_box = preview_box.child(
                div()
                    .text_size(px(12.))
                    .text_color(text_muted())
                    .child(ui_text::text("layer.multiSelectHint")),
            );
        } else if cur.is_some() && cur_layers.is_empty() {
            preview_box = preview_box.child(
                div()
                    .text_size(px(12.))
                    .text_color(text_muted())
                    .child(ui_text::text("layer.noLayers")),
            );
        } else if let Some(img_arc) = &self.layer_preview {
            preview_box = preview_box.child(
                img(img_arc.clone())
                    .w_full()
                    .h_full()
                    .object_fit(gpui::ObjectFit::Contain),
            );
        } else if self.layer_preview_missing {
            preview_box = preview_box.child(
                div()
                    .text_size(px(12.))
                    .text_color(text_muted())
                    .child(ui_text::text("edit.previewMissing")),
            );
        }
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(preview_box)
            .child(self.render_layer_detail(cx));

        div()
            .flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .child(left)
            .child(div().flex_none().w(px(4.)).mx(px(20.)))
            .child(right)
            .into_any_element()
    }

    /// One stack row: composite cell (lowest layer's thumbnail +
    /// its name + layer count), destination box, canvas-mode
    /// toggle (on = `max`, off = `bottom`).
    fn render_layer_row(&mut self, ix: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let hue = self.accent_hue;
        let stacks = self.layer_stacks();
        let stack = stacks.get(ix).cloned().unwrap_or(Value::Null);
        let layers = stack["layers"].as_array().cloned().unwrap_or_default();
        let selected = self.layer_sel.contains(&ix);
        let bottom_src = layers
            .last()
            .and_then(|l| l["source"].as_str())
            .unwrap_or("")
            .to_string();
        if !bottom_src.is_empty() {
            self.ensure_file_thumb(&bottom_src, cx);
        }
        let thumb_img = self.file_thumbs.get(&bottom_src).cloned().flatten();
        let name_label = if layers.is_empty() {
            "-".to_string()
        } else {
            op_edit::path_basename(&bottom_src)
        };
        let count_suffix = if layers.is_empty() {
            String::new()
        } else {
            format!(" ({})", layers.len())
        };

        let mut comp_cell = div()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.));
        let mut thumb = div()
            .flex_none()
            .w(px(28.))
            .h(px(28.))
            .rounded(px(3.))
            .border_1()
            .border_color(border_color())
            .bg(bg_secondary())
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden();
        thumb = if let Some(arc_img) = thumb_img {
            thumb.child(
                img(arc_img)
                    .w(px(28.))
                    .h(px(28.))
                    .object_fit(gpui::ObjectFit::Cover),
            )
        } else {
            thumb.child(icon("file", 14., text_muted()))
        };
        comp_cell = comp_cell.child(thumb).child(
            div()
                .flex()
                .items_baseline()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_color(if selected {
                            accent(hue)
                        } else {
                            text_primary()
                        })
                        .child(name_label.clone()),
                )
                .when(!count_suffix.is_empty(), |d| {
                    d.child(div().text_color(text_muted()).child(count_suffix))
                }),
        );

        let dest_cell = div()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(8.))
            .when_some(self.layer_inputs.get(ix).cloned(), |d, input| {
                d.child(op_input_box(&input, false))
            });

        let is_max = stack["canvasMode"].as_str() == Some("max");
        let canvas_cell = div()
            .w(px(80.))
            .flex_none()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .justify_center()
            .child(
                div()
                    .id(("layer-canvas", ix))
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _ev, window, cx| {
                        this.flush_inputs(window, cx);
                        let mut stacks = this.layer_stacks();
                        if let Some(o) = stacks.get_mut(ix).and_then(|s| s.as_object_mut()) {
                            let cur = o
                                .get("canvasMode")
                                .and_then(|v| v.as_str())
                                .unwrap_or("bottom")
                                .to_string();
                            o.insert(
                                "canvasMode".into(),
                                serde_json::json!(if cur == "max" { "bottom" } else { "max" }),
                            );
                        }
                        this.set_layer_stacks(stacks);
                        this.schedule_layer_preview(cx);
                        cx.notify();
                    }))
                    .child(op_toggle_visual(is_max, hue, false)),
            );

        let rows_owned: Vec<Vec<usize>> = (0..stacks.len()).map(|i| vec![i]).collect();
        let payload = LayerDrag {
            members: if selected && self.layer_sel.len() > 1 {
                let mut v: Vec<usize> = self.layer_sel.iter().copied().collect();
                v.sort_unstable();
                v
            } else {
                vec![ix]
            },
            label: name_label,
        };
        div()
            .id(("layer-row", ix))
            .flex()
            .w_full()
            .border_b_1()
            .border_color(border_light())
            .cursor_pointer()
            .when(selected, |el| el.bg(accent_bg(hue)))
            .hover(move |el| {
                el.bg(if selected {
                    accent_bg_hover(hue)
                } else {
                    bg_hover()
                })
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.flush_inputs(window, cx);
                let m = ev.modifiers();
                let was_current = this.layer_current();
                op_select_click(
                    &mut this.layer_sel,
                    &mut this.layer_anchor,
                    &rows_owned,
                    &[ix],
                    m.control,
                    m.shift,
                );
                if this.layer_current() != was_current {
                    // Switching stacks resets the sub-list
                    // (the original resets its tint view too).
                    this.layer_inner_sel.clear();
                    this.layer_inner_anchor = None;
                    this.layer_tint_view = false;
                    this.layer_var_for = None;
                }
                this.schedule_layer_preview(cx);
                cx.notify();
            }))
            .child(comp_cell)
            .child(dest_cell)
            .child(canvas_cell)
            .on_drag(
                payload.clone(),
                drag_ghost::<LayerDrag>(payload.label.clone(), hue),
            )
            .on_drag_move::<LayerDrag>(cx.listener(
                move |this, ev: &DragMoveEvent<LayerDrag>, _window, cx| {
                    let b = ev.bounds;
                    if !drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        return;
                    }
                    let before = f32::from(ev.event.position.y) - f32::from(b.origin.y)
                        < f32::from(b.size.height) / 2.;
                    this.layer_drop = Some((ix, before));
                    this.drop_line = Some((
                        f32::from(b.origin.x),
                        if before {
                            f32::from(b.origin.y)
                        } else {
                            f32::from(b.origin.y) + f32::from(b.size.height)
                        },
                        f32::from(b.size.width),
                    ));
                    cx.notify();
                },
            ))
            .on_drop::<LayerDrag>(cx.listener(move |this, drag: &LayerDrag, window, cx| {
                let hint = this.layer_drop.take();
                this.drop_line = None;
                if let Some((a, before)) = hint {
                    if a == ix {
                        if let Some(to) = plan_op_reorder(&drag.members, ix, 1, before) {
                            let payload = drag.members.clone();
                            this.reorder_layer(payload, to, window, cx);
                        }
                    }
                }
                cx.notify();
            }))
    }

    /// The detail panel for the current stack: add-layer /
    /// view-toggle toolbar, the inner delete zone, and the
    /// layer sub-list (max-height 300px, internally scrolling —
    /// the original's `.op-grid-scroll--sub`).
    fn render_layer_detail(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        if self.layer_sel.len() > 1 {
            return div()
                .flex_none()
                .text_size(px(12.))
                .text_color(text_muted())
                .child(ui_text::text("layer.multiSelectHint"))
                .into_any_element();
        }
        let Some(cur) = self.layer_current() else {
            return div()
                .flex_none()
                .text_size(px(12.))
                .text_color(text_muted())
                .child(ui_text::text("layer.noSelection"))
                .into_any_element();
        };
        let stacks = self.layer_stacks();
        let layers = stacks
            .get(cur)
            .and_then(|s| s["layers"].as_array().cloned())
            .unwrap_or_default();
        let tint_view = self.layer_tint_view;

        let mut col = div().flex().flex_col().flex_none();
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mb(px(8.))
                .child(
                    op_sm_btn(
                        "layer-add-row",
                        ui_text::text("layer.addLayer"),
                        hue,
                        true,
                        false,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| this.add_layers_to_stack(cx))),
                )
                .child(
                    op_sm_btn(
                        "layer-view-toggle",
                        ui_text::text(if tint_view {
                            "layer.rowView"
                        } else {
                            "layer.tintView"
                        }),
                        hue,
                        false,
                        false,
                    )
                    .on_click(cx.listener(|this, _ev, _window, cx| {
                        this.layer_tint_view = !this.layer_tint_view;
                        cx.notify();
                    })),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(text_muted())
                        .child(ui_text::text("layer.deleteHint")),
                ),
        );
        col = col.child(
            op_delete_zone(
                "layer-inner-delete-zone",
                !self.layer_inner_sel.is_empty(),
                ui_text::text("layer.layerDeleteZone"),
                cx,
                move |this, _window, cx| {
                    let payload: Vec<usize> = this.layer_inner_sel.iter().copied().collect();
                    this.delete_layer_inner_payload(cur, payload, cx);
                },
            )
            .on_drop::<LayerRowDrag>(cx.listener(
                move |this, drag: &LayerRowDrag, _window, cx| {
                    this.layer_inner_drop = None;
                    this.drop_line = None;
                    let payload = drag.members.clone();
                    this.delete_layer_inner_payload(cur, payload, cx);
                    cx.notify();
                },
            )),
        );

        let mut grid = div().flex().flex_col().w_full().text_size(px(13.));
        if !layers.is_empty() {
            grid = grid.child(op_head_row(if tint_view {
                vec![
                    (ui_text::text("layer.colFile"), None, true),
                    (ui_text::text("layer.colTint"), None, true),
                ]
            } else {
                vec![
                    (ui_text::text("layer.colFile"), None, true),
                    (ui_text::text("layer.colBlend"), None, true),
                    (ui_text::text("file.colExact"), Some(120.), false),
                ]
            }));
        } else {
            grid = grid.child(
                div()
                    .py(px(16.))
                    .text_size(px(13.))
                    .text_color(text_muted())
                    .text_center()
                    .child(ui_text::text("layer.noLayers")),
            );
        }
        for li in 0..layers.len() {
            grid = grid.child(self.render_layer_sublayer(cur, li, cx));
        }
        let scroll = div()
            .id("layer-inner-scroll")
            .flex_none()
            .max_h(px(300.))
            .overflow_y_scroll()
            .track_scroll(&self.layer_inner_scroll)
            .mt(px(6.))
            .on_drag_move::<LayerRowDrag>(cx.listener(
                move |this, ev: &DragMoveEvent<LayerRowDrag>, window, cx| {
                    let members = ev.drag(cx).members.clone();
                    let focused_ix = this
                        .layer_tint_inputs
                        .iter()
                        .position(|e| e.read(cx).focus_handle(cx).is_focused(window));
                    if let Some(fx) = focused_ix {
                        if members.contains(&fx) {
                            cx.stop_active_drag(window);
                            this.layer_inner_drop = None;
                            this.drop_line = None;
                            cx.notify();
                            return;
                        }
                    }
                    let b = ev.bounds;
                    if drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        let rel_y = f32::from(ev.event.position.y) - f32::from(b.origin.y);
                        let h = f32::from(b.size.height);
                        let mut off = this.layer_inner_scroll.offset();
                        let max_y = f32::from(this.layer_inner_scroll.max_offset().height);
                        if rel_y < 60. {
                            off.y = px((f32::from(off.y) + 10.).min(0.));
                            this.layer_inner_scroll.set_offset(off);
                        } else if rel_y > h - 60. {
                            off.y = px((f32::from(off.y) - 10.).max(-max_y));
                            this.layer_inner_scroll.set_offset(off);
                        }
                    }
                },
            ))
            .child(grid);
        col = col.child(scroll);

        // Var-binding list for the layer row that asked for it.
        if let Some(var_row) = self.layer_var_for {
            if var_row < layers.len() {
                let mut list = div()
                    .flex()
                    .flex_col()
                    .mt(px(8.))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(border_color())
                    .rounded(px(4.));
                list = list.child(
                    div()
                        .id("layer-var-none")
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(13.))
                        .text_color(text_primary())
                        .cursor_pointer()
                        .hover(|el| el.bg(bg_hover()))
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            this.bind_layer_var(cur, var_row, None, window, cx);
                        }))
                        .child(ui_text::text("tint.varLiteral")),
                );
                let cur_var_name = layers
                    .get(var_row)
                    .and_then(|l| {
                        osc_core::preset_manager::parse_var_ref(l["color"].as_str().unwrap_or(""))
                    })
                    .map(|(_, n)| n.to_string());
                for var in self.edit_tint_vars.iter().filter(|v| v.kind == "tint") {
                    let name = var.name.clone();
                    // `.cvm__row--selected` (accent-bg-strong), as in
                    // the tint page's var list.
                    let is_cur_var = cur_var_name.as_deref() == Some(var.name.as_str());
                    list = list.child(
                        div()
                            .id(("layer-var-opt", var.id as usize))
                            .when(is_cur_var, |el| {
                                el.bg(accent_bg_strong(hue)).text_color(accent(hue))
                            })
                            .when(!is_cur_var, |el| el.text_color(text_primary()))
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(13.))
                            .cursor_pointer()
                            .hover(move |el| {
                                el.bg(if is_cur_var {
                                    accent_bg_strong(hue)
                                } else {
                                    bg_hover()
                                })
                            })
                            .on_click(cx.listener(move |this, _ev, window, cx| {
                                this.bind_layer_var(cur, var_row, Some(name.clone()), window, cx);
                            }))
                            .child(var.name.clone()),
                    );
                }
                col = col.child(list);
            }
        }
        col.into_any_element()
    }

    /// One layer row inside the current stack. Row view: file /
    /// blend (☰ props button + click-cycle mode box) / exact.
    /// Tint view: file / tint (enable toggle, swatch, colour
    /// box, click-cycle mode). A tint-enabled layer carries the
    /// original's 2px accent left bar.
    fn render_layer_sublayer(
        &mut self,
        stack_ix: usize,
        layer_ix: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let hue = self.accent_hue;
        let stacks = self.layer_stacks();
        let layer = stacks
            .get(stack_ix)
            .and_then(|s| s["layers"].as_array())
            .and_then(|ls| ls.get(layer_ix))
            .cloned()
            .unwrap_or(Value::Null);
        let selected = self.layer_inner_sel.contains(&layer_ix);
        let source = layer["source"].as_str().unwrap_or("").to_string();
        self.ensure_file_thumb(&source, cx);
        let thumb_img = self.file_thumbs.get(&source).cloned().flatten();
        let tint_view = self.layer_tint_view;
        let tint_on = layer["tintEnabled"].as_bool().unwrap_or(false);

        // File cell.
        let mut thumb = div()
            .id(("layer-thumb", layer_ix))
            .flex_none()
            .w(px(28.))
            .h(px(28.))
            .rounded(px(3.))
            .border_1()
            .border_color(border_color())
            .bg(bg_secondary())
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.pick_layer_source(stack_ix, layer_ix, cx);
            }));
        thumb = if let Some(arc_img) = thumb_img {
            thumb.child(
                img(arc_img)
                    .w(px(28.))
                    .h(px(28.))
                    .object_fit(gpui::ObjectFit::Cover),
            )
        } else {
            thumb.child(icon("file", 14., text_muted()))
        };
        let file_cell = div()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(thumb)
            .child(
                div()
                    .truncate()
                    .text_color(if selected {
                        accent(hue)
                    } else {
                        text_primary()
                    })
                    .child(op_edit::path_basename(&source)),
            );

        let mut row = div()
            .id(("layer-sub-row", layer_ix))
            .flex()
            .w_full()
            .border_b_1()
            .border_color(border_light())
            .cursor_pointer()
            .when(selected, |el| el.bg(accent_bg(hue)))
            .hover(move |el| {
                el.bg(if selected {
                    accent_bg_hover(hue)
                } else {
                    bg_hover()
                })
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.flush_inputs(window, cx);
                let m = ev.modifiers();
                let rows: Vec<Vec<usize>> = (0..this
                    .layer_stacks()
                    .get(stack_ix)
                    .and_then(|s| s["layers"].as_array().map(|a| a.len()))
                    .unwrap_or(0))
                    .map(|i| vec![i])
                    .collect();
                op_select_click(
                    &mut this.layer_inner_sel,
                    &mut this.layer_inner_anchor,
                    &rows,
                    &[layer_ix],
                    m.control,
                    m.shift,
                );
                cx.notify();
            }))
            .child(file_cell);
        if tint_on {
            row = row.border_l_2().border_color(accent(hue));
        }

        if tint_view {
            // Tint cell: enable toggle, swatch (click opens the
            // colour popover; var-mode rows open the var-binding
            // list instead), colour box, click-cycle mode.
            let eff = self.effective_tint_entry(&layer);
            let (cr, cg, cb, ca) =
                op_edit::parse_color(eff["color"].as_str().unwrap_or("")).unwrap_or((0, 0, 0, 255));
            let lmode = eff["mode"].as_str().unwrap_or("replace").to_string();
            let mut tint_cell = div()
                .flex_1()
                .min_w(px(120.))
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(8.));
            tint_cell = tint_cell
                .child(
                    div()
                        .id(("layer-tint-toggle", layer_ix))
                        .flex_none()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            this.flush_inputs(window, cx);
                            let cur = this
                                .layer_stacks()
                                .get(stack_ix)
                                .and_then(|s| s["layers"].as_array())
                                .and_then(|ls| ls.get(layer_ix))
                                .and_then(|l| l["tintEnabled"].as_bool())
                                .unwrap_or(false);
                            this.patch_layer(stack_ix, layer_ix, cx, move |o| {
                                o.insert("tintEnabled".into(), serde_json::json!(!cur));
                            });
                        }))
                        .child(op_toggle_visual(tint_on, hue, false)),
                )
                .child(
                    div()
                        .id(("layer-swatch", layer_ix))
                        .flex_none()
                        .w(px(24.))
                        .h(px(24.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(border_color())
                        .bg(gpui::rgba(
                            ((cr as u32) << 24)
                                | ((cg as u32) << 16)
                                | ((cb as u32) << 8)
                                | ca as u32,
                        ))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            this.open_layer_color_pop(layer_ix, window, cx)
                        })),
                );
            if let Some(input) = self.layer_tint_inputs.get(layer_ix).cloned() {
                tint_cell = tint_cell.child(
                    div()
                        .w(px(130.))
                        .flex_none()
                        .child(op_input_box(&input, !tint_on)),
                );
            }
            tint_cell = tint_cell.child(
                div()
                    .id(("layer-tint-mode", layer_ix))
                    .flex_none()
                    .min_w(px(100.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .rounded(px(4.))
                    .when(!tint_on, |d| d.opacity(0.4))
                    .when(tint_on, |d| {
                        d.cursor_pointer().on_click(cx.listener(
                            move |this, ev: &ClickEvent, window, cx| {
                                this.flush_inputs(window, cx);
                                let cur = this
                                    .layer_stacks()
                                    .get(stack_ix)
                                    .and_then(|s| s["layers"].as_array())
                                    .and_then(|ls| ls.get(layer_ix))
                                    .and_then(|l| l["mode"].as_str().map(str::to_string))
                                    .unwrap_or_else(|| "replace".to_string());
                                let modes = op_edit::TINT_MODES_FLAT;
                                let pos = modes.iter().position(|m| *m == cur).unwrap_or(0);
                                let next = if ev.modifiers().shift {
                                    modes[(pos + modes.len() - 1) % modes.len()]
                                } else {
                                    modes[(pos + 1) % modes.len()]
                                };
                                this.patch_layer(stack_ix, layer_ix, cx, move |o| {
                                    o.insert("mode".into(), serde_json::json!(next));
                                });
                            },
                        ))
                    })
                    .child(div().text_size(px(13.)).text_color(text_primary()).child(
                        ui_text::text(&format!("tint.mode_{}", lmode.replace('-', "_"))),
                    )),
            );
            row = row.child(tint_cell);
        } else {
            // Blend cell: props button + click-cycle mode box.
            let blend = layer["blendMode"].as_str().unwrap_or("normal").to_string();
            let blend_cell = div()
                .flex_1()
                .min_w(px(120.))
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id(("layer-props-btn", layer_ix))
                        .flex_none()
                        .w(px(28.))
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(border_color())
                        .bg(bg_primary())
                        .text_size(px(14.))
                        .text_color(text_secondary())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            this.open_layer_props(stack_ix, layer_ix, window, cx);
                        }))
                        .child("☰"),
                )
                .child(
                    div()
                        .id(("layer-blend", layer_ix))
                        .flex_1()
                        .min_w_0()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .px(px(10.))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(border_color())
                        .rounded(px(4.))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            this.flush_inputs(window, cx);
                            let cur = this
                                .layer_stacks()
                                .get(stack_ix)
                                .and_then(|s| s["layers"].as_array())
                                .and_then(|ls| ls.get(layer_ix))
                                .and_then(|l| l["blendMode"].as_str().map(str::to_string))
                                .unwrap_or_else(|| "normal".to_string());
                            let modes = op_edit::LAYER_BLEND_MODES;
                            let pos = modes.iter().position(|m| *m == cur).unwrap_or(0);
                            let next = if ev.modifiers().shift {
                                modes[(pos + modes.len() - 1) % modes.len()]
                            } else {
                                modes[(pos + 1) % modes.len()]
                            };
                            this.patch_layer(stack_ix, layer_ix, cx, move |o| {
                                o.insert("blendMode".into(), serde_json::json!(next));
                            });
                        }))
                        .child(div().text_size(px(13.)).text_color(text_primary()).child(
                            ui_text::text(&format!("layer.mode_{}", blend.replace('-', "_"))),
                        )),
                );
            // Exact cell.
            let can_exact = op_edit::has_2x(&source);
            let exact_on = layer["exact"].as_bool().unwrap_or(false);
            let exact_cell = div()
                .w(px(120.))
                .flex_none()
                .px(px(12.))
                .py(px(8.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id(("layer-exact", layer_ix))
                        .flex_none()
                        .when(can_exact, |d| d.cursor_pointer())
                        .when(!can_exact, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            if !can_exact {
                                return;
                            }
                            this.flush_inputs(window, cx);
                            let cur = this
                                .layer_stacks()
                                .get(stack_ix)
                                .and_then(|s| s["layers"].as_array())
                                .and_then(|ls| ls.get(layer_ix))
                                .and_then(|l| l["exact"].as_bool())
                                .unwrap_or(false);
                            this.patch_layer(stack_ix, layer_ix, cx, move |o| {
                                o.insert("exact".into(), serde_json::json!(!cur));
                            });
                        }))
                        .child(op_toggle_visual(exact_on && can_exact, hue, !can_exact)),
                );
            row = row.child(blend_cell).child(exact_cell);
        }

        let payload = LayerRowDrag {
            members: if selected && self.layer_inner_sel.len() > 1 {
                let mut v: Vec<usize> = self.layer_inner_sel.iter().copied().collect();
                v.sort_unstable();
                v
            } else {
                vec![layer_ix]
            },
            label: op_edit::path_basename(&source),
        };
        row.on_drag(
            payload.clone(),
            drag_ghost::<LayerRowDrag>(payload.label.clone(), hue),
        )
        .on_drag_move::<LayerRowDrag>(cx.listener(
            move |this, ev: &DragMoveEvent<LayerRowDrag>, _window, cx| {
                let b = ev.bounds;
                if !drag::pointer_inside(
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                    f32::from(ev.event.position.x),
                    f32::from(ev.event.position.y),
                ) {
                    return;
                }
                let before = f32::from(ev.event.position.y) - f32::from(b.origin.y)
                    < f32::from(b.size.height) / 2.;
                this.layer_inner_drop = Some((layer_ix, before));
                this.drop_line = Some((
                    f32::from(b.origin.x),
                    if before {
                        f32::from(b.origin.y)
                    } else {
                        f32::from(b.origin.y) + f32::from(b.size.height)
                    },
                    f32::from(b.size.width),
                ));
                cx.notify();
            },
        ))
        .on_drop::<LayerRowDrag>(cx.listener(
            move |this, drag: &LayerRowDrag, _window, cx| {
                let hint = this.layer_inner_drop.take();
                this.drop_line = None;
                if let Some((a, before)) = hint {
                    if a == layer_ix {
                        if let Some(to) = plan_op_reorder(&drag.members, layer_ix, 1, before) {
                            let payload = drag.members.clone();
                            this.reorder_layer_inner(stack_ix, payload, to, cx);
                        }
                    }
                }
                cx.notify();
            },
        ))
    }

    /// INI tab (ini-editor.js): sticky header (heading + add bar +
    /// delete zone) over the scrolling operation grid.
    fn render_ini_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let entries = self.ini_entries();
        let plan = op_edit::ini_row_plan(&entries);
        let rows_members: Vec<Vec<usize>> = plan
            .iter()
            .map(|r| match r {
                op_edit::IniRow::Single(i) => vec![*i],
                op_edit::IniRow::Group { indices, .. } => indices.clone(),
            })
            .collect();

        // ── Header ─────────────────────────────────────────────
        let mut header = div()
            .flex()
            .flex_col()
            .flex_none()
            .pb(px(10.))
            .border_b_1()
            .border_color(border_color())
            .child(op_heading(
                ui_text::text("ini.heading"),
                ui_text::text("ini.desc"),
            ));
        // Add bar: section select, [Mania keys], key combo, add,
        // delete. Row reordering is by drag (see the row wiring in
        // render_ini_row) — there is deliberately no button
        // substitute.
        let section_label = if self.ini_section.is_empty() {
            ui_text::text("ini.selectSection")
        } else {
            self.ini_section.clone()
        };
        let mut add_row = div().flex().items_center().gap(px(8.)).mb(px(8.));
        add_row = add_row.child(
            div()
                .id("ini-section-box")
                .flex_none()
                .min_w(px(100.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .px(px(10.))
                .bg(bg_primary())
                .border_1()
                .border_color(border_color())
                .rounded(px(4.))
                .cursor_pointer()
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    this.ini_section_open = !this.ini_section_open;
                    if this.ini_section_open {
                        this.ini_key_open = false;
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(if self.ini_section.is_empty() {
                            text_muted()
                        } else {
                            text_primary()
                        })
                        .child(section_label),
                )
                .child(icon("caret-down", 12., text_muted())),
        );
        if self.ini_section == "Mania" {
            add_row = add_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .flex_none()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(text_muted())
                            .child("Keys:"),
                    )
                    .child(
                        div()
                            .w(px(70.))
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .px(px(6.))
                            .bg(bg_primary())
                            .border_1()
                            .border_color(border_color())
                            .rounded(px(4.))
                            .child(
                                Input::new(&self.ini_keys_input)
                                    .appearance(false)
                                    .text_size(px(12.))
                                    .h(px(18.))
                                    .px(px(0.)),
                            ),
                    ),
            );
        }
        add_row = add_row.child(
            div()
                .id("ini-key-box")
                .flex_1()
                .min_w_0()
                .h(px(28.))
                .flex()
                .items_center()
                .px(px(10.))
                .bg(bg_primary())
                .border_1()
                .border_color(border_color())
                .rounded(px(4.))
                .when(self.ini_section.is_empty(), |d| d.opacity(0.5))
                .on_click(cx.listener(|this, _ev, _window, cx| {
                    if !this.ini_section.is_empty() {
                        this.ini_key_open = !this.ini_key_open;
                        if this.ini_key_open {
                            this.ini_section_open = false;
                        }
                        cx.notify();
                    }
                }))
                .child(
                    Input::new(&self.ini_key_input)
                        .appearance(false)
                        .text_size(px(14.))
                        .h(px(18.))
                        .px(px(0.))
                        .disabled(self.ini_section.is_empty()),
                ),
        );
        add_row = add_row
            .child(
                op_sm_btn("ini-add", ui_text::text("ini.add"), hue, true, false)
                    .on_click(cx.listener(|this, _ev, window, cx| this.add_ini(false, window, cx))),
            )
            .child(
                op_sm_btn(
                    "ini-add-del",
                    ui_text::text("ini.deleteBtn"),
                    hue,
                    false,
                    true,
                )
                .on_click(cx.listener(|this, _ev, window, cx| this.add_ini(true, window, cx))),
            );
        header = header.child(add_row);
        // Dropdown lists expand in-flow under the add bar (the
        // original floats them over the grid; see phase-2 notes).
        if self.ini_section_open {
            let mut list = div()
                .flex()
                .flex_col()
                .mb(px(8.))
                .bg(bg_secondary())
                .border_1()
                .border_color(border_color())
                .rounded(px(4.));
            for (si, s) in ini_defs::INI_SECTIONS.into_iter().enumerate() {
                let is_cur = self.ini_section == s;
                list = list.child(
                    div()
                        .id(("ini-section-opt", si))
                        // `.dd-menu__item.is-selected` (accent + 600).
                        .when(is_cur, |el| {
                            el.text_color(accent(hue)).font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!is_cur, |el| el.text_color(text_primary()))
                        .px(px(10.))
                        .py(px(7.))
                        .text_size(px(13.))
                        .cursor_pointer()
                        .hover(|el| el.bg(bg_hover()))
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            if this.ini_section != s {
                                this.ini_section = s.to_string();
                                this.ini_key_input
                                    .update(cx, |st, cx| st.set_value(String::new(), window, cx));
                            }
                            this.ini_section_open = false;
                            cx.notify();
                        }))
                        .child(s),
                );
            }
            header = header.child(list);
        } else if self.ini_key_open && !self.ini_section.is_empty() {
            let query = self.ini_key_input.read(cx).value().trim().to_lowercase();
            let mut list = div()
                .id("ini-key-list")
                .flex()
                .flex_col()
                .mb(px(8.))
                .max_h(px(240.))
                .overflow_y_scroll()
                .bg(bg_secondary())
                .border_1()
                .border_color(border_color())
                .rounded(px(4.));
            let mut any = false;
            let mut opt_ix = 0usize;
            for f in ini_defs::fields_of_section(&self.ini_section) {
                if f.key == "Keys" {
                    continue;
                }
                let label = ui_text::ini_field_label(f.key);
                if !query.is_empty()
                    && !f.key.to_lowercase().contains(&query)
                    && !label.to_lowercase().contains(&query)
                {
                    continue;
                }
                any = true;
                let this_opt = opt_ix;
                opt_ix += 1;
                let key_owned = f.key.to_string();
                list = list.child(
                    div()
                        .id(("ini-key-opt", this_opt))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(7.))
                        .cursor_pointer()
                        .hover(|el| el.bg(bg_hover()))
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            let v = key_owned.clone();
                            this.ini_key_input
                                .update(cx, |st, cx| st.set_value(v, window, cx));
                            this.ini_key_open = false;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(text_primary())
                                .child(f.key),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(text_muted())
                                .child(label),
                        ),
                );
            }
            if !any {
                list = list.child(
                    div()
                        .px(px(10.))
                        .py(px(7.))
                        .text_size(px(13.))
                        .text_color(text_muted())
                        .child(ui_text::text("ini.noMatch")),
                );
            }
            header = header.child(list);
        }
        header = header.child(
            op_delete_zone(
                "ini-delete-zone",
                !self.ini_sel.is_empty(),
                ui_text::text("ini.deleteZone"),
                cx,
                |this, window, cx| this.delete_ini_selected(window, cx),
            )
            .on_drop::<IniDrag>(cx.listener(|this, drag: &IniDrag, window, cx| {
                this.ini_drop = None;
                this.drop_line = None;
                let payload = drag.members.clone();
                this.delete_ini_payload(payload, window, cx);
                cx.notify();
            })),
        );

        // ── Grid ───────────────────────────────────────────────
        let mut grid = div().flex().flex_col().w_full().text_size(px(13.));
        grid = grid.child(op_head_row(vec![
            (ui_text::text("ini.colAction"), Some(72.), false),
            (ui_text::text("ini.colSection"), Some(120.), false),
            (ui_text::text("ini.colKey"), None, true),
            (ui_text::text("ini.colValue"), None, true),
        ]));
        if entries.is_empty() {
            grid = grid.child(
                div()
                    .py(px(20.))
                    .text_size(px(13.))
                    .text_color(text_muted())
                    .text_center()
                    .child(ui_text::text("ini.empty")),
            );
        }
        for row in &plan {
            match row {
                op_edit::IniRow::Single(ix) => {
                    let ix = *ix;
                    grid = grid.child(self.render_ini_row(
                        ix,
                        vec![ix],
                        &rows_members,
                        false,
                        None,
                        true,
                        cx,
                    ));
                }
                op_edit::IniRow::Group {
                    indices,
                    base,
                    mania_keys,
                } => {
                    let gkey = format!("{base}@{mania_keys}");
                    let expanded = self.ini_expanded.contains(&gkey);
                    grid = grid.child(self.render_ini_row(
                        indices[0],
                        indices.clone(),
                        &rows_members,
                        true,
                        Some((base.clone(), gkey.clone())),
                        true,
                        cx,
                    ));
                    if expanded {
                        for &ix in indices {
                            grid = grid.child(self.render_ini_row(
                                ix,
                                vec![ix],
                                &rows_members,
                                false,
                                None,
                                false,
                                cx,
                            ));
                        }
                    }
                }
            }
        }
        let body = div()
            .id("ini-grid-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.ini_scroll)
            .mt(px(6.))
            // Container-level drag handling (op-table.js binds its
            // auto-scroll on the container): a drag that started
            // inside the payload row's own focused input is
            // cancelled (the original blocks dragstart there so
            // text selection keeps working), and the list
            // auto-scrolls within 60px of its edges, 10px a step.
            .on_drag_move::<IniDrag>(cx.listener(
                |this, ev: &DragMoveEvent<IniDrag>, window, cx| {
                    let members = ev.drag(cx).members.clone();
                    let focused_ix = this
                        .ini_inputs
                        .iter()
                        .position(|e| e.read(cx).focus_handle(cx).is_focused(window));
                    if let Some(fx) = focused_ix {
                        if members.contains(&fx) {
                            cx.stop_active_drag(window);
                            this.ini_drop = None;
                            this.drop_line = None;
                            cx.notify();
                            return;
                        }
                    }
                    // Auto-scroll only while the pointer is
                    // inside this container (on_drag_move fires
                    // globally during a drag — see
                    // drag::pointer_inside).
                    let b = ev.bounds;
                    if drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        let rel_y = f32::from(ev.event.position.y) - f32::from(b.origin.y);
                        let h = f32::from(b.size.height);
                        let mut off = this.ini_scroll.offset();
                        let max_y = f32::from(this.ini_scroll.max_offset().height);
                        if rel_y < 60. {
                            off.y = px((f32::from(off.y) + 10.).min(0.));
                            this.ini_scroll.set_offset(off);
                        } else if rel_y > h - 60. {
                            off.y = px((f32::from(off.y) - 10.).max(-max_y));
                            this.ini_scroll.set_offset(off);
                        }
                    }
                },
            ))
            .child(grid);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// One INI grid row. Group headers pass `group = Some((base,
    /// expand_key))` and `members` = all member indices; the header's
    /// value control is the first member's (its Fill button writes
    /// it to every member — the original's header holds a temporary
    /// value instead, same end result).
    fn render_ini_row(
        &mut self,
        ix: usize,
        members: Vec<usize>,
        rows_members: &[Vec<usize>],
        is_group_header: bool,
        group: Option<(String, String)>,
        draggable: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let hue = self.accent_hue;
        let entries = self.ini_entries();
        let e = entries.get(ix).cloned().unwrap_or(Value::Null);
        let is_delete = e["_delete"].as_bool() == Some(true);
        let selected = members.iter().all(|m| self.ini_sel.contains(m)) && !members.is_empty();
        let section = e["section"].as_str().unwrap_or("");
        let key = e["key"].as_str().unwrap_or("");
        let field = ini_defs::find_field(section, key);

        // Action cell: modify/delete tag, or the group tag (click
        // toggles expansion; the row click underneath still runs).
        let tag = if let Some((_, gkey)) = &group {
            let gkey = gkey.clone();
            div()
                .id(("ini-group-tag", ix))
                .flex_none()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _ev, _window, cx| {
                    if !this.ini_expanded.remove(&gkey) {
                        this.ini_expanded.insert(gkey.clone());
                    }
                    cx.notify();
                }))
                .child(op_tag(ui_text::text("ini.tagGroup"), OpTagKind::Group, hue))
                .into_any_element()
        } else if is_delete {
            op_tag(ui_text::text("ini.tagDelete"), OpTagKind::Danger, hue).into_any_element()
        } else {
            op_tag(ui_text::text("ini.tagModify"), OpTagKind::Accent, hue).into_any_element()
        };
        let action_cell = div()
            .w(px(72.))
            .flex_none()
            .px(px(12.))
            .py(px(8.))
            .child(tag);

        // Section cell.
        let section_label = if section == "Mania" {
            match e["maniaKeys"].as_i64() {
                Some(n) => format!("Mania ({n}K)"),
                None => section.to_string(),
            }
        } else {
            section.to_string()
        };
        let section_cell = div()
            .w(px(120.))
            .flex_none()
            .px(px(12.))
            .py(px(8.))
            .child(op_tag(section_label, OpTagKind::Default, hue));

        // Key cell: name + dimmed localised description. Group
        // headers show the base key; per-column members show their
        // `_cn` label when present.
        let (key_name, key_desc) = if let Some((base, _)) = &group {
            (base.clone(), ui_text::ini_field_label(base))
        } else if let Some(cn) = e["_cn"].as_str() {
            (key.to_string(), cn.to_string())
        } else {
            (key.to_string(), ui_text::ini_field_label(key))
        };
        let key_cell = div()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_baseline()
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(if selected {
                        accent(hue)
                    } else {
                        text_primary()
                    })
                    .child(key_name.clone()),
            )
            .child(
                div()
                    .ml(px(6.))
                    .text_size(px(10.))
                    .text_color(text_muted())
                    .child(key_desc),
            );

        // Value cell.
        let value_cell = if is_delete {
            div()
                .flex_1()
                .min_w(px(120.))
                .px(px(12.))
                .py(px(8.))
                .text_color(danger())
                .child(ui_text::text("ini.removeLabel"))
        } else {
            div()
                .flex_1()
                .min_w(px(120.))
                .px(px(12.))
                .py(px(8.))
                .child(self.render_ini_value(ix, field, is_group_header, cx))
        };

        let members_click = members.clone();
        let rows_owned: Vec<Vec<usize>> = rows_members.to_vec();
        // Drag payload (op-table.js): the selection when this row
        // is fully selected, else just this row. Group MEMBER rows
        // never carry one.
        let payload = IniDrag {
            members: if selected && self.ini_sel.len() > members.len() {
                let mut v: Vec<usize> = self.ini_sel.iter().copied().collect();
                v.sort_unstable();
                v
            } else {
                members.clone()
            },
            label: if members.len() > 1 {
                format!("{} +{}", key_name, members.len() - 1)
            } else {
                key_name.clone()
            },
        };
        let anchor = members.first().copied().unwrap_or(ix);
        let members_len = members.len();
        let row_el = div()
            .id(("ini-row", ix))
            .flex()
            .w_full()
            .border_b_1()
            .border_color(border_light())
            .cursor_pointer()
            // components.css `.row--selected { background:
            // var(--accent-bg) }`; on hover the selected row keeps
            // an accent tint (`--accent-bg-hover`) instead of the
            // plain hover grey.
            .when(selected, |el| el.bg(accent_bg(hue)))
            .hover(move |el| {
                el.bg(if selected {
                    accent_bg_hover(hue)
                } else {
                    bg_hover()
                })
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _window, cx| {
                let m = ev.modifiers();
                op_select_click(
                    &mut this.ini_sel,
                    &mut this.ini_anchor,
                    &rows_owned,
                    &members_click,
                    m.control,
                    m.shift,
                );
                cx.notify();
            }))
            .child(action_cell)
            .child(section_cell)
            .child(key_cell)
            .child(value_cell);
        if !draggable {
            return row_el;
        }
        row_el
            .on_drag(
                payload.clone(),
                drag_ghost::<IniDrag>(payload.label.clone(), hue),
            )
            .on_drag_move::<IniDrag>(cx.listener(
                move |this, ev: &DragMoveEvent<IniDrag>, _window, cx| {
                    let b = ev.bounds;
                    // Claim the hint only under the pointer —
                    // on_drag_move fires on every row during a
                    // drag (see drag::pointer_inside).
                    if !drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        return;
                    }
                    let before = f32::from(ev.event.position.y) - f32::from(b.origin.y)
                        < f32::from(b.size.height) / 2.;
                    this.ini_drop = Some((anchor, before));
                    this.drop_line = Some((
                        f32::from(b.origin.x),
                        if before {
                            f32::from(b.origin.y)
                        } else {
                            f32::from(b.origin.y) + f32::from(b.size.height)
                        },
                        f32::from(b.size.width),
                    ));
                    cx.notify();
                },
            ))
            .on_drop::<IniDrag>(cx.listener(move |this, drag: &IniDrag, window, cx| {
                let hint = this.ini_drop.take();
                this.drop_line = None;
                if let Some((a, before)) = hint {
                    if a == anchor {
                        if let Some(to) =
                            plan_op_reorder(&drag.members, anchor, members_len, before)
                        {
                            let payload = drag.members.clone();
                            this.reorder_ini(payload, to, window, cx);
                        }
                    }
                }
                cx.notify();
            }))
    }

    /// The value control of one INI row, by field-definition type.
    fn render_ini_value(
        &mut self,
        ix: usize,
        field: Option<&ini_defs::IniField>,
        is_group_header: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let entries = self.ini_entries();
        let e = entries.get(ix).cloned().unwrap_or(Value::Null);
        let value = e["value"].as_str().unwrap_or("").to_string();
        let var_mode = e["varMode"].as_bool() == Some(true);
        let ty = field.map(|f| f.ty).unwrap_or(ini_defs::IniType::Str);
        let input = self.ini_inputs.get(ix).cloned();
        let plain_input = |this: &Self| {
            let mut wrap = div().flex().items_center().gap(px(8.)).w_full();
            if let Some(input) = &input {
                wrap = wrap.child(op_input_box(input, var_mode));
            }
            let _ = this;
            wrap
        };
        match ty {
            ini_defs::IniType::Bool => {
                let on = value == "1";
                div()
                    .id(("ini-bool", ix))
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        let cur = this
                            .ini_entries()
                            .get(ix)
                            .and_then(|e| e["value"].as_str().map(str::to_string))
                            .unwrap_or_default();
                        this.write_ini_value(
                            ix,
                            if cur == "1" { "0".into() } else { "1".into() },
                            cx,
                        );
                    }))
                    .child(op_toggle_visual(on, hue, false))
                    .into_any_element()
            }
            ini_defs::IniType::Section => {
                let label = field
                    .map(|f| ui_text::ini_option_label(f.key, &value))
                    .unwrap_or(value.clone());
                div()
                    .id(("ini-section-val", ix))
                    .w_full()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .rounded(px(4.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _window, cx| {
                        let Some(f) = ini_defs::find_field(
                            this.ini_entries()
                                .get(ix)
                                .and_then(|e| e["section"].as_str())
                                .unwrap_or(""),
                            this.ini_entries()
                                .get(ix)
                                .and_then(|e| e["key"].as_str())
                                .unwrap_or(""),
                        ) else {
                            return;
                        };
                        let opts = f.options;
                        if opts.is_empty() {
                            return;
                        }
                        let cur = this
                            .ini_entries()
                            .get(ix)
                            .and_then(|e| e["value"].as_str().map(str::to_string))
                            .unwrap_or_default();
                        let pos = opts.iter().position(|o| *o == cur).unwrap_or(0);
                        let next = if ev.modifiers().shift {
                            opts[(pos + opts.len() - 1) % opts.len()]
                        } else {
                            opts[(pos + 1) % opts.len()]
                        };
                        this.write_ini_value(ix, next.to_string(), cx);
                    }))
                    .child(div().text_size(px(14.)).child(label))
                    .into_any_element()
            }
            ini_defs::IniType::Rgb | ini_defs::IniType::Rgba => {
                // Swatch colour: a stored `var:` reference resolves
                // through the variable table; an unresolved
                // reference falls back to opaque black (the
                // original's `0,0,0` fallback). Literals show
                // themselves. The box beside it always shows the
                // stored string verbatim.
                let display = match op_edit::parse_var_ref(&value) {
                    Some((kind, name)) => self
                        .edit_var_values
                        .get(&format!("{kind}:{name}"))
                        .cloned()
                        .unwrap_or_else(|| "0,0,0".to_string()),
                    None => value.clone(),
                };
                let sw_bg = op_edit::parse_color(&display)
                    .map(|(r, g, b, a)| gpui::rgba(u32::from_be_bytes([r, g, b, a])))
                    .unwrap_or(gpui::rgba(0));
                let mut wrap = div().flex().items_center().gap(px(6.)).w_full();
                wrap = wrap.child(
                    div()
                        .id(("ini-swatch", ix))
                        .flex_none()
                        .w(px(28.))
                        .h(px(28.))
                        .rounded(px(4.))
                        .border_2()
                        .border_color(if var_mode {
                            accent(hue)
                        } else {
                            border_color()
                        })
                        .bg(sw_bg)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, window, cx| {
                            this.open_ini_color_pop(ix, window, cx)
                        })),
                );
                if let Some(input) = &input {
                    wrap = wrap.child(op_input_box(input, var_mode));
                }
                wrap.into_any_element()
            }
            ini_defs::IniType::Path => {
                let mut wrap = div().flex().items_center().gap(px(8.)).w_full();
                if let Some(input) = &input {
                    wrap = wrap.child(op_input_box(input, false));
                }
                wrap.child(
                    op_sm_btn("ini-path-pick", String::new(), hue, false, false)
                        .child(icon("folder", 14., text_primary()))
                        .on_click(
                            cx.listener(move |this, _ev, _window, cx| this.pick_ini_path(ix, cx)),
                        ),
                )
                .into_any_element()
            }
            _ => {
                let mut wrap = plain_input(self);
                // Trailing tools: list-fill on list-typed Mania
                // fields, centering on ColumnStart, group fill on
                // group headers.
                if is_group_header {
                    // members = the whole group: recompute from plan
                    let entries_now = self.ini_entries();
                    let plan = op_edit::ini_row_plan(&entries_now);
                    let members: Vec<usize> = plan
                        .iter()
                        .find_map(|r| match r {
                            op_edit::IniRow::Group { indices, .. } if indices.contains(&ix) => {
                                Some(indices.clone())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| vec![ix]);
                    wrap = wrap.child(
                        op_sm_btn(
                            "ini-group-fill",
                            ui_text::text("ini.fillAll"),
                            hue,
                            false,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _ev, window, cx| {
                                this.fill_ini_group(members.clone(), window, cx)
                            },
                        )),
                    );
                } else if matches!(ty, ini_defs::IniType::List)
                    && e["maniaKeys"].as_i64().map_or(false, |n| n > 1)
                {
                    wrap = wrap.child(
                        op_sm_btn(
                            "ini-list-fill",
                            ui_text::text("ini.fillAll"),
                            hue,
                            false,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _ev, window, cx| this.fill_ini_list(ix, window, cx),
                        )),
                    );
                } else if field.map(|f| f.key) == Some("ColumnStart") {
                    wrap = wrap.child(
                        op_sm_btn("ini-center", ui_text::text("ini.center"), hue, false, false)
                            .on_click(cx.listener(move |this, _ev, window, cx| {
                                this.open_center_prompt(ix, window, cx)
                            })),
                    );
                }
                wrap.into_any_element()
            }
        }
    }

    /// Files tab (file-copy-editor.js): same frame as the INI tab;
    /// the grid is the unified copies-then-deletes view.
    fn render_files_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let ops = self.unified_ops();
        let plan = op_edit::file_row_plan(&ops, unified_file_of);
        let rows_members: Vec<Vec<usize>> = plan
            .iter()
            .map(|r| match r {
                op_edit::FileRow::Single(i) => vec![*i],
                op_edit::FileRow::Group { indices, .. } => indices.clone(),
            })
            .collect();

        let mut header = div()
            .flex()
            .flex_col()
            .flex_none()
            .pb(px(10.))
            .border_b_1()
            .border_color(border_color())
            .child(op_heading(
                ui_text::text("file.heading"),
                ui_text::text("file.desc"),
            ));
        // Toolbar: copy (`.btn--primary`) + delete (`.btn--danger`)
        // at the left, nothing else — row reordering is by drag
        // (see the row wiring in render_file_row).
        let add_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mb(px(8.))
            .child(
                op_sm_btn(
                    "file-add-copy",
                    ui_text::text("file.copy"),
                    hue,
                    true,
                    false,
                )
                .on_click(cx.listener(|this, _ev, _window, cx| this.add_file_ops("copy", cx))),
            )
            .child(
                op_sm_btn(
                    "file-add-del",
                    ui_text::text("file.delete"),
                    hue,
                    false,
                    true,
                )
                .on_click(cx.listener(|this, _ev, _window, cx| this.add_file_ops("delete", cx))),
            );
        header = header.child(add_row);
        header = header.child(
            op_delete_zone(
                "file-delete-zone",
                !self.file_sel.is_empty(),
                ui_text::text("file.deleteZone"),
                cx,
                |this, window, cx| this.delete_file_selected(window, cx),
            )
            .on_drop::<FileDrag>(cx.listener(|this, drag: &FileDrag, window, cx| {
                this.file_drop = None;
                this.drop_line = None;
                let payload = drag.members.clone();
                this.delete_file_payload(payload, window, cx);
                cx.notify();
            })),
        );

        let mut grid = div().flex().flex_col().w_full().text_size(px(13.));
        // The original renders no column header for an empty
        // table — just the centred empty text.
        if !ops.is_empty() {
            grid = grid.child(op_head_row(vec![
                (ui_text::text("file.colAction"), Some(72.), false),
                (ui_text::text("file.colFile"), None, true),
                (ui_text::text("file.colDest"), None, true),
                (ui_text::text("file.colExact"), Some(120.), false),
            ]));
        }
        if ops.is_empty() {
            grid = grid.child(
                div()
                    .py(px(20.))
                    .text_size(px(13.))
                    .text_color(text_muted())
                    .text_center()
                    .child(ui_text::text("file.empty")),
            );
        }
        for row in &plan {
            match row {
                op_edit::FileRow::Single(ix) => {
                    let ix = *ix;
                    grid = grid.child(self.render_file_row(
                        ix,
                        vec![ix],
                        &rows_members,
                        None,
                        true,
                        cx,
                    ));
                }
                op_edit::FileRow::Group { indices, key } => {
                    let expanded = self.file_expanded.contains(key);
                    grid = grid.child(self.render_file_row(
                        indices[0],
                        indices.clone(),
                        &rows_members,
                        Some(key.clone()),
                        true,
                        cx,
                    ));
                    if expanded {
                        for &ix in indices {
                            grid = grid.child(self.render_file_row(
                                ix,
                                vec![ix],
                                &rows_members,
                                None,
                                false,
                                cx,
                            ));
                        }
                    }
                }
            }
        }
        let body = div()
            .id("file-grid-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.file_scroll)
            .mt(px(6.))
            // Same container-level drag handling as the INI table:
            // focused-input guard + 60px / 10px edge auto-scroll.
            .on_drag_move::<FileDrag>(cx.listener(
                |this, ev: &DragMoveEvent<FileDrag>, window, cx| {
                    let members = ev.drag(cx).members.clone();
                    let focused_ix = this
                        .file_inputs
                        .iter()
                        .position(|e| e.read(cx).focus_handle(cx).is_focused(window));
                    if let Some(fx) = focused_ix {
                        if members.contains(&fx) {
                            cx.stop_active_drag(window);
                            this.file_drop = None;
                            this.drop_line = None;
                            cx.notify();
                            return;
                        }
                    }
                    // Auto-scroll only while the pointer is
                    // inside this container (see the INI table's
                    // identical handler).
                    let b = ev.bounds;
                    if drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        let rel_y = f32::from(ev.event.position.y) - f32::from(b.origin.y);
                        let h = f32::from(b.size.height);
                        let mut off = this.file_scroll.offset();
                        let max_y = f32::from(this.file_scroll.max_offset().height);
                        if rel_y < 60. {
                            off.y = px((f32::from(off.y) + 10.).min(0.));
                            this.file_scroll.set_offset(off);
                        } else if rel_y > h - 60. {
                            off.y = px((f32::from(off.y) - 10.).max(-max_y));
                            this.file_scroll.set_offset(off);
                        }
                    }
                },
            ))
            .child(grid);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// One unified-file-table row. Group headers pass
    /// `group_key = Some(..)` and all member indices; their
    /// destination / exact controls are the first member's, with a
    /// Fill button writing them to every member.
    fn render_file_row(
        &mut self,
        ix: usize,
        members: Vec<usize>,
        rows_members: &[Vec<usize>],
        group_key: Option<String>,
        draggable: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let hue = self.accent_hue;
        let ops = self.unified_ops();
        let op = ops.get(ix).cloned().unwrap_or(Value::Null);
        let is_delete = op["_type"].as_str() == Some("delete");
        let is_group = group_key.is_some();
        let selected = members.iter().all(|m| self.file_sel.contains(m)) && !members.is_empty();
        let file = unified_file_of(&op).to_string();
        if !is_group {
            self.ensure_file_thumb(&file, cx);
        } else if let Some(first) = members.first() {
            if let Some(f0) = ops.get(*first) {
                let f0 = unified_file_of(f0).to_string();
                self.ensure_file_thumb(&f0, cx);
            }
        }

        // Action cell.
        let tag = if let Some(gkey) = &group_key {
            let gkey = gkey.clone();
            div()
                .id(("file-group-tag", ix))
                .flex_none()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _ev, _window, cx| {
                    if !this.file_expanded.remove(&gkey) {
                        this.file_expanded.insert(gkey.clone());
                    }
                    cx.notify();
                }))
                .child(op_tag(
                    ui_text::text(if is_delete {
                        "file.tagDelete"
                    } else {
                        "file.tagCopy"
                    }),
                    if is_delete {
                        OpTagKind::Danger
                    } else {
                        OpTagKind::Accent
                    },
                    hue,
                ))
                .into_any_element()
        } else if is_delete {
            op_tag(ui_text::text("file.tagDelete"), OpTagKind::Danger, hue).into_any_element()
        } else {
            op_tag(ui_text::text("file.tagCopy"), OpTagKind::Accent, hue).into_any_element()
        };
        let action_cell = div()
            .w(px(72.))
            .flex_none()
            .px(px(12.))
            .py(px(8.))
            .child(tag);

        // File cell: thumbnail (click = re-source) + name.
        let thumb_img = self.file_thumbs.get(&file).cloned().flatten();
        // Clicking the thumbnail re-sources the row (the click also
        // bubbles to the row's selection, as in the original DOM).
        let mut thumb = div()
            .id(("file-thumb", ix))
            .flex_none()
            .w(px(28.))
            .h(px(28.))
            .rounded(px(3.))
            .border_1()
            .border_color(border_color())
            .bg(bg_secondary())
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.resource_file_op(ix, is_group, cx);
            }));
        thumb = if let Some(arc_img) = thumb_img {
            thumb.child(
                img(arc_img)
                    .w(px(28.))
                    .h(px(28.))
                    .object_fit(gpui::ObjectFit::Cover),
            )
        } else {
            thumb.child(icon("file", 14., text_muted()))
        };
        let (name_label, count_suffix) = if is_group {
            let first = ops.get(members[0]).cloned().unwrap_or(Value::Null);
            let last = ops
                .get(*members.last().unwrap_or(&ix))
                .cloned()
                .unwrap_or(Value::Null);
            (
                seq_group_label(unified_file_of(&first), unified_file_of(&last)),
                format!(" ({})", members.len()),
            )
        } else {
            (op_edit::path_basename(&file), String::new())
        };
        let file_cell = div()
            .flex_1()
            .min_w(px(120.))
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(thumb)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_color(if selected {
                                accent(hue)
                            } else {
                                text_primary()
                            })
                            .child(name_label),
                    )
                    .when(!count_suffix.is_empty(), |d| {
                        d.child(div().text_color(text_muted()).child(count_suffix))
                    }),
            );

        // Destination cell.
        let dest_cell = if is_delete && !is_group {
            div()
                .flex_1()
                .min_w(px(120.))
                .px(px(12.))
                .py(px(8.))
                .text_color(danger())
                .child(ui_text::text("file.removeLabel"))
        } else {
            let mut cell = div().flex_1().min_w(px(120.)).px(px(12.)).py(px(8.));
            if let Some(input) = self.file_inputs.get(ix).cloned() {
                cell = cell.child(op_input_box(&input, false));
            }
            cell
        };

        // Exact cell: toggle (live only for @2x sources) + the
        // group Fill button on headers.
        let exact_on = op["exact"].as_bool().unwrap_or(false);
        let exact_live = op_edit::has_2x(&file);
        let mut exact_cell = div()
            .w(px(120.))
            .flex_none()
            .px(px(6.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .id(("file-exact", ix))
                    .flex_none()
                    .when(exact_live, |d| d.cursor_pointer())
                    .when(!exact_live, |d| d.opacity(0.4))
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        let ops_now = this.unified_ops();
                        if let Some(o) = ops_now.get(ix) {
                            if op_edit::has_2x(unified_file_of(o)) {
                                this.toggle_file_exact(ix, cx);
                            }
                        }
                    }))
                    .child(op_toggle_visual(exact_on && exact_live, hue, !exact_live)),
            );
        if is_group {
            let members_fill = members.clone();
            exact_cell = exact_cell.child(
                op_sm_btn(
                    "file-group-fill",
                    ui_text::text("file.fillAll"),
                    hue,
                    false,
                    false,
                )
                .on_click(cx.listener(move |this, _ev, window, cx| {
                    this.fill_file_group(members_fill.clone(), window, cx);
                })),
            );
        }

        let members_click = members.clone();
        let rows_owned: Vec<Vec<usize>> = rows_members.to_vec();
        // Drag payload, same rule as the INI table.
        let payload = FileDrag {
            members: if selected && self.file_sel.len() > members.len() {
                let mut v: Vec<usize> = self.file_sel.iter().copied().collect();
                v.sort_unstable();
                v
            } else {
                members.clone()
            },
            label: if members.len() > 1 {
                format!("{} +{}", file, members.len() - 1)
            } else {
                file.clone()
            },
        };
        let anchor = members.first().copied().unwrap_or(ix);
        let members_len = members.len();
        let row_el = div()
            .id(("file-row", ix))
            .flex()
            .w_full()
            .border_b_1()
            .border_color(border_light())
            .cursor_pointer()
            .when(selected, |el| el.bg(accent_bg(hue)))
            .hover(move |el| {
                el.bg(if selected {
                    accent_bg_hover(hue)
                } else {
                    bg_hover()
                })
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _window, cx| {
                let m = ev.modifiers();
                op_select_click(
                    &mut this.file_sel,
                    &mut this.file_anchor,
                    &rows_owned,
                    &members_click,
                    m.control,
                    m.shift,
                );
                cx.notify();
            }))
            .child(action_cell)
            .child(file_cell)
            .child(dest_cell)
            .child(exact_cell);
        if !draggable {
            return row_el;
        }
        row_el
            .on_drag(
                payload.clone(),
                drag_ghost::<FileDrag>(payload.label.clone(), hue),
            )
            .on_drag_move::<FileDrag>(cx.listener(
                move |this, ev: &DragMoveEvent<FileDrag>, _window, cx| {
                    let b = ev.bounds;
                    // Claim the hint only under the pointer —
                    // on_drag_move fires on every row during a
                    // drag (see drag::pointer_inside).
                    if !drag::pointer_inside(
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                        f32::from(ev.event.position.x),
                        f32::from(ev.event.position.y),
                    ) {
                        return;
                    }
                    let before = f32::from(ev.event.position.y) - f32::from(b.origin.y)
                        < f32::from(b.size.height) / 2.;
                    this.file_drop = Some((anchor, before));
                    this.drop_line = Some((
                        f32::from(b.origin.x),
                        if before {
                            f32::from(b.origin.y)
                        } else {
                            f32::from(b.origin.y) + f32::from(b.size.height)
                        },
                        f32::from(b.size.width),
                    ));
                    cx.notify();
                },
            ))
            .on_drop::<FileDrag>(cx.listener(move |this, drag: &FileDrag, window, cx| {
                let hint = this.file_drop.take();
                this.drop_line = None;
                if let Some((a, before)) = hint {
                    if a == anchor {
                        if let Some(to) =
                            plan_op_reorder(&drag.members, anchor, members_len, before)
                        {
                            let payload = drag.members.clone();
                            this.reorder_file(payload, to, window, cx);
                        }
                    }
                }
                cx.notify();
            }))
    }

    fn handle_root_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Colour-popover drags: the zone's mouse_down armed the
        // drag; moves bubble to the root from anywhere.
        let changed = {
            let Some(pop) = &mut self.color_pop else {
                return;
            };
            let Some(drag) = pop.drag else {
                return;
            };
            let zone = match drag {
                color_pop::CpDrag::Sv => color_pop::ZONE_SV,
                color_pop::CpDrag::Hue => color_pop::ZONE_HUE,
                color_pop::CpDrag::Alpha => color_pop::ZONE_ALPHA,
                color_pop::CpDrag::Slider(i) => color_pop::zone_slider(i),
            };
            pop.apply_pointer(zone, f32::from(ev.position.x), f32::from(ev.position.y))
        };
        if changed {
            self.apply_color_pop(window, cx);
        }
    }

    fn handle_root_mouse_up(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pop) = &mut self.color_pop {
            if pop.drag.take().is_some() {
                self.schedule_tint_preview(cx);
                self.schedule_layer_preview(cx);
                cx.notify();
            }
        }
    }

    /// One interactive popover zone: captures its window bounds via
    /// a canvas, arms the drag and applies the pointer on mouse
    /// down. `track` paints the zone's background/track.
    fn cp_zone(
        &self,
        zone: usize,
        height: f32,
        track: gpui::AnyElement,
        thumb: Option<(f32, f32, gpui::Rgba)>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let entity = cx.entity();
        let drag = match zone {
            color_pop::ZONE_SV => color_pop::CpDrag::Sv,
            color_pop::ZONE_HUE => color_pop::CpDrag::Hue,
            color_pop::ZONE_ALPHA => color_pop::CpDrag::Alpha,
            z => color_pop::CpDrag::Slider(z - 3),
        };
        let mut el = div()
            .id(("cp-zone", zone))
            .relative()
            .flex_1()
            .h(px(height))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    let changed = if let Some(pop) = &mut this.color_pop {
                        pop.drag = Some(drag);
                        pop.apply_pointer(zone, f32::from(ev.position.x), f32::from(ev.position.y))
                    } else {
                        false
                    };
                    if changed {
                        this.apply_color_pop(window, cx);
                    }
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |bounds, _window, cx| {
                        let b = (
                            f32::from(bounds.origin.x),
                            f32::from(bounds.origin.y),
                            f32::from(bounds.size.width),
                            f32::from(bounds.size.height),
                        );
                        entity.update(cx, |this, _cx| {
                            if let Some(pop) = &mut this.color_pop {
                                pop.bounds[zone] = Some(b);
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(track);
        if let Some((px_pct, py_pct, color)) = thumb {
            el = el.child(
                div()
                    .absolute()
                    .left(relative(px_pct))
                    .top(relative(py_pct))
                    .ml(px(-7.))
                    .mt(px(-7.))
                    .w(px(14.))
                    .h(px(14.))
                    .rounded_full()
                    .border_2()
                    .border_color(gpui::white())
                    .bg(color)
                    .shadow_md(),
            );
        }
        el
    }

    fn render_color_pop(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let pop = self.color_pop.as_ref()?;
        let hue = self.accent_hue;
        let (r, g, b, a) = (pop.r, pop.g, pop.b, pop.a);
        let solid =
            |rr: u8, gg: u8, bb: u8, aa: u8| gpui::rgba(u32::from_be_bytes([rr, gg, bb, aa]));
        let hue_segments = |track_h: f32| {
            let mut row = div().flex().w_full().h(px(track_h));
            for i in 0..6 {
                let c0 = color_pop::hsv_to_rgb(i as f32 * 60., 1., 1.);
                let c1 = color_pop::hsv_to_rgb((i + 1) as f32 * 60., 1., 1.);
                row = row.child(div().flex_1().h_full().bg(gpui::linear_gradient(
                    90.,
                    gpui::linear_color_stop(solid(c0.0, c0.1, c0.2, 255), 0.),
                    gpui::linear_color_stop(solid(c1.0, c1.1, c1.2, 255), 1.),
                )));
            }
            row
        };

        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .w(px(272.))
            .p(px(12.))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_color())
            .rounded(px(8.))
            .shadow_lg();

        match pop.kind {
            color_pop::CpKind::Picker => {
                // SV square: hue base + white→transparent + black
                // gradient overlays, thumb at (s, 1−v).
                let sv_track = div()
                    .absolute()
                    .inset_0()
                    .bg(solid(
                        color_pop::hsv_to_rgb(pop.h, 1., 1.).0,
                        color_pop::hsv_to_rgb(pop.h, 1., 1.).1,
                        color_pop::hsv_to_rgb(pop.h, 1., 1.).2,
                        255,
                    ))
                    .child(div().absolute().inset_0().bg(gpui::linear_gradient(
                        90.,
                        gpui::linear_color_stop(gpui::white(), 0.),
                        gpui::linear_color_stop(gpui::transparent_black(), 1.),
                    )))
                    .child(div().absolute().inset_0().bg(gpui::linear_gradient(
                        180.,
                        gpui::linear_color_stop(gpui::transparent_black(), 0.),
                        gpui::linear_color_stop(gpui::black(), 1.),
                    )));
                panel = panel.child(self.cp_zone(
                    color_pop::ZONE_SV,
                    150.,
                    sv_track.into_any_element(),
                    Some((pop.s, 1. - pop.v, solid(r, g, b, 255))),
                    cx,
                ));
                // Hue strip.
                panel = panel.child(self.cp_zone(
                    color_pop::ZONE_HUE,
                    14.,
                    hue_segments(14.).into_any_element(),
                    Some((pop.h / 360., 0.5, solid(r, g, b, 255))),
                    cx,
                ));
                // Alpha strip (colour fading in over grey).
                let alpha_track = div().absolute().inset_0().bg(hsl(0., 0., 55.)).child(
                    div().absolute().inset_0().bg(gpui::linear_gradient(
                        90.,
                        gpui::linear_color_stop(solid(r, g, b, 0), 0.),
                        gpui::linear_color_stop(solid(r, g, b, 255), 1.),
                    )),
                );
                panel = panel.child(self.cp_zone(
                    color_pop::ZONE_ALPHA,
                    14.,
                    alpha_track.into_any_element(),
                    Some((a as f32 / 255., 0.5, solid(r, g, b, a))),
                    cx,
                ));
                // Mode tags + hex input.
                let tag = |id: &'static str, label: &'static str, active: bool| {
                    div()
                        .id(id)
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(4.))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .when(active, |el| el.bg(accent_bg(hue)).text_color(accent(hue)))
                        .when(!active, |el| el.text_color(text_secondary()))
                        .child(label)
                };
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            tag("cp-mode-hsb", "HSB", !pop.rgb_mode).on_click(cx.listener(
                                |this, _ev, _window, cx| {
                                    if let Some(p) = &mut this.color_pop {
                                        p.rgb_mode = false;
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            tag("cp-mode-rgb", "RGB", pop.rgb_mode).on_click(cx.listener(
                                |this, _ev, _window, cx| {
                                    if let Some(p) = &mut this.color_pop {
                                        p.rgb_mode = true;
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(div().flex_1().child(Input::new(&pop.hex))),
                );
                // Component sliders.
                let labels: [&str; 4] = if pop.rgb_mode {
                    ["R", "G", "B", "A"]
                } else {
                    ["H", "S", "V", "A"]
                };
                for i in 0..4 {
                    let (val, mn, mx) = pop.slider_scale(i);
                    let pct = if mx > mn { (val - mn) / (mx - mn) } else { 0. };
                    // Track gradient per channel.
                    let grad: gpui::AnyElement = match (pop.rgb_mode, i) {
                        (false, 0) => hue_segments(12.).into_any_element(),
                        (false, 1) => {
                            let lo = color_pop::hsv_to_rgb(pop.h, 0., pop.v);
                            let hi = color_pop::hsv_to_rgb(pop.h, 1., pop.v);
                            div()
                                .absolute()
                                .inset_0()
                                .bg(gpui::linear_gradient(
                                    90.,
                                    gpui::linear_color_stop(solid(lo.0, lo.1, lo.2, 255), 0.),
                                    gpui::linear_color_stop(solid(hi.0, hi.1, hi.2, 255), 1.),
                                ))
                                .into_any_element()
                                .into()
                        }
                        (false, 2) => {
                            let hi = color_pop::hsv_to_rgb(pop.h, 1., 1.);
                            div()
                                .absolute()
                                .inset_0()
                                .bg(gpui::linear_gradient(
                                    90.,
                                    gpui::linear_color_stop(gpui::black(), 0.),
                                    gpui::linear_color_stop(solid(hi.0, hi.1, hi.2, 255), 1.),
                                ))
                                .into_any_element()
                                .into()
                        }
                        (false, _) => div()
                            .absolute()
                            .inset_0()
                            .bg(hsl(0., 0., 55.))
                            .child(div().absolute().inset_0().bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(solid(r, g, b, 0), 0.),
                                gpui::linear_color_stop(solid(r, g, b, 255), 1.),
                            )))
                            .into_any_element()
                            .into(),
                        (true, 0) => div()
                            .absolute()
                            .inset_0()
                            .bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(solid(0, g, b, 255), 0.),
                                gpui::linear_color_stop(solid(255, g, b, 255), 1.),
                            ))
                            .into_any_element()
                            .into(),
                        (true, 1) => div()
                            .absolute()
                            .inset_0()
                            .bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(solid(r, 0, b, 255), 0.),
                                gpui::linear_color_stop(solid(r, 255, b, 255), 1.),
                            ))
                            .into_any_element()
                            .into(),
                        (true, 2) => div()
                            .absolute()
                            .inset_0()
                            .bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(solid(r, g, 0, 255), 0.),
                                gpui::linear_color_stop(solid(r, g, 255, 255), 1.),
                            ))
                            .into_any_element()
                            .into(),
                        _ => div()
                            .absolute()
                            .inset_0()
                            .bg(hsl(0., 0., 55.))
                            .child(div().absolute().inset_0().bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(solid(r, g, b, 0), 0.),
                                gpui::linear_color_stop(solid(r, g, b, 255), 1.),
                            )))
                            .into_any_element()
                            .into(),
                    };
                    let track_wrap = div().relative().flex_1().h(px(12.)).child(grad);
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .w(px(14.))
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(text_secondary())
                                    .child(labels[i]),
                            )
                            .child(self.cp_zone(
                                color_pop::zone_slider(i),
                                12.,
                                track_wrap.into_any_element(),
                                Some((pct, 0.5, solid(r, g, b, 255))),
                                cx,
                            ))
                            .child(
                                div()
                                    .w(px(36.))
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(text_secondary())
                                    .child(format!("{}", val.round() as i32)),
                            ),
                    );
                }
                // Preset palette.
                let mut presets = div().flex().flex_wrap().gap(px(4.));
                for (pi, hex) in color_pop::PRESETS.iter().enumerate() {
                    let (pr, pg, pb, _) = color_pop::parse_hex_color(hex).unwrap();
                    presets = presets.child(
                        div()
                            .id(("cp-preset", pi))
                            .w(px(18.))
                            .h(px(18.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(border_color())
                            .bg(solid(pr, pg, pb, 255))
                            .cursor_pointer()
                            .hover(|el| el.border_color(accent(hue)))
                            .on_click(cx.listener(move |this, _ev, window, cx| {
                                if let Some(p) = &mut this.color_pop {
                                    p.set_rgb(pr, pg, pb);
                                }
                                this.apply_color_pop(window, cx);
                            })),
                    );
                }
                panel = panel.child(presets);
            }
            color_pop::CpKind::Adjust => {
                // Before/after spectrum strips (13 solid samples).
                let spectrum = |shifted: bool| {
                    let mut row = div().flex().w_full().h(px(14.));
                    for i in 0..=12u8 {
                        let c = color_pop::hsv_to_rgb(i as f32 * 30., 1., 1.);
                        let c = if shifted {
                            color_pop::shift_rgb(c, &pop.adj)
                        } else {
                            c
                        };
                        row = row.child(div().flex_1().h_full().bg(solid(c.0, c.1, c.2, 255)));
                    }
                    row
                };
                panel = panel.child(spectrum(false));
                panel = panel.child(spectrum(true));
                let labels = ["H", "S", "L", "A"];
                for i in 0..4 {
                    let (val, mn, mx) = pop.slider_scale(i);
                    let pct = (val - mn) / (mx - mn);
                    let grad: gpui::AnyElement = match i {
                        0 => hue_segments(12.).into_any_element(),
                        1 => {
                            let m = pop.adj[0] as f32;
                            let lo = color_pop::hsv_to_rgb(m, 0., 1.);
                            let hi = color_pop::hsv_to_rgb(m, 1., 1.);
                            div()
                                .absolute()
                                .inset_0()
                                .bg(gpui::linear_gradient(
                                    90.,
                                    gpui::linear_color_stop(solid(lo.0, lo.1, lo.2, 255), 0.),
                                    gpui::linear_color_stop(solid(hi.0, hi.1, hi.2, 255), 1.),
                                ))
                                .into_any_element()
                                .into()
                        }
                        2 => div()
                            .absolute()
                            .inset_0()
                            .bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(gpui::black(), 0.),
                                gpui::linear_color_stop(gpui::white(), 1.),
                            ))
                            .into_any_element()
                            .into(),
                        _ => div()
                            .absolute()
                            .inset_0()
                            .bg(gpui::linear_gradient(
                                90.,
                                gpui::linear_color_stop(solid(128, 128, 128, 0), 0.),
                                gpui::linear_color_stop(solid(128, 128, 128, 255), 1.),
                            ))
                            .into_any_element()
                            .into(),
                    };
                    let track_wrap = div().relative().flex_1().h(px(12.)).child(grad);
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .w(px(14.))
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(text_secondary())
                                    .child(labels[i]),
                            )
                            .child(self.cp_zone(
                                color_pop::zone_slider(i),
                                12.,
                                track_wrap.into_any_element(),
                                Some((pct, 0.5, solid(255, 255, 255, 255))),
                                cx,
                            ))
                            .child(
                                div()
                                    .w(px(36.))
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(text_secondary())
                                    .child(format!("{}", val as i32)),
                            ),
                    );
                }
            }
        }

        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    // Backdrop: outside click closes (the original's
                    // popover outside-click path). Transparent — the
                    // popover is non-modal in the original.
                    div().absolute().inset_0().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.close_color_pop(cx);
                        }),
                    ),
                )
                .child(div().absolute().right(px(16.)).bottom(px(16.)).child(panel))
                .into_any_element(),
        )
    }

    fn render_modal(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let hue = self.accent_hue;
        let primary_btn = |id: &'static str, label: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .px(px(14.))
                .py(px(6.))
                .rounded(px(4.))
                .bg(accent(hue))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(on_accent())
                .cursor_pointer()
                .hover(|el| el.bg(accent_bg_strong(hue)))
                .child(label)
        };
        let secondary_btn = |id: &'static str, label: String| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .px(px(14.))
                .py(px(6.))
                .rounded(px(4.))
                .bg(bg_tertiary())
                .border_1()
                .border_color(border_color())
                .text_size(px(12.))
                .text_color(text_primary())
                .cursor_pointer()
                .hover(|el| el.bg(bg_hover()))
                .child(label)
        };
        let card = |title: String, body: gpui::AnyElement, actions: gpui::Div| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0., 0., 0., 0.45))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .w(px(400.))
                        .p(px(20.))
                        .bg(bg_secondary())
                        .border_1()
                        .border_color(border_color())
                        .rounded(px(8.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_primary())
                                .child(title),
                        )
                        .child(body)
                        .child(actions),
                )
                .into_any_element()
        };
        match &self.modal {
            None => None,
            Some(Modal::NamePrompt { table, input }) => {
                let input = input.clone();
                // The original's field is a .form-input (preset-list.js
                // #new-group-name-input): a 28px border box. Same
                // fixed-height wrapper + centred input pattern as the
                // edit form's name box — a padded wrapper relying on
                // the input's `.h()` would render 46px, because the
                // component's own 32px Size height wins (see the
                // search-box comment). Font size is the form-input's
                // inherited 14px, same as the edit form's name box.
                let body = div()
                    .w_full()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .rounded(px(4.))
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .text_size(px(14.))
                            .h(px(18.))
                            .px(px(0.)),
                    )
                    .into_any_element();
                let actions = div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        primary_btn("modal-confirm", ui_text::text("dialog.confirm")).on_click(
                            cx.listener(|this, _ev, window, cx| {
                                this.confirm_name_prompt(window, cx)
                            }),
                        ),
                    )
                    .child(
                        secondary_btn("modal-cancel", ui_text::text("dialog.cancel")).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.modal = None;
                                cx.notify();
                            }),
                        ),
                    );
                Some(card(
                    ui_text::text(if *table {
                        "group.createTableTitle"
                    } else {
                        "group.createTitle"
                    }),
                    body,
                    actions,
                ))
            }
            Some(Modal::FpsPrompt { input, .. }) => {
                let input = input.clone();
                let body = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(text_secondary())
                            .child(ui_text::text("preview.fpsLabel")),
                    )
                    .child(
                        // The original's field is a .form-input with
                        // an inline width:80px (preview-upload.js
                        // #fps-input): a 28px-tall, 80px-wide border
                        // box. Same fixed-height wrapper + centred
                        // input pattern as the edit form's name box
                        // (a padded wrapper relying on the input's
                        // `.h()` would render 42px tall — see the
                        // search-box comment).
                        div()
                            .w(px(80.))
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .px(px(10.))
                            .bg(bg_primary())
                            .border_1()
                            .border_color(border_color())
                            .rounded(px(4.))
                            .child(
                                Input::new(&input)
                                    .appearance(false)
                                    .text_size(px(14.))
                                    .h(px(18.))
                                    .px(px(0.)),
                            ),
                    )
                    .into_any_element();
                let actions =
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            primary_btn("modal-fps-confirm", ui_text::text("dialog.confirm"))
                                .on_click(cx.listener(|this, _ev, window, cx| {
                                    this.confirm_fps_prompt(window, cx)
                                })),
                        )
                        .child(
                            secondary_btn("modal-fps-cancel", ui_text::text("dialog.cancel"))
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    this.modal = None;
                                    cx.notify();
                                })),
                        );
                Some(card(ui_text::text("preview.fpsTitle"), body, actions))
            }
            Some(Modal::LayerProps { layer_ix, inputs }) => {
                let layer_ix = *layer_ix;
                let inputs = inputs.clone();
                let _ = layer_ix;
                // 9-grid alignment (layer-editor.js `.align-grid`):
                // three flex rows of three 28px cells; clicking a
                // cell writes the aligned offsets immediately.
                let positions = [
                    "top-left",
                    "top",
                    "top-right",
                    "left",
                    "center",
                    "right",
                    "bottom-left",
                    "bottom",
                    "bottom-right",
                ];
                let mut grid9 = div().flex().flex_col().gap(px(4.)).flex_none();
                for (ri, row_pos) in positions.chunks(3).enumerate() {
                    let mut row_el = div().flex().gap(px(4.));
                    for (ci, pos) in row_pos.iter().enumerate() {
                        let pos = *pos;
                        row_el = row_el.child(
                            div()
                                .id(("layer-align", ri * 3 + ci))
                                .w(px(28.))
                                .h(px(28.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(border_color())
                                .bg(bg_primary())
                                .cursor_pointer()
                                .hover(|el| el.bg(accent_bg(hue)))
                                .on_click(cx.listener(move |this, _ev, window, cx| {
                                    this.layer_props_align(pos, window, cx)
                                })),
                        );
                    }
                    grid9 = grid9.child(row_el);
                }
                let field = |label: String, input: Option<Entity<InputState>>| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(64.))
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(text_secondary())
                                .child(label),
                        )
                        .child(
                            div()
                                .w(px(90.))
                                .flex_none()
                                .when_some(input, |d, input| d.child(op_input_box(&input, false))),
                        )
                };
                let body = div()
                    .flex()
                    .gap(px(16.))
                    .child(grid9)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(field(
                                ui_text::text("layer.opacity"),
                                inputs.first().cloned(),
                            ))
                            .child(field(
                                ui_text::text("layer.offsetX"),
                                inputs.get(1).cloned(),
                            ))
                            .child(field(
                                ui_text::text("layer.offsetY"),
                                inputs.get(2).cloned(),
                            )),
                    )
                    .into_any_element();
                let actions = div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        primary_btn("modal-props-confirm", ui_text::text("dialog.confirm"))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.confirm_layer_props(window, cx)
                            })),
                    )
                    .child(
                        secondary_btn("modal-props-cancel", ui_text::text("dialog.cancel"))
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.modal = None;
                                cx.notify();
                            })),
                    );
                Some(card(ui_text::text("layer.propsTitle"), body, actions))
            }
            Some(Modal::CenterPrompt { inputs, .. }) => {
                // ini-editor.js `promptCenterValues`: explanatory
                // text + three .form-input fields (28px border
                // boxes, same pattern as the other prompts).
                let field = |label: String, input: &Entity<InputState>| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(110.))
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(text_secondary())
                                .child(label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .px(px(10.))
                                .bg(bg_primary())
                                .border_1()
                                .border_color(border_color())
                                .rounded(px(4.))
                                .child(
                                    Input::new(input)
                                        .appearance(false)
                                        .text_size(px(14.))
                                        .h(px(18.))
                                        .px(px(0.)),
                                ),
                        )
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(19.))
                            .text_color(text_secondary())
                            .child(ui_text::text("ini.centerPrompt")),
                    )
                    .child(field(ui_text::text("ini.centerRatio"), &inputs[0]))
                    .child(field("ColumnWidth".to_string(), &inputs[1]))
                    .child(field("ColumnSpacing".to_string(), &inputs[2]))
                    .into_any_element();
                let actions = div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        primary_btn("modal-center-confirm", ui_text::text("dialog.confirm"))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.confirm_center_prompt(window, cx)
                            })),
                    )
                    .child(
                        secondary_btn("modal-center-cancel", ui_text::text("dialog.cancel"))
                            .on_click(cx.listener(|this, _ev, _window, cx| {
                                this.modal = None;
                                cx.notify();
                            })),
                    );
                Some(card(ui_text::text("ini.centerTitle"), body, actions))
            }
            Some(Modal::ConfirmDirty { .. }) => {
                let is_group = matches!(self.edit_target, EditTarget::Group(_));
                let body = div()
                    .text_size(px(12.))
                    .line_height(px(19.))
                    .text_color(text_secondary())
                    .child(ui_text::text(if is_group {
                        "dialog.unsavedSwitchGroup"
                    } else {
                        "dialog.unsavedSwitch"
                    }))
                    .into_any_element();
                let actions = div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        primary_btn("modal-save-switch", ui_text::text("dialog.saveAndSwitch"))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                if this.do_save_edit(window, cx) {
                                    if let Some(Modal::ConfirmDirty { pending }) = this.modal.take()
                                    {
                                        this.execute_nav(pending, window, cx);
                                    }
                                }
                            })),
                    )
                    .child(
                        div()
                            .id("modal-discard")
                            .flex()
                            .items_center()
                            .justify_center()
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(danger())
                            .text_size(px(12.))
                            .text_color(danger())
                            .cursor_pointer()
                            .hover(|el| el.bg(danger_important()))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.edit_dirty = false;
                                if let Some(Modal::ConfirmDirty { pending }) = this.modal.take() {
                                    this.execute_nav(pending, window, cx);
                                }
                            }))
                            .child(ui_text::text("dialog.discard")),
                    )
                    .child(
                        secondary_btn("modal-cancel2", ui_text::text("dialog.cancel")).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.modal = None;
                                cx.notify();
                            }),
                        ),
                    );
                Some(card(ui_text::text("dialog.confirm"), body, actions))
            }
            Some(Modal::ConfirmDeletePreset { name, .. }) => {
                let body = div()
                    .text_size(px(12.))
                    .line_height(px(19.))
                    .text_color(text_secondary())
                    .child(ui_text::text_with(
                        "preset.deletePresetConfirm",
                        &[("name", name)],
                    ))
                    .into_any_element();
                let actions = div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("modal-delete-confirm")
                            .flex()
                            .items_center()
                            .justify_center()
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(4.))
                            .bg(danger())
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(on_accent())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.confirm_delete_preset(window, cx)
                            }))
                            .child(ui_text::text("dialog.globalClear")),
                    )
                    .child(
                        secondary_btn("modal-cancel3", ui_text::text("dialog.cancel")).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.modal = None;
                                cx.notify();
                            }),
                        ),
                    );
                Some(card(ui_text::text("dialog.confirm"), body, actions))
            }
            Some(Modal::ConfirmFlatten { .. }) => {
                // preset-list.js's flatten confirm: the message has
                // an embedded newline, rendered as two lines.
                let mut body_el = div().flex().flex_col().gap(px(2.));
                for line in ui_text::text("group.flattenConfirm").split('\n') {
                    body_el = body_el.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(19.))
                            .text_color(text_secondary())
                            .child(line.to_string()),
                    );
                }
                let body = body_el.into_any_element();
                let actions = div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        primary_btn("modal-flatten-confirm", ui_text::text("group.flattenForce"))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.confirm_flatten(window, cx)
                            })),
                    )
                    .child(
                        secondary_btn("modal-cancel4", ui_text::text("dialog.cancel")).on_click(
                            cx.listener(|this, _ev, _window, cx| {
                                this.modal = None;
                                cx.notify();
                            }),
                        ),
                    );
                Some(card(ui_text::text("dialog.confirm"), body, actions))
            }
        }
    }

    fn render_skin_row(&mut self, rix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ix = self.filtered_skins[rix];
        let hue = self.accent_hue;
        let skin = &self.skins[ix];
        let is_selected = self.selected_skin.as_deref() == Some(skin.name.as_str());
        let name = skin.name.clone();
        // Display name only (the click handler below keeps the real
        // folder name for path resolution): many skin folder names
        // pad themselves with runs of spaces / full-width spaces
        // (for alignment in the game's own skin list). CSS collapses
        // every whitespace run to a single space, so the original
        // app shows all names tight against the folder icon; GPUI
        // shapes the runs at full width, which pushed the visible
        // text right — short names looked centred (round 8/9 pixel
        // measurement). Collapse the runs for display, exactly like
        // the browser does.
        let display_name = skin.name.split_whitespace().collect::<Vec<_>>().join(" ");
        return (div()
            .id(("skin-row", ix))
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .w_full()
            .flex_none()
            .overflow_hidden()
            .px(px(10.))
            .cursor_pointer()
            .when(is_selected, |el| {
                el.bg(accent_bg(hue)).text_color(accent(hue))
            })
            .when(!is_selected, |el| {
                el.text_color(text_secondary())
                    .hover(|el| el.bg(bg_hover()))
            })
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.load_skin(&name, cx);
                cx.notify();
            }))
            .child(icon(
                "folder",
                15.,
                if is_selected {
                    accent(hue)
                } else {
                    text_secondary()
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(display_name),
            )
            .when(skin.preset_count > 0, |el| {
                el.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .px(px(7.))
                        .py(px(1.))
                        .rounded_full()
                        .bg(bg_tertiary())
                        .text_size(px(11.))
                        .text_color(text_muted())
                        .child(ui_text::text_with(
                            "skinlist.presetCount",
                            &[("count", &skin.preset_count.to_string())],
                        )),
                )
            }))
        .into_any_element();
    }

    /// One preset-list row at its declared slot height (see
    /// row_height). The virtual list calls this for visible rows
    /// only; the body is the pre-virtualisation row rendering,
    /// unchanged.
    fn render_preset_row(&mut self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hue = self.accent_hue;
        let entity = cx.entity();
        let row = self.rows[ix].clone();
        let shade = depth_shade(row.depth);
        match row.kind {
            RowKind::Spacer => {
                return div()
                    .h(px(4.))
                    .flex_none()
                    .w_full()
                    .bg(shade)
                    .into_any_element();
            }
            RowKind::Group if row.group_kind == "table" => {
                let gid = row.id;
                let active = self.active_tables.contains(&gid);
                return (div().flex_none().w_full().bg(shade).py(px(1.)).child(
                    div()
                        .id(("table-row", ix))
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(30.))
                        .w_full()
                        .px(px(8.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(active, |el| el.bg(accent_bg(hue)))
                        .when(!active, |el| el.hover(|s| s.bg(bg_hover())))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _window, cx| {
                            let m = ev.modifiers();
                            this.toggle_table(gid, m.control || m.platform, cx)
                        }))
                        .on_hover(preview_hover(entity, HoverSrc::Group(gid)))
                        .child(radio(active, hue))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text_muted())
                                .child(row.name.clone()),
                        )
                        .when(row.preset_count > 0, |el| {
                            el.child(count_label(row.preset_count))
                        })
                        .when(!row.shortcut.is_empty(), |el| {
                            el.child(shortcut_badge(&row.shortcut, hue))
                        }),
                ))
                .into_any_element();
            }
            RowKind::Group => {
                let gid = row.id;
                let is_collapsed = self.collapsed.contains(&gid);
                let group_id = format!("gh{ix}");
                let mut block = div().flex().flex_col().flex_none().w_full().bg(shade);
                block = block.child(
                    div()
                        .id(("group-row", ix))
                        .group(group_id.clone())
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(29.))
                        .w_full()
                        .flex_none()
                        .overflow_hidden()
                        .px(px(8.))
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _ev, _window, cx| this.toggle_group(gid, cx)),
                        )
                        .on_hover(preview_hover(entity, HoverSrc::Group(gid)))
                        .child(icon(
                            if is_collapsed {
                                "caret-right"
                            } else {
                                "caret-down"
                            },
                            16.,
                            text_muted(),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text_muted())
                                .group_hover(group_id, |el| el.text_color(text_primary()))
                                .child(row.name.clone()),
                        )
                        .when(row.preset_count > 0, |el| {
                            el.child(count_label(row.preset_count))
                        })
                        .when(!row.shortcut.is_empty(), |el| {
                            el.child(shortcut_badge(&row.shortcut, hue))
                        }),
                );
                if !is_collapsed {
                    // .preset-group__header-underline: 2px
                    // gradient hsl(H+d*25,60%,65%) →
                    // hsl(H+20+d*25,60%,45%); rendered as its
                    // midpoint solid (see PREP2.md).
                    block = block.child(div().h(px(2.)).flex_none().w_full().bg(hsl(
                        hue + row.depth as f32 * 25. + 10.,
                        60.,
                        55.,
                    )));
                }
                return block.into_any_element();
            }
            RowKind::TableRow => {
                let scope_gid = row.scope_gid;
                let mut chips_row = div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .flex_1()
                    .min_w_0();
                for (ci, chip) in row.chips.iter().enumerate() {
                    let key = chip.key;
                    let disabled = chip.disabled;
                    let row_key = row.row_key.clone();
                    // Class priority follows the CSS source order:
                    // base/tag → selected → activated → source
                    // (later rules win), disabled dims everything.
                    let mut el = div()
                        .id(("chip", (ix as u64) * 4096 + ci as u64))
                        .flex_none()
                        .whitespace_nowrap()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(3.))
                        .text_size(px(12.))
                        .text_color(text_primary())
                        .cursor_pointer();
                    if chip.is_group {
                        el = el.bg(overlay_soft());
                    }
                    if chip.selected || chip.tag_expanded {
                        el = el.bg(accent_bg_strong(hue)).text_color(accent(hue));
                    }
                    if chip.activated {
                        el = el
                            .bg(accent_dim(hue))
                            .text_color(on_accent())
                            .font_weight(FontWeight::SEMIBOLD);
                    }
                    if chip.source {
                        el = el
                            .bg(source_bg(hue))
                            .text_color(on_accent())
                            .font_weight(FontWeight::SEMIBOLD);
                    }
                    if chip.disabled {
                        el = el.opacity(0.4);
                    } else if !chip.selected {
                        el = el.hover(|s| s.bg(overlay_soft()));
                    }
                    el = el.on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.click_chip(scope_gid, row_key.clone(), key, disabled, cx)
                    }));
                    el = el.on_hover(preview_hover(
                        entity.clone(),
                        match key {
                            OptKey::Preset(pid) => HoverSrc::Preset(pid),
                            OptKey::Group(gid) => HoverSrc::Group(gid),
                        },
                    ));
                    chips_row = chips_row.child(el.child(chip.name.clone()));
                }
                let mut label = div()
                    .id(("row-label", ix))
                    .w(px(60.))
                    .flex_none()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_secondary())
                    .child(row.name.clone());
                // Hovering a plain sub-group's label previews that
                // group (the original binds only those labels; the
                // __direct__ row's label carries no group).
                if !row.row_key.ends_with("__direct__") {
                    if let Some(gid) = row
                        .row_key
                        .rsplit(':')
                        .next()
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        label = label.on_hover(preview_hover(entity, HoverSrc::Group(gid)));
                    }
                }
                let mut body = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .pl(px(32.))
                    .py(px(4.))
                    .child(label)
                    .child(chips_row);
                if row.table_row_border {
                    body = body.border_b_1().border_color(border_color());
                }
                return div()
                    .flex_none()
                    .w_full()
                    .bg(shade)
                    .child(body)
                    .into_any_element();
            }
            RowKind::Preset => {
                let pid = row.id;
                let is_selected = self.selected_presets.contains(&pid);
                return (div().flex_none().w_full().bg(shade).py(px(1.)).child(
                    div()
                        .id(("preset-row", ix))
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(30.))
                        .w_full()
                        .px(px(8.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(is_selected, |el| el.bg(accent_bg(hue)))
                        .when(!is_selected, |el| el.hover(|s| s.bg(bg_hover())))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _window, cx| {
                            let m = ev.modifiers();
                            this.toggle_preset(pid, m.control || m.platform, cx)
                        }))
                        .on_hover(preview_hover(entity, HoverSrc::Preset(pid)))
                        .child(radio(is_selected, hue))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(text_primary())
                                .child(row.name.clone()),
                        )
                        .when(!row.shortcut.is_empty(), |el| {
                            el.child(shortcut_badge(&row.shortcut, hue))
                        }),
                ))
                .into_any_element();
            }
        }
    }

    /// The right preview panel (`.preset-preview-panel`, flex
    /// 0 0 40%, min-width 200px, padding 20px, gap 12px). The empty
    /// state is the centred hint text; a target renders its name,
    /// description, the media area (the image contained in the
    /// remaining space, or the placeholder / missing note centred
    /// in it), and the variables section below the media.
    fn render_preview_panel(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let entity = cx.entity();
        let mut panel = div()
            .id("preview-panel")
            .w(relative(0.40))
            .min_w(px(200.))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .p(px(20.))
            .gap(px(12.))
            .overflow_hidden()
            .on_hover(move |hovered: &bool, _window, cx| {
                let hovered = *hovered;
                let _ = entity.update(cx, |this, cx| this.panel_hover(hovered, cx));
            });
        let Some(target) = self.pv_target.clone() else {
            let hint_line = |key: &'static str| {
                div()
                    .text_size(px(13.))
                    .line_height(relative(1.5))
                    .text_color(text_muted())
                    .child(ui_text::text(key))
            };
            return panel
                .justify_center()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(hint_line("selector.hoverHint"))
                        .child(hint_line("selector.hoverHint2"))
                        .child(div().h(px(20.)))
                        .child(hint_line("selector.clickSelect"))
                        .child(hint_line("selector.rightClickShortcut"))
                        .child(hint_line("selector.ctrlMulti")),
                )
                .into_any_element();
        };
        panel = panel
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .text_center()
                    .child(target.name.clone()),
            )
            .when(!target.desc.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .line_height(relative(1.6))
                        .text_color(text_secondary())
                        .text_center()
                        .child(target.desc.clone()),
                )
            });
        let media: gpui::AnyElement = match &self.pv_media {
            PvMedia::Image(image) => img(image.clone())
                .flex_1()
                .min_h_0()
                .w_full()
                .object_fit(ObjectFit::Contain)
                .rounded(px(4.))
                .into_any_element(),
            PvMedia::Missing => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(text_muted())
                .child(ui_text::text("selector.previewMissing"))
                .into_any_element(),
            PvMedia::Placeholder => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(text_muted())
                .child(ui_text::text("selector.noPreview"))
                .into_any_element(),
        };
        panel = panel.child(media);
        if !self.pv_vars.is_empty() {
            panel = panel.child(self.render_vars_section());
        }
        panel.into_any_element()
    }

    /// The variables section (`.preset-preview-panel__vars`): a
    /// heading plus `.cvm__*` rows — 18px swatch, kind tag (tint
    /// rows carry their mode name in that slot), name, and the
    /// reference count when above one. The original's rows are
    /// editable (swatch opens a colour picker, tint rows carry a
    /// mode dropdown); the shell renders them read-only — editing
    /// belongs to the colour-variables manager milestone.
    fn render_vars_section(&self) -> gpui::AnyElement {
        let mut list = div().flex().flex_col().gap(px(2.)).p(px(2.));
        let mut prev_tint = false;
        for (i, row) in self.pv_vars.iter().enumerate() {
            if row.is_tint && !prev_tint && i > 0 {
                // .cvm__divider between the rgb/rgba and tint groups
                list = list.child(
                    div()
                        .h(px(1.))
                        .flex_none()
                        .mx(px(2.))
                        .my(px(6.))
                        .bg(border_color()),
                );
            }
            prev_tint = row.is_tint;
            let swatch: gpui::Hsla = gpui::Rgba {
                r: row.rgba.0,
                g: row.rgba.1,
                b: row.rgba.2,
                a: row.rgba.3,
            }
            .into();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_h(px(26.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .hover(|el| el.bg(bg_hover()))
                    .child(
                        div()
                            .w(px(18.))
                            .h(px(18.))
                            .flex_none()
                            .rounded(px(3.))
                            .border_1()
                            .border_color(border_color())
                            .bg(swatch),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(3.))
                            .bg(bg_tertiary())
                            .text_size(px(10.))
                            .text_color(text_muted())
                            .child(row.tag.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .text_color(text_primary())
                            .child(row.name.clone()),
                    )
                    .when(!row.refs_label.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(text_muted())
                                .child(row.refs_label.clone()),
                        )
                    }),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_secondary())
                    // The CSS uppercases the heading
                    // (text-transform); GPUI has no transform, so
                    // the string itself is uppercased (a no-op for
                    // the CJK locales).
                    .child(ui_text::text("vars.previewHeading").to_uppercase()),
            )
            .child(list)
            .into_any_element()
    }
}

/// Toolbar ghost icon button (original `.btn--ghost.btn--sm
/// .toolbar__icon-btn`: 5px padding around a 16px icon; hover adds
/// the hover bg and brightens the icon to text-primary, per
/// `.btn--ghost:hover { color: var(--text-primary) }`).
fn toolbar_icon_btn(id: &'static str, icon_name: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .group(id)
        .flex()
        .items_center()
        .justify_center()
        .p(px(5.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|el| el.bg(bg_hover()))
        .child(
            svg()
                .path(format!("icons/{icon_name}.svg"))
                .size(px(16.))
                .text_color(text_secondary())
                .group_hover(id, |el| el.text_color(text_primary()))
                .flex_none(),
        )
}

/// One caption button of the self-drawn titlebar (46×36px, the
/// decorum/Win11 proportion). Round 6: an ordinary clickable element
/// whose handler performs the window action through `window_native`
/// (asynchronous Win32 messages — the FlyingPan approach). Round 5's
/// declarative `WindowControlArea` hitboxes never fired on the
/// user's machine, which left these buttons dead. Because the
/// buttons are client-area elements now, the original's hover styles
/// apply again: `--overlay-hover` background with the icon
/// brightening to text-primary, and `--danger-important` behind the
/// close button (`button.decorum-tb-btn:hover` /
/// `button#decorum-tb-close:hover` in layout.css).
fn win_caption_btn(
    id: &'static str,
    icon_name: &'static str,
    close: bool,
    action: fn(&Window),
) -> gpui::Stateful<gpui::Div> {
    let btn = div()
        .id(id)
        .group(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(46.))
        .h_full()
        .flex_none()
        .cursor_pointer();
    let btn = if close {
        btn.hover(|el| el.bg(danger_important()))
    } else {
        btn.hover(|el| el.bg(overlay_hover()))
    };
    btn.on_click(move |_, window, _| action(window)).child(
        svg()
            .path(format!("icons/{icon_name}.svg"))
            .size(px(14.))
            .text_color(text_secondary())
            .group_hover(id, |el| el.text_color(text_primary()))
            .flex_none(),
    )
}

/// The original's `.preset-radio`: 16px circle, 2px border; selected
/// state fills it with the accent (the CSS glow is not reproduced).
fn radio(selected: bool, hue: f32) -> gpui::Div {
    let mut r = div()
        .flex_none()
        .size(px(16.))
        .rounded_full()
        .border_2()
        .border_color(border_color());
    if selected {
        r = r.bg(accent(hue)).border_color(accent(hue));
    }
    r
}

/// The original's `.preset-group__shortcut` badge (hue = accent + 20°).
fn shortcut_badge(text: &str, hue: f32) -> gpui::Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(hsla(hue + 20., 60., 65., 0.15))
        .border_1()
        .border_color(hsla(hue + 20., 60., 65., 0.45))
        .text_size(px(10.))
        .text_color(hsl(hue + 20., 60., 75.))
        .child(text.to_string())
}

/// The `[n]` descendant count (`.preset-group__count`).
fn count_label(count: usize) -> gpui::Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(px(12.))
        .text_color(text_muted())
        .child(format!("[{count}]"))
}

impl gpui::Render for UseModeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Async dialog completions flag row-input rebuilds; do them
        // here where a window handle exists.
        if self.pending_ini_resync {
            self.pending_ini_resync = false;
            self.sync_ini_inputs(window, cx);
        }
        if self.pending_file_resync {
            self.pending_file_resync = false;
            self.sync_file_inputs(window, cx);
        }
        if self.pending_tint_resync {
            self.pending_tint_resync = false;
            self.sync_tint_inputs(window, cx);
        }
        // The tint stage panel mirrors the anchor row; rebuild its
        // boxes whenever the anchor moved (row click, reorder,
        // var bind reset, target load).
        if self.edit_tab == EditTab::Tint && self.tint_stage_for != self.tint_anchor {
            self.sync_tint_stage_inputs(window, cx);
        }
        // Same for the layer sub-list's tint colour boxes, which
        // mirror the currently selected stack.
        if self.edit_tab == EditTab::Layer && self.layer_tint_for != self.layer_current() {
            self.sync_layer_tint_inputs(window, cx);
        }
        // Drag hints are only meaningful while a drag is live; a
        // drag that ended without a drop (Esc, released over a
        // non-target) must not leave a stale line/highlight behind.
        if !cx.has_active_drag()
            && (self.tree_drop.is_some()
                || self.ini_drop.is_some()
                || self.file_drop.is_some()
                || self.tint_drop.is_some()
                || self.layer_drop.is_some()
                || self.layer_inner_drop.is_some()
                || self.drop_line.is_some()
                || self.tree_dragging.is_some())
        {
            self.tree_drop = None;
            self.ini_drop = None;
            self.file_drop = None;
            self.tint_drop = None;
            self.layer_drop = None;
            self.layer_inner_drop = None;
            self.drop_line = None;
            self.tree_dragging = None;
        }
        // Track the preset-list width so table-row slot heights can
        // be re-estimated when the window (or the split) changes.
        let vw = f32::from(window.viewport_size().width);
        let list_w = (vw - 280. - 32.) * 0.60 - 4. - 12.;
        if (list_w - self.preset_list_w).abs() > 2. {
            self.preset_list_w = list_w;
            self.rebuild_rows();
        }
        let hue = self.accent_hue;
        let selected_count = self.apply_units;
        let apply_label = if selected_count > 1 {
            ui_text::text_with(
                "toolbar.applyCount",
                &[("count", &selected_count.to_string())],
            )
        } else {
            ui_text::text("toolbar.apply")
        };
        let apply_enabled = selected_count > 0;

        // ── titlebar (original .titlebar: 36px, bg-secondary) ──
        // Self-drawn (the window is created with a transparent
        // titlebar): accent dot + title on the left, a drag area
        // across the middle, and the three caption buttons on the
        // right. Round 6: drag and buttons are plain mouse handlers
        // over `window_native` (the FlyingPan approach) — round 5's
        // `WindowControlArea` hitboxes never fired on the user's
        // machine, leaving the whole bar dead. A right-click on the
        // drag area pops the native system menu, like FlyingPan.
        // Round 7: brand and drag area are a single element carrying
        // the only titlebar mouse handlers (FlyingPan likewise
        // mounts its drag handler on exactly one element), and the
        // caption buttons stay siblings outside it so their presses
        // can never reach the drag handler.
        let titlebar = div()
            .flex()
            .items_center()
            .h(px(36.))
            .flex_none()
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_color())
            .child(
                div()
                    .id("tb-drag")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(12.))
                    .pr(px(8.))
                    .h_full()
                    .flex_1()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev, window, _| {
                            this.handle_titlebar_mouse_down(ev, window);
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, |_, window, _| {
                        window_native::show_native_system_menu(window);
                    })
                    .child(
                        div()
                            .size(px(8.))
                            .flex_none()
                            .rounded_full()
                            .bg(accent(hue)),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_secondary())
                            .whitespace_nowrap()
                            .child(ui_text::text("app.title")),
                    ),
            )
            .child(win_caption_btn(
                "win-btn-min",
                "win-min",
                false,
                window_native::native_minimize,
            ))
            .child(win_caption_btn(
                "win-btn-max",
                if window_native::is_native_maximized(window) {
                    "win-restore"
                } else {
                    "win-max"
                },
                false,
                window_native::toggle_native_maximize,
            ))
            .child(win_caption_btn(
                "win-btn-close",
                "win-close",
                true,
                window_native::native_close,
            ));

        // ── toolbar (original .toolbar: 48px, bg-secondary) ──
        // Left, in index.html order: five ghost icon buttons (language,
        // volume, shortcuts, colour variables, rescan) then the path
        // text. Language (real toggle) and rescan are functional;
        // volume / shortcuts / colour variables answer with a
        // not-implemented status (round 3 — they were dead in round 2).
        // The click handler is attached unconditionally: with nothing
        // selected, apply_selected() answers with the "select a preset
        // first" status (round 2 attached no handler at all in the
        // disabled state, so the button felt dead). Opacity alone
        // carries the disabled look.
        let mut apply_btn = div()
            .id("apply-selected")
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(bg_tertiary())
            .border_1()
            .border_color(border_color())
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(text_primary())
            .whitespace_nowrap()
            .cursor_pointer()
            .on_click(cx.listener(|this, _ev, _window, cx| this.apply_selected(cx)))
            .child(icon("play", 14., text_primary()))
            .child(apply_label);
        if apply_enabled {
            apply_btn = apply_btn.hover(|el| el.bg(bg_hover()));
        } else {
            apply_btn = apply_btn.opacity(0.4);
        }
        // Mode toggle: form matches the original (secondary button,
        // icon + label of the TARGET mode — app.js swaps both).
        let edit_mode = self.mode == AppMode::Edit;
        let toggle_btn = div()
            .id("toggle-mode")
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(bg_tertiary())
            .border_1()
            .border_color(border_color())
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(text_primary())
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|el| el.bg(bg_hover()))
            .on_click(cx.listener(|this, _ev, window, cx| this.request_toggle_mode(window, cx)))
            .child(icon(
                if edit_mode { "play" } else { "edit" },
                14.,
                text_primary(),
            ))
            .child(ui_text::text(if edit_mode {
                "mode.use"
            } else {
                "mode.edit"
            }));

        let toolbar =
            div()
                .flex()
                .items_center()
                .h(px(48.))
                .flex_none()
                .px_4()
                .gap_3()
                .bg(bg_secondary())
                .border_b_1()
                .border_color(border_color())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(toolbar_icon_btn("btn-lang", "lang").on_click(
                            cx.listener(|this, _ev, window, cx| this.toggle_language(window, cx)),
                        ))
                        .child(toolbar_icon_btn("btn-volume", "volume").on_click(
                            cx.listener(|this, _ev, _window, cx| this.not_implemented(cx)),
                        ))
                        .child(toolbar_icon_btn("btn-settings", "keyboard").on_click(
                            cx.listener(|this, _ev, _window, cx| this.not_implemented(cx)),
                        ))
                        .child(toolbar_icon_btn("btn-vars", "palette").on_click(
                            cx.listener(|this, _ev, _window, cx| this.not_implemented(cx)),
                        ))
                        .child(
                            toolbar_icon_btn("btn-rescan", "refresh")
                                .on_click(cx.listener(|this, _ev, _window, cx| this.rescan(cx))),
                        )
                        .child(
                            // .toolbar__path: plain muted text (not an
                            // input), left separator line, ellipsis.
                            div()
                                .max_w(px(400.))
                                .min_w_0()
                                .truncate()
                                .ml(px(8.))
                                .pl(px(10.))
                                .border_l_1()
                                .border_color(border_color())
                                .text_size(px(12.))
                                .text_color(text_muted())
                                .child(
                                    self.cfg
                                        .osu_path
                                        .clone()
                                        .unwrap_or_else(|| ui_text::text("app.pathUnset")),
                                ),
                        ),
                )
                .child(
                    // Status feedback (original: toasts; here a toolbar
                    // line — see the unequal-items table in PREP2.md).
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_size(px(12.))
                        .when(self.status_is_error, |el| el.text_color(danger()))
                        .when(!self.status_is_error && !self.status.is_empty(), |el| {
                            el.text_color(success())
                        })
                        .when(!self.status_is_error && self.status.is_empty(), |el| {
                            el.text_color(text_muted())
                        })
                        .child(self.status.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(apply_btn)
                        .child(toggle_btn),
                );

        // ── sidebar (original .sidebar: 280px, bg-secondary) ──
        // Skin list (virtualised, round 4): uniform_list builds and
        // shapes only the visible rows instead of the whole filtered
        // list every frame. Every row is 36px (see render_skin_row),
        // satisfying the uniform-height constraint. The old list
        // container's 4px top padding is kept on the wrapper;
        // uniform_list has no end-of-scroll padding, so the old 4px
        // bottom padding is dropped (see PREP2.md, round 4). No
        // scrollbar is drawn: the original hides the scrollbars of
        // both lists (round 5 removed the round-4 overlays).
        let skin_list = div().flex_1().min_h_0().w_full().pt(px(4.)).child(
            uniform_list(
                "skin-list",
                self.filtered_skins.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    range
                        .map(|rix| this.render_skin_row(rix, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .size_full(),
        );
        let sidebar = div()
            .flex()
            .flex_col()
            .w(px(280.))
            .flex_none()
            .h_full()
            .bg(bg_secondary())
            .border_r_1()
            .border_color(border_color())
            .child(
                // .sidebar__header: label left, count right.
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .px(px(14.))
                    .py(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon("folder", 13., text_muted()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_muted())
                                    .child(ui_text::text("sidebar.skins").to_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_muted())
                            .child(format!("({})", self.skins.len())),
                    ),
            )
            .child(
                // .search-input: 8px margin; the input itself is
                // bg-primary with a 1px border, radius 4, 12px text,
                // padding 6px 10px. The original's total height is
                // 32px: the 18px line box (12px font × the 1.5
                // line-height inherited from body) + 6px×2 padding +
                // 1px×2 border.
                //
                // This wrapper is a fixed-height 32px border box and
                // the input is centred in it — the same pattern as
                // the edit form's name box. The wrapper must be the
                // height authority: gpui-component's Input root
                // insists on its own Size height (Medium → h_8 =
                // 32px) over a user `.h()` on the input (the edit
                // form's comparison round measured this search box
                // still at 46px total — 32 component height + 12
                // wrapper padding + 2 border — correcting round
                // 10's assumption that `.h(px(18.))` on the input
                // would win). With appearance off the input has no
                // bg/border, so its 32px root overflowing the 18px
                // line box inside this 32px wrapper is invisible.
                div()
                    .flex_none()
                    .m(px(8.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .text_color(text_primary())
                    // The 12px must also be set on the Input itself:
                    // gpui-component's Input applies its own
                    // `input_text_size` (Size::Medium → text_sm =
                    // 0.875rem = 14px) on its root element, closer to
                    // the text than this wrapper, so the wrapper's
                    // 12px alone loses and the field renders at 14px
                    // (round-8 pixel measurement). A user style on
                    // the Input refines after the component's own
                    // size (see gpui-component input.rs: refine_style
                    // is applied last), so this one wins.
                    .child(
                        Input::new(&self.skin_search)
                            .appearance(false)
                            .text_size(px(12.))
                            // Nominal content height only — the
                            // component overrides this with its own
                            // 32px Size height (see the wrapper
                            // comment above); the wrapper's fixed
                            // 32px is what actually bounds the box.
                            .h(px(18.))
                            // The wrapper above already provides the
                            // original's 10px horizontal padding;
                            // the component additionally applies its
                            // own input_px (Size::Medium = 12px) on
                            // its root, which pushed the placeholder
                            // ~13 logical px too far right (round 9
                            // measurement: ink at 24 vs the original's
                            // 11 logical px from the box edge). A user
                            // padding refines after the component's
                            // own (same refine_style order as the
                            // text_size above), so zeroing it here
                            // leaves exactly the wrapper's 10px.
                            .px(px(0.)),
                    ),
            )
            .child(skin_list);

        // In edit mode the sidebar swaps to the edit layer (current
        // skin + preset tree + bottom actions), like the original's
        // two overlapping sidebar layers.
        let sidebar: gpui::AnyElement = if edit_mode {
            self.render_edit_sidebar(cx)
        } else {
            sidebar.into_any_element()
        };

        // ── main area ──
        let main_area: gpui::AnyElement = if edit_mode {
            self.render_edit_main(cx)
        } else if self.selected_skin.is_none() {
            let (title, desc) = if self.cfg.osu_path.is_none() {
                (
                    ui_text::text("app.pathUnset"),
                    ui_text::text("welcome.setPathFirst"),
                )
            } else {
                (
                    ui_text::text("welcome.noSkinsTitle"),
                    ui_text::text("welcome.noSkinsDesc"),
                )
            };
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_center()
                .p(px(40.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .w_full()
                        .max_w(px(520.))
                        .p(px(32.))
                        .gap_2()
                        .bg(bg_secondary())
                        .border_1()
                        .border_color(border_color())
                        .rounded(px(12.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_primary())
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(text_secondary())
                                .child(desc),
                        ),
                )
                .into_any_element()
        } else {
            // ── preset selector (original .preset-selector) ──
            let mut header = div()
                .flex()
                .items_end()
                .justify_between()
                .gap_4()
                .flex_none()
                .mb(px(16.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_primary())
                                .child(ui_text::text("selector.heading")),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(text_muted())
                                .child(ui_text::text("selector.headingHint")),
                        ),
                );
            if !self.custom_text1.is_empty() || !self.custom_text2.is_empty() {
                // .preset-selector__skin-meta: right-aligned lines
                // (12px, 600) with a 3px bar on the right edge.
                let mut lines = div().flex().flex_col().min_w_0();
                for line in [&self.custom_text1, &self.custom_text2] {
                    if !line.is_empty() {
                        lines = lines.child(
                            div()
                                .truncate()
                                .text_right()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_secondary())
                                .child(line.clone()),
                        );
                    }
                }
                header = header.child(
                    div()
                        .flex()
                        .gap_2()
                        .min_w_0()
                        .max_w(relative(0.40))
                        .child(lines)
                        .child(
                            div()
                                .flex_none()
                                .w(px(3.))
                                .rounded(px(2.))
                                .bg(border_color()),
                        ),
                );
            }

            let list_content: gpui::AnyElement = if self.rows.is_empty() {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h_full()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child(ui_text::text("selector.none")),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(text_secondary())
                            .child(ui_text::text("selector.noneHint")),
                    )
                    .into_any_element()
            } else {
                v_virtual_list(
                    cx.entity(),
                    "preset-list",
                    self.row_sizes.clone(),
                    |this, range: Range<usize>, _window, cx| {
                        range
                            .map(|ix| this.render_preset_row(ix, cx))
                            .collect::<Vec<_>>()
                    },
                )
                // Bind the view-owned handle, replacing the
                // throwaway one the constructor installs — see the
                // `preset_scroll` field comment.
                .track_scroll(&self.preset_scroll)
                .size_full()
                .into_any_element()
            };

            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .px(px(16.))
                .pt(px(24.))
                .pb(px(24.))
                .child(header)
                .child(
                    // .preset-selector__body: list + divider + panel.
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .child(
                            // The container padding (8px vertical,
                            // 12px right) now sits on the wrapper
                            // instead of the scrolled content, so it
                            // stays fixed while rows scroll under it
                            // (see PREP2.md, round 4).
                            div()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .pt(px(8.))
                                .pr(px(12.))
                                .pb(px(8.))
                                .child(list_content),
                        )
                        .child(
                            // .preset-selector__divider: hover turns
                            // it accent-coloured; dragging it to
                            // resize the panel is not implemented
                            // (see PREP2.md).
                            div().flex().flex_col().flex_none().py(px(8.)).child(
                                div()
                                    .w(px(4.))
                                    .flex_1()
                                    .rounded(px(2.))
                                    .bg(border_color())
                                    .hover(move |el| el.bg(accent(hue))),
                            ),
                        )
                        .child(self.render_preview_panel(cx)),
                )
                .into_any_element()
        };

        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .text_color(text_primary())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev, window, cx| this.handle_key_down(ev, window, cx)))
            .on_mouse_move(
                cx.listener(|this, ev, window, cx| this.handle_root_mouse_move(ev, window, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, window, cx| {
                    this.handle_root_mouse_up(window, cx)
                }),
            )
            .child(titlebar)
            .child(toolbar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(main_area),
            );
        let root = if let Some(modal) = self.render_modal(cx) {
            root.child(modal)
        } else {
            root
        };
        let root = if let Some(pop) = self.render_color_pop(cx) {
            root.child(pop)
        } else {
            root
        };
        // The drop-line overlay (components.css
        // .op-drop-line-overlay: a 2px accent bar at the drop
        // edge). Coordinates are window-space bounds captured by
        // the target row's drag_move; the root view covers the
        // whole window, so absolute placement lines up.
        let root = if let Some((left, top, width)) = self.drop_line {
            root.child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top - 1.))
                    .w(px(width))
                    .h(px(2.))
                    .bg(accent(hue)),
            )
        } else {
            root
        };
        root.relative()
    }
}
fn main() {
    // Startup order mirrors the Tauri app (PREP.md §1.7 item 11):
    // migrate config first, then load it, then set up i18n and resolve
    // the osu! path.
    let config_dir = data_dir();
    config_store::migrate_to_data_dir(&config_dir, &legacy_config_dir());
    let mut cfg = config_store::load(&config_dir);
    i18n::init();
    if let Some(tag) = cfg.locale.clone() {
        i18n::set_locale(&tag);
    }
    if cfg.osu_path.is_none() {
        if let Some(detected) = osu_path::auto_detect() {
            cfg.osu_path = Some(detected);
            config_store::save(&config_dir, &cfg);
        }
    }
    let startup = Startup { config_dir, cfg };

    let app = Application::new().with_assets(assets::CompositeAssets);
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        // FlyingPan finding: the default font fallback renders CJK with a
        // faux-bold blur on Windows; pin the native CJK UI font.
        Theme::global_mut(cx).font_family = "Microsoft YaHei UI".into();

        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.spawn(async move |cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1140.), px(638.))),
                    titlebar: Some(TitlebarOptions {
                        // The real title stays set (taskbar / Alt+Tab
                        // show it), but the visible bar is self-drawn
                        // in render() to reproduce the original's
                        // custom titlebar; its drag area and caption
                        // buttons are client-side mouse handlers over
                        // native window messages (round 6).
                        title: Some(ui_text::text("app.title").into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(|cx| UseModeView::new(startup, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("failed to open main window");
        })
        .detach();
    });
}
