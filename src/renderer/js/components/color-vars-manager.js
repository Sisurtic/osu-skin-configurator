// Color variables manager — shared renderer for the toolbar manager (scope:'all',
// all three kinds) and the picker variable-mode view (scope:'picker', one kind).
//
// Row UX (locked with user):
//   row = swatch + name [(tint) mode dropdown]
//   left-click   → selects (onSelect; manager stays open; outside-click/Esc closes)
//   double-click → renames (inline editable name; commits via onRename)
//   right-click  → arms delete (red underline + bottom hint); a 2nd right-click on
//                  the SAME row within 3s confirms (onDelete). Any other interaction
//                  disarms. No modal dialog.
// Below all rows: a divider, then an add-swatch (+) and an underlined name input.
//
// Also exposes collectVarRefs — the single walker reused by the use-mode preview
// panel and the toolbar's per-var "N references" badges.
(function () {
  const { parseVarRef } = window.VarRef;

  // Two-step right-click delete state. A first right-click ARMS a row (key =
  // "kind:name"); a second right-click on the same row confirms. Arming is
  // exclusive — one pending row at a time — and auto-clears after 3s or on any
  // other interaction (left-click, dblclick, rename, re-render). Lives at module
  // scope so it survives the per-render closure; renderInto clears the visual
  // state on each fresh render.
  let _pendingDelKey = null;   // "kind:name" of the armed row, or null
  let _pendingDelTimer = null;

  // Build a CSS background for a color value. Tint vars are RGBA ("r,g,b,a"); ini
  // rgb/rgba vars are "r,g,b" / "r,g,b,a". All render as an opaque-ish swatch.
  function swatchBackground(value) {
    const parts = String(value || '').split(',').map(p => p.trim());
    if (parts.length >= 3) {
      const [r, g, b] = parts;
      const a = parts.length >= 4 ? (parseFloat(parts[3]) / 255) : 1;
      return `rgba(${r},${g},${b},${isNaN(a) ? 1 : a})`;
    }
    return 'transparent';
  }

  // Tooltip for a var row: concrete value + kind + (for tint) mode.
  function varTooltip(v) {
    const kindLabel = v.kind === 'tint' ? 'Tint' : v.kind.toUpperCase();
    const mode = v.mode ? ` · ${v.mode}` : '';
    return `${kindLabel}${mode} · ${v.value}`;
  }

  const KIND_LABELS = { rgb: 'RGB', rgba: 'RGBA', tint: 'Tint' };
  // Nav payload guard for the single-ref jump — walker entries always carry
  // { kind, id, idx }; layer entries add l. Anything else is not jumpable.
  const d0Nav = (det) => det[0] && det[0].nav && det[0].nav.kind && det[0].nav.id != null && det[0].nav.idx != null;
  // Detail-slot tag (backend walker) → edit-mode tab label. The middle segment
  // of a refs-tooltip line names the TAB the referencing row lives in.
  const SLOT_TAB_KEY = { ini: 'preset.tabIni', tint: 'preset.tabTint', layer: 'preset.tabLayer' };

  // Localized helper; i18n may not be loaded when this module initializes, so
  // look up lazily at render time. Falls back to the key when missing.
  function t(key, params) {
    if (window.i18n && typeof window.i18n.t === 'function') return window.i18n.t(key, params);
    return key;
  }

  // ── Two-step right-click delete helpers ──
  // A first right-click on a REFERENCED var arms it: a red underline bar wipes
  // RIGHT-TO-LEFT to zero over the 3s confirmation window (a live countdown of
  // the time left — when it's gone, the arm expires). A second right-click on
  // the same row within that window confirms the delete. Unreferenced vars (no
  // dangling-ref risk) delete on the first right-click, no arming.
  const DEL_WINDOW_MS = 3000;

  function clearPendingDel() {
    if (_pendingDelTimer) { clearTimeout(_pendingDelTimer); _pendingDelTimer = null; }
    const key = _pendingDelKey;
    _pendingDelKey = null;
    if (key) {
      const { kind, name } = splitKey(key);
      const row = document.querySelector(`.cvm__row[data-kind="${kind}"][data-name="${CSS.escape(name)}"]`);
      if (row) row.classList.remove('cvm__row--del-pending');
    }
  }
  // Arm a row for deletion: the countdown underline animation (CSS, driven by the
  // .cvm__row--del-pending class) starts, and a toast echoes the hint. The JS
  // timer matches the 3s animation duration.
  function armPendingDel(key) {
    clearPendingDel();
    _pendingDelKey = key;
    const { kind, name } = splitKey(key);
    const row = document.querySelector(`.cvm__row[data-kind="${kind}"][data-name="${CSS.escape(name)}"]`);
    if (row) row.classList.add('cvm__row--del-pending');
    if (window.Toast) Toast.show(t('vars.deleteAgainHint'), 'warning', DEL_WINDOW_MS);
    _pendingDelTimer = setTimeout(clearPendingDel, DEL_WINDOW_MS);
  }
  // Split a "kind:name" key on the FIRST colon only — a var name may legally
  // contain a colon (var-ref names allow any char), so a naive split(':') would
  // truncate it and the row lookup would miss.
  function splitKey(key) {
    const i = key.indexOf(':');
    return i < 0 ? { kind: '', name: key } : { kind: key.slice(0, i), name: key.slice(i + 1) };
  }

  /**
   * Render the variable manager into `container`.
   * Returns { refresh(newVars), getVars() } for in-place re-render.
   */
  function renderInto(container, opts) {
    const {
      kind: kindFilter,
      scope = 'all',
      selectedName,
      selectedNames,
      onSelect, onSwatchClick, onRename, onDelete, onAdd, onModeChange,
      addKind,
      refCounts,
      // Map<"kind:name", { o, s, r, nav }[]> from the backend walker — one
      // tooltip line per reference (joined by the renderer below); nav is the
      // jump payload ({ kind, id, idx [, l] }) consumed by onRefJump.
      refDetails,
      onRefJump,
    } = opts;

    // A fresh render invalidates any armed delete: the row element it pointed at
    // is gone. Clear the timer + key (rows below read _pendingDelKey to apply the
    // red-underline class, so this must run before the rows are built).
    clearPendingDel();

    let vars = (opts.vars || []).slice();

    const filtered = () => kindFilter
      ? vars.filter(v => v.kind === kindFilter)
      : vars;

    container.innerHTML = '';
    container.className = 'cvm' + (scope === 'picker' ? ' cvm--picker' : '');

    // ── rows ──
    const list = document.createElement('div');
    list.className = 'cvm__list';
    for (const v of filtered()) {
      list.appendChild(buildRow(v));
    }
    container.appendChild(list);

    // ── divider + add row ──
    const divider = document.createElement('div');
    divider.className = 'cvm__divider';
    container.appendChild(divider);

    container.appendChild(buildAddRow());

    // Edge-fade overlays over the scrolling list (shared .scroll-edge-fade
    // CSS). The fades attach to the .cvm CONTAINER and the list is the
    // scroller — a fade inside its own scroller would scroll away with the
    // content. Both hosts sit on --bg-secondary (toolbar modal and cp-popover).
    // Do NOT attach to container.parentElement: in the picker that is the
    // .cp-popover itself, and setupEdgeFade's position:relative would override
    // its position:fixed (the popover collapses into the document flow and the
    // whole UI shifts). refresh() wipes the fades + scroller, so reset the
    // bind-once guard each render; old listeners die with the replaced list.
    if (typeof window.setupEdgeFade === 'function') {
      container._fadeBound = false;
      window.setupEdgeFade(container, list, 'var(--bg-secondary)');
      // Adding/removing rows changes scrollHeight without a scroll or a box
      // resize (the list's height is capped), so the fade's canScroll check
      // would go stale. Nudge it with a synthetic scroll tick.
      requestAnimationFrame(() => list.dispatchEvent(new Event('scroll')));
    }

    // Overlay custom dropdowns on the <select>s now that they're in the DOM.
    // Dropdown.enhance keeps the <select> as the hidden value source-of-truth and
    // inserts a styled <button> trigger + popover after it — so no native focus
    // ring on click, and the popup matches every other dropdown in the app. The
    // mode selects use the tint MODE_GROUPS grouping (divider between blend
    // categories); the add-row kind select is a flat list.
    if (window.Dropdown) {
      const groups = window.TintPipeline
        ? window.TintPipeline.MODE_GROUPS.map(modes => modes.map(m => [m, t('tint.mode_' + m)]))
        : null;
      container.querySelectorAll('select.cvm__mode').forEach(sel => {
        window.Dropdown.enhance(sel, groups ? { groups, wheelInline: true } : {});
      });
      // Only the manager (scope:'all') shows the kind selector; the picker scope
      // hides it (single-kind) — don't enhance a hidden control.
      const kindSel = container.querySelector('select.cvm__add-kind');
      if (kindSel && kindSel.style.display !== 'none') window.Dropdown.enhance(kindSel, {});
    }

    function buildRow(v) {
      const row = document.createElement('div');
      row.className = 'cvm__row';
      row.dataset.kind = v.kind;
      row.dataset.name = v.name;

      const swatch = document.createElement('span');
      swatch.className = 'cvm__swatch';
      swatch.style.background = swatchBackground(v.value);
      swatch.title = varTooltip(v);
      row.appendChild(swatch);

      const name = document.createElement('span');
      name.className = 'cvm__name';
      name.textContent = v.name;
      // scope:'all' tags each row with its kind (since kinds mix); picker scope
      // is single-kind so the tag is redundant.
      if (scope === 'all') {
        const tag = document.createElement('span');
        tag.className = 'cvm__kind-tag';
        tag.textContent = KIND_LABELS[v.kind] || v.kind;
        row.appendChild(tag);
      }

      // Tint vars carry a blend mode (multiply/replace/hue-shift/…). In the
      // manager (scope:'all') show an inline mode dropdown so it's editable here,
      // not just round-tripped on upsert. Placed BEFORE the name (left of it) so
      // the name keeps the flexible slot on the right. The <select> is overlaid by
      // Dropdown.enhance (custom popover, no native focus ring) once in the DOM.
      if (v.kind === 'tint' && typeof onModeChange === 'function') {
        const modeSel = document.createElement('select');
        modeSel.className = 'cvm__mode form-input tint-mode';
        const curMode = v.mode || 'replace';
        for (const group of window.TintPipeline.MODE_GROUPS) {
          for (const m of group) {
            const o = document.createElement('option');
            o.value = m;
            o.textContent = t('tint.mode_' + m);
            if (m === curMode) o.selected = true;
            modeSel.appendChild(o);
          }
        }
        // Changing the mode persists via onModeChange (upsert). Dropdown.enhance
        // dispatches 'change' on commit; stopPropagation so the row's own click
        // (select) doesn't also fire. The trigger's click still bubbles to the row
        // handler, which clears any armed delete — intended.
        modeSel.addEventListener('change', (e) => {
          e.stopPropagation();
          onModeChange(v, modeSel.value);
        });
        row.appendChild(modeSel);
      }

      row.appendChild(name);

      // reference-count badge (toolbar scope), if counts were supplied.
      const key = `${v.kind}:${v.name}`;
      if (refCounts && refCounts.has(key)) {
        const n = refCounts.get(key);
        const badge = document.createElement('span');
        badge.className = 'cvm__refs';
        badge.textContent = t('vars.refs', { n: String(n) });
        // Hover the badge → every reference on its own line, "preset - tab -
        // row": the edit-mode tab (INI/图像/图层, localized) and the row's
        // name inside it (INI key or source file). Empty segments are skipped.
        const det = refDetails && refDetails.get(key);
        if (det && det.length) {
          badge.title = det
            .map((d) => {
              if (!d || typeof d !== 'object') return null;
              const tab = SLOT_TAB_KEY[d.s] ? t(SLOT_TAB_KEY[d.s]) : d.s;
              return [d.o, tab, d.r].filter(x => x != null && x !== '');
            })
            .filter(Boolean)
            .map(parts => parts.join(' - '))
            .join('\n');
          // Exactly one reference → the badge jumps straight to that operation
          // (closes the manager, opens the owner's editor on the right tab and
          // selects the row). More than one is ambiguous — keep it a plain label.
          if (det.length === 1 && d0Nav(det) && typeof onRefJump === 'function') {
            badge.classList.add('cvm__refs--jump');
            badge.title += '\n' + t('vars.jumpHint');
            badge.addEventListener('click', (e) => {
              e.stopPropagation();
              clearPendingDel();
              onRefJump(det[0]);
            });
          }
        }
        row.appendChild(badge);
      }

      // highlight the selected row (picker re-renders on pick). `selectedName`
      // is the picker's active pick; `selectedNames` (toolbar manager) marks
      // every var the edit-mode preview is currently using.
      const isSel = (s) => s && s.kind === v.kind && s.name === v.name;
      if ((selectedName && isSel(selectedName)) || (selectedNames && selectedNames.some(isSel))) {
        row.classList.add('cvm__row--selected');
      }

      // swatch click → open the color editor (adjust this var's value). Stops
      // propagation so it does NOT also fire the row's select click or (on
      // dblclick) the row's rename handler — the swatch owns color editing, the
      // name owns rename.
      if (typeof onSwatchClick === 'function') {
        const onSwatch = (e) => { e.stopPropagation(); if (row.classList.contains('cvm__row--renaming')) return; clearPendingDel(); onSwatchClick(v); };
        swatch.addEventListener('click', onSwatch);
        // dblclick only stops propagation (so it can't bubble into the row's
        // rename handler) — it must NOT call onSwatchClick. A double-click
        // already delivered two click events (open, then toggle-close); a
        // third open here would read as "reopen" right after closing.
        swatch.addEventListener('dblclick', (e) => e.stopPropagation());
      }
      // left-click the row (name area) → select (highlight; manager stays open).
      // The swatch has its own handler, so this only fires for clicks on the
      // name/tag/badge — never the swatch. Any left-click disarms a pending delete.
      row.addEventListener('click', (e) => {
        if (row.classList.contains('cvm__row--renaming')) return;
        clearPendingDel();
        // Re-clicking the ALREADY-selected row is a no-op (no sound, no
        // re-commit) — matches dropdown behavior where the active item stays.
        if (row.classList.contains('cvm__row--selected')) return;
        // Picker scope: a row click is a selection commit (writes the ref into
        // the field) — same discrete select as a dropdown item.
        if (scope === 'picker' && window.Sfx) Sfx.play('dropdown-select');
        if (typeof onSelect === 'function') onSelect(v);
      });
      // double-click → inline rename, but ONLY when the click lands on the name
      // span or the row's empty space — not on the swatch, kind tag, mode
      // dropdown, or refs badge (each owns its own action). The interactive bits
      // are excluded by selector; everything else (name span, row padding) renames.
      row.addEventListener('dblclick', (e) => {
        if (e.target.closest('.cvm__swatch, .cvm__kind-tag, .dd-trigger, .cvm__mode, .cvm__refs')) return;
        e.preventDefault();
        clearPendingDel();
        startRename(row, v, name);
      });
      // right-click → delete. Unreferenced vars (no dangling-ref risk) delete on
      // the first click. Referenced vars need a 2nd confirm: the 1st click arms a
      // 3s countdown underline; a 2nd click on the SAME row within that window
      // confirms. A right-click on a different row re-arms onto it.
      row.addEventListener('contextmenu', (e) => {
        e.preventDefault();
        if (typeof onDelete !== 'function') return;
        const refs = (refCounts && refCounts.get(key)) || 0;
        if (refs === 0) {
          clearPendingDel();
          if (window.Sfx) Sfx.play('check-off');
          onDelete(v);
          return;
        }
        if (_pendingDelKey === key) {
          clearPendingDel();
          if (window.Sfx) Sfx.play('check-off');
          onDelete(v);
        } else {
          armPendingDel(key);
        }
      });
      return row;
    }

    function startRename(row, v, nameEl) {
      row.classList.add('cvm__row--renaming');
      // Lock the row's CURRENT pixel height for the duration of the rename:
      // the <input> replaces the name span and its intrinsic box can differ by
      // a pixel or two per font context, which visibly bumped the list. The
      // row is box-sizing:border-box, so an explicit height freezes it exactly.
      row.style.height = row.getBoundingClientRect().height + 'px';
      // Wrap the input so the animated underline (::after, GPU-composited
      // scaleX) lives on the wrapper — <input> can't host pseudo-elements and
      // background-size animation is janky. Wrapper keeps the name span's flex
      // slot so the text doesn't shift.
      const field = document.createElement('div');
      field.className = 'cvm__field';
      const input = document.createElement('input');
      input.className = 'cvm__name-input';
      input.type = 'text';
      input.value = v.name;
      input.dataset.noInputConfirm = '1';   // own Enter/Escape commit; skip global blur-on-Enter
      field.appendChild(input);
      nameEl.replaceWith(field);
      input.focus();
      input.select();

      let done = false;
      const commit = (applyNew) => {
        if (done) return;
        done = true;
        const newName = input.value.trim();
        const willRename = applyNew && newName && newName !== v.name && typeof onRename === 'function';
        // Optimistic update: write the new name into the restored span BEFORE
        // swapping it back, so the row shows the new name immediately. Otherwise
        // the span (still holding the old name from buildRow) would flash the old
        // value for a frame between restore and the async onRename → refresh().
        if (willRename) nameEl.textContent = newName;
        field.replaceWith(nameEl);
        row.classList.remove('cvm__row--renaming');
        row.style.height = '';   // release the rename height lock
        if (willRename) onRename(v, newName);
      };
      input.addEventListener('keydown', (e) => {
        // stopPropagation: while renaming, Enter/Escape belong to the rename
        // editor ONLY — bubbling would hit the dialog/popover Escape handlers
        // and close the whole window instead of just cancelling the rename.
        if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); commit(true); }
        else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); commit(false); }
      });
      input.addEventListener('blur', () => commit(true));
    }

    function buildAddRow() {
      const addRow = document.createElement('div');
      addRow.className = 'cvm__add';

      const swatch = document.createElement('button');
      swatch.className = 'cvm__add-swatch';
      swatch.type = 'button';
      swatch.title = t('vars.addTitle');
      // The "+" is drawn by CSS ::before/::after (matches .cp-add-color).

      const kindSel = document.createElement('select');
      kindSel.className = 'cvm__add-kind';
      for (const k of ['rgb', 'rgba', 'tint']) {
        const o = document.createElement('option');
        o.value = k; o.textContent = KIND_LABELS[k];
        kindSel.appendChild(o);
      }
      // single-kind (picker) → fix the kind and hide the selector.
      if (addKind) { kindSel.value = addKind; kindSel.style.display = 'none'; }
      else if (kindFilter) { kindSel.value = kindFilter; kindSel.style.display = 'none'; }

      const nameField = document.createElement('div');
      nameField.className = 'cvm__field';
      const nameInput = document.createElement('input');
      nameInput.className = 'cvm__add-name';
      nameInput.type = 'text';
      nameInput.placeholder = t('vars.namePlaceholder');
      nameInput.dataset.noInputConfirm = '1';   // own Enter commit; skip global blur-on-Enter
      nameField.appendChild(nameInput);

      const add = (selectAfter) => {
        const name = nameInput.value.trim();
        if (!name) return;
        const k = kindSel.value;
        if (scope === 'picker' && window.Sfx) Sfx.play('check-on');
        if (typeof onAdd === 'function') onAdd(k, name);
        nameInput.value = '';
        if (selectAfter) nameInput.focus();
      };
      swatch.addEventListener('click', () => add(false));
      nameInput.addEventListener('keydown', (e) => {
        if (e.key === 'Enter') { e.preventDefault(); add(false); }
      });

      addRow.appendChild(swatch);
      addRow.appendChild(kindSel);
      addRow.appendChild(nameField);
      return addRow;
    }

    return {
      getVars: () => vars,
      refresh(newVars) {
        vars = (newVars || []).slice();
        // re-render in place (rebuild children; container stays in the DOM).
        renderInto(container, { ...opts, vars });
      },
    };
  }

  /**
   * Walk a list of actions blobs and count each `var:<kind>:<name>` reference in
   * the color-bearing slots. Returns Map<"kind:name", number>. The slots mirror
   * the backend resolver (resolve_vars) exactly — a wire contract, not dup logic.
   */
  function collectVarRefs(actionsList) {
    const counts = new Map();
    const bump = (ref) => {
      if (!ref) return;
      counts.set(ref, (counts.get(ref) || 0) + 1);
    };
    const slot = (val) => {
      const r = parseVarRef(val);
      if (r) bump(`${r.kind}:${r.name}`);
    };
    for (const actions of actionsList) {
      if (!actions || typeof actions !== 'object') continue;
      // skinIni[].value
      const skinIni = actions.skinIni;
      if (Array.isArray(skinIni)) {
        for (const e of skinIni) { if (e) slot(e.value); }
      }
      // fileTints[].color
      const tints = actions.fileTints;
      if (Array.isArray(tints)) {
        for (const e of tints) { if (e) slot(e.color); }
      }
      // fileLayers[].layers[].color
      const layers = actions.fileLayers;
      if (Array.isArray(layers)) {
        for (const stack of layers) {
          const arr = stack && stack.layers;
          if (Array.isArray(arr)) {
            for (const l of arr) { if (l) slot(l.color); }
          }
        }
      }
    }
    return counts;
  }

  window.ColorVarsManager = { renderInto, collectVarRefs, swatchBackground };
})();
