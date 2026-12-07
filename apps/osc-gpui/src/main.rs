#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! osu! Skin Configurator — GPUI shell, milestone 1 (use mode only).
//!
//! Startup mirrors the Tauri app's boot order (PREP.md §1.7 item 11):
//! migrate config → load config → init i18n → resolve osu! path
//! (config value, else auto-detect) → scan skins → preselect last skin.
//!
//! Scope of this milestone: skin list, preset/group tree (read-only),
//! preset selection, apply (single / multiple / group) with text status
//! feedback. No edit mode, no image preview, no activation highlighting.

mod assets;
mod ui_text;
mod window_native;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, relative, size, svg, uniform_list, App, AppContext, Application, Bounds, Context,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Size, StatefulInteractiveElement, Styled,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    v_virtual_list, Root, Theme, ThemeMode,
};
use osc_core::skin_scanner::SkinInfo;
use osc_core::{config_store, i18n, osu_path, preset_applier, skin_scanner};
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

#[derive(Clone, Copy, PartialEq)]
enum RowKind {
    Group,
    Preset,
    /// Blank band reproducing the original's container spacing
    /// (`.preset-group__children` padding-top 4px / `.preset-group`
    /// margin-bottom 4px). `depth` carries the shade depth of the
    /// region the band belongs to, not a tree depth.
    Spacer,
}

#[derive(Clone)]
struct Row {
    kind: RowKind,
    depth: usize,
    id: i64,
    name: String,
    /// Groups only: `"table"` for table groups, `""` for plain groups.
    /// Not rendered yet — table groups get their checkbox-row rendering in
    /// a later milestone; the value is carried so the row model is complete.
    #[allow(dead_code)]
    group_kind: String,
    /// Groups only: the group carries its own actions. Not rendered in
    /// use mode (the original has no per-group apply entry); carried for
    /// the table-group milestone.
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
}

/// Flatten the scan_skin tree (rootChildren → groups/presets) into display
/// rows, honouring the collapsed set. Returns rows in display order.
fn build_rows(data: &Value, collapsed: &HashSet<i64>) -> Vec<Row> {
    let presets: HashMap<i64, &Value> = data["presets"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p["id"].as_i64().map(|id| (id, p)))
                .collect()
        })
        .unwrap_or_default();
    let groups: HashMap<i64, &Value> = data["groups"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|g| g["id"].as_i64().map(|id| (id, g)))
                .collect()
        })
        .unwrap_or_default();

    fn spacer(shade_depth: usize) -> Row {
        Row {
            kind: RowKind::Spacer,
            depth: shade_depth,
            id: 0,
            name: String::new(),
            group_kind: String::new(),
            has_actions: false,
            preset_count: 0,
            ini_count: 0,
            file_count: 0,
            shortcut: String::new(),
        }
    }

    // Returns the original's countAllPresets() value for this children
    // list: presets count 1; a subgroup contributes its own count, plus
    // 1 extra when it is a table group (it counts itself). Counting
    // always recurses (the original counts collapsed subtrees too);
    // rows are only emitted for the visible part of the tree.
    fn walk(
        children: &Value,
        depth: usize,
        visible: bool,
        groups: &HashMap<i64, &Value>,
        presets: &HashMap<i64, &Value>,
        collapsed: &HashSet<i64>,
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
                        rows.push(Row {
                            kind: RowKind::Group,
                            depth,
                            id,
                            name,
                            group_kind: g["type"].as_str().unwrap_or("").to_string(),
                            has_actions: g.get("actions").map(|a| !a.is_null()).unwrap_or(false),
                            preset_count: 0,
                            ini_count: 0,
                            file_count: 0,
                            shortcut: g["shortcut"].as_str().unwrap_or("").to_string(),
                        });
                        Some(rows.len() - 1)
                    } else {
                        None
                    };
                    let expanded = !collapsed.contains(&id);
                    if visible && expanded {
                        // .preset-group__children { padding-top: 4px }
                        rows.push(spacer(depth + 1));
                    }
                    let n = walk(
                        &g["children"],
                        depth + 1,
                        visible && expanded,
                        groups,
                        presets,
                        collapsed,
                        rows,
                    );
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
                        rows.push(Row {
                            kind: RowKind::Preset,
                            depth,
                            id,
                            name,
                            group_kind: String::new(),
                            has_actions: false,
                            preset_count: 0,
                            ini_count: p["skinIniCount"].as_u64().unwrap_or(0) as usize,
                            file_count: p["fileCopyCount"].as_u64().unwrap_or(0) as usize,
                            shortcut: p["meta"]["shortcut"].as_str().unwrap_or("").to_string(),
                        });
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
        &mut rows,
    );
    rows
}

