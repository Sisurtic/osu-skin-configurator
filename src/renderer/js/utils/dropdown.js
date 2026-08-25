// dropdown.js — shared custom dropdown that visually replaces a native <select>.
//
// WHY: native <select> popups can't be styled (divider width, row spacing,
// popup direction are browser-controlled). This module overlays a custom
// button + popover on top of the select, while KEEPING the <select> as the
// hidden value source-of-truth — so all existing .value reads, programmatic
// `el.value = x; el.dispatchEvent(new Event('change'))` restores, and change
// handlers keep working unchanged.
//
// Usage:
//   Dropdown.enhance(selectEl)                // options read from the select's
//                                            // own <option>/<optgroup> each open
//   Dropdown.enhance(selectEl, { groups })   // explicit groups: [[v,label],...]
//                                            // entries (overrides the select's
//                                            // options; used by tint's MODE_GROUPS)
//
// Interaction: click trigger → popover (flips up if no room below); hover or
// arrow keys / mouse wheel move the highlight; Enter or click confirms; Esc,
// outside-click, or re-clicking the trigger closes. Confirming writes
// select.value + dispatches 'change'.

(function () {
  const OPEN_CLS = 'dd-trigger--open';

  // ── Global dropdown coordinator ──
  // Three independent popover systems coexist (this module's .dd-menu, the
  // color picker's .cp-popover, and app.js's toolbar lang/vol popovers). Only
  // one should be open at a time. Each system registers a closeFn here; when
  // ANY of them opens, it calls closeAllDropdowns({ silent: true }) first so
  // the previously-open one closes WITHOUT its dropdown-close sound (only the
  // new one's dropdown-open plays — matches lang/vol mutual exclusion). Real
  // close paths (Esc, outside-click, re-trigger) call with no opts → sound.
  const closerFns = [];
  window.closeAllDropdowns = function (opts) {
    for (const fn of closerFns) {
      try { fn(opts); } catch (_) { /* a registered closer threw — ignore */ }
    }
  };
  window.registerDropdownCloser = function (fn) { closerFns.push(fn); };

  function closeAll(opts = {}) {
    const hadMenu = !!document.querySelector('.dd-menu');
    document.querySelectorAll('.dd-menu').forEach(m => {
      if (typeof m._cleanup === 'function') m._cleanup();
      m.remove();
    });
    document.querySelectorAll('.' + OPEN_CLS).forEach(t => t.classList.remove(OPEN_CLS));
    // Play the close sound only for genuine close paths (Esc, outside-click,
    // re-clicking the trigger) — NOT when a commit() closes as the tail end of
    // a selection (the 'dropdown' select sound already covered that action),
    // and NOT when another dropdown is opening (silent switch).
    if (hadMenu && !opts.silent && window.Sfx) Sfx.play('dropdown-close');
  }
  // Register dd-menu's own closer so closeAllDropdowns covers this system too.
  registerDropdownCloser(closeAll);

  // Build the popover DOM from either explicit groups or the select's own options.
  // Returns a flat list of {value,label} plus divider separators, as HTML + a
  // parallel values array (so highlight navigation can skip dividers).
  function buildItems(selectEl, groups) {
    const sep = `<div class="dd-menu__sep"></div>`;
    if (groups) {
      // groups: array of arrays of [value, label]. Each top-level entry is a
      // group; separators go between groups.
      const html = groups.map(g => g.map(([v, label]) => `<div class="dd-menu__item" data-value="${escAttr(v)}">${escHtml(label)}</div>`).join('')).join(sep);
      return html;
    }
    // Read the select's <option>s (honoring <optgroup> as implicit dividers).
    // Options with an empty value are skipped — they're a placeholder kept in
    // the select for empty-state semantics but shouldn't appear in the list.
    const kids = [...selectEl.children];
    const parts = [];
    let firstGroup = true;
    const pushOpt = (o) => {
      if (!o.value) return; // skip placeholder option
      parts.push(`<div class="dd-menu__item" data-value="${escAttr(o.value)}">${escHtml(o.textContent)}</div>`);
    };
    for (const k of kids) {
      if (k.tagName === 'OPTGROUP') {
        if (!firstGroup) parts.push(sep);
        firstGroup = false;
        for (const o of k.children) pushOpt(o);
      } else if (k.tagName === 'OPTION') {
        pushOpt(k);
      }
    }
    return parts.join('');
  }

  function escHtml(s) { const d = document.createElement('div'); d.textContent = s == null ? '' : String(s); return d.innerHTML; }
  function escAttr(s) { return String(s == null ? '' : s).replace(/"/g, '&quot;'); }

  function syncTrigger(selectEl, trigger) {
    const v = selectEl.value;
    let label = v;
    if (selectEl._ddGroups) {
      for (const g of selectEl._ddGroups) {
        const hit = g.find(([vv]) => vv === v);
        if (hit) { label = hit[1]; break; }
      }
    } else {
      const opt = selectEl.querySelector(`option[value="${CSS.escape(v)}"]`);
      if (opt) label = opt.textContent;
    }
    const empty = !v;
    // Update the bare text node (trigger.firstChild). Empty state dims the text
    // via `color` (not opacity) so the border stays normal — matches how an
    // <input> placeholder is gray text, not a grayed-out control.
    if (trigger.firstChild && trigger.firstChild.nodeType === Node.TEXT_NODE) {
      trigger.firstChild.nodeValue = empty ? (selectEl._ddPlaceholder || '') : label;
    }
    trigger.style.color = empty ? 'var(--text-muted)' : '';
    trigger.dataset.value = v;
  }

  function open(selectEl, trigger) {
    // Close any open dropdown across ALL systems (another .dd-menu, a
    // cp-popover, a toolbar popover) silently — the open sound below is the
    // only one that should play on a switch. EXCEPT when this trigger lives
    // inside an open .cp-popover (the variable-mode picker hosts dd-enhanced
    // selects): the dd-menu is a secondary menu OF that popover, so only close
    // other dd-menus — closing cp-popovers here would kill its own host.
    if (trigger.closest('.cp-popover')) closeAll({ silent: true });
    else window.closeAllDropdowns({ silent: true });
    if (window.Sfx) Sfx.play('dropdown-open');
    trigger.classList.add(OPEN_CLS);
    const pop = document.createElement('div');
    pop.className = 'dd-menu';
    pop.innerHTML = buildItems(selectEl, selectEl._ddGroups);
    document.body.appendChild(pop);

    // The flat list of [value,label] options, in menu order. Dividers are
    // skipped because they aren't .dd-menu__item elements.
    function valueList() {
      return selectEl._ddGroups ? selectEl._ddGroups.flat() :
        [...selectEl.querySelectorAll('option')].map(o => [o.value, o.textContent]);
    }

    // Re-stamp which menu row is the current value, and park is-hover on it.
    // Called after a wheel change that doesn't rebuild the menu, so the open
    // list tracks the selection instead of freezing on the opened row.
    function refreshSelected() {
      const cur = selectEl.value;
      items().forEach(i => i.classList.toggle('is-selected', i.dataset.value === cur));
      const el = pop.querySelector(`.dd-menu__item[data-value="${CSS.escape(cur)}"]`);
      if (el) { setHighlight(el); el.scrollIntoView({ block: 'nearest' }); }
    }
    // Expose so the trigger's wheel handler can sync this menu when the value
    // changes while the pointer is over the trigger (not the popover).
    pop._refreshSelected = refreshSelected;

    // Wheel on the OPEN menu cycles the value (the menu is appended to body,
    // so the trigger's collapsed-wheel listener can't catch it). This runs for
    // every enhanced dropdown, regardless of wheelInline — once the menu is
    // open, scrolling should step the selection and the highlight follows.
    // Wraps around at the edges.
    pop.addEventListener('wheel', e => {
      e.preventDefault();
      const vals = valueList();
      if (!vals.length) return;
      const cur = vals.findIndex(([v]) => v === selectEl.value);
      const dir = e.deltaY > 0 ? 1 : -1;
      const n = ((cur + dir) % vals.length + vals.length) % vals.length;
      const v = vals[n][0];
      if (v !== selectEl.value) {
        selectEl.value = v;
        selectEl.dispatchEvent(new Event('change', { bubbles: true }));
        refreshSelected();
        if (window.Sfx) Sfx.play('tick');
      }
    }, { passive: false });

    const current = selectEl.value;
    [...pop.querySelectorAll('.dd-menu__item')].forEach(it => {
      if (it.dataset.value === current) it.classList.add('is-selected');
    });
    // Scroll the selected row into view on open (otherwise a long list opens
    // at the top and the current value — the thing the user most wants to see
    // — sits off-screen). 'nearest' avoids jumping when it's already visible.
    const selOnOpen = pop.querySelector('.dd-menu__item.is-selected');
    if (selOnOpen) selOnOpen.scrollIntoView({ block: 'nearest' });

    // Anchor left-aligned with the trigger, width-matched. Flips ABOVE the
    // trigger when there isn't room below (e.g. rows near the bottom of the
    // list), so the menu never falls off-screen.
    function reposition() {
      const r = trigger.getBoundingClientRect();
      const ph = pop.offsetHeight || 0;
      const roomBelow = window.innerHeight - r.bottom;
      const above = roomBelow < ph + 8 && r.top > ph + 8;
      // position:fixed → coordinates are viewport-relative, matching
      // getBoundingClientRect exactly (no scrollY/scrollX, no offset-parent).
      pop.style.top = above
        ? `${r.top - ph - 2}px`
        : `${r.bottom + 2}px`;
      pop.style.left = `${r.left}px`;
      pop.style.width = `${r.width}px`;
      pop.style.boxSizing = 'border-box';
    }
    reposition();
    window.addEventListener('resize', reposition);
    // Close the menu if any ancestor scrolls (e.g. the layer sub-list scroll
    // area): with position:fixed the pop would otherwise stay pinned while the
    // trigger scrolls away. capture so we catch the scroll on whichever ancestor
    // fires it, regardless of bubbling. Skip SYNTHETIC scroll events —
    // dispatched ticks (e.g. the cvm list's fade refresh) propagate through
    // window's capture listeners too, and would close a menu that's a secondary
    // dropdown of the thing being re-rendered.
    const onScrollClose = (e) => { if (e && !e.isTrusted) return; closeAll(); };
    window.addEventListener('scroll', onScrollClose, true);

    const items = () => [...pop.querySelectorAll('.dd-menu__item')];
    function setHighlight(el) { items().forEach(i => i.classList.toggle('is-hover', i === el)); }
    function highlightNext(dir) {
      const arr = items();
      if (!arr.length) return;
      const idx = arr.findIndex(i => i.classList.contains('is-hover'));
      const start = idx < 0 ? (dir > 0 ? -1 : arr.length) : idx;
      let n = start + dir;
      if (n < 0) n = arr.length - 1;
      if (n >= arr.length) n = 0;
      setHighlight(arr[n]);
      arr[n].scrollIntoView({ block: 'nearest' });
    }
    function commit(value) {
      if (value === selectEl.value) { closeAll({ silent: true }); return; }
      selectEl.value = value;
      selectEl.dispatchEvent(new Event('change', { bubbles: true }));
      // Selection-confirm sound for click + keyboard Enter (not wheel — that
      // plays its own 'tick' inline). Close is part of the selection, not a
      // standalone close, so it stays silent.
      if (window.Sfx) Sfx.play('dropdown-select');
      closeAll({ silent: true });
    }
    pop.addEventListener('mouseover', e => {
      const it = e.target.closest('.dd-menu__item');
      setHighlight(it || null);
    });
    pop.addEventListener('click', e => {
      const it = e.target.closest('.dd-menu__item');
      if (it) commit(it.dataset.value);
    });
    function onKey(e) {
      // Let global shortcuts (Ctrl+E mode toggle, Ctrl+S save, 1-4 tab switch)
      // pass through, but close the dropdown so it doesn't linger after the
      // context changes.
      if (e.ctrlKey || e.metaKey) { closeAll(); return; }
      if (['1','2','3','4'].includes(e.key)) { closeAll(); return; }
      if (e.key === 'ArrowDown') { e.preventDefault(); highlightNext(1); }
      else if (e.key === 'ArrowUp') { e.preventDefault(); highlightNext(-1); }
      else if (e.key === 'Enter') {
        e.preventDefault();
        const h = pop.querySelector('.dd-menu__item.is-hover') || pop.querySelector('.dd-menu__item.is-selected');
        if (h) commit(h.dataset.value);
      }
      else if (e.key === 'Escape') { e.preventDefault(); closeAll(); }
    }
    function onAway(e) {
      if (pop.contains(e.target) || e.target === trigger || trigger.contains(e.target)) return;
      // mousedown fires BEFORE the other element's click opens its popover. If
      // the target is another dropdown's trigger/menu (a switch to a cp-popover,
      // toolbar popover, or another dd-trigger), close SILENTLY so the switch
      // only plays the new popover's dropdown-open — not this one's close too.
      // A click on real empty space still closes WITH sound (a genuine dismiss).
      const switching = e.target && e.target.closest
        && e.target.closest('.cp-trigger, .cp-popover, #lang-switch, #vol-switch, .dd-trigger');
      closeAll({ silent: !!switching });
    }
    document.addEventListener('keydown', onKey);
    setTimeout(() => document.addEventListener('mousedown', onAway), 0);
    pop._cleanup = () => {
      document.removeEventListener('keydown', onKey);
      document.removeEventListener('mousedown', onAway);
      window.removeEventListener('resize', reposition);
      window.removeEventListener('scroll', onScrollClose, true);
      trigger.classList.remove(OPEN_CLS);
    };
  }

  window.Dropdown = {
    // Turn a native <select> into a custom dropdown. The select stays in the DOM
    // as the hidden value SOT; a <button> trigger is inserted after it.
    // opts.groups: [[ [value,label], ... ], ...] — explicit grouped options
    // (overrides reading the select's <option>s). opts.wheelInline: when true,
    // hovering the trigger (menu closed) and scrolling cycles the value in place
    // (mirrors native <select> wheel behavior), without opening the popover.
    enhance(selectEl, opts = {}) {
      if (!selectEl || selectEl._ddEnhanced) return;
      selectEl._ddEnhanced = true;
      if (opts.groups) selectEl._ddGroups = opts.groups;
      if (opts.placeholder) selectEl._ddPlaceholder = opts.placeholder;

      // Read the select's ORIGINAL inline style BEFORE we mutate it below —
      // otherwise getAttribute('style') returns the already-hidden values.
      const origStyle = selectEl.getAttribute('style') || '';

      // Hide the native select (display:none — fully removes it from layout;
      // it still holds the value and dispatches change). display:none is safe in
      // table cells and flex parents alike, unlike absolute + 0-size.
      selectEl.hidden = true;
      selectEl.style.display = 'none';

      const trigger = document.createElement('button');
      trigger.type = 'button';
      trigger.className = 'form-input dd-trigger' + (selectEl.className.includes('tint-mode') ? ' tint-mode' : '');
      // Carry over caller styling (flex, min-width, max-width) from the select.
      // Disabled selects get a default cursor (inert), not pointer.
      const cur = selectEl.disabled ? 'default' : 'pointer';
      trigger.style.cssText = origStyle + `;display:flex;align-items:center;justify-content:space-between;gap:6px;text-align:left;cursor:${cur}`;
      // Label text is a bare text node (not a span) so it renders like an
      // <input> value/placeholder instead of a nested element. The caret span
      // is pushed to the right via margin-left:auto (trigger is flex).
      trigger.textContent = '';
      trigger.appendChild(document.createTextNode(''));
      const caret = document.createElement('span');
      caret.className = 'dd-trigger__caret';
      caret.style.cssText = 'opacity:.6;margin-left:auto';
      caret.innerHTML = Icons.use('caret-down');
      trigger.appendChild(caret);
      // Copy data-* that callers may read off the select (e.g. data-idx, data-group-header).
      for (const a of selectEl.attributes) {
        if (a.name.startsWith('data-')) trigger.setAttribute(a.name, a.value);
      }
      if (selectEl.disabled) trigger.disabled = true;
      selectEl.parentNode.insertBefore(trigger, selectEl.nextSibling);

      syncTrigger(selectEl, trigger);
      // Keep the trigger label in sync whenever the select's value changes
      // (including programmatic `select.value = x; dispatchEvent('change')`).
      selectEl.addEventListener('change', () => syncTrigger(selectEl, trigger));

      trigger.addEventListener('click', e => {
        e.preventDefault();
        if (document.querySelector('.dd-menu')) closeAll();
        else open(selectEl, trigger);
      });

      if (opts.wheelInline) {
        selectEl._ddWheelInline = true;
      }
      // Wheel on the trigger cycles the selected option. Runs for EVERY
      // enhanced dropdown (not just wheelInline): when the menu is CLOSED this
      // is the only way to wheel-cycle; when OPEN, the menu's own wheel handler
      // covers the popover, and this covers the trigger itself (the popover is
      // appended to body, so pointer over the trigger won't reach it). After a
      // change, sync the open menu's highlight if one is showing.
      const onWheel = e => {
        if (selectEl.disabled) return;       // disabled dropdown: ignore wheel
        e.preventDefault();
        const vals = (selectEl._ddGroups ? selectEl._ddGroups.flat() :
          [...selectEl.querySelectorAll('option')].map(o => [o.value, o.textContent]));
        if (!vals.length) return;
        const cur = vals.findIndex(([v]) => v === selectEl.value);
        const dir = e.deltaY > 0 ? 1 : -1;
        // Wrap around at the edges.
        const n = ((cur + dir) % vals.length + vals.length) % vals.length;
        const v = vals[n][0];
        if (v !== selectEl.value) {
          selectEl.value = v;
          selectEl.dispatchEvent(new Event('change', { bubbles: true }));
          const menu = document.querySelector('.dd-menu');
          if (menu && typeof menu._refreshSelected === 'function') menu._refreshSelected();
          if (window.Sfx) Sfx.play('tick');
        }
      };
      trigger.addEventListener('wheel', onWheel, { passive: false });
    },
    closeAll,
  };
})();
