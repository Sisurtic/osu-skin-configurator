//! Composite asset source (same pattern as FlyingPan's
//! `ui/assets.rs`): the app's own icons — extracted from the original
//! Tauri UI's SVG sprite (`src/renderer/index.html`, symbols
//! `icon-lang` / `icon-volume-3` / `icon-keyboard` / `icon-palette` /
//! `icon-refresh` / `icon-play` / `icon-edit` / `icon-folder` /
//! `icon-file` / `icon-caret-down` / `icon-caret-right` /
//! `icon-image`) — are embedded from
//! `assets/icons/`; anything else falls back to the gpui-component
//! asset bundle.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icons/*"]
struct AppAssets;

pub(crate) struct CompositeAssets;

impl AssetSource for CompositeAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(file) = AppAssets::get(path) {
            return Ok(Some(file.data));
        }
        gpui_component_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out: Vec<SharedString> = AppAssets::iter()
            .filter(|p| p.starts_with(path))
            .map(|p| SharedString::from(p.into_owned()))
            .collect();
        if let Ok(mut fallback) = gpui_component_assets::Assets.list(path) {
            out.append(&mut fallback);
        }
        Ok(out)
    }
}
