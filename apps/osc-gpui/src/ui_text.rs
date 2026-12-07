//! UI string lookup for the GPUI shell.
//!
//! The dictionary data is the original renderer's locale JSON
//! (`src/renderer/js/locales/*.json` in the Tauri repo, copied into
//! `assets/locales/`), so every key is the same one the JS UI used
//! (`toolbar.apply`, `apply.appliedSingle`, …). Language *state* is owned
//! by osc-core's i18n module: the active tag comes from
//! `osc_core::i18n::current()`.
//!
//! This milestone ships dictionaries for English and Simplified Chinese
//! (the two the task requires); any other active locale, and any missing
//! key, falls back to English, then to the key itself — the same fallback
//! contract the renderer had. Porting the remaining four dictionaries is
//! a data-only change (drop the JSON files into `assets/locales/` and add
//! them to `DICTS` below).

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

static DICTS: OnceLock<HashMap<&'static str, Value>> = OnceLock::new();

fn dicts() -> &'static HashMap<&'static str, Value> {
    DICTS.get_or_init(|| {
        let mut m = HashMap::new();
        m.insert(
            "en",
            serde_json::from_str(include_str!("../assets/locales/en.json")).unwrap_or(Value::Null),
        );
        m.insert(
            "zh-CN",
            serde_json::from_str(include_str!("../assets/locales/zh-CN.json"))
                .unwrap_or(Value::Null),
        );
        m
    })
}

fn lookup(dict: &Value, key: &str) -> Option<String> {
    let mut cur = dict;
    for part in key.split('.') {
        cur = cur.get(part)?;
    }
    match cur {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Localised UI string for `key`, without placeholder substitution.
pub fn text(key: &str) -> String {
    let tag = osc_core::i18n::current();
    let dicts = dicts();
    if let Some(d) = dicts.get(tag) {
        if let Some(s) = lookup(d, key) {
            return s;
        }
    }
    if let Some(d) = dicts.get("en") {
        if let Some(s) = lookup(d, key) {
            return s;
        }
    }
    key.to_string()
}

/// Localised UI string with `{name}` placeholders replaced from `params`,
/// mirroring the renderer's substitution rules.
pub fn text_with(key: &str, params: &[(&str, &str)]) -> String {
    let mut s = text(key);
    for (name, value) in params {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}
