// Internationalization (i18n) core.
//
// Active locale resolution: app.js injects the user's persisted choice (from
// config.json via i18n.prime()) before the first render; if none is persisted,
// detect() guesses from navigator.language (mirrors the OS language). There IS
// an in-app language switcher in the toolbar; switching does NOT reload — it
// calls applyStatic() + a full re-render so all text updates in one frame.
// Fallback chain: active → 'zh-CN' → raw key.
//
// Locale dictionaries are loaded once at startup by app.js via the Rust
// `locales_list` command (which scans the bundled locales folder and returns
// { tag: dict } sorted by filename). app.js calls i18n.load(dicts) before the
// first render. To add a language: drop a new <tag>.json into the locales
// folder — the backend discovers it, no code/index.html changes needed.
(function () {
  // Locale registry from the single source src-tauri/shared/locales.json, loaded
  // by generated/locales.js before this script (see index.html). Carries the
  // supported tag set, the fallback tag, and the OS-language detect rules —
  // identical to the Rust backend's LOCALE_TAGS/LOCALE_FALLBACK/LOCALE_DETECT.
  const META = window.__LOCALES_META__ || { tags: [], fallback: 'zh-CN', detect: [] };
  const FALLBACK = META.fallback;

  // Display labels for the switcher dropdown. Each locale carries its own name
  // in a `_name` key inside its JSON; we read that. LOCALE_LABELS is just a
  // last-resort fallback for the raw tag if a file omits `_name`.
  const LOCALE_LABELS = {};

  // The loaded dictionaries: { tag: { ...nestedKeys } }. Populated by load().
  let dicts = {};
  // Ordered tag list as returned by the backend (folder/filename order).
  let orderedTags = [];

  function hasLocale(tag) {
    return !!dicts[tag];
  }

  // Called by app.js after fetching locales_list. Accepts the backend payload
  // { tags: [...], dicts: {...} } (preferred, carries folder order) OR a plain
  // { tag: dict } object.
  function load(payload) {
    if (!payload || typeof payload !== 'object') return;
    if (Array.isArray(payload.tags)) {
      orderedTags = payload.tags.slice();
    }
    const d = payload.dicts || payload;
    if (d && typeof d === 'object') {
      for (const tag of Object.keys(d)) {
        dicts[tag] = d[tag];
        // Also mirror to window.__LOCALES__ for non-t() access (e.g. easterEggs).
        window.__LOCALES__ = window.__LOCALES__ || {};
        window.__LOCALES__[tag] = d[tag];
      }
    }
  }

  // All currently registered locales, in folder/filename order from the backend.
  function available() {
    const tags = orderedTags.length ? orderedTags.slice() : Object.keys(dicts);
    if (tags.indexOf(FALLBACK) === -1) tags.unshift(FALLBACK);
    return tags;
  }

  function detect() {
    // No stored preference (app.js injects one via prime() if config has it) —
    // guess from the OS language. Rules come from META.detect (single source),
    // mirroring the Rust i18n::detect: first entry whose any prefix matches
    // starts_with wins (source order puts the specific zh-TW prefixes before
    // the bare "zh" → zh-CN rule), else FALLBACK.
    const raw = (navigator.language || navigator.userLanguage || FALLBACK).toLowerCase();
    for (const rule of META.detect) {
      if (rule.prefixes.some(p => raw.startsWith(p))) return rule.tag;
    }
    return FALLBACK;
  }

  let active = null; // resolved on first applyLocale()/t()

  function dictFor(tag) {
    return dicts[tag] || {};
  }

  function lookup(tag, key) {
    const parts = key.split('.');
    let cur = dictFor(tag);
    for (const p of parts) {
      cur = cur && cur[p];
      if (cur === undefined) break;
    }
    return cur;
  }

  function t(key, params) {
    if (active === null) active = detect();
    let s = lookup(active, key);
    if (s === undefined) s = lookup(FALLBACK, key);
    if (s === undefined) return key;
    if (params) {
      for (const k in params) {
        s = String(s).split('{' + k + '}').join(params[k]);
      }
    }
    return s;
  }

  function locale() {
    if (active === null) active = detect();
    return active;
  }

  function labelFor(tag) {
    // Prefer the language's own name declared inside its JSON (_name key).
    const d = dicts[tag];
    if (d && d._name) return d._name;
    return LOCALE_LABELS[tag] || tag;
  }

  // Apply the detected/chosen locale to static HTML, and set the active locale.
  // app.js calls this after load() and before the first render.
  function applyLocale() {
    if (active === null) active = detect();
    applyStatic();
  }

  // Re-render hook — set by app.js to a function that forces every subscribed
  // component + the current view to re-render (no reload).
  let _rerenderAll = null;
  function onRerender(fn) { _rerenderAll = fn; }

  // Seed the active locale from the persisted config value, before the first
  // t() call. Unlike setLocale, this does not translate, re-render, or persist
  // — it just sets the starting locale so detect()'s navigator guess doesn't
  // win when a stored preference exists. Called once by app.js during init.
  function prime(tag) {
    if (tag && hasLocale(tag)) active = tag;
  }

  // Switch and persist. No reload: translate static HTML, then trigger a full
  // re-render so all dynamically-rendered strings update together.
  function setLocale(tag) {
    if (tag === locale() || !hasLocale(tag)) return;
    active = tag;
    // Persist the choice to config.json (was previously localStorage).
    if (window.api && typeof window.api.prefsSetLocale === 'function') {
      window.api.prefsSetLocale(tag); // fire-and-forget
    }
    applyStatic();
    // Mirror the choice to the backend so Rust-produced strings (error
    // envelopes, apply warnings, OS notifications) follow the in-app language.
    if (window.api && typeof window.api.setLocale === 'function') {
      window.api.setLocale(tag); // fire-and-forget; UI switching must not wait
    }
    if (typeof _rerenderAll === 'function') _rerenderAll();
  }

  // Translate static HTML elements carrying data-i18n* attributes, and sync
  // <html lang> + <title>.
  function applyStatic() {
    if (active === null) active = detect();
    document.documentElement.setAttribute('lang', active);
    const nodes = document.querySelectorAll('[data-i18n]');
    for (const el of nodes) {
      const v = t(el.getAttribute('data-i18n'));
      if (v) el.textContent = v;
    }
    const titled = document.querySelectorAll('[data-i18n-title]');
    for (const el of titled) {
      const v = t(el.getAttribute('data-i18n-title'));
      if (v) el.title = v;
    }
    // Titles were (re)written into the native `title` attribute — hand them off
    // to the custom Tooltip so they live in data-tt and the native tooltip
    // never appears. migrateAll is a no-op before Tooltip.enable() ran.
    if (window.Tooltip && typeof window.Tooltip.migrateAll === 'function') {
      window.Tooltip.migrateAll();
    }
    const ph = document.querySelectorAll('[data-i18n-placeholder]');
    for (const el of ph) {
      const v = t(el.getAttribute('data-i18n-placeholder'));
      if (v) el.placeholder = v;
    }
    const docTitle = lookup(active, 'app.title') || lookup(FALLBACK, 'app.title');
    if (docTitle) document.title = docTitle;
  }

  window.i18n = { t, locale, prime, setLocale, applyLocale, applyStatic, load, available, labelFor, onRerender, FALLBACK };
})();
