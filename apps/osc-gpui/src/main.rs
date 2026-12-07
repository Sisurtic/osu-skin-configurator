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

mod ui_text;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, size, App, AppContext, Application, Bounds, Context, FontWeight, InteractiveElement,
    IntoElement, ParentElement, StatefulInteractiveElement, Styled, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use gpui_component::{
    button::{Button, ButtonVariants},
    scroll::ScrollableElement,
    Root, Theme, ThemeMode,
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

    fn walk(
        children: &Value,
        depth: usize,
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
                    let name = g["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| i18n::t("group.unnamed", &[]));
                    let slot = rows.len();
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
                    if !collapsed.contains(&id) {
                        let n = walk(&g["children"], depth + 1, groups, presets, collapsed, rows);
                        rows[slot].preset_count = n;
                        preset_count += n;
                    }
                }
                Some("preset") => {
                    let Some(p) = presets.get(&id) else { continue };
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
        &groups,
        &presets,
        collapsed,
        &mut rows,
    );
    rows
}

// ── Original palette (src/renderer/css/variables.css) ──────────────────
// The shell reproduces the Tauri UI's colours directly instead of using
// the gpui-component theme, so the two builds look the same. The accent
// hue is the CSS default (140°, osu!lazer green); per-skin accent hues
// are a later milestone.
const ACCENT_HUE: f32 = 140.;

fn hsl(h: f32, s: f32, l: f32) -> gpui::Hsla {
    gpui::hsla(h / 360., s / 100., l / 100., 1.)
}
fn hsla(h: f32, s: f32, l: f32, a: f32) -> gpui::Hsla {
    gpui::hsla(h / 360., s / 100., l / 100., a)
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
fn accent() -> gpui::Hsla {
    hsl(ACCENT_HUE, 60., 65.)
}
fn accent_bg() -> gpui::Hsla {
    hsla(ACCENT_HUE, 60., 65., 0.10)
}
fn danger() -> gpui::Hsla {
    hsl(0., 80., 65.)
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
}

impl UseModeView {
    fn new(startup: Startup, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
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
        };
        if let Some(osu_path) = this.cfg.osu_path.clone() {
            this.skins = skin_scanner::scan_skins(&osu_path);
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
        // Seed collapsed state from the stored group flags.
        self.collapsed = data["groups"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|g| g["collapsed"].as_bool() == Some(true))
                    .filter_map(|g| g["id"].as_i64())
                    .collect()
            })
            .unwrap_or_default();
        self.rows = build_rows(&data, &self.collapsed);
        self.skin_data = Some(data);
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

    fn rescan(&mut self, cx: &mut Context<Self>) {
        if let Some(osu_path) = self.cfg.osu_path.clone() {
            self.skins = skin_scanner::scan_skins(&osu_path);
            if let Some(name) = self.selected_skin.clone() {
                if self.skins.iter().any(|s| s.name == name) {
                    self.load_skin(&name);
                }
            }
            self.set_status(ui_text::text("toast.skinsRefreshed"), false);
        }
        cx.notify();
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
        if let Some(data) = &self.skin_data {
            self.rows = build_rows(data, &self.collapsed);
        }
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
}

impl gpui::Render for UseModeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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

        // ── global toolbar (original .toolbar: 48px, bg-secondary) ──
        let mut apply_btn = div()
            .id("apply-selected")
            .flex()
            .items_center()
            .gap_1p5()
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
            .child("▶")
            .child(apply_label);
        if apply_enabled {
            apply_btn = apply_btn
                .cursor_pointer()
                .hover(|el| el.bg(bg_hover()))
                .on_click(cx.listener(|this, _ev, _window, cx| this.apply_selected(cx)));
        } else {
            apply_btn = apply_btn.opacity(0.4);
        }

        let toolbar = div()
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
                // .toolbar__path: muted path text with a left separator.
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
                    .child(self.cfg.osu_path.clone().unwrap_or_default()),
            )
            .child(
                // Status feedback (original: toasts; here a toolbar line).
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
                Button::new("rescan-skins")
                    .ghost()
                    .label(ui_text::text("toolbar.rescanTitle"))
                    .on_click(cx.listener(|this, _ev, _window, cx| this.rescan(cx))),
            )
            .child(apply_btn);

        // ── sidebar (original .sidebar: 280px, bg-secondary) ──
        let mut skin_list = div().flex().flex_col().w_full().py_1();
        for (ix, skin) in self.skins.iter().enumerate() {
            let is_selected = self.selected_skin.as_deref() == Some(skin.name.as_str());
            let name = skin.name.clone();
            skin_list = skin_list.child(
                div()
                    .id(("skin-row", ix))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(34.))
                    .flex_none()
                    .overflow_hidden()
                    .px(px(10.))
                    .cursor_pointer()
                    .when(is_selected, |el| el.bg(accent_bg()).text_color(accent()))
                    .when(!is_selected, |el| {
                        el.text_color(text_secondary())
                            .hover(|el| el.bg(bg_hover()))
                    })
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.load_skin(&name);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(skin.name.clone()),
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
                    }),
            );
        }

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
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .px(px(14.))
                    .py(px(10.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_muted())
                    .child(format!(
                        "{} ({})",
                        ui_text::text("sidebar.skins").to_uppercase(),
                        self.skins.len()
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(skin_list),
            );

        // ── preset selector (original .preset-selector) ──
        let selector_header = div()
            .flex()
            .items_end()
            .justify_between()
            .gap_4()
            .flex_none()
            .px_4()
            .pt(px(24.))
            .pb(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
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

        let main_content: gpui::AnyElement = if self.selected_skin.is_none() {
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
        } else if self.rows.is_empty() {
            div()
                .flex()
                .flex_1()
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
                                .text_size(px(13.))
                                .text_color(text_secondary())
                                .child(ui_text::text("welcome.descSelect")),
                        ),
                )
                .into_any_element()
        } else {
            // Flat row list reproducing .preset-group / .preset-group__item:
            // group headers (caret + 10px label + [count] + accent
            // underline) and preset rows (radio + 12px name + shortcut
            // badge), each on its depth shade.
            let mut list = div().flex().flex_col().w_full().gap(px(2.));
            for (ix, row) in self.rows.iter().enumerate() {
                let indent = px(8. + row.depth as f32 * 24.);
                let shade = depth_shade(row.depth);
                match row.kind {
                    RowKind::Group => {
                        let gid = row.id;
                        let is_collapsed = self.collapsed.contains(&gid);
                        list = list.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_none()
                                .overflow_hidden()
                                .when(ix > 0, |el| el.mt(px(4.)))
                                .bg(shade)
                                .child(
                                    div()
                                        .id(("group-row", ix))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .h(px(28.))
                                        .flex_none()
                                        .overflow_hidden()
                                        .pl(indent)
                                        .pr_2()
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                                            this.toggle_group(gid, cx)
                                        }))
                                        .child(
                                            div()
                                                .flex_none()
                                                .w(px(14.))
                                                .text_size(px(10.))
                                                .text_color(text_muted())
                                                .child(if is_collapsed { "▸" } else { "▾" }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(10.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(text_muted())
                                                .child(row.name.to_uppercase()),
                                        )
                                        .when(row.preset_count > 0, |el| {
                                            el.child(
                                                div()
                                                    .flex_none()
                                                    .whitespace_nowrap()
                                                    .text_size(px(12.))
                                                    .text_color(text_muted())
                                                    .child(format!("[{}]", row.preset_count)),
                                            )
                                        })
                                        .when(!row.shortcut.is_empty(), |el| {
                                            el.child(
                                                div()
                                                    .flex_none()
                                                    .whitespace_nowrap()
                                                    .px(px(6.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(hsla(ACCENT_HUE + 20., 60., 65., 0.15))
                                                    .border_1()
                                                    .border_color(hsla(
                                                        ACCENT_HUE + 20.,
                                                        60.,
                                                        65.,
                                                        0.45,
                                                    ))
                                                    .text_size(px(10.))
                                                    .text_color(hsl(ACCENT_HUE + 20., 60., 75.))
                                                    .child(row.shortcut.clone()),
                                            )
                                        }),
                                )
                                .when(!is_collapsed, |el| {
                                    el.child(div().h(px(2.)).flex_none().bg(hsl(
                                        ACCENT_HUE + row.depth as f32 * 25.,
                                        60.,
                                        65.,
                                    )))
                                }),
                        );
                    }
                    RowKind::Preset => {
                        let pid = row.id;
                        let is_selected = self.selected_presets.contains(&pid);
                        list = list.child(
                            div()
                                .id(("preset-row", ix))
                                .flex()
                                .items_center()
                                .gap_2()
                                .h(px(28.))
                                .flex_none()
                                .overflow_hidden()
                                .ml(indent)
                                .mr_2()
                                .px_2()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .bg(shade)
                                .when(is_selected, |el| el.bg(accent_bg()))
                                .when(!is_selected, |el| el.hover(|s| s.bg(bg_hover())))
                                .on_click(cx.listener(move |this, _ev, _window, cx| {
                                    this.toggle_preset(pid, cx)
                                }))
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(16.))
                                        .rounded_full()
                                        .border_2()
                                        .border_color(border_color())
                                        .when(is_selected, |el| {
                                            el.bg(accent()).border_color(accent())
                                        }),
                                )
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
                                    el.child(
                                        div()
                                            .flex_none()
                                            .whitespace_nowrap()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(hsla(ACCENT_HUE + 20., 60., 65., 0.15))
                                            .border_1()
                                            .border_color(hsla(ACCENT_HUE + 20., 60., 65., 0.45))
                                            .text_size(px(10.))
                                            .text_color(hsl(ACCENT_HUE + 20., 60., 75.))
                                            .child(row.shortcut.clone()),
                                    )
                                }),
                        );
                    }
                }
            }
            div()
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .pl_4()
                        .pr(px(28.))
                        .pt(px(8.))
                        .pb(px(24.))
                        .child(list),
                )
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .text_color(text_primary())
            .child(toolbar)
            .child(
                div().flex().flex_1().min_h_0().child(sidebar).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(selector_header)
                        .child(main_content),
                ),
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

    let app = Application::new().with_assets(gpui_component_assets::Assets);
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
                        title: Some(ui_text::text("app.title").into()),
                        appears_transparent: false,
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
