// Preset selector — use mode: displays preset tree with radio selection per group + hover preview
(function () {
  const viewEl = document.getElementById('view-selector');

  let hoverTimer = null;
  let resetTimer = null;
  // Whether the CURRENT panel content carries actual preview media (a preset
  // with a previewPath). A no-preview render (name + placeholder) is NOT kept
  // when the cursor moves onto the panel — only real media earns the keep.
  let lastPreviewHasMedia = false;
  // Arm the 1s hover-restore timer shared by every item-leave path. At FIRE
  // time it re-checks whether the pointer is over the preview panel — the
  // panel's own mouseenter clears this timer, but that cancel depends on
  // event ordering (the no-preview render paints asynchronously via varsP.then
  // and can reorder the enter/leave pair); :hover at fire time is the robust
  // keep condition. Only applies when the current preview has media: a
  // no-preview hover is never held by the panel.
  function schedulePreviewReset() {
    clearTimeout(resetTimer);
    resetTimer = setTimeout(() => {
      const panel = document.getElementById('preset-preview-panel');
      if (lastPreviewHasMedia && panel && panel.matches(':hover')) return;
      showSelectedPreview();
    }, 1000);
  }
  // Bounded LRU (cap 60): a skin with 200+ presets would otherwise hold 200
  // full-res dataURLs at once. Three-state values per key: null = loading,
  // false = load failed/missing, dataURL = success. `has()` distinguishes
  // "never loaded" (missing key) from the stored false/null states.
  const previewCache = OpTable.createLruMap(60);
  // Tracks every path preload has DISPATCHED a request for, INDEPENDENT of the
  // LRU: preloadPreviews runs on every render(), so without this guard a path
  // evicted from the cap-60 LRU would fail previewCache.has() next render and
  // re-fire getPreviewDataUrl — N presets > cap turns each render into an IPC
  // storm of re-fetches. This Set is the "ever requested" memory; the LRU only
  // bounds how many decoded dataURLs we keep around.
  const preloadedPaths = new Set();
  let previewCacheSkin = null;   // the skin the cache was populated for
  let shortcutSelected = new Set();   // selection keys ("group:<id>" / "preset:<id>")
  let recorderActive = false;          // true while waiting for the next keypress to bind
  // Persisted divider flex — survives re-renders (selectedSkin, appMode, etc).
  let _dividerPanelFlex = null;

  // Shared empty-state markup for the preview panel. MUST be a function (not a
  // module-level const) so i18n.t() runs after the locale dictionaries are
  // loaded — a const would evaluate at IIFE load time, before i18n.load(),
  // and cache raw key names.
  function emptyPreviewHtml() {
    return `<div class="preset-preview-panel__empty">${i18n.t('selector.hoverHint')}<br>${i18n.t('selector.hoverHint2')}<br><br>${i18n.t('selector.clickSelect')}<br>${i18n.t('selector.rightClickShortcut')}<br>${i18n.t('selector.ctrlMulti')}</div>`;
  }

  let _suppressRender = false;
  let _justToggledGid = null;
  let _animDepthBase = 0;
  let _accentHue = 140; // base hue for group underline gradients (per-skin)
  // When set, adds this as a base offset to all new-row animation delays.
  // Used to insert a gap between old rows disappearing and new rows entering
  // when switching child table groups.
  let _enterAnimBaseDelay = 0;
  // Row keys (data-row-key) present on the PREVIOUS render. Rows that appear
  // this render but weren't here last render play the slide-in animation —
  // this covers both activating a checkbox group and expanding a child sub-
  // group (its nested rows are new).
  let _prevRowKeys = new Set();

  // Row-activation state, keyed by ROWKEY (globally unique — a rowKey carries
  // its full gid path, so it identifies a row regardless of which table group
  // owns it). _activationLockedRows: set of locked rowKeys (seed skip + click
  // block). _activationDisabledByRow: rowKey → Set of disabled option keys (render).
  // Both recomputed every render / click.
  const _activationLockedRows = new Set();
  // Option keys that are activation sources currently firing a binding.
  // The selected option matching one of these gets the --source highlight.
  const _activationSrcOptions = new Set();
  const _activationDisabledByRow = new Map();
  // rowKey → Set of individually-disabled option keys (DISABLE-effect targets).
  const _activationDisabledSingles = new Map();
  // "rowKey\x00optionKey" → true for options just disabled (one-shot pulse).
  let _newlyDisabledOptKeys = new Set();
  // Options just UN-disabled (disabled last render, not now) → fade-in pulse.
  let _newlyUndisabledOptKeys = new Set();
  // Previous render's single-disabled keys, for the just-disabled diff.
  let _prevSinglesForAnim = new Set();
  // Previous render's locked rows, to detect the just-locked transition (for
  // the one-shot lock-pulse animation). Updated at end of render.
  let _prevLockedForAnim = new Set();
  // Rows locked now but not last render (set in render(), read in renderTableGroup).
  let _newlyLocked = new Set();
  // Rows unlocked now (locked last render, not now) — also pulse on the transition.
  let _newlyUnlocked = new Set();
  // Rows whose pulse was started manually in the click handler (before the
  // post-fade render). render() skips re-pulsing these so the animation doesn't
  // play twice. Cleared at end of render.
  let _manualPulsedRows = new Set();

  function render() {
    if (_suppressRender) return;
    const skin = state.get('selectedSkin');
    const presets = state.get('presets') || [];
    const groups = state.get('groups') || [];
    const rootChildren = state.get('rootChildren') || [];
    const activePresets = state.get('activePresets') || {};
    // Base hue for group underline gradients: the per-skin accent hue (default
    // 140° lazer green) so the depth color bands follow the active theme.
    _accentHue = (state.get('skinMeta') && state.get('skinMeta').accentHue != null) ? state.get('skinMeta').accentHue : 140;

    if (!skin) {
      // No skin selected: the welcome page (view-welcome) is shown on top via
      // switchView, so leave the selector empty — don't render a noSkin state
      // (it would flash when switching skins before the new data loads).
      viewEl.classList.remove('centered-view');
      viewEl.innerHTML = '';
      return;
    }

    if (presets.length === 0 && groups.length === 0) {
      // Center the card like the welcome view: the centered-view class goes on
      // viewEl (#view-selector) itself, not a wrapper div, so align/justify
      // land on the flex container directly.
      viewEl.classList.add('centered-view');
      viewEl.innerHTML = `
        <div class="card">
          <div class="card__icon">${Icons.use('file')}</div>
          <div class="card__title">${i18n.t('selector.none')}</div>
          <div class="card__desc">${i18n.t('selector.noneHint')}</div>
        </div>
      `;
      return;
    }
    viewEl.classList.remove('centered-view');

    const presetMap = new Map(presets.map(p => [p.id, p]));
    const groupMap = new Map(groups.map(g => [g.id, g]));

    // Drop any selection whose preset id no longer exists in this skin
    let cleaned = false;
    for (const k of Object.keys(activePresets)) {
      const arr = Array.isArray(activePresets[k]) ? activePresets[k] : [];
      const filtered = arr.filter(id => presetMap.has(id));
      if (filtered.length !== arr.length) {
        if (filtered.length > 0) activePresets[k] = filtered;
        else delete activePresets[k];
        cleaned = true;
      }
    }
    if (cleaned) state.set('activePresets', { ...activePresets });

    // Drop stale table expansion/selection state (ids no longer valid).
    const groupIds = new Set(groups.map(g => g.id));
    let tableCleaned = false;
    const atg = state.get('activeTableGroups') || {};
    for (const gid of Object.keys(atg)) {
      if (!groupIds.has(Number(gid))) { delete atg[gid]; tableCleaned = true; }
    }
    const expanded = state.get('tableExpandedChildren') || {};
    const rowSel = state.get('tableRowSelection') || {};
    for (const gid of Object.keys(expanded)) {
      if (!groupIds.has(Number(gid))) { delete expanded[gid]; delete rowSel[gid]; tableCleaned = true; continue; }
      // Ensure Set (config.osp deserializes to array; empty {} = no expansions).
      if (Array.isArray(expanded[gid])) expanded[gid] = new Set(expanded[gid]);
      else if (expanded[gid] && typeof expanded[gid] === 'object' && !(expanded[gid] instanceof Set)) {
        expanded[gid] = new Set(Array.isArray(expanded[gid]) ? expanded[gid] : []);
      }
      const set = expanded[gid];
      const live = new Set([...set].filter(id => groupIds.has(id)));
      if (live.size !== set.size) { expanded[gid] = live; tableCleaned = true; }
    }
    for (const gid of Object.keys(rowSel)) {
      const sel = rowSel[gid];
      const live = {};
      for (const [k, v] of Object.entries(sel)) {
        // Keep preset ids that still exist, and group-selection markers ('group:<id>').
        if (typeof v === 'string' || presetMap.has(v)) live[k] = v;
        else tableCleaned = true;
      }
      if (Object.keys(live).length !== Object.keys(sel).length) rowSel[gid] = live;
    }
    // tableActivations: coarse cleanup only — drop buckets whose srcGid is gone.
    // Fine-grained rowKey/option remap on id changes is handled by backend
    // compact_ids (remap_activations). Here we just shed dead top-level buckets.
    const activations = state.get('tableActivations') || {};
    for (const gid of Object.keys(activations)) {
      if (!groupIds.has(Number(gid))) { delete activations[gid]; tableCleaned = true; }
    }
    if (tableCleaned) {
      state.set('tableExpandedChildren', { ...expanded });
      state.set('tableRowSelection', { ...rowSel });
      state.set('activeTableGroups', { ...atg });
      state.set('tableActivations', { ...activations });
    }

    // Refresh activation state for every table group before rendering, so the
    // disabled/activated classes match the persisted sel (which already holds
    // activation-forced values from prior clicks). Uses a throwaway sel copy so
    // render never mutates state; only the module lock/disable maps update.
    const _activations = state.get('tableActivations') || {};
    const _expanded = state.get('tableExpandedChildren') || {};
    const _rowSel = state.get('tableRowSelection') || {};
    _activationLockedRows.clear();
    _activationSrcOptions.clear();
    _activationDisabledByRow.clear();
    _activationDisabledSingles.clear();
    for (const g of groups) {
      if (g.type !== 'table') continue;
      const selCopy = { ...(_rowSel[g.id] || {}) };
      const act = computeActivationTargets(g.id, groups, _expanded, selCopy, _activations);
      for (const rk of act.lockedValue.keys()) _activationLockedRows.add(rk);
      for (const ok of act.firedSrcOptions) _activationSrcOptions.add(ok);
      for (const [rk, set] of act.disabledOptions) _activationDisabledByRow.set(rk, set);
      for (const [rk, set] of act.disabledSingles) _activationDisabledSingles.set(rk, set);
    }
    // Options disabled now but not last render → one-shot disable pulse.
    _newlyDisabledOptKeys = new Set();
    // Options disabled last render but not now → one-shot re-enable pulse.
    _newlyUndisabledOptKeys = new Set();
    const curSingKeys = new Set();
    for (const [rk, set] of _activationDisabledSingles) {
      for (const k of set) {
        const composite = rk + '\x00' + k;
        curSingKeys.add(composite);
        if (!_prevSinglesForAnim.has(composite)) _newlyDisabledOptKeys.add(composite);
      }
    }
    for (const composite of _prevSinglesForAnim) {
      if (!curSingKeys.has(composite)) _newlyUndisabledOptKeys.add(composite);
    }
    // Rows locked now but NOT last render → play the one-shot lock pulse.
    _newlyLocked = new Set();
    for (const rk of _activationLockedRows) {
      if (!_prevLockedForAnim.has(rk)) _newlyLocked.add(rk);
    }
    // Rows unlocked now (locked last render, not now) → pulse on unlock too.
    _newlyUnlocked = new Set();
    for (const rk of _prevLockedForAnim) {
      if (!_activationLockedRows.has(rk)) _newlyUnlocked.add(rk);
    }

    let html = '<div class="preset-selector"><div class="preset-selector__header">';
    html += '<div class="preset-selector__heading">';
    html += `<h3>${i18n.t('selector.heading')}</h3><span style="font-size:12px;color:var(--text-muted)">${i18n.t('selector.headingHint')}</span>`;
    html += '</div>';
    // Per-skin custom text card (set via the skin-meta dialog): two right-aligned
    // text lines with a vertical bar on the right and a left-fading shadow under
    // the text. When a link URL is set, the whole card is clickable (opens in the
    // external browser) and the bar highlights on hover.
    const skinMeta = state.get('skinMeta') || {};
    const t1 = skinMeta.customText1 || '';
    const t2 = skinMeta.customText2 || '';
    const link = skinMeta.skinLink || '';
    if (t1 || t2) {
      const clickable = !!link;
      html += `<div class="preset-selector__skin-meta${clickable ? ' is-link' : ''}"${clickable ? ` data-link="${escapeHtml(link).replace(/"/g, '&quot;')}"` : ''}>`;
      html += '<div class="preset-selector__skin-meta-text">';
      if (t1) html += `<div data-text="${escapeHtml(t1).replace(/"/g, '&quot;')}" data-full="${escapeHtml(t1).replace(/"/g, '&quot;')}">${escapeHtml(t1)}</div>`;
      if (t2) html += `<div data-text="${escapeHtml(t2).replace(/"/g, '&quot;')}" data-full="${escapeHtml(t2).replace(/"/g, '&quot;')}">${escapeHtml(t2)}</div>`;
      html += '</div>';
      html += '<div class="preset-selector__skin-meta-bar"></div>';
      html += '</div>';
    }
    html += '</div>';
    html += '<div class="preset-selector__body"><div class="preset-selector__list">';

    // Unified root: presets + groups interleaved per rootChildren order.
    const seenPreset = new Set();
    const seenGroup = new Set();
    for (const c of rootChildren) {
      if (c.type === 'preset') {
        const p = presetMap.get(c.id);
        if (p) { html += renderPresetRow(p, activePresets, '__root__'); seenPreset.add(c.id); }
      } else if (c.type === 'group') {
        const g = groupMap.get(c.id);
        if (!g) continue;
        seenGroup.add(c.id);
        if (g.type === 'table') {
          html += renderTableGroup(g, groups, presetMap, activePresets, 0);
        } else {
          html += renderGroupTree(g, groups, presetMap, activePresets, 0);
        }
      }
    }
    // Orphan presets not in any group and not in rootChildren.
    const presetsInTree = new Set();
    function collectPresets(children) {
      if (!children) return;
      for (const c of children) {
        if (c.type === 'preset') presetsInTree.add(c.id);
        else if (c.type === 'group') {
          const g = groupMap.get(c.id);
          if (g) collectPresets(g.children);
        }
      }
    }
    for (const g of groups) collectPresets(g.children);
    for (const p of presets) {
      if (!presetsInTree.has(p.id) && !seenPreset.has(p.id)) {
        html += renderPresetRow(p, activePresets, '__root__');
      }
    }
    // Orphan root groups not in rootChildren and not a child of another group.
    for (const g of groups) {
      if (seenGroup.has(g.id)) continue;
      let isChild = false;
      for (const pg of groups) {
        if (pg.children && pg.children.some(c => c.type === 'group' && c.id === g.id)) { isChild = true; break; }
      }
      if (!isChild) html += renderGroupTree(g, groups, presetMap, activePresets, 0);
    }

    html += '</div>';

    // Draggable divider + preview panel
    html += '<div class="preset-selector__divider" id="preset-divider"></div>';
    html += `
      <div class="preset-preview-panel" id="preset-preview-panel">
        ${emptyPreviewHtml()}
      </div>
    `;

    html += '</div></div>';

    // Warm the preview-image cache for this skin (fire-and-forget)
    preloadPreviews(presets);

    // Preserve list scroll position across re-renders
    const prevList = viewEl.querySelector('.preset-selector__list');
    const savedScroll = prevList ? prevList.scrollTop : 0;
    const prevPreview = viewEl.querySelector('#preset-preview-panel');
    const savedPreviewHtml = prevPreview ? prevPreview.innerHTML : null;
    // Save divider flex from DOM into module var (survives full rebuild).
    if (prevPreview && prevPreview.style.flex) {
      _dividerPanelFlex = prevPreview.style.flex;
    }

    viewEl.innerHTML = html;
    // Set title only on the skin-meta lines that actually overflow (ellipsis),
    // matching the skin-name behavior in app.js updateSkinHeader.
    viewEl.querySelectorAll('.preset-selector__skin-meta-text > div[data-full]').forEach(el => {
      el.title = el.scrollWidth > el.clientWidth ? (el.dataset.full || '') : '';
    });
    // Click the skin-meta card to open its link in the external browser.
    viewEl.querySelectorAll('.preset-selector__skin-meta.is-link').forEach(el => {
      el.addEventListener('click', () => {
        let url = el.dataset.link;
        if (!url) return;
        // opener.openUrl needs a full URL; prepend https:// for bare domains.
        if (!/^[a-z][a-z0-9+.-]*:/i.test(url)) url = 'https://' + url;
        const T = window.__TAURI__;
        if (T && T.opener && T.opener.openUrl) T.opener.openUrl(url);
        else if (window.shell && window.shell.open) window.shell.open(url);
        else window.open(url, '_blank');
      });
    });
    if (savedPreviewHtml) {
      const newPreview = viewEl.querySelector('#preset-preview-panel');
      if (newPreview) newPreview.innerHTML = savedPreviewHtml;
      // The restored content is a listener-less clone: delegation (bound on the
      // persistent viewEl) covers clicks, but the tint-mode selects still need
      // their Dropdown.enhance overlays re-inserted on the fresh nodes. Strip
      // the cloned trigger buttons first or enhance would double them.
      newPreview.querySelectorAll('.dd-trigger').forEach(t => t.remove());
      wireVarsSection();
    }
    // Restore the divider-dragged flex from module var.
    if (_dividerPanelFlex) {
      const newPanel = viewEl.querySelector('#preset-preview-panel');
      const newList = viewEl.querySelector('.preset-selector__list');
      if (newPanel) newPanel.style.flex = _dividerPanelFlex;
      if (newList) newList.style.flex = '1';
    }
    afterRebuild();
    return;

    function afterRebuild() {
    // Suppress the hover flash: after a DOM rebuild the element under the
    // cursor instantly matches :hover, and ANY transition (item background,
    // label color, etc.) plays = visible flash. Disable transitions on every
    // element for one frame so the :hover state applies instantly.
    viewEl.querySelectorAll('*').forEach(el => {
      el.style.transition = 'none';
    });
    requestAnimationFrame(() => {
      viewEl.querySelectorAll('*').forEach(el => {
        el.style.transition = '';
      });
    });

    // After rebuild, mark ONLY newly-selected rows (not in the previous render's
    // selection set) so their gradient animation plays. Already-selected rows
    // that were carried over don't replay.
    const prevSel = window._lastShortcutSel || new Set();
    const currSel = new Set(shortcutSelected);
    viewEl.querySelectorAll('.preset-group__item--shortcut-sel').forEach(el => {
      const eid = parseInt(el.dataset.id, 10);
      const key = Number.isNaN(eid) ? null : (el.dataset.tableToggle ? 'group:' : 'preset:') + eid;
      if (key && !prevSel.has(key)) {
        el.classList.add('preset-group__item--shortcut-anim');
      }
    });
    window._lastShortcutSel = currSel;

    const newList = viewEl.querySelector('.preset-selector__list');
    if (newList && savedScroll) newList.scrollTop = savedScroll;

    // Bind collapse toggle: single-click the header = toggle this group;
    // Shift+click the header = toggle recursively. The arrow is visual only.
    viewEl.querySelectorAll('.preset-group__header').forEach(header => {
      header.addEventListener('click', (e) => {
        // Table group headers have their own click handler (activate/deactivate);
        // skip here so toggleCollapse doesn't also flip `collapsed`.
        if (header.dataset.tableToggle) return;
        const groupId = header.dataset.groupId;
        if (!groupId) return;
        // Sound direction: collapsed→expand = group-open, expanded→collapse =
        // group-close. Read the current state before toggleCollapse flips it.
        const groups0 = state.get('groups') || [];
        const g0 = groups0.find(x => x.id === parseInt(groupId, 10));
        if (window.Sfx) Sfx.play(g0 && g0.collapsed ? 'group-open' : 'group-close');
        if (e.shiftKey) toggleCollapseRecursive(groupId);
        else toggleCollapse(groupId);
      });
      // Hover a group → show its basic info (name/description/preview) in the
      // right preview panel, mirroring how preset rows behave.
      header.addEventListener('mouseenter', () => {
        const gid = parseInt(header.dataset.groupId, 10);
        if (Number.isNaN(gid)) return;
        clearTimeout(resetTimer);
        const groups = state.get('groups') || [];
        const g = groups.find(x => x.id === gid);
        if (!g) return;
        showPreview(
          g.name || '',
          g.description || '',
          g.previewPath || null,
          g.previewKind || 'image',
          g.previewFrames || null,
          g.previewFps || 12,
          'group:' + gid
        );
      });
      header.addEventListener('mouseleave', () => {
        clearTimeout(hoverTimer);
        clearTimeout(resetTimer);
        schedulePreviewReset();
      });
    });

    // Table group header click → toggle expand/collapse.
    viewEl.querySelectorAll('.preset-group__header[data-table-toggle]').forEach(hdr => {
      hdr.addEventListener('click', (e) => {
        const gid = parseInt(hdr.dataset.tableToggle, 10);
        const groups = state.get('groups') || [];
        const g = groups.find(gr => gr.id === gid);
        if (!g) return;
        const current = { ...(state.get('activePresets') || {}) };
        const atg = { ...(state.get('activeTableGroups') || {}) };
        const wasActive = !!atg[gid] || (current[gid] && current[gid].length > 0);
        const expanded = { ...(state.get('tableExpandedChildren') || {}) };
        const allSel = { ...(state.get('tableRowSelection') || {}) };

        // Restore expanded + seed defaults: every row must have a selection.
        // 1. Seed unselected rows with their leftmost option.
        // 2. Expand rows that selected a child table group.
        // Loop until stable.
        const restoreExpanded = () => {
          let changed = true;
          while (changed) {
            changed = false;
            const rows = collectTableRows(g, groups, expanded, 0, null);
            for (const row of rows) {
              // Seed unselected OR stale-selected row → leftmost option. A
              // persisted selection may reference a preset/child-group that no
              // longer exists in this row (deleted, restructured) — re-seed it.
              const cur = allSel[gid][row.rowKey];
              const validKeys = new Set([
                ...row.options.filter(o => o.kind === 'preset').map(o => o.id),
                ...row.options.filter(o => o.kind === 'group').map(o => 'group:' + o.id),
              ]);
              if (cur == null || !validKeys.has(cur)) {
                const first = row.options[0];
                if (first) {
                  allSel[gid][row.rowKey] = first.kind === 'group' ? 'group:' + first.id : first.id;
                  changed = true;
                }
              }
              // Expand child table groups that are selected.
              const val = allSel[gid][row.rowKey];
              if (typeof val === 'string' && val.startsWith('group:')) {
                const childId = parseInt(val.slice(6), 10);
                const owner = parseOwnerGid(row.rowKey, groups, gid);
                if (!expanded[owner]) expanded[owner] = new Set();
                if (!expanded[owner].has(childId)) {
                  expanded[owner].add(childId);
                  changed = true;
                }
              }
            }
          }
        };

        // Derive activePresets[gid] from current rows + selection.
        const deriveActivePresets = () => {
          const rows = collectTableRows(g, groups, expanded, 0, null);
          const sel = allSel[gid] || {};
          const ids = [];
          for (const row of rows) {
            const chosen = sel[row.rowKey];
            const presetOpts = row.options.filter(o => o.kind === 'preset').map(o => o.id);
            if (typeof chosen === 'number' && presetOpts.includes(chosen)) ids.push(chosen);
            else if (typeof chosen !== 'string' && presetOpts.length > 0) ids.push(presetOpts[0]);
          }
          if (ids.length > 0) current[gid] = ids; else delete current[gid];
        };

        const activate = () => {
          if (!expanded[gid] || !(expanded[gid] instanceof Set)) expanded[gid] = new Set();
          if (!allSel[gid]) allSel[gid] = {};
          restoreExpanded();
          deriveActivePresets();
          atg[gid] = true;
        };

        const deactivate = () => {
          delete current[gid];
          delete atg[gid];
          // Clear ALL expanded state for this table group + its nested sub-tables.
          // allSel (row selections) is PRESERVED (persisted).
          const clearExp = (grp) => {
            delete expanded[grp.id];
            for (const c of (grp.children || [])) {
              if (c.type === 'group') {
                const sub = groups.find(x => x.id === c.id);
                if (sub && sub.type === 'table') clearExp(sub);
              }
            }
          };
          clearExp(g);
        };

        if (e.ctrlKey || e.metaKey) {
          if (wasActive) deactivate();
          else activate();
          if (window.Sfx) Sfx.play(wasActive ? 'check-off' : 'check-on');
        } else {
          const activeGids = new Set([...Object.keys(current), ...Object.keys(atg)].map(Number));
          const soleActive = wasActive && activeGids.size === 1 && activeGids.has(gid);
          if (soleActive) {
            deactivate();
          } else {
            for (const k of Object.keys(current)) delete current[k];
            for (const k of Object.keys(atg)) delete atg[k];
            activate();
          }
          if (window.Sfx) Sfx.play(soleActive ? 'check-off' : 'check-on');
        }
        state.setMultiple({
          tableExpandedChildren: expanded,
          tableRowSelection: allSel,
          activePresets: current,
          activeTableGroups: atg,
        });
      });
    });

    // Bind row clicks
    viewEl.querySelectorAll('.preset-group__item').forEach(item => {
      item.addEventListener('click', (e) => {
        if (item.dataset.tableToggle) return; // table header has its own handler
        const groupId = item.dataset.groupId;
        const presetId = parseInt(item.dataset.id, 10);
        const current = state.get('activePresets') || {};
        const atg = state.get('activeTableGroups') || {};
        if (e.ctrlKey || e.metaKey) {
          // Ctrl+click: toggle this preset within the group (multi-select)
          const arr = Array.isArray(current[groupId]) ? current[groupId].slice() : [];
          const idx = arr.indexOf(presetId);
          if (idx >= 0) arr.splice(idx, 1);
          else arr.push(presetId);
          if (arr.length > 0) current[groupId] = arr;
          else delete current[groupId];
          if (window.Sfx) Sfx.play(idx >= 0 ? 'check-off' : 'check-on');
        } else {
          // Plain click: global single-select (clears other presets AND table
          // groups), or deselect if clicking the sole selection.
          const sole = Object.keys(current).length === 0
            && Object.keys(atg).length === 0;
          const isOnlyThis = sole === false
            && Object.keys(current).length === 1
            && Array.isArray(current[groupId])
            && current[groupId].length === 1
            && current[groupId][0] === presetId
            && Object.keys(atg).length === 0;
          if (isOnlyThis) {
            delete current[groupId];
          } else {
            for (const k of Object.keys(current)) delete current[k];
            for (const k of Object.keys(atg)) delete atg[k];
            current[groupId] = [presetId];
          }
          if (window.Sfx) Sfx.play(isOnlyThis ? 'check-off' : 'check-on');
        }
        state.set('activePresets', { ...current });
        state.set('activeTableGroups', { ...atg });
        const panel = document.getElementById('preset-preview-panel');
        const savedWidth = panel ? panel.style.width : null;
        render();
        if (savedWidth) {
          const newPanel = document.getElementById('preset-preview-panel');
          const newList = document.querySelector('.preset-selector__list');
          if (newPanel) newPanel.style.width = savedWidth;
          if (newList && savedWidth) newList.style.width = `calc(100% - ${parseInt(savedWidth) + 4}px)`;
        }
        // Refresh the preview panel for the NEW selection immediately, instead
        // of waiting for mouseleave + the 1s hover-restore timer. The hover
        // path (mouseenter→showPreview) still wins while the pointer is over a
        // row; this only fires on an actual click-select.
        showSelectedPreview();
      });

      // Hover preview
      item.addEventListener('mouseenter', () => {
        // Table-group headers have their own hover handler (showPreview of the
        // group). Skip here so this preset-row handler doesn't look up a preset
        // by the group's id (ids can overlap) and show the wrong preview.
        if (item.dataset.tableToggle) return;
        clearTimeout(resetTimer);
        const presetId = parseInt(item.dataset.id, 10);
        const preset = presets.find(p => p.id === presetId);
        const desc = (preset?.meta?.description || '').trim();
        const presetName = preset?.meta?.name || i18n.t('preset.fallbackName', { id: presetId });
        const previewPath = preset?.meta?.previewPath || null;
        const previewKind = preset?.meta?.previewKind || 'image';
        const previewFrames = preset?.meta?.previewFrames || null;
        const previewFps = preset?.meta?.previewFps || 12;
        showPreview(presetName, desc, previewPath, previewKind, previewFrames, previewFps, presetId);
      });

      item.addEventListener('mouseleave', () => {
        clearTimeout(hoverTimer);
        clearTimeout(resetTimer);
        schedulePreviewReset();
      });

      // Right-click → bind global shortcut
      item.addEventListener('contextmenu', (e) => {
        e.preventDefault();
        const id = parseInt(item.dataset.id, 10);
        const isGroup = !!item.dataset.tableToggle;
        // Key by type+id so a preset and a group sharing the same numeric id
        // don't get selected together.
        const key = (isGroup ? 'group:' : 'preset:') + id;
        if (e.ctrlKey || e.metaKey) {
          const wasSel = shortcutSelected.has(key);
          if (wasSel) shortcutSelected.delete(key);
          else shortcutSelected.add(key);
          if (window.Sfx) Sfx.play(wasSel ? 'check-off' : 'check-on');
        } else {
          const soleSel = shortcutSelected.size === 1 && shortcutSelected.has(key);
          if (soleSel) {
            shortcutSelected = new Set();
          } else {
            shortcutSelected = new Set([key]);
          }
          if (window.Sfx) Sfx.play(soleSel ? 'check-off' : 'check-on');
        }
        // Helper: compute an element's selection key from its dataset.
        const elKey = (el) => {
          const eid = parseInt(el.dataset.id, 10);
          if (Number.isNaN(eid)) return null;
          return (el.dataset.tableToggle ? 'group:' : 'preset:') + eid;
        };
        if (shortcutSelected.size === 0) {
          // Selection emptied: remove --shortcut-sel in-place, close recorder
          // WITHOUT render (avoids hover flash from DOM rebuild).
          viewEl.querySelectorAll('.preset-group__item--shortcut-sel').forEach(el => {
            el.classList.remove('preset-group__item--shortcut-sel', 'preset-group__item--shortcut-anim');
          });
          recorderActive = false;
          shortcutSelected = new Set();
          hideShortcutRecorder();
        } else {
          startRecording();
          // Toggle the --shortcut-sel class in-place (no re-render) so the CSS
          // animation only plays on the newly selected row, not on already-
          // selected rows that would be re-created by render().
          viewEl.querySelectorAll('.preset-group__item--shortcut-sel').forEach(el => {
            if (!shortcutSelected.has(elKey(el))) {
              el.classList.remove('preset-group__item--shortcut-sel', 'preset-group__item--shortcut-anim');
            }
          });
          viewEl.querySelectorAll('.preset-group__item').forEach(el => {
            if (shortcutSelected.has(elKey(el)) && !el.classList.contains('preset-group__item--shortcut-sel')) {
              el.classList.add('preset-group__item--shortcut-sel', 'preset-group__item--shortcut-anim');
            }
          });
        }
      });
    });

    // Keep the current preview while the cursor is over the preview panel —
    // but ONLY when it carries real media. A no-preview hover (name +
    // placeholder) is deliberately NOT kept: moving onto the panel lets the
    // 1s restore run, falling back to the selected preset.
    const previewPanel = document.getElementById('preset-preview-panel');
    if (previewPanel) {
      previewPanel.addEventListener('mouseenter', () => {
        if (lastPreviewHasMedia) clearTimeout(resetTimer);
        else schedulePreviewReset();
      });
      previewPanel.addEventListener('mouseleave', () => {
        clearTimeout(resetTimer);
        schedulePreviewReset();
      });
    }

    // ── Table group radio: switching a row's preset updates activePresets ──
    // Two option kinds: 'preset' (select for this row) and 'group' (toggle a
    // nested table group's expansion into a row).
    viewEl.querySelectorAll('.preset-group__table-option[data-table-row]').forEach(opt => {
      opt.addEventListener('click', async () => {
        const gid = parseInt(opt.dataset.tableRow, 10);
        const kind = opt.dataset.kind;
        const rowKey = opt.dataset.rowKey;
        const groups = state.get('groups') || [];
        const g = groups.find(x => x.id === gid);
        if (!g) return;
        // Block clicks on activation-locked rows (their sel is driven by an
        // activation edge, not the user) and on individually disabled options.
        if (_activationLockedRows.has(rowKey)) return;
        const optK = kind === 'group' ? 'group:' + opt.dataset.childGroupId : Number(opt.dataset.presetId);
        const dis = _activationDisabledByRow.get(rowKey);
        const sing = _activationDisabledSingles.get(rowKey);
        if ((dis && isSelDisKey(dis, optK)) || (sing && isSelDisKey(sing, optK))) return;
        const ownerGid = parseOwnerGid(rowKey, groups, gid);
        const expanded = { ...(state.get('tableExpandedChildren') || {}) };
        const allSel = { ...(state.get('tableRowSelection') || {}) };
        const current = { ...(state.get('activePresets') || {}) };
        if (!allSel[gid]) allSel[gid] = {};
        const sel = allSel[gid];
        if (!expanded[ownerGid]) expanded[ownerGid] = new Set();

        if (kind === 'preset') {
          const pid = parseInt(opt.dataset.presetId, 10);
          // Mutex: collapse any group tags in this row.
          const row = collectTableRows(g, groups, expanded, 0, null).find(r => r.rowKey === rowKey);
          if (row) {
            for (const o of row.options) {
              if (o.kind === 'group' && expanded[ownerGid].has(o.id)) {
                expanded[ownerGid].delete(o.id);
              }
            }
          }
          sel[rowKey] = pid;
        } else if (kind === 'group') {
          const childGid = parseInt(opt.dataset.childGroupId, 10);
          const groupKey = 'group:' + childGid;
          if (sel[rowKey] === groupKey) return; // already selected
          // Mutex: collapse other group tags in this row.
          const row = collectTableRows(g, groups, expanded, 0, null).find(r => r.rowKey === rowKey);
          if (row) {
            for (const o of row.options) {
              if (o.kind === 'group' && o.id !== childGid && expanded[ownerGid].has(o.id)) {
                expanded[ownerGid].delete(o.id);
              }
            }
          }
          sel[rowKey] = groupKey;
          if (!expanded[ownerGid].has(childGid)) expanded[ownerGid].add(childGid);
        }
        if (window.Sfx) Sfx.play('check-on');

        // Seed + expand + activation, iterated to a fixed point. Activation =
        // "when source is selected, also select target" — a locked target is
        // treated as a user pick, sharing the SAME sel/expand/mutex path. We
        // remember which rows activation currently owns (actRows) so when a
        // target is no longer locked we can clear its sel (+ collapse its group
        // via the normal mutex rule) — exactly as if the user switched away.
        const activations = state.get('tableActivations') || {};
        const lockedBeforeClick = new Set(_activationLockedRows); // for just-locked/unlocked pulse
        const fp = runActivationFixedPoint(gid, groups, expanded, sel, activations, _activationLockedRows);
        const actRows = fp.actRows;
        const curDisabled = fp.curDisabled;
        const curSingles = fp.curSingles;
        const curSrcOptions = fp.curSrcOptions;
        // Sync this gid subtree's locked/disabled/source state into the flat maps.
        _activationLockedRows.clear();
        for (const rk of actRows) _activationLockedRows.add(rk);
        _activationSrcOptions.clear();
        for (const ok of curSrcOptions) _activationSrcOptions.add(ok);
        _activationDisabledByRow.clear();
        for (const [rk, set] of curDisabled) _activationDisabledByRow.set(rk, set);
        _activationDisabledSingles.clear();
        for (const [rk, set] of curSingles) _activationDisabledSingles.set(rk, set);

        // Derive activePresets.
        const deriveRows = collectTableRows(g, groups, expanded, 0, null);
        const ids = [];
        for (const row of deriveRows) {
          const chosen = sel[row.rowKey];
          const presetOpts = row.options.filter(o => o.kind === 'preset').map(o => o.id);
          if (typeof chosen === 'number' && presetOpts.includes(chosen)) ids.push(chosen);
          else if (typeof chosen !== 'string' && presetOpts.length > 0) ids.push(presetOpts[0]);
        }
        if (ids.length > 0) current[gid] = ids; else delete current[gid];

        // Fade out rows that will DISAPPEAR under the new expanded state, then
        // render (new rows enter with --enter animation). This covers BOTH a
        // direct group-option click AND an activation-driven switch (where the
        // target's group opens / the previous one folds) — any vanishing row
        // gets the exit animation, so activation switches animate the same way
        // as manual ones instead of flashing.
        {
          const newRows = collectTableRows(g, groups, expanded, 0, null);
          const newRowKeys = new Set(newRows.map(r => r.rowKey));
          const fadeOutEls = [];
          viewEl.querySelectorAll('.preset-group__table-row[data-row-key]').forEach(el => {
            if (!newRowKeys.has(el.dataset.rowKey)) fadeOutEls.push(el);
          });
          if (fadeOutEls.length) {
            // Sync option highlights IMMEDIATELY (don't wait for the post-fade
            // render) so selected/activated switches happen in parallel with the
            // child-row exit animation, not after it. Sync BOTH the clicked row
            // AND every activation-locked row (the target may live in another row).
            syncParentOptionHighlight(viewEl, rowKey, sel[rowKey]);
            for (const lk of _activationLockedRows) {
              if (lk !== rowKey) syncParentOptionHighlight(viewEl, lk, sel[lk]);
            }
            // Kick off the lock-pulse IMMEDIATELY on just-locked AND just-unlocked
            // rows (don't wait for the post-fade render) so it plays in parallel
            // with the child-row exit animation. Removing then re-adding the class
            // restarts the animation if it was already mid-play.
            const pulseRows = new Set([...actRows, ...lockedBeforeClick]);
            for (const lk of pulseRows) {
              const wasLocked = lockedBeforeClick.has(lk);
              const isLocked = actRows.has(lk);
              if (wasLocked === isLocked) continue; // no transition → no pulse
              const r = viewEl.querySelector(`.preset-group__table-row[data-row-key="${lk}"]`);
              const opts = r && r.querySelector('.preset-group__table-options');
              if (opts) { opts.classList.remove('preset-group__table-options--lock-pulse'); void opts.offsetWidth; opts.classList.add('preset-group__table-options--lock-pulse'); }
              _manualPulsedRows.add(lk); // render() will skip re-pulsing this row
            }
            fadeOutEls.forEach(el => { el.classList.remove('preset-group__enter'); el.style.animationDelay = ''; el.classList.add('preset-group__exit'); });
            _enterAnimBaseDelay = 0;
            await new Promise(r => setTimeout(r, 200));
          }
        }

        state.setMultiple({
          tableExpandedChildren: expanded,
          tableRowSelection: allSel,
          activePresets: current,
        });
      });

      // Hover an option → show its preview (preset option → that preset's
      // preview; group tag → that child table group's preview).
      opt.addEventListener('mouseenter', () => {
        clearTimeout(resetTimer);
        const presets = state.get('presets') || [];
        const groups = state.get('groups') || [];
        if (opt.dataset.kind === 'preset') {
          const pid = parseInt(opt.dataset.presetId, 10);
          const p = presets.find(x => x.id === pid);
          if (!p) return;
          const name = p.meta?.name || i18n.t('preset.fallbackName', { id: pid });
          showPreview(name, p.meta?.description || '', p.meta?.previewPath || null,
            p.meta?.previewKind || 'image', p.meta?.previewFrames || null, p.meta?.previewFps || 12, pid);
        } else if (opt.dataset.kind === 'group') {
          const childGid = parseInt(opt.dataset.childGroupId, 10);
          const g = groups.find(x => x.id === childGid);
          if (!g) return;
          showPreview(g.name || '', g.description || '', g.previewPath || null,
            g.previewKind || 'image', g.previewFrames || null, g.previewFps || 12, 'group:' + childGid);
        }
      });
      opt.addEventListener('mouseleave', () => {
        clearTimeout(hoverTimer);
        clearTimeout(resetTimer);
        schedulePreviewReset();
      });
    });

    // Hover a row LABEL (a plain sub-group name) → show that group's
    // description/preview, mirroring group-header hover. Only labels that carry
    // a data-group-id (plain sub-group rows) act; the __direct__ row has none.
    viewEl.querySelectorAll('.preset-group__table-label[data-group-id]').forEach(label => {
      label.addEventListener('mouseenter', () => {
        const gid = parseInt(label.dataset.groupId, 10);
        if (Number.isNaN(gid)) return;
        clearTimeout(resetTimer);
        const groups = state.get('groups') || [];
        const g = groups.find(x => x.id === gid);
        if (!g) return;
        showPreview(
          g.name || '',
          g.description || '',
          g.previewPath || null,
          g.previewKind || 'image',
          g.previewFrames || null,
          g.previewFps || 12,
          'group:' + gid
        );
      });
      label.addEventListener('mouseleave', () => {
        clearTimeout(hoverTimer);
        clearTimeout(resetTimer);
        schedulePreviewReset();
      });
    });

    initDividerDrag();

    // Truncated-label tooltips: only row labels that actually overflow their
    // clipped width get a native title with the full name (set via JS so we
    // can detect overflow, rather than unconditionally on every row).
    viewEl.querySelectorAll('.preset-group__table-label[data-full-label]').forEach(el => {
      if (el.scrollWidth > el.clientWidth) {
        el.title = el.dataset.fullLabel;
      } else {
        el.removeAttribute('title');
      }
    });

    // Slide-in animation for newly-appeared rows/items (any element with
    // data-row-key). Plays when a checkbox group is activated, a child sub-group
    // is expanded, OR a plain group is expanded — its child preset rows + sub-
    // group headers are new. Two-phase per element:
    //   1. synchronously add --enter-init → born hidden (opacity 0, shifted left);
    //   2. next rAF swap to --enter → runs the left→right slide+fade.
    const newRowEls = [];
    const currRowKeys = new Set();
    // Only animate ROW-level elements (not option spans inside table rows,
    // which share the parent's rowKey and would triple-count).
    viewEl.querySelectorAll('.preset-group__table-row[data-row-key], .preset-group__item[data-row-key], .preset-group__header[data-row-key]').forEach(row => {
      const rk = row.dataset.rowKey;
      currRowKeys.add(rk);
      if (!_prevRowKeys.has(rk)) {
        newRowEls.push(row);
      }
    });
    _prevRowKeys = currRowKeys;
    if (newRowEls.length) {
      newRowEls.forEach((row) => {
        // Use the element's CSS --depth var (set on its ancestor .preset-group
        // as inline style) to stagger by depth — matching the underline animation.
        const depthGroup = row.closest('.preset-group');
        const depth = depthGroup ? (parseInt(depthGroup.style.getPropertyValue('--depth'), 10) || 0) : 0;
        row.style.animationDelay = (_enterAnimBaseDelay + depth * 40) + 'ms';
        row.classList.add('preset-group__enter');
      });
      _enterAnimBaseDelay = 0; // consume
    }

    // Clear after all synchronous renders settle (multiple 'groups' listeners
    // may trigger render in sequence; only clear after the last one).
    setTimeout(() => { _justToggledGid = null; _animDepthBase = 0; }, 0);
    // Remember this render's locked rows for next render's just-locked detect.
    _prevLockedForAnim = new Set(_activationLockedRows);
    // Rebuild the singles key set for next render's just-disabled diff.
    const _nextPrevSing = new Set();
    for (const [rk, set] of _activationDisabledSingles) for (const k of set) _nextPrevSing.add(rk + '\x00' + k);
    _prevSinglesForAnim = _nextPrevSing;
    _manualPulsedRows = new Set(); // consumed by this render
    } // end afterRebuild
  }

  // ── Recursive group rendering ──

  function countAllPresets(group, allGroups) {
    let n = 0;
    if (!group.children) return 0;
    for (const c of group.children) {
      if (c.type === 'preset') {
        n++;
      } else if (c.type === 'group') {
        const sub = allGroups.find(g => g.id === c.id);
        if (!sub) continue;
        if (sub.type === 'table') {
          // Multi-select group counts itself (1) + its children recursively.
          n += 1 + countAllPresets(sub, allGroups);
        } else {
          n += countAllPresets(sub, allGroups);
        }
      }
    }
    return n;
  }

  // Table group: header uses the SAME normal group header style; expanded
  // content is a table (rows = sub-groups, click to select preset per row).

  // Collect the flat list of rows for a table group, expansion-aware.
  // Each row: { rowKey, label, depth, options: [{kind:'preset',id} | {kind:'group',id,name}] }
  // When a row has an expanded child-table-group option, that child's rows are
  // spliced in right after (depth+1).
  function collectTableRows(group, allGroups, expandedChildren, depth, pathPrefix) {
    const gid = group.id;
    const prefix = pathPrefix || (gid + ':');
    const expanded = expandedChildren[gid] || new Set();
    const rows = [];
    // Collect direct presets + nested table groups into ONE __direct__ row at the
    // TOP, then emit labeled rows for plain sub-groups (in original order).
    const allDirectOpts = [];
    for (const c of (group.children || [])) {
      if (c.type === 'preset') {
        allDirectOpts.push({ kind: 'preset', id: c.id });
      } else if (c.type === 'group') {
        const g = allGroups.find(x => x.id === c.id);
        if (g && g.type === 'table') {
          allDirectOpts.push({ kind: 'group', id: g.id, name: g.name || '' });
        }
      }
    }
    if (allDirectOpts.length > 0) {
      rows.push({ rowKey: prefix + '__direct__', label: '', depth, options: allDirectOpts });
    }
    // Plain sub-groups → one labeled row each.
    for (const c of (group.children || [])) {
      if (c.type !== 'group') continue;
      const g = allGroups.find(x => x.id === c.id);
      if (!g || g.type === 'table') continue;
      const subOpts = [];
      for (const sc of (g.children || [])) {
        if (sc.type === 'preset') subOpts.push({ kind: 'preset', id: sc.id });
        else if (sc.type === 'group') {
          const sg = allGroups.find(x => x.id === sc.id);
          if (sg && sg.type === 'table') subOpts.push({ kind: 'group', id: sg.id, name: sg.name || '' });
        }
      }
      if (subOpts.length > 0) {
        rows.push({ rowKey: prefix + c.id, label: g.name || '', labelId: c.id, depth, options: subOpts });
      }
    }
    const out = [];
    for (const row of rows) {
      out.push(row);
      for (const opt of row.options) {
        if (opt.kind === 'group' && expanded.has(opt.id)) {
          const childGroup = allGroups.find(g => g.id === opt.id);
          if (childGroup) {
            const childRows = collectTableRows(childGroup, allGroups, expandedChildren, depth + 1, prefix + opt.id + ':');
            for (const cr of childRows) out.push(cr);
          }
        }
      }
    }
    return out;
  }

  // The canonical string key for a row option, matching how sel[rowKey] stores
  // a choice: preset → its id (number); nested table group → 'group:<id>'.
  function optionKey(opt) {
    return opt.kind === 'group' ? 'group:' + opt.id : opt.id;
  }

  // Immediately sync a row's option highlight in the live DOM to a new sel
  // value, without waiting for a full re-render. Used during the fade-out wait
  // so the parent row's selected-option switches in parallel with the child
  // exit animation (instead of snapping after it). selValue is a presetId
  // (number) or 'group:<id>' (string).
  function syncParentOptionHighlight(viewEl, rowKey, selValue) {
    const row = viewEl.querySelector(`.preset-group__table-row[data-row-key="${rowKey}"]`);
    if (!row) return;
    // If this row is activation-locked, the selected option is the red
    // "activated" one and its siblings are disabled — sync those too so the
    // red highlight switches immediately, not after the fade.
    const dis = _activationDisabledByRow.get(rowKey);
    const opts = row.querySelectorAll('.preset-group__table-option');
    const sv = String(selValue);
    opts.forEach(opt => {
      const kind = opt.dataset.kind;
      const key = kind === 'group' ? 'group:' + opt.dataset.childGroupId : opt.dataset.presetId;
      const isSel = String(key) === sv;
      if (kind === 'group') {
        opt.classList.toggle('preset-group__table-option--group-tag--expanded', isSel);
      } else {
        opt.classList.toggle('preset-group__table-option--selected', isSel);
      }
      opt.classList.toggle('preset-group__table-option--activated', isSel && !!dis);
      opt.classList.toggle('preset-group__table-option--source', isSel && _activationSrcOptions.has(key));
      opt.classList.toggle('preset-group__table-option--disabled', !isSel && !!dis && isSelDisKey(dis, kind === 'group' ? 'group:' + opt.dataset.childGroupId : Number(opt.dataset.presetId)));
    });
  }

  // True if `key` (a preset id number or 'group:<id>' string) is in the disabled
  // set `dis` (Set of optionKey values). coerces via String() since preset ids
  // may be number in the set but the comparison value could be either form.
  function isSelDisKey(dis, key) {
    if (!dis || !dis.size) return false;
    if (dis.has(key)) return true;
    const sk = String(key);
    for (const v of dis) if (String(v) === sk) return true;
    return false;
  }

  // Compute the activation-driven sel values for one table group. Does NOT
  // mutate sel or expanded — the caller applies them so activation behaves
  // exactly like a user pick (same expand/mutex path). Storage:
  // activations[gid] = { srcOptionKey: [{ dstRowKey, dstOption }] }.
  // Returns { lockedValue: Map<rowKey, optKey>, disabledOptions: Map<rowKey, Set> }.
  //   - lockedValue: rows whose sel should be forced (target selections).
  //   - disabledOptions: per locked row, the sibling option keys to disable.
  function computeActivationTargets(gid, groups, expanded, sel, activations) {
    // out.lockedValue: rowKey → optKey for SELECT-effect targets (forces sel).
    // out.disabledOptions: rowKey → Set of sibling option keys to disable (the
    //   SELECT target's siblings — the whole row locked).
    // out.disabledSingles: rowKey → Set of option keys to disable individually
    //   (DISABLE-effect targets — only that option, not its siblings).
    const out = { lockedValue: new Map(), disabledOptions: new Map(), disabledSingles: new Map(), needsReset: new Set(), firedSrcOptions: new Set() };
    const g = groups.find(x => x.id === gid);
    if (!g) return out;
    const bySrc = (activations && activations[gid]) || null;
    if (!bySrc) return out;
    const rows = collectTableRows(g, groups, expanded, 0, null);
    const renderedSet = new Set(rows.map(r => r.rowKey));
    const rowByKey = new Map(rows.map(r => [r.rowKey, r]));
    // A source fires when any visible row's sel equals a srcOptionKey. Record
    // the option key so render can highlight the matching selected option.
    const firedSrcKeys = new Set();
    for (const r of rows) {
      const v = sel[r.rowKey];
      if (v == null) continue;
      if (Object.prototype.hasOwnProperty.call(bySrc, String(v))) {
        firedSrcKeys.add(String(v));
        out.firedSrcOptions.add(String(v));
      }
    }
    for (const srcKey of firedSrcKeys) {
      for (const t of (bySrc[srcKey] || [])) {
        if (!renderedSet.has(t.dstRowKey)) continue;
        const effect = t.effect || 'select';
        if (effect === 'disable') {
          if (!out.disabledSingles.has(t.dstRowKey)) out.disabledSingles.set(t.dstRowKey, new Set());
          out.disabledSingles.get(t.dstRowKey).add(t.dstOption);
        } else {
          out.lockedValue.set(t.dstRowKey, t.dstOption);
        }
      }
    }
    for (const [rowKey, optKey] of out.lockedValue) {
      const row = rowByKey.get(rowKey);
      if (!row) continue;
      const dis = new Set();
      for (const o of row.options) {
        if (String(optionKey(o)) !== String(optKey)) dis.add(optionKey(o));
      }
      out.disabledOptions.set(rowKey, dis);
    }
    // If a row's current selection is individually disabled, flag it for reset
    // (the caller clears sel so seed re-fills the default).
    out.needsReset = new Set();
    for (const r of rows) {
      const v = sel[r.rowKey];
      if (v == null) continue;
      const sing = out.disabledSingles.get(r.rowKey);
      if (sing && isSelDisKey(sing, v)) out.needsReset.add(r.rowKey);
    }
    return out;
  }

  // Run the activation fixed-point loop for one table group, mutating `sel` and
  // `expanded` in place. Used by BOTH the click handler (after a user pick) and
  // resyncTableActivations (after bindings change in the editor) so the two
  // paths stay identical. `prevLocked` is the locked-row set to release from.
  // Returns { actRows, curDisabled, curSingles }.
  function runActivationFixedPoint(gid, groups, expanded, sel, activations, prevLocked) {
    let actRows = new Set(prevLocked || []);
    let curDisabled = new Map();
    let curSingles = new Map();
    let curSrcOptions = new Set();
    let changed = true;
    let guard = 0;
    while (changed) {
      if (++guard > 60) break; // cycle guard
      changed = false;
      const act = computeActivationTargets(gid, groups, expanded, sel, activations);
      const want = act.lockedValue;
      // (a2) a row whose current selection is individually disabled → clear sel
      //      (+ fold its group) so seed re-fills the default.
      if (act.needsReset.size) {
        for (const rk of act.needsReset) {
          const old = sel[rk];
          if (old != null) { delete sel[rk]; changed = true; }
          if (typeof old === 'string' && old.startsWith('group:')) {
            const owner = parseOwnerGid(rk, groups, gid);
            const childId = parseInt(old.slice(6), 10);
            if (expanded[owner] && expanded[owner].has(childId)) { expanded[owner].delete(childId); changed = true; }
          }
        }
      }
      // (b) release rows activation owned last pass but no longer. Keep their
      // current sel + expand state (a released target should hold its option,
      // just stop being force-locked) — only drop them from actRows so they're
      // user-editable again.
      for (const rk of actRows) {
        if (want.has(rk)) continue;
        // sel[rk] deliberately preserved; nothing to change here.
      }
      // (c) force activation targets (= a user pick).
      for (const [rk, optKey] of want) {
        if (String(sel[rk]) !== String(optKey)) {
          const owner = parseOwnerGid(rk, groups, gid);
          if (typeof optKey === 'string' && optKey.startsWith('group:')) {
            const newGid = parseInt(optKey.slice(6), 10);
            if (expanded[owner]) for (const eg of [...expanded[owner]]) {
              if (eg !== newGid) { expanded[owner].delete(eg); changed = true; }
            }
          } else {
            if (expanded[owner] && expanded[owner].size) { expanded[owner].clear(); changed = true; }
          }
          sel[rk] = optKey; changed = true;
        }
      }
      actRows = new Set(want.keys());
      curDisabled = act.disabledOptions;
      curSingles = act.disabledSingles;
      curSrcOptions = act.firedSrcOptions;
      // (d) seed + expand.
      const rows = collectTableRows(groups.find(x => x.id === gid), groups, expanded, 0, null);
      for (const row of rows) {
        if (sel[row.rowKey] == null && !actRows.has(row.rowKey)) {
          const sing = curSingles.get(row.rowKey);
          const rowDis = curDisabled.get(row.rowKey);
          const first = row.options.find(o => {
            const k = o.kind === 'group' ? 'group:' + o.id : o.id;
            return !(sing && isSelDisKey(sing, k)) && !(rowDis && isSelDisKey(rowDis, k));
          });
          if (first) { sel[row.rowKey] = first.kind === 'group' ? 'group:' + first.id : first.id; changed = true; }
        }
        const val = sel[row.rowKey];
        if (typeof val === 'string' && val.startsWith('group:')) {
          const childId = parseInt(val.slice(6), 10);
          const rowOwner = parseOwnerGid(row.rowKey, groups, gid);
          if (!expanded[rowOwner]) expanded[rowOwner] = new Set();
          if (!expanded[rowOwner].has(childId)) { expanded[rowOwner].add(childId); changed = true; }
        }
      }
    }
    return { actRows, curDisabled, curSingles, curSrcOptions };
  }

  // After bindings change in the editor, re-run the activation fixed point for
  // every top-level table group and persist the synced sel/expanded state — so
  // the use-mode table reflects the new bindings without a click.
  function resyncTableActivations() {
    try {
      resyncTableActivationsInner();
    } catch (err) {
      console.error('[resyncTableActivations] skipped:', err);
    }
  }
  function resyncTableActivationsInner() {
    const groups = state.get('groups') || [];
    const rootChildren = state.get('rootChildren') || [];
    const topTables = rootChildren
      .map(c => c.type === 'group' ? groups.find(g => g.id === c.id && g.type === 'table') : null)
      .filter(Boolean);
    if (!topTables.length) return;
    const activations = state.get('tableActivations') || {};
    // Normalize: config.osp may have serialized expanded sets as arrays.
    const _rawExp = state.get('tableExpandedChildren') || {};
    const expanded = {};
    for (const [k, v] of Object.entries(_rawExp)) {
      expanded[k] = v instanceof Set ? v : new Set(Array.isArray(v) ? v : []);
    }
    const allSel = { ...(state.get('tableRowSelection') || {}) };
    const current = { ...(state.get('activePresets') || {}) };
    let dirty = false;
    for (const g of topTables) {
      if (!allSel[g.id]) allSel[g.id] = {};
      const sel = allSel[g.id];
      const before = JSON.stringify(sel);
      runActivationFixedPoint(g.id, groups, expanded, sel, activations, _activationLockedRows);
      if (JSON.stringify(sel) !== before) dirty = true;
      // Derive activePresets for this group.
      const rows = collectTableRows(g, groups, expanded, 0, null);
      const ids = [];
      for (const row of rows) {
        const chosen = sel[row.rowKey];
        const presetOpts = row.options.filter(o => o.kind === 'preset').map(o => o.id);
        if (typeof chosen === 'number' && presetOpts.includes(chosen)) ids.push(chosen);
        else if (typeof chosen !== 'string' && presetOpts.length > 0) ids.push(presetOpts[0]);
      }
      if (ids.length > 0) current[g.id] = ids; else delete current[g.id];
    }
    if (dirty) {
      state.setMultiple({ tableExpandedChildren: expanded, tableRowSelection: allSel, activePresets: current });
    }
  }

  function parseOwnerGid(rowKey, allGroups, defaultGid) {
    const parts = rowKey.split(':');
    for (let i = parts.length - 2; i >= 0; i--) {
      if (parts[i] !== '__direct__' && /^\d+$/.test(parts[i])) {
        const candidate = parseInt(parts[i], 10);
        const cg = allGroups.find(x => x.id === candidate);
        if (cg && cg.type === 'table') return candidate;
      }
    }
    return defaultGid;
  }

  function renderTableGroup(group, allGroups, presetMap, activePresets, depth) {
    const gid = group.id;
    const atg = state.get('activeTableGroups') || {};
    const isActive = !!atg[gid] || (activePresets[gid] && activePresets[gid].length > 0);
    // Selected = expanded, deselected = collapsed.
    const isCollapsed = !isActive;
    const shortcut = group.shortcut || '';
    const inSelect = shortcutSelected.has('group:' + gid);
    const count = countAllPresets(group, allGroups) + 1; // +1 for the group itself
    let html = `<div class="preset-group preset-group--table" style="--depth:${depth}">`;
    html += `<div class="preset-group__header preset-group__item ${isCollapsed ? 'preset-group__header--collapsed' : ''} ${depth > 0 ? 'preset-group__header--nested' : ''} ${isActive ? 'preset-group__item--editing' : ''} ${shortcut ? 'preset-group__item--has-shortcut' : ''} ${inSelect ? 'preset-group__item--shortcut-sel' : ''}"
             data-group-id="${gid}" data-table-toggle="${gid}" data-id="${gid}" data-sel-key="group:${gid}" data-row-key="g:${gid}">
      <span class="preset-radio ${isActive ? 'preset-radio--selected' : ''}" data-group-id="${gid}"></span>
      <span class="preset-group__label">${escapeHtml(group.name)}</span>
      ${count > 0 ? `<span class="preset-group__count">[${count}]</span>` : ''}
      ${shortcut ? `<span class="preset-group__shortcut">${escapeHtml(shortcut)}</span>` : ''}
    </div>`;

    if (!isCollapsed) {
      // Build the flat, expansion-aware row list for this table group.
      const expanded = state.get('tableExpandedChildren') || {};
      const allRowSel = state.get('tableRowSelection') || {};
      const rowSel = { ...(allRowSel[gid] || {}) };
      const rows = collectTableRows(group, allGroups, expanded, 0, null);
      // An empty table group (no presets, no rows) draws no table body.
      if (rows.length === 0) { html += '</div>'; return html; }
      html += '<div class="preset-group__children">';
      html += '<div class="preset-group__table-rows">';
      for (const row of rows) {
        html += `<div class="preset-group__table-row" data-row-key="${escapeHtml(row.rowKey)}" style="margin-left:0">
          <span class="preset-group__table-label"${row.label ? ` data-full-label="${escapeHtml(row.label)}"` : ''}${row.labelId != null ? ` data-group-id="${escapeHtml(row.labelId)}"` : ''}>${escapeHtml(row.label)}</span>
          <div class="preset-group__table-options${((_newlyLocked.has(row.rowKey) || _newlyUnlocked.has(row.rowKey)) && !_manualPulsedRows.has(row.rowKey)) ? ' preset-group__table-options--lock-pulse' : ''}">`;
        for (const opt of row.options) {
          // Activation state for this row/option (disabled siblings + the
          // activated value gets a red highlight). Keyed by rowKey directly
          // (globally unique) so it works regardless of which table group
          // owns this row.
          const _dis = _activationDisabledByRow.get(row.rowKey);
          const _singles = _activationDisabledSingles.get(row.rowKey);
          if (opt.kind === 'preset') {
            const p = presetMap.get(opt.id);
            if (!p) continue;
            const name = p.meta?.name || i18n.t('preset.fallbackName', { id: opt.id });
            const isSelected = rowSel[row.rowKey] === opt.id;
            const isDisabled = !!(isSelDisKey(_dis, opt.id) || isSelDisKey(_singles, opt.id));
            const optKey = opt.kind === 'group' ? 'group:' + opt.id : opt.id;
            const isSrc = isSelected && _activationSrcOptions.has(optKey);
            html += `<span class="preset-group__table-option${isSelected ? ' preset-group__table-option--selected' : ''}${isSelected && _dis ? ' preset-group__table-option--activated' : ''}${isSrc ? ' preset-group__table-option--source' : ''}${isDisabled ? ' preset-group__table-option--disabled' : ''}${_newlyDisabledOptKeys.has(row.rowKey + '\x00' + opt.id) ? ' preset-group__table-option--disable-pulse' : ''}${_newlyUndisabledOptKeys.has(row.rowKey + '\x00' + opt.id) ? ' preset-group__table-option--enable-pulse' : ''}"
              data-table-row="${gid}" data-row-key="${escapeHtml(row.rowKey)}" data-kind="preset" data-preset-id="${opt.id}">${escapeHtml(name)}</span>`;
          } else {
            // group-tag option: a nested table group.
            const groupKey = 'group:' + opt.id;
            const ownerGid2 = parseOwnerGid(row.rowKey, allGroups, gid);
            const isExpanded = (expanded[ownerGid2] || new Set()).has(opt.id);
            const isRowSelected = rowSel[row.rowKey] === groupKey;
            const isDisabled = !!(isSelDisKey(_dis, groupKey) || isSelDisKey(_singles, groupKey));
            const isSrc = isRowSelected && _activationSrcOptions.has(groupKey);
            html += `<span class="preset-group__table-option preset-group__table-option--group-tag${(isExpanded && isRowSelected) ? ' preset-group__table-option--group-tag--expanded' : ''}${isRowSelected && _dis ? ' preset-group__table-option--activated' : ''}${isSrc ? ' preset-group__table-option--source' : ''}${isDisabled ? ' preset-group__table-option--disabled' : ''}${_newlyDisabledOptKeys.has(row.rowKey + '\x00' + groupKey) ? ' preset-group__table-option--disable-pulse' : ''}${_newlyUndisabledOptKeys.has(row.rowKey + '\x00' + groupKey) ? ' preset-group__table-option--enable-pulse' : ''}"
              data-table-row="${gid}" data-row-key="${escapeHtml(row.rowKey)}" data-kind="group" data-child-group-id="${opt.id}">${escapeHtml(opt.name)}</span>`;
          }
        }
        html += `</div></div>`;
      }
      html += '</div>';
      html += '</div>';
    }
    html += '</div>';
    return html;
  }

  function renderGroupTree(group, allGroups, presetMap, activePresets, depth, inAnimSubtree) {
    const isToggled = _justToggledGid === group.id;
    const isAnim = isToggled || !!inAnimSubtree;
    if (isToggled) _animDepthBase = depth;  // record depth when we hit the toggled group
    const isCollapsed = group.collapsed === true;
    const count = countAllPresets(group, allGroups);
    let html = `<div class="preset-group" style="--depth:${depth}">`;
    html += `<div class="preset-group__header ${isCollapsed ? 'preset-group__header--collapsed' : ''} ${depth > 0 ? 'preset-group__header--nested' : ''}" data-group-id="${group.id}" data-row-key="g:${group.id}">
      ${(!isCollapsed) ? `<div class="preset-group__header-underline${isAnim ? ' preset-group__header-underline--anim' : ''}" style="${isAnim ? `animation-delay:${(depth - _animDepthBase) * 40}ms;` : ''}background:linear-gradient(90deg, hsl(${_accentHue + depth * 25}deg,60%,65%), hsl(${_accentHue + 20 + depth * 25}deg,60%,45%))"></div>` : ''}
      <span class="preset-tree__collapse-icon">${isCollapsed ? Icons.use('caret-right') : Icons.use('caret-down')}</span>
      <span class="preset-group__label">${escapeHtml(group.name)}</span>
      ${count > 0 ? `<span class="preset-group__count">[${count}]</span>` : ''}
    </div>`;

    if (!isCollapsed && group.children && group.children.length > 0) {
      html += '<div class="preset-group__children">';
      // Render children in their stored order (presets + groups interleaved).
      for (const child of group.children) {
        if (child.type === 'preset') {
          const preset = presetMap.get(child.id);
          if (preset) {
            html += renderPresetRow(preset, activePresets, group.id);
          }
        } else if (child.type === 'group') {
          const subGroup = allGroups.find(g => g.id === child.id);
          if (subGroup) {
            if (subGroup.type === 'table') {
              html += renderTableGroup(subGroup, allGroups, presetMap, activePresets, depth + 1);
            } else {
              html += renderGroupTree(subGroup, allGroups, presetMap, activePresets, depth + 1, isAnim);
            }
          }
        }
      }
      html += '</div>';
    }

    html += '</div>';
    return html;
  }

  function renderPresetRow(preset, activePresets, groupId) {
    const activeArr = Array.isArray(activePresets[groupId]) ? activePresets[groupId] : [];
    const isActive = activeArr.includes(preset.id);
    const name = preset.meta?.name || i18n.t('preset.fallbackName', { id: preset.id });
    const shortcut = preset.meta?.shortcut || '';
    const inSelect = shortcutSelected.has('preset:' + preset.id);
    return `
      <div class="preset-group__item preset-group__item--plain-row ${isActive ? 'preset-group__item--editing' : ''} ${shortcut ? 'preset-group__item--has-shortcut' : ''} ${inSelect ? 'preset-group__item--shortcut-sel' : ''}"
           data-id="${preset.id}"
           data-sel-key="preset:${preset.id}"
           data-group-id="${groupId}"
           data-row-key="p:${groupId}:${preset.id}">
        <span class="preset-radio ${isActive ? 'preset-radio--selected' : ''}"
              data-group-id="${groupId}" data-id="${preset.id}"></span>
        <span class="preset-group__name">${escapeHtml(name)}</span>
        ${shortcut ? `<span class="preset-group__shortcut">${escapeHtml(shortcut)}</span>` : ''}
      </div>
    `;
  }

  // ── Preview panel ──

  // ── Global-shortcut recorder (right-click to collect) ──

  function showShortcutRecorder() {
    let rec = document.getElementById('shortcut-recorder');
    if (!rec) {
      rec = document.createElement('div');
      rec.id = 'shortcut-recorder';
      rec.className = 'shortcut-recorder';
      document.body.appendChild(rec);
    }
    const count = shortcutSelected.size;
    const singleKey = count === 1 ? [...shortcutSelected][0] : null;
    const presets = state.get('presets') || [];
    const groups = state.get('groups') || [];
    let existing = '';
    if (singleKey != null) {
      const [type, idStr] = singleKey.split(':');
      const id = parseInt(idStr, 10);
      if (type === 'group') {
        const g = groups.find(g => g.id === id);
        if (g) existing = g.shortcut || '';
      } else {
        const p = presets.find(p => p.id === id);
        if (p) existing = p.meta?.shortcut || '';
      }
    }
    rec.innerHTML = `
      <div class="shortcut-recorder__title">${i18n.t('selector.selectedCount', { count })}</div>
      <div class="shortcut-recorder__hint">${recorderActive ? i18n.t('selector.recordHint') : i18n.t('selector.recordTitle')}</div>
      ${existing ? `<div class="shortcut-recorder__current">${i18n.t('selector.current', { acc: escapeHtml(existing) })}</div>` : ''}
      <div class="shortcut-recorder__actions">
        ${count >= 1 ? `<button class="btn btn--danger btn--sm" id="shortcut-clear">${i18n.t('selector.clearShortcut')}</button>` : ''}
        <button class="btn btn--secondary btn--sm" id="shortcut-cancel">${i18n.t('dialog.cancel')}</button>
      </div>
    `;
    rec.style.display = 'flex';
    const cancelBtn = rec.querySelector('#shortcut-cancel');
    if (cancelBtn) cancelBtn.onclick = () => cancelRecording();
    const clearBtn = rec.querySelector('#shortcut-clear');
    if (clearBtn) clearBtn.onclick = () => clearShortcuts();
  }

  function hideShortcutRecorder() {
    const rec = document.getElementById('shortcut-recorder');
    if (rec) rec.style.display = 'none';
  }

  function startRecording() {
    recorderActive = true;
    // Temporarily unregister Tauri global shortcuts so the recorded combo
    // isn't swallowed at the OS layer before the frontend keydown sees it.
    // (Program shortcuts are suppressed separately, in app.js, while the
    // recorder DOM element is visible.)
    try { api.reloadGlobalShortcuts(null); } catch (e) { /* best-effort */ }
    showShortcutRecorder();
  }

  function cancelRecording(skipRender) {
    recorderActive = false;
    // Re-register Tauri global shortcuts for the current skin.
    const skin = state.get('selectedSkin');
    if (skin) { try { api.reloadGlobalShortcuts(skin); } catch (e) { /* best-effort */ } }
    shortcutSelected = new Set();
    hideShortcutRecorder();
    if (skipRender) {
      // Bind path: the badge is already correctly in place. Instead of a full
      // re-render (which would destroy+recreate the badge → visible "flash"),
      // just clear the selection highlight classes in place.
      viewEl.querySelectorAll('.preset-group__item--shortcut-sel').forEach(el => {
        el.classList.remove('preset-group__item--shortcut-sel', 'preset-group__item--shortcut-anim', 'preset-group__item--gradient-out');
      });
      return;
    }
    render();
  }

  async function bindShortcut(accelerator) {
    const skin = state.get('selectedSkin');
    if (!skin) { cancelRecording(); return; }
    const ids = [...shortcutSelected];
    // Pre-check: conflict with custom program shortcuts → don't bind, just warn.
    const appShortcuts = (window.Shortcuts && window.Shortcuts.getAll) ? window.Shortcuts.getAll() : [];
    const appKeys = new Set(appShortcuts.map(s => s.key).filter(Boolean));
    if (appKeys.has(accelerator)) {
      // Conflict with a program shortcut: warn but KEEP recording so the user
      // can try a different combo. Do NOT cancelRecording (that would close
      // the recorder and re-enable program shortcuts mid-press).
      Toast.warning(i18n.t('selector.shortcutConflict'));
      return;
    }
    recorderActive = false;
    // Suppress render so the fadeout animation isn't interrupted by a DOM rebuild.
    _suppressRender = true;
    // Locate the target rows by selection key (type+id) so a preset and a
    // group sharing the same numeric id don't both match.
    const selEls = ids.map(k => viewEl.querySelector(`.preset-group__item[data-sel-key="${CSS.escape(k)}"]`)).filter(Boolean);
    // Hide the recorder + add badge + start the gradient fadeout IMMEDIATELY, in
    // sync with the animation — don't wait for the async bind IPC to complete.
    hideShortcutRecorder();
    selEls.forEach(el => {
      el.classList.add('preset-group__item--gradient-out', 'preset-group__item--has-shortcut');
      // Remove any stale badge text first, then (re)create it with the new accel.
      const old = el.querySelector('.preset-group__shortcut');
      if (old) old.remove();
      const badge = document.createElement('span');
      badge.className = 'preset-group__shortcut';
      badge.textContent = accelerator;
      el.appendChild(badge);
    });
    // Run the bind + persistence + reload in the background.
    const presetIds = ids.filter(k => k.startsWith('preset:')).map(k => parseInt(k.split(':')[1], 10));
    const groupIds = ids.filter(k => k.startsWith('group:')).map(k => parseInt(k.split(':')[1], 10));
    (async () => {
      try {
        // Batched bind: persists all presets + groups in one pass, re-registers
        // once (was: N reloads — one per preset/group).
        if (api.bindGlobalShortcutBatch) {
          const r = await api.bindGlobalShortcutBatch(skin, presetIds, groupIds, accelerator);
          if (r && !r.success) { Toast.error(r.error || i18n.t('selector.bindFailed')); }
        } else {
          // Fallback (older build without the batch command).
          if (presetIds.length > 0) {
            const bindResult = await api.bindGlobalShortcut(skin, presetIds, accelerator);
            if (!bindResult.success) { Toast.error(bindResult.error || i18n.t('selector.bindFailed')); }
          }
          for (const gid of groupIds) {
            await window.__TAURI__.core.invoke('groups_set_shortcut', { skinName: skin, groupId: gid, shortcut: accelerator });
          }
        }
        Toast.success(i18n.t('selector.bound', { acc: accelerator, count: ids.length }));
        const scan = await api.scanPresets(skin);
        if (scan.success) {
          state.set('presets', scan.data.presets);
          state.set('groups', scan.data.groups);
        }
      } catch (e) {
        Toast.error(e.message || i18n.t('selector.bindFailed'));
      }
    })();
    // Let the fadeout animation finish, then clean up WITHOUT a full re-render
    // — the badge is already correctly in place, and render() here would destroy
    // and recreate it, making the badge visibly "flash" a second time.
    setTimeout(() => { _suppressRender = false; cancelRecording(true); }, 400);
  }

  async function clearShortcuts() {
    const skin = state.get('selectedSkin');
    if (!skin) return;
    const ids = [...shortcutSelected];
    // Suppress render during fadeout so DOM isn't replaced mid-animation.
    _suppressRender = true;
    // Hide the recorder immediately, in sync with the fadeout below.
    hideShortcutRecorder();
    // Visually fade out badge + bar immediately (before the async IPC + render).
    ids.forEach(pid => {
      const el = viewEl.querySelector(`.preset-group__item[data-sel-key="${CSS.escape(pid)}"]`);
      if (el) {
        el.classList.add('preset-group__item--shortcut-fadeout');
        const badge = el.querySelector('.preset-group__shortcut');
        if (badge) badge.style.transition = 'opacity 0.4s ease';
      }
    });
    try {
      const presetIds = ids.filter(k => k.startsWith('preset:')).map(k => parseInt(k.split(':')[1], 10));
      const groupIds = ids.filter(k => k.startsWith('group:')).map(k => parseInt(k.split(':')[1], 10));
      // Batched clear: empty accelerator clears all in one pass, re-registers once.
      if (api.bindGlobalShortcutBatch) {
        await api.bindGlobalShortcutBatch(skin, presetIds, groupIds, '');
      } else {
        if (presetIds.length > 0) await api.unbindGlobalShortcut(skin, presetIds);
        for (const gid of groupIds) {
          await window.__TAURI__.core.invoke('groups_set_shortcut', { skinName: skin, groupId: gid, shortcut: '' });
        }
      }
      Toast.success(i18n.t('selector.cleared'));
      const scan = await api.scanPresets(skin);
      if (scan.success) {
          state.set('presets', scan.data.presets);
          state.set('groups', scan.data.groups);
        }
    } catch (e) {
      Toast.error(e.message || i18n.t('selector.clearFailed'));
    }
    // Clear: fade out gradient + bar + badge, then re-render.
    setTimeout(() => { _suppressRender = false; cancelRecording(); }, 400);
  }


  // Global keydown: capture the combo while recording; Esc cancels; Tab/Space/Enter pass through for buttons
  if (!window._shortcutRecordBound) {
    window._shortcutRecordBound = true;
    document.addEventListener('keydown', (e) => {
      if (!recorderActive) return;
      // Tab: trap inside the recorder; if focus isn't in yet, enter at the first button (Clear)
      if (e.key === 'Tab') {
        const rec = document.getElementById('shortcut-recorder');
        const btns = rec ? [...rec.querySelectorAll('button')] : [];
        if (btns.length === 0) return;
        if (!rec.contains(document.activeElement)) {
          e.preventDefault();
          btns[0].focus();   // first = Clear (leftmost)
          return;
        }
        e.preventDefault();
        const idx = btns.indexOf(document.activeElement);
        const next = e.shiftKey ? (idx <= 0 ? btns.length - 1 : idx - 1) : (idx >= btns.length - 1 ? 0 : idx + 1);
        btns[next].focus();
        return;
      }
      // Space / Enter: let buttons activate natively
      if (e.key === ' ' || e.key === 'Enter') return;
      if (e.key === 'Escape') { e.preventDefault(); e.stopImmediatePropagation(); cancelRecording(); return; }
      const acc = window.Shortcuts.keyToAccelerator(e);
      if (acc) {
        e.preventDefault();
        bindShortcut(acc);
      } else {
        // Bare modifier / forbidden key — swallow silently (Ctrl/Shift/Alt
        // alone are used to multi-select while the recorder is open).
        e.preventDefault();
      }
    });
  }

  // Preload all preset preview images into the cache (fire-and-forget).
  // Subsequent hovers render instantly from the cache instead of awaiting IPC.
  function preloadPreviews(presets) {
    const skin = state.get('selectedSkin');
    if (!skin) return;
    // Invalidate cache when skin changes
    if (previewCacheSkin !== skin) {
      previewCacheSkin = skin;
      previewCache.clear();
      preloadedPaths.clear();
      lastPreviewId = null;
    }
    // Resolve skin path once for resolving relative preview paths.
    api.getSkinPath(skin).then(spResult => {
      const skPath = spResult.success ? spResult.data.replace(/\\/g, '/') : '';
      const loadRel = (relPath) => {
        // Guard on preloadedPaths (NOT previewCache.has): the LRU may have
        // evicted this entry since last render, but we must NOT re-fetch —
        // re-fetching every render for evicted paths is the IPC storm.
        if (relPath && !preloadedPaths.has(relPath)) {
          preloadedPaths.add(relPath);
          previewCache.set(relPath, null); // mark as loading
          const absPath = skPath ? skPath + '/' + relPath : relPath;
          api.getPreviewDataUrl(absPath).then(result => {
            previewCache.set(relPath, result?.success ? result.data : false);
          });
        }
      };
      for (const p of presets) {
        const relPath = p.meta?.previewPath;
        // Key by relPath (not p.id): ids get compacted on delete, but the
        // preview path travels with the preset, so the cache stays correct.
        loadRel(relPath);
      }
      // Also preload group previews (table/normal groups can have previewPath).
      for (const g of (state.get('groups') || [])) {
        loadRel(g.previewPath);
      }
    });
  }

  // The single DOM writer for the preview panel: renders name, description,
  // media, and the variables section in ONE innerHTML write, so the panel is
  // never shown half-built (the source of an old vars flicker / drop — vars
  // used to be filled in by a separate async pass that raced the image
  // rebuild). varsRes is the buildVarsHtml
  // result ({ html, skin, refCounts } or null); _varsCtx is assigned AT THE
  // SAME MOMENT the rows are painted — the invariant "rows visible ⇔ _varsCtx
  // non-null" holds by construction, no matter which of the load paths
  // (hover / group hover / table option / click-select / restore timer) got us
  // here or how the async builds interleaved.
  function renderPreviewContent(presetName, description, mediaHtml, varsRes) {
    const panel = document.getElementById('preset-preview-panel');
    if (!panel) return;
    const varsHtml = varsRes ? varsRes.html : '';
    _varsCtx = varsRes && varsRes.refCounts.size ? { skin: varsRes.skin, refCounts: varsRes.refCounts } : null;
    panel.innerHTML = `
      <div class="preset-preview-panel__name">${escapeHtml(presetName)}</div>
      ${description ? `<div class="preset-preview-panel__desc">${escapeHtml(description)}</div>` : ''}
      <div class="preset-preview-panel__image-wrap">
        ${mediaHtml || `<div class="preset-preview-panel__no-image">${i18n.t('selector.noPreview')}</div>`}
      </div>
      <div class="preset-preview-panel__vars">${varsHtml || ''}</div>
    `;
    panel.classList.remove('preset-preview-panel--fade');
    void panel.offsetWidth;
    panel.classList.add('preset-preview-panel--fade');
    // Wire the freshly-rendered var rows (swatch picker + dblclick rename). Only
    // when a vars section was actually rendered.
    if (varsHtml) wireVarsSection();
  }

  // Sequence frame-loop timer for the hover panel.
  let panelSeqTimer = null;
  // Token to abort stale async loads when the hovered preset changes.
  let hoverToken = 0;
  function stopPanelSequence() {
    if (panelSeqTimer) { clearInterval(panelSeqTimer); panelSeqTimer = null; }
  }

  let lastPreviewId = null;
  function showPreview(presetName, description, previewPath, previewKind, previewFrames, previewFps, presetId, varIds) {
    // Skip if the same target is already shown — avoids replaying the fade-in
    // when a re-render re-triggers mouseenter on the still-hovered element.
    if (lastPreviewId === presetId) return;
    lastPreviewId = presetId;
    lastPreviewHasMedia = !!previewPath;
    stopPanelSequence();
    const myToken = ++hoverToken;
    const kind = previewKind || 'image';

    // Each new preview target starts a fresh vars section: drop the stale
    // context so a leftover section never shows under the new preview.
    _varsCtx = null;
    _varsToken++;

    // Resolve the variables section HTML for this target. varIds defaults to the
    // single presetId (hover); showSelectedPreview passes ALL active presets'
    // ids (a group selection may reference several). Non-preset targets (group
    // headers pass 'group:<gid>') have no vars. The panel is NOT rendered until
    // this resolves, so name+image+vars appear together in one write — no empty
    // vars flash, no image-rebuild wiping a separately-filled vars section.
    const varIdsArr = Array.isArray(varIds) && varIds.length ? varIds
      : (typeof presetId === 'number' && presetId > 0 ? [presetId] : null);
    if (varIdsArr) ensureVarsSubscription();
    const varsP = varIdsArr ? buildVarsHtml(varIdsArr) : Promise.resolve(null);

    // Patch ONLY the image-wrap's innerHTML with new media, leaving the name,
    // description, and (already-rendered) vars section untouched. Used by the
    // staged image loads below once the panel has been rendered with vars.
    const setMedia = (html) => {
      if (myToken !== hoverToken) return;
      const wrap = document.querySelector('.preset-preview-panel__image-wrap');
      if (wrap) wrap.innerHTML = html || `<div class="preset-preview-panel__no-image">${i18n.t('selector.noPreview')}</div>`;
    };

    varsP.then((varsRes) => {
      if (myToken !== hoverToken) return;

      // ── no preview path: render once with vars, no media ──
      if (!previewPath) {
        renderPreviewContent(presetName, description, null, varsRes);
        return;
      }

      // ── image sequence: render first frame + vars together, then cycle ──
      if (kind === 'sequence' && Array.isArray(previewFrames) && previewFrames.length) {
        // Render immediately with a placeholder so vars show right away; the
        // first frame replaces the placeholder once decoded.
        renderPreviewContent(presetName, description, null, varsRes);
        clearTimeout(hoverTimer);
        hoverTimer = setTimeout(async () => {
          if (myToken !== hoverToken) return;
          const skin = state.get('selectedSkin');
          const sp = skin ? await api.getSkinPath(skin) : null;
          const skPath = sp && sp.success ? sp.data.replace(/\\/g, '/') : '';
          const ck = (f) => 'seq:' + f;
          const load1 = (f) => {
            const key = ck(f);
            if (previewCache.get(key)) return Promise.resolve(previewCache.get(key));
            const abs = skPath ? skPath + '/' + f : f;
            return api.getPreviewDataUrl(abs).then(r => {
              if (r?.success && r.data) { previewCache.set(key, r.data); return r.data; }
              return null;
            });
          };
          const first = await load1(previewFrames[0]);
          if (myToken !== hoverToken) return;
          if (!first) { setMedia(`<div class="preset-preview-panel__no-image">${i18n.t('selector.previewMissing')}</div>`); return; }
          setMedia(`<img src="${first}" class="preset-preview-panel__image" alt="${i18n.t('selector.noPreview')}">`);
          // Load remaining frames in the background; start cycling once ready.
          Promise.all(previewFrames.slice(1).map(load1)).then(rest => {
            if (myToken !== hoverToken) return;
            const urls = [first, ...rest].filter(Boolean);
            if (urls.length < 2) return;
            let idx = 0;
            const fps = +previewFps || 12;
            const interval = fps === -1 ? 1000 / urls.length : 1000 / Math.max(1, fps);
            panelSeqTimer = setInterval(() => {
              idx = (idx + 1) % urls.length;
              const img = document.querySelector('.preset-preview-panel__image');
              if (img && img.tagName === 'IMG') img.src = urls[idx];
              else stopPanelSequence();
            }, interval);
          });
        }, 100);
        return;
      }

      // ── single image (cached by path): render with vars, then swap media ──
      const missingHtml = `<div class="preset-preview-panel__no-image">${i18n.t('selector.previewMissing')}</div>`;
      const cached = previewCache.get(previewPath);
      if (cached) {
        renderPreviewContent(presetName, description,
          `<img src="${cached}" class="preset-preview-panel__image" alt="${i18n.t('selector.noPreview')}">`, varsRes);
        return;
      }
      if (cached === false) {
        renderPreviewContent(presetName, description, missingHtml, varsRes);
        return;
      }
      // Not yet loaded: render now with a placeholder + vars, decode the image,
      // then patch just the image-wrap.
      renderPreviewContent(presetName, description, null, varsRes);
      clearTimeout(hoverTimer);
      hoverTimer = setTimeout(async () => {
        if (myToken !== hoverToken) return;
        const skin = state.get('selectedSkin');
        const spResult = skin ? await api.getSkinPath(skin) : null;
        const skPath = spResult && spResult.success ? spResult.data.replace(/\\/g, '/') : '';
        const absPath = skPath ? skPath + '/' + previewPath : previewPath;
        const result = await api.getPreviewDataUrl(absPath);
        if (myToken !== hoverToken) return;
        if (result?.success && result.data) {
          previewCache.set(previewPath, result.data);
          setMedia(`<img src="${result.data}" class="preset-preview-panel__image" alt="${i18n.t('selector.noPreview')}">`);
        } else {
          previewCache.set(previewPath, false);
          setMedia(missingHtml);
        }
      }, 200);
    });
  }

  // When the hover ends and no item is hovered, fall back to the SELECTED
  // preset's preview (top-level / plain-group only — table-group selections are
  // nested and intentionally left as the empty state) instead of the empty hint.
  // Reuses showPreview, which already covers image/sequence/missing branches.
  // Token guarding the async vars-section load: a newer selection invalidates
  // an in-flight load so a stale result never paints over the current selection.
  let _varsToken = 0;

  function showSelectedPreview() {
    const presets = state.get('presets') || [];
    const groups = state.get('groups') || [];
    const groupMap = new Map(groups.map(g => [g.id, g]));
    const activePresets = state.get('activePresets') || {};
    for (const k of Object.keys(activePresets)) {
      // Skip table groups (their selection lives in tableRowSelection and is
      // multi-level) — only top-level (__root__) and plain groups qualify.
      if (k !== '__root__') {
        const g = groupMap.get(parseInt(k, 10));
        if (!g || g.type === 'table') continue;
      }
      const ids = Array.isArray(activePresets[k]) ? activePresets[k] : [];
      const pid = ids.find(id => presets.some(p => p.id === id));
      if (pid == null) continue;
      const preset = presets.find(p => p.id === pid);
      // Build the variables section from ALL active presets' actions (a group
      // selection may reference several presets). Pass them to showPreview so the
      // panel renders name+image+vars in one write.
      const allIds = ids.filter(id => presets.some(p => p.id === id));
      showPreview(
        preset?.meta?.name || i18n.t('preset.fallbackName', { id: pid }),
        (preset?.meta?.description || '').trim(),
        preset?.meta?.previewPath || null,
        preset?.meta?.previewKind || 'image',
        preset?.meta?.previewFrames || null,
        preset?.meta?.previewFps || 12,
        pid,
        allIds,
      );
      return;
    }
    // No top-level/plain-group selection → empty state.
    resetPreview();
  }

  // Last-rendered vars context: which preset ids + their ref-count map. The
  // refCounts are stable across a value edit (they depend on preset actions, not
  // on var values), so a live-update repaint reuses them and only re-reads the
  // (cache-backed) var values — no per-drag IPC storm.
  let _varsCtx = null;

  // Build the variables-section payload for a set of preset ids: load each
  // preset's actions, count `var:` refs, then read var values from the (warm)
  // cache and stringify the rows. Returns { html, skin, refCounts }, or null
  // when the presets reference no variables (section stays empty). Does NOT
  // touch _varsCtx — renderPreviewContent assigns it when it paints the rows.
  async function buildVarsHtml(presetIds) {
    const myToken = _varsToken;   // showPreview already bumped it for this target
    const skin = state.get('selectedSkin');
    if (!skin || !presetIds.length) return null;
    // Gather actions blobs.
    const blobs = [];
    for (const id of presetIds) {
      try {
        const r = await api.loadPreset(skin, id);
        if (r && r.success && r.data && r.data.actions) blobs.push(r.data.actions);
      } catch (_) { /* skip a failed preset, keep collecting the rest */ }
      if (myToken !== _varsToken) return null;   // superseded by a newer target
    }
    const refCounts = window.ColorVarsManager.collectVarRefs(blobs);
    if (refCounts.size === 0) return null;       // no var refs → empty section
    if (myToken !== _varsToken) return null;
    const vars = await window.ColorVarCache.list(skin);   // cache hit after warm
    if (myToken !== _varsToken) return null;
    // Return the render payload; _varsCtx is assigned by renderPreviewContent
    // when (and only when) these rows are actually painted.
    return { html: varsRowsHtml(vars, refCounts), skin, refCounts };
  }

  // Pure HTML string for the vars section rows (heading + rgb/rgba group + tint
  // group). Shared by the initial render (via buildVarsHtml → renderPreviewContent)
  // and the live-update repaint (repaintVarsFromCache). Rows reuse the toolbar
  // manager's .cvm__* classes so the preview's variable rows look identical to the
  // manager (same swatch / tag / name / refs styling) — no divergent .preset-vars
  // look. Only the heading + tint-group divider are preview-specific.
  function varsRowsHtml(vars, refCounts) {
    const referenced = vars.filter(v => refCounts.has(`${v.kind}:${v.name}`));
    if (!referenced.length) return '';
    const KIND_LABELS = { rgb: 'RGB', rgba: 'RGBA', tint: 'Tint' };
    const row = (v) => {
      const bg = window.ColorVarsManager.swatchBackground(v.value);
      const refs = refCounts.get(`${v.kind}:${v.name}`) || 1;
      const refsLbl = refs > 1 ? `<span class="cvm__refs">${escapeHtml(i18n.t('vars.refs', { n: String(refs) }))}</span>` : '';
      // Tint vars get an EDITABLE mode dropdown (same edit as the manager —
      // upsert preserves the other fields; the cache notify repaints rows).
      // rgb/rgba show their kind tag.
      let tag;
      if (v.kind === 'tint') {
        const groups = window.TintPipeline ? window.TintPipeline.MODE_GROUPS : [[['replace']]];
        const opts = groups.map(g => g.map(m =>
          `<option value="${m}"${m === (v.mode || 'replace') ? ' selected' : ''}>${escapeHtml(i18n.t('tint.mode_' + m))}</option>`).join('')).join('');
        tag = `<select class="cvm__mode form-input tint-mode" data-kind="${v.kind}" data-name="${escapeHtml(v.name)}">${opts}</select>`;
      } else {
        tag = `<span class="cvm__kind-tag">${KIND_LABELS[v.kind] || v.kind}</span>`;
      }
      return `<div class="cvm__row" data-kind="${v.kind}" data-name="${escapeHtml(v.name)}">
        <span class="cvm__swatch" style="background:${bg}"></span>
        ${tag}
        <span class="cvm__name">${escapeHtml(v.name)}</span>
        ${refsLbl}
      </div>`;
    };
    const top = referenced.filter(v => v.kind === 'rgb' || v.kind === 'rgba');
    const bottom = referenced.filter(v => v.kind === 'tint');
    const topHtml = top.length ? `<div class="cvm__list">${top.map(row).join('')}</div>` : '';
    const divider = (top.length && bottom.length) ? '<div class="cvm__divider"></div>' : '';
    const botHtml = bottom.length ? `<div class="cvm__list">${bottom.map(row).join('')}</div>` : '';
    const heading = `<div class="preset-vars__heading">${escapeHtml(i18n.t('vars.previewHeading'))}</div>`;
    return heading + topHtml + divider + botHtml;
  }

  // Vars-section interactions are DELEGATED on viewEl (the selector view root,
  // captured once at module init and never replaced). render() rebuilds the
  // whole view INCLUDING the preview panel node — per-row listeners (and even
  // panel-level ones) die with the replaced nodes, and render() restores the
  // previous panel content as an innerHTML STRING (a listener-less clone).
  // Delegating on the persistent root makes any row interactive the moment it
  // enters the DOM, whatever wrote it. skin/token are read from
  // _varsCtx/_varsToken AT EVENT TIME — no stale-closure commits.
  let _varsDelegated = false;
  function delegateVarsSection() {
    if (_varsDelegated) return;
    if (!viewEl) return;
    _varsDelegated = true;
    // swatch click → open a palette to adjust the var's value. Committing
    // writes via ColorVarCache.upsert → subscribe listeners repaint this panel.
    viewEl.addEventListener('click', (e) => {
      const sw = e.target.closest('.preset-preview-panel__vars .cvm__swatch');
      if (!sw || !_varsCtx) return;
      e.stopPropagation();
      const row = sw.closest('.cvm__row');
      openVarAdjustPicker(sw, _varsCtx.skin, row.dataset.kind, row.dataset.name);
    });
    // Double-click a row's name → inline rename (same UX as the toolbar
    // manager). Swatch/tag/mode-dropdown/refs own their actions — exclude them.
    viewEl.addEventListener('dblclick', (e) => {
      if (e.target.closest('.cvm__swatch, .cvm__kind-tag, .dd-trigger, .cvm__mode, .cvm__refs')) return;
      const row = e.target.closest('.preset-preview-panel__vars .cvm__row');
      if (!row || !_varsCtx) return;
      e.preventDefault();
      startVarRename(row, _varsCtx.skin, _varsToken);
    });
    // Tint mode dropdown → upsert (preserves value/HSL); the cache notify
    // repaints every referencing preview. 'change' bubbles, so the delegated
    // listener catches the hidden <select>'s Dropdown-enhanced commits. The
    // select sound comes from Dropdown.enhance itself (dropdown-select on
    // commit) — same as the toolbar manager; no extra sound here.
    viewEl.addEventListener('change', (e) => {
      const sel = e.target.closest('.preset-preview-panel__vars select.cvm__mode');
      if (!sel || !_varsCtx) return;
      const { skin } = _varsCtx;
      const kind = sel.dataset.kind, name = sel.dataset.name;
      ColorVarCache.getMap(skin).then(m => {
        const v = m.get(`${kind}:${name}`);
        if (!v || v.mode === sel.value) return;
        window.ColorVarCache.upsert(skin, { ...v, mode: sel.value });
      });
    });
  }

  // Per-render wiring that CANNOT be delegated: overlay the shared custom
  // dropdown on the freshly-written mode <select>s (the styled trigger is a
  // per-node insert). Called right after renderPreviewContent writes the rows
  // and after each live-update rebuild.
  function wireVarsSection() {
    const container = document.querySelector('.preset-preview-panel__vars');
    if (!container) return;
    delegateVarsSection();
    if (!window.Dropdown) return;
    const groups = window.TintPipeline
      ? window.TintPipeline.MODE_GROUPS.map(modes => modes.map(m => [m, i18n.t('tint.mode_' + m)]))
      : null;
    container.querySelectorAll('select.cvm__mode').forEach(sel => {
      window.Dropdown.enhance(sel, groups ? { groups, wheelInline: true } : {});
    });
  }

  // Repaint ONLY the vars container's rows from the cache — no actions reload,
  // no panel rebuild. Called on every "vars changed" notification (live update
  // during a drag). Reuses _varsCtx.refCounts (stable) and re-reads var values.
  async function repaintVarsFromCache() {
    if (!_varsCtx) return;
    const { skin, refCounts } = _varsCtx;
    const container = document.querySelector('.preset-preview-panel__vars');
    if (!container) return;
    const vars = await window.ColorVarCache.list(skin);   // cache hit
    if (!_varsCtx) return;   // target changed while awaiting
    // Value edits (a drag firing debounced upserts) must repaint WITHOUT
    // rebuilding the DOM: an innerHTML rebuild eats a click that lands mid-
    // repaint (mousedown on the old node, click after the node is replaced —
    // the picker then "won't open"), and drops the open swatch's highlight.
    // So when the rendered row set is unchanged, update each swatch's
    // background IN PLACE; only rebuild (with the highlight re-applied) when
    // the set of referenced vars actually changed (add/delete/rename).
    const rows = [...container.querySelectorAll('.cvm__row')];
    const rendered = rows.map(r => `${r.dataset.kind}:${r.dataset.name}`);
    const expect = vars.filter(v => refCounts.has(`${v.kind}:${v.name}`))
      .map(v => `${v.kind}:${v.name}`);
    const sameSet = rendered.length === expect.length && rendered.every(k => expect.includes(k));
    if (sameSet) {
      const byKey = new Map(vars.map(v => [`${v.kind}:${v.name}`, v]));
      for (const r of rows) {
        const v = byKey.get(`${r.dataset.kind}:${r.dataset.name}`);
        const sw = r.querySelector('.cvm__swatch');
        if (v && sw) sw.style.background = window.ColorVarsManager.swatchBackground(v.value);
        // Tint vars: keep the mode dropdown in sync too (mode edited elsewhere,
        // e.g. the manager or the editor var popover). Update the hidden select
        // AND the Dropdown-enhanced trigger's label (programmatic select.value
        // writes don't reach the custom trigger).
        const modeSel = r.querySelector('select.cvm__mode');
        if (v && v.kind === 'tint' && modeSel && modeSel.value !== (v.mode || 'replace')) {
          modeSel.value = v.mode || 'replace';
          const trig = r.querySelector('.dd-trigger');
          if (trig) trig.textContent = i18n.t('tint.mode_' + (v.mode || 'replace'));
        }
      }
      return;
    }
    container.innerHTML = varsRowsHtml(vars, refCounts);
    wireVarsSection();
    // Rebuild path: the swatch whose adjust picker is STILL OPEN would lose
    // its cp-trigger--open highlight. Re-apply it to the fresh swatch.
    if (_varsEditing) {
      const row = container.querySelector(`.cvm__row[data-kind="${_varsEditing.kind}"][data-name="${CSS.escape(_varsEditing.name)}"]`);
      const sw = row && row.querySelector('.cvm__swatch');
      if (sw) sw.classList.add('cp-trigger', 'cp-trigger--open');
    }
  }

  // Inline rename of a variable from the preview panel. Replaces the name span
  // with the SAME .cvm__field + .cvm__name-input the toolbar manager uses (so the
  // animated underline + typography match exactly — no divergent style). Enter/
  // blur commits via ColorVarCache.rename (which rewrites var: refs in preset
  // blobs + invalidates the cache → live repaint), Esc cancels.
  function startVarRename(row, skin, token) {
    if (row.classList.contains('cvm__row--renaming')) return;
    const kind = row.dataset.kind;
    const oldName = row.dataset.name;
    const nameEl = row.querySelector('.cvm__name');
    if (!nameEl) return;
    row.classList.add('cvm__row--renaming');
    // Lock the row's current pixel height for the rename (see the manager's
    // startRename for why — the input's intrinsic box can differ from the
    // span's by a pixel or two and visibly bump the section).
    row.style.height = row.getBoundingClientRect().height + 'px';
    // Reuse the manager's field wrapper so the ::after underline + input style
    // are identical to the toolbar manager's rename input.
    const field = document.createElement('div');
    field.className = 'cvm__field';
    const input = document.createElement('input');
    input.className = 'cvm__name-input';
    input.type = 'text';
    input.value = oldName;
    input.dataset.noInputConfirm = '1';
    field.appendChild(input);
    nameEl.replaceWith(field);
    input.focus();
    input.select();
    let done = false;
    const commit = (apply) => {
      if (done) return;
      done = true;
      const newName = input.value.trim();
      const restored = document.createElement('span');
      restored.className = 'cvm__name';
      restored.textContent = (apply && newName && newName !== oldName) ? newName : oldName;
      field.replaceWith(restored);
      row.classList.remove('cvm__row--renaming');
      row.style.height = '';   // release the rename height lock
      row.dataset.name = restored.textContent;
      if (apply && newName && newName !== oldName && token === _varsToken) {
        // Await any pending value-edit flush first (rename vs in-flight upsert
        // on the OLD name would resurrect the row — see _varsFlushFn above).
        const pre = _varsFlushFn ? _varsFlushFn() : Promise.resolve();
        _varsFlushFn = null;
        pre.then(() => window.ColorVarCache.rename(skin, kind, oldName, newName)).then(r => {
          if (!r || !r.success) { if (window.Toast) window.Toast.error(i18n.t('vars.renameFailed')); }
          // rename invalidates + notifies → repaintVarsFromCache re-renders rows.
        });
      }
    };
    input.addEventListener('keydown', (e) => {
      // stopPropagation: while renaming, Enter/Escape belong to the rename
      // editor ONLY — bubbling would hit outer Escape handlers and close more
      // than the rename (e.g. an open picker popover) instead of cancelling.
      if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); commit(true); }
      else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); commit(false); }
    });
    input.addEventListener('blur', () => commit(true));
  }

  // Open a normal color picker to adjust one variable's value. rgb/rgba/tint all
  // use the rgba palette here (mode is edited in the toolbar manager; this panel
  // only retints the color). The value persists via a trailing debounce (a drag
  // fires many onChange ticks; one upsert per ~150ms avoids an IPC storm), with
  // an immediate flush on close. Each upsert's subscribe notification repaints
  // every referencing row live.
  // The var (kind:name) whose adjust picker is currently open on this panel.
  // repaintVarsFromCache re-applies the swatch's open-highlight after each
  // live repaint; cleared when the picker closes.
  let _varsEditing = null;
  // Pending value-edit flush of the adjust picker. startVarRename awaits it
  // FIRST: an in-flight upsert targeting (kind, OLD name) landing after the
  // rename would resurrect the row as a duplicate (upsert identity is
  // kind+name).
  let _varsFlushFn = null;
  function openVarAdjustPicker(sw, skin, kind, name) {
    window.ColorVarCache.resolve(skin, `var:${kind}:${name}`).then(v => {
      if (!v) return;
      _varsEditing = { kind, name };
      let pending = null;       // trailing-debounce timer for the upsert
      let lastVal = v.value;
      // Persisted snapshot: v is the CACHE object — previewValue mutates
      // v.value in place every tick, so comparing lastVal against v.value
      // would always match and the upsert would NEVER fire.
      let persisted = v.value;
      const flush = () => {
        if (pending) { clearTimeout(pending); pending = null; }
        if (lastVal === persisted) { _varsFlushFn = null; return Promise.resolve(); }
        persisted = lastVal;
        v.value = lastVal;
        const patch = Object.assign({}, v, { value: lastVal });
        const p = window.ColorVarCache.upsert(skin, patch)
          .then(() => { if (_varsFlushFn === flush) _varsFlushFn = null; });
        _varsFlushFn = flush;
        return p;
      };
      _varsFlushFn = flush;
      window.ColorPicker.attach(sw, {
        type: 'rgba', alphaPercent: true, value: v.value,
        onChange: (newVal) => {
          lastVal = newVal;
          sw.style.background = window.ColorVarsManager.swatchBackground(newVal);
          if (!pending) pending = setTimeout(flush, 150);
        },
        onClose: () => { flush(); _varsEditing = null; },
      });
    });
  }

  // Live update: when any var changes (edited here or in the toolbar manager),
  // repaint the rows from the fresh cache. Subscribed once per skin.
  let _varsUnsub = null;
  let _varsSkin = null;
  function ensureVarsSubscription() {
    const skin = state.get('selectedSkin');
    if (_varsSkin === skin && _varsUnsub) return;
    if (_varsUnsub) { _varsUnsub(); _varsUnsub = null; }
    _varsSkin = skin;
    if (!skin) return;
    _varsUnsub = window.ColorVarCache.subscribe(skin, () => {
      // Cache-only repaint (refCounts are stable in _varsCtx; values come from
      // the cache the upsert just invalidated+refetched). No actions reload →
      // safe to fire on every drag tick without an IPC storm.
      if (_varsCtx) repaintVarsFromCache();
    });
  }

  function resetPreview() {
    stopPanelSequence();
    lastPreviewId = null;
    lastPreviewHasMedia = false;
    // Empty state has no vars section — drop the context so a later preview
    // doesn't rehydrate a stale one.
    _varsCtx = null;
    _varsToken++;
    const panel = document.getElementById('preset-preview-panel');
    if (panel) {
      panel.innerHTML = emptyPreviewHtml();
      panel.classList.remove('preset-preview-panel--fade');
      void panel.offsetWidth;
      panel.classList.add('preset-preview-panel--fade');
    }
  }

  function escapeHtml(str) {
    const div = document.createElement('div');
    div.textContent = str || '';
    return div.innerHTML;
  }

  // ── Divider drag ──

  function initDividerDrag() {
    const divider = document.getElementById('preset-divider');
    const body = document.querySelector('.preset-selector__body');
    const panel = document.getElementById('preset-preview-panel');
    const list = document.querySelector('.preset-selector__list');
    if (!divider || !body || !panel || !list) return;

    let dragging = false;

    divider.addEventListener('mousedown', (e) => {
      e.preventDefault();
      dragging = true;
      divider.classList.add('preset-selector__divider--active');
      document.body.style.cursor = 'ew-resize';
      document.body.style.userSelect = 'none';
    });

    document.addEventListener('mousemove', (e) => {
      if (!dragging) return;
      const bodyRect = body.getBoundingClientRect();
      const bodyW = bodyRect.width || 1;
      // Preview panel = fraction of body width (clamped 20%–70%).
      const frac = (bodyRect.right - e.clientX) / bodyW;
      const clamped = Math.max(0.2, Math.min(0.7, frac));
      panel.style.flex = `0 0 ${(clamped * 100).toFixed(1)}%`;
      list.style.flex = '1';
    });

    document.addEventListener('mouseup', () => {
      if (!dragging) return;
      dragging = false;
      divider.classList.remove('preset-selector__divider--active');
      document.body.style.cursor = '';
      document.body.style.userSelect = '';
    });
  }

  // ── State listeners ──

  // presets/groups/rootChildren are usually set together (setMultiple), so
  // collapse their renders into ONE microtask to avoid 3× rebuilds (which can
  // re-trigger row enter animations / empty-state flashes).
  let _dataRenderQueued = false;
  const queueDataRender = () => {
    if (_dataRenderQueued) return;
    _dataRenderQueued = true;
    queueMicrotask(() => { _dataRenderQueued = false; syncActivationRowKeys(); render(); });
  };
  state.on('presets', queueDataRender);
  state.on('groups', queueDataRender);
  state.on('rootChildren', queueDataRender);

  // After a move/reorder, a target option's rowKey (its row path in the table
  // group) may have changed even though its id hasn't. Re-resolve every binding's
  // dstRowKey against the current tree; drop targets that no longer resolve
  // (moved out of their table group). Writes state only if something changed.
  function syncActivationRowKeys() {
    const activations = state.get('tableActivations') || {};
    if (!activations || Object.keys(activations).length === 0) return;
    const groups = state.get('groups') || [];
    let changed = false;
    const next = {};
    for (const [srcGid, bySrc] of Object.entries(activations)) {
      const gid = Number(srcGid);
      const tg = groups.find(g => g.id === gid && g.type === 'table');
      if (!tg) { changed = true; continue; } // table group gone → drop bucket
      const rows = (window.PresetSelector && window.PresetSelector.collectAllRowsFor) ? window.PresetSelector.collectAllRowsFor(gid) : [];
      const rowOf = (optKey) => {
        for (const r of rows) {
          for (const o of r.options) {
            if (String(o.kind === 'group' ? 'group:' + o.id : o.id) === String(optKey)) return r.rowKey;
          }
        }
        return null;
      };
      const nextBySrc = {};
      for (const [srcKey, targets] of Object.entries(bySrc)) {
        const nextTargets = [];
        for (const t of targets) {
          const rk = rowOf(t.dstOption);
          if (rk == null) { changed = true; continue; } // target gone → drop
          if (rk !== t.dstRowKey) { changed = true; }
          nextTargets.push({ dstRowKey: rk, dstOption: t.dstOption });
        }
        if (nextTargets.length) nextBySrc[srcKey] = nextTargets;
        else changed = true;
      }
      if (Object.keys(nextBySrc).length) next[srcGid] = nextBySrc;
    }
    if (changed) state.set('tableActivations', next);
  }
  // On skin change, just reset the row-animation diff state; the actual
  // render happens when the new presets/groups arrive (queueDataRender). This
  // avoids a flash of empty/wrong content rendered with the OLD skin's data
  // before the new scan completes.
  state.on('selectedSkin', () => { _prevRowKeys = new Set(); });
  state.on('appMode', (mode) => { if (mode === 'use') render(); });
  state.on('activePresets', () => render());

  // Persist table UI state to config.osp (debounced).
  let _tableStateSaveTimer = null;
  function saveTableState() {
    if (_tableStateSaveTimer) clearTimeout(_tableStateSaveTimer);
    _tableStateSaveTimer = setTimeout(() => {
      const skin = state.get('selectedSkin');
      if (!skin) return;
      const expanded = state.get('tableExpandedChildren') || {};
      const expandedPlain = {};
      for (const [k, v] of Object.entries(expanded)) {
        if (v instanceof Set) expandedPlain[k] = [...v];
        else if (Array.isArray(v)) expandedPlain[k] = v;
        else expandedPlain[k] = [];
      }
      const rowSel = state.get('tableRowSelection') || {};
      const activations = state.get('tableActivations') || {};
      api.setTableState(skin, expandedPlain, rowSel, activations).catch(() => {});
    }, 500);
  }
  state.on('tableExpandedChildren', saveTableState);
  state.on('tableRowSelection', saveTableState);
  state.on('tableActivations', saveTableState);
  // Bindings changed (e.g. in the editor) → re-sync sel/expanded so the use-mode
  // table reflects the new activation edges without needing a click.
  state.on('tableActivations', resyncTableActivations);
  // tableExpandedChildren / tableRowSelection changes are always followed by an
  // explicit render() (or an activePresets change which re-renders), so they
  // don't need their own listeners — that would only multiply renders.
  // NOTE: 'groups' already has its render listener above; do NOT add a second
  // one — a duplicate causes two renders per groups change, and the second
  // rebuild discards the first render's just-added animation elements before
  // their rAF animation class is applied (no animation ever plays).

  async function toggleCollapse(groupId) {
    const skin = state.get('selectedSkin');
    if (!skin) return;
    const numericId = parseInt(groupId, 10);
    const groups = state.get('groups') || [];
    const group = groups.find(g => g.id === numericId);
    if (!group) return;
    group.collapsed = !group.collapsed;
    await api.setGroupCollapsed(skin, numericId, group.collapsed);
    _justToggledGid = numericId;
    _animDepthBase = 0;  // top-level toggle; children will animate by their depth
    state.set('groups', [...groups]);
  }

  // Shift+click: toggle this group AND every descendant group to the same state.
  async function toggleCollapseRecursive(groupId) {
    const skin = state.get('selectedSkin');
    if (!skin) return;
    const groups = state.get('groups') || [];
    const byId = new Map(groups.map(g => [g.id, g]));
    const root = byId.get(parseInt(groupId, 10));
    if (!root) return;
    const target = !root.collapsed;
    // Collect ids of the root + all descendant groups.
    const ids = [];
    const collect = (g) => {
      ids.push(g.id);
      if (!g.children) return;
      for (const c of g.children) {
        if (c.type === 'group') {
          const sub = byId.get(c.id);
          if (sub) collect(sub);
        }
      }
    };
    collect(root);
    const idSet = new Set(ids);
    // Update local state first so the UI re-renders immediately, then persist
    // in one batched call (avoiding per-group IPC + file read/write stalls).
    for (const g of groups) if (idSet.has(g.id)) g.collapsed = target;
    _justToggledGid = root.id;
    _animDepthBase = 0;
    state.set('groups', [...groups]);
    await api.setGroupsCollapsedBatch(skin, ids, target);
  }

  // Collect apply units for a checkbox (table) group, mirroring the backend
  // apply_group recursion: the group itself (1) + each visible row's selected
  // item — a preset id (1) or a child table group (recurse). Uses the SAME
  // collectTableRows as the renderer so rowKeys match tableRowSelection exactly.
  // Returns { presetIds: Set, groupIds: Set }.
  function collectApplyUnits(rootGid) {
    const groups = state.get('groups') || [];
    const byId = new Map(groups.map(g => [g.id, g]));
    const expanded = state.get('tableExpandedChildren') || {};
    const allSel = state.get('tableRowSelection') || {};
    const presetIds = new Set();
    const groupIds = new Set();
    const rec = (gid) => {
      if (groupIds.has(gid)) return; // cycle guard
      groupIds.add(gid);
      const g = byId.get(gid);
      if (!g) return;
      const sel = allSel[gid] || {};
      const rows = collectTableRows(g, groups, expanded, 0, null);
      for (const row of rows) {
        const chosen = sel[row.rowKey];
        if (typeof chosen === 'number') presetIds.add(chosen);
        else if (typeof chosen === 'string' && chosen.startsWith('group:')) rec(parseInt(chosen.slice(6), 10));
      }
    };
    rec(rootGid);
    return { presetIds, groupIds };
  }

  window.PresetSelector = {
    render,
    invalidateCache: () => { previewCache.clear(); preloadedPaths.clear(); previewCacheSkin = null; },
    collectApplyUnits,
    // Exposed so the editor's activation-binding UI can resolve rowKeys to
    // human-readable row/option labels. Both read current persisted state.
    collectTableRowsFor: (gid) => {
      const groups = state.get('groups') || [];
      const expanded = state.get('tableExpandedChildren') || {};
      const g = groups.find(x => x.id === gid);
      if (!g) return [];
      return collectTableRows(g, groups, expanded, 0, null);
    },
    // Full-subtree rows with EVERY nested table group expanded, ignoring current
    // expand state. Used by the activation-binding UI so the user can target any
    // option even if its sub-table-group isn't currently expanded.
    collectAllRowsFor: (gid) => {
      const groups = state.get('groups') || [];
      const g = groups.find(x => x.id === gid);
      if (!g) return [];
      const byId = new Map(groups.map(x => [x.id, x]));
      // Build an "all expanded" map: for each table group, mark EVERY table-
      // group option it directly owns (whether in its __direct__ row or in any
      // plain sub-group row) as expanded. collectTableRows recurses on its own
      // once each level's options are marked, so we don't recurse here — we just
      // fill each table group's own expanded set completely.
      const expanded = {};
      for (const tg of groups) {
        if (tg.type !== 'table') continue;
        const set = new Set();
        // Direct children that are table groups.
        for (const c of (tg.children || [])) {
          if (c.type === 'group') {
            const cg = byId.get(c.id);
            if (cg && cg.type === 'table') set.add(cg.id);
          }
        }
        // Table-group options living inside this table's plain sub-groups (rows).
        for (const c of (tg.children || [])) {
          if (c.type !== 'group') continue;
          const pg = byId.get(c.id);
          if (!pg || pg.type === 'table') continue; // plain sub-group = a row
          for (const sc of (pg.children || [])) {
            if (sc.type === 'group') {
              const sg = byId.get(sc.id);
              if (sg && sg.type === 'table') set.add(sg.id);
            }
          }
        }
        expanded[tg.id] = set;
      }
      return collectTableRows(g, groups, expanded, 0, null);
    },
    hasShortcutSelection: () => shortcutSelected.size > 0 || recorderActive,
    clearShortcutSelection: () => { if (recorderActive) cancelRecording(); else { shortcutSelected = new Set(); render(); } },
  };
})();
