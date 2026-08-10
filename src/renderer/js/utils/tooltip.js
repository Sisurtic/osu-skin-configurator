// Global custom tooltip — replaces every native browser `title` tooltip with a
// styled, dark-theme-matched floating label.
//
// APPROACH: migrate-and-delegate. The native `title` attribute is the source
// of truth that all existing code writes (static HTML, JS templates, the
// truncation pattern `.title = scrollWidth > clientWidth ? x : ''`, and
// i18n.applyStatic which writes el.title). Rather than rewrite 60+ sites, we
// MOVE each element's `title` into a `data-tt` attribute and blank the native
// one — so the native tooltip can NEVER appear (the attribute it depends on is
// gone), while we read `data-tt` to render our own popover.
//
// This runs:
//   - once on enable() over the whole document,
//   - continuously via a MutationObserver for elements added later (dynamic
//     table rows, re-renders),
//   - and synchronously from i18n.applyStatic() (migrateAll) so a locale
//     switch rewrites titles and they migrate in the same tick.
//
// Because we never write `title` back, there's no remove/restore race that
// could let the native tooltip slip through.

(function () {
  const DATA = 'data-tt';     // where the tooltip text lives after migration
  const SHOW_DELAY = 400;     // ms before the tooltip appears (mirrors native)
  const HIDE_GRACE = 60;      // ms grace before hiding (survives a flicker)
  const GAP = 6;              // px between the anchor and the tooltip
  const VERT_MARGIN = 8;      // px min clearance from the viewport edge

  let el = null;              // the singleton <div.tooltip>
  let showTimer = null;
  let hideTimer = null;
  let currentAnchor = null;   // element the tooltip is currently anchored to
  let onScrollClose = null;
  let enabled = false;

  // Lazily create the single tooltip element (reused for every show).
  function ensureEl() {
    if (el) return el;
    el = document.createElement('div');
    el.className = 'tooltip';
    el.setAttribute('role', 'tooltip');
    el.style.display = 'none';
    document.body.appendChild(el);
    return el;
  }

  function clearShow() { if (showTimer) { clearTimeout(showTimer); showTimer = null; } }
  function clearHide() { if (hideTimer) { clearTimeout(hideTimer); hideTimer = null; } }

  // Move one element's native title into data-tt (idempotent; skips elements
  // with no title). The empty-string truncation case ('') is preserved as an
  // empty data-tt so "no tooltip" stays "no tooltip".
  function migrate(node) {
    if (!node || node.nodeType !== 1) return;
    if (!node.hasAttribute('title')) return;
    node.setAttribute(DATA, node.getAttribute('title') || '');
    node.removeAttribute('title');
  }

  // Migrate every [title] under root (default: whole document). Called on
  // enable() and after i18n.applyStatic() so freshly-written titles move in
  // the same tick.
  function migrateAll(root) {
    const nodes = (root || document).querySelectorAll('[title]');
    for (const n of nodes) migrate(n);
  }

  // The effective tooltip text for a node, from the migrated attribute.
  function readText(node) {
    if (!node || !node.getAttribute) return '';
    return node.getAttribute(DATA) || '';
  }

  // Position the tooltip below the anchor (centered), flipping above when
  // there's no room below, and clamping horizontally into the viewport.
  // Borrowed from dropdown.js's anchor+flip math (position:fixed → viewport
  // coordinates, no scroll offsets needed).
  function position(anchor) {
    const r = anchor.getBoundingClientRect();
    const tip = ensureEl();
    const ph = tip.offsetHeight;
    const pw = tip.offsetWidth;
    const belowRoom = window.innerHeight - r.bottom;
    const above = belowRoom < ph + GAP + VERT_MARGIN && r.top > ph + GAP + VERT_MARGIN;
    const top = above ? Math.max(VERT_MARGIN, r.top - ph - GAP) : r.bottom + GAP;
    // Center on the anchor, clamped so the tooltip never leaves the viewport.
    let left = r.left + (r.width - pw) / 2;
    left = Math.max(VERT_MARGIN, Math.min(left, window.innerWidth - pw - VERT_MARGIN));
    tip.style.top = `${Math.round(top)}px`;
    tip.style.left = `${Math.round(left)}px`;
  }

  function show(anchor, text) {
    const tip = ensureEl();
    tip.textContent = text;
    tip.style.display = 'block';
    // Force a reflow so the transition runs from the hidden state; without it
    // the browser batches the display+class change and skips the fade-in.
    void tip.offsetWidth;
    position(anchor);
    tip.classList.add('is-visible');
    currentAnchor = anchor;
    // Close if any ancestor scrolls (position:fixed would otherwise stay pinned
    // while the anchor scrolls away). capture: catch the scroll wherever it
    // fires, regardless of bubbling. Same pattern as dropdown.js.
    if (onScrollClose) window.removeEventListener('scroll', onScrollClose, true);
    onScrollClose = () => hide();
    window.addEventListener('scroll', onScrollClose, true);
  }

  function hide() {
    clearShow();
    clearHide();
    if (onScrollClose) {
      window.removeEventListener('scroll', onScrollClose, true);
      onScrollClose = null;
    }
    if (el) {
      el.classList.remove('is-visible');
      el.style.display = 'none';
    }
    currentAnchor = null;
  }

  // A node is "disabled" (inert, no tooltip) if it carries a native disabled
  // property, an `is-disabled` / `--disabled` BEM class, or sits inside an
  // ancestor container that makes its whole subtree inert. CSS
  // pointer-events:none already suppresses hover for element-level disabled;
  // this guard covers the ancestor-state cases and is the robust SoT.
  function isDisabled(n) {
    if (!n || n.nodeType !== 1) return false;
    if (n.disabled === true) return true;                          // native button/input/select/textarea
    if (n.classList.contains('is-disabled')) return true;          // .toggle.is-disabled
    const cls = n.className;
    if (typeof cls === 'string' && cls.includes('--disabled')) return true;  // *--disabled BEM
    return !!n.closest('.tabs--disabled, .tabs--empty, .editor--locked, .stage:not(.stage--active)');
  }

  // Resolve the tooltip anchor for an event target: the nearest ancestor
  // (including itself) carrying a non-empty data-tt, SKIPPING any node that is
  // in a disabled state (no tooltip on inert controls). null if none.
  function anchorFor(target) {
    if (!target || !target.closest) return null;
    for (let n = target; n && n.nodeType === 1; n = n.parentElement) {
      if (isDisabled(n)) return null;
      const t = readText(n);
      if (t) return n;
    }
    return null;
  }

  // Enter handler (mouseover/focusin — both bubble, so document delegation
  // sees every descendant). Schedule the show after SHOW_DELAY.
  function onEnter(e) {
    const node = e.target;
    if (!node || node.nodeType !== 1) return;
    const anchor = anchorFor(node);
    if (!anchor) return;             // no tooltip on this element or ancestors
    const text = readText(anchor);
    if (currentAnchor === anchor) { clearHide(); return; }  // already on it
    if (currentAnchor && currentAnchor !== anchor) hide();  // switched anchors
    clearHide();
    clearShow();
    showTimer = setTimeout(() => show(anchor, text), SHOW_DELAY);
  }

  function onLeave(e) {
    const node = e.target;
    const rt = e.relatedTarget;
    // If the pointer moved to a descendant of the SAME anchor, the tooltip
    // stays (mouseout fired only because we crossed a child boundary).
    const stillInside = rt && node.contains(rt) &&
      anchorFor(rt) === anchorFor(node);
    if (stillInside) return;
    if (node === currentAnchor && currentAnchor) {
      clearHide();
      hideTimer = setTimeout(hide, HIDE_GRACE);
      return;
    }
    if (node !== currentAnchor) {
      clearShow();   // cancel a pending show (pointer left before the delay)
      return;
    }
  }

  // Re-position a visible tooltip if its anchor moves (e.g. layout shift on
  // resize). Cheap no-op when nothing is showing.
  function onResize() {
    if (currentAnchor && el && el.style.display !== 'none') position(currentAnchor);
  }

  // Observe the document for nodes added later (dynamic table rows, re-renders)
  // and for `title` set at runtime (e.g. `.title = x`, the truncation pattern,
  // mode-switch button). Migrate both so the native tooltip never appears.
  let observer = null;
  function startObserver() {
    if (observer) return;
    observer = new MutationObserver(muts => {
      for (const m of muts) {
        if (m.type === 'attributes') {
          // A title was (re)set on an existing element — migrate it.
          if (m.attributeName === 'title') migrate(m.target);
        } else if (m.type === 'childList') {
          for (const n of m.addedNodes) {
            if (n.nodeType !== 1) continue;
            migrate(n);
            if (n.querySelectorAll) migrateAll(n);
          }
          // If the current tooltip's anchor (or an ancestor of it) was removed
          // — a view switch / re-render — hide the tooltip immediately rather
          // than leave it dangling over stale content.
          if (currentAnchor && !document.body.contains(currentAnchor)) hide();
        }
      }
    });
    observer.observe(document.body, {
      childList: true, subtree: true,
      attributes: true, attributeFilter: ['title'],
    });
  }

  window.Tooltip = {
    // Activate global delegation. Call once during app init; covers all
    // current and future DOM. Safe to call again (idempotent).
    enable() {
      if (enabled) return;
      enabled = true;
      ensureEl();
      migrateAll(document);
      startObserver();
      // mouseover/mouseout bubble (unlike mouseenter/mouseleave), so a single
      // document-level listener catches every descendant hover. focusin/out
      // bubble too. No capture needed.
      document.addEventListener('mouseover', onEnter);
      document.addEventListener('mouseout', onLeave);
      document.addEventListener('focusin', onEnter);
      document.addEventListener('focusout', onLeave);
      window.addEventListener('resize', onResize);
    },
    // Re-migrate any [title] that appeared since enable() — call after writing
    // titles in bulk (e.g. i18n.applyStatic, a full re-render).
    migrateAll,
    // Hide any visible tooltip (e.g. before a heavy re-render). Optional.
    hide,
    // Immediately show (or refresh) the tooltip for `anchor` with its current
    // data-tt text — bypassing the SHOW_DELAY. Used after a click mutates the
    // anchor's tooltip text (e.g. the tile-direction toggle): the pointer hasn't
    // moved, so no hover event will re-fire; this re-shows the new content at
    // once instead of leaving the tooltip hidden until the user re-hovers.
    showFor(anchor) {
      if (!anchor) return;
      const text = readText(anchor);
      if (!text) { hide(); return; }
      clearShow();
      clearHide();
      show(anchor, text);
    },
  };
})();
