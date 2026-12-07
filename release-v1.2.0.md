# Release v1.2.0

Relative to the v1.1.1 release. Covers all changes since the v1.1.1 version bump.

## Features

### Tint — new "色相偏移" (Hue Shift) blend mode
- **Hue Shift mode** added at the bottom of the HSL mode group. It works like a Photoshop Hue/Saturation adjustment layer: the pixel's own H/S/L are shifted by signed offsets, blended by the strength value (alpha).
  - Hue −180°..180°, Saturation −100%..100%, Lightness −100%..100%. Hue wraps; saturation/lightness clamp. The original pixel's S/L are otherwise preserved ("SB 用原来的").
  - When this mode is selected, clicking the color swatch opens a **new PS-style 4-slider picker** (Hue / Saturation / Lightness offsets + Opacity 0..100) instead of the normal palette picker.
- The hue-shift math is byte-identical across all three render paths: the WebGL live preview, the canvas2D fallback, and the Rust apply backend.

### Color picker
- **Tint-mode picker opacity is now 0..100** (display only; the stored alpha in the color string stays 0..255, so it remains the blend strength). The **ini** color picker is unchanged and still shows 0..255.

### Layer compositing editor (new "图层" tab)
- Stack multiple PNG layers into one composite output. Each layer has its own blend mode (full PS set incl. normal), opacity, exact toggle, and position (9-grid alignment + X/Y coordinates).
- **Canvas size** switchable per stack: bottom-layer size or max width × max height.
- **Per-layer properties flyout** (☰ button): opacity / 9-grid SVG alignment pad / coordinate X / coordinate Y. Wheel adjusts (1px normal, 10px shift).
- **Z-order** = list order (layers[0] = top). Drag to reorder; drag to delete zone. New layers appear at the top.
- **Composite preview** (canvas2D, centered fit). Rust `apply_layers` backend with pixel-vs-pixel blend compositing.
- Full action-category round-trip (fileLayers): store → save → load → apply → copy/paste.
- Apply dialog counts (groupLayer/itemLayer).
- **Per-layer tinting (Stage-1)**: each layer can carry a tint (solid-color blend or hue-shift), applied to that layer's own pixels before compositing. The tint pipeline (`apply_tint_stage1`) is shared with the standalone tint tab, so the two stay pixel-identical. No crop/darken — those remain tint-tab-only.
- **Layer view ↔ Tint view toggle**: the "图层视图 / 着色视图" button (or clicking the sub-list header) flips all rows between the normal columns (file / blend / exact) and the tint columns (file / swatch + tint-mode). The swatch opens the full tint picker (rgba for solid modes, PS adjust for hue-shift), so the 3 hue-shift sliders live in the picker — rows always stay 4 columns.
- **Right-click a layer toggles its tint** on/off; an accent edge marker shows tint state in both views. Tint mode list is unified with the tint tab (incl. `replace`); default mode `normal`.

### Editor infrastructure
- **Single-table refactor**: tint/file/ini/layer editors merged their header + body tables into one (thead+tbody). Auto layout (layer) or fixed layout (tint/file/ini) per table. Sticky thead with outline-based edge coverage. Shared `utils/edge-fade.js`.
- **Edge-fade overlays** repositioned below the sticky thead.
- **Esc selection** fixed: now correctly clears after add (was blocked by empty selection set + focusable target check).
- **Switching skins** clears selection (selectedPreset/group → null, multi-select cleared).
- **Shared `utils/tint-pipeline.js`**: the tint color math (tintCanvas, HSL helpers, GL tinted-source, MODE_GROUPS) extracted from tint-editor's private closure so the layer editor reuses it without duplicating ~250 lines of pixel math.

### Pan/zoom preview engine (tint + layer)
- **TintTransform pan/zoom engine** replaces the old scroll model for the tint preview: fit=containment, viewport-clamped panning, virtualized slicing (whole-tile culling), guide windowing at the viewport level. Layer editor isolated behind `#tab-tint` scoping.
- **Layer composite preview** gains a pan/zoom image viewer (same engine family) for inspecting the stacked output.

### Update flow
- **Update check opens the external browser** to the release page instead of an in-app download + exe-replace flow (the bundled downloader was removed).

### Per-skin theming & metadata
- **Per-skin accent hue**: each skin can set its own accent color via a new dialog (opened from the edit-mode "current skin" name). The whole UI recolors live as you drag a dashed hue strip (12° steps); `--accent-hue` is the single source of truth, every accent shade derives from it, and `applyAccent()` only sets that one variable. Persists in the skin's own `config.osp`.
- **Two custom text lines + a link URL** per skin, shown as a right-aligned card in the use-mode preset header. When a link is set, the whole card is clickable (opens in the external browser via `tauri-plugin-opener`); the card's vertical bar highlights on hover.
- **Row-activation source highlighting**: the option that fires an activation binding (the one the user picked) is now visually marked (accent hue −20°) alongside the activated target. Tracked by option key so nested-table rowKey drift can't drop the highlight.
- **Skin-name settings button**: the edit-mode current-skin name is now a clickable button (hover highlight) that opens the metadata dialog; overflow shows a title tooltip.

### Color system & UI polish
- **All colors centralized in variables.css** as hsl; derived accent hues (`--group-tag` +60°, `--shortcut` +20°, `--source` −20°) follow the per-skin hue. Semantic colors tuned for higher saturation so they stay distinct from accent even on hue collision.
- **Skin list / hover square corners**; current-skin header matches the editor tab-bar height (`--tab-height`); op-table selected rows keep an accent tint on hover (`--accent-bg-hover`) instead of wiping to gray.
- **Toolbar path click opens the folder picker directly** (the intermediate "path is set" settings screen was removed).
- **Edit-mode tab bar: wheel cycles tabs** when hovered, stops at edges.

