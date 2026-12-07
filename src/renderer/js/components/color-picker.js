// Color picker — modern color selection with palette, sliders, eyedropper, and multi-format input
(function () {
  // Parse any color format to { r, g, b, a (0-255) }
  function parseColor(str) {
    if (!str || typeof str !== 'string') return { r: 0, g: 0, b: 0, a: 255 };
    str = str.trim();
    // CSS named colors (common subset)
    const NAMED = {
      black:'0,0,0', white:'255,255,255', red:'255,0,0', lime:'0,255,0', blue:'0,0,255',
      yellow:'255,255,0', cyan:'0,255,255', magenta:'255,0,255', silver:'192,192,192',
      gray:'128,128,128', maroon:'128,0,0', olive:'128,128,0', green:'0,128,0',
      purple:'128,0,128', teal:'0,128,128', navy:'0,0,128', orange:'255,165,0',
      pink:'255,192,203', transparent:'0,0,0,0',
    };
    if (NAMED[str.toLowerCase()]) {
      const p = NAMED[str.toLowerCase()].split(',').map(Number);
      return { r: p[0], g: p[1], b: p[2], a: p[3] !== undefined ? p[3] : 255 };
    }
    // hex
    if (str[0] === '#') {
      let h = str.slice(1);
      if (h.length === 3) h = h[0]+h[0]+h[1]+h[1]+h[2]+h[2];
      if (h.length === 4) h = h[0]+h[0]+h[1]+h[1]+h[2]+h[2]+h[3]+h[3];
      if (h.length >= 6) {
        return {
          r: parseInt(h.slice(0,2), 16),
          g: parseInt(h.slice(2,4), 16),
          b: parseInt(h.slice(4,6), 16),
          a: h.length >= 8 ? parseInt(h.slice(6,8), 16) : 255,
        };
      }
    }
    // rgba() / rgb()
    const mRgba = str.match(/rgba?\s*\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*(?:,\s*([\d.]+))?\s*\)/i);
    if (mRgba) {
      return {
        r: parseInt(mRgba[1]),
        g: parseInt(mRgba[2]),
        b: parseInt(mRgba[3]),
        a: mRgba[4] !== undefined ? Math.round(parseFloat(mRgba[4]) * (parseFloat(mRgba[4]) <= 1 ? 255 : 1)) : 255,
      };
    }
    // hsl() / hsla()
    const mHsl = str.match(/hsla?\s*\(\s*([\d.]+)\s*,\s*([\d.]+)%\s*,\s*([\d.]+)%\s*(?:,\s*([\d.]+))?\s*\)/i);
    if (mHsl) {
      const h = parseFloat(mHsl[1]) / 360;
      const s = parseFloat(mHsl[2]) / 100;
      const l = parseFloat(mHsl[3]) / 100;
      const [r, g, b] = window.TintPipeline.hsl2rgb(h, s, l); // raw 0..255 floats
      return { r: Math.round(r), g: Math.round(g), b: Math.round(b), a: mHsl[4] !== undefined ? Math.round(parseFloat(mHsl[4]) * 255) : 255 };
    }
    // raw R,G,B or R,G,B,A
    const parts = str.split(',').map(Number);
    if (parts.length === 3 && parts.every(n => !isNaN(n) && n <= 255)) {
      return { r: parts[0], g: parts[1], b: parts[2], a: 255 };
    }
    if (parts.length === 4 && parts.every(n => !isNaN(n) && n <= 255)) {
      return { r: parts[0], g: parts[1], b: parts[2], a: parts[3] };
    }
    return { r: 0, g: 0, b: 0, a: 255 };
  }

  // h ∈ [0,1), s,v ∈ [0,1] → {r,g,b} 0-255
  function hsvToRgb(h, s, v) {
    const i = Math.floor(h * 6);
    const f = h * 6 - i;
    const p = v * (1 - s);
    const q = v * (1 - f * s);
    const t = v * (1 - (1 - f) * s);
    let r, g, b;
    switch (i % 6) {
      case 0: r = v; g = t; b = p; break;
      case 1: r = q; g = v; b = p; break;
      case 2: r = p; g = v; b = t; break;
      case 3: r = p; g = q; b = v; break;
      case 4: r = t; g = p; b = v; break;
      default: r = v; g = p; b = q; break;
    }
    return { r: Math.round(r * 255), g: Math.round(g * 255), b: Math.round(b * 255) };
  }

  // {r,g,b} 0-255 → {h deg, s %, v %} (rounded to int)
  function rgbToHsv(r, g, b) {
    r /= 255; g /= 255; b /= 255;
    const max = Math.max(r, g, b), min = Math.min(r, g, b);
    const d = max - min;
    let h = 0;
    const s = max === 0 ? 0 : d / max;
    const v = max;
    if (d !== 0) {
      switch (max) {
        case r: h = ((g - b) / d + (g < b ? 6 : 0)); break;
        case g: h = ((b - r) / d + 2); break;
        default: h = ((r - g) / d + 4); break;
      }
      h *= 60;
    }
    return { h: Math.round(h), s: Math.round(s * 100), v: Math.round(v * 100) };
  }

  // ── sRGB ↔ CIELab (D50) ──
  // Standard sRGB → Lab: gamma-decode sRGB → linear RGB → XYZ (D50 adapted) → Lab.
  function rgbToLab(r, g, b) {
    const dec = c => { c /= 255; return c > 0.04045 ? Math.pow((c + 0.055) / 1.055, 2.4) : c / 12.92; };
    let rl = dec(r), gl = dec(g), bl = dec(b);
    // sRGB (D65) → XYZ (D50) via the standard Bradford-adapted matrix.
    const x = (rl * 0.4360747 + gl * 0.3850649 + bl * 0.1430804) / 0.96422;
    const y = (rl * 0.2225045 + gl * 0.7168786 + bl * 0.0606169) / 1.0;
    const z = (rl * 0.0139322 + gl * 0.0971045 + bl * 0.7141733) / 0.82521;
    const f = t => t > 0.008856 ? Math.cbrt(t) : (903.3 * t + 16) / 116;
    const fx = f(x), fy = f(y), fz = f(z);
    return {
      l: Math.round(116 * fy - 16),
      a: Math.round((fx - fy) * 500),
      b: Math.round((fy - fz) * 200),
    };
  }
  function labToRgb(l, a, b) {
    const fy = (l + 16) / 116;
    const fx = a / 500 + fy;
    const fz = fy - b / 200;
    const inv = f => {
      const f3 = f * f * f;
      return f3 > 0.008856 ? f3 : (116 * f - 16) / 903.3;
    };
    const x = inv(fx) * 0.96422, y = inv(fy) * 1.0, z = inv(fz) * 0.82521;
    // XYZ (D50) → linear sRGB (D65) via the inverse adapted matrix.
    const rl = x * 3.1338561 + y * -1.6168667 + z * -0.4906146;
    const gl = x * -0.9787684 + y * 1.9161415 + z * 0.0334540;
    const bl = x * 0.0719453 + y * -0.2289914 + z * 1.4056023;
    const enc = c => {
      c = Math.max(0, Math.min(1, c));
      return c > 0.0031308 ? 1.055 * Math.pow(c, 1 / 2.4) - 0.055 : 12.92 * c;
    };
    return { r: Math.round(enc(rl) * 255), g: Math.round(enc(gl) * 255), b: Math.round(enc(bl) * 255) };
  }

  function formatOutput(c, type) {
    return type === 'rgba'
      ? `${c.r},${c.g},${c.b},${c.a}`
      : `${c.r},${c.g},${c.b}`;
  }

  function colorToHex(c) {
    const hex = (n) => n.toString(16).padStart(2, '0');
    return `#${hex(c.r)}${hex(c.g)}${hex(c.b)}${c.a < 255 ? hex(c.a) : ''}`;
  }

  const PRESETS = [
    '#ffffff','#cccccc','#999999','#666666','#333333','#000000',
    '#ff9999','#ff5050','#e60000','#990000',
    '#ffcc99','#ffaa33','#e67300','#994c00',
    '#ffff99','#ffff33','#e6e600','#999900',
    '#ccff99','#99ee55','#33cc11','#559900',
    '#99ffee','#33ffcc','#00cc99','#00664d',
    '#99ddff','#33aaff','#0066ff','#003399',
    '#cc99ff','#9933ff','#6611cc','#440088',
    '#ffb3d9','#ff66b3','#e6008a','#990052',
  ];

  // User-saved colors, persisted to config.json (formerly localStorage). Held
  // in memory so the (synchronous) getters stay sync; app.js seeds this once
  // during init via setUserColors(), and writes fire-and-forget to the backend.
  let userColors = [];
  function getUserColors() {
    return userColors;
  }
  function saveUserColors(arr) {
    userColors = Array.isArray(arr) ? arr.slice() : [];
    if (window.api && typeof window.api.prefsSetUserColors === 'function') {
      window.api.prefsSetUserColors(userColors); // fire-and-forget persist
    }
  }
  // Seed the in-memory cache from config during init (no persist; it's a read).
  function setUserColors(arr) {
    userColors = Array.isArray(arr) ? arr.slice() : [];
  }
  // Tooltip text (i18n if available, else Chinese fallback). Resolved lazily at
  // render time so it follows the active language (the IIFE may load before i18n).
  const T = (k, fb) => (typeof window !== 'undefined' && window.i18n && window.i18n.t ? (window.i18n.t(k, {}) || fb) : fb);
  const T_ADD = () => T('colorPicker.addColor', '将当前颜色加入预设');
  const T_DEL = () => T('colorPicker.deleteColor', '右键删除该颜色');

  function attach(triggerEl, opts) {
    // Nested mode (opts.nested): this picker is a SECONDARY popover opened on
    // top of a still-open variable-mode popover (editing a var's value from its
    // row swatch). Skips the mutual-exclusion close so the host popover stays,
    // layers above it (.cp-popover--nested), and defers key handling per
    // createPopoverController. opts.parentPopover links it back to the host.
    const nested = !!opts.nested;
    // Stamp a stable base class on every color-picker trigger (ini swatches,
    // layer/tint swatches). The --open modifier is layered on this base when the
    // popover is open, and the global dropdown coordinator's outside-click check
    // matches it to detect a popover→popover switch (so the switch stays silent).
    if (triggerEl) triggerEl.classList.add('cp-trigger');
    // Host editors rebuild their swatch nodes when a pick writes data back
    // (onPickVar → apply/render). getLiveTrigger re-resolves the CURRENT node
    // for the field this picker is anchored to, so the open-state ring class
    // (.cp-trigger--open, the dashed var indicator) and repositioning follow
    // the replacement instead of sticking to a detached node.
    const getLiveTrigger = typeof opts.getLiveTrigger === 'function'
      ? () => {
          try { const el = opts.getLiveTrigger(); return el || triggerEl; } catch (_) { return triggerEl; }
        }
      : () => triggerEl;
    const type = opts.type || 'rgb';
    const alphaPercent = !!opts.alphaPercent; // tint picker shows alpha as 0..100 (ini stays 0..255)
    const adjust = !!opts.adjust;             // PS-style hue/sat/light offset picker (hue-shift mode)
    let current = parseColor(opts.value);
    if (type === 'rgb') current.a = 255;

    // A cp-popover is already open. Three cases:
    //  - same trigger again → toggle-close (play the close sound, like lang/vol).
    //  - a different cp swatch → close WITH sound (one-picker close+open) then
    //    reopen on the new swatch.
    //  - (if a different SYSTEM's dropdown is open it's handled by the else
    //    branch below via the coordinator.)
    // A nested attach skips all of this — its host popover stays open.
    // closeAllForce (not closeAll): after a host re-render replaced trigger
    // nodes, or a var popover + nested picker stacking, _activeClose can point
    // at only ONE of several live popovers — a plain closeAll leaves the rest
    // open and every later click mis-fires ("won't open" / "won't close").
    // Force-sweep guarantees a clean slate before opening.
    // sameTrigger ALSO matches on the .cp-trigger--open marker: when the
    // preview panel's live repaint re-applied it to a fresh swatch node (the
    // old activeTrigger is dead), clicking that swatch must still toggle
    // CLOSED, not close+reopen.
    if (nested) {
      // no mutual exclusion — layered on top of the host popover
    } else if (document.querySelector('.cp-popover')) {
      const sameTrigger = activeTrigger === triggerEl
        || triggerEl.classList.contains('cp-trigger--open');
      closeAllForce(false);
      if (sameTrigger) return;
    } else {
      // Another system's dropdown may be open — close it silently (the open
      // sound below covers the switch), then open this cp-popover.
      window.closeAllDropdowns({ silent: true });
    }
    // Opening the popover (all paths) — a dropdown-style open.
    if (window.Sfx) Sfx.play('dropdown-open');

    const popover = document.createElement('div');
    popover.className = 'cp-popover' + (nested ? ' cp-popover--nested' : '');
    popover.tabIndex = -1; // focusable so key events land here (1/2/3 mode switch)

    // ── Variable-mode picker: a popover hosting the ColorVarsManager so the
    //    user picks/creates a named variable instead of a literal color. The
    //    host (ini/tint/layer editor) supplies the kind + already-loaded vars
    //    via opts.variableMode, so this branch stays api-free. It builds its
    //    content + a guarded reposition closure, then hands them to the shared
    //    createPopoverController (like adjust + normal), so it never touches the
    //    normal-mode cleanup vars (onMove/onUp/paletteRaf) declared further down.
    if (opts.variableMode) {
      const vm = opts.variableMode;
      popover.innerHTML = `<div class="cp-var-host"></div>`;
      document.body.appendChild(popover);
      const host = popover.querySelector('.cp-var-host');
      const vmSkin = (typeof state !== 'undefined' && state && state.get) ? state.get('selectedSkin') : '';

      // Selection is tracked by the variable's STABLE ROW ID (the backend
      // rename preserves it), not by name — so a rename done elsewhere (e.g.
      // the toolbar manager) while this picker is open keeps the highlight on
      // the same variable, following its new name. No creation-order list
      // needed; the id IS the creation order.
      let selectedId = null;
      {
        const v = (vm.vars || []).find(x => vm.selectedName && x.kind === vm.selectedName.kind && x.name === vm.selectedName.name);
        selectedId = v ? v.id : null;
      }
      // NOTE: no default selection here. The first-var bind happens in the
      // host editors' right-click toggle handlers AT TOGGLE TIME (an empty var
      // list keeps the literal color), so the field is always bound by the
      // time this picker opens — vm.selectedName carries the binding.

      // Pending value-edit flush of the NESTED picker (see onSwatchClick). CRUD
      // handlers AWAIT it first: an in-flight upsert targeting (kind, OLD name)
      // that lands after a rename/delete would resurrect the row as a duplicate
      // (upsert identity is kind+name).
      let pendingFlush = null;

      const refresh = () => {
        ColorVarsManager.renderInto(host, {
          scope: 'picker',
          kind: vm.kind,
          addKind: vm.kind,
          vars: vm.vars || [],
          selectedName: vm.selectedName,
          // Selecting a var WRITES it to the field (onPickVar) but keeps the
          // picker open — the row just highlights as the active selection. The
          // user closes via outside-click / Esc / Ctrl+E, same as the toolbar
          // manager. (Per design: "selecting stays open".)
          // NOTE: we toggle the selected class IN PLACE rather than calling
          // refresh(). A full rebuild would destroy the rows mid-double-click,
          // making rename (dblclick) never fire — single-click fires first on
          // every dblclick. In-place highlight keeps the row alive for dblclick.
          onSelect: (v) => {
            vm.selectedName = { kind: v.kind, name: v.name };
            selectedId = v.id;
            host.querySelectorAll('.cvm__row').forEach(r => {
              const sel = r.dataset.kind === v.kind && r.dataset.name === v.name;
              r.classList.toggle('cvm__row--selected', sel);
            });
            if (vm.onPickVar) vm.onPickVar(v.kind, v.name);
            // onPickVar re-renders the host and replaces the trigger swatch —
            // re-stamp the open ring on the live node so the dashed var
            // indicator survives the pick.
            const live = getLiveTrigger();
            if (live && live !== triggerEl) {
              live.classList.add('cp-trigger', 'cp-trigger--open');
              activeTrigger = live;
            }
          },
          // Adding a var creates it, then refreshes the list IN PLACE (re-fetch
          // from the cache). The picker stays open — no close/reopen flicker.
          onAdd: async (kind, name) => {
            if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
            if (vm.onAdd) await vm.onAdd(kind, name);
            // Re-fetch the (now-updated) var list and re-render in place.
            if (vmSkin) vm.vars = await ColorVarCache.list(vmSkin, vm.kind);
            refresh();
          },
          // Right-click a row → delete (per design). Cache handles cross-component
          // invalidation + notify; we just re-fetch this kind's list and refresh.
          onDelete: async (v) => {
            if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
            if (vmSkin) {
              await ColorVarCache.remove(vmSkin, v.id);
              vm.vars = await ColorVarCache.list(vmSkin, vm.kind);
            }
            // If the deleted var was the active selection, drop the highlight.
            if (selectedId === v.id) { vm.selectedName = null; selectedId = null; }
            refresh();
          },
          // Double-click a row → rename (per design). Cache rewrites every ref
          // across presets/groups; re-fetch + refresh so the list shows the new
          // name. Selection is id-tracked, so the highlight follows for free.
          onRename: async (v, newName) => {
            if (pendingFlush) { await pendingFlush(); pendingFlush = null; }
            if (vmSkin) {
              await ColorVarCache.rename(vmSkin, v.kind, v.name, newName);
              vm.vars = await ColorVarCache.list(vmSkin, vm.kind);
            }
            if (selectedId === v.id) {
              const sel = vm.vars.find(x => x.id === selectedId);
              vm.selectedName = sel ? { kind: sel.kind, name: sel.name } : null;
            }
            refresh();
          },
          // Tint blend-mode dropdown — same edit the toolbar manager offers.
          // Upsert preserves the other fields; mutate v.mode in place (vm.vars
          // holds the same objects) so later re-renders match. NO refresh() —
          // a re-render would destroy the open dd-menu's trigger (and the
          // change events it still needs); the row's trigger label already
          // shows the new mode via Dropdown's own change listener.
          // Editors referencing this var repaint via ColorVarCache.subscribe.
          onModeChange: async (v, mode) => {
            const skin = (typeof state !== 'undefined' && state && state.get) ? state.get('selectedSkin') : '';
            v.mode = mode;
            if (skin) {
              await ColorVarCache.upsert(skin, {
                id: v.id, kind: v.kind, name: v.name, value: v.value,
                mode, hueShift: v.hueShift, satShift: v.satShift, lightShift: v.lightShift,
              });
            }
          },
          // Swatch click → edit the var's concrete VALUE, same as the toolbar
          // manager, but as a NESTED picker layered on top of this popover (the
          // var list stays open underneath). The row's swatch is a live anchor
          // (the popover isn't torn down). Clicking another row's swatch swaps
          // the nested editor; clicking back on the var list closes it.
          onSwatchClick: (v) => {
            if (!vmSkin) return;
            // One nested editor at a time, WITH toggle semantics: clicking the
            // SAME swatch again closes the nested picker (no reopen); clicking
            // another row's swatch swaps it. closeAll only reaches the nested
            // picker (it installed last, so _activeClose is its controller);
            // this host popover survives. activeTrigger is the nested picker's
            // anchor — compare BEFORE closing.
            const row = host.querySelector(`.cvm__row[data-kind="${v.kind}"][data-name="${CSS.escape(v.name)}"]`);
            const anchor = row ? row.querySelector('.cvm__swatch') : null;
            if (!anchor) return;
            if (_nestedPopover && _nestedPopover.isConnected) {
              // Compare by VARIABLE identity, not node identity: a list
              // refresh() (add/delete/rename) rebuilds the rows, so the live
              // anchor may not be the node the nested picker was anchored to.
              const same = _nestedVarKey === `${v.kind}:${v.name}`;
              // Toggle-close (same swatch) is the END of the interaction →
              // audible close. A swap (different swatch) stays silent: the
              // reopen below plays its own open sound.
              closeAll(!same);
              if (same) return;   // toggle-close
            }
            const isTint = v.kind === 'tint';
            // Trailing-debounce the upsert (a drag fires many onChange ticks;
            // one IPC + notify storm per tick made every referencing preview
            // repaint mid-drag — the visible jitter). Same pattern as the
            // use-mode preview panel's adjust picker. Flush on close. flush
            // RETURNS the upsert promise and registers itself as pendingFlush
            // so a following CRUD (rename/delete) awaits it instead of racing
            // an in-flight (kind, OLD name) upsert into a resurrected row.
            let pending = null;
            let lastVal = v.value;
            // Persisted snapshot: v is the CACHE object — previewValue mutates
            // v.value in place every tick, so comparing lastVal against v.value
            // would always match and the upsert would NEVER fire.
            let persisted = v.value;
            const flush = () => {
              if (pending) { clearTimeout(pending); pending = null; }
              if (lastVal === persisted) { pendingFlush = null; return Promise.resolve(); }
              persisted = lastVal;
              v.value = lastVal;
              const p = ColorVarCache.upsert(vmSkin, {
                id: v.id, kind: v.kind, name: v.name, value: lastVal,
                mode: v.mode, hueShift: v.hueShift, satShift: v.satShift, lightShift: v.lightShift,
              }).then(() => { if (pendingFlush === flush) pendingFlush = null; });
              pendingFlush = flush;
              return p;
            };
            pendingFlush = flush;
            ColorPicker.attach(anchor, {
              nested: true,
              parentPopover: popover,
              type: (v.kind === 'rgba' || isTint) ? 'rgba' : 'rgb',
              value: v.value,
              alphaPercent: isTint,
              onChange: (out) => {
                const val = typeof out === 'string' ? out : (out && out.str);
                if (!val) return;
                lastVal = val;
                // reflect the new swatch color immediately (local, no IPC).
                anchor.style.background = ColorVarsManager.swatchBackground(val);
                // Instant preview for every referencing editor — in-memory
                // mutate + notify, no IPC; the persisted upsert trails at 150ms.
                ColorVarCache.previewValue(vmSkin, v.kind, v.name, val);
                if (!pending) pending = setTimeout(flush, 150);
              },
              onClose: () => { flush(); },
            });
            // Stamp the var identity for the toggle check above; cleared by
            // the nested controller's close (ctx.nested branch).
            _nestedVarKey = `${v.kind}:${v.name}`;
          },
        });
        // NOTE: do NOT reposition on every refresh. The normal + adjust picker
        // paths position ONCE on open (and on window resize) and then stay put —
        // their content is fixed-size. Re-anchoring here on every content change
        // (select/add/delete/rename) would jump the popover, because the trigger
        // swatch's getBoundingClientRect shifts when it loses :hover scale the
        // moment the pointer moves into the popover. Position once, like them.
      };

      // Variable picker reposition: like basicReposition BUT guarded against a
      // detached/collapsed trigger. The host editors (ini/layer/tint) rebuild their
      // stages on every write, which can momentarily detach or collapse the trigger
      // swatch — getBoundingClientRect then returns {0,0,0,0} and a naive re-anchor
      // would fling the popover to the window's top-left. We cache the last good
      // {left,top} and reuse it while the trigger is unhealthy, and flip to the
      // right side if the trigger sits near the left edge (the popover opens left).
      let lastPos = null;
      const variableReposition = () => {
        if (!popover.parentNode) return;
        // Anchor to the LIVE trigger (the host may have replaced the node this
        // picker was opened on); fall back to lastPos while it is unhealthy.
        const live = getLiveTrigger();
        const r = (live && live.isConnected) ? live.getBoundingClientRect() : null;
        const healthy = r && (r.width > 1 || r.height > 1);
        if (!healthy) {
          if (lastPos) { popover.style.left = lastPos.left + 'px'; popover.style.top = lastPos.top + 'px'; }
          else {
            // Never positioned (trigger already detached at install time):
            // fall back to a visible clamped spot instead of the popover's
            // unpositioned flow location (bottom-left, mostly offscreen).
            popover.style.left = Math.max(8, window.innerWidth - popover.offsetWidth - 20) + 'px';
            popover.style.top = Math.max(8, window.innerHeight - popover.offsetHeight - 20) + 'px';
          }
          return;
        }
        const pw = popover.offsetWidth, ph = popover.offsetHeight;
        const left = r.left - pw - 6;
        let top = r.top;
        if (top + ph > window.innerHeight - 20) top = window.innerHeight - ph - 20;
        const finalLeft = left < 8 ? (r.right + 6) : left;
        popover.style.left = finalLeft + 'px';
        popover.style.top = top + 'px';
        lastPos = { left: finalLeft, top };
      };

      activeForward = null;
      // Live follow of external var changes (toolbar manager edits while this
      // picker is open): value-only changes repaint swatches IN PLACE (a full
      // rebuild would tear down the nested editor's anchor mid-drag); structural
      // changes (add/delete/rename) re-render, with the id-tracked selection
      // following renames to their new names.
      let unsubVars = null;
      if (vmSkin) {
        unsubVars = ColorVarCache.subscribe(vmSkin, async () => {
          const fresh = await ColorVarCache.list(vmSkin, vm.kind);
          const old = vm.vars || [];
          const structural = fresh.length !== old.length
            || fresh.some(v => !old.some(o => o.id === v.id && o.name === v.name));
          if (!structural) {
            // Value/mode-only: update the row swatches in place.
            host.querySelectorAll('.cvm__row').forEach(r => {
              const v = fresh.find(x => x.kind === r.dataset.kind && x.name === r.dataset.name);
              const sw = r && v && r.querySelector('.cvm__swatch');
              if (sw) sw.style.background = ColorVarsManager.swatchBackground(v.value);
            });
            vm.vars = fresh;
            return;
          }
          vm.vars = fresh;
          if (selectedId != null) {
            const sel = fresh.find(v => v.id === selectedId);
            vm.selectedName = sel ? { kind: sel.kind, name: sel.name } : null;
            if (!sel) selectedId = null;
          }
          refresh();
        });
      }
      // Render content FIRST so popover.offsetHeight is accurate when the
      // controller positions on install(). refresh() intentionally knows nothing
      // about positioning — re-anchoring on every content change was the jitter
      // bug (the trigger swatch unscales when the pointer enters the popover).
      refresh();
      const userOnClose = opts.onClose;
      const controller = createPopoverController({
        triggerEl,
        popover,
        liveTrigger: getLiveTrigger,
        onClose: (...a) => { if (unsubVars) { unsubVars(); unsubVars = null; } if (pendingFlush) { pendingFlush(); pendingFlush = null; } if (userOnClose) userOnClose(...a); },
        reposition: variableReposition,
      });
      controller.install();
      return;
    }

    // ── PS-style adjust picker (hue-shift mode): 4 standalone sliders ──
    // Hue -180..180, Sat -100..100, Light -100..100, Opacity 0..100.
    // onChange returns { hue, sat, light, alpha } (object, not a color string).
    // Builds its sliders + reposition (basicReposition), then hands them to the
    // shared createPopoverController. No normal-mode cleanup vars needed.
    if (adjust) {
      const seed = (opts.value && typeof opts.value === 'object') ? opts.value : {};
      const st = {
        hue: Math.max(-180, Math.min(180, +seed.hue || 0)),
        sat: Math.max(-100, Math.min(100, +seed.sat || 0)),
        light: Math.max(-100, Math.min(100, +seed.light || 0)),
        alpha: Math.max(0, Math.min(100, +seed.alpha != null ? seed.alpha : 100)),
      };
      popover.innerHTML = `
        <div class="cp-adjust-preview">
          <div class="cp-adjust-strip" data-strip="before"></div>
          <div class="cp-adjust-strip" data-strip="after"></div>
        </div>
        <div class="cp-comp-sliders cp-comp-sliders--adjust"></div>`;
      document.body.appendChild(popover);
      const sliders = popover.querySelector('.cp-comp-sliders');
      const stripBefore = popover.querySelector('.cp-adjust-strip[data-strip="before"]');
      const stripAfter = popover.querySelector('.cp-adjust-strip[data-strip="after"]');

      // Apply hue/sat/light shifts to an [r,g,b] (0..255) → [r,g,b] (0..255).
      // HSL math lives in TintPipeline (window.TintPipeline.rgb2hsl/hsl2rgb);
      // cached locally since shiftRgb runs per swatch.
      function shiftRgb(rgb) {
        const TP = window.TintPipeline;
        const hsl = TP.rgb2hsl(rgb[0], rgb[1], rgb[2]);
        const H = ((hsl[0] + st.hue / 360) % 1 + 1) % 1;
        const S = Math.min(1, Math.max(0, hsl[1] + st.sat / 100));
        const L = Math.min(1, Math.max(0, hsl[2] + st.light / 100));
        const o = TP.hsl2rgb(H, S, L);
        return [Math.round(o[0]), Math.round(o[1]), Math.round(o[2])];
      }
      // A full-saturation mid-lightness hue spectrum sample list for the strips.
      const SPECTRUM = [];
      for (let i = 0; i <= 12; i++) { const c = hsvToRgb(i / 12, 1, 1); SPECTRUM.push([c.r, c.g, c.b]); }

      const channels = [
        { key: 'hue', label: 'H', min: -180, max: 180,
          grad: () => 'linear-gradient(to right,#f00,#ff0,#0f0,#0ff,#00f,#f0f,#f00)' },
        { key: 'sat', label: 'S', min: -100, max: 100,
          grad: () => { const m = st.hue / 360; const lo = hsvToRgb(m, 0, 1), hi = hsvToRgb(m, 1, 1); return `linear-gradient(to right,rgb(${lo.r},${lo.g},${lo.b}),rgb(${hi.r},${hi.g},${hi.b}))`; } },
        { key: 'light', label: 'L', min: -100, max: 100,
          grad: () => 'linear-gradient(to right,#000,#fff)' },
        { key: 'alpha', label: 'A', min: 0, max: 100,
          grad: () => 'linear-gradient(to right,rgba(128,128,128,0),rgba(128,128,128,1))' },
      ];

      sliders.innerHTML = channels.map((ch, i) => `
        <div class="cp-comp-row" data-ch="${ch.key}" data-idx="${i}">
          <span class="cp-comp-label" data-idx="${i}">${ch.label}</span>
          <div class="cp-comp-track" data-idx="${i}"><div class="cp-comp-thumb"></div></div>
          <input type="number" class="form-input cp-num-input" min="${ch.min}" max="${ch.max}" step="1" data-ch="${ch.key}" data-idx="${i}">
        </div>`).join('');

      function renderAdjust() {
        channels.forEach(ch => {
          const row = sliders.querySelector(`.cp-comp-row[data-ch="${ch.key}"]`);
          if (!row) return;
          const v = st[ch.key];
          const pct = (v - ch.min) / (ch.max - ch.min);
          const thumb = row.querySelector('.cp-comp-thumb');
          thumb.style.left = `calc(${pct} * (100% - 10px))`;
          thumb.style.transform = 'translateY(-50%)';
          thumb.style.background = '#fff';
          row.querySelector('.cp-comp-track').style.background = ch.grad();
          const inp = row.querySelector('.cp-num-input');
          if (inp !== document.activeElement) inp.value = Math.round(v);
        });
        // Before/after preview strips: the same hue spectrum, the lower one with
        // the current shifts applied, so the user sees the adjustment's effect.
        const stops = (rgbArr) => rgbArr.map(c => `rgb(${c[0]},${c[1]},${c[2]})`).join(',');
        stripBefore.style.background = `linear-gradient(to right,${stops(SPECTRUM)})`;
        stripAfter.style.background = `linear-gradient(to right,${stops(SPECTRUM.map(shiftRgb))})`;
        // Reflect the adjustment on the trigger swatch too (mirrors the base
        // color the tint stage uses — single source: TintPipeline.HUE_SHIFT_BASE_RGB).
        const baseShifted = shiftRgb(window.TintPipeline.HUE_SHIFT_BASE_RGB);
        triggerEl.style.background = `rgb(${baseShifted[0]},${baseShifted[1]},${baseShifted[2]})`;
      }

      function commit(key, rawVal) {
        let v = Math.round(Number(rawVal));
        if (isNaN(v)) return;
        const ch = channels.find(c => c.key === key);
        v = Math.max(ch.min, Math.min(ch.max, v));
        // Tick only on an integer change so a held-still drag stays silent; the
        // Sfx internal throttle (30ms) is the backstop against rapid moves.
        if (v !== st[key] && window.Sfx) Sfx.play('tick');
        st[key] = v;
        renderAdjust();
        if (opts.onChange) opts.onChange({ hue: st.hue, sat: st.sat, light: st.light, alpha: st.alpha });
      }

      function bindAdjustSlider(ch) {
        const row = sliders.querySelector(`.cp-comp-row[data-ch="${ch.key}"]`);
        const track = row.querySelector('.cp-comp-track');
        const inp = row.querySelector('.cp-num-input');
        const fromX = (clientX) => {
          const r = track.getBoundingClientRect();
          const pct = Math.max(0, Math.min(1, (clientX - r.left) / r.width));
          return ch.min + pct * (ch.max - ch.min);
        };
        track.addEventListener('mousedown', e => {
          const ae = document.activeElement;
          if (ae && ae.tagName === 'INPUT' && ae !== inp) ae.blur();
          const mv = ev => commit(ch.key, fromX(ev.clientX));
          const up = () => { document.removeEventListener('mousemove', mv); document.removeEventListener('mouseup', up); };
          document.addEventListener('mousemove', mv);
          document.addEventListener('mouseup', up);
          commit(ch.key, fromX(e.clientX));
          e.preventDefault();
        });
        inp.addEventListener('input', () => commit(ch.key, inp.value));
        inp.addEventListener('wheel', () => { if (window.Sfx) Sfx.play('tick'); inp.focus(); setTimeout(() => commit(ch.key, inp.value), 0); }, { passive: true });
      }
      channels.forEach(bindAdjustSlider);

      // Adjust mode has no external text input to forward; no-op.
      activeForward = null;
      // Render content FIRST so popover.offsetHeight is accurate when the
      // controller positions on install().
      renderAdjust();
      const controller = createPopoverController({
        triggerEl,
        popover,
        onClose: opts.onClose,
        reposition: () => basicReposition(triggerEl, popover),
      });
      controller.install();
      return;
    }

    popover.innerHTML = `
      <div class="cp-palette-wrap">
        <canvas class="cp-palette" width="120" height="120"></canvas>
        <div class="cp-palette-cursor" style="position:absolute;width:8px;height:8px;border:2px solid #fff;border-radius:50%;pointer-events:none;box-shadow:0 0 2px rgba(0,0,0,.5);transform:translate(-50%,-50%)"></div>
      </div>
      <div class="cp-input-row">
        <div class="cp-mode-tags">
          <button type="button" class="cp-mode-tag is-active" data-mode="hsv">HSB</button>
          <button type="button" class="cp-mode-tag" data-mode="rgb">RGB</button>
          <button type="button" class="cp-mode-tag" data-mode="lab">Lab</button>
          <input type="text" class="form-input cp-hex-input" autocomplete="off" spellcheck="false">
        </div>
        <div class="cp-comp-sliders"></div>
      </div>
      <div class="cp-presets">
        ${PRESETS.map(hex => `<span class="cp-preset-swatch" style="background:${hex}" data-hex="${hex}"></span>`).join('')}
        ${getUserColors().map(hex => `<span class="cp-preset-swatch cp-preset-swatch--user" style="background:${hex}" data-hex="${hex}" title="${T_DEL()}"></span>`).join('')}
        <button type="button" class="cp-add-color" title="${T_ADD()}"></button>
      </div>
    `;

    document.body.appendChild(popover);

    // Elements
    const paletteCanvas = popover.querySelector('.cp-palette');
    const paletteCtx = paletteCanvas.getContext('2d');
    const paletteCursor = popover.querySelector('.cp-palette-cursor');
    const compSliders = popover.querySelector('.cp-comp-sliders');
    const hexInput = popover.querySelector('.cp-hex-input');
    const modeTags = popover.querySelectorAll('.cp-mode-tag');
    // Active color-entry mode: 'hsv' | 'rgb' | 'lab' | 'hex'.
    let mode = 'hsv';
    // Which channel is active (selected) within the current mode — drives the
    // palette's two axes (the other two channels) and label highlight.
    let activeChannel = 0;
    // Per-mode component caches: store the last HSV/Lab representation so editing
    // ONE channel doesn't round-trip through RGB and drift the other two (e.g.
    // changing S must not perturb H/V). Refreshed whenever current changes via a
    // non-slider path (palette drag, hex input, mode switch, external input).
    let hsvCache = rgbToHsv(current.r, current.g, current.b);
    let labCache = rgbToLab(current.r, current.g, current.b);
    function refreshCaches() {
      hsvCache = rgbToHsv(current.r, current.g, current.b);
      labCache = rgbToLab(current.r, current.g, current.b);
    }

    let draggingPalette = false;
    // rAF token for coalescing palette-drag DOM updates (see setFromPalette).
    let paletteRaf = null;

    const hsv = rgbToHsv(current.r, current.g, current.b);

    // Sync point: every external mutation (palette drag, hex input, preset
    // click, applyValue) calls this to refresh the per-mode caches. Slider edits
    // bypass it (they set the cache directly so editing one channel doesn't
    // round-trip-drift the others).
    function refreshHueFromCurrent() {
      refreshCaches();
    }

    // Draw the palette as a 2-axis gradient: X = one channel (left=min→right=max),
    // Y = another (top=max→bottom=min). Each pixel's color is computed by setting
    // those two channels to the pixel's coordinates (the active channel keeps its
    // current value) and converting back to RGB. Done via ImageData for speed.
    function drawPalette() {
      const w = paletteCanvas.width;
      const h = paletteCanvas.height;
      const axes = paletteAxes();
      const xCh = axes.x, yCh = axes.y;
      const img = paletteCtx.createImageData(w, h);
      const data = img.data;
      const xRange = xCh.max - xCh.min;
      const yRange = yCh.max - yCh.min;
      for (let py = 0; py < h; py++) {
        const yVal = yCh.max - (py / (h - 1)) * yRange;
        for (let px = 0; px < w; px++) {
          const xVal = xCh.min + (px / (w - 1)) * xRange;
          const c = axes.at(xVal, yVal);
          const idx = (py * w + px) * 4;
          data[idx] = c.r; data[idx + 1] = c.g; data[idx + 2] = c.b; data[idx + 3] = 255;
        }
      }
      paletteCtx.putImageData(img, 0, 0);
    }

    // Position the cursor at the current color's (x,y) channel values.
    function updatePaletteCursor() {
      const w = paletteCanvas.clientWidth;
      const h = paletteCanvas.clientHeight;
      const { x: xCh, y: yCh } = paletteAxes();
      const xPct = (xCh.get() - xCh.min) / (xCh.max - xCh.min);
      const yPct = (yCh.get() - yCh.min) / (yCh.max - yCh.min);
      paletteCursor.style.left = (xPct * w) + 'px';
      paletteCursor.style.top = ((1 - yPct) * h) + 'px';
    }

    function updateAllUI(silent) {
      drawPalette();
      updatePaletteCursor();
      renderCompSliders();
      syncHexInput();
      // Update trigger swatch
      triggerEl.style.background = type === 'rgba'
        ? `rgba(${current.r},${current.g},${current.b},${current.a/255})`
        : `rgb(${current.r},${current.g},${current.b})`;
      // silent = forwarded from an external input that already owns iniEdits → skip onChange echo
      if (!silent && opts.onChange) opts.onChange(formatOutput(current, type));
    }

    // ── Component sliders (R/G/B or H/S/V or H/S/L, + A for rgba) ──
    // Each mode defines 3 channels: { key, label, max, get(rgb)->value,
    // set(rgb, value)->rgb, gradient(rgb)->css }.
    function channelsFor(m) {
      if (m === 'hsv') {
        const toHsv = () => rgbToHsv(current.r, current.g, current.b);
        const fromHsv = (h, s, v) => { const o = hsvToRgb(h / 360, s / 100, v / 100); return { r: o.r, g: o.g, b: o.b }; };
        return [
          { key: 'h', label: 'H', max: 360, get: () => hsvCache.h, set: v => { hsvCache = { h: v, s: hsvCache.s, v: hsvCache.v }; return fromHsv(v, hsvCache.s, hsvCache.v); },
            grad: () => 'linear-gradient(to right, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00)' },
          { key: 's', label: 'S', max: 100, get: () => hsvCache.s, set: v => { hsvCache = { h: hsvCache.h, s: v, v: hsvCache.v }; return fromHsv(hsvCache.h, v, hsvCache.v); },
            grad: () => { const a = hsvToRgb(hsvCache.h / 360, 0, hsvCache.v / 100), b = hsvToRgb(hsvCache.h / 360, 1, hsvCache.v / 100); return `linear-gradient(to right, rgb(${a.r},${a.g},${a.b}), rgb(${b.r},${b.g},${b.b}))`; } },
          { key: 'v', label: 'B', max: 100, get: () => hsvCache.v, set: v => { hsvCache = { h: hsvCache.h, s: hsvCache.s, v }; return fromHsv(hsvCache.h, hsvCache.s, v); },
            grad: () => { const a = hsvToRgb(hsvCache.h / 360, hsvCache.s / 100, 0), b = hsvToRgb(hsvCache.h / 360, hsvCache.s / 100, 1); return `linear-gradient(to right, rgb(${a.r},${a.g},${a.b}), rgb(${b.r},${b.g},${b.b}))`; } },
        ];
      }
      if (m === 'lab') {
        const fromLab = (l, a, b) => labToRgb(l, a, b);
        return [
          { key: 'l', label: 'L', min: 0, max: 100, get: () => labCache.l, set: v => { labCache = { l: v, a: labCache.a, b: labCache.b }; return fromLab(v, labCache.a, labCache.b); },
            grad: () => { const lo = fromLab(0, labCache.a, labCache.b), hi = fromLab(100, labCache.a, labCache.b); return `linear-gradient(to right, rgb(${lo.r},${lo.g},${lo.b}), rgb(${hi.r},${hi.g},${hi.b}))`; } },
          { key: 'a', label: 'a', min: -128, max: 127, get: () => labCache.a, set: v => { labCache = { l: labCache.l, a: v, b: labCache.b }; return fromLab(labCache.l, v, labCache.b); },
            grad: () => { const lo = fromLab(labCache.l, -128, labCache.b), hi = fromLab(labCache.l, 127, labCache.b); return `linear-gradient(to right, rgb(${lo.r},${lo.g},${lo.b}), rgb(${hi.r},${hi.g},${hi.b}))`; } },
          { key: 'b', label: 'b', min: -128, max: 127, get: () => labCache.b, set: v => { labCache = { l: labCache.l, a: labCache.a, b: v }; return fromLab(labCache.l, labCache.a, v); },
            grad: () => { const lo = fromLab(labCache.l, labCache.a, -128), hi = fromLab(labCache.l, labCache.a, 127); return `linear-gradient(to right, rgb(${lo.r},${lo.g},${lo.b}), rgb(${hi.r},${hi.g},${hi.b}))`; } },
        ];
      }
      // rgb
      return [
        { key: 'r', label: 'R', min: 0, max: 255, get: () => current.r, set: v => ({ r: v, g: current.g, b: current.b }),
          grad: () => `linear-gradient(to right, rgb(0,${current.g},${current.b}), rgb(255,${current.g},${current.b}))` },
        { key: 'g', label: 'G', min: 0, max: 255, get: () => current.g, set: v => ({ r: current.r, g: v, b: current.b }),
          grad: () => `linear-gradient(to right, rgb(${current.r},0,${current.b}), rgb(${current.r},255,${current.b}))` },
        { key: 'b', label: 'B', min: 0, max: 255, get: () => current.b, set: v => ({ r: current.r, g: current.g, b: v }),
          grad: () => `linear-gradient(to right, rgb(${current.r},${current.g},0), rgb(${current.r},${current.g},255))` },
      ];
    }

    // The two palette axes when `activeChannel` is selected in the current mode,
    // plus `at(xVal, yVal)` that returns the RGB for a given (x,y) WITHOUT
    // touching current (the active channel keeps its current value). This keeps
    // pixel drawing correct (no current pollution between axes) and fast (one
    // conversion per pixel instead of nested sets each re-deriving HSV/Lab).
    function paletteAxes() {
      const ch = channelsFor(mode);
      const cur = { r: current.r, g: current.g, b: current.b };
      const hsv = hsvCache;
      const lab = labCache;
      // helpers scoped to the mode + active channel
      if (mode === 'hsv') {
        const h = hsv.h, s = hsv.s, v = hsv.v;
        if (activeChannel === 0) return { x: { min: 0, max: 100, get: () => s }, y: { min: 0, max: 100, get: () => v }, at: (xv, yv) => hsvToRgb(h / 360, xv / 100, yv / 100) };
        if (activeChannel === 1) return { x: { min: 0, max: 360, get: () => h }, y: { min: 0, max: 100, get: () => v }, at: (xv, yv) => hsvToRgb(xv / 360, s / 100, yv / 100) };
        return { x: { min: 0, max: 360, get: () => h }, y: { min: 0, max: 100, get: () => s }, at: (xv, yv) => hsvToRgb(xv / 360, yv / 100, v / 100) };
      }
      if (mode === 'lab') {
        const L = lab.l, A = lab.a, B = lab.b;
        if (activeChannel === 0) return { x: { min: -128, max: 127, get: () => A }, y: { min: -128, max: 127, get: () => B }, at: (xv, yv) => labToRgb(L, xv, yv) };
        if (activeChannel === 1) return { x: { min: 0, max: 100, get: () => L }, y: { min: -128, max: 127, get: () => B }, at: (xv, yv) => labToRgb(xv, A, yv) };
        return { x: { min: 0, max: 100, get: () => L }, y: { min: -128, max: 127, get: () => A }, at: (xv, yv) => labToRgb(xv, yv, B) };
      }
      // rgb (default)
      if (activeChannel === 0) return { x: { min: 0, max: 255, get: () => cur.g }, y: { min: 0, max: 255, get: () => cur.b }, at: (xv, yv) => ({ r: cur.r, g: xv, b: yv }) };
      if (activeChannel === 1) return { x: { min: 0, max: 255, get: () => cur.r }, y: { min: 0, max: 255, get: () => cur.b }, at: (xv, yv) => ({ r: xv, g: cur.g, b: yv }) };
      return { x: { min: 0, max: 255, get: () => cur.r }, y: { min: 0, max: 255, get: () => cur.g }, at: (xv, yv) => ({ r: xv, g: yv, b: cur.b }) };
    }

    // Build/refresh the component slider rows. Called on every current/mode change.
    function renderCompSliders() {
      const channels = channelsFor(mode);
      const rows = type === 'rgba' ? [...channels, {
        key: 'alpha', label: 'A',
        // alphaPercent (tint picker): display alpha as 0..100; stored value stays 0..255.
        min: 0, max: alphaPercent ? 100 : 255,
        get: () => alphaPercent ? Math.round(current.a / 2.55) : current.a,
        set: v => ({ r: current.r, g: current.g, b: current.b, a: alphaPercent ? Math.round(v * 2.55) : v }),
        grad: () => `linear-gradient(to right, rgba(${current.r},${current.g},${current.b},0), rgba(${current.r},${current.g},${current.b},1))`,
      }] : channels;
      // Rebuild DOM only when the channel set changes (mode switch); otherwise
      // just update positions/gradients/values in place (keeps focus).
      const existing = compSliders.querySelectorAll('.cp-comp-row');
      const needRebuild = existing.length !== rows.length || [...existing].some((el, i) => el.dataset.ch !== rows[i].key);
      if (needRebuild) {
        compSliders.innerHTML = rows.map((ch, i) => `
          <div class="cp-comp-row" data-ch="${ch.key}" data-idx="${i}">
            <span class="cp-comp-label" data-idx="${i}">${ch.label}</span>
            <div class="cp-comp-track" data-idx="${i}"><div class="cp-comp-thumb"></div></div>
            <input type="number" class="form-input cp-num-input" min="${ch.min != null ? ch.min : 0}" max="${ch.max}" step="1" data-ch="${ch.key}" data-idx="${i}">
          </div>`).join('');
        rows.forEach(ch => bindCompSlider(ch));
        // Click label / focus input / mousedown track selects that channel
        // (drives the palette's two axes + label highlight).
        compSliders.querySelectorAll('[data-idx]').forEach(el => {
          const ev = el.tagName === 'INPUT' ? 'focus' : 'mousedown';
          el.addEventListener(ev, () => selectChannel(parseInt(el.dataset.idx, 10)));
        });
      }
      // Update positions, gradients, number values, highlight.
      rows.forEach((ch, i) => {
        const row = compSliders.querySelector(`.cp-comp-row[data-ch="${ch.key}"]`);
        if (!row) return;
        const lo = ch.min != null ? ch.min : 0;
        const v = Math.max(lo, Math.min(ch.max, ch.get()));
        const pct = (v - lo) / (ch.max - lo);
        // Thumb edges hug the track's inner walls (box-sizing: border-box;
        // thumb is 10px wide, no border).
        row.querySelector('.cp-comp-thumb').style.left = `calc(${pct} * (100% - 10px))`;
        row.querySelector('.cp-comp-thumb').style.transform = 'translateY(-50%)';
        // Thumb fill = the current color, so each slider shows what its value
        // resolves to; a light ring separates it from same-colored track stops.
        const curCss = type === 'rgba'
          ? `rgba(${current.r},${current.g},${current.b},${current.a/255})`
          : `rgb(${current.r},${current.g},${current.b})`;
        row.querySelector('.cp-comp-thumb').style.background = curCss;
        row.querySelector('.cp-comp-track').style.background = ch.grad();
        const inp = row.querySelector('.cp-num-input');
        if (inp !== document.activeElement) inp.value = Math.round(v);
        // Highlight the active channel's label (the one whose axes drive palette).
        const isActive = i === activeChannel && i < channelsFor(mode).length;
        row.querySelector('.cp-comp-label').classList.toggle('is-active', isActive);
      });
    }

    // Selecting a channel (via label/track/input focus) re-points the palette's
    // two axes at the other two channels and highlights the label.
    function selectChannel(idx) {
      // Alpha is not a palette channel — never select it.
      if (idx >= channelsFor(mode).length) return;
      if (idx === activeChannel) return;
      if (window.Sfx) Sfx.play('check-on');
      activeChannel = idx;
      drawPalette();
      updatePaletteCursor();
      // Refresh label highlight only (cheap; avoids full slider rebuild).
      compSliders.querySelectorAll('.cp-comp-label').forEach((el, i) => {
        el.classList.toggle('is-active', i === activeChannel);
      });
    }

    function bindCompSlider(ch) {
      const row = compSliders.querySelector(`.cp-comp-row[data-ch="${ch.key}"]`);
      if (!row) return;
      const track = row.querySelector('.cp-comp-track');
      const thumb = row.querySelector('.cp-comp-thumb');
      const inp = row.querySelector('.cp-num-input');
      function commit(rawVal) {
        let v = Math.round(Number(rawVal));
        if (isNaN(v)) return;
        const lo = ch.min != null ? ch.min : 0;
        v = Math.max(lo, Math.min(ch.max, v));
        // Tick only on an integer change so a held-still drag stays silent; the
        // Sfx internal throttle (30ms) is the backstop against rapid moves.
        if (typeof ch.get === 'function' && v !== Math.round(ch.get()) && window.Sfx) Sfx.play('tick');
        const next = ch.set(v);
        current.r = next.r; current.g = next.g; current.b = next.b;
        if (type === 'rgba' && next.a !== undefined) current.a = next.a;
        // Don't refreshHueFromCurrent here: the slider's set already updated the
        // HSV/Lab cache, and re-deriving from current would round-trip-drift the
        // other channels.
        updateAllUI();
      }
      function fromX(clientX) {
        const r = track.getBoundingClientRect();
        const pct = Math.max(0, Math.min(1, (clientX - r.left) / r.width));
        const lo = ch.min != null ? ch.min : 0;
        return lo + pct * (ch.max - lo);
      }
      // Register move/up on mousedown and clean up on mouseup — registering
      // once at bind time would leave them removed after the first drag.
      track.addEventListener('mousedown', e => {
        // Blur any focused input so its value commits + the next Enter closes.
        const ae = document.activeElement;
        if (ae && ae.tagName === 'INPUT' && ae !== inp) ae.blur();
        const onMove = ev => commit(fromX(ev.clientX));
        const onUp = () => {
          document.removeEventListener('mousemove', onMove);
          document.removeEventListener('mouseup', onUp);
        };
        document.addEventListener('mousemove', onMove);
        document.addEventListener('mouseup', onUp);
        commit(fromX(e.clientX));
        e.preventDefault();
      });
      inp.addEventListener('input', () => commit(inp.value));
      // WebView2's number-input wheel changes the value WITHOUT firing 'input'.
      // Treat hover-wheel as selecting this channel (palette axes follow) +
      // focusing the input + syncing the value.
      inp.addEventListener('wheel', () => {
        if (window.Sfx) Sfx.play('tick');
        const idx = parseInt(row.dataset.idx, 10);
        if (idx < channelsFor(mode).length) selectChannel(idx);
        inp.focus();
        setTimeout(() => commit(inp.value), 0);
      });
    }

    // Mode tags: click one to switch mode (RGB / HSB / Lab / HEX).
    function setActiveMode(m) {
      if (m !== mode && window.Sfx) Sfx.play('tab');
      mode = m;
      activeChannel = 0;
      // Re-derive HSV/Lab caches from current so the new mode's sliders reflect
      // the latest color (caches may be stale from a previous mode's direct edits).
      refreshCaches();
      modeTags.forEach(t => t.classList.toggle('is-active', t.dataset.mode === m));
      drawPalette();
      updatePaletteCursor();
      renderCompSliders();
    }
    modeTags.forEach(t => t.addEventListener('click', () => setActiveMode(t.dataset.mode)));

    // HEX input: parse #RRGGBB / #RRGGBBAA; echo current as hex when not focused.
    function syncHexInput() {
      if (hexInput === document.activeElement) return;
      hexInput.value = colorToHex(current);
    }
    hexInput.addEventListener('input', () => {
      const c = parseColor(hexInput.value.trim());
      current.r = c.r; current.g = c.g; current.b = c.b;
      if (type === 'rgba' && c.a !== undefined) current.a = c.a;
      refreshHueFromCurrent();
      updateAllUI(true);
      if (opts.onChange) opts.onChange(formatOutput(current, type));
    });

    function setFromPalette(x, y, rect) {
      const w = rect.width;
      const h = rect.height;
      const axes = paletteAxes();
      const xCh = axes.x, yCh = axes.y;
      // X: left=min→right=max; Y: top=max→bottom=min.
      const xVal = xCh.min + Math.max(0, Math.min(1, x / w)) * (xCh.max - xCh.min);
      const yVal = yCh.max - Math.max(0, Math.min(1, y / h)) * (yCh.max - yCh.min);
      // Compute the resulting RGB directly (active channel keeps current value).
      const c = axes.at(xVal, yVal);
      const nr = Math.round(c.r), ng = Math.round(c.g), nb = Math.round(c.b);
      // Tick when the HEX value actually changes — a held-still drag keeps the
      // same hex and stays silent, but any visible color change plays. This is
      // more reliable than a per-channel RGB threshold (which could miss a
      // combined 1+1+1 shift or fire on a sub-hex rounding wobble). The Sfx
      // internal throttle (30ms) is the backstop against rapid moves.
      const before = colorToHex(current);
      const next = { r: nr, g: ng, b: nb, a: current.a };
      if (colorToHex(next) !== before && window.Sfx) Sfx.play('tick');
      current.r = nr; current.g = ng; current.b = nb;
      refreshCaches();
      // The palette gradient depends only on the ACTIVE channel's value, which a
      // drag doesn't change — so skip the expensive drawPalette() re-render here
      // (it's a full 120×120 ImageData write). Position the cursor at the ACTUAL
      // pointer (x,y), not re-derived from current — re-deriving jumps/clamps in
      // out-of-gamut regions (esp. Lab), causing cursor jitter + "dead" zones.
      paletteCursor.style.left = Math.max(0, Math.min(w, x)) + 'px';
      paletteCursor.style.top = Math.max(0, Math.min(h, y)) + 'px';
      // Coalesce slider/hex/trigger updates into one frame so a fast drag (many
      // mousemove events per frame) doesn't thrash layout with synchronous DOM
      // writes on every event.
      if (paletteRaf) cancelAnimationFrame(paletteRaf);
      paletteRaf = requestAnimationFrame(() => {
        paletteRaf = null;
        renderCompSliders();
        syncHexInput();
        triggerEl.style.background = type === 'rgba'
          ? `rgba(${current.r},${current.g},${current.b},${current.a/255})`
          : `rgb(${current.r},${current.g},${current.b})`;
        if (opts.onChange) opts.onChange(formatOutput(current, type));
      });
    }

    // Initial draw
    drawPalette();
    updatePaletteCursor();
    renderCompSliders();
    syncHexInput();
    // Focus the popover itself (not an input) so 1/2/3 switch modes directly,
    // and the trigger loses focus (no lingering highlight). Positioning happens
    // once in controller.install() below, after all content has rendered.
    popover.focus();

    // Palette events
    paletteCanvas.addEventListener('mousedown', (e) => {
      draggingPalette = true;
      const rect = paletteCanvas.getBoundingClientRect();
      setFromPalette(e.clientX - rect.left, e.clientY - rect.top, rect);
    });

    // Global mouse move/up. Stored so the popover controller's extraCleanup can
    // remove them on close (otherwise every open leaks two document-level
    // listeners + their closure).
    const onMove = (e) => {
      if (draggingPalette) {
        const rect = paletteCanvas.getBoundingClientRect();
        setFromPalette(
          Math.max(0, Math.min(rect.width, e.clientX - rect.left)),
          Math.max(0, Math.min(rect.height, e.clientY - rect.top)),
          rect
        );
      }
    };
    const onUp = () => {
      draggingPalette = false;
    };
    document.addEventListener('mousemove', onMove);
    document.addEventListener('mouseup', onUp);

    // Preset swatches
    popover.querySelectorAll('.cp-preset-swatch').forEach(sw => {
      sw.addEventListener('click', () => {
        if (window.Sfx) Sfx.play('group-click');
        const c = parseColor(sw.dataset.hex);
        current.r = c.r; current.g = c.g; current.b = c.b;
        if (type === 'rgb') current.a = 255;
        refreshHueFromCurrent();
        updateAllUI();
      });
    });
    // Right-click a USER swatch to remove it from the saved set.
    popover.querySelectorAll('.cp-preset-swatch--user').forEach(sw => {
      sw.addEventListener('contextmenu', e => {
        e.preventDefault();
        if (window.Sfx) Sfx.play('dropdown-select');
        const hex = sw.dataset.hex;
        saveUserColors(getUserColors().filter(c => c !== hex));
        sw.remove();
      });
    });
    // "+" button: save the current color as a user preset.
    const addBtn = popover.querySelector('.cp-add-color');
    if (addBtn) addBtn.addEventListener('click', () => {
      if (window.Sfx) Sfx.play('group-click');
      const hex = colorToHex(current);
      // Skip if the color already exists — in the built-in PRESETS OR the user
      // set — so duplicates can't accumulate.
      if (PRESETS.map(h => h.toLowerCase()).includes(hex.toLowerCase()) || getUserColors().map(h => h.toLowerCase()).includes(hex.toLowerCase())) return;
      const arr = getUserColors();
      arr.push(hex);
      saveUserColors(arr);
      // Re-render the swatches region (cheap: rebuild innerHTML + rebind).
      renderPresets();
    });
    function renderPresets() {
      const box = popover.querySelector('.cp-presets');
      if (!box) return;
      box.innerHTML =
        PRESETS.map(hex => `<span class="cp-preset-swatch" style="background:${hex}" data-hex="${hex}"></span>`).join('') +
        getUserColors().map(hex => `<span class="cp-preset-swatch cp-preset-swatch--user" style="background:${hex}" data-hex="${hex}" title="${T_DEL()}"></span>`).join('') +
        `<button type="button" class="cp-add-color" title="${T_ADD()}"></button>`;
      // Rebind click + contextmenu on the fresh nodes.
      box.querySelectorAll('.cp-preset-swatch').forEach(sw => {
        sw.addEventListener('click', () => {
          if (window.Sfx) Sfx.play('group-click');
          const c = parseColor(sw.dataset.hex);
          current.r = c.r; current.g = c.g; current.b = c.b;
          if (type === 'rgb') current.a = 255;
          refreshHueFromCurrent();
          updateAllUI();
        });
      });
      box.querySelectorAll('.cp-preset-swatch--user').forEach(sw => {
        sw.addEventListener('contextmenu', e => {
          e.preventDefault();
          if (window.Sfx) Sfx.play('dropdown-select');
          saveUserColors(getUserColors().filter(c => c !== sw.dataset.hex));
          sw.remove();
        });
      });
      const nb = box.querySelector('.cp-add-color');
      if (nb) nb.addEventListener('click', () => {
        if (window.Sfx) Sfx.play('group-click');
        const hex = colorToHex(current);
        if (PRESETS.map(h => h.toLowerCase()).includes(hex.toLowerCase()) || getUserColors().map(h => h.toLowerCase()).includes(hex.toLowerCase())) return;
        const a = getUserColors();
        a.push(hex); saveUserColors(a); renderPresets();
      });
    }

    // Text input
    let lastValid = formatOutput(current, type);
    // Shared helper: is `value` an incomplete token that parseColor would misread as black?
    function isIncompleteBlack(value) {
      const raw = (value || '').trim();
      if (!raw) return false;
      const parsed = parseColor(raw);
      if (!(parsed.r === 0 && parsed.g === 0 && parsed.b === 0)) return false;
      const isBlackLiteral = /^(0,0,0(,0)?|#0{3,8}|black|rgba?\(\s*0\s*,\s*0\s*,\s*0\b|hsla?\(\s*[\d.]+\s*,\s*[\d.]+%\s*,\s*0%\b)/i.test(raw);
      return !isBlackLiteral;
    }
    function applyValue(value, silent) {
      const parsed = parseColor(value);
      current.r = parsed.r; current.g = parsed.g; current.b = parsed.b;
      if (type === 'rgb') current.a = 255; else current.a = parsed.a;
      refreshHueFromCurrent();
      lastValid = formatOutput(current, type);
      updateAllUI(silent);
    }
    // External input forwarding (INI row's color box pushes typed values in).
    // activeForward is set BEFORE install() so forwardInput() works from the
    // moment the popover opens; the controller nulls it on close.
    activeForward = function (value) {
      if (isIncompleteBlack(value)) return; // incomplete typing — leave picker alone
      applyValue(value, true);
    };
    // Tauri window move/resize re-anchor. Declared up front so extraCleanup can
    // capture the variable (it's assigned async by the promise below). The
    // controller's own window-resize listener is the webview-level fallback.
    let unlistenWin = null;
    const controller = createPopoverController({
      triggerEl,
      popover,
      nested,
      parentPopover: opts.parentPopover || null,
      onClose: opts.onClose,
      // 1/2/3 switch entry mode (HSB / RGB / Lab — the tag order). Only when no
      // text input is focused, so typing digits in the hex/number boxes works.
      // Returns true for ANY digit key (even while typing) so the core's default
      // branch (which stopPropagation's) never swallows a typed digit before it
      // reaches the input — matching the old onKeydown where digits fell through
      // untouched. The switch only fires when not typing.
      keydownExtras: (e) => {
        if (e.key === '1' || e.key === '2' || e.key === '3') {
          const ae = document.activeElement;
          const typing = ae && (ae.tagName === 'INPUT' || ae.tagName === 'TEXTAREA');
          if (!typing) {
            e.preventDefault();
            e.stopPropagation();
            const modes = ['hsv', 'rgb', 'lab'];
            setActiveMode(modes[parseInt(e.key, 10) - 1]);
          }
          return true;
        }
        return false;
      },
      reposition: () => basicReposition(triggerEl, popover),
      // Normal-only teardown: the palette-drag document listeners + the rAF
      // coalescer + the Tauri window listeners. The controller has already
      // removed the popover + its own core listeners by the time this runs.
      extraCleanup: () => {
        if (onMove) { document.removeEventListener('mousemove', onMove); }
        if (onUp) { document.removeEventListener('mouseup', onUp); }
        if (paletteRaf) { cancelAnimationFrame(paletteRaf); paletteRaf = null; }
        if (unlistenWin) { try { unlistenWin(); } catch (_) {} unlistenWin = null; }
      },
    });

    // Re-anchor the popover when the OS window moves/resizes — keep it glued to
    // its trigger instead of drifting away (or closing, which interrupted edits).
    try {
      const T = window.__TAURI__;
      if (T && T.window) {
        const win = T.window.getCurrentWindow();
        let done = 0;
        const finish = () => { if (done++) return; controller.repositionNow(); };
        Promise.all([win.onMoved(finish), win.onResized(finish)]).then(fns => {
          unlistenWin = () => { fns.forEach(f => { try { f(); } catch (_) {} }); };
        });
      }
    } catch (_) { /* Tauri unavailable — ignore */ }

    controller.install();
    // Track the nested picker so the host popover's keydown can defer to it
    // (cleared by the controller's close via ctx.nested).
    if (nested) _nestedPopover = popover;
    return controller;
  }

  // Currently-open popover, keyed by its trigger element. forwardInput lets an
  // external input box (e.g. the INI row's color value box) push a value into the
  // open picker without re-firing onChange (avoids an echo loop back into that box).
  let activeTrigger = null;
  let activeForward = null;
  let _activeClose = null; // bound close fn of the currently-open popover
  // The secondary picker layered over a still-open variable-mode popover
  // (see attach's nested mode). The host popover's keydown defers while it
  // is open; cleared by the nested controller's close().
  let _nestedPopover = null;
  // "kind:name" of the var the nested picker is editing — a stable identity
  // across list re-renders (see onSwatchClick's toggle check).
  let _nestedVarKey = null;

  // Basic one-shot positioning shared by the normal + adjust pickers: anchor the
  // popover to the LEFT of the trigger, top-aligned, clamping only the bottom edge
  // so it never overflows. The variable picker does NOT use this — it needs a
  // disconnected-trigger guard + left-edge flip (its trigger can be rebuilt by the
  // host mid-open), so it keeps its own guarded reposition closure.
  function basicReposition(triggerEl, popover) {
    if (!popover.parentNode) return;
    const r = triggerEl.getBoundingClientRect();
    // Health guard (same pattern as variableReposition): a trigger that is
    // detached or mid-rebuild reports a zero rect, and an unguarded anchor
    // flings the popover off-screen (left = -pw). The popover then opens
    // INVISIBLY — every later click on the trigger reads as "toggle the open
    // picker closed", so the picker looks permanently dead. Cache the last
    // good position while the trigger is unhealthy.
    const healthy = r && (r.width > 1 || r.height > 1);
    if (!healthy) {
      const last = basicReposition._last;
      if (last) { popover.style.left = last.left + 'px'; popover.style.top = last.top + 'px'; }
      else { popover.style.left = Math.max(8, window.innerWidth - popover.offsetWidth - 20) + 'px'; popover.style.top = '20px'; }
      return;
    }
    const pw = popover.offsetWidth, ph = popover.offsetHeight;
    const left = r.left - pw - 6;
    let top = r.top;
    if (top + ph > window.innerHeight - 20) top = window.innerHeight - ph - 20;
    popover.style.left = left + 'px';
    popover.style.top = top + 'px';
    basicReposition._last = { left, top };
  }

  // Shared popover controller — the single source of truth for the mechanics that
  // every picker variant (variable / adjust / normal) needs: the close path, the
  // document-level capture keydown, the window-resize re-anchor, and the
  // outside-click mousedown. Previously each branch re-implemented all four (and
  // the variable copy drifted, causing the jitter + Enter/Esc bugs). Each branch
  // now builds its content + closures and hands them to this factory; the factory
  // owns the lifecycle. Called per-open from attach() AFTER the branch has defined
  // its closures — this ordering is deliberate, so the factory's close handler can
  // reference branch-supplied cleanup fns (extraCleanup) without any forward
  // declarations or temporal-dead-zone traps.
  //
  // ctx: { triggerEl, popover, onClose?, extraCleanup?, keydownExtras?, reposition }
  //   - reposition(): branch-supplied positioning fn (basicReposition or a guarded
  //     variant). Called on open + window resize.
  //   - extraCleanup(): optional, runs AFTER core teardown, BEFORE onClose. Normal
  //     uses it for palette-drag listener removal + raf cancel + Tauri unlisten.
  //   - keydownExtras(e): optional, called first in the keydown handler. Return
  //     truthy to short-circuit the core's default key handling (normal's 1/2/3
  //     mode-switch); return falsy to let the defaults run.
  // Returns api: { close(silent), repositionNow(), install() }.
  function createPopoverController(ctx) {
    const { triggerEl, popover } = ctx;
    let closed = false;
    let onKeydown = null;
    let onResize = null;
    let onOutside = null;
    let outsideTimer = null;

    function teardownListeners() {
      if (onKeydown) { document.removeEventListener('keydown', onKeydown, true); onKeydown = null; }
      if (onResize) { window.removeEventListener('resize', onResize); onResize = null; }
      if (outsideTimer) { clearTimeout(outsideTimer); outsideTimer = null; }
      if (onOutside) { document.removeEventListener('mousedown', onOutside); onOutside = null; }
    }

    const api = {
      close(silent) {
        if (closed) return;
        closed = true;
        if (ctx.nested) { _nestedPopover = null; _nestedVarKey = null; }
        if (!silent && window.Sfx) Sfx.play('dropdown-close');
        // Move focus to body BEFORE removing the popover so the browser doesn't
        // restore focus to the trigger.
        if (document.body) document.body.focus();
        popover.remove();
        // Drop the open-state highlight — every close path must clear it (the
        // popover's own Enter/Escape handlers bypass module-level closeAll()).
        // Clear BOTH the original trigger and its live replacement (a host
        // re-render can have swapped the node mid-open) so the ring never
        // sticks to a rebuilt swatch.
        triggerEl.classList.remove('cp-trigger--open');
        const liveT = ctx.liveTrigger ? ctx.liveTrigger() : null;
        if (liveT && liveT !== triggerEl) liveT.classList.remove('cp-trigger--open');
        activeTrigger = null;
        activeForward = null;
        _activeClose = null;
        teardownListeners();
        if (typeof ctx.extraCleanup === 'function') ctx.extraCleanup();
        if (typeof ctx.onClose === 'function') ctx.onClose();
      },
      repositionNow() {
        if (popover.parentNode) ctx.reposition();
      },
      install() {
        if (!popover.parentNode) document.body.appendChild(popover);
        onResize = () => api.repositionNow();
        onKeydown = (e) => {
          // An open dd-menu (secondary dropdown inside this popover) owns the
          // keys — don't intercept its arrows/Enter/Esc or stopPropagation its
          // navigation before the dropdown's own handler sees them.
          if (document.querySelector('.dd-menu')) return;
          // A nested picker is layered on top — its controller owns the keys.
          // The host defers entirely (Enter/Esc must reach the nested one).
          if (!ctx.nested && _nestedPopover && _nestedPopover.isConnected) return;
          // Branch-specific keys first (e.g. normal's 1/2/3 mode-switch). A truthy
          // return means "handled" — skip the core defaults.
          if (typeof ctx.keydownExtras === 'function' && ctx.keydownExtras(e)) return;
          // Ctrl+E (toggle-mode) closes and passes through so the mode can switch.
          // Other Ctrl combos (Ctrl+S save, Ctrl+A/C/V in an input) pass through
          // WITHOUT closing — valid within the picker.
          if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === 'e') {
            api.close(false);
            return;
          }
          if (e.ctrlKey || e.metaKey) return;
          // Enter / Escape: if a text input inside the popover is focused, let the
          // event pass through to it (target phase) so the input's OWN keydown
          // handler runs first — different inputs give Enter/Escape different
          // meanings (rename commits, add-row adds a var, the hex box syncs via
          // InputConfirm). The input decides; we only close the popover when no
          // input is focused (second Enter/Escape). We do NOT preventDefault or
          // stopPropagation for the input-focused case, so the input's handler
          // (and InputConfirm) still receives the event. Typing into inputs works
          // regardless (stopPropagation controls propagation, not the default).
          if (e.key === 'Enter' || e.key === 'Escape') {
            const ae = document.activeElement;
            if (ae && ae.tagName === 'INPUT' && popover.contains(ae)) {
              return;
            }
            e.preventDefault();
            e.stopPropagation();
            api.close(false);
          } else {
            e.stopPropagation();
          }
        };
        document.addEventListener('keydown', onKeydown, true);
        window.addEventListener('resize', onResize);

        // Outside-click close (silent only for a cross-system dropdown switch —
        // another .cp-trigger swatch is a normal audible close+open within this
        // picker). setTimeout(0) so the mousedown that OPENED the popover doesn't
        // immediately close it. Stored on onOutside so close() can remove it when
        // the popover is closed by closeAll() rather than by the click itself.
        //
        // Another color swatch is deliberately NOT closed here: mousedown fires
        // before that swatch's click → its attach() sees the still-open popover
        // and does the close+open in one step. Closing here would eat the switch
        // (the click lands on a popover that's already gone, needing a second
        // click to open the target). Match every known swatch selector (a swatch
        // only gets .cp-trigger once it's been attach()ed once, so the explicit
        // list also covers a swatch's first-ever open).
        const SWATCH_SEL = '.cp-trigger, .cvm__swatch, .color-swatch, .tint-color-swatch';
        outsideTimer = setTimeout(() => {
          onOutside = function (e) {
            if (popover.contains(e.target) || e.target === triggerEl) return;
            // A dd-menu opened from inside this popover is a secondary menu —
            // its items live in body, so without this check they'd read as an
            // outside click and close this popover out from under the menu.
            if (e.target.closest && e.target.closest('.dd-menu')) return;
            // ANY swatch click must survive to the swatch's own click handler,
            // which owns the open/toggle/swap decision — checked BEFORE the
            // nested host-popover branch below. A var swatch lives INSIDE the
            // host popover, so that branch would close the nested picker on
            // MOUSEDOWN (whenever the anchor node was rebuilt by a refresh and
            // no longer matches triggerEl), and the following click would then
            // re-attach — reading as "reopen" instead of toggle-close.
            if (e.target.closest && e.target.closest(SWATCH_SEL)) return;
            if (ctx.nested) {
              // Secondary picker: clicking back on its HOST popover hands
              // control back — close (only the nested one) and let the host
              // popover receive the click. Audible: this is a plain handback —
              // swatch clicks were already excluded above, so no open sound
              // follows and a silent close would read as "no sound at all".
              if (ctx.parentPopover && ctx.parentPopover.contains(e.target)) { api.close(false); return; }
            } else if (e.target.closest && e.target.closest('.cp-popover')) {
              // Host (or plain picker): a nested picker layered on top is not
              // an outside click — clicks inside it belong to the nested one.
              return;
            }
            api.close(targetsAnotherDropdown(e.target, triggerEl));
          };
          document.addEventListener('mousedown', onOutside);
        }, 0);

        // Stamp the open-state ring on the LIVE trigger — the host may have
        // replaced the node between attach() and here (deferred var pick).
        const liveT = ctx.liveTrigger ? ctx.liveTrigger() : null;
        activeTrigger = (liveT && liveT.isConnected) ? liveT : triggerEl;
        activeTrigger.classList.add('cp-trigger');   // rebuilt node lacks the base class
        triggerEl.classList.add('cp-trigger--open');
        activeTrigger.classList.add('cp-trigger--open');
        _activeClose = api.close;
        api.repositionNow();
        popover.focus();
      },
    };
    return api;
  }

  // Does a mousedown target land on a DIFFERENT dropdown SYSTEM's trigger/menu
  // (a dd-trigger, an open dd-menu, or the toolbar lang/vol switches)? Used by
  // the popover controller's outside-click handler: mousedown fires BEFORE the
  // other element's click opens its popover, so a naive audible close here would
  // play dropdown-close AND then the other popover's dropdown-open — a double
  // sound on a cross-system switch. When the target IS another system's trigger
  // we close SILENTLY (the upcoming open sound covers the switch).
  // NOTE: another .cp-trigger (a different color swatch in the same picker) is
  // deliberately NOT matched here — moving between swatches of the SAME picker
  // is a normal close+open within one system, so it plays both sounds.
  function targetsAnotherDropdown(target, ownTrigger) {
    if (!target || !target.closest) return false;
    if (target === ownTrigger || ownTrigger.contains(target)) return false;
    return !!(target.closest('.dd-trigger, .dd-menu, #lang-switch, #vol-switch'));
  }

  function forwardInput(trigger, value) {
    if (trigger && trigger === activeTrigger && typeof activeForward === 'function') {
      activeForward(value);
    }
  }

  // Register this system's closer with the global dropdown coordinator so that
  // opening a dd-menu / toolbar popover silently closes an open cp-popover (and
  // vice versa). closeAll(silent) forwards to the bound controller api.close.
  if (typeof window.registerDropdownCloser === 'function') {
    window.registerDropdownCloser((opts) => closeAll(!!(opts && opts.silent)));
  }
  // Close any open popover (called by the dropdown coordinator, editor var-mode
  // toggles, and attach()'s "already-open" reopen path).
  // `silent` (true) skips the dropdown-close sound — used when closing BECAUSE
  // another dropdown is opening (mutual exclusion), matching the lang/vol
  // closeToolbarPopovers({silent:true}) pattern: a switch shouldn't play the
  // current popover's close sound, only the new one's open sound.
  function closeAll(silent) {
    // Clear the open-state highlight BEFORE the bound close nulls activeTrigger.
    if (activeTrigger) activeTrigger.classList.remove('cp-trigger--open');
    if (typeof _activeClose === 'function') _activeClose(silent);
  }
  // Belt-and-suspenders cleanup: remove EVERY .cp-popover from the DOM and reset
  // the module open-state, regardless of _activeClose. Used when toggling into a
  // different picker mode (right-click var toggle, hue↔solid switch) where the
  // reopen must start from a guaranteed-clean slate — if a prior toggle left a
  // "zombie" popover (e.g. its close path didn't fully run, or a leaked listener
  // re-pointed _activeClose), closeAll() alone could miss it. This is idempotent
  // and never throws, so it's safe to call before every mode-switch reopen.
  function closeAllForce(silent) {
    try { closeAll(silent); } catch (_) {}
    // Sweep any popover that survived the bound close (zombie / orphaned).
    document.querySelectorAll('.cp-popover').forEach(p => { try { p.remove(); } catch (_) {} });
    document.querySelectorAll('.cp-trigger--open').forEach(t => t.classList.remove('cp-trigger--open'));
    activeTrigger = null;
    activeForward = null;
    _activeClose = null;
  }

  window.ColorPicker = { attach, forwardInput, parseColor, formatOutput, closeAll, closeAllForce, setUserColors };
})();