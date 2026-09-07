// App bootstrap — initializes everything and manages view navigation
(function () {
  const toolbarPath = document.getElementById('toolbar-path');
  const btnSettings = document.getElementById('btn-settings');
  const btnVars = document.getElementById('btn-vars');
  const btnRescan = document.getElementById('btn-rescan');

  const btnApplyPreset = document.getElementById('btn-apply-preset');
  const btnToggleMode = document.getElementById('btn-toggle-mode');

  const viewWelcome = document.getElementById('view-welcome');
  const viewEditor = document.getElementById('view-editor');
  const viewSelector = document.getElementById('view-selector');

  // Apply success/fail chime. NOTE: Toast.show now plays a notification sound
  // per type automatically, so the apply path no longer needs to call this —
  // the success/warning/error toasts already cover it. Retained as a
  // compatibility entry point in case an external caller still uses it.
  function playApplySound(ok) {
    if (window.Sfx) Sfx.play(ok ? 'notify-success' : 'notify-error');
  }
  window.playApplySound = playApplySound;

  // ── Color-variable reference counts ──
  // Module-scope per-skin cache for the `color_vars_ref_counts` IPC (one backend
  // pass over every preset's + group's actions). Mirrors ColorVarCache's pattern:
  // per-skin, invalidated on any change that rewrites preset/group blobs.
  //
  // Why module scope: it's read by BOTH the toolbar manager (showVarsDialog) and
  // warmed eagerly at skin load. Keeping it in the dialog closure meant (a) the
  // warmup couldn't populate it, and (b) save-preset / duplicate / delete /
  // in-picker rename+delete — which change ref counts from other components —
  // could never invalidate it. Centralized invalidation (state.on('presets') +
  // ColorVarCache.subscribe) covers all mutation paths from one place.
  let _refCountsCache = null;   // { skin, map, details } | null
  // One active ColorVarCache subscription per skin (var CRUD → invalidate). Held
  // module-scope so switching skins unsubscribes the previous skin's listener.
  let _refCountsUnsub = null;
  let _refCountsSkin = null;

  async function buildRefCounts() {
    const skin = state.get('selectedSkin');
    if (_refCountsCache && _refCountsCache.skin === skin) return _refCountsCache.map;
    if (!skin) return new Map();
    // Counts + details share one cold pass (both walk every actions blob
    // backend-side; fetching them together keeps it one cache lifetime).
    const [rc, rd] = await Promise.all([api.colorVarsRefCounts(skin), api.colorVarsRefDetails(skin)]);
    const obj = (rc && rc.success && rc.data && typeof rc.data === 'object') ? rc.data : {};
    const det = (rd && rd.success && rd.data && typeof rd.data === 'object') ? rd.data : {};
    const m = new Map();
    for (const k of Object.keys(obj)) m.set(k, obj[k]);
    const d = new Map();
    for (const k of Object.keys(det)) d.set(k, det[k]);
    _refCountsCache = { skin, map: m, details: d };
    return m;
  }

  // Per-ref tooltip lines for the manager's "N references" badges: Map<
  // "kind:name", { o, s, r, nav }[] > from the backend walker. Populated by
  // buildRefCounts' cold pass; call that first (reload() already does).
  async function buildRefDetails() {
    await buildRefCounts();
    return _refCountsCache ? _refCountsCache.details : new Map();
  }

  function invalidateRefCounts(skin) {
    if (!skin || (_refCountsCache && _refCountsCache.skin === skin)) _refCountsCache = null;
  }

  // Eagerly warm the variable list + ref-count map right after a skin's presets
  // load, so the toolbar manager and the use-mode preview editor are both
  // instant on first open. Fire-and-forget — the scan + enter animation occupy
  // this moment; this hides the one-time cost here instead of on first access.
  function warmColorVars(skin) {
    if (!skin) return;
    window.ColorVarCache.getMap(skin);   // populates the var-list cache
    buildRefCounts();                    // populates the ref-count map
  }

  function switchView(viewId) {
    [viewWelcome, viewEditor, viewSelector].forEach(v => {
      if (v) v.classList.remove('view--active');
    });
    const target = document.getElementById(`view-${viewId}`);
    if (target) target.classList.add('view--active');
    state.set('currentView', viewId);
  }

  // ── Mode-switch animation (use ↔ edit) ──
  // While true, sidebar section display is owned here; skin-list/preset-list/
  // updateSkinHeader skip their own display toggles.
  let modeTransitioning = false;
  const ALL_MODE_ANIM = [
    'mode-anim--exit-left', 'mode-anim--enter-right',
    'mode-anim--exit-right', 'mode-anim--enter-left',
    'mode-anim--exit-up', 'mode-anim--enter-down',
    'mode-anim--fade-out', 'mode-anim--fade-in',
  ];
  const MODE_PHASE = 200; // matches --mode-anim-dur (0.2s)
  const MODE_GAP = 40;
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  function clearAnim(el) { if (el) el.classList.remove(...ALL_MODE_ANIM); }
  function addAnim(el, cls) {
    if (!el) return;
    el.classList.remove(...ALL_MODE_ANIM);
    void el.offsetWidth;            // restart the animation
    el.classList.add(cls);
  }

  async function animateModeSwitch(newMode) {
    if (modeTransitioning) return;
    modeTransitioning = true;
    window._modeTransitioning = true;
    if (btnToggleMode) btnToggleMode.disabled = true;
    const toEdit = newMode === 'edit';
    const useLayer = document.getElementById('sidebar-layer-use');
    const editLayer = document.getElementById('sidebar-layer-edit');
    const viewSelector = document.getElementById('view-selector');
    const viewEditor = document.getElementById('view-editor');

    // Layer transition via keyframe animation classes (reliable start state,
    // unlike transitions). enterAnim plays the enter keyframe and ends with the
    // --active class so the layer stays visible.
    const LAYER_ANIM = ['sidebar__layer--enter-right', 'sidebar__layer--enter-left',
      'sidebar__layer--exit-left', 'sidebar__layer--exit-right'];
    function clearLayerAnim(el) { if (el) el.classList.remove(...LAYER_ANIM); }
    function layerAnim(el, cls) {
      if (!el) return;
      el.classList.remove(...LAYER_ANIM);
      void el.offsetWidth;
      el.classList.add(cls);
    }
    function enterLayer(el, cls) {
      if (!el) return;
      layerAnim(el, cls);
      setTimeout(() => { el.classList.add('sidebar__layer--active'); }, MODE_PHASE);
    }
    function exitLayer(el, cls) {
      if (!el) return;
      layerAnim(el, cls);
      // After the exit animation, hide via removing --active (the keyframe's
      // `both` fill holds opacity:0 until then).
      setTimeout(() => { el.classList.remove('sidebar__layer--active'); }, MODE_PHASE);
    }

    try {
      // Dismiss any tooltip before the mode-switch animation starts, so it
      // doesn't linger over the exiting layer.
      if (window.Tooltip) Tooltip.hide();
      if (toEdit) {
        // use → edit: use-layer exits left + selector fades out (parallel);
        // AFTER they're gone, flip the mode (which fills the edit-layer + editor),
        // then animate the edit-layer in from the right + tabs down + content in.
        addAnim(viewSelector, 'mode-anim--fade-out');
        exitLayer(useLayer, 'sidebar__layer--exit-left');
        await sleep(MODE_PHASE);
        state.set('appMode', 'edit');   // fills edit-layer content + rebuilds editor
        enterLayer(editLayer, 'sidebar__layer--enter-right');
        const editorTabs = viewEditor?.querySelector('.tabs');
        const activeContent = viewEditor?.querySelector('.tab-content--active');
        addAnim(editorTabs, 'mode-anim--enter-down');
        addAnim(activeContent, 'mode-anim--fade-in');
        await sleep(MODE_PHASE);
      } else {
        // edit → use: edit-layer exits right + tabs up + content fades (parallel);
        // AFTER they're gone, flip the mode (fills the use-layer skin list),
        // then animate the use-layer in from the left + selector fades in.
        const editorTabs = viewEditor?.querySelector('.tabs');
        const activeContent = viewEditor?.querySelector('.tab-content--active');
        addAnim(editorTabs, 'mode-anim--exit-up');
        addAnim(activeContent, 'mode-anim--fade-out');
        exitLayer(editLayer, 'sidebar__layer--exit-right');
        await sleep(MODE_PHASE);
        state.set('appMode', 'use');    // fills use-layer skin list
        enterLayer(useLayer, 'sidebar__layer--enter-left');
        addAnim(viewSelector, 'mode-anim--fade-in');
        await sleep(MODE_PHASE);
      }
      // Cleanup animation classes.
      [viewSelector,
       viewEditor?.querySelector('.tabs'),
       viewEditor?.querySelector('.tab-content--active')].forEach(clearAnim);
      [useLayer, editLayer].forEach(clearLayerAnim);
    } finally {
      modeTransitioning = false;
      window._modeTransitioning = false;
      if (btnToggleMode) btnToggleMode.disabled = false;
    }
  }

  // Set which sidebar layer is active for a mode (called on init + appMode change).
  function setSidebarLayer(mode) {
    const useLayer = document.getElementById('sidebar-layer-use');
    const editLayer = document.getElementById('sidebar-layer-edit');
    const edit = mode === 'edit';
    if (useLayer) useLayer.classList.toggle('sidebar__layer--active', !edit);
    if (editLayer) editLayer.classList.toggle('sidebar__layer--active', edit);
  }

  // ── Init sequence ──

  async function init() {
    state.set('_initializing', true);

    // Disable the browser/webview native input-history autofill for every text
    // input/textarea (existing + dynamically created).
    const disableAutofill = (root) => {
      root.querySelectorAll('input[type="text"], input:not([type]), textarea, input[type="search"]').forEach(el => {
        el.setAttribute('autocomplete', 'off');
        el.setAttribute('spellcheck', 'false');
      });
    };
    disableAutofill(document);
    // Remove ALL non-editor elements from the Tab sequence — only the editor
    // (#view-editor), modal dialogs, and shortcut recorder retain Tab cycling.
    const isTabExcluded = (el) =>
      el.closest('#view-editor') || el.closest('.modal-overlay') || el.closest('#shortcut-recorder');
    // Window-control buttons injected by tauri-plugin-decorum (.decorum-tb-btn)
    // must not retain focus after click — same convention as the toolbar buttons
    // (tabindex=-1 alone doesn't stop mouse-click focus in WebView2).
    const bindNoFocus = (el) => {
      if (!isTabExcluded(el)) el.setAttribute('tabindex', '-1');
      if (el.classList.contains('decorum-tb-btn') && !el._noFocusBound) {
        el._noFocusBound = true;
        el.addEventListener('click', () => el.blur());
      }
    };
    const TABBLE = 'button, a, input, select, textarea, [tabindex="0"], .decorum-tb-btn';
    const processAdded = (n) => {
      if (n.matches && n.matches(TABBLE)) bindNoFocus(n);
      if (n.querySelectorAll) n.querySelectorAll(TABBLE).forEach(bindNoFocus);
    };
    // tauri-plugin-decorum's controls.js appends its window-control buttons on
    // every "decorum-page-load" event with no idempotency check, so a repeated
    // page-load (webview reload/reconnect) duplicates them. Drop any
    // #decorum-tb-* button beyond the first of each id.
    const seenDecorumIds = new Set();
    const dedupeDecorumBtns = (root) => {
      const btns = (root.matches && root.matches('button.decorum-tb-btn[id]') ? [root] : [])
        .concat(root.querySelectorAll ? [...root.querySelectorAll('button.decorum-tb-btn[id]')] : []);
      for (const btn of btns) {
        if (seenDecorumIds.has(btn.id)) btn.remove();
        else seenDecorumIds.add(btn.id);
      }
    };
    document.querySelectorAll(TABBLE).forEach(bindNoFocus);
    dedupeDecorumBtns(document.querySelector('[data-tauri-decorum-tb]') || document.body);
    if (typeof MutationObserver !== 'undefined') {
      new MutationObserver(muts => {
        for (const m of muts) m.addedNodes.forEach(n => {
          if (n.nodeType !== 1) return;
          if (n.matches && n.matches('input,textarea')) disableAutofill(n.parentElement || document);
          else if (n.querySelectorAll) disableAutofill(n);
          processAdded(n);
          dedupeDecorumBtns(n);
        });
      }).observe(document.body, { childList: true, subtree: true });
    }

    // Reveal the window now that the webview has loaded (window starts hidden
    // in tauri.conf.json to avoid a white frame before WebView2 paints).
    try {
      const T = window.__TAURI__;
      if (T && T.window) T.window.getCurrentWindow().show();
    } catch (_) { /* ignore — window may already be visible */ }

    // Load locale dictionaries from the backend (auto-discovered from the
    // bundled locales folder), then apply the active locale to static HTML.
    try {
      const locRes = await api.listLocales();
      if (locRes && locRes.success && locRes.data) i18n.load(locRes.data);
    } catch (_) { /* fall back to keys/raw */ }

    // One-time migration: move prefs previously held in WebView2 localStorage
    // into config.json. Idempotent — each item only moves when config has no
    // value yet but localStorage does. Must run before the locale/colors reads
    // below so the migrated values are in place.
    await migrateLegacyPrefs();

    // Seed the active locale from the persisted config value before the first
    // t() call (applyLocale), so the stored language wins over detect()'s
    // navigator guess. Also mirror it to the backend's in-memory language.
    try {
      const r = await api.prefsGetLocale();
      if (r && r.success && r.data && i18n.hasLocale(r.data)) {
        i18n.prime(r.data);
        await api.setLocale(r.data);
      }
    } catch (_) { /* ignore — detect() falls back to navigator */ }

    // Seed the color picker's user-palette cache from config before any picker
    // opens (the picker reads it synchronously).
    try {
      const cr = await api.prefsGetUserColors();
      if (cr && cr.success && Array.isArray(cr.data) && window.ColorPicker) {
        window.ColorPicker.setUserColors(cr.data);
      }
    } catch (_) { /* ignore — empty palette is fine */ }

    // Seed the audio manager from the persisted volume + muted before any sound
    // can play, then sync the toolbar icon/slider to match.
    try {
      const vr = await api.prefsGetVolume();
      const mr = await api.prefsGetAudioMuted();
      const v = (vr && vr.success && typeof vr.data === 'number') ? vr.data : 70;
      const m = (mr && mr.success && typeof mr.data === 'boolean') ? mr.data : false;
      AudioMgr.init(v, m);
    } catch (_) { AudioMgr.init(70, false); }
    syncVolumeUI();

    // Warm ALL SFX buffers so the FIRST interaction isn't silent (a first play
    // kicks off an async decode and plays nothing that round). check-off in
    // particular may first fire on the mute toggle.
    if (window.Sfx) {
      Sfx.preload();
    }

    i18n.applyLocale();

    // Activate the global custom tooltip (delegated; covers all current and
    // future elements with a `title` attribute, replacing native tooltips).
    if (window.Tooltip) Tooltip.enable();

    // Register the full re-render hook so language switches update everything
    // in one frame (no reload).
    i18n.onRerender(rerenderAll);

    try {
      state.set('appMode', 'use');

      api.onOpenOspFile((skinName) => {
        state.set('selectedSkin', skinName);
        state.set('appMode', 'use');
      });

      // Global shortcut applied a preset from outside the window — image files
      // may have changed, so drop all cached images, show a toast + play a sound.
      api.onGlobalShortcutApplied((payload) => {
        if (typeof window.invalidateImageCaches === 'function') window.invalidateImageCaches();
        const p = payload && payload.payload ? payload.payload : payload;
        const ini = p.ini || 0, files = p.files || 0, tints = p.tints || 0;
        if (ini > 0 || files > 0 || tints > 0) {
          const parts = [];
          if (ini > 0) parts.push(`${i18n.t('apply.groupIni')}×${ini}`);
          if (files > 0) parts.push(`${i18n.t('apply.groupFile')}×${files}`);
          if (tints > 0) parts.push(`${i18n.t('apply.groupTint')}×${tints}`);
          const sum = parts.join(' ');
          Toast.success(`${i18n.t('apply.appliedPrefix')}<span style="font-size:11px;color:var(--text-muted)">[${sum}]</span>`);
        } else if (p.warnings > 0) {
          Toast.warning(i18n.t('apply.applyFailed', { msg: '' }));
        }
      });

      // Parallelize independent IPC calls to cut cold-start wait — these fan
      // out together instead of awaiting one-by-one.
      const [versionResult, shortcutsResult, pathResult, openFileResult] = await Promise.all([
        api.getAppVersion(),
        api.loadShortcuts(),
        api.getOsuPath(),
        api.getOpenFileArg(),
      ]);

      if (versionResult.success && versionResult.data) {
        // Version now lives in the About dialog (titlebar shows window controls).
        const versionEl = document.getElementById('info-version');
        if (versionEl) versionEl.textContent = 'v' + versionResult.data;
      }

      // Non-blocking update check — fire and forget so cold start is never
      // delayed by a network round-trip. Fails silent offline. announce=true
      // pops an info toast on the startup check only (the info-dialog's manual
      // re-check relies on the dot alone).
      if (window.UpdateCheck) UpdateCheck.check({ announce: true }).catch(() => {});

      if (shortcutsResult.success && shortcutsResult.data) {
        let data = shortcutsResult.data;
        // First launch (or legacy empty config): seed config.json with the full
        // default shortcut set so the stored bindings are a complete source of
        // truth, then persist immediately.
        const isEmpty = !data || (typeof data === 'object' && Object.keys(data).length === 0);
        if (isEmpty && window.Shortcuts && typeof window.Shortcuts.defaultBindings === 'function') {
          data = window.Shortcuts.defaultBindings();
          try { await api.saveShortcuts(data); } catch (_) { /* best-effort */ }
        }
        Shortcuts.init(data);
        state.set('shortcutBindings', data);
      }

      toolbarPath.style.cursor = 'pointer';
      toolbarPath.title = i18n.t('app.clickToSetPath');
      toolbarPath.addEventListener('click', async () => {
        // Open the folder picker directly — no intermediate "path set" screen.
        const result = await api.browseForOsuPath();
        if (result.success && result.data) {
          await api.setOsuPath(result.data);
          state.set('osuPath', result.data);
          if (window.Toast) Toast.success(i18n.t('settings.pathSetShort'));
        }
      });

      // 1. osu! path
      if (pathResult.success && pathResult.data) {
        state.set('osuPath', pathResult.data);
        toolbarPath.textContent = pathResult.data;
      } else {
        const detectResult = await api.autoDetectOsuPath();
        if (detectResult.success && detectResult.data) {
          await api.setOsuPath(detectResult.data);
          state.set('osuPath', detectResult.data);
          toolbarPath.textContent = detectResult.data;
        } else {
          toolbarPath.textContent = i18n.t('app.pathUnsetClickHint');
        }
      }

      // 2. If osu! path is set, scan skins
      const osuPath = state.get('osuPath');
      if (osuPath) {
        await scanSkins();
      }

      // 3. Restore last skin (openFileArg takes priority; it was fetched above)
      const openFileSkin = (openFileResult && openFileResult.success) ? openFileResult.data : null;
      if (openFileSkin) {
        state.set('selectedSkin', openFileSkin);
        state.set('appMode', 'use');
      } else if (!state.get('selectedSkin')) {
        const lastSkinResult = await api.getLastSkin();
        if (lastSkinResult.success && lastSkinResult.data) {
          const skins = state.get('skins') || [];
          if (skins.some(s => s.name === lastSkinResult.data)) {
            state.set('selectedSkin', lastSkinResult.data);
          }
        }
      }

      // 4. Load preset data
      const skin = state.get('selectedSkin');
      if (skin) {
        const presetsResult = await api.scanPresets(skin);
        if (presetsResult.success) {
          state.setMultiple({
            presets: presetsResult.data.presets,
            groups: presetsResult.data.groups,
            rootChildren: presetsResult.data.rootChildren || [],
            tableExpandedChildren: presetsResult.data.tableExpandedChildren || {},
            tableRowSelection: presetsResult.data.tableRowSelection || {},
            tableActivations: presetsResult.data.tableActivations || {},
            skinMeta: {
              accentHue: presetsResult.data.accentHue ?? null,
              customText1: presetsResult.data.customText1 || '',
              customText2: presetsResult.data.customText2 || '',
              skinLink: presetsResult.data.skinLink || '',
            },
          });
          if (typeof window.applyAccent === 'function') window.applyAccent(presetsResult.data.accentHue ?? null);
          // Initial load mirrors the selectedSkin listener: subscribe this
          // skin's var-CRUD → ref-counts invalidation, then warm the shared
          // color-var resources so the first open is instant.
          if (_refCountsUnsub) { _refCountsUnsub(); _refCountsUnsub = null; }
          _refCountsSkin = skin;
          _refCountsUnsub = window.ColorVarCache.subscribe(skin, () => {
            invalidateRefCounts(skin);
          });
          warmColorVars(skin);
        }
      }
    } catch (err) {
      if (window.Toast && typeof window.Toast.error === 'function') {
        window.Toast.error(i18n.t('app.initFailed', { msg: (err && (err.message || String(err)) || i18n.t('app.unknownError')) }));
      }
    } finally {
      state.set('_initializing', false);
      renderCurrentView();
      setSidebarLayer(state.get('appMode'));
      // Defer the fade-in to the next frame so renderCurrentView's layout
      // settles before transitioning opacity (avoids a flash of reflowed content).
      requestAnimationFrame(() => requestAnimationFrame(async () => {
        document.body.classList.add('is-ready');
        // Equivalent to the language-switch path: after layout has settled
        // (container has a real width), re-render once so layoutColumns in the
        // INI / file-move editors applies column widths correctly on the very
        // first view — no need to resize/switch presets first.
        rerenderAll();
        // Now that the body is visible, replay the skin-list staggered enter
        // (the initial render happened while body was opacity:0, masked by
        // the body fade-in). Defer one frame so rerenderAll's DOM settles first.
        requestAnimationFrame(() => {
          if (window.SkinList && typeof window.SkinList.replayEnter === 'function') {
            window.SkinList.replayEnter();
          }
        });

        // Startup warning: applying a preset strips skin.ini comments. Shown
        // every launch unless the user picked "don't show again" (persisted to
        // config.json via the mute flag).
        try {
          const r = await api.prefsGetMuteIniWarn();
          if (!r || !r.success || !r.data) showIniCommentWarning();
        } catch (_) { /* ignore */ }
      }));
    }
  }

  // One-time migration of prefs that previously lived in WebView2 localStorage
  // into config.json. Each item moves only when config has no value yet (the
  // serde default) but a legacy localStorage key is present — so this is
  // idempotent across launches and a no-op for fresh installs.
  async function migrateLegacyPrefs() {
    if (typeof localStorage === 'undefined') return;
    const safeGet = (k) => { try { return localStorage.getItem(k); } catch (_) { return null; } };
    const safeRemove = (k) => { try { localStorage.removeItem(k); } catch (_) {} };

    // Locale: only migrate when config has none and a legacy tag exists.
    try {
      const cur = await api.prefsGetLocale();
      if (cur && cur.success && !cur.data) {
        const legacy = safeGet('osc-locale');
        if (legacy) {
          await api.prefsSetLocale(legacy);
          safeRemove('osc-locale');
        }
      }
    } catch (_) { /* ignore */ }

    // INI warning mute flag: migrate the old '1' sentinel.
    try {
      const cur = await api.prefsGetMuteIniWarn();
      if (cur && cur.success && !cur.data) {
        if (safeGet('ini-comment-warn-dismissed') === '1') {
          await api.prefsSetMuteIniWarn(true);
          safeRemove('ini-comment-warn-dismissed');
        }
      }
    } catch (_) { /* ignore */ }

    // User color palette: migrate any non-empty saved array.
    try {
      const cur = await api.prefsGetUserColors();
      if (cur && cur.success && Array.isArray(cur.data) && cur.data.length === 0) {
        const raw = safeGet('osu-skin-configurator/user-colors');
        if (raw) {
          let arr = null;
          try { arr = JSON.parse(raw); } catch (_) { arr = null; }
          if (Array.isArray(arr) && arr.length > 0) {
            await api.prefsSetUserColors(arr);
            safeRemove('osu-skin-configurator/user-colors');
          }
        }
      }
    } catch (_) { /* ignore */ }
  }

  async function showIniCommentWarning() {
    const msg = i18n.t('warn.iniCommentLoss');
    if (!msg || msg === 'warn.iniCommentLoss') return;
    try {
      const choice = await ApplyDialog.showConfirmDialog(msg, [
        { label: i18n.t('dialog.iKnow'), cls: 'btn--primary', value: 'ok' },
        { label: i18n.t('dialog.dontShowAgain'), cls: 'btn--secondary', value: 'mute' },
      ], true);
      // Only "don't show again" permanently mutes; "I know" dismisses for this
      // launch and the warning reappears next startup.
      if (choice === 'mute') {
        try { await api.prefsSetMuteIniWarn(true); } catch (_) { /* ignore */ }
      }
    } catch (_) { /* ignore */ }
  }

  // Force every component to re-render (used after a language switch so all
  // dynamically-rendered text updates in one frame, without a reload).
  //
  // IMPORTANT: we deliberately do NOT re-fire `selectedPreset` or `appMode`.
  // Those listeners reload the preset from disk and would discard unsaved form
  // edits. Instead we re-render the current view (PresetEditor.render reads
  // from in-memory editData, so form values are preserved; only labels
  // re-translate) and re-fire only display-only keys.
  function rerenderAll() {
    // Any visible tooltip anchors into DOM that's about to be rebuilt — clear
    // it first so it never dangles over stale content (mode switch, view swap,
    // preset/skin change all flow through here).
    if (window.Tooltip) Tooltip.hide();
    i18n.applyStatic();
    const keys = ['osuPath', 'presetDirty', 'activePresets', 'activeTableGroups',
                  'presets', 'groups', 'rootChildren'];
    const updates = {};
    for (const k of keys) {
      const v = state.get(k);
      updates[k] = Array.isArray(v) ? [...v]
        : (v && typeof v === 'object') ? { ...v }
        : v;
    }
    state.setMultiple(updates);
    renderCurrentView();
    // Re-apply locale to toolbar button labels (mode + apply) which aren't
    // covered by state subscriptions.
    updateModeButton();
    updateToolbarButtons();
    // Skin list: refresh only i18n labels in place — don't rebuild the DOM
    // (a full SkinList.render would visibly reload the list).
    if (window.SkinList && typeof window.SkinList.refreshLabels === 'function') {
      window.SkinList.refreshLabels();
    }
  }

  async function scanSkins() {
    const result = await api.scanSkins();
    if (result.success) {
      state.set('skins', result.data);
    }
  }

  function renderCurrentView() {
    if (state.get('_initializing')) return;

    const osuPath = state.get('osuPath');
    const selectedSkin = state.get('selectedSkin');
    const selectedPreset = state.get('selectedPreset');
    const appMode = state.get('appMode');

    updateWelcomeContent(osuPath);

    if (!osuPath) {
      switchView('welcome');
      playEnterAnim(viewWelcome, 'main-content--enter');
      ensureSkinListRendered();
      return;
    }

    if (appMode === 'edit') {
      if (selectedPreset || selectedSkin) {
        // With a skin selected, show the editor view even when no preset is
        // chosen — the editor renders its empty/hint state in that case.
        switchView('editor');
        if (window.PresetEditor && typeof window.PresetEditor.render === 'function') {
          window.PresetEditor.render();
        }
      } else {
        switchView('welcome');
        playEnterAnim(viewWelcome, 'main-content--enter');
      }
    } else {
      ensureSkinListRendered();
      if (selectedSkin) {
        switchView('selector');
        PresetSelector.render();
      } else {
        switchView('welcome');
        playEnterAnim(viewWelcome, 'main-content--enter');
      }
    }

    updateSkinHeader();
  }

  function ensureSkinListRendered() {
    if (window.SkinList && typeof window.SkinList.render === 'function') {
      window.SkinList.render(state.get('skins') || [], state.get('selectedSkin'));
    }
  }

  function updateWelcomeContent(osuPath) {
    if (!viewWelcome) return;
    const welcomeCard = viewWelcome.querySelector('.card__desc');
    const welcomeTitle = viewWelcome.querySelector('.card__title');
    if (!welcomeCard || !welcomeTitle) return;

    if (!osuPath) {
      welcomeTitle.textContent = i18n.t('welcome.title');
      welcomeCard.textContent = i18n.t('welcome.setPathFirst');
    } else {
      const skins = state.get('skins') || [];
      if (skins.length === 0) {
        welcomeTitle.textContent = i18n.t('welcome.noSkinsTitle');
        welcomeCard.textContent = i18n.t('welcome.noSkinsDesc');
      } else {
        welcomeTitle.textContent = i18n.t('welcome.title');
        welcomeCard.textContent = i18n.t('welcome.descSelect');
      }
    }
  }

  // ── State change listeners ──

  state.on('skins', () => {
    renderCurrentView();
  });

  state.on('osuPath', (p, prev) => {
    toolbarPath.textContent = p || i18n.t('app.pathUnsetClickHint');
    // Guard: only react to a REAL path change. state.set has no equality
    // short-circuit, so a no-op re-set (e.g. rerenderAll on language switch
    // copies osuPath back into state) would otherwise re-run the destructive
    // reset below and wipe the user's current skin selection.
    if (p === prev) {
      renderCurrentView();
      return;
    }
    if (p) {
      if (!state.get('_initializing')) {
        scanSkins();
        // The path changed: every editor + the preset tree hold data scoped to
        // the OLD path. They refresh only on selectedSkin/selectedPreset events,
        // none of which fire here — so reset the skin selection. That trips the
        // selectedSkin listener's full clear branch (presets/groups/table state
        // + renderCurrentView), dropping the editor back to the empty state and
        // forcing the user to pick a skin under the new path. state.set always
        // fires (no equality short-circuit), so this works even if already null.
        if (state.get('appMode') === 'edit') state.set('appMode', 'use');
        clearAllEditorSelections();
        state.set('selectedSkin', null);
      }
    }
    renderCurrentView();
  });

  // Play a one-shot enter animation (e.g. main-content--enter) on an element,
  // removing the class on animationend so it doesn't replay when the element
  // later toggles display:none → flex (which restarts lingering animations).
  // Dedup: if the same element already has the class (animation in flight),
  // don't restart it — avoids a double play when multiple state changes fire.
  function playEnterAnim(el, cls) {
    if (!el) return;
    if (el.classList.contains(cls)) return;
    el.classList.remove(cls);
    void el.offsetWidth;
    el.classList.add(cls);
    el.addEventListener('animationend', () => el.classList.remove(cls), { once: true });
  }

  // Scale-fade an element out, resolving on animationend. The exit class is
  // KEPT (animation fill: both) so the element stays at opacity:0 until the
  // caller swaps content and triggers the enter animation.
  function playExitAnim(el, cls) {
    return new Promise(resolve => {
      if (!el) { resolve(); return; }
      el.classList.remove(cls);
      void el.offsetWidth;
      el.classList.add(cls);
      const done = () => resolve();
      el.addEventListener('animationend', done, { once: true });
      setTimeout(done, 400);   // safety timeout
    });
  }

  // Apply a per-skin accent hue to the whole UI. hue is 0..360 (or null to
  // restore the default 140° lazer green). Every accent shade in variables.css
  // derives from --accent-hue, so setting this one variable cascades to all
  // ~60 accent consumers (buttons, selection, tags, cursor particles, …).
  window.applyAccent = function (hue) {
    const root = document.documentElement.style;
    if (hue === null || hue === undefined || isNaN(hue)) {
      root.removeProperty('--accent-hue'); // fall back to :root default (140)
      return;
    }
    root.setProperty('--accent-hue', String(((hue % 360) + 360) % 360));
  };

  // Clear the internal op-table selection of every operation-list editor. Called
  // on skin/preset switch so a stale anchor (pointing at the previous data) can't
  // index the wrong row and leave the preview blank until a manual click.
  function clearAllEditorSelections() {
    ['TintEditor', 'LayerEditor', 'FileCopyEditor', 'IniEditor'].forEach(name => {
      const ed = window[name];
      if (!ed) return;
      try {
        // LayerEditor has a two-level selection; clearAllSelections clears both
        // (its clearSelection peels one level for Esc). Other editors are flat.
        if (typeof ed.clearAllSelections === 'function') ed.clearAllSelections();
        else if (typeof ed.clearSelection === 'function') ed.clearSelection();
      } catch (_) {}
    });
  }

  // Invalidate the ref-counts cache whenever the preset summary list is reloaded
  // — every structural mutation (save-preset, duplicate, delete, move via
  // refreshSkinData) re-scans and sets 'presets', so this is the catch-all for
  // preset/group blob changes. Var CRUD (rename/delete, including the in-picker
  // paths that skip the re-scan) is covered by the ColorVarCache subscribe wired
  // in the selectedSkin listener below.
  state.on('presets', () => { invalidateRefCounts(state.get('selectedSkin')); });

  state.on('selectedSkin', async (skinName) => {
    if (window.ColorPicker) window.ColorPicker.closeAll();
    // Different skins can share the same relative image paths (e.g. cursor.png)
    // with different contents — drop all cached images so the new skin reads fresh.
    if (typeof window.invalidateImageCaches === 'function') window.invalidateImageCaches();
    if (!skinName) {
      state.set('presets', []);
      state.set('groups', []);
      state.set('rootChildren', []);
      state.set('activePresets', {});
      // Drop this skin's ref-counts cache + var-CRUD subscription.
      invalidateRefCounts(null);
      if (_refCountsUnsub) { _refCountsUnsub(); _refCountsUnsub = null; }
      _refCountsSkin = null;
    state.set('activeTableGroups', {});
    state.set('tableExpandedChildren', {});
    state.set('tableRowSelection', {});
    state.set('tableActivations', {});
      state.set('skinMeta', null);
      if (typeof window.applyAccent === 'function') window.applyAccent(null);
      updateToolbarButtons();
      renderCurrentView();
      return;
    }
    // Persist the selected skin so the next launch restores it.
    api.setLastSkin(skinName);
    // Re-register global shortcuts for the new skin
    api.reloadGlobalShortcuts(skinName);
    if (!state.get('_initializing')) {
      const main = document.querySelector('.main-content');
      // Fade the old content out while the new skin's data loads (parallel).
      const exitPromise = playExitAnim(main, 'main-content--exit');
      const result = await api.scanPresets(skinName);
      await exitPromise;   // make sure the fade-out finished before swapping
      if (result.success) {
        // Atomically set the new data AND clear the previous skin's selection
        // so the selector re-renders ONCE with the new data (no flash of the
        // old/empty state from intermediate clears).
        state.setMultiple({
          presets: result.data.presets,
          groups: result.data.groups,
          rootChildren: result.data.rootChildren || [],
          tableExpandedChildren: result.data.tableExpandedChildren || {},
          tableRowSelection: result.data.tableRowSelection || {},
          tableActivations: result.data.tableActivations || {},
          activePresets: {},
          activeTableGroups: {},
          selectedPreset: null,
          selectedGroup: null,
          multiSelectActive: false,
          skinMeta: {
            accentHue: result.data.accentHue ?? null,
            customText1: result.data.customText1 || '',
            customText2: result.data.customText2 || '',
            skinLink: result.data.skinLink || '',
          },
        });
        if (typeof window.applyAccent === 'function') window.applyAccent(result.data.accentHue ?? null);
        // Drop the multi-select sets too (their --multi-selected highlight is
        // independent of selectedPreset and would otherwise persist).
        if (window.Selection && typeof window.Selection.clear === 'function') window.Selection.clear();
        // Clear each editor's internal op-table selection too: it belongs to the
        // previous skin's data (a stale anchor indexes the wrong row after the
        // data swap, leaving the preview blank until a manual click).
        clearAllEditorSelections();
        // Subscribe this skin's var-CRUD → ref-counts invalidation (covers the
        // in-picker rename/delete paths that skip the preset re-scan). Re-sub on
        // each skin swap: drop the previous skin's listener first.
        if (_refCountsUnsub) { _refCountsUnsub(); _refCountsUnsub = null; }
        _refCountsSkin = skinName;
        _refCountsUnsub = window.ColorVarCache.subscribe(skinName, () => {
          invalidateRefCounts(skinName);
        });
        // Warm both shared color-var resources now (var list + ref counts) so
        // the toolbar manager and use-mode preview editor open instantly later.
        warmColorVars(skinName);
      }
      if (main) main.classList.remove('main-content--exit');
      playEnterAnim(main, 'main-content--enter');
    }
    updateToolbarButtons();
  });

  state.on('selectedPreset', (presetId) => {
    if (window.ColorPicker) window.ColorPicker.closeAll();
    // The previous preset's op-table selection (which row was highlighted /
    // previewed) is stale for this preset — clear it so editors default to a
    // clean state (and re-pick the first row on their next render).
    clearAllEditorSelections();
    // Only switch the view here; the preset-editor's own selectedPreset
    // listener does the render + enter animation (calling renderCurrentView
    // too would render with stale editData mid-async-load → double anim).
    if (state.get('appMode') === 'edit') {
      switchView('editor');
    } else if (state.get('selectedSkin')) {
      // Use mode + a skin is selected → make sure we're on the selector view.
      // Don't call full renderCurrentView (it would render the selector with
      // not-yet-loaded skin data when switching skins → flash of empty state).
      switchView('selector');
    }
  });

  state.on('appMode', (mode) => {
    // Context changed: dismiss any open color picker (it would otherwise linger
    // over an editor/view it no longer applies to).
    if (window.ColorPicker) window.ColorPicker.closeAll();
    // Edit mode disables per-preset global hotkeys: while configuring the skin
    // the keys are needed for editor input and in-app shortcuts.
    api.setEditMode(mode === 'edit').catch(() => {});
    if (mode === 'edit') {
      // Clear use-mode state to avoid stale IDs after editing
      state.set('activePresets', {});
    state.set('activeTableGroups', {});
    }
    updateModeButton();
    updateSkinHeader();
    updateToolbarButtons();

    const sidebar = document.querySelector('.sidebar');
    if (sidebar) {
      sidebar.classList.toggle('sidebar--edit', mode === 'edit');
    }

    if (mode === 'edit') {
      // No auto-__new__ here: with a skin selected but no preset chosen, the
      // editor shows its empty/hint state. The New Preset button/Ctrl+N set
      // '__new__' explicitly when the user wants a form.
    }

    renderCurrentView();
  });

  state.on('presetDirty', () => {
    updateToolbarButtons();
  });

  state.on('activePresets', () => {
    updateToolbarButtons();
  });
  state.on('activeTableGroups', () => {
    updateToolbarButtons();
  });

  // ── Toolbar button event handlers ──
  // Blur after click so the toolbar buttons don't retain focus (they have
  // tabindex=-1 but mouse click still focuses them in WebView2).

  btnSettings.addEventListener('click', () => {
    showShortcutsDialog();
    btnSettings.blur();
  });

  btnVars.addEventListener('click', () => {
    showVarsDialog();
    btnVars.blur();
  });

  // ── Language switcher ──
  // Builds the dropdown from i18n.available() (auto-discovers any registered
  // locale) and switches via i18n.setLocale (persists + reloads).
  const langBtn = document.getElementById('btn-lang');
  const langMenu = document.getElementById('lang-menu');
  const volBtn = document.getElementById('btn-volume');
  const volMenu = document.getElementById('vol-menu');

  // The language + volume popovers are a single "toolbar dropdown" group: only
  // one may be open at a time (opening one closes the other), and they share the
  // same three dropdown sounds (open / close / select). opts.silent suppresses
  // the close sound (used when a selection's own sound already covers the action).
  function closeToolbarPopovers(opts) {
    opts = opts || {};
    let closed = false;
    if (langMenu && langMenu.classList.contains('lang-switch__menu--open')) {
      langMenu.classList.remove('lang-switch__menu--open');
      closed = true;
    }
    if (volMenu && volMenu.classList.contains('vol-switch__menu--open')) {
      volMenu.classList.remove('vol-switch__menu--open');
      closed = true;
    }
    if (closed && !opts.silent && window.Sfx) Sfx.play('dropdown-close');
  }
  // Register with the global dropdown coordinator: opening a dd-menu or
  // cp-popover will silently close an open toolbar popover, and vice versa.
  if (typeof window.registerDropdownCloser === 'function') {
    window.registerDropdownCloser((opts) => closeToolbarPopovers(opts));
  }
  function buildLangMenu() {
    if (!langMenu) return;
    const current = i18n.locale();
    const tags = i18n.available();
    langMenu.innerHTML = tags.map(tag => {
      const isCur = tag === current;
      return `<div class="lang-switch__item ${isCur ? 'lang-switch__item--current' : ''}" data-locale="${tag}">${i18n.labelFor(tag)}</div>`;
    }).join('');
    langMenu.querySelectorAll('.lang-switch__item').forEach(item => {
      item.addEventListener('click', () => {
        // The dropdown-select sound covers this; stay silent on close.
        closeToolbarPopovers({ silent: true });
        if (window.Sfx) Sfx.play('dropdown-select');
        i18n.setLocale(item.dataset.locale);
      });
    });
  }
  if (langBtn && langMenu) {
    langBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      const willOpen = !langMenu.classList.contains('lang-switch__menu--open');
      // Opening closes any other open dropdown (toolbar popover, dd-menu, or
      // cp-popover) silently; closing plays its own close sound.
      if (willOpen) {
        window.closeAllDropdowns({ silent: true }); // silence: the open sound covers it
        buildLangMenu();
        langMenu.classList.add('lang-switch__menu--open');
        if (window.Sfx) Sfx.play('dropdown-open');
      } else {
        closeToolbarPopovers();
      }
      langBtn.blur();
    });
    // Close when clicking elsewhere
    document.addEventListener('click', (e) => {
      if (!e.target.closest('#lang-switch')) {
        if (langMenu.classList.contains('lang-switch__menu--open')) closeToolbarPopovers();
      }
    });
  }

  // ── Volume control (toolbar) ──
  // Discrete dashed-segment slider (same idiom as the skin-meta hue picker):
  // a vertical column of segments; click/drag snaps to the nearest one.
  // Left-click the button toggles the popover; right-click toggles mute
  // (preserving the stored volume).
  const VOL_SEGS = 20;            // segment count (each = 5 volume units)
  const VOL_STEP = 100 / VOL_SEGS;
  const volGrid = document.getElementById('vol-grid');
  const volSwitchEl = document.getElementById('vol-switch');
  const volIconUse = volBtn && volBtn.querySelector('use');
  let volPersistTimer = null;
  let volSegs = [];               // seg elements, index 0 = top (100) → bottom (0)

  // Build the segment column once: top = max, bottom = min.
  if (volGrid) {
    const frag = document.createDocumentFragment();
    for (let i = 0; i < VOL_SEGS; i++) {
      const seg = document.createElement('div');
      seg.className = 'vol-switch__seg';
      frag.appendChild(seg);
      volSegs.push(seg);
    }
    volGrid.appendChild(frag);
  }

  function syncVolumeIcon() {
    if (volIconUse) volIconUse.setAttribute('href', '#icon-volume-' + AudioMgr.stage());
  }
  // Light every segment whose center volume is at or below the stored level.
  // Segment i (i=0 = top) spans volume [100-i*STEP, 100-(i-1)*STEP]; light it
  // when the segment's midpoint <= stored volume. The bottom segment's midpoint
  // is > 0 so volume 0 lights nothing. When muted the lit segments get is-muted
  // (accent-bg-strong) so the level stays visible without implying sound.
  function syncVolumeGrid() {
    // Show the STORED volume (not effective), so a muted level is still
    // visible — softened via the is-muted class instead of disappearing.
    const v = AudioMgr.getVolume();
    const muted = AudioMgr.getMuted();
    for (let i = 0; i < volSegs.length; i++) {
      const mid = 100 - (i + 0.5) * VOL_STEP;
      const on = v > 0 && mid <= v + 0.5;
      volSegs[i].classList.toggle('is-active', on);
      volSegs[i].classList.toggle('is-muted', on && muted);
    }
  }
  function syncVolumeUI() {
    syncVolumeIcon();
    syncVolumeGrid();
  }
  // Debounce disk writes: a drag fires pointermove rapidly, but each set does
  // a full load-modify-save of config.json on the IPC thread.
  function persistVolumeDebounced() {
    clearTimeout(volPersistTimer);
    volPersistTimer = setTimeout(() => {
      api.prefsSetVolume(AudioMgr.getVolume());
      // If the drag auto-unmuted, persist that state too.
      api.prefsSetAudioMuted(AudioMgr.getMuted());
    }, 300);
  }

  if (volBtn && volMenu && volGrid && volSwitchEl) {
    volBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      const willOpen = !volMenu.classList.contains('vol-switch__menu--open');
      // Opening closes any other open dropdown (toolbar popover, dd-menu, or
      // cp-popover) silently; closing plays its own close sound.
      if (willOpen) {
        window.closeAllDropdowns({ silent: true }); // silence: the open sound covers it
        volMenu.classList.add('vol-switch__menu--open');
        if (window.Sfx) Sfx.play('dropdown-open');
      } else {
        closeToolbarPopovers();
      }
      volBtn.blur();
    });
    // Right-click → toggle mute (preserves the stored volume value). Unmuting
    // when the stored volume is 0 bumps it to 25 so there's actually something
    // to hear (a mute toggle to "silent-but-not-muted" is pointless).
    volBtn.addEventListener('contextmenu', (e) => {
      e.preventDefault();
      const wasMuted = AudioMgr.getMuted();
      // Muting and unmuting are synchronous with their sound. check-off plays
      // right before the mute via bypassMute — it routes through a one-shot gain
      // to destination, so the immediately-following gain-to-0 can't cut it off.
      // check-on (unmute) plays after volume is restored, through the normal
      // path (gain already > 0 by then).
      if (wasMuted) {
        if (AudioMgr.getVolume() === 0) {
          // setVolume(25) already unmutes (AudioMgr.setVolume clears `muted`
          // when volume goes > 0), so DON'T toggleMuted on top of it — that
          // would re-mute and leave the user stuck needing a second click.
          AudioMgr.setVolume(25);
          persistVolumeDebounced();
        } else {
          AudioMgr.toggleMuted();
        }
        syncVolumeUI();
        api.prefsSetAudioMuted(AudioMgr.getMuted());
        if (window.Sfx) Sfx.play('check-on');
      } else {
        if (window.Sfx) Sfx.play('check-off', { bypassMute: true });
        AudioMgr.toggleMuted();
        syncVolumeUI();
        api.prefsSetAudioMuted(AudioMgr.getMuted());
      }
      volBtn.blur();
    });
    // Snap a pointer Y to a quantized volume. Map pointer 0..1 (top..bottom)
    // to volume 100..0, then quantize to the nearest STEP so the slider moves
    // in discrete increments. Top = 100, bottom = 0 (both reachable).
    const fromY = (clientY) => {
      const r = volGrid.getBoundingClientRect();
      const pct = Math.max(0, Math.min(1, (clientY - r.top) / r.height));
      const raw = (1 - pct) * 100;
      return Math.round(raw / VOL_STEP) * VOL_STEP;
    };
    let volDragging = false;
    // Drag/click anywhere on the popover (not just the thin grid track) — the
    // whole dropdown is the hit area. fromY still maps against the grid's rect
    // so the pointer-to-volume math stays anchored to the actual track.
    volMenu.addEventListener('mousedown', (e) => {
      volDragging = true;
      let lastSeg = -1;
      const mv = (ev) => {
        const seg = fromY(ev.clientY);
        if (seg !== lastSeg) { lastSeg = seg; if (window.Sfx) Sfx.play('tick'); }
        AudioMgr.setVolume(seg);
        syncVolumeUI();
      };
      const up = (ev) => {
        volDragging = false;
        document.removeEventListener('mousemove', mv);
        document.removeEventListener('mouseup', up);
        persistVolumeDebounced();
        // Suppress the synthetic click that follows a mouseup outside the
        // popover, else the document click-away listener closes it right after
        // the drag ends. One-shot capture listener on the very next click.
        const swallow = (ce) => {
          ce.stopPropagation();
          document.removeEventListener('click', swallow, true);
        };
        document.addEventListener('click', swallow, true);
      };
      document.addEventListener('mousemove', mv);
      document.addEventListener('mouseup', up);
      mv(e);
      e.preventDefault();
      e.stopPropagation();
    });
    // Mouse wheel over the button or the open grid nudges the volume
    // (up = louder, down = quieter). Shift = coarse step for fast travel.
    // preventDefault stops the page scroll.
    volSwitchEl.addEventListener('wheel', (e) => {
      e.preventDefault();
      const unit = e.shiftKey ? (VOL_STEP * 5) : VOL_STEP;
      const step = e.deltaY < 0 ? unit : -unit;
      const before = AudioMgr.getVolume();
      AudioMgr.setVolume(before + step);
      if (AudioMgr.getVolume() !== before && window.Sfx) Sfx.play('tick');
      // Reaching 0 via the wheel mutes (and persists that state) so the icon
      // flips to the muted glyph and the mute flag survives reload.
      if (AudioMgr.getVolume() === 0) {
        AudioMgr.setMuted(true);
        api.prefsSetAudioMuted(true);
      }
      syncVolumeUI();
      persistVolumeDebounced();
    }, { passive: false });
    // Close when clicking elsewhere.
    document.addEventListener('click', (e) => {
      if (!e.target.closest('#vol-switch')) {
        if (volMenu.classList.contains('vol-switch__menu--open')) closeToolbarPopovers();
      }
    });
  }

  btnRescan.addEventListener('click', () => { actionRefresh(); btnRescan.blur(); });

  btnToggleMode.addEventListener('click', async () => {
    if (!state.get('selectedSkin')) return;
    const currentMode = state.get('appMode');
    const newMode = currentMode === 'use' ? 'edit' : 'use';
    if (currentMode === 'edit' && newMode === 'use' && state.get('presetDirty')) {
      const choice = await ApplyDialog.showConfirmDialog(
        i18n.t('dialog.unsavedSwitch'),
        [
          { label: i18n.t('dialog.saveAndSwitch'), cls: 'btn--primary', value: 'save' },
          { label: i18n.t('dialog.discard'), cls: 'btn--danger', value: 'discard' },
          { label: i18n.t('dialog.cancel'), cls: 'btn--secondary', value: 'cancel' },
        ],
        true
      );
      if (!choice || choice === 'cancel') return;
      if (choice === 'save') {
        // Save must succeed before switching; a failure (empty name, API error,
        // or thrown exception) aborts the switch.
        try {
          if (window.PresetEditor && typeof window.PresetEditor.doSave === 'function') {
            const ok = await window.PresetEditor.doSave();
            if (!ok) return;
          }
        } catch (e) {
          return;
        }
      } else if (choice === 'discard') {
        // Just clear dirty — the mode switch will change the view; no need to
        // rebuild the editor (resetNew would interfere with the view switch).
        state.set('presetDirty', false);
      }
    }
    await animateModeSwitch(newMode);
  });

  btnApplyPreset.addEventListener('click', () => { actionApply(); });

  // ── Shared action functions ──
  // Single source of truth for each toolbar action. Both the toolbar button
  // and its keyboard shortcut call these so behavior never diverges.

  async function actionRefresh() {
    if (state.get('appMode') === 'edit') return;
    if (typeof window.invalidateImageCaches === 'function') window.invalidateImageCaches();
    // Fade out the selector while reloading, then fade back in.
    const viewSelector = document.getElementById('view-selector');
    if (viewSelector && state.get('appMode') === 'use') {
      await playExitAnim(viewSelector, 'main-content--exit');
    }
    await scanSkins();
    const skin = state.get('selectedSkin');
    if (skin) {
      const result = await api.scanPresets(skin);
      if (result.success) {
        state.setMultiple({
          presets: result.data.presets,
          groups: result.data.groups,
          rootChildren: result.data.rootChildren || [],
          tableExpandedChildren: result.data.tableExpandedChildren || {},
          tableRowSelection: result.data.tableRowSelection || {},
          tableActivations: result.data.tableActivations || {},
        });
      }
    }
    Toast.info(i18n.t('toast.skinsRefreshed'));
    if (viewSelector && state.get('appMode') === 'use') {
      viewSelector.classList.remove('main-content--exit');
      playEnterAnim(viewSelector, 'main-content--enter');
    }
  }

  function actionApply() {
    const mode = state.get('appMode');
    if (mode === 'use') {
      const active = state.get('activePresets') || {};
      const atg = state.get('activeTableGroups') || {};
      const activeGroupIds = Object.keys(atg).filter(k => atg[k]).map(Number);
      // The backend apply_group recursively applies each active table group's
      // selected presets (per row) + selected child groups. Collect every preset
      // id those groups will apply, so the loose list excludes them (no double
      // application). Presets in the subtree but NOT selected stay loose.
      const collectApplyUnits = window.PresetSelector?.collectApplyUnits;
      const covered = new Set();
      if (collectApplyUnits) {
        for (const gid of activeGroupIds) {
          const u = collectApplyUnits(gid);
          for (const id of u.presetIds) covered.add(id);
        }
      }
      const loosePresetIds = [].concat(...Object.values(active).filter(a => Array.isArray(a)))
        .filter(id => !covered.has(id));
      if (loosePresetIds.length === 0 && activeGroupIds.length === 0) {
        Toast.warning(i18n.t('toast.selectPresetFirst'));
        return;
      }
      ApplyDialog.showMulti({ presetIds: loosePresetIds, groupIds: activeGroupIds });
    } else {
      // Edit mode: apply the currently selected (saved) preset, OR a selected
      // checkbox-group's own actions only (not its subtree). Pass dirty so the
      // apply dialog can offer "save before applying" inline (no separate prompt).
      const dirty = !!state.get('presetDirty');
      const preset = state.get('selectedPreset');
      const selGroup = state.get('selectedGroup');
      if (selGroup != null) {
        const groups = state.get('groups') || [];
        const g = groups.find(x => x.id === selGroup);
        if (g && g.type === 'table') {
          // ownActionsOnly: the backend apply_group skips the per-row subtree
          // recursion and applies just this group node's direct actions.
          ApplyDialog.showMulti({ groupIds: [selGroup], dirty, ownActionsOnly: true });
          return;
        }
      }
      if (!preset || preset === '__new__') {
        Toast.warning(i18n.t('toast.selectPresetFirst'));
        return;
      }
      ApplyDialog.showMulti({ presetIds: [preset], dirty });
    }
  }

  function actionNewPreset() {
    const skin = state.get('selectedSkin');
    if (!skin) { Toast.warning(i18n.t('toast.selectSkinFirst')); return; }
    // Delegate to the sidebar button so confirmSwitchIfDirty + resetNew logic
    // is shared (same pattern as toggle-mode → btnToggleMode.click()).
    const btn = document.getElementById('btn-new-preset-sidebar');
    if (btn) { btn.click(); return; }
    // Fallback if button not found.
    if (window.PresetList && typeof window.PresetList.clearSelection === 'function') {
      window.PresetList.clearSelection();
    }
    state.set('selectedPreset', '__new__');
    if (window.PresetEditor && typeof window.PresetEditor.resetNew === 'function') {
      window.PresetEditor.resetNew();
    }
    Toast.info(i18n.t('toast.newPreset'));
  }

  // ── Helper functions ──

  // Clear every module's in-memory image cache so the next render re-reads
  // fresh bytes from disk. Called after applying a preset (which may copy,
  // delete, or image-edit files) so the UI no longer shows stale images.
  window.invalidateImageCaches = function () {
    ['PresetSelector', 'PreviewUpload', 'FileCopyEditor', 'TintEditor', 'LayerEditor'].forEach(name => {
      const m = window[name];
      if (m && typeof m.invalidateCache === 'function') m.invalidateCache();
    });
  };

  function updateModeButton() {
    const mode = state.get('appMode');
    // The button shows the mode you'll switch TO (not the current one).
    const toEdit = mode === 'use';
    btnToggleMode.innerHTML = Icons.use(toEdit ? 'edit' : 'use') + i18n.t(toEdit ? 'mode.edit' : 'mode.use');
    btnToggleMode.title = toEdit ? i18n.t('mode.switchToEdit') : i18n.t('mode.switchToUse');
  }

  function updateToolbarButtons() {
    const mode = state.get('appMode');
    const preset = state.get('selectedPreset');
    const isNew = preset === '__new__';
    const skin = state.get('selectedSkin');

    if (mode === 'edit') {
      const selGroup = state.get('selectedGroup');
      const groups = state.get('groups') || [];
      const selGroupIsTable = selGroup != null && (groups.find(g => g.id === selGroup) || {}).type === 'table';
      btnApplyPreset.disabled = (!preset || isNew) && !selGroupIsTable;
      btnApplyPreset.innerHTML = Icons.use('play') + i18n.t('toolbar.apply');
    } else {
      const active = state.get('activePresets') || {};
      const atg = state.get('activeTableGroups') || {};
      const atgKeys = new Set(Object.keys(atg).filter(k => atg[k]));
      const collectApplyUnits = window.PresetSelector?.collectApplyUnits;
      // Count apply units with the SAME recursion the backend apply_group uses
      // (collectApplyUnits). A table group = 1 + per-row selections (preset=1,
      // child group recurses). Plain preset groups just count selected ids.
      let total = 0;
      for (const k of Object.keys(active)) {
        if (atgKeys.has(k)) {
          if (!collectApplyUnits) continue;
          const u = collectApplyUnits(Number(k));
          total += u.presetIds.size + u.groupIds.size;
        } else {
          const arr = active[k];
          if (Array.isArray(arr)) total += new Set(arr).size;
        }
      }
      btnApplyPreset.disabled = !skin || total === 0;
      btnApplyPreset.innerHTML = total > 0 ? Icons.use('play') + i18n.t('toolbar.applyCount', { count: total }) : Icons.use('play') + i18n.t('toolbar.apply');
    }
    btnToggleMode.disabled = !skin;
    // Rescan is use-mode only (editing assumes a stable skin on disk).
    if (btnRescan) btnRescan.disabled = (mode === 'edit' || !skin);
  }

  function updateSkinHeader() {
    const headerSection = document.getElementById('skin-header-section');
    const headerName = document.getElementById('skin-header-name');
    if (!headerSection || !headerName) return;
    const appMode = state.get('appMode');
    const selectedSkin = state.get('selectedSkin');

    if (appMode === 'edit' && selectedSkin) {
      headerSection.style.display = '';
      headerName.textContent = selectedSkin;
      // Show the full name on hover only when it's truncated (ellipsis).
      headerName.title = headerName.scrollWidth > headerName.clientWidth ? selectedSkin : '';
      // Click the skin name to open the per-skin metadata dialog (accent hue +
      // custom text). Handler is idempotent — re-binding is cheap and avoids
      // losing it when the name span is re-rendered.
      headerName.style.cursor = 'pointer';
      headerName.onclick = () => {
        if (window.SkinMetaDialog && typeof window.SkinMetaDialog.open === 'function') {
          window.SkinMetaDialog.open();
        }
      };
    } else {
      headerSection.style.display = 'none';
    }
  }

  function escapeHtml(str) {
    const div = document.createElement('div');
    div.textContent = str || '';
    return div.innerHTML;
  }

  // ── Color variables dialog ──
  // Toolbar entry point for managing all three kinds of color variables for the
  // current skin. CRUD goes through api.listColorVars/upsert/rename/delete; the
  // manager widget (color-vars-manager.js) owns the row UX. onSelect opens an
  // inline ColorPicker so the variable's value can be adjusted directly.
  function defaultVarValue(kind) {
    if (kind === 'tint') return '255,255,255,255';
    if (kind === 'rgba') return '255,255,255,255';
    return '255,255,255'; // rgb
  }

  async function showVarsDialog() {
    if (document.querySelector('.modal-overlay')) return;
    const skin = state.get('selectedSkin');
    if (!skin) { if (window.Toast) Toast.warning(i18n.t('vars.noSkin')); return; }

    const overlay = document.createElement('div');
    ModalUtils.showOverlay(overlay);
    overlay.id = 'vars-dialog';
    overlay.innerHTML = `
      <div class="modal" style="min-width:340px;max-width:460px">
        <div class="modal__title">${i18n.t('toolbar.varsTitle')}</div>
        <div class="modal__body"><div id="vars-host"></div></div>
        <div class="modal__actions">
          <button class="btn btn--primary" id="vars-close">${i18n.t('dialog.close')}</button>
        </div>
      </div>`;

    const close = () => {
      if (window.ColorPicker) ColorPicker.closeAll();
      document.removeEventListener('keydown', onKey);
      ModalUtils.fadeOutOverlay(overlay, () => overlay.remove());
    };
    const onKey = (e) => { if (e.key === 'Escape') { e.preventDefault(); close(); } };
    document.addEventListener('keydown', onKey);

    document.body.appendChild(overlay);

    const host = overlay.querySelector('#vars-host');
    const body = overlay.querySelector('.modal__body');
    let controller = null; // { refresh }

    // Vars used by the edit-mode preview (the selected tint action / layer
    // stack), so the toolbar manager can highlight their rows on open. Reads
    // whichever editor currently has a selection; non-var colors parse to null
    // and drop out. Mirrors ColorVarsManager.collectVarRefs' slot shape.
    function previewVarRefs() {
      const refs = [];
      const push = (val) => {
        const r = window.VarRef && window.VarRef.parseVarRef(val);
        if (r) refs.push({ kind: r.kind, name: r.name });
      };
      try {
        if (window.TintEditor && typeof TintEditor.getSelectedActions === 'function' && TintEditor.hasSelection()) {
          for (const a of (TintEditor.getSelectedActions() || [])) push(a.color);
        } else if (window.LayerEditor && typeof LayerEditor.getSelectedActions === 'function' && LayerEditor.hasSelection()) {
          for (const s of (LayerEditor.getSelectedActions() || [])) {
            for (const l of (s.layers || [])) push(l.color);
          }
        }
      } catch (_) { /* editors not in a previewable state → no highlight */ }
      return refs;
    }

    // Pending value-edit flush of the inline value editor. Every CRUD handler
    // awaits it FIRST: an in-flight upsert targeting (kind, OLD name) that
    // lands after a rename/delete would resurrect the row as a duplicate
    // (upsert identity is kind+name), and reload() racing the flush would
    // re-read the STALE cache — every edited value visibly "resetting".
    let pendingFlush = null;

    // d = one walker detail entry: { o, s, r, nav } — s is the slot
    // ('ini'|'tint'|'layer', lives on the ENTRY, not inside nav) and nav is
    // the jump payload { kind, id, idx [, l] }.
    async function jumpToRef(d) {
      try {
      const nav = d && d.nav;
      const slot = d && d.s;
      if (!nav || nav.id == null || nav.idx == null) return;
      // Dirty guard mirrors every other selection switch (save/discard/cancel).
      if (window.PresetList && typeof PresetList.confirmSwitchIfDirty === 'function') {
        if (!(await PresetList.confirmSwitchIfDirty())) return;
      }
      close();
      // Select the owner BEFORE switching modes. preset-editor re-loads the
      // current selectedPreset when appMode flips to 'edit' (mode-switch
      // restore), so selecting first means the mode switch lands directly on
      // the target — no intermediate "load previous preset, then load target"
      // hop. setMultiple (atomic) mirrors the tree's own click handlers
      // (incl. multiSelectActive: false — a stale multi-selection would keep
      // the editor locked and block tab activation).
      if (nav.kind === 'group') {
        state.setMultiple({ selectedPreset: null, selectedGroup: nav.id, multiSelectActive: false });
      } else {
        state.setMultiple({ selectedPreset: nav.id, selectedGroup: null, multiSelectActive: false });
      }
      // Locate the owner in the left preset tree while we're still here:
      // expand collapsed ancestors (persisted) + apply the click's Selection
      // highlight. Scrolling waits until the tree is actually visible.
      if (window.PresetList && typeof PresetList.revealSelection === 'function') {
        await PresetList.revealSelection(nav.kind, nav.id);
      }
      // Vertical-center the owner's tree row. Called at PRE-COMPUTED points
      // (see below), never as a late afterthought: applying the scrollTop at
      // the moment the tree first becomes visible means the user never sees a
      // wrong initial position followed by a corrective scroll.
      const scrollTree = () => {
        if (window.PresetList && typeof PresetList.scrollSelection === 'function') {
          PresetList.scrollSelection(nav.kind, nav.id);
        }
      };
      // Enter edit mode through the canonical toggle (animations, sidebar
      // layer flip, transition guard) — a raw state.set('appMode') skips all
      // of that and the tree/editor listeners then run against a
      // half-switched UI.
      const needModeSwitch = state.get('appMode') !== 'edit';
      if (needModeSwitch) {
        const btn = document.getElementById('btn-toggle-mode');
        if (btn && !btn.disabled) btn.click();
        // Wait only for the mode STATE to flip (not the full 2-phase
        // animation): the settle loop below starts tab retries DURING the
        // enter animation, so the edit layer slides in already on the
        // target tab instead of flashing basic first.
        const modeDeadline = Date.now() + 2000;
        while (state.get('appMode') !== 'edit' && Date.now() < modeDeadline) {
          await new Promise(r => setTimeout(r, 30));
        }
        if (state.get('appMode') !== 'edit') return;   // toggle failed — abort quietly
        // Scroll the tree THE MOMENT the mode flips: the flip's synchronous
        // render (innerHTML rebuild) just built the tree and reset scrollTop,
        // and nothing re-renders it afterwards — so setting scrollTop here
        // lands before the enter animation paints the tree, and the first
        // visible frame is already centered on the owner. (The animation
        // transform shifts node and scroller rects equally, so the relative
        // scrollTop math is unaffected.)
        scrollTree();
      } else {
        // Already in edit mode: the tree is visible and final (revealSelection
        // awaited its renders) — scroll now, before the editor settles.
        scrollTree();
      }
      // ── Unified settle loop ──
      // One wait that simultaneously (a) lets the owner finish loading
      // (selection load + the appMode restore re-load — editData flips twice),
      // and (b) RETRIES the tab activation every tick, starting DURING the
      // mode-switch entry animation. Retrying early means the edit layer
      // slides in already showing the target tab — no visible "basic tab
      // first, tab flips later" second hop — and it survives a late render()
      // rebuild (render preserves the active tab, but the retry makes the
      // landing independent of render ordering).
      const edMatches = () => {
        const ed = window.PresetEditor && PresetEditor.getCurrentEditData();
        if (!ed) return false;
        return nav.kind === 'group'
          ? ed.kind === 'group' && ed._groupId === nav.id
          : ed.kind === 'preset' && state.get('selectedPreset') === nav.id;
      };
      const tab = ['ini', 'tint', 'layer'].includes(slot) ? slot : null;
      const tabActive = () => {
        const active = document.querySelector('#view-editor .tab--active');
        return !!(tab && active && active.dataset.tab === tab);
      };
      const deadline = Date.now() + 4000;
      // Precomputed reveal: apply the row selection + preview recompute AS
      // SOON as the target data and tab are live (during the entry
      // animation), and RE-APPLY after any re-render wipes it (the appMode
      // restore re-loads the same preset and rebuilds the list unselected).
      // Selection arriving with the first painted frame — instead of a beat
      // after settle — removes the visible "renders empty, then selects"
      // second hop.
      const reveal = () => {
        if (slot === 'ini' && window.IniEditor) return IniEditor.revealIndex(nav.idx);
        if (slot === 'tint' && window.TintEditor) return TintEditor.revealIndex(nav.idx);
        if (slot === 'layer' && window.LayerEditor) return LayerEditor.revealIndex(nav.idx, nav.l);
        return null;
      };
      const rowSelected = () => !!document.querySelector(
        `#view-editor .tab-content--active .row--selected[data-idx="${nav.idx}"]`);
      let lastEd = null;
      let stableTicks = 0;
      let edEverStable = false;
      while (Date.now() < deadline) {
        // Only when NOT already active: replaying activateTab every tick
        // restarts the tab SFX + content enter animation → visible
        // "tab jumps repeatedly" while waiting for the editor to settle.
        if (tab && !tabActive() && window.PresetEditor) PresetEditor.activateTabByName(tab);
        if (edMatches() && tabActive() && !rowSelected()) {
          try { reveal(); } catch (_) { /* transient mid-render DOM */ }
        }
        const ed = window.PresetEditor && PresetEditor.getCurrentEditData();
        if (edMatches() && ed && ed === lastEd) stableTicks += 1; else stableTicks = 0;
        if (edMatches() && stableTicks >= 2) edEverStable = true;
        lastEd = ed;
        if (edEverStable && tabActive()) break;
        await new Promise(r => setTimeout(r, 60));
      }
      if (!edEverStable) return;   // never settled — leave the user where they are
      // Re-apply the tree scroll AFTER settle as a no-op guard: the value is
      // unchanged unless a straggler re-render reset it, in which case this
      // quietly restores it. Idempotent — never a visible second scroll.
      scrollTree();
      // Safety net: the loop's reveal should have landed the selection, but a
      // final re-render racing the last tick could have wiped it — re-apply
      // once (idempotent: same selection, same preview).
      requestAnimationFrame(() => {
        if (!rowSelected()) { try { reveal(); } catch (_) {} }
      });
      } catch (err) {
        // The badge click is a floating promise — without this catch a mid-jump
        // exception (IPC failure, guard mismatch) silently strands the user on
        // the preset's basic tab with no clue why the jump stopped.
        console.error('[jumpToRef] failed:', err);
        if (window.Toast) Toast.error(i18n.t('vars.jumpFailed'));
      }
    }

    async function reload(focusAfter) {
      if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
      const vars = await window.ColorVarCache.list(skin);
      const refCounts = await buildRefCounts();
      const refDetails = await buildRefDetails();
      controller = ColorVarsManager.renderInto(host, {
        scope: 'all',
        vars,
        refCounts,
        refDetails,
        // Single-ref badge click → jump to the referencing operation: close the
        // manager, enter edit mode on the owner preset/group, open the right
        // tab (INI/图像/图层), and select + scroll to the row (nav carries the
        // owner kind/id + the array indices from the backend walker).
        onRefJump: (d) => jumpToRef(d),
        selectedNames: previewVarRefs(),
        // Swatch click → adjust this var's value (color picker on the swatch).
        // Row click → no-op select (the toolbar manager has no per-row
        // selection state; the swatch is the only actionable target).
        onSwatchClick: (v) => openValueEditor(v),
        onRename: async (v, newName) => {
          if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
          const r = await window.ColorVarCache.rename(skin, v.kind, v.name, newName);
          if (!r || !r.success) {
            if (window.Toast) Toast.error(i18n.t('vars.renameFailed'));
          }
          // Centralized invalidation handles the ref-count cache (the rename
          // fires ColorVarCache.subscribe + this dialog's reload re-reads).
          reload();
        },
        onDelete: async (v) => {
          if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
          // The two-step confirm (red underline + bottom hint) is handled in the
          // manager; by the time this fires the user has right-clicked twice, so
          // delete directly. No modal dialog.
          const r = await window.ColorVarCache.remove(skin, v.id);
          if (!r || !r.success) { if (window.Toast) Toast.error(i18n.t('vars.deleteFailed')); }
          reload();
        },
        onModeChange: async (v, mode) => {
          if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
          // Tint blend mode edit (multiply/replace/hue-shift/…). Persists via
          // upsert, preserving the other fields; reload refreshes the swatch +
          // ref badges. (The picker re-reads mode from the cache via resolveSync.)
          const r = await window.ColorVarCache.upsert(skin, {
            id: v.id, kind: v.kind, name: v.name, value: v.value,
            mode, hueShift: v.hueShift, satShift: v.satShift, lightShift: v.lightShift,
          });
          if (!r || !r.success) { if (window.Toast) Toast.error(i18n.t('skinMeta.saveFailed')); }
          reload();
        },
        onAdd: async (kind, name) => {
          if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
          const r = await window.ColorVarCache.upsert(skin, {
            id: 0, kind, name, value: defaultVarValue(kind),
            mode: kind === 'tint' ? 'replace' : null,
            hueShift: null, satShift: null, lightShift: null,
          });
          if (!r || !r.success) { if (window.Toast) Toast.error(i18n.t('vars.addFailed')); }
          reload();
        },
      });
    }

    // Inline value editor: open a ColorPicker anchored to the row's swatch so the
    // user can adjust the variable's concrete value. Mirrors the direct color
    // picker's per-tick local model: every onChange tick previews the value via
    // ColorVarCache.previewValue (in-memory + notify, no IPC) so referencing
    // previews repaint instantly; the PERSISTED upsert trails behind a
    // throttle — a pure trailing debounce would starve during a continuous
    // drag (timer reset per tick → nothing saves until release).
    function openValueEditor(v) {
      if (!window.ColorPicker) return;
      const row = host.querySelector(`.cvm__row[data-kind="${v.kind}"][data-name="${CSS.escape(v.name)}"]`);
      const anchor = row ? row.querySelector('.cvm__swatch') : null;
      const isTint = v.kind === 'tint';
      const type = (v.kind === 'rgba' || isTint) ? 'rgba' : 'rgb';
      let pending = null;
      let lastVal = v.value;
      // Persisted snapshot: v is the CACHE object — previewValue mutates v.value
      // in place on every tick, so comparing lastVal against v.value would
      // always match and the upsert would NEVER fire. Compare against what was
      // actually persisted instead.
      let persisted = v.value;
      // flush RETURNS the upsert promise and registers itself as the dialog's
      // pendingFlush, so reload()/CRUD await it instead of racing (see above).
      const flush = () => {
        if (pending) { clearTimeout(pending); pending = null; }
        if (lastVal === persisted) { pendingFlush = null; return Promise.resolve(); }
        persisted = lastVal;
        v.value = lastVal;
        const p = window.ColorVarCache.upsert(skin, {
          id: v.id, kind: v.kind, name: v.name, value: lastVal,
          mode: v.mode, hueShift: v.hueShift, satShift: v.satShift, lightShift: v.lightShift,
        }).then(() => { if (pendingFlush === flush) pendingFlush = null; });
        pendingFlush = flush;
        return p;
      };
      pendingFlush = flush;
      ColorPicker.attach(anchor, {
        type,
        value: v.value,
        alphaPercent: isTint,
        onChange: (out) => {
          const val = typeof out === 'string' ? out : (out && out.str);
          if (!val) return;
          lastVal = val;
          // reflect the new swatch color immediately (local, no IPC).
          if (anchor) anchor.style.background = ColorVarsManager.swatchBackground(val);
          // Instant preview for every referencing editor (no IPC, no invalidation).
          window.ColorVarCache.previewValue(skin, v.kind, v.name, val);
          // `if (!pending)` → periodic: during a drag the persist runs every
          // 150ms (aligned with the editors' nested var picker) instead of
          // being starved to release.
          if (!pending) pending = setTimeout(flush, 150);
        },
        onClose: () => { flush().then(() => reload()); },
      });
    }

    overlay.querySelector('#vars-close').addEventListener('click', close);
    ModalUtils.bindOverlayDismiss(overlay, close);
    reload();
  }

  // ── Keyboard shortcuts dialog ──
  // Two views: 'program' (in-app shortcuts) and 'global' (OS-level per-preset
  // shortcuts for the current skin). Clicking the title toggles between them.
  let shortcutsRecording = null;

  function showShortcutsDialog() {
    if (document.querySelector('.modal-overlay')) return;

    // View + selection state (closure-scoped so both recorders share it).
    // Default to the global view only when there ARE bound global shortcuts;
    // otherwise stay on program view and hide the global view entirely.
    let view = (getGlobalRows().length > 0) ? 'global' : 'program';
    let globalSelected = new Set();  // keys "preset:<id>" / "group:<id>"
    let globalAnchor = -1;           // row index of the Shift-range anchor (-1 = none)
    let globalRecording = false;     // true while the global recorder captures

    // Edge-fade overlays over the table viewport — same logic/visuals as the
    // editor op-list (tint-editor setupEdgeFade): JS-driven divs that fade in
    // only when the content scrolls past that edge. Reuses the .scroll-edge-fade
    // CSS. The fades are appended to the stable .modal (not #shortcuts-body),
    // because each view render rebuilds the body's innerHTML and would otherwise
    // destroy them; `scrollEl` is the freshly-rendered .table-wrap, so re-binding
    // every render re-attaches the scroll listener to the live scroller.
    let fadeHost = null, fadeTop = null, fadeBot = null, fadeObserver = null;
    function setupEdgeFade(scrollEl) {
      fadeHost = fadeHost || overlay.querySelector('.modal');
      if (!fadeHost || !scrollEl) return;
      fadeHost.style.position = 'relative';
      const bg = 'var(--bg-secondary)';
      if (!fadeTop) {
        fadeTop = document.createElement('div');
        fadeTop.className = 'scroll-edge-fade scroll-edge-fade--top';
        fadeTop.style.background = `linear-gradient(to bottom, ${bg} 0%, transparent 100%)`;
        fadeBot = document.createElement('div');
        fadeBot.className = 'scroll-edge-fade scroll-edge-fade--bottom';
        fadeBot.style.background = `linear-gradient(to top, ${bg} 0%, transparent 100%)`;
        fadeHost.appendChild(fadeTop);
        fadeHost.appendChild(fadeBot);
      }
      const updateFade = () => {
        const r = scrollEl.getBoundingClientRect();
        const cr = fadeHost.getBoundingClientRect();
        if (r.height === 0) { fadeTop.style.opacity = '0'; fadeBot.style.opacity = '0'; return; }
        fadeTop.style.top = (r.top - cr.top) + 'px';
        // -1: `bottom` resolves against the modal's PADDING box, but cr is the
        // border-box rect (1px border) — the raw offset leaves the fade 1px
        // high, exactly exposing the table-wrap's bottom border line. Extend
        // one pixel lower so the fade's solid edge covers it.
        fadeBot.style.bottom = (cr.bottom - r.bottom - 1) + 'px';
        const canScroll = scrollEl.scrollHeight > scrollEl.clientHeight + 2;
        fadeTop.style.opacity = (canScroll && scrollEl.scrollTop > 2) ? '1' : '0';
        fadeBot.style.opacity = (canScroll && scrollEl.scrollTop + scrollEl.clientHeight < scrollEl.scrollHeight - 2) ? '1' : '0';
      };
      scrollEl.addEventListener('scroll', updateFade, { passive: true });
      if (fadeObserver) fadeObserver.disconnect();
      if (typeof ResizeObserver !== 'undefined') { fadeObserver = new ResizeObserver(updateFade); fadeObserver.observe(scrollEl); }
      requestAnimationFrame(updateFade);
      setTimeout(updateFade, 300);
    }

    // ── Program-shortcut view ──
    // Rebuilds the body (mirrors renderGlobalView) so toggling back from the
    // global view always restores the program table, even after renderGlobalView
    // replaced the body's innerHTML.
    function renderProgramView() {
      const body = document.getElementById('shortcuts-body');
      if (!body) return;
      body.innerHTML = `
        <p style="font-size:11px;color:var(--text-muted);margin-bottom:8px">${i18n.t('dialog.shortcutsDesc')}</p>
        <div class="table-wrap">
          <table class="table">
            <thead><tr><th class="col-shortcut">${i18n.t('dialog.colShortcut')}</th><th>${i18n.t('dialog.colAction')}</th><th>${i18n.t('dialog.colModes')}</th></tr></thead>
            <tbody id="shortcuts-tbody"></tbody>
          </table>
        </div>`;
      renderRows();
      renderActions();
      setupEdgeFade(body.querySelector('.table-wrap'));
    }

    function renderRows() {
      const tbody = document.getElementById('shortcuts-tbody');
      if (!tbody) return;
      const list = Shortcuts.getAll();
      tbody.innerHTML = list.map(s => {
        const modeLabel = (s.modes && s.modes.length === 2) ? i18n.t('mode.labelBoth')
          : (s.modes && s.modes[0] === 'edit') ? i18n.t('mode.labelEdit')
          : i18n.t('mode.labelUse');
        return `
        <tr class="shortcut-row" data-id="${escapeHtml(s.id)}">
          <td class="col-shortcut"><code style="font-family:inherit;font-weight:600;background:var(--bg-tertiary);padding:2px 8px;border-radius:var(--radius-sm);font-size:12px;color:var(--accent);white-space:nowrap">${escapeHtml(s.key)}</code></td>
          <td style="font-size:12px;color:var(--text-secondary)">${escapeHtml(s.desc)}</td>
          <td style="font-size:11px;color:var(--text-muted)">${escapeHtml(modeLabel)}</td>
        </tr>
      `}).join('');
      bindRowClicks();
    }

    function bindRowClicks() {
      const tbody = document.getElementById('shortcuts-tbody');
      if (!tbody) return;
      tbody.querySelectorAll('.shortcut-row').forEach(row => {
        row.style.cursor = 'pointer';
        row.addEventListener('click', () => {
          if (globalRecording) cancelGlobalRecording();
          if (shortcutsRecording && shortcutsRecording.id === row.dataset.id) {
            cancelRecording();
            return;
          }
          if (shortcutsRecording) cancelRecording();
          const id = row.dataset.id;
          shortcutsRecording = { id, row };
          row.classList.add('row--selected');
          const code = row.querySelector('code');
          code.textContent = i18n.t('dialog.pressNewKey');
          code.style.color = 'var(--danger)';
          code.style.background = 'var(--bg-tertiary)';
          code.style.fontWeight = '700';
        });
      });
    }

    function cancelRecording() {
      if (!shortcutsRecording) return;
      const { row } = shortcutsRecording;
      row.classList.remove('row--selected');
      const code = row.querySelector('code');
      code.style.color = 'var(--accent)';
      code.style.background = 'var(--bg-tertiary)';
      code.style.fontWeight = '';
      const list = Shortcuts.getAll();
      const item = list.find(s => s.id === shortcutsRecording.id);
      code.textContent = item ? item.key : '';
      shortcutsRecording = null;
    }

    function applyRecording(keyStr) {
      if (!shortcutsRecording) return;
      const { id, row } = shortcutsRecording;
      // Reject combos already bound to a DIFFERENT program action (keeps the
      // recorder open so the user can try another combo).
      const norm = (s) => s.split('+').map(p => p.trim()).sort().join('+');
      const target = norm(keyStr);
      const clash = Shortcuts.getAll().find(s => s.id !== id && norm(s.key) === target);
      if (clash) {
        Toast.warning(i18n.t('dialog.shortcutTaken', { action: clash.desc }));
        return;
      }
      Shortcuts.setBinding(id, keyStr);
      row.classList.remove('row--selected');
      const code = row.querySelector('code');
      code.textContent = keyStr;
      code.style.color = 'var(--accent)';
      code.style.background = 'var(--bg-tertiary)';
      code.style.fontWeight = '';
      shortcutsRecording = null;
    }

    // ── Global-shortcut view ──
    // Build the list of bound presets/groups for the current skin. Each entry:
    // { key: "preset:1"|"group:2", name, type ('preset'|'group'), shortcut }
    // For presets, `name` is prefixed with the group path (ancestor group names
    // joined by ' / '), mirroring the use-mode preset tree location.
    function presetGroupPath(presetId, groups) {
      const byId = new Map(groups.map(g => [g.id, g]));
      // DFS the group forest; return the ancestor chain (root→inner) whose last
      // group directly contains presetId.
      function search(groupId, chain) {
        const g = byId.get(groupId);
        if (!g || !g.children) return null;
        for (const c of g.children) {
          if (c.type === 'preset' && c.id === presetId) return chain;
          if (c.type === 'group') {
            const found = search(c.id, [...chain, c.id]);
            if (found) return found;
          }
        }
        return null;
      }
      for (const g of groups) {
        const chain = search(g.id, [g.id]);
        if (chain) return chain.map(id => (byId.get(id) || {}).name).filter(Boolean).join(' / ');
      }
      return '';  // not in any group (root-level / orphan)
    }
    // Ancestor path of a group (root→parent, EXCLUDING the group itself), joined
    // by ' / '. Empty if the group is at the root level.
    function groupAncestorPath(groupId, groups) {
      const byId = new Map(groups.map(g => [g.id, g]));
      function search(curId, chain) {
        const g = byId.get(curId);
        if (!g || !g.children) return null;
        for (const c of g.children) {
          if (c.type === 'group') {
            if (c.id === groupId) return chain;
            const found = search(c.id, [...chain, c.id]);
            if (found) return found;
          }
        }
        return null;
      }
      for (const g of groups) {
        const chain = search(g.id, [g.id]);
        if (chain) return chain.map(id => (byId.get(id) || {}).name).filter(Boolean).join(' / ');
      }
      return '';
    }
    function getGlobalRows() {
      const presets = state.get('presets') || [];
      const groups = state.get('groups') || [];
      const rows = [];
      for (const p of presets) {
        const sc = p && p.meta && p.meta.shortcut;
        if (sc) {
          const path = presetGroupPath(p.id, groups);
          const baseName = (p.meta && p.meta.name) || i18n.t('preset.fallbackName', { id: p.id });
          rows.push({
            key: 'preset:' + p.id,
            name: path ? `${path} / ${baseName}` : baseName,
            type: 'preset', shortcut: sc,
          });
        }
      }
      for (const g of groups) {
        // Only table/checkbox groups can have a global shortcut (plain groups
        // can't bind one), so any group row here is a table group.
        if (g && g.shortcut) {
          const path = groupAncestorPath(g.id, groups);
          const baseName = g.name || i18n.t('dialog.globalTypeTable');
          rows.push({
            key: 'group:' + g.id,
            name: path ? `${path} / ${baseName}` : baseName,
            type: 'group', shortcut: g.shortcut,
          });
        }
      }
      return rows;
    }

    function renderGlobalView() {
      const body = document.getElementById('shortcuts-body');
      if (!body) return;
      const skin = state.get('selectedSkin');
      const rows = skin ? getGlobalRows() : [];

      let tableHtml;
      if (!skin) {
        tableHtml = `<p style="font-size:12px;color:var(--text-muted);padding:12px 0">${escapeHtml(i18n.t('dialog.globalNoSkin'))}</p>`;
      } else if (rows.length === 0) {
        tableHtml = `<p style="font-size:12px;color:var(--text-muted);padding:12px 0">${escapeHtml(i18n.t('dialog.globalEmpty'))}</p>`;
      } else {
        tableHtml = `
          <div class="table-wrap">
            <table class="table">
              <thead><tr>
                <th class="col-shortcut">${i18n.t('dialog.colShortcut')}</th>
                <th class="col-name">${i18n.t('dialog.colName')}</th>
                <th>${i18n.t('dialog.colType')}</th>
              </tr></thead>
              <tbody id="shortcuts-tbody-global">
                ${rows.map((r, i) => `
                  <tr class="shortcut-row${globalSelected.has(r.key) ? ' row--selected' : ''}" data-sel-key="${escapeHtml(r.key)}" data-row-index="${i}">
                    <td class="col-shortcut"><code style="font-family:inherit;font-weight:600;background:var(--bg-tertiary);padding:2px 8px;border-radius:var(--radius-sm);font-size:12px;color:var(--shortcut);white-space:nowrap">${escapeHtml(r.shortcut)}</code></td>
                    <td class="col-name" style="font-size:12px;color:var(--text-secondary)">${escapeHtml(r.name)}</td>
                    <td style="font-size:11px;color:var(--text-muted)">${escapeHtml(r.type === 'group' ? i18n.t('dialog.globalTypeTable') : i18n.t('dialog.globalTypePreset'))}</td>
                  </tr>
                `).join('')}
              </tbody>
            </table>
          </div>`;
      }

      body.innerHTML = `
        <p style="font-size:11px;color:var(--text-muted);margin-bottom:8px">${i18n.t('dialog.shortcutsDesc')}</p>
        ${tableHtml}
      `;

      // Wire row selection: click = single, Ctrl/Cmd+click = toggle,
      // Shift+click = range from anchor — same model as the edit-mode op list.
      const allKeys = rows.map(r => r.key);
      const tbody = document.getElementById('shortcuts-tbody-global');
      if (tbody) {
        tbody.querySelectorAll('.shortcut-row').forEach(row => {
          row.style.cursor = 'pointer';
          row.addEventListener('click', (e) => {
            if (globalRecording) cancelGlobalRecording();
            applyGlobalSel(row.dataset.selKey, {
              additive: e.ctrlKey || e.metaKey,
              range: e.shiftKey,
            }, allKeys);
          });
        });
      }
      renderActions();
      setupEdgeFade(body.querySelector('.table-wrap'));
    }

    // Render the footer actions for the current view. Program view keeps the
    // Reset + Close buttons; global view adds Rebind (warning) + Delete at the
    // right edge, plus a selection-count label.
    function renderActions() {
      const actions = overlay.querySelector('.modal__actions');
      if (!actions) return;
      const count = globalSelected.size;
      if (view === 'program') {
        actions.innerHTML = `
          <button class="btn btn--secondary" id="shortcuts-reset">${i18n.t('dialog.resetDefault')}</button>
          <button class="btn btn--primary" id="shortcuts-close">${i18n.t('dialog.close')}</button>`;
        const resetBtn = document.getElementById('shortcuts-reset');
        if (resetBtn) resetBtn.addEventListener('click', () => {
          Shortcuts.init({});
          state.set('shortcutBindings', {});
          if (shortcutsRecording) cancelRecording();
          renderRows();
        });
      } else {
        actions.innerHTML = `
          <span class="shortcuts-toolbar__count">${i18n.t('dialog.globalSelectedCount', { count })}</span>
          <button class="btn btn--warning" id="global-rebind" ${count < 1 ? 'disabled' : ''}>${i18n.t('dialog.globalRebind')}</button>
          <button class="btn btn--danger" id="global-clear" ${count < 1 ? 'disabled' : ''}>${i18n.t('dialog.globalClear')}</button>
          <button class="btn btn--primary" id="shortcuts-close">${i18n.t('dialog.close')}</button>`;
        const rebindBtn = document.getElementById('global-rebind');
        const clearBtn = document.getElementById('global-clear');
        if (rebindBtn) rebindBtn.addEventListener('click', startGlobalRecording);
        if (clearBtn) clearBtn.addEventListener('click', clearGlobalShortcuts);
      }
      // Re-wire the Close button (its DOM node is recreated each render).
      const closeBtn = document.getElementById('shortcuts-close');
      if (closeBtn) closeBtn.addEventListener('click', close);
    }

    // Selection mirrors the edit-mode operation list (op-table createOpSelection):
    // plain click = single-select (clears rest, sets anchor), Ctrl/Cmd+click =
    // toggle one, Shift+click = range from anchor to this row. `allKeys` is the
    // visible row order (preset:<id> / group:<id>) used to resolve ranges.
    function applyGlobalSel(key, { additive, range }, allKeys) {
      const idx = allKeys.indexOf(key);
      if (range && globalAnchor !== -1 && idx !== -1) {
        const lo = Math.min(globalAnchor, idx);
        const hi = Math.max(globalAnchor, idx);
        if (!additive) globalSelected = new Set();
        for (let i = lo; i <= hi; i++) globalSelected.add(allKeys[i]);
        // anchor unchanged (Shift extends from the anchor)
      } else if (additive) {
        if (globalSelected.has(key)) globalSelected.delete(key);
        else globalSelected.add(key);
        globalAnchor = idx === -1 ? globalAnchor : idx;
      } else {
        globalSelected = new Set([key]);
        globalAnchor = idx === -1 ? -1 : idx;
      }
      // Update selection classes IN PLACE (don't rebuild the table) so the
      // scroll position and row focus are preserved — rebuilding caused a
      // visible "relocate" jump on each click.
      const tbody = document.getElementById('shortcuts-tbody-global');
      if (tbody) {
        tbody.querySelectorAll('.shortcut-row').forEach(row => {
          row.classList.toggle('row--selected', globalSelected.has(row.dataset.selKey));
        });
      }
      renderActions();
    }

    function startGlobalRecording() {
      if (globalSelected.size < 1) return;
      if (shortcutsRecording) cancelRecording();
      const skin = state.get('selectedSkin');
      if (!skin) { Toast.warning(i18n.t('dialog.globalNoSkin')); return; }
      globalRecording = true;
      // Temporarily unregister OS shortcuts so the OS doesn't swallow the combo
      // before the renderer keydown sees it.
      try { api.reloadGlobalShortcuts(null); } catch (e) { /* best-effort */ }
      // Pulse the shortcut cell of each selected row.
      const tbody = document.getElementById('shortcuts-tbody-global');
      if (tbody) {
        tbody.querySelectorAll('.shortcut-row').forEach(row => {
          if (!globalSelected.has(row.dataset.selKey)) return;
          const code = row.querySelector('code');
          if (code) {
            code.textContent = i18n.t('dialog.pressNewKey');
            code.style.color = 'var(--danger)';
            code.style.background = 'var(--bg-tertiary)';
            code.style.fontWeight = '700';
          }
        });
      }
      // Flip the footer actions into capture mode (Cancel replaces Rebind/Delete).
      const actions = overlay.querySelector('.modal__actions');
      if (actions) {
        actions.innerHTML = `
          <span class="shortcuts-toolbar__count">${i18n.t('dialog.globalSelectedCount', { count: globalSelected.size })}</span>
          <button class="btn btn--secondary" id="global-cancel">${i18n.t('dialog.cancel')}</button>
          <button class="btn btn--primary" id="shortcuts-close">${i18n.t('dialog.close')}</button>`;
        const cancelBtn = document.getElementById('global-cancel');
        if (cancelBtn) cancelBtn.addEventListener('click', () => cancelGlobalRecording());
        const closeBtn = document.getElementById('shortcuts-close');
        if (closeBtn) closeBtn.addEventListener('click', close);
      }
    }

    function cancelGlobalRecording() {
      if (!globalRecording) return;
      globalRecording = false;
      const skin = state.get('selectedSkin');
      if (skin) { try { api.reloadGlobalShortcuts(skin); } catch (e) { /* best-effort */ } }
      renderGlobalView();
    }

    async function bindGlobalShortcut(accelerator) {
      const skin = state.get('selectedSkin');
      if (!skin) { cancelGlobalRecording(); return; }
      // Conflict with a program shortcut → warn, keep recording.
      const appKeys = new Set((window.Shortcuts.getAll ? window.Shortcuts.getAll() : []).map(s => s.key).filter(Boolean));
      if (appKeys.has(accelerator)) {
        Toast.warning(i18n.t('selector.shortcutConflict'));
        return;
      }
      const ids = [...globalSelected];
      const presetIds = ids.filter(k => k.startsWith('preset:')).map(k => parseInt(k.split(':')[1], 10));
      const groupIds = ids.filter(k => k.startsWith('group:')).map(k => parseInt(k.split(':')[1], 10));
      try {
        // Single batched bind: persists all presets + groups in one pass and
        // re-registers once (was: N reloads — one per preset/group — plus a
        // redundant rescan + reload at the end).
        const bindResult = await api.bindGlobalShortcutBatch(skin, presetIds, groupIds, accelerator);
        if (bindResult && !bindResult.success) { Toast.error((bindResult.error) || i18n.t('selector.bindFailed')); }
        Toast.success(i18n.t('selector.bound', { acc: accelerator, count: ids.length }));
        const scan = await api.scanPresets(skin);
        if (scan && scan.success) {
          state.set('presets', scan.data.presets);
          state.set('groups', scan.data.groups);
        }
      } catch (e) {
        Toast.error((e && e.message) || i18n.t('selector.bindFailed'));
      }
      globalRecording = false; // already re-registered above
      globalSelected = new Set();
      globalAnchor = -1;
      renderGlobalView();
    }

    async function clearGlobalShortcuts() {
      const skin = state.get('selectedSkin');
      if (!skin) { Toast.warning(i18n.t('dialog.globalNoSkin')); return; }
      const ids = [...globalSelected];
      const presetIds = ids.filter(k => k.startsWith('preset:')).map(k => parseInt(k.split(':')[1], 10));
      const groupIds = ids.filter(k => k.startsWith('group:')).map(k => parseInt(k.split(':')[1], 10));
      try {
        // Batched clear: empty accelerator clears all selected presets + groups
        // in one pass, re-registering once (was: N reloads).
        await api.bindGlobalShortcutBatch(skin, presetIds, groupIds, '');
        Toast.success(i18n.t('selector.cleared'));
        const scan = await api.scanPresets(skin);
        if (scan && scan.success) {
          state.set('presets', scan.data.presets);
          state.set('groups', scan.data.groups);
        }
      } catch (e) {
        Toast.error((e && e.message) || i18n.t('selector.clearFailed'));
      }
      globalSelected = new Set();
      globalAnchor = -1;
      // If no global shortcuts remain, switch to (and lock on) the program view.
      if (getGlobalRows().length === 0) { setView('program'); renderTitle(); }
      else renderGlobalView();
    }

    // ── Title toggle + view switch ──
    // The title is a click-toggle only when global shortcuts exist; otherwise
    // the global view is hidden and the title is a plain (non-clickable) label.
    function renderTitle() {
      const titleEl = document.getElementById('shortcuts-title');
      if (!titleEl) return;
      const hasGlobal = getGlobalRows().length > 0;
      titleEl.classList.toggle('modal__title--toggle', hasGlobal);
      if (!hasGlobal) {
        titleEl.innerHTML = i18n.t('dialog.shortcutsTitle');
        return;
      }
      const isProgram = view === 'program';
      titleEl.innerHTML = `${isProgram ? i18n.t('dialog.shortcutsTitle') : i18n.t('dialog.shortcutsTitleGlobal')}<span class="modal__title-hint">${i18n.t('dialog.clickToSwitch')}</span>`;
    }

    function setView(v) {
      if (v === view) return;
      if (globalRecording) cancelGlobalRecording();
      if (shortcutsRecording) cancelRecording();
      globalSelected = new Set();
      globalAnchor = -1;
      const from = view;
      view = v;
      renderTitle();
      // Slide transition (mirrors the skin-list / mode-switch animation):
      // global→program: global exits left, program enters left.
      // program→global: program exits right, global enters right.
      const body = document.getElementById('shortcuts-body');
      const ANIM = ['mode-anim--exit-left', 'mode-anim--enter-left', 'mode-anim--exit-right', 'mode-anim--enter-right'];
      const PHASE = 200; // matches --mode-anim-dur (0.2s)
      const toProgram = v === 'program';
      const exitCls = toProgram ? 'mode-anim--exit-left' : 'mode-anim--exit-right';
      const enterCls = toProgram ? 'mode-anim--enter-right' : 'mode-anim--enter-left';
      if (!body) {
        if (v === 'program') renderProgramView();
        else renderGlobalView();
        return;
      }
      body.classList.remove(...ANIM);
      void body.offsetWidth;
      body.classList.add(exitCls);
      setTimeout(() => {
        body.classList.remove(exitCls);
        if (v === 'program') renderProgramView();
        else renderGlobalView();
        void body.offsetWidth;
        body.classList.add(enterCls);
        setTimeout(() => body.classList.remove(enterCls), PHASE);
      }, PHASE);
    }

    const overlay = document.createElement('div');
    ModalUtils.showOverlay(overlay);
    overlay.id = 'shortcuts-dialog';
    overlay.innerHTML = `
      <div class="modal" style="min-width:480px;max-width:620px">
        <div class="modal__title modal__title--toggle" id="shortcuts-title"></div>
        <div class="modal__body" id="shortcuts-body"></div>
        <div class="modal__actions"></div>
      </div>
    `;

    // close + onKey must be defined BEFORE the views render: renderProgramView/
    // renderGlobalView → renderActions() binds the Close button to `close`, and
    // onKey is referenced inside close(). Declaring them up front avoids the
    // const temporal-dead-zone ReferenceError that otherwise broke closing.
    const close = async () => {
      // Cancel any active recorder first so OS shortcuts get re-registered.
      if (globalRecording) {
        globalRecording = false;
        const skin = state.get('selectedSkin');
        if (skin) { try { api.reloadGlobalShortcuts(skin); } catch (e) { /* best-effort */ } }
      }
      shortcutsRecording = null;
      const raw = Shortcuts.getRawBindings();
      await api.saveShortcuts(raw);
      document.removeEventListener('keydown', onKey);
      ModalUtils.fadeOutOverlay(overlay, () => overlay.remove());
    };

    // Unified keydown: route to whichever recorder is active.
    const onKey = (e) => {
      if (e.key === 'Escape') {
        if (globalRecording) { e.preventDefault(); cancelGlobalRecording(); return; }
        if (shortcutsRecording) { e.preventDefault(); cancelRecording(); return; }
        close();
        return;
      }
      if (globalRecording) {
        e.preventDefault();
        e.stopPropagation();
        const acc = window.Shortcuts.keyToAccelerator(e);
        if (acc) bindGlobalShortcut(acc);
        return;
      }
      if (shortcutsRecording) {
        e.preventDefault();
        e.stopPropagation();
        const keyStr = Shortcuts.keyToString(e);
        if (keyStr) applyRecording(keyStr);
      }
    };

    document.body.appendChild(overlay);
    renderTitle();
    if (view === 'program') renderProgramView();
    else renderGlobalView();

    ModalUtils.bindOverlayDismiss(overlay, close);
    overlay.querySelector('#shortcuts-title').addEventListener('click', () => {
      // Only toggle when global shortcuts exist (otherwise the global view is hidden).
      if (getGlobalRows().length === 0) return;
      setView(view === 'program' ? 'global' : 'program');
    });
    document.addEventListener('keydown', onKey);
  }

  // ── Global wheel handler for number inputs (hover-to-scroll, no focus needed) ──
  document.addEventListener('wheel', (e) => {
    const target = e.target.closest('input[type="number"]');
    if (!target) return;
    e.preventDefault();
    const step = parseFloat(target.step) || 1;
    let delta = e.deltaY > 0 ? -step : step;
    if (e.shiftKey) delta *= 10;
    if (e.ctrlKey) delta *= 0.1;
    let newVal = (parseFloat(target.value) || 0) + delta;
    // Round to step precision to avoid floating-point artifacts (e.g. 0.30000000000000004).
    const decimals = (String(step).split('.')[1] || '').length;
    if (decimals > 0) newVal = parseFloat(newVal.toFixed(decimals));
    const min = target.min !== '' ? parseFloat(target.min) : -Infinity;
    const max = target.max !== '' ? parseFloat(target.max) : Infinity;
    newVal = Math.max(min, Math.min(max, newVal));
    // Skip forbidden values (e.g. AnimationFramerate forbids 0): keep stepping
    // in the same direction until we land on a permitted value.
    const forbiddenRaw = target.dataset.forbidden;
    if (forbiddenRaw) {
      const forbidden = forbiddenRaw.split(',').map(Number);
      let guard = 0;
      while (forbidden.includes(newVal) && guard < 10) {
        newVal = Math.max(min, Math.min(max, newVal + delta));
        guard++;
      }
    }
    target.value = newVal;
    target.dispatchEvent(new Event('change', { bubbles: true }));
    if (window.Sfx) Sfx.play('tick');
  }, { passive: false });

  // ── Wheel over a <select> changes its selection (hover-to-scroll, no click needed) ──
  document.addEventListener('wheel', (e) => {
    const sel = e.target.closest('select');
    if (!sel || sel.disabled) return;
    e.preventDefault();
    const opts = sel.options;
    if (!opts.length) return;
    let idx = sel.selectedIndex;
    idx += e.deltaY > 0 ? 1 : -1;
    if (idx < 0) idx = 0;
    if (idx > opts.length - 1) idx = opts.length - 1;
    if (idx !== sel.selectedIndex) {
      sel.selectedIndex = idx;
      sel.dispatchEvent(new Event('change', { bubbles: true }));
    }
  }, { passive: false });

  // Suppress WebView2/Edge built-in shortcuts that conflict with app shortcuts.
  document.addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === 'g') { e.preventDefault(); }
  }, true);

  // ── Esc/Enter confirm: delegate to InputConfirm module ──
  // Replaces the hardcoded global handler. Enter blurs <input> (not textarea);
  // Escape blurs any focused element in edit mode.
  document.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape' && e.key !== 'Enter') return;
    const isModal = !!document.querySelector('.modal-overlay') || !document.getElementById('info-overlay')?.hidden;
    if (isModal) return;
    const activeEl = document.activeElement;
    if (!activeEl || activeEl === document.body) return;
    if (e.key === 'Enter') {
      if (activeEl.tagName !== 'INPUT') return;
      e.preventDefault();
      activeEl.blur();
    } else {
      // <input> Escape (restore + cancel) is handled by InputConfirm; skip here.
      if (activeEl.tagName === 'INPUT') return;
      if (state.get('appMode') === 'edit') { e.preventDefault(); activeEl.blur(); }
    }
  });

  // Auto-attach Enter/Escape confirm to all current + future inputs.
  if (window.InputConfirm && typeof window.InputConfirm.observe === 'function') {
    window.InputConfirm.observe();
  }

  // ── Global keydown handler for number inputs (Shift+Arrow = 10x) ──
  document.addEventListener('keydown', (e) => {
    if (!(e.key === 'ArrowUp' || e.key === 'ArrowDown')) return;
    const target = e.target.closest('input[type="number"]');
    if (!target || document.activeElement !== target) return;
    e.preventDefault();
    const step = parseFloat(target.step) || 1;
    let delta = e.key === 'ArrowUp' ? step : -step;
    if (e.shiftKey) delta *= 10;
    if (e.ctrlKey) delta *= 0.1;
    const newVal = (parseFloat(target.value) || 0) + delta;
    const min = target.min !== '' ? parseFloat(target.min) : -Infinity;
    const max = target.max !== '' ? parseFloat(target.max) : Infinity;
    target.value = Math.max(min, Math.min(max, newVal));
    target.dispatchEvent(new Event('change', { bubbles: true }));
  });

  // ── Keyboard shortcuts ──
  document.addEventListener('keydown', async (e) => {
    // Swallow a BARE Alt keydown: on Windows/WebView2, pressing Alt alone
    // activates the window's system menu bar, which steals mouse tracking and
    // stops mousemove events (so cursor particles freeze) until Alt is pressed
    // again. preventDefault here keeps the webview's mouse tracking intact.
    // Alt combos (Alt+key) are unaffected — the menu only activates on lone Alt.
    if (e.key === 'Alt' && !e.ctrlKey && !e.shiftKey && !e.metaKey) {
      e.preventDefault();
    }
    // Suppress the webview's native find-in-page (Ctrl+F).
    if (e.key === 'f' && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
    }
    const activeEl = document.activeElement;
    const isInput = activeEl && activeEl.closest('input, textarea, select, [contenteditable]');
    const isButton = activeEl && activeEl.closest('button');
    const _rec = document.getElementById('shortcut-recorder');
    const _info = document.getElementById('info-overlay');
    const isModal = !!document.querySelector('.modal-overlay') || (_rec && _rec.style.display !== 'none') || (_info && !_info.hidden);

    // Escape clears the current selection (single or multi) in edit mode — but
    // ONLY when the keydown's target was NOT a focusable element (so a focused
    // input/button keeps its own Escape behavior: the dedicated blur handler at
    // the top blurs the field; the selection is cleared only on a subsequent
    // Escape when nothing is focused). Prompt to save unsaved edits before
    // discarding the selection. (Buttons excluded: a focused "add" button should
    // not block Esc from clearing the just-added selection.)
    const escTargetIsFocusable = e.target && e.target !== document.body
      && e.target.matches && e.target.matches('input, textarea, select, [contenteditable]');
    // Don't clear selection while a color picker popover is open.
    if (e.key === 'Escape' && state.get('appMode') === 'edit' && !isModal && !escTargetIsFocusable && !document.querySelector('.cp-popover')) {
      // First ESC: clear the active operation-table selection (ini/file/tint
      // rows), if any. Only when none is selected does ESC proceed to clear the
      // preset selection — so a single ESC cancels the innermost selection first.
      const activeTabEl = document.querySelector('.tab-content--active');
      const editorFor = (id, name) => id && document.getElementById(id) === activeTabEl ? window[name] : null;
      const ed = editorFor('tab-ini', 'IniEditor') || editorFor('tab-files', 'FileCopyEditor') || editorFor('tab-tint', 'TintEditor') || editorFor('tab-layer', 'LayerEditor');
      if (ed && typeof ed.hasSelection === 'function' && ed.hasSelection()) {
        if (window.Sfx) Sfx.play('check-off');
        if (typeof ed.clearSelection === 'function') ed.clearSelection();
        return;
      }
      // Next: clear activation-binding selection (innermost after op-tables).
      if (window.ActivationBinding && window.ActivationBinding.hasSelection()) {
        window.ActivationBinding.clearSelection();
        return;
      }
      const proceed = async () => {
        if (window.PresetList && typeof window.PresetList.confirmSwitchIfDirty === 'function') {
          if (!await window.PresetList.confirmSwitchIfDirty()) return;
        }
        if (window.PresetList && typeof window.PresetList.clearSelection === 'function') {
          window.PresetList.clearSelection();
        }
      };
      proceed();
      return;
    }
    // Use mode: Escape is layered — cancel right-click (shortcut) selection
    // first, then clear preset/checkbox-group selection, then deselect the skin.
    if (e.key === 'Escape' && state.get('appMode') === 'use' && !isModal && !escTargetIsFocusable && !document.querySelector('.cp-popover')) {
      // 1. Right-click shortcut selection (or active recorder).
      if (window.PresetSelector && typeof window.PresetSelector.hasShortcutSelection === 'function' && window.PresetSelector.hasShortcutSelection()) {
        if (typeof window.PresetSelector.clearShortcutSelection === 'function') window.PresetSelector.clearShortcutSelection();
        return;
      }
      // 2. Preset / checkbox-group selection.
      const ap = state.get('activePresets') || {};
      const atg = state.get('activeTableGroups') || {};
      const hasSel = Object.keys(ap).length > 0 || Object.keys(atg).length > 0;
      if (hasSel) {
        state.setMultiple({ activePresets: {}, activeTableGroups: {} });
      } else {
        // 3. Deselect the skin (back to welcome/selector).
        api.setLastSkin(null);
        state.set('selectedSkin', null);
      }
      return;
    }

    if (e.key === 'Tab') {
      if (isModal) {
        e.preventDefault();
        const modal = document.querySelector('.modal-overlay .modal');
        if (modal) {
          const focusable = modal.querySelectorAll('button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])');
          const els = Array.from(focusable).filter(el => el.offsetParent !== null);
          if (els.length > 0) {
            const current = els.indexOf(document.activeElement);
            if (e.shiftKey) {
              const next = current <= 0 ? els.length - 1 : current - 1;
              els[next].focus();
            } else {
              const next = current >= els.length - 1 ? 0 : current + 1;
              els[next].focus();
            }
          }
        }
      } else if (!isInput) {
        const editorVisible = document.getElementById('view-editor')?.classList.contains('view--active');
        const noFocus = !activeEl || activeEl === document.body;
        if (editorVisible && noFocus) {
          e.preventDefault();
          const activeTab = document.querySelector('.tab-content--active');
          if (activeTab) {
            const first = activeTab.querySelector(
              'input:not([disabled]), select:not([disabled]), button:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
            );
            if (first) first.focus();
          }
        } else if (!editorVisible) {
          // Use mode: Tab is disabled (no cycling outside editor/modal).
          e.preventDefault();
        }
      }
    }

    if (e.key === ' ' && !isInput && !isModal && !isButton) {
      e.preventDefault();
    }

    if (e.key === 'Enter' && !isInput && !isModal && !isButton) {
      e.preventDefault();
    }

    if (e.key >= '1' && e.key <= '5' && !isInput && !isModal && state.get('appMode') === 'edit') {
      // Number-key tab switching only when the editor is actually usable:
      // not multi-select, not the empty/no-selection state, not a plain group.
      if (state.get('multiSelectActive')) return;
      const sp = state.get('selectedPreset');
      const sg = state.get('selectedGroup');
      if (sp == null && sg == null) return; // empty state — tabs disabled
      if (sg != null) {
        const g = (state.get('groups') || []).find(x => x.id === sg);
        if (g && g.type !== 'table') return;
      }
      const tabs = ['basic', 'ini', 'files', 'tint', 'layer'];
      const idx = parseInt(e.key) - 1;
      // Route through PresetEditor's shared activateTab (the same path as a
      // click): plays the sound, moves the indicator, runs layout — so number-
      // keys never drift out of sync with click/wheel tab switching.
      if (window.PresetEditor && typeof window.PresetEditor.activateTabByName === 'function') {
        window.PresetEditor.activateTabByName(tabs[idx]);
      }
    }

    const action = Shortcuts.matchAction(e);
    // While the shortcut recorder is open, suppress ALL program shortcuts so
    // the recorded combo can't accidentally trigger one (e.g. Ctrl+E toggle).
    // Exception: Space/Enter on a focused button must still activate it.
    if (action) {
      const _recEl = document.getElementById('shortcut-recorder');
      const recorderOpen = _recEl && _recEl.style.display !== 'none';
      const activatingButton = isButton && (e.key === ' ' || e.key === 'Enter');
      if (recorderOpen && !activatingButton) {
        e.preventDefault();
        return;
      }
    }
    if (!action) return;
    // Disable custom shortcuts while any modal/dialog overlay is open
    if (isModal) return;
    // Disable all action shortcuts when no skin is selected
    if (!state.get('selectedSkin')) return;

    const shortcutDef = Shortcuts.getAll().find(s => s.id === action);
    if (shortcutDef && shortcutDef.modes && !shortcutDef.modes.includes(state.get('appMode'))) return;

    switch (action) {
      case 'save':
        // Skip when there's nothing to save. Group mode: only when dirty.
        // Preset mode: dirty OR new preset (allow continuous saving).
        if (state.get('selectedGroup') != null) {
          if (!state.get('presetDirty')) break;
        } else {
          if (!state.get('presetDirty') && state.get('selectedPreset') !== '__new__') break;
        }
        e.preventDefault();
        if (window.PresetEditor && typeof window.PresetEditor.doSave === 'function') {
          window.PresetEditor.doSave();
        }
        break;

      case 'new-preset':
        if (state.get('appMode') !== 'edit') break;
        e.preventDefault();
        actionNewPreset();
        break;

      case 'new-group':
        if (state.get('appMode') !== 'edit') break;
        e.preventDefault();
        {
          const skin = state.get('selectedSkin');
          if (!skin) { Toast.warning(i18n.t('toast.selectSkinFirst')); break; }
          if (window.PresetList && typeof window.PresetList.createGroupWithSelected === 'function') {
            window.PresetList.createGroupWithSelected();
          }
        }
        break;

      case 'new-table-group':
        if (state.get('appMode') !== 'edit') break;
        e.preventDefault();
        {
          document.getElementById('btn-new-table-group')?.click();
        }
        break;

      case 'copy-item':
        if (state.get('appMode') !== 'edit') break;
        if (isInput) break;
        e.preventDefault();
        if (window.PresetList && typeof window.PresetList.duplicateSelected === 'function') {
          window.PresetList.duplicateSelected();
        }
        break;

      case 'copy-actions':
        if (state.get('appMode') !== 'edit') break;
        // Only copy when NOT focused in an input (let native text copy work in
        // inputs) AND when rows are actually selected. copyActions returns true
        // when it copied; otherwise fall through (no preventDefault) so the
        // browser's default is untouched.
        if (isInput) break;
        if (window.PresetEditor && typeof window.PresetEditor.copyActions === 'function') {
          if (window.PresetEditor.copyActions()) e.preventDefault();
        }
        break;

      case 'paste-actions':
        if (state.get('appMode') !== 'edit') break;
        // Only paste when NOT focused in an input — let native text paste work
        // in inputs.
        if (isInput) break;
        e.preventDefault();
        if (window.PresetEditor && typeof window.PresetEditor.pasteActions === 'function') {
          window.PresetEditor.pasteActions();
        }
        break;

      case 'apply':
        if (isInput || isModal || isButton) break;
        e.preventDefault();
        actionApply();
        break;

      case 'refresh':
        e.preventDefault();
        actionRefresh();
        break;

      case 'toggle-mode':
        if (isInput || isModal) break;
        e.preventDefault();
        if (!btnToggleMode.disabled) btnToggleMode.click();
        break;
    }
  });

  // ── Suppress WebView2's default native context menu ──
  // (Only the app-level native menu is suppressed here.) Preset rows in
  // preset-selector.js attach their own contextmenu handler + preventDefault;
  // preventDefault is idempotent and we do NOT stopPropagation, so those custom
  // right-click flows (shortcut binding) keep working.
  document.addEventListener('contextmenu', (e) => {
    e.preventDefault();
  });

  // ── Boot ──
  init();
})();