### Per-skin color variables (new)
- **Color variables per skin**: define named color variables in a skin and reference them from tint / layer / picker color fields in var mode, instead of repeating raw color values.
  - Values **persist across variable CRUD**, and editors **follow renames** automatically; deleting or renaming a variable updates its references.
  - **Reference counts and a reference-details view** show exactly where each variable is used, with **jump navigation** from the details list to the referencing editor row.
  - Variables are resolved to concrete colors **at apply time**, so a preset keeps working with the skin's current variable values.
  - Var-mode selection state survives editor re-renders and nested-editor round-trips.

### Interaction sound effects (SFX)
- **Unified SFX layer** for UI interactions (tab switches, group open/close, selection, collapse, wheel adjustments, tint/layer toggles), preferring the **current skin's own sounds** when available and falling back to bundled files.
- **Toolbar volume control**: discrete dashed slider, plus mute; volume/mute persist in app prefs. Logo click plays the osu! heartbeat; apply plays success/fail chimes.
- **Audio source files** get an inline preview (waveform + duration) in the file editor.

### Image formats
- **JPEG support**: tint and layer apply paths decode `.jpg` sources and export by destination extension (`.jpg` → JPEG, quality 90); layer-editor thumbnails recognise JPG files.

### Selector, preview & shortcuts
- The **selected preset's preview stays visible after hover ends**.
- Sequence-frame **FPS dialog is shared** between create and edit flows.
- **Global hotkeys now also fire when this app itself is focused**, are disabled in edit mode, and foreground detection uses a targeted Win32 process query instead of a full process-table rescan.
- A **toast on startup** announces a newly found release.
- Op-table: clicking the only selected row deselects it.

### Storage
- `config.osp` storage migrated from JSON text to **SQLite** (bundled rusqlite), with ID compaction on save.


## Fixes
- presetDirty cleared when deleting the edited preset/group.
- Tab labels shortened (INI/文件/图像).
- Window minWidth bumped to 1140 so columns aren't crushed.
- **Layer transparent base** no longer tints translucent pixels black (alpha math fixed).
- **Layer dest path** normalized the same way as file-copy/tint (trailing-slash / case handling).
- **Layer re-source** opens in the layer's current source folder (was opening at root).
- **Apply dialog**: layer action counts fixed; duplicate preset/group now correctly located.
- **Color-picker trigger highlight** clears on internal close paths (Esc / outside-click) instead of sticking.
- **INI key cell**: shrunk the key-description font and added key/desc spacing so the two read as distinct.
- **Switching the osu! folder path now refreshes editors** (previously they kept showing the old path's skin data; the `osuPath` listener now resets `selectedSkin`, tripping the full clear branch).
- **Language switch no longer drops the selected skin** (`rerenderAll` re-fired `osuPath` unchanged → destructive reset ran; guarded with an equality check).
- **Language switch no longer reloads the skin list** — `rerenderAll` drops the `skins` re-fire and calls a new `SkinList.refreshLabels()` that updates only i18n text in place.
- **Skin metadata persistence**: `save_config` was hand-rolling the JSON and dropped the new `accentHue`/`customText1`/`customText2`/`skinLink` fields — now written; `scan_skin` no longer deletes `config.osp` when only metadata is set.
- **Sidebar divider**: removed the double 1px border between the current-skin header and presets (rendered as 2px).
- **Close button**: hover fill uses `--danger-important` (wins over decorum's injected `rgba(255,0,0,0.7) !important`); icon thickened via `-webkit-text-stroke` (icon fonts have no bold glyph).
- **Dropdown menu** (custom select overlay): switched to `position: fixed` so it anchors to the trigger's viewport coordinates exactly (no offset-parent drift, no titlebar offset); closes on ancestor scroll so it never desyncs from a scrolling trigger. Wheel cycling still stops at edges.
- **INI multi-select section sync**: editing one row's section dropdown now updates the others' visible labels. `applyToData` wrote `select.value` but the Dropdown trigger label listens for `change`, so the value landed in the store (and the "synced" toast fired) without the UI reflecting it — now dispatches `change` after writing.
- **Layer preview fit mode**: the canvas right edge was clipped at the container boundary. The 1px `border` + content-box drew outside `canvas.width`, which `fitScale` didn't account for; switched the border to `outline` (no layout space) so the edge is never clipped and no gap appears.
- **i18n**: "调色" → "着色" across the tint tab (heading, tag, stage label, 6 locales); layer tab gains tint/layer-view headers. Edit-mode tab bar now cycles on **Shift + wheel** (plain wheel scrolls).

## Refactor & Cleanup
- Shared `utils/edge-fade.js` (was inlined in 3 editors).
- Removed probe-based column-width pipelines (file-copy/ini) — single table + auto/fixed layout handles it.
- Sticky thead + drag auto-scroll in OpTable (container-level, 2× fade-height zones).
- **Operation lists migrated to CSS Grid** (`op-row`/`op-cell`), replacing the old `<table>` layout; toggle + row-highlight styles unified across editors.
- **Layer right-click tint toggle** no longer fires when the click lands on interactive controls inside the row.
- **Hue-shift preview base color** moved to the HSL 50%/50% midpoint so saturation/lightness offsets preview accurately.
- **Tint GL preview blur** fixed (double half-texel offset removed).
- **Preview preload IPC storm** fixed: an eviction-proof dispatched-paths set stops re-fetching every preset preview on each render.
- Color-variable values lost on CRUD / stale references after rename (see color variables above).