/// Slot height of a display row. The preset list is virtualised
/// (`v_virtual_list`, round 4), so every row's height must be known
/// without measuring; these are exactly the heights the
/// pre-virtualisation flex column produced: spacer bands are the
/// original 4px container spacing, group headers are 29px plus the
/// 2px underline when expanded, preset and table-group rows are a
/// 30px row inside 1px of vertical padding.
fn row_height(row: &Row, collapsed: &HashSet<i64>) -> f32 {
    match row.kind {
        RowKind::Spacer => 4.,
        RowKind::Group if row.group_kind == "table" => 32.,
        RowKind::Group => {
            if collapsed.contains(&row.id) {
                29.
            } else {
                31.
            }
        }
        RowKind::Preset => 32.,
    }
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
fn accent(hue: f32) -> gpui::Hsla {
    hsl(hue, 60., 65.)
}
fn accent_bg(hue: f32) -> gpui::Hsla {
    hsla(hue, 60., 65., 0.10)
}
fn danger() -> gpui::Hsla {
    hsl(0., 80., 65.)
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
        let subscriptions =
            vec![
                cx.subscribe(&skin_search, |this, state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.skin_query = state.read(cx).value().to_string();
                        this.refilter();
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
            status: String::new(),
            status_is_error: false,
            accent_hue: DEFAULT_ACCENT_HUE,
            custom_text1: String::new(),
            custom_text2: String::new(),
            skin_search,
            skin_query: String::new(),
            filtered_skins: Vec::new(),
            row_sizes: Rc::new(Vec::new()),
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
                this.load_skin(&name);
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

    fn load_skin(&mut self, name: &str) {
        let Some(osu_path) = self.cfg.osu_path.clone() else {
            return;
        };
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
        // Seed collapsed state from the stored group flags. Table
        // groups always start collapsed: in the original their
        // expansion follows the activation state (not the collapsed
        // flag), which this milestone does not track yet.
        self.collapsed = data["groups"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|g| {
                        g["collapsed"].as_bool() == Some(true)
                            || g["type"].as_str() == Some("table")
                    })
                    .filter_map(|g| g["id"].as_i64())
                    .collect()
            })
            .unwrap_or_default();
        self.skin_data = Some(data);
        self.rebuild_rows();
        self.skin_path = Some(skin_path);
        self.selected_skin = Some(name.to_string());
        self.selected_presets.clear();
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
            Some(data) => build_rows(data, &self.collapsed),
            None => Vec::new(),
        };
        self.row_sizes = Rc::new(
            rows.iter()
                .map(|r| size(px(0.), px(row_height(r, &self.collapsed))))
                .collect(),
        );
        self.rows = rows;
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        if let Some(osu_path) = self.cfg.osu_path.clone() {
            self.skins = skin_scanner::scan_skins(&osu_path);
            self.refilter();
            if let Some(name) = self.selected_skin.clone() {
                if self.skins.iter().any(|s| s.name == name) {
                    self.load_skin(&name);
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
        cx.notify();
    }

    /// Escape layer 3 in the original (app.js): drop the skin
    /// selection and return to the welcome state, clearing last_skin.
    fn deselect_skin(&mut self, cx: &mut Context<Self>) {
        self.selected_skin = None;
        self.skin_path = None;
        self.skin_data = None;
        self.rebuild_rows();
        self.selected_presets.clear();
        self.custom_text1.clear();
        self.custom_text2.clear();
        self.accent_hue = DEFAULT_ACCENT_HUE;
        if self.cfg.last_skin.is_some() {
            self.cfg.last_skin = None;
            config_store::save(&self.config_dir, &self.cfg);
        }
        cx.notify();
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
        for id in ["refresh", "toggle-mode", "apply"] {
            if let Some(bound) = self.binding_for(id) {
                if Self::normalize_binding(&bound) == norm {
                    return Some(id);
                }
            }
        }
        None
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let search_focused = self
            .skin_search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        // Use-mode Escape is layered (app.js): clear the preset
        // selection first, then deselect the skin. While the search
        // input is focused, Escape keeps the input's own behaviour
        // (the original's focusable-target guard).
        if ev.keystroke.key == "escape" {
            if search_focused {
                return;
            }
            if !self.selected_presets.is_empty() {
                self.selected_presets.clear();
                cx.notify();
            } else if self.selected_skin.is_some() {
                self.deselect_skin(cx);
            }
            return;
        }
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
                    self.not_implemented(cx);
                }
            }
            _ => {}
        }
    }

    fn toggle_preset(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.selected_presets.insert(id) {
            self.selected_presets.remove(&id);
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

    /// Summarise an applier result Value into a status line.
    fn summarise(&mut self, result: &Value, multi: bool) {
        let ini = result["skinIniChanges"].as_u64().unwrap_or(0).to_string();
        let copy = result["filesCopied"].as_u64().unwrap_or(0).to_string();
        let del = result["filesDeleted"].as_u64().unwrap_or(0).to_string();
        let tint = result["filesTinted"].as_u64().unwrap_or(0).to_string();
        let warnings = result["warnings"].as_array().map(|a| a.len()).unwrap_or(0);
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

    fn apply_selected(&mut self, cx: &mut Context<Self>) {
        let Some(skin_path) = self.skin_path.clone() else {
            return;
        };
        if self.selected_presets.is_empty() {
            self.set_status(ui_text::text("toast.selectPresetFirst"), true);
            cx.notify();
            return;
        }
        let mut ids: Vec<i64> = self.selected_presets.iter().copied().collect();
        ids.sort_unstable();
        if ids.len() == 1 {
            match preset_applier::apply_preset(&skin_path, ids[0]) {
                Ok(result) => self.summarise(&result, false),
                Err(e) => self.set_status(
                    ui_text::text_with("apply.applyFailed", &[("msg", &e)]),
                    true,
                ),
            }
        } else {
            let result = preset_applier::apply_multiple_presets(&skin_path, &ids);
            self.summarise(&result, true);
        }
        cx.notify();
    }

    /// Kept for the table-group milestone; the original use mode has no
    /// per-group apply button (applying goes through the toolbar).
    #[allow(dead_code)]
    fn apply_group(&mut self, group_id: i64, cx: &mut Context<Self>) {
        let Some(skin_path) = self.skin_path.clone() else {
            return;
        };
        // Whole-group apply: the group's own actions plus all descendant
        // presets (own_actions_only = false), matching the Tauri use-mode
        // group apply.
        match preset_applier::apply_group(&skin_path, group_id, None, false) {
            Ok(result) => self.summarise(&result, true),
            Err(e) => self.set_status(
                ui_text::text_with("apply.applyFailed", &[("msg", &e)]),
                true,
            ),
        }
        cx.notify();
    }
    /// One skin row (36px — the skin list is a uniform_list, so
    /// every row must share one height). The body is the
    /// pre-virtualisation row rendering, unchanged.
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
                this.load_skin(&name);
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
                let expanded = !self.collapsed.contains(&gid);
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
                        .when(expanded, |el| el.bg(accent_bg(hue)))
                        .when(!expanded, |el| el.hover(|s| s.bg(bg_hover())))
                        .on_click(
                            cx.listener(move |this, _ev, _window, cx| this.toggle_group(gid, cx)),
                        )
                        .child(radio(expanded, hue))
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
                        .on_click(
                            cx.listener(move |this, _ev, _window, cx| this.toggle_preset(pid, cx)),
                        )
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
        let hue = self.accent_hue;
        let selected_count = self.selected_presets.len();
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
        // edit icon + label); edit mode is a later milestone — the
        // click reports that instead of doing nothing.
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
            .on_click(cx.listener(|this, _ev, _window, cx| this.not_implemented(cx)))
            .child(icon("edit", 14., text_primary()))
            .child(ui_text::text("mode.edit"));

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
                // padding 6px 10px.
                div()
                    .flex_none()
                    .m(px(8.))
                    .px(px(10.))
                    .py(px(6.))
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
                            // The original's total height is 32px:
                            // the 18px line box (12px font × the 1.5
                            // line-height inherited from body) + 6px×2
                            // padding + 1px×2 border. The wrapper
                            // above already provides the padding and
                            // border, so this root must be exactly the
                            // 18px line box. The component's own
                            // input_h (Size::Medium → h_8 = 32px) is
                            // the original's *total* height; applied
                            // as the content height it stacked the
                            // wrapper's 14px on top for 46px total
                            // (round-9 observation). A user height
                            // refines after the component's own (same
                            // refine_style order as the text_size
                            // above), so this one wins.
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

        // ── main area ──
        let main_area: gpui::AnyElement = if self.selected_skin.is_none() {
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
                        .child(
                            // .preset-preview-panel in its empty state:
                            // centred hint text. Hover previews are a
                            // later milestone.
                            div()
                                .w(relative(0.40))
                                .flex_none()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .p(px(20.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .line_height(relative(1.5))
                                                .text_color(text_muted())
                                                .child(ui_text::text("selector.hoverHint")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .line_height(relative(1.5))
                                                .text_color(text_muted())
                                                .child(ui_text::text("selector.hoverHint2")),
                                        )
                                        .child(div().h(px(20.)))
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .line_height(relative(1.5))
                                                .text_color(text_muted())
                                                .child(ui_text::text("selector.clickSelect")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .line_height(relative(1.5))
                                                .text_color(text_muted())
                                                .child(ui_text::text(
                                                    "selector.rightClickShortcut",
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .line_height(relative(1.5))
                                                .text_color(text_muted())
                                                .child(ui_text::text("selector.ctrlMulti")),
                                        ),
                                ),
                        ),
                )
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .text_color(text_primary())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev, window, cx| this.handle_key_down(ev, window, cx)))
            .child(titlebar)
            .child(toolbar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(main_area),
            )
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
