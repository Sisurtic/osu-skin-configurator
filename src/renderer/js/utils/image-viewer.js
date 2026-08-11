// ImageViewer — a pan/zoom canvas viewer for the layer composite preview.
//
// Mounted into a container (e.g. #layer-preview) with a source canvas that
// already holds the composited pixels at its NATURAL resolution. The viewer
// never touches pixel data; it only places the canvas via CSS transform.
//
// Interactions:
//   • double-click    → cycle: custom → fit → actual(1:1) → fit → …
//   • wheel           → pan (default vertical; Ctrl = horizontal)
//   • Alt + wheel     → zoom around the cursor
//   • Shift + (any)   → 10× faster pan / zoom
//   • drag            → pan the view
//
// State survives across re-mount as long as the container element is the same
// (state is keyed on the container element via a WeakMap).
window.ImageViewer = (function () {
  const states = new WeakMap();

  function getSt(container) {
    let st = states.get(container);
    if (!st) {
      st = { scale: null, ox: 0, oy: 0, mode: 'fit', dragging: null, canvas: null, bound: false };
      states.set(container, st);
    }
    return st;
  }

  function fitScale(canvas, container) {
    const cw = container.clientWidth, ch = container.clientHeight;
    if (!cw || !ch || !canvas.width || !canvas.height) return 1;
    return Math.min(cw / canvas.width, ch / canvas.height);
  }

  function badgeText(st) {
    if (st.mode === 'fit') return 'Fit';
    if (st.mode === 'actual') return '100%';
    return Math.round((st.scale || 1) * 100) + '%';
  }

  function apply(container, canvas, st) {
    const scale = st.scale != null ? st.scale : fitScale(canvas, container);
    const cw = container.clientWidth, ch = container.clientHeight;
    const dispW = canvas.width * scale, dispH = canvas.height * scale;
    canvas.style.position = 'absolute';
    canvas.style.left = (cw / 2 + st.ox - dispW / 2) + 'px';
    canvas.style.top = (ch / 2 + st.oy - dispH / 2) + 'px';
    canvas.style.width = canvas.width + 'px';
    canvas.style.height = canvas.height + 'px';
    canvas.style.transformOrigin = '0 0';
    canvas.style.transform = `scale(${scale})`;
    canvas.style.maxWidth = 'none';
    canvas.style.maxHeight = 'none';
    // Drop the box-shadow once the board is scaled well past natural size: the
    // shadow's blur radius is scaled by transform too, so a small board at a
    // large fit-scale would balloon into a giant GPU surface and smash the
    // compositor (black flicker). 4× keeps the shadow for normal boards while
    // killing it for tiny ones blown up to fill the pane.
    canvas.classList.toggle('iv-noshadow', scale > 4);
    if (st.badge) st.badge.textContent = badgeText(st);
  }

  // PS-style clamp: the canvas can be dragged anywhere as long as part of it
  // still overlaps the viewport.
  function clampPan(container, canvas, scale, st) {
    if (!canvas.width || !canvas.height) return;
    const cw = container.clientWidth, ch = container.clientHeight;
    const iw = canvas.width * scale, ih = canvas.height * scale;
    const maxX = Math.max(0, (cw + iw) / 2 - 1);
    const maxY = Math.max(0, (ch + ih) / 2 - 1);
    st.ox = Math.max(-maxX, Math.min(maxX, st.ox));
    st.oy = Math.max(-maxY, Math.min(maxY, st.oy));
  }

  function mount(container, sourceCanvas) {
    if (!container || !sourceCanvas) return;
    const st = getSt(container);
    // The current source canvas lives on `st` (NOT captured by any listener
    // closure) so swapping it on re-mount frees the previous canvas for GC.
    st.canvas = sourceCanvas;

    container.innerHTML = '';
    container.style.position = 'relative';
    container.style.overflow = 'hidden';
    container.appendChild(sourceCanvas);
    if (!st.badge) {
      const badge = document.createElement('div');
      badge.className = 'iv-badge';
      st.badge = badge;
    }
    container.appendChild(st.badge);

    if (st.mode === 'fit' || st.scale == null) st.scale = null;
    const doFit = () => {
      if (st.mode === 'fit' || st.scale == null) st.scale = fitScale(st.canvas, container);
      clampPan(container, st.canvas, st.scale, st);
      apply(container, st.canvas, st);
    };
    doFit();
    requestAnimationFrame(doFit);

    // Bind interaction listeners ONCE per container (idempotent via st.bound).
    // Re-mounting the same container (e.g. layer-editor rebuilds the preview on
    // every change) must NOT stack another set of window listeners + another
    // ResizeObserver — that accumulated closures holding the previous canvas,
    // pinning it in memory. All handlers read the live canvas from `st.canvas`
    // instead of a captured variable, so they stay valid across re-mounts.
    if (st.bound) return;
    st.bound = true;

    const onWheel = (e) => {
      const canvas = st.canvas;
      if (!canvas) return;
      e.preventDefault();
      const shift = e.shiftKey ? 10 : 1;
      if (e.altKey) {
        const rect = container.getBoundingClientRect();
        const px = e.clientX - rect.left - rect.width / 2;
        const py = e.clientY - rect.top - rect.height / 2;
        const oldScale = st.scale;
        const halfW = canvas.width * oldScale / 2;
        const halfH = canvas.height * oldScale / 2;
        const imgX = (px - st.ox + halfW) / oldScale;
        const imgY = (py - st.oy + halfH) / oldScale;
        const factor = Math.exp(-e.deltaY * 0.0015 * shift);
        const ns = Math.max(0.02, Math.min(64, oldScale * factor));
        const newHalfW = canvas.width * ns / 2;
        const newHalfH = canvas.height * ns / 2;
        st.ox = px + newHalfW - imgX * ns;
        st.oy = py + newHalfH - imgY * ns;
        st.scale = ns;
        st.mode = 'custom';
      } else {
        // Natural-direction pan: scroll DOWN → content moves up → see lower
        // content; scroll RIGHT (Ctrl+wheel) → content moves left → see right.
        // (Matches browsers / PS; the sign flip vs the raw delta is because the
        // apply() offset is canvas-position, not viewport-position.)
        const step = 40 * shift;
        if (e.ctrlKey || e.metaKey) st.ox -= (e.deltaY > 0 ? step : -step);
        else st.oy -= (e.deltaY > 0 ? step : -step);
        clampPan(container, canvas, st.scale, st);
      }
      apply(container, canvas, st);
    };
    container.addEventListener('wheel', onWheel, { passive: false });

    const onDblClick = () => {
      const canvas = st.canvas;
      if (!canvas) return;
      if (st.mode === 'fit') { st.mode = 'actual'; st.scale = 1; }
      else { st.mode = 'fit'; st.scale = fitScale(canvas, container); }
      st.ox = 0; st.oy = 0;
      clampPan(container, canvas, st.scale, st);
      apply(container, canvas, st);
    };
    container.addEventListener('dblclick', onDblClick);

    const onDown = (e) => {
      if (e.button !== 0) return;
      st.dragging = { x: e.clientX, y: e.clientY, ox: st.ox, oy: st.oy, moved: false };
      e.preventDefault();
    };
    const onMove = (e) => {
      const canvas = st.canvas;
      if (!st.dragging || !canvas) return;
      if (!st.dragging.moved) {
        if (Math.abs(e.clientX - st.dragging.x) < 3 && Math.abs(e.clientY - st.dragging.y) < 3) return;
        st.dragging.moved = true;
      }
      st.ox = st.dragging.ox + (e.clientX - st.dragging.x);
      st.oy = st.dragging.oy + (e.clientY - st.dragging.y);
      clampPan(container, canvas, st.scale, st);
      apply(container, canvas, st);
    };
    const onUp = () => {
      if (!st.dragging) return;
      if (st.dragging.moved) st.mode = 'custom';
      st.dragging = null;
    };
    container.addEventListener('mousedown', onDown);
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);

    // Re-center on resize (window drag, pane flex-grow, etc.). In fit mode the
    // scale is recomputed for the new pane size; in a custom/actual view the
    // held scale + ox/oy are kept — apply() re-anchors to the pane center, so
    // the board stays where it was RELATIVE to the center instead of drifting.
    const onResize = () => {
      const canvas = st.canvas;
      if (!canvas) return;
      if (st.mode === 'fit' || st.scale == null) st.scale = fitScale(canvas, container);
      clampPan(container, canvas, st.scale, st);
      apply(container, canvas, st);
    };
    if (typeof ResizeObserver !== 'undefined') {
      const ro = new ResizeObserver(onResize);
      ro.observe(container);
    } else {
      window.addEventListener('resize', onResize);
    }
  }

  function reset(container) {
    const st = states.get(container);
    if (st) { st.scale = null; st.ox = 0; st.oy = 0; st.mode = 'fit'; }
  }

  return { mount, reset };
})();
