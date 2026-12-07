// Layer compositing editor — layer tab.
// Left: layer-stack operation list (each row = one composite output, drag-to-reorder/delete).
// Right: the selected stack's layer sub-list (per-layer blend/exact/flyout) + composite preview.
//
// An op (fileLayers[i]) = { destination, canvasMode:'bottom'|'max', layers:[{source,exact,
// blendMode,opacity,offsetX,offsetY, tintEnabled,color,mode,hueShift,satShift,lightShift}] },
// layers[0] = top (highest), layers[N-1] = bottom. Each layer may ALSO carry a per-layer tint
// (Stage-1: solid-color blend or hue-shift), applied to that layer's source BEFORE compositing.
// 9-grid alignment is a UI shortcut that writes offsetX/offsetY (no `align` field). canvasMode:
// 'bottom' = bottom layer's size; 'max' = max width & max height (each axis independently) so
// the widest and tallest layers both fit.
//
// Each layer row has TWO inline views: NORMAL (file/blend/exact/props) and TINT
// (file/color-swatch/mode/tint-toggle). Right-click a row toggles its view; the "toggle tint"
// button next to "add layer" toggles ALL rows. The tint color swatch opens the full tint picker
// (rgba for solid modes, PS adjust for hue-shift) — reused from tint-editor via TintPipeline.
//
// Selection/drag/delete/reorder is delegated to OpTable (`opSel`), same as tint/file-copy.
// Multi-select is for batch-DELETE ONLY — no cross-stack property sync (compositing is too
// per-stack-specific). Selection contract (init/render/getSelectedActions/selectAdded/...)
// mirrors TintEditor.
(function () {
  const { MODE_GROUPS, colorToCss, hueShiftPreviewCss, tintCanvas, buildTintedSource } = window.TintPipeline;
  let getLayers, setLayers, skinName, presetId, skinPath;
  let container;
  let opSel = null;          // outer OpTable: layer-stack operation list
  let layerSel = null;       // inner OpTable: the selected stack's layers[] (z-order)
  let lastAnchor = 0;
  let fileDialogOpen = false;
  let splitFraction = 0.5;
  let previewDebounce = null;
  let liveFrame = 0;
  // Per-stack row view state (UI-only, NOT persisted): ALL rows of the selected
  // stack share one view — NORMAL (file/blend/exact/props) or TINT
  // (file/swatch/mode/toggle) — so the table header and column widths stay
  // consistent. Toggled wholesale by the "Tint" button; reset on stack switch.
  let tintView = false;

  const IMG_EXTS = new Set(['.png', '.jpg', '.jpeg']);
  const thumbCache = OpTable.createLruMap(80);   // src path → dataURL (list thumbnails)
  const sourceImgCache = OpTable.createLruMap(20); // src path → HTMLImageElement (preview)
  // Cached tinted (Stage-1) canvas per layer, keyed by a signature of every
  // field that affects the tint OUTPUT (source + natural dims + color + mode +
  // hue/sat/light). Dragging one layer's color changes only that layer's key,
  // so the OTHER tinted layers hit this cache instead of re-running the
  // per-pixel tintCanvas loop every frame. Cleared together with the other
  // caches on invalidateCache (skin switch / apply).
  const layerTintCache = new Map();
  // Per-layer WebGL hosts for GPU tinting (buildTintedSource). Keyed by the
  // layer's index `k` within its stack — stable across patchLayer (which only
  // mutates a layer's FIELDS, not its position), so the GL texture survives a
  // color drag and only the color uniform is re-uploaded per frame (O(1) on the
  // GPU) instead of re-running the per-pixel JS tintCanvas loop. The pool is
  // capped: browsers limit live WebGL contexts (~16), so beyond MAX_GL_LAYERS
  // tinted layers we fall back to canvas2D tintCanvas for the overflow.
  const MAX_GL_LAYERS = 8;
  const layerGLHosts = [];   // index k → host object (_tintGL entry cached on it)
  const layerCurSig = [];    // index k → current cache signature (for eviction)
  const FADE = 'layer-preview--fade';
  // True while the composite rendered a var-mode layer whose ref could not be
  // resolved (cold/invalidated var cache). warmLayerVarSwatches uses it to redo
  // the PREVIEW once the cache warms — not just the row swatches.
  let _previewVarUnresolved = false;
  // Live var-edit propagation: subscription to ColorVarCache change
  // notifications for the current skin (toolbar manager / picker edits fire
  // after every upsert/rename/remove). Rebound per skin; see ensureVarSubscription.
  let _varUnsub = null, _varSubSkin = '';

  function isImagePath(p) { return IMG_EXTS.has((p.match(/\.[^.]+$/) || [''])[0].toLowerCase()); }
  function has2x(src) { return /@2x\.[^.]+$/i.test(src || ''); }
  function pathBasename(p) { return OpTable.pathBasename(p); }
  function escapeHtml(s) { return OpTable.escapeHtml(s); }

  function init(getter, setter, skName, presetIdFn, skPathFn) {
    getLayers = typeof getter === 'function' ? getter : () => getter;
    setLayers = typeof setter === 'function' ? setter : () => {};
    skinName = typeof skName === 'function' ? skName : () => skName;
    presetId = typeof presetIdFn === 'function' ? presetIdFn : () => presetIdFn;
    skinPath = typeof skPathFn === 'function' ? skPathFn : () => skPathFn;
  }
  function applyLayersData(arr) { setLayers(arr); }
  function cur() { const a = getLayers() || []; return a; }

  function selectedIdx() {
    const a = opSel ? opSel.getAnchor() : 0;
    const len = cur().length;
    if (a < 0 || a >= len) return Math.max(0, len - 1);
    return a;
  }
  function sel() { const a = cur(); return a[selectedIdx()] || null; }
  // True when a row is actually selected (anchor valid + non-empty set). Used to
  // decide preview vs empty-hint — distinct from sel() which clamps to a row even
  // after clearSelection.
  function hasSelection() { return !!(opSel && opSel.getAnchor() >= 0 && opSel.getSelected().size > 0); }
  function rowMemberIndices(row) {
    const ri = parseInt(row.dataset.idx, 10);
    return isNaN(ri) ? [] : [ri];
  }

  // ── Render ──
  function render(parent) {
    container = parent;
    ensureVarSubscription();
    const stacks = cur();
    if (!opSel) {
      opSel = OpTable.create({
        container,
        rowSelector: '.layerop-row',
        interactiveSelector: 'input, select, textarea, button, label, .toggle, .toggle__slider, .file-thumb__icon, img',
        deleteMimeType: 'application/layer-indices',
        rowMembers: (row) => rowMemberIndices(row),
        rowAnchor: (row) => { const m = rowMemberIndices(row); return m.length ? m[0] : -1; },
        onSelectionChange: ({ anchor }) => {
          const moved = anchor !== lastAnchor;
          lastAnchor = anchor;
          // Switching stacks: reset the viewer (back to centered fit) so the new
          // composite isn't shown at the previous stack's pan/zoom.
          if (moved) {
            const el = container && container.querySelector('#layer-preview');
            if (el && window.ImageViewer) window.ImageViewer.reset(el);
            // Switching stacks: the tint-view state belongs to the previous
            // stack — reset it so the new stack starts in NORMAL view.
            tintView = false;
          }
          refreshDetailAndList(moved);
        },
        applyDelete: (indicesDesc) => applyDeleteOps(indicesDesc),
        reorder: (fromIndices, toIndex) => applyReorderOps(fromIndices, toIndex),
      });
      opSel.setSelected(cur().length ? new Set([0]) : new Set(), 0);
    } else {
      opSel.setContainer(container);
    }
    container.innerHTML = `
      <div class="tint-split">
        <div class="tint-ops" style="flex:0 0 ${(splitFraction * 100).toFixed(1)}%">
          <div class="editor-sticky-header">
            <div style="padding-bottom:10px;border-bottom:1px solid var(--border)">
              <div style="margin-bottom:8px">
                <h3 style="margin-bottom:4px">${i18n.t('layer.heading')}</h3>
                <p style="font-size:12px;color:var(--text-muted)">${i18n.t('layer.desc')}</p>
              </div>
              <div style="margin:2px 0 8px">
                <button class="btn btn--primary btn--sm" id="btn-add-layer-stack" style="font-size:11px;padding:4px 6px">${i18n.t('layer.addStack')}</button>
              </div>
              <div class="editor-delete-zone" id="layer-delete-zone"
                   style="margin-top:4px;padding:8px;border:2px dashed var(--danger);border-radius:var(--radius);text-align:center;color:var(--danger);font-size:12px;opacity:0.5;transition:all 0.2s">
                ${i18n.t('layer.deleteZone')}
              </div>
            </div>
          </div>
          <div class="files-table-body-scroll" id="layer-table-body-scroll">${renderList(stacks)}</div>
        </div>
        <div class="tint-divider" id="layer-divider"></div>
        <div class="tint-detail" style="flex:1 1 0; position:relative">
          ${hasSelection()
            ? `<div class="tint-preview" id="layer-preview"></div>
               <div class="tint-stages" id="layer-stages">${renderStackDetail()}</div>`
            : `<div class="tint-empty-hint tint-preview--fade">
                 <div>${i18n.t('layer.hintSelect')}</div>
               </div>`}
        </div>
      </div>
    `;
    bindHandlers();
    loadThumbnails();
    // Edge-fade overlays on the operation-list + layer sub-list scroll areas.
    window.setupEdgeFade(container.querySelector('.tint-ops'), container.querySelector('#layer-table-body-scroll'), undefined, '.op-row--head');
    const layerScroll = container.querySelector('#layer-rows-scroll');
    if (layerScroll) window.setupEdgeFade(container.querySelector('.tint-stages'), layerScroll, undefined, '.op-row--head');
    requestAnimationFrame(() => { recomputePreview(true); });
  }

  function renderList(stacks) {
    if (stacks.length === 0) {
      return `<div style="text-align:center;padding:20px;color:var(--text-muted);font-size:13px">${i18n.t('layer.empty')}</div>`;
    }
    const set = opSel ? opSel.getSelected() : new Set();
    const anchor = opSel ? opSel.getAnchor() : 0;
    const bodyHtml = stacks.map((s, idx) => {
      const isSel = set.has(idx) || (set.size === 0 && idx === anchor);
      const selCls = isSel ? ' row--selected' : '';
      const bottomSrc = (s.layers && s.layers.length ? s.layers[s.layers.length - 1].source : '') || '';
      const count = (s.layers || []).length;
      // Label always shows the bottom layer's source — the destination is edited
      // in its own column next to this, so echoing it here would be redundant.
      // A stack with no layers has no source to name: show a placeholder and
      // hide the layer count (0 is uninformative).
      const label = bottomSrc ? pathBasename(bottomSrc) : '-';
      const countHtml = count > 0
        ? `<span style="color:var(--text-muted);flex:0 0 auto;margin-right:-12px;font-size:11px;line-height:28px">(${count})</span>`
        : '';
      return `<div class="op-row layerop-row${selCls}" data-idx="${idx}">
        <div class="op-cell" data-col="file"><span style="display:inline-flex;align-items:center;gap:6px;min-width:0"><span class="file-thumb" data-path="${escapeHtml(bottomSrc)}" style="display:inline-flex;align-items:center;gap:6px">${thumbHtmlFor(bottomSrc, label)}</span>${countHtml}</span></div>
        <div class="op-cell" data-col="dest"><input type="text" class="form-input layer-dest" data-idx="${idx}" value="${escapeHtml(s.destination || '')}" autocomplete="off" spellcheck="false" placeholder="${i18n.t('layer.destPlaceholder')}"></div>
        <div class="op-cell" data-col="canvas"><label class="toggle" style="flex:0 0 auto">
          <input type="checkbox" class="layer-canvas-mode" data-idx="${idx}" ${s.canvasMode === 'max' ? 'checked' : ''}>
          <span class="toggle__slider"></span>
        </label></div>
      </div>`;
    }).join('');
    return `
      <div class="files-body-table"><div class="table-wrap">
        <div class="op-grid op-grid--layer">
          <div class="op-row op-row--head">
            <div class="op-cell op-cell--head" data-col="file">${i18n.t('layer.colComposite')}</div>
            <div class="op-cell op-cell--head" data-col="dest" title="${escapeHtml(i18n.t('tint.colDestTitle'))}">${i18n.t('tint.colDest')}</div>
            <div class="op-cell op-cell--head" data-col="canvas" style="white-space:nowrap" title="${escapeHtml(i18n.t('layer.canvasSizeTitle'))}">${i18n.t('layer.canvasSizeCol')}</div>
          </div>
          ${bodyHtml}
        </div>
      </div></div>`;
  }

  // The selected stack's right panel: layer sub-list + preview.
  function renderStackDetail() {
    const s = sel();
    if (!s) return '';
    const multi = opSel && opSel.getSelected().size > 1;
    if (multi) {
      return '';
    }
    const layers = s.layers || [];
    // layers[0] = top of the stack (rendered first = list top); layers[N-1] =
    // bottom. Newly added layers unshift to the front. Compositing iterates in
    // reverse (bottom first) — see compositeCanvas / apply_layers.
    const rows = layers.map((l, k) => tintView
      ? renderTintRow(l, k)
      : renderNormalRow(l, k)
    ).join('');
    return `
      <div style="padding:8px 0;display:flex;align-items:center;gap:8px">
        <button class="btn btn--primary btn--sm" id="btn-add-layer" style="font-size:11px;padding:4px 10px;flex:0 0 auto;display:flex;align-items:center">${i18n.t('layer.addLayer')}</button>
        <button class="btn btn--secondary btn--sm${tintView ? ' btn--tint-on' : ''}" id="btn-toggle-tint-view" title="${escapeHtml(i18n.t('layer.toggleViewTitle'))}" style="font-size:11px;padding:4px 10px;flex:0 0 auto;display:flex;align-items:center">${tintView ? i18n.t('layer.rowView') : i18n.t('layer.tintView')}</button>
      </div>
      <div class="editor-delete-zone" id="layer-row-delete-zone"
           style="margin:0 0 8px;padding:8px;border:2px dashed var(--danger);border-radius:var(--radius);text-align:center;color:var(--danger);font-size:12px;opacity:0.5;transition:all 0.2s">
        ${i18n.t('layer.dragToDelete')}
      </div>
      ${rows ? `
      <div class="files-table-body-scroll" id="layer-rows-scroll" style="max-height:300px;overflow-y:auto">
        <div class="files-body-table"><div class="table-wrap">
          <div class="op-grid op-grid--layersub">
            <div class="op-row op-row--head layer-sub-head">
              <div class="op-cell op-cell--head" data-col="file">${i18n.t('tint.colSource')}</div>
              ${tintView
                ? `<div class="op-cell op-cell--head" data-col="tint">${i18n.t('layer.colTint')}</div>`
                : `<div class="op-cell op-cell--head" data-col="mode">${i18n.t('layer.colBlendMode')}</div>
                   <div class="op-cell op-cell--head" data-col="exact" title="${escapeHtml(i18n.t('tint.colExactTitle'))}">${i18n.t('tint.colExact')}</div>`}
            </div>
            ${rows}
          </div>
        </div></div>
      </div>` : ''}`;
  }

  // NORMAL view row: file / blend-mode / exact / ☰ (composite props flyout).
  function renderNormalRow(l, k) {
    const is2x = has2x(l.source);
    return `<div class="op-row layer-row${l.tintEnabled ? ' layer-row--tinton' : ''}" data-idx="${k}">
      <div class="op-cell" data-col="file"><span class="file-thumb layer-thumb" data-path="${escapeHtml(l.source || '')}" title="${escapeHtml(i18n.t('file.clickToChange'))}" style="display:inline-flex;align-items:center;gap:6px">${thumbHtmlFor(l.source || '', pathBasename(l.source))}</span></div>
      <div class="op-cell" data-col="mode" style="display:flex;align-items:center;gap:6px;min-width:0">
        <button type="button" class="form-input layer-flyout-btn" data-idx="${k}" title="${escapeHtml(i18n.t('layer.propsTitle'))}" style="flex:0 0 auto;width:28px;padding:0;display:flex;align-items:center;justify-content:center;cursor:pointer">${Icons.use('menu', 'layer-flyout-icon icon--sm')}</button>
        <select class="form-input layer-blend" data-idx="${k}" style="flex:1;min-width:0;margin-left:0">${blendOpts(l.blendMode || 'normal')}</select>
      </div>
      <div class="op-cell" data-col="exact"><label class="toggle${is2x ? '' : ' is-disabled'}" style="flex:0 0 auto">
        <input type="checkbox" class="layer-exact" data-idx="${k}" ${(is2x && l.exact) ? 'checked' : ''}${is2x ? '' : ' disabled'}>
        <span class="toggle__slider"></span>
      </label></div>
    </div>`;
  }

  // TINT view row: file / color-swatch / tint-mode / tint-enabled toggle.
  // The swatch opens the full tint picker (rgba vs PS hue-shift) — bound in
  // bindStageHandlers, same logic as tint-editor's swatch click.
  function renderTintRow(l, k) {
    const tintOn = !!l.tintEnabled;
    const varMode = !!l.varMode;
    // In variable mode the color is a `var:tint:name` ref — show the variable's
    // resolved color (sync lookup; warmed by the async pass after render).
    const swatchBg = varMode
      ? colorToCss((ColorVarCache.resolveSync(currentSkin(), l.color) || {}).value || l.color)
      : ((l.mode === 'hue-shift') ? hueShiftPreviewCss(l) : colorToCss(l.color));
    const varCls = varMode ? ' layer-tint-swatch--var' : '';
    // Mode dropdown is enabled whenever tint is on AND not in var mode. In var
    // mode the variable owns the mode — edit it in the variable manager, not here.
    const modeDis = (tintOn && !varMode) ? '' : ' disabled';
    return `<div class="op-row layer-row${tintOn ? ' layer-row--tinton' : ''}" data-idx="${k}">
      <div class="op-cell" data-col="file"><span class="file-thumb layer-thumb" data-path="${escapeHtml(l.source || '')}" title="${escapeHtml(i18n.t('file.clickToChange'))}" style="display:inline-flex;align-items:center;gap:6px">${thumbHtmlFor(l.source || '', pathBasename(l.source))}</span></div>
      <div class="op-cell" data-col="tint" style="display:flex;align-items:center;gap:8px;min-width:0">
        <button type="button" class="tint-color-swatch layer-tint-swatch${varCls}" data-idx="${k}"${tintOn ? '' : ' disabled'} style="width:24px;height:24px;border-radius:4px;border:1px solid var(--border);background:${swatchBg};flex:0 0 auto;cursor:${tintOn ? 'pointer' : 'default'}"></button>
        <select class="form-input layer-tint-mode" data-idx="${k}"${modeDis} style="flex:1;min-width:0">${tintModeOpts(l.mode || 'normal')}</select>
      </div>
    </div>`;
  }

  // Blend-mode options. Layers reuse tint's mode names (tint.mode_*) + 'normal'.
  const BLEND_MODES = [
    ['normal'],
    ['darken', 'multiply'],
    ['lighten', 'screen'],
    ['overlay', 'soft-light', 'hard-light'],
    ['difference', 'exclusion'],
    ['hue', 'saturation', 'color', 'luminosity'],
  ];
  // Tint-mode options for the per-layer tint (Stage-1) — identical to the tint
  // tab's list (TintPipeline.MODE_GROUPS, incl. 'replace' + 'hue-shift'). Kept in
  // sync by reusing the shared table rather than maintaining a local copy.
  function blendOpts(curMode) {
    return BLEND_MODES.map(group =>
      group.map(m => `<option value="${m}" ${m === curMode ? 'selected' : ''}>${i18n.t('tint.mode_' + m)}</option>`).join('')
    ).join('');
  }
  function tintModeOpts(curMode) {
    return MODE_GROUPS.map(group =>
      group.map(m => `<option value="${m}" ${m === curMode ? 'selected' : ''}>${i18n.t('tint.mode_' + m)}</option>`).join('')
    ).join('');
  }

  // Shared thumbnail loader (OpTable.createThumbLoader): same cache + async invariant as
  // tint/file-copy, so same-source previews can't be lost.
  const thumbLoader = OpTable.createThumbLoader({
    cache: thumbCache,
    isImage: (raw) => isImagePath(raw),
    skinPath: () => skinPath(),
    imgHtml: (dataUrl) => `<img src="${dataUrl}" style="width:28px;height:28px;object-fit:cover;border-radius:3px;border:1px solid var(--border);background:var(--bg-primary);flex-shrink:0">`,
    placeholderHtml: () => `<span class="file-thumb__icon">${Icons.use('file')}</span>`,
  });
  function thumbHtmlFor(src, label) {
    return thumbLoader.htmlFor(src, label != null ? label : pathBasename(src));
  }

  // ── Detail refresh ──
  function refreshDetailAndList(recompute, fade) {
    // Rebuild the whole detail pane when the selection-presence flips (selected
    // → empty-hint or vice versa), since the two states are different DOM.
    const detail = container.querySelector('.tint-detail');
    const previewExists = !!container.querySelector('#layer-preview');
    if (detail && previewExists !== hasSelection()) {
      detail.innerHTML = hasSelection()
        ? `<div class="tint-preview" id="layer-preview"></div>
           <div class="tint-stages" id="layer-stages">${renderStackDetail()}</div>`
        : `<div class="tint-empty-hint tint-preview--fade">
             <div>${i18n.t('layer.hintSelect')}</div>
           </div>`;
    } else {
      const stages = container.querySelector('#layer-stages');
      if (stages) stages.innerHTML = renderStackDetail();
    }
    if (opSel) opSel.highlightAll();
    bindStageHandlers();
    loadThumbnails();
    if (recompute) recomputePreview(fade !== false);
    warmLayerVarSwatches(container);
  }

  // Repaint var-mode layer swatches once the var cache loads (cold-render
  // fallback — renderTintRow's sync lookup returns null before the cache warms).
  function warmLayerVarSwatches(container) {
    const swatches = container.querySelectorAll('.layer-tint-swatch--var');
    if (swatches.length === 0) return;
    const skin = currentSkin();
    ColorVarCache.getMap(skin).then(() => {
      for (const sw of container.querySelectorAll('.layer-tint-swatch--var')) {
        if (!sw.parentNode) continue;
        const k = parseInt(sw.dataset.idx, 10);
        const layer = selLayer(k);
        if (!layer) continue;
        const resolved = ColorVarCache.resolveSync(skin, layer.color);
        if (!resolved) continue;
        sw.style.background = colorToCss(resolved.value);
      }
      // If the composite rendered before the cache warmed, it painted the raw
      // `var:` ref string (wrong color). Redo it now that resolution works —
      // guarded by _previewVarUnresolved so an already-correct preview isn't
      // rebuilt needlessly.
      if (_previewVarUnresolved) {
        _previewVarUnresolved = false;
        schedulePreview(false);
      }
    });
  }

  // Bind (once per skin) the ColorVarCache change listener that propagates
  // variable edits — from the toolbar manager or any picker — to the open
  // row swatches + composite preview. The notify fires AFTER the cache is
  // invalidated, so the handler must await getMap before re-resolving; a
  // synchronous recompute there would read a cold cache and paint the raw
  // `var:` ref string (and, pre-fix, cache that bad raster).
  function ensureVarSubscription() {
    const skin = currentSkin();
    if (!skin || skin === _varSubSkin) return;
    if (_varUnsub) _varUnsub();
    _varSubSkin = skin;
    _varUnsub = ColorVarCache.subscribe(skin, async (info) => {
      await ColorVarCache.getMap(skin);
      if (!container || !container.isConnected) return;
      if (!container.querySelector('#layer-preview')) return; // no selection → nothing to refresh
      // A rename rewrote the DB blobs, but the editor's in-memory stacks still
      // hold the OLD ref — rewrite them (and persist) so the layer keeps its
      // binding and a later save can't overwrite the backend's rewrite.
      if (info && info.type === 'rename') {
        const from = `var:${info.kind}:${info.oldName}`;
        const to = `var:${info.kind}:${info.newName}`;
        const arr = cur();
        let changed = false;
        for (const stack of arr) {
          for (const l of (stack && stack.layers) || []) {
            if (l && l.color === from) { l.color = to; changed = true; }
          }
        }
        if (changed) applyLayersData(arr);
      }
      warmLayerVarSwatches(container);
      // LIVE path (rAF-coalesced) so a burst of var edits updates as smoothly
      // as a direct color drag — layer's recompute is full-quality either way,
      // unlike tint's downsampled live fast path, so no trailing flush needed.
      schedulePreview(true);
    });
  }

  // ── Handlers ──
  function bindHandlers() {
    const btnAdd = container.querySelector('#btn-add-layer-stack');
    if (btnAdd) btnAdd.addEventListener('click', async () => {
      if (!skinName()) { Toast.warning(i18n.t('file.selectSkinFirst')); return; }
      const stacks = cur();
      stacks.push(defaultStack());
      applyLayersData(stacks);
      render(container);
      opSel.setSelected(new Set([stacks.length - 1]), stacks.length - 1);
      refreshDetailAndList(true); // render used the OLD selection state; rebuild detail for the new one
      if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
    });

    container.querySelectorAll('.layerop-row').forEach(row => opSel.bindRow(row));
    opSel.bindDeleteZone(container.querySelector('#layer-delete-zone'));

    // Stack destination input.
    container.querySelectorAll('.layer-dest').forEach(input => {
      input.addEventListener('change', async () => {
        if (window.InputConfirm && window.InputConfirm.wasEscCancel(input)) return;
        const idx = parseInt(input.dataset.idx, 10);
        const arr = cur();
        if (!arr[idx]) return;
        let val = input.value.trim().replace(/^["']|["']$/g, '');
        // If absolute path (any drive letter + :\ or /), convert to skin-relative.
        // Mirrors file-copy/tint: strip the skin root, warn + clear if outside.
        if (/^[a-zA-Z]:[\\/]?/.test(val)) {
          const sp = await skinPath();
          if (sp) {
            const skNorm = sp.replace(/\\/g, '/').toLowerCase();
            const valNorm = val.replace(/\\/g, '/').toLowerCase();
            if (valNorm.startsWith(skNorm)) {
              val = val.replace(/\\/g, '/').slice(sp.length).replace(/^\//, '');
            } else {
              Toast.warning(i18n.t('file.destOutsideSkin'));
              val = '';
            }
          }
          val = val.replace(/\\/g, '/');
          val = OpTable.appendSrcExt(val);
          input.value = val;
          arr[idx] = { ...arr[idx], destination: val };
          applyLayersData(arr);
          return;
        }
        // Already relative: normalize separators + strip suffix.
        val = val.replace(/\\/g, '/');
        val = OpTable.appendSrcExt(val);
        if (val !== input.value) input.value = val;
        arr[idx] = { ...arr[idx], destination: val };
        applyLayersData(arr);
      });
    });

    // canvasMode toggle (per operation row): off = bottom canvas, on = max canvas.
    container.querySelectorAll('.layer-canvas-mode').forEach(cb => {
      if (cb.dataset.idx == null) return; // skip any non-row instance
      cb.addEventListener('change', () => {
        const idx = parseInt(cb.dataset.idx, 10);
        const arr = cur();
        if (!arr[idx]) return;
        arr[idx] = { ...arr[idx], canvasMode: cb.checked ? 'max' : 'bottom' };
        applyLayersData(arr);
        if (idx === selectedIdx()) schedulePreview();
      });
    });

    // Divider drag → resize split.
    const divider = container.querySelector('#layer-divider');
    if (divider) {
      const ops = container.querySelector('.tint-ops');
      divider.addEventListener('mousedown', (e) => {
        e.preventDefault();
        const splitEl = container.querySelector('.tint-split');
        const rect = splitEl.getBoundingClientRect();
        const startFrac = splitFraction;
        const startX = e.clientX;
        const onMove = (ev) => {
          const frac = Math.max(0.4, Math.min(0.6, startFrac + (ev.clientX - startX) / rect.width));
          splitFraction = frac;
          ops.style.flex = `0 0 ${(frac * 100).toFixed(1)}%`;
        };
        const onUp = () => { document.removeEventListener('mousemove', onMove); document.removeEventListener('mouseup', onUp); };
        document.addEventListener('mousemove', onMove);
        document.addEventListener('mouseup', onUp);
      });
    }

    bindStageHandlers();
  }

  function bindStageHandlers() {
    const stages = container.querySelector('#layer-stages');
    if (!stages) return;

    // Add a layer to the selected stack (pick a source PNG).
    const btnAddLayer = stages.querySelector('#btn-add-layer');
    if (btnAddLayer) btnAddLayer.addEventListener('click', async () => {
      if (!skinName()) { Toast.warning(i18n.t('file.selectSkinFirst')); return; }
      if (fileDialogOpen) return;
      try {
        fileDialogOpen = true;
        const defaultPath = await skinPath() || '';
        const result = await api.selectFile([{ name: 'PNG/JPG', extensions: ['png', 'jpg', 'jpeg'] }], defaultPath);
        if (!result.success || !result.data || !result.data.length) return;
        const skPath = await skinPath();
        const idx = selectedIdx();
        const arr = cur();
        const stack = arr[idx];
        if (!stack) return;
        stack.layers = stack.layers || [];
        for (const absPath of result.data) {
          let relPath = '';
          if (skPath && absPath.startsWith(skPath)) {
            relPath = absPath.slice(skPath.length).replace(/^[/\\]/, '');
          }
          if (!relPath) { Toast.warning(i18n.t('file.outsideSkin')); continue; }
          stack.layers.unshift(defaultLayer(relPath));
        }
        applyLayersData(arr);
        render(container);
        if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
      } finally { fileDialogOpen = false; }
    });

    // Inner OpTable for the layer sub-list: drag-to-reorder (z-order) +
    // drag-to-delete, same mechanics as the outer operation list. Created fresh
    // each render (it scopes to the selected stack's rows). The DOM rebuild
    // (#layer-stages innerHTML is replaced by refreshDetailAndList) discards the
    // old instance, so selection must be carried across — otherwise a right-click
    // tint toggle (which rebuilds) silently drops the user's row selection.
    const rowsScroll = stages.querySelector('#layer-rows-scroll');
    if (rowsScroll && (sel() || {}).layers) {
      const prevSel = layerSel ? layerSel.getSelected() : null;
      const prevAnchor = layerSel ? layerSel.getAnchor() : -1;
      layerSel = OpTable.create({
        container: rowsScroll,
        rowSelector: '.layer-row',
        // img/.file-thumb__icon stay in the selector: clicking a layer thumbnail
        // re-sources that layer (bound separately below), it must NOT select the
        // row — same arrangement as tint/file-copy.
        interactiveSelector: 'input, select, textarea, button, label, .toggle, .toggle__slider, .file-thumb__icon, img',
        deleteMimeType: 'application/layer-z',
        rowMembers: (row) => { const ri = parseInt(row.dataset.idx, 10); return isNaN(ri) ? [] : [ri]; },
        rowAnchor: (row) => { const ri = parseInt(row.dataset.idx, 10); return isNaN(ri) ? -1 : ri; },
        applyDelete: (desc) => {
          const arr = cur();
          const stack = arr[selectedIdx()];
          if (!stack || !stack.layers) return;
          for (const i of desc) stack.layers.splice(i, 1);
          applyLayersData(arr);
          Toast.info(i18n.t('layer.deletedLayer', { n: desc.length }));
          render(container);
        },
        reorder: (fromVis, toVis) => reorderLayers(fromVis, toVis),
      });
      rowsScroll.querySelectorAll('.layer-row').forEach(r => layerSel.bindRow(r));
      layerSel.bindDeleteZone(stages.querySelector('#layer-row-delete-zone'));
      // Restore selection carried across the DOM rebuild (see prevSel above).
      if (prevSel && prevSel.size > 0) layerSel.setSelected(prevSel, prevAnchor);
    }

    // Click a layer's thumbnail to re-source it (swap that layer's source PNG),
    // same interaction as tint/file-copy. Only a click on the image/icon starts
    // a re-source — the label/whitespace still selects the row. img/.file-thumb__icon
    // are in layerSel's interactiveSelector so the row click is suppressed here.
    stages.querySelectorAll('.layer-thumb').forEach(thumb => {
      thumb.addEventListener('click', async (e) => {
        // closest (not matches): the click target is the innermost node (<use>
        // inside the icon's <svg>), so matches() would miss it. See file-copy-editor.
        if (!e.target.closest('img, .file-thumb__icon')) return;
        if (!skinName()) { Toast.warning(i18n.t('file.selectSkinFirst')); return; }
        if (fileDialogOpen) return;
        const row = thumb.closest('.layer-row');
        const k = row ? parseInt(row.dataset.idx, 10) : NaN;
        if (isNaN(k)) return;
        try {
          fileDialogOpen = true;
          const arr = cur();
          const stack = arr[selectedIdx()];
          if (!stack || !stack.layers || !stack.layers[k]) return;
          const oldSrc = stack.layers[k].source;
          // SourcePicker opens the dialog in the CURRENT layer source's folder
          // (not always the skin root) and returns skin-relative paths with the
          // outside-skin guard built in — same path tint/file-copy use.
          const picked = await window.SourcePicker.pickMulti({
            getSkinPath: () => skinPath(),
            currentSource: oldSrc,
            filters: [{ name: 'PNG/JPG', extensions: ['png', 'jpg', 'jpeg'] }],
          });
          if (!picked.length) return;
          const relPath = picked[0];
          stack.layers[k] = { ...stack.layers[k], source: relPath };
          applyLayersData(arr);
          // Drop cached preview state for the old source so the preview reloads.
          if (oldSrc !== relPath) sourceImgCache.delete(oldSrc);
          thumbCache.delete(oldSrc);
          render(container);
        } finally { fileDialogOpen = false; }
      });
    });

    // Per-layer blend mode (inline dropdown — enhanced below).
    stages.querySelectorAll('.layer-blend').forEach(selEl => {
      const groups = BLEND_MODES.map(modes => modes.map(m => [m, i18n.t('tint.mode_' + m)]));
      window.Dropdown.enhance(selEl, { groups, wheelInline: !selEl.disabled });
      selEl.addEventListener('change', () => {
        patchLayer(parseInt(selEl.dataset.idx, 10), { blendMode: selEl.value });
      });
    });

    // Per-layer exact toggle.
    stages.querySelectorAll('.layer-exact').forEach(cb => {
      cb.addEventListener('change', () => patchLayer(parseInt(cb.dataset.idx, 10), { exact: cb.checked }));
    });

    // Per-layer properties flyout (opacity / 9-grid / offset).
    stages.querySelectorAll('.layer-flyout-btn').forEach(btn => {
      btn.addEventListener('click', () => openLayerFlyout(parseInt(btn.dataset.idx, 10), btn));
    });

    // ── Per-stack view toggle (NORMAL ↔ TINT) ──
    // Two entry points, same action: the "Tint view / Row view" button, and
    // clicking the sub-list header row. The header hover-highlights to signal
    // it is clickable.
    const toggleView = () => { tintView = !tintView; refreshDetailAndList(false); };
    const btnToggleTint = stages.querySelector('#btn-toggle-tint-view');
    if (btnToggleTint) btnToggleTint.addEventListener('click', toggleView);
    const subHead = stages.querySelector('.layer-sub-head');
    if (subHead) subHead.addEventListener('click', () => {
      if (window.Sfx) Sfx.play('btn-click');
      toggleView();
    });

    // Right-click a layer row toggles THAT layer's tint on/off (UI-only entry;
    // there is no inline toggle column). OFF drops the flag only — color/mode/
    // shift values stay in memory (restored on re-enable) but are NOT persisted.
    // Gated by the SAME interactiveSelector as left-click selection (op-table):
    // right-clicking an inline control (swatch button, mode dropdown, blend
    // select, exact toggle, flyout button) is left to that control and does NOT
    // toggle tint — only the row's own whitespace/cell area does.
    const TINT_INTERACTIVE = 'input, select, textarea, button, label, .toggle, .toggle__slider, .file-thumb__icon, img';
    stages.querySelectorAll('.layer-row').forEach(row => {
      row.addEventListener('contextmenu', (e) => {
        if (e.target.closest(TINT_INTERACTIVE)) return;
        e.preventDefault();
        const k = parseInt(row.dataset.idx, 10);
        if (isNaN(k)) return;
        const layer = selLayer(k);
        if (!layer) return;
        patchLayer(k, { tintEnabled: !layer.tintEnabled });
        if (window.Sfx) Sfx.play(layer.tintEnabled ? 'check-off' : 'check-on');
        // Tint toggle should update the preview instantly (no fade flash).
        refreshDetailAndList(true, false);
      });
    });

    // Per-layer tint color swatch → full tint picker. Mirrors tint-editor's
    // Attach the tint picker to a layer's swatch — hue-shift opens the PS adjust
    // picker, every other mode opens the rgba picker. Writes go through patchLayer
    // so the composite preview (compositeCanvas) re-tints this layer live.
    // Shared by the swatch click handler (the mode-change handler closes the
    // picker on a type change instead of re-attaching).
    function attachTintPicker(k, sw) {
      const layer = selLayer(k);
      if (!layer) return;
      if (layer.mode === 'hue-shift') {
        const parsed = window.ColorPicker.parseColor(layer.color);
        window.ColorPicker.attach(sw, {
          adjust: true,
          value: { hue: +layer.hueShift || 0, sat: +layer.satShift || 0, light: +layer.lightShift || 0,
                   alpha: Math.round((parsed.a / 255) * 100) },
          onChange(v) {
            patchLayer(k, {
              hueShift: v.hue, satShift: v.sat, lightShift: v.light,
              color: `255,255,255,${Math.round(v.alpha * 2.55)}`,
            });
            sw.style.background = hueShiftPreviewCss({ hueShift: v.hue, satShift: v.sat, lightShift: v.light });
            schedulePreview(true);
          },
          onClose() { schedulePreview(false); },
        });
        return;
      }
      window.ColorPicker.attach(sw, { type: 'rgba', alphaPercent: true, value: layer.color, onChange(v) {
        patchLayer(k, { color: v });
        sw.style.background = colorToCss(v);
        schedulePreview(true);
      }, onClose() {
        schedulePreview(false);
      }});
    }

    stages.querySelectorAll('.layer-tint-swatch').forEach(sw => {
      sw.addEventListener('click', () => {
        const k = parseInt(sw.dataset.idx, 10);
        if (isNaN(k)) return;
        const layer = selLayer(k);
        if (!layer || !layer.tintEnabled || sw.disabled) return;
        // Variable mode: open the tint-variable manager instead of the palette.
        if (layer.varMode) { openLayerVarPicker(k, sw); return; }
        attachTintPicker(k, sw);
      });
      // Right-click a layer tint swatch toggles variable mode for that layer
      // (per-field persistent). The row-level contextmenu (tint on/off) ignores
      // the swatch via TINT_INTERACTIVE, so this listener owns the swatch.
      // Right-click toggles variable mode for this layer (normal/hue-shift
      // picker ↔ variable manager). If a popover is open it reopens on the
      // rebuilt swatch so the switch is live.
      sw.addEventListener('contextmenu', (e) => {
        e.preventDefault();
        e.stopPropagation();
        const k = parseInt(sw.dataset.idx, 10);
        if (isNaN(k)) return;
        const layer = selLayer(k);
        if (!layer) return;
        const hadOpenPopover = !!document.querySelector('.cp-popover');
        const nowVar = !layer.varMode;
        // Shared tail: sound, re-render, and the live-mode popover swap (close
        // the OLD popover, re-open on the rebuilt swatch so it reflects the new
        // mode; closeAllForce sweeps every .cp-popover so no zombie survives).
        const finish = () => {
          if (window.Sfx) Sfx.play(nowVar ? 'check-on' : 'check-off');
          render(document.getElementById('tab-layer'));
          if (hadOpenPopover) {
            if (window.ColorPicker) window.ColorPicker.closeAllForce(true);
            const freshSw = stages.querySelector(`.layer-tint-swatch[data-idx="${k}"]`);
            if (freshSw) freshSw.click();
          }
        };
        if (nowVar) {
          // Entering var mode binds the FIRST variable immediately (the field
          // lands usable without opening the manager); an empty var list keeps
          // the current literal color.
          patchLayer(k, { varMode: true });
          ColorVarCache.list(currentSkin(), 'tint').then(vars => {
            if (vars.length) patchLayer(k, layerVarPartial(vars[0].name));
            finish();
          });
        } else {
          const reset = VarRef.isVarRef(layer.color) ? { color: '255,255,255,255', mode: 'replace', hueShift: 0, satShift: 0, lightShift: 0 } : {};
          patchLayer(k, { varMode: false, ...reset });
          finish();
        }
      });
    });

    // Per-layer tint mode dropdown (custom Dropdown over the native <select>).
    stages.querySelectorAll('.layer-tint-mode').forEach(selEl => {
      const groups = MODE_GROUPS.map(modes => modes.map(m => [m, i18n.t('tint.mode_' + m)]));
      window.Dropdown.enhance(selEl, { groups, wheelInline: !selEl.disabled });
      selEl.addEventListener('change', () => {
        const k = parseInt(selEl.dataset.idx, 10);
        if (isNaN(k)) return;
        const layer = selLayer(k);
        const prevMode = layer ? layer.mode : null;
        patchLayer(k, { mode: selEl.value });
        // Refresh the swatch background to match the new mode (hue-shift shows the
        // shifted-base preview; solid modes show the tint color). Re-render of the
        // row would orphan the <select> mid-interaction, so patch the style only.
        const sw = stages.querySelector(`.layer-tint-swatch[data-idx="${k}"]`);
        if (layer && sw) sw.style.background = (selEl.value === 'hue-shift') ? hueShiftPreviewCss(layer) : colorToCss(layer.color);
        // Close the open picker ONLY when its TYPE changed (hue-shift ↔ a solid
        // mode swaps the PS adjust picker for the rgba picker and back). Within-
        // type mode changes (multiply↔screen) leave the rgba picker valid.
        const typeChanged = (prevMode === 'hue-shift') !== (selEl.value === 'hue-shift');
        if (typeChanged) {
          // Refresh the popover to the new picker type instead of just closing.
          if (window.ColorPicker) window.ColorPicker.closeAllForce(true);
          const freshSw = stages.querySelector(`.layer-tint-swatch[data-idx="${k}"]`);
          if (freshSw && !freshSw.disabled) freshSw.click();
        }
      });
    });

  }

  // The layer at index k of the currently-selected stack (or null).
  function selLayer(k) {
    const stack = sel();
    return stack && stack.layers && stack.layers[k] ? stack.layers[k] : null;
  }

  // ── Layer properties flyout (opacity / 9-grid / offset) ──
  // A small popover anchored to the ☰ button, like the color picker. Writes go
  // straight to the layer via patchLayer (live preview). Closes on outside click / Esc / Enter.
  function openLayerFlyout(layerIdx, btn) {
    // Toggle: if this same button's flyout is already open, just close it.
    if (_layerFlyoutClose && _layerFlyoutBtn === btn) { closeLayerFlyout(); return; }
    closeLayerFlyout();
    _layerFlyoutBtn = btn;
    btn.classList.add('layer-flyout-btn--open');
    const stack = sel();
    const layer = stack && stack.layers && stack.layers[layerIdx];
    if (!layer) return;
    const pop = document.createElement('div');
    pop.className = 'cp-popover layer-flyout';
    pop.tabIndex = -1;
    const imgEl = sourceImgCache.get(layer.source);
    const lw = (imgEl && imgEl.naturalWidth) || 0, lh = (imgEl && imgEl.naturalHeight) || 0;
    // 9-grid alignment glyphs as inline SVG paths (corners = L-shape, edges = T,
    // center = cross). Each viewBox 0..10; the path strokes the sides the layer
    // hugs at that alignment.
    const alignSvg = {
      'top-left':     '<path d="M9 1H1V9"/>',
      'top':          '<path d="M1 1H9M5 1V9"/>',
      'top-right':    '<path d="M1 1H9V9"/>',
      'left':         '<path d="M1 1V9M1 5H9"/>',
      'center':       '<path d="M1 5H9M5 1V9"/>',
      'right':        '<path d="M9 1V9M9 5H1"/>',
      'bottom-left':  '<path d="M1 9V1M1 9H9"/>',
      'bottom':       '<path d="M1 9H9M5 9V1"/>',
      'bottom-right': '<path d="M9 9V1M9 9H1"/>',
    };
    const alignOrder = ['top-left','top','top-right','left','center','right','bottom-left','bottom','bottom-right'];
    pop.innerHTML = `
      <div class="layer-flyout__cols">
        <div class="layer-9grid">
          ${alignOrder.map(a => `<button type="button" class="layer-9grid__cell" data-align="${a}"><svg viewBox="0 0 10 10" width="16" height="16">${alignSvg[a]}</svg></button>`).join('')}
        </div>
        <div class="layer-flyout__fields">
          <div class="layer-flyout__row">
            <span class="stage__field-label">${escapeHtml(i18n.t('layer.posX'))}</span>
            <input type="number" class="form-input cp-num-input layer-fp-ox" step="any" value="${+layer.offsetX || 0}">
          </div>
          <div class="layer-flyout__row">
            <span class="stage__field-label">${escapeHtml(i18n.t('layer.posY'))}</span>
            <input type="number" class="form-input cp-num-input layer-fp-oy" step="any" value="${+layer.offsetY || 0}">
          </div>
          <div class="layer-flyout__row">
            <span class="stage__field-label">${escapeHtml(i18n.t('layer.opacity'))}</span>
            <input type="number" class="form-input cp-num-input layer-fp-opacity" min="0" max="100" step="1" value="${+layer.opacity || 100}">
          </div>
        </div>
      </div>`;
    document.body.appendChild(pop);

    const opacityIn = pop.querySelector('.layer-fp-opacity');
    const oxIn = pop.querySelector('.layer-fp-ox');
    const oyIn = pop.querySelector('.layer-fp-oy');
    const numCommit = (el, key, clampLo, clampHi) => {
      let v = parseFloat(el.value);
      if (isNaN(v)) v = 0;
      v = Math.round(v * 100) / 100; // format to 2 decimals on commit
      if (clampLo != null) v = Math.max(clampLo, v);
      if (clampHi != null) v = Math.min(clampHi, v);
      el.value = v;
      patchLayer(layerIdx, { [key]: v });
      schedulePreview(true);
    };
    opacityIn.addEventListener('change', () => numCommit(opacityIn, 'opacity', 0, 100));
    oxIn.addEventListener('change', () => numCommit(oxIn, 'offsetX'));
    oyIn.addEventListener('change', () => numCommit(oyIn, 'offsetY'));
    // Wheel adjusts the value (like tint's bindNumber). Focus first so the
    // wheel targets the right input.
    const wheelAdjust = (el, key, step, clampLo, clampHi) => {
      el.addEventListener('wheel', (e) => {
        e.preventDefault();
        e.stopPropagation();
        const s = e.shiftKey ? step * 10 : step;
        const dir = e.deltaY < 0 ? 1 : -1;
        let v = parseFloat(el.value) || 0;
        v = Math.round((v + s * dir) * 100) / 100;
        if (clampLo != null) v = Math.max(clampLo, v);
        if (clampHi != null) v = Math.min(clampHi, v);
        el.value = v;
        numCommit(el, key, clampLo, clampHi);
        if (window.Sfx) Sfx.play('tick');
      }, true);
    };
    wheelAdjust(opacityIn, 'opacity', 1, 0, 100);
    wheelAdjust(oxIn, 'offsetX', 1);
    wheelAdjust(oyIn, 'offsetY', 1);

    // 9-grid: compute offset from the canvas size (per current canvasMode) and the
    // layer's own size, then write offsetX/offsetY.
    pop.querySelectorAll('.layer-9grid__cell').forEach(cell => {
      cell.addEventListener('click', () => {
        const { cw, ch } = canvasSizeFor(stack);
        const a = cell.dataset.align;
        const h = a.includes('left') ? 0 : a.includes('right') ? (cw - lw) : (cw - lw) / 2;
        const v = a.includes('top') ? 0 : a.includes('bottom') ? (ch - lh) : (ch - lh) / 2;
        patchLayer(layerIdx, { offsetX: h, offsetY: v });
        oxIn.value = Math.round(h * 100) / 100;
        oyIn.value = Math.round(v * 100) / 100;
        schedulePreview();
      });
    });

    positionFlyout(pop, btn);
    pop.focus();

    const onKey = (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'e') { closeLayerFlyout(); return; }
      if (e.ctrlKey || e.metaKey) return;
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closeLayerFlyout(); }
      else if (e.key === 'Enter') {
        // Enter commits the focused input (blur) or closes if none focused.
        const ae = document.activeElement;
        if (ae && ae.tagName === 'INPUT' && pop.contains(ae)) { ae.blur(); }
        else { e.preventDefault(); closeLayerFlyout(); }
      }
      // All other keys (digits, backspace, etc.) pass through to the inputs.
    };
    document.addEventListener('keydown', onKey, true);
    setTimeout(() => {
      document.addEventListener('mousedown', function onOut(ev) {
        if (!pop.contains(ev.target) && ev.target !== btn) { closeLayerFlyout(); document.removeEventListener('mousedown', onOut); }
      });
    }, 0);
    _layerFlyoutClose = () => {
      pop.remove();
      document.removeEventListener('keydown', onKey, true);
      if (_layerFlyoutBtn) _layerFlyoutBtn.classList.remove('layer-flyout-btn--open');
      _layerFlyoutClose = null;
      _layerFlyoutBtn = null;
    };
  }
  function closeLayerFlyout() { if (_layerFlyoutClose) _layerFlyoutClose(); }
  let _layerFlyoutClose = null;
  let _layerFlyoutBtn = null;

  function positionFlyout(pop, btn) {
    const r = btn.getBoundingClientRect();
    const pw = pop.offsetWidth, ph = pop.offsetHeight;
    const left = r.left - pw - 6;
    let top = r.top;
    if (top + ph > window.innerHeight - 20) top = window.innerHeight - ph - 20;
    pop.style.left = Math.max(8, left) + 'px';
    pop.style.top = Math.max(8, top) + 'px';
  }
  // Canvas size per the stack's canvasMode. 'bottom' uses the LOWEST layer
  // (layers[N-1], the last in the array); 'max' uses max w/h across all layers.
  function canvasSizeFor(stack) {
    const sizes = (stack.layers || []).map(l => {
      const im = sourceImgCache.get(l.source);
      return im ? [im.naturalWidth, im.naturalHeight] : [0, 0];
    });
    if (stack.canvasMode === 'max') {
      return { cw: Math.max(1, ...sizes.map(s => s[0])), ch: Math.max(1, ...sizes.map(s => s[1])) };
    }
    const bot = sizes[sizes.length - 1] || [1, 1];
    return { cw: bot[0] || 1, ch: bot[1] || 1 };
  }

  // Reorder layers within the selected stack. OpTable's reorder reports TRUE
  // array indices (rowAnchor returns dataset.idx directly), so we pass them
  // straight to reorderArray — no visual↔array conversion needed despite the
  // reversed render. The "insert before/after" (upper/lower half) is computed
  // by OpTable from the drop position and is correct as-is.
  function reorderLayers(fromArr, toArr) {
    const arr = cur();
    const stack = arr[selectedIdx()];
    if (!stack || !stack.layers) return;
    const { arr: newLayers, insertAt, count } = OpTable.reorderArray(stack.layers, fromArr, toArr);
    arr[selectedIdx()] = { ...stack, layers: newLayers };
    applyLayersData(arr);
    render(container);
  }

  function patchLayer(layerIdx, partial) {
    const arr = cur();
    const stack = arr[selectedIdx()];
    if (!stack || !stack.layers || !stack.layers[layerIdx]) return;
    stack.layers[layerIdx] = { ...stack.layers[layerIdx], ...partial };
    applyLayersData(arr);
    schedulePreview();
  }

  // The selected skin name (for color-variable lookups).
  function currentSkin() {
    // `state` is the bare top-level const from state.js (NOT window.state).
    return (typeof state !== 'undefined' && state && typeof state.get === 'function') ? (state.get('selectedSkin') || '') : '';
  }

  // Open the tint-variable picker on a layer swatch. Picking a tint var writes
  // color + mode + HSL as ONE unit (the var carries all of them) and flips the
  // field into variable mode.
  // Build the write-partial for binding tint variable `name` to layer k: the
  // `var:` ref plus the var's own mode/HSL so the live GL preview renders the
  // resolved tint immediately. Shared by the picker's onPickVar and the
  // right-click toggle's immediate first-var bind.
  function layerVarPartial(name) {
    const skin = currentSkin();
    const ref = VarRef.formatVarRef('tint', name);
    const resolved = ColorVarCache.resolveSync(skin, ref);
    const partial = { color: ref, varMode: true };
    if (resolved) {
      if (resolved.mode) partial.mode = resolved.mode;
      if (resolved.hueShift != null) partial.hueShift = resolved.hueShift;
      if (resolved.satShift != null) partial.satShift = resolved.satShift;
      if (resolved.lightShift != null) partial.lightShift = resolved.lightShift;
    }
    return partial;
  }

  function openLayerVarPicker(k, sw) {
    const skin = currentSkin();
    if (!skin) return;
    ColorVarCache.list(skin, 'tint').then(vars => {
      const layer = selLayer(k);
      const selectedName = (layer && VarRef.parseVarRef(layer.color))
        ? { kind: 'tint', name: VarRef.parseVarRef(layer.color).name } : null;
      ColorPicker.attach(sw, {
        // Re-resolve the live row swatch after this picker's writes re-render
        // the stack (the popover re-anchors + keeps its open-state ring).
        getLiveTrigger: () => container.querySelector(`.layer-tint-swatch[data-idx="${k}"]`),
        variableMode: {
          kind: 'tint',
          vars,
          selectedName,
          onPickVar: (_kind, name) => {
            patchLayer(k, layerVarPartial(name));
            render(document.getElementById('tab-layer'));
          },
          onAdd: async (_kind, name) => {
            await ColorVarCache.upsert(skin, {
              id: 0, kind: 'tint', name, value: '255,255,255,255',
              mode: 'replace', hueShift: null, satShift: null, lightShift: null,
            });
            // Picker refreshes its own list in place (no reopen).
          },
        },
      });
    });
  }


  function applyDeleteOps(indicesDesc) {
    const arr = cur();
    for (const i of indicesDesc) if (i >= 0 && i < arr.length) arr.splice(i, 1);
    applyLayersData(arr);
    Toast.info(i18n.t('layer.deleted', { n: indicesDesc.length }));
    render(document.getElementById('tab-layer'));
    const len = arr.length;
    const anchor = opSel ? opSel.getAnchor() : 0;
    const a2 = len ? Math.min(anchor, len - 1) : 0;
    opSel.setSelected(len ? new Set([a2]) : new Set(), a2);
  }
  function applyReorderOps(fromIndices, toIndex) {
    const { arr, insertAt, count } = OpTable.reorderArray(cur(), fromIndices, toIndex);
    applyLayersData(arr);
    render(document.getElementById('tab-layer'));
    const sel = new Set();
    for (let i = 0; i < count; i++) sel.add(insertAt + i);
    opSel.setSelected(sel, insertAt);
  }

  async function getSourceImg(src) {
    if (sourceImgCache.has(src)) return sourceImgCache.get(src);
    const sk = skinName();
    if (!sk) return null;
    const skPath = await skinPath();
    const norm = skPath ? skPath.replace(/\\/g, '/').replace(/\/$/, '') : '';
    let p = src;
    const isAbs = /^[a-zA-Z]:[\\/]/.test(p) || p.startsWith('/');
    if (!isAbs && norm) p = norm + '/' + p.replace(/\\/g, '/');
    const result = await api.getPreviewDataUrl(p);
    if (!result || !result.success || !result.data) return null;
    const img = new Image();
    img.src = result.data;
    await new Promise(res => { img.onload = res; img.onerror = res; });
    if (!img.naturalWidth) return null;
    sourceImgCache.set(src, img);
    return img;
  }

  // ── Composite preview (canvas2D) ──
  let lastCompositeStack = null;   // detects stack switch → reset per-index GL/sig pools
  function compositeCanvas(canvas, stack, imgs) {
    // A different stack invalidates the per-index pools: the kth host/sig now
    // refers to an unrelated layer. GL hosts are keyed by srcKey inside
    // getTintedSourceGL so they self-rebuild safely, but the sig map must be
    // wiped so a stale entry can't evict the new stack's freshly-cached canvas.
    if (lastCompositeStack !== stack) {
      lastCompositeStack = stack;
      layerCurSig.length = 0;
    }
    // Determine canvas size.
    const sizes = imgs.map(im => im ? [im.naturalWidth, im.naturalHeight] : [0, 0]);
    let cw, ch;
    if (stack.canvasMode === 'max') {
      cw = Math.max(1, ...sizes.map(s => s[0]));
      ch = Math.max(1, ...sizes.map(s => s[1]));
    } else {
      // bottom: the canvas matches the LOWEST layer (layers[N-1]). If that layer's
      // source is missing, walk UP the stack to the first layer that has a real
      // image and use its size — so a missing base never collapses the canvas to
      // 1×1 (which loses the whole preview). Falls back to 1×1 only if every layer is gone.
      let base = null;
      for (let k = sizes.length - 1; k >= 0; k--) {
        if (sizes[k][0] && sizes[k][1]) { base = sizes[k]; break; }
      }
      cw = base ? base[0] : 1;
      ch = base ? base[1] : 1;
    }
    if (canvas.width !== cw || canvas.height !== ch) { canvas.width = cw; canvas.height = ch; }
    const ctx = canvas.getContext('2d');
    ctx.clearRect(0, 0, cw, ch);
    // Over-composite layers bottom→top: layers[N-1] (list bottom = lowest) is
    // drawn first, layers[0] (list top = highest) last, so layers[0] ends up on
    // top — matching the visual list order.
    const layers = stack.layers || [];
    // Accumulated across the layer loop, then folded into the module flag at the
    // end — a per-layer ASSIGNMENT would let a later non-var layer reset a miss
    // from an earlier var layer.
    let anyVarUnresolved = false;
    for (let k = layers.length - 1; k >= 0; k--) {
      const im = imgs[k];
      if (!im) continue;
      const rawL = layers[k];
      // In variable mode the layer's color is a `var:tint:name` reference; the
      // tint/GL pipeline can't paint a ref string (would render black), so resolve
      // it to the variable's concrete value for display only. The stored data
      // (rawL.color) stays the var ref; `l` is a display-only shallow copy.
      // The var carries mode + HSL too — the layer only holds a pick-time
      // snapshot, so resolve THOSE at display time as well: an edit to the var
      // (toolbar manager / picker) must show up here without re-picking.
      const varRef = VarRef.isVarRef(rawL.color) ? rawL.color : null;
      const rv = varRef ? ColorVarCache.resolveSync(currentSkin(), varRef) : null;
      if (varRef && !rv) anyVarUnresolved = true;
      const l = (varRef && rv)
        ? { ...rawL,
            color: rv.value,
            mode: rv.mode || rawL.mode,
            hueShift: rv.hueShift != null ? rv.hueShift : rawL.hueShift,
            satShift: rv.satShift != null ? rv.satShift : rawL.satShift,
            lightShift: rv.lightShift != null ? rv.lightShift : rawL.lightShift }
        : rawL;
      // Per-layer tint pre-pass: when the layer's tint is enabled, rasterise the
      // tinted source (Stage-1 solid blend or hue-shift) into a scratch canvas,
      // then composite THAT. Untinted layers take the zero-cost direct path. The
      // tint is applied to the layer's own pixels BEFORE the inter-layer blend
      // (blendMode) — the two operate on different stages and never conflict.
      // The tinted canvas is cached by a signature of all tint-affecting fields
      // so a color drag on ONE layer doesn't re-tint the OTHER layers every frame.
      // On a cache MISS we prefer the GPU path (buildTintedSource): for a large
      // single layer being color-dragged, the signature changes every frame, so
      // this miss path runs per frame — GL re-renders in ~uniform-update cost
      // while canvas2D tintCanvas would loop every pixel (~16ms+ at 1MP, ~60ms @2x).
      let src = im;
      if (l.tintEnabled) {
        const sig = (l.source || '') + '|' + (im.naturalWidth + 'x' + im.naturalHeight) + '|'
          + (l.color || '') + '|' + (l.mode || 'normal') + '|'
          + (+l.hueShift || 0) + '|' + (+l.satShift || 0) + '|' + (+l.lightShift || 0);
        let cached = layerTintCache.get(sig);
        if (!cached) {
          // An unresolved var ref produces a WRONG raster (the ref string is not
          // a color) — don't cache it, and don't let its bogus sig evict this
          // layer's good entry. Once the cache warms the resolved sig differs,
          // so the next composite rebuilds correctly.
          const cacheable = !varRef || !!rv;
          // Evict THIS layer's previous signature from the cache so a live color
          // drag (whose sig changes every frame) can't accumulate hundreds of
          // stale canvases. Tracked by index k (stable across patchLayer).
          const prevSig = layerCurSig[k];
          if (cacheable && prevSig && prevSig !== sig) layerTintCache.delete(prevSig);
          if (cacheable) layerCurSig[k] = sig;
          // GPU path first (capped pool — overflow layers fall back to canvas2D).
          if (k < MAX_GL_LAYERS) {
            if (!layerGLHosts[k]) layerGLHosts[k] = {};
            cached = buildTintedSource(im, l, layerGLHosts[k]);
          }
          // buildTintedSource returns null when WebGL is unavailable; fall back
          // to the JS per-pixel loop so the preview still works on sw-renderers.
          if (!cached) {
            cached = document.createElement('canvas');
            cached.width = im.naturalWidth; cached.height = im.naturalHeight;
            cached.getContext('2d').drawImage(im, 0, 0);
            cached = tintCanvas(cached, l.color, l.mode || 'normal', l);
          }
          if (cacheable) layerTintCache.set(sig, cached);
        }
        src = cached;
      }
      ctx.globalAlpha = Math.max(0, Math.min(1, (+l.opacity || 100) / 100));
      ctx.globalCompositeOperation = blendToComposite(l.blendMode || 'normal');
      ctx.drawImage(src, +l.offsetX || 0, +l.offsetY || 0);
    }
    ctx.globalAlpha = 1;
    ctx.globalCompositeOperation = 'source-over';
    // Assignment (not |=) so a fully-resolved render RESETS the flag — the warm
    // pass only re-renders when the last render actually had a miss.
    _previewVarUnresolved = anyVarUnresolved;
  }
  // PS blend name → canvas2D globalCompositeOperation.
  function blendToComposite(mode) {
    const map = {
      normal: 'source-over',
      multiply: 'multiply', screen: 'screen', overlay: 'overlay',
      'soft-light': 'soft-light', 'hard-light': 'hard-light',
      darken: 'darken', lighten: 'lighten', difference: 'difference', exclusion: 'exclusion',
      hue: 'hue', saturation: 'saturation', color: 'color', luminosity: 'lightness',
    };
    return map[mode] || 'source-over';
  }

  async function recomputePreview(fadeOnChange) {
    const previewEl = container && container.querySelector('#layer-preview');
    if (!previewEl) return; // no selection → detail shows empty-hint, no preview element
    const stack = sel();
    const multi = opSel && opSel.getSelected().size > 1;
    if (multi) { previewEl.innerHTML = `<div class="tint-preview__empty">${i18n.t('layer.multiSelectHint')}</div>`; return; }
    if (!stack || !stack.layers || !stack.layers.length) {
      previewEl.innerHTML = `<div class="tint-preview__empty">${i18n.t('layer.noLayers')}</div>`;
      return;
    }
    try {
      const imgs = await Promise.all((stack.layers || []).map(l => getSourceImg(l.source)));
      // Every layer's source missing → show the file-missing hint (mirrors tint's
      // single-source previewMissing). A partial miss is fine: compositeCanvas
      // just skips the null layers.
      if (imgs.every(im => !im)) {
        previewEl.innerHTML = `<div class="tint-preview__empty">${i18n.t('edit.previewMissing')}</div>`;
        return;
      }
      // Composite into a fresh canvas at natural resolution, then hand it to the
      // ImageViewer (pan/zoom/double-click-fit). The viewer owns placement; the
      // fade effect still drives off #layer-preview.
      const canvas = document.createElement('canvas');
      compositeCanvas(canvas, stack, imgs);
      window.ImageViewer.mount(previewEl, canvas);
      if (fadeOnChange) {
        previewEl.classList.remove(FADE);
        void previewEl.offsetWidth;
        previewEl.classList.add(FADE);
      }
    } catch (_) { /* ignore */ }
  }

  function schedulePreview(live) {
    if (live) {
      if (liveFrame) return;
      liveFrame = requestAnimationFrame(() => { liveFrame = 0; recomputePreview(false); });
    } else {
      clearTimeout(previewDebounce);
      previewDebounce = setTimeout(() => recomputePreview(false), 60);
    }
  }

  async function loadThumbnails() {
    await thumbLoader.load(() => container);
  }

  // ── Defaults ──
  function defaultStack() {
    return { destination: '', canvasMode: 'bottom', layers: [] };
  }
  function defaultLayer(src) {
    return { source: src, exact: false, blendMode: 'normal', opacity: 100, offsetX: 0, offsetY: 0,
      // Per-layer tint (Stage-1: solid-color blend or hue-shift). Mirrors tint's
      // Stage-1 fields; crop/darken are deliberately NOT included (layers don't
      // use them). Defaults match TintPipeline / normalizeTint.
      tintEnabled: false, color: '255,255,255,255', mode: 'replace',
      hueShift: 0, satShift: 0, lightShift: 0 };
  }

  function layoutColumns() { /* canvas scaling; no-op */ }

  // Return the currently-selected layer stacks as plain objects (deep-cloned).
  // Empty set falls back to the anchor row.
  function getSelectedActions() {
    const set = opSel ? opSel.getSelected() : new Set();
    const stacks = cur();
    const idxs = set.size > 0 ? [...set] : (opSel && opSel.getAnchor() >= 0 ? [opSel.getAnchor()] : []);
    if (idxs.length === 0 || stacks.length === 0) return [];
    const out = [];
    for (const i of idxs.sort((a, b) => a - b)) {
      if (i >= 0 && i < stacks.length) {
        const s = stacks[i];
        out.push({
          destination: s.destination || '', canvasMode: s.canvasMode === 'max' ? 'max' : 'bottom',
          layers: (s.layers || []).map(l => {
            const o = {
              source: l.source || '', exact: !!l.exact, blendMode: l.blendMode || 'normal',
              opacity: +l.opacity || 100, offsetX: +l.offsetX || 0, offsetY: +l.offsetY || 0,
            };
            // Per-layer tint: carry the fields only when enabled (omit-defaults,
            // same shape as the save path in preset-editor.serializeLayerStack).
            if (l.tintEnabled) {
              o.tintEnabled = true;
              o.mode = l.mode || 'normal';
              if (o.mode === 'hue-shift') {
                o.color = l.color || '255,255,255,255';
                o.hueShift = +l.hueShift || 0;
                o.satShift = +l.satShift || 0;
                o.lightShift = +l.lightShift || 0;
              } else {
                o.color = l.color || '255,255,255,255';
              }
            }
            return o;
          }),
        });
      }
    }
    return JSON.parse(JSON.stringify(out));
  }

  function selectAdded({ idx }) {
    if (!opSel) return;
    const arr = cur();
    const ns = new Set();
    let anchor = -1;
    for (const i of (idx || [])) { if (i >= 0 && i < arr.length) { ns.add(i); if (anchor < 0) anchor = i; } }
    if (anchor < 0) return;
    opSel.setSelected(ns, anchor);
  }

  // Jump target for the vars manager's single-ref badge click: select layer
  // STACK `i` (blob order == editor order), then — one frame later, after the
  // selection re-render — also select the inner layer row when the walker
  // reported which layer in the stack holds the reference.
  function revealIndex(i, layerIdx) {
    if (!opSel) return;
    // setSelected does NOT fire onSelectionChange by design (op-table.js) —
    // the composite preview is driven by that callback. Mirror the stack
    // click handler: reset the viewer + tint-view state (they belong to the
    // previously-previewed stack), then run the refresh with a full recompute.
    opSel.setSelected(new Set([i]), i);
    const pv = container && container.querySelector('#layer-preview');
    if (pv && window.ImageViewer) window.ImageViewer.reset(pv);
    // A jump that names the inner layer is a jump to that layer's COLOR —
    // land in the tint (着色) sub-list view so the referencing swatch is the
    // selected row. Plain stack-level jumps keep the row view.
    tintView = layerIdx != null;
    refreshDetailAndList(true);
    requestAnimationFrame(() => {
      if (layerIdx != null && layerSel) {
        try { layerSel.setSelected(new Set([layerIdx]), layerIdx); } catch (_) {}
      }
      const row = container && container.querySelector(`.layerop-row[data-idx="${i}"]`);
      if (row) row.scrollIntoView({ block: 'center', inline: 'nearest' });
    });
    return true;
  }

  // Entering the tab with stacks present but nothing selected (e.g. after an
  // Esc-clear): select the first stack so the composite preview + layer
  // sub-list show instead of the empty hint. setSelected doesn't fire
  // onSelectionChange by design — run the refresh explicitly, like revealIndex.
  function selectFirstIfNone() {
    if (!opSel || hasSelection() || !cur().length) return false;
    opSel.setSelected(new Set([0]), 0);
    refreshDetailAndList(true, false);
    return true;
  }

  window.LayerEditor = {
    init, render, layoutColumns, getSelectedActions, selectAdded, revealIndex, selectFirstIfNone,
    hasSelection: () => !!(layerSel && layerSel.getSelected().size > 0) || !!(opSel && opSel.getSelected().size > 0),
    clearSelection: () => {
      // Inner layer selection first (innermost Esc layer), then the outer op list.
      if (layerSel && layerSel.getSelected().size > 0) { layerSel.clearSelection(); return; }
      if (opSel) opSel.clearSelection();
    },
    // Clear BOTH layers at once (unlike clearSelection's Esc-style peeling).
    // Used on skin/preset switch where every stale selection must go.
    clearAllSelections: () => {
      if (layerSel) layerSel.clearSelection();
      if (opSel) opSel.clearSelection();
    },
    invalidateCache: () => {
      thumbCache.clear();
      sourceImgCache.clear();
      layerTintCache.clear();
      // Release every layer's GPU tint renderer (texture + program + buffers)
      // before dropping the host refs, then reset the per-index tracking.
      for (const host of layerGLHosts) {
        const entry = host && host._tintGL;
        if (entry && entry.renderer) { try { entry.renderer.destroy(); } catch (_) {} }
      }
      layerGLHosts.length = 0;
      layerCurSig.length = 0;
    },
  };
})();
