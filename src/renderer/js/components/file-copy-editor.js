// File operations editor — copy & delete (unified table)
(function () {
  let getCopies, setCopies, getDeletes, setDeletes, skinName, presetName, skinPath;

  // Selection / drag-to-delete is delegated to the shared OpTable module.
  // `sel` holds the instance, created lazily on first render (it needs the
  // container + currentFileOps at bind time). The legacy module vars below are
  // gone; callers that read selection use sel.getSelected()/sel.getAnchor().
  let sel = null;
  let fileDialogOpen = false;
  // Snapshot of FOLDED header destinations taken at render start, so rebuilds
  // don't wipe an in-flight header edit. Keyed by seq group key.
  let _headerTempSnapshot = {};

  // The view-model used for the current render (source order, left to right).
  // All data-idx consumers index into THIS, not a fresh buildFileOps().
  let currentFileOps = null;

  // ── Audio preview (waveform + mutually-exclusive playback) ──
  // Audio source files (osu! hitsounds .mp3/.wav/.ogg) render as
  // [music icon] [waveform canvas] [filename] [duration]. The waveform is decoded
  // once per raw path (fetch → AudioContext.decodeAudioData → 80 peaks) and
  // cached; it is also the click target — click plays, click again pauses, and
  // the played portion is overdrawn in the accent color by a single shared
  // requestAnimationFrame loop. Playback is exclusive: starting one stops the
  // previous. Existence is probed via the cheap `file_exists` IPC and cached.
  // The waveform wrapper (.file-audio-wave) is in OpTable's interactiveSelector
  // (auto-excluded from row selection) and never matches the re-source gate
  // (img/.file-thumb__icon) — clicks neither select the row nor re-source.
  const AUDIO_EXTS = new Set(['.mp3', '.wav', '.ogg']);
  const audioExistsCache = new Map();   // raw path → bool (exists on disk)
  // Decoded audio per raw path: { peaks, duration, buffer }. The buffer is the
  // decoded AudioBuffer itself — playback runs straight from it via
  // AudioBufferSourceNode, so there is NO second network fetch (the old
  // HTMLAudioElement preload raced the decode fetch and caused click delay +
  // swallowed transients). null buffer = decode failed (no playback, no viz).
  const waveformCache = new Map();
  // Currently-playing source node + the timing bookkeeping needed to derive
  // progress and to pause/resume. AudioBufferSourceNode is one-shot: each
  // start/resume creates a fresh node, so we keep startCtxTime + startOffset.
  let currentSource = null;             // active AudioBufferSourceNode
  let currentBuffer = null;             // its AudioBuffer (for duration/peaks)
  let currentAudioPath = null;          // raw path bound to currentSource
  let currentAudioCanvas = null;        // the waveform canvas (cleared on re-render)
  let currentPeaks = null;              // peaks bound to currentSource (for redraw)
  let currentDuration = 0;              // buffer duration (seconds)
  let startCtxTime = 0;                 // audioCtx.currentTime when playback started
  let startOffset = 0;                  // buffer offset (s) playback started at
  // Paused-row state: a left-click on the playing row PAUSES (keeps position)
  // instead of stopping, so a subsequent left-click can resume. Only one row
  // may be paused at a time; clicking any other row clears it.
  let pausedBuffer = null;              // the paused row's AudioBuffer
  let pausedPath = null;                // raw path bound to the paused row
  let pausedCanvas = null;              // the paused row's waveform canvas
  let pausedPeaks = null;               // peaks bound to the paused row
  let pausedDuration = 0;               // buffer duration (seconds)
  let pausedOffset = 0;                 // buffer offset (s) where it paused
  // Waveform rendering constants. The bar count is derived from the bar/gap
  // widths so the bars always fill WAVE_CSS_W exactly: slot = bar + gap, count
  // = floor(W / slot). Decoupling the visual style from the peak count means
  // thicker bars / wider gaps never leave the canvas half-empty.
  const WAVE_CSS_W = 80;
  const WAVE_CSS_H = 28;
  const WAVE_BAR_W = 2;          // bar thickness (CSS px)
  const WAVE_GAP = 2;            // gap between bars (CSS px)
  const WAVE_PEAKS = Math.floor(WAVE_CSS_W / (WAVE_BAR_W + WAVE_GAP));   // = 20
  // Shared AudioContext for BOTH decode and playback. Lazy; resumed on first
  // user gesture (click) to satisfy autoplay policy; closed on cache invalidate.
  let audioCtx = null;
  // Single shared rAF handle for the playing waveform's progress redraw.
  let waveRafId = 0;
  // Cached canvas colors resolved from CSS variables (re-resolved on invalidate).
  let waveColors = null;

  function isAudioPath(p) {
    const ext = (p || '').slice((p || '').lastIndexOf('.')).toLowerCase();
    return AUDIO_EXTS.has(ext);
  }
  // Skin-relative raw path → absolute OS path (mirrors op-table.js's loader
  // resolver; replicated here so audio logic stays out of the shared loader,
  // which tint/layer editors also use).
  function resolveDiskPath(raw, skPath) {
    let p = raw;
    const isAbs = /^[a-zA-Z]:[\\/]/.test(p) || p.startsWith('/');
    if (!isAbs && skPath) {
      p = skPath.replace(/\\/g, '/').replace(/\/$/, '') + '/' + p.replace(/\\/g, '/');
    }
    return p;
  }
  // Lazy shared AudioContext for decode + playback.
  function getAudioCtx() {
    if (!audioCtx) {
      const Ctor = window.AudioContext || window.webkitAudioContext;
      if (Ctor) audioCtx = new Ctor();
    }
    return audioCtx;
  }
  // Resolve waveform base/played colors from CSS variables once and cache.
  // (color-variable-discipline: canvas must not hardcode hex.)
  function resolveWaveColors() {
    if (!waveColors) {
      const cs = getComputedStyle(document.documentElement);
      waveColors = {
        base: (cs.getPropertyValue('--text-muted') || '#888').trim(),
        played: (cs.getPropertyValue('--accent') || '#4d9').trim(),
      };
    }
    return waveColors;
  }
  // Reduce a decoded AudioBuffer to WAVE_PEAKS normalized amplitude samples
  // (max absolute value per bucket; stereo → max across channels). WAVE_PEAKS
  // is derived from WAVE_BAR_W/WAVE_GAP so the bars fill the canvas exactly.
  function downsamplePeaks(buf) {
    const ch0 = buf.getChannelData(0);
    const ch1 = buf.numberOfChannels > 1 ? buf.getChannelData(1) : null;
    const len = ch0.length;
    const peaks = new Float32Array(WAVE_PEAKS);
    const bucket = Math.max(1, Math.floor(len / WAVE_PEAKS));
    let max = 0;
    for (let i = 0; i < WAVE_PEAKS; i++) {
      const start = i * bucket;
      const end = Math.min(len, start + bucket);
      let peak = 0;
      for (let j = start; j < end; j++) {
        const v = ch1 ? Math.max(Math.abs(ch0[j]), Math.abs(ch1[j])) : Math.abs(ch0[j]);
        if (v > peak) peak = v;
      }
      peaks[i] = peak;
      if (peak > max) max = peak;
    }
    // Normalize to 0..1 so quiet clips still fill the bar height.
    if (max > 0) for (let i = 0; i < WAVE_PEAKS; i++) peaks[i] /= max;
    return peaks;
  }
  // Decode an audio URL into { peaks, duration, buffer }. Cached per raw path.
  // The buffer is the decoded AudioBuffer — playback streams straight from it,
  // so this single fetch is the ONLY network pull for the file. On any failure
  // (fetch/CORS/decode/empty), returns { peaks: null, duration: NaN, buffer: null }
  // and caches that sentinel so we never retry the same failing file.
  async function decodeWaveform(raw, url) {
    if (waveformCache.has(raw)) return waveformCache.get(raw);
    let rec;
    try {
      const ab = await (await fetch(url)).arrayBuffer();
      const ctx = getAudioCtx();
      if (!ctx) throw new Error('no AudioContext');
      const buf = await ctx.decodeAudioData(ab);
      rec = { peaks: downsamplePeaks(buf), duration: buf.duration || 0, buffer: buf };
    } catch (_) {
      rec = { peaks: null, duration: NaN, buffer: null };
    }
    waveformCache.set(raw, rec);
    return rec;
  }
  // Duration → display string. Hitsounds are sub-2s, so <10s shows decimal
  // seconds (m:ss would erase all detail); ≥10s shows m:ss. Invalid → ''.
  function formatDuration(sec) {
    if (!isFinite(sec) || sec <= 0) return '';
    if (sec < 10) return sec.toFixed(2) + 's';
    const m = Math.floor(sec / 60);
    const s = Math.floor(sec % 60);
    return m + ':' + String(s).padStart(2, '0');
  }
  // Draw the waveform into a canvas. DPR-aware (re-asserts the transform every
  // call since setting width resets it). Base bars full width, then accent
  // overdraw for the played portion [0, progress].
  function drawWaveform(canvas, peaks, progress) {
    if (!canvas || !peaks) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    canvas.width = WAVE_CSS_W * dpr;
    canvas.height = WAVE_CSS_H * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, WAVE_CSS_W, WAVE_CSS_H);
    const colors = resolveWaveColors();
    const mid = WAVE_CSS_H / 2;
    const slot = WAVE_BAR_W + WAVE_GAP;
    // Continuous play edge (CSS px) so progress sweeps smoothly instead of
    // jumping bar-by-bar: each bar straddling the edge is split — base color
    // full width, then the played color overdrawn up to the edge's sub-pixel
    // position within that bar.
    const edge = Math.max(0, Math.min(1, progress)) * WAVE_CSS_W;
    for (let i = 0; i < WAVE_PEAKS; i++) {
      const h = Math.max(1, peaks[i] * (WAVE_CSS_H - 2));
      const x = i * slot;
      const y = mid - h / 2;
      ctx.fillStyle = colors.base;
      ctx.fillRect(x, y, WAVE_BAR_W, h);
      const playedW = Math.min(WAVE_BAR_W, edge - x);
      if (playedW > 0) {
        ctx.fillStyle = colors.played;
        ctx.fillRect(x, y, playedW, h);
      }
    }
  }
  // Single shared rAF loop: while a source plays, redraw its waveform with the
  // current progress. Self-terminates when playback state is cleared. Progress
  // is derived from the AudioContext clock (startCtxTime + startOffset), since
  // AudioBufferSourceNode has no currentTime of its own.
  function startWaveRaf() {
    if (waveRafId) return;
    const loop = () => {
      if (!currentSource || !currentAudioCanvas || !audioCtx) { waveRafId = 0; return; }
      const elapsed = startOffset + (audioCtx.currentTime - startCtxTime);
      const p = currentDuration > 0 ? Math.min(1, elapsed / currentDuration) : 0;
      drawWaveform(currentAudioCanvas, currentPeaks, p);
      if (p >= 1) { stopAudio(); waveRafId = 0; return; }   // natural end fallback
      waveRafId = requestAnimationFrame(loop);
    };
    waveRafId = requestAnimationFrame(loop);
  }
  function stopWaveRaf() {
    if (waveRafId) { cancelAnimationFrame(waveRafId); waveRafId = 0; }
  }
  // Tear down all playback + decode state. Called on cache invalidation
  // (skin/preset switch, global-shortcut apply) where the source files may have
  // changed. Stops the active source, closes the AudioContext, drops all state.
  function clearAudioElCache() {
    stopWaveRaf();
    stopSource(currentSource);
    try { if (audioCtx) audioCtx.close(); } catch (e) { /* ignore */ }
    audioCtx = null;
    waveColors = null;   // re-resolve colors next draw (theme may have changed)
    currentSource = null; currentBuffer = null; currentAudioPath = null;
    currentAudioCanvas = null; currentDuration = 0; currentPeaks = null;
    startCtxTime = 0; startOffset = 0;
    clearPaused();
  }
  // Stop + disconnect a source node (no-op if null). Stopping an already-stopped
  // node throws, hence the guard.
  function stopSource(src) {
    if (!src) return;
    try { src.onended = null; } catch (e) { /* ignore */ }
    try { src.stop(); } catch (e) { /* ignore */ }
    try { src.disconnect(); } catch (e) { /* ignore */ }
  }
  // Full stop: stop the playing source, redraw idle, clear ALL state (playing +
  // paused). Used when switching rows, re-rendering, or on error/ended.
  function stopAudio() {
    stopWaveRaf();
    stopSource(currentSource);
    drawWaveform(currentAudioCanvas, currentPeaks, 0);   // idle BEFORE nulling
    clearPaused();
    currentSource = null; currentBuffer = null; currentAudioPath = null;
    currentAudioCanvas = null; currentDuration = 0; currentPeaks = null;
    startCtxTime = 0; startOffset = 0;
  }
  // Pause the playing row WITHOUT rewinding: compute the current play offset,
  // stash it so a left-click can resume, then stop the source + rAF and freeze
  // the canvas at the playhead.
  function pauseAudio() {
    if (!currentSource || !audioCtx) return;
    stopWaveRaf();
    const offset = currentElapsed();
    stopSource(currentSource);
    const p = currentDuration > 0 ? Math.min(1, offset / currentDuration) : 0;
    drawWaveform(currentAudioCanvas, currentPeaks, p);   // freeze at playhead
    pausedBuffer = currentBuffer; pausedPath = currentAudioPath;
    pausedCanvas = currentAudioCanvas; pausedPeaks = currentPeaks;
    pausedDuration = currentDuration; pausedOffset = offset;
    currentSource = null; currentBuffer = null; currentAudioPath = null;
    currentAudioCanvas = null; currentDuration = 0; currentPeaks = null;
    startCtxTime = 0; startOffset = 0;
  }
  function clearPaused() {
    if (pausedBuffer) drawWaveform(pausedCanvas, pausedPeaks, 0);   // rewind viz
    pausedBuffer = null; pausedPath = null; pausedCanvas = null;
    pausedPeaks = null; pausedDuration = 0; pausedOffset = 0;
  }
  // Current play position (seconds) derived from the AudioContext clock.
  function currentElapsed() {
    if (!audioCtx) return startOffset;
    return startOffset + (audioCtx.currentTime - startCtxTime);
  }
  // Start (or resume) playback of a decoded AudioBuffer at the given offset.
  // AudioBufferSourceNode is one-shot, so each call mints a fresh node bound to
  // the shared context's destination. The context is resumed here (user gesture)
  // to satisfy autoplay policy. rAF drives the progress redraw.
  function playBuffer(buf, peaks, canvas, duration, offset) {
    const ctx = getAudioCtx();
    if (!ctx || !buf) return;
    if (ctx.state === 'suspended') { try { ctx.resume(); } catch (e) { /* ignore */ } }
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.connect(AudioMgr.masterGain(ctx) || ctx.destination);
    src.onended = () => { if (currentSource === src) stopAudio(); };
    const when = ctx.currentTime;
    try { src.start(when, Math.min(offset, (buf.duration || duration) - 0.001)); }
    catch (_) { stopAudio(); return; }
    currentSource = src; currentBuffer = buf;
    currentPeaks = peaks; currentAudioCanvas = canvas;
    currentDuration = duration || buf.duration || 0;
    startCtxTime = when; startOffset = offset;
    startWaveRaf();
  }
  // The waveform wrapper is the click target.
  //   • left-click on idle row   → play from 0
  //   • left-click while playing → pause (keep position)
  //   • left-click on paused row → resume from pause
  //   • right-click anywhere     → play from 0 (restart)
  function bindWaveCanvas(wrapper) {
    const onActivate = (e, fromStart) => {
      e.stopPropagation();   // don't bubble to the .file-thumb re-source listener
      const raw = wrapper.dataset.audioPath;
      const canvas = wrapper.querySelector('.file-audio-wave__cv');
      const rec = waveformCache.get(raw);
      const buf = rec && rec.buffer;
      // Right-click = force restart from 0, regardless of current state.
      if (e.button === 2 || fromStart) {
        stopAudio();
        if (!buf) return;
        currentAudioPath = raw;
        playBuffer(buf, rec.peaks, canvas, rec.duration, 0);
        return;
      }
      // Left-click while this row is playing → pause (keep position).
      if (currentAudioPath === raw && currentSource) {
        pauseAudio();
        return;
      }
      // Left-click on the paused row → resume from the stashed position.
      if (pausedPath === raw && pausedBuffer) {
        const pBuf = pausedBuffer, pPeaks = pausedPeaks, pCan = pausedCanvas;
        const pDur = pausedDuration, pOff = pausedOffset;
        currentAudioPath = raw;
        pausedBuffer = null; pausedPath = null; pausedCanvas = null;
        pausedPeaks = null; pausedDuration = 0; pausedOffset = 0;
        playBuffer(pBuf, pPeaks, pCan, pDur, pOff);
        return;
      }
      // Left-click on a fresh row → stop everything else, play from 0.
      stopAudio();
      if (!buf) return;
      currentAudioPath = raw;
      playBuffer(buf, rec.peaks, canvas, rec.duration, 0);
    };
    wrapper.addEventListener('click', (e) => onActivate(e, false));
    // Right-click restarts from the beginning; prevent the native context menu.
    wrapper.addEventListener('contextmenu', (e) => { e.preventDefault(); onActivate(e, true); });
  }
  // Async: stat each audio cell, downgrade music→file icon if missing, else
  // decode the waveform and mount the canvas + duration. Idempotent (skips
  // wrappers already marked data-wave-ready). Called after loadThumbnails()
  // each render.
  async function enhanceAudioRows() {
    const convert = (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.convertFileSrc) || null;
    if (!convert) return;   // graceful: leave the optimistic music icon, no canvas
    const skPath = await skinPath() || '';
    const spans = document.querySelectorAll('.file-thumb[data-path]');
    const toBind = [];
    for (const span of spans) {
      const raw = span.dataset.path || '';
      if (!isAudioPath(raw)) continue;
      const wrapper = span.querySelector('.file-audio-wave');
      if (!wrapper || wrapper.dataset.waveReady === '1') continue;   // idempotent
      let exists;
      if (audioExistsCache.has(raw)) {
        exists = audioExistsCache.get(raw);
      } else {
        try {
          const r = await tauriAPI.fileExists(resolveDiskPath(raw, skPath));
          exists = !!(r && r.success && r.data);
        } catch (_) { exists = false; }
        audioExistsCache.set(raw, exists);
      }
      if (!exists) {
        // Missing audio → restore the default file placeholder icon.
        const ic = span.querySelector('.file-thumb__icon--audio');
        if (ic) { ic.classList.remove('file-thumb__icon--audio'); ic.innerHTML = Icons.use('file'); }
        if (wrapper) wrapper.remove();   // no canvas for a missing file
        continue;
      }
      const url = convert(resolveDiskPath(raw, skPath));
      wrapper.dataset.audioPath = raw;
      const title = i18n.t('file.waveformTitle');
      wrapper.title = title;
      wrapper.setAttribute('aria-label', title);
      toBind.push(wrapper);
      // Decode is async; mount the canvas + duration when it resolves. This
      // fetch is the SINGLE network pull for the file — the decoded AudioBuffer
      // is cached and replayed straight from memory on click (no second fetch,
      // no HTMLAudioElement preload racing the buffer). The wrapper may have
      // been detached by a re-render mid-flight — bail then.
      decodeWaveform(raw, url).then(rec => {
        if (!wrapper.isConnected) return;
        wrapper.dataset.waveReady = '1';
        if (rec && rec.peaks) {
          const cv = document.createElement('canvas');
          cv.className = 'file-audio-wave__cv';
          wrapper.appendChild(cv);
          drawWaveform(cv, rec.peaks, 0);
        } else {
          wrapper.dataset.waveFailed = '1';   // decode failed: still click-plays
        }
        const fmt = formatDuration(rec ? rec.duration : NaN);
        const name = span.querySelector('.file-thumb__name');
        if (name && !(name.nextElementSibling && name.nextElementSibling.classList.contains('file-audio-dur'))) {
          const dur = document.createElement('span');
          dur.className = 'ini-key-desc file-audio-dur';
          // Always show a duration tag — even when decode failed or the file
          // has no readable length — so the column stays visually stable.
          dur.textContent = fmt || '--:--';
          name.after(dur);
        }
      });
    }
    for (const w of toBind) bindWaveCanvas(w);
  }

  function blockUI() {
    if (document.getElementById('dialog-block-overlay')) return;
    const overlay = document.createElement('div');
    overlay.id = 'dialog-block-overlay';
    overlay.style.cssText = 'position:fixed;inset:0;z-index:9999;cursor:default;background:transparent';
    document.body.appendChild(overlay);
  }
  function unblockUI() {
    const overlay = document.getElementById('dialog-block-overlay');
    if (overlay) overlay.remove();
  }

  function init(copiesGetter, copiesSetter, deletesGetter, deletesSetter, skin, preset, skPath) {
    getCopies = copiesGetter;
    setCopies = copiesSetter;
    getDeletes = deletesGetter;
    setDeletes = deletesSetter;
    skinName = typeof skin === 'function' ? skin : () => skin;
    presetName = typeof preset === 'function' ? preset : () => preset;
    skinPath = typeof skPath === 'function' ? skPath : () => skPath || null;
  }

  // ── Unified view-model helpers ──

  function buildFileOps() {
    const copies = getCopies ? getCopies() : [];
    const deletes = getDeletes ? getDeletes() : [];
    return [
      ...copies.map(c => ({ _type: 'copy', source: c.source, destination: c.destination, exact: !!c.exact, _groupId: c._groupId })),
      ...deletes.map(d => ({ _type: 'delete', path: d.path, exact: !!d.exact, _groupId: d._groupId })),
    ];
  }

  // Apply file ops WITHOUT re-rendering (preserves selection + input focus).
  // Use this for live sync (typing/Enter); use applyFileOps+rerenderTable for
  // structural changes (add/delete/reorder).
  function applyFileOpsNoRender(fileOps) {
    const copies = fileOps
      .filter(op => op._type === 'copy')
      .map(op => ({ source: op.source, destination: op.destination, exact: !!op.exact, _groupId: op._groupId }));
    const deletes = fileOps
      .filter(op => op._type === 'delete')
      .map(op => ({ path: op.path, exact: !!op.exact, _groupId: op._groupId }));
    setCopies(copies);
    setDeletes(deletes);
    // Update currentFileOps in-place so display stays consistent without rebuild.
    if (currentFileOps) {
      for (let i = 0; i < currentFileOps.length && i < fileOps.length; i++) {
        if (fileOps[i]._type === 'copy') {
          currentFileOps[i].destination = fileOps[i].destination;
        }
      }
    }
  }

  function applyFileOps(fileOps) {
    applyFileOpsNoRender(fileOps);
  }

  function opFile(op) { return op._type === 'copy' ? (op.source || '') : (op.path || ''); }
  function opDest(op) { return op._type === 'copy' ? (op.destination || '') : ''; }

  // Re-render the body (used by exact-toggle / sequence-group handlers).
  function rerenderTable(container) { render(container); }

  // Collapse fill-button labels to '#' when their cell is too narrow. (The old
  // two-table probe-based column-width pipeline was removed when the editor
  // switched to a single auto-layout table; column sizing is now the browser's
  // job. This label-collapse is the only piece still worth keeping.)
  function adjustFillButtons() {
    document.querySelectorAll('.file-seq-fill-btn').forEach(btn => {
      const full = btn.dataset.full || '#';
      const cell = btn.parentElement;
      if (!cell) return;
      btn.textContent = (cell.scrollWidth > cell.clientWidth + 2) ? '#' : full;
    });
  }

  function render(container) {
    const fileOps = buildFileOps();
    // Re-render = structural change (add/delete/reorder/save); stop any audio
    // preview so the now-detached button can't keep playing. The new DOM starts
    // clean (no "currently playing" button).
    stopAudio();
    // Snapshot FOLDED header destinations from the live DOM before rebuilding,
    // so renderGroup can preserve an in-flight header edit (otherwise the
    // rebuild resets it to the first member's value). Keyed by seq group key.
    _headerTempSnapshot = {};
    container.querySelectorAll('.copy-dest-input[data-group-header="1"]').forEach(inp => {
      const gid = inp.dataset.gid;
      // Skip EXPANDED groups (their header mirrors the first member, no temp).
      const groupRow = inp.closest('.file-seq-group');
      const isExpanded = groupRow && groupRow.classList.contains('file-seq-group--expanded');
      if (gid && !isExpanded && inp.value) {
        _headerTempSnapshot[gid] = inp.value;
      }
    });

    // (Re)create the OpTable instance for this container on first render. The
    // adapter closes over currentFileOps so rowMembers resolves group headers.
    if (!sel) {
      sel = OpTable.create({
        container,
        rowSelector: '.file-op-row',
        interactiveSelector: 'input, button, label, .toggle, .toggle__slider, .file-thumb__icon, img, .file-audio-wave',
        deleteMimeType: 'application/file-indices',
        rowMembers: (row) => rowMemberIndices(row),
        rowAnchor: (row) => rowAnchorIndex(row),
        // Group header in range (Shift) selection: FOLDED → whole group (header
        // highlights, matches ini); EXPANDED → only its first member (transparent:
        // a connect-select into an expanded group lands on the members).
        rowRangeMembers: (row) => rowRangeMemberIndices(row),
        applyDelete: (indicesDesc) => {
          const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
          for (const i of indicesDesc) ops.splice(i, 1);
          applyFileOps(ops);
          Toast.info(i18n.t('file.deleted', { n: indicesDesc.length }));
          // Re-render the CURRENT #tab-files node. preset-editor may have rebuilt
          // this node since the OpTable instance was created, so the `container`
          // captured in this closure could be detached — always look up the live node.
          render(document.getElementById('tab-files'));
        },
        isGroupMemberRow: (row) => !!row.dataset.groupParent,
        reorder: (fromIndices, toIndex) => {
          const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
          const { arr, insertAt, count } = OpTable.reorderArray(ops, fromIndices, toIndex);
          applyFileOps(arr);
          // Select the moved block at its new contiguous home. Render FIRST so
          // the rows exist when setSelected auto-highlights them.
          render(document.getElementById('tab-files'));
          const ns = new Set();
          for (let i = 0; i < count; i++) ns.add(insertAt + i);
          sel.setSelected(ns, insertAt);
        },
      });
    } else {
      sel.setContainer(container);
    }
    // Reset selection state for the fresh DOM.
    sel.clearSelection();
    container.innerHTML = `
      <div class="editor-sticky-header">
        <div style="padding-bottom:10px;border-bottom:1px solid var(--border)">
          <div style="margin-bottom:8px">
            <h3 style="margin-bottom:4px">${i18n.t('file.heading')}</h3>
            <p style="font-size:12px;color:var(--text-muted)">${i18n.t('file.desc')}</p>
          </div>

          <!-- Add buttons -->
          <div style="display:flex;gap:0;margin-bottom:8px">
            <div style="width:110px;flex-shrink:0;display:flex;gap:8px;padding-right:8px">
              <button class="btn btn--primary btn--sm" id="btn-add-file" style="font-size:11px;padding:4px 6px">${i18n.t('file.copy')}</button>
              <button class="btn btn--danger btn--sm" id="btn-add-delete" style="font-size:11px;padding:4px 6px">${i18n.t('file.delete')}</button>
            </div>
            <div style="flex:1;min-width:0"></div>
            <div style="flex:1;min-width:0"></div>
          </div>

          <!-- Delete drop zone -->
          <div class="editor-delete-zone" id="file-delete-zone"
               style="padding:8px;border:2px dashed var(--danger);border-radius:var(--radius);text-align:center;color:var(--danger);font-size:12px;opacity:0.5;transition:all 0.2s">
            ${i18n.t('file.deleteZone')}
          </div>
        </div>

      </div>

      <div class="files-table-body-scroll" id="files-table-body-scroll">
        ${renderFilesTableBody(fileOps)}
      </div>
    `;

    const btnAddFile = container.querySelector('#btn-add-file');
    if (btnAddFile) btnAddFile.addEventListener('click', async () => {
      if (!skinName()) { Toast.warning(i18n.t('file.selectSkinFirst')); return; }
      if (fileDialogOpen) return;
      try {
        fileDialogOpen = true;
        blockUI();
        const skPath = await skinPath() || '';
        const result = await api.selectFile([
          { name: 'All files', extensions: ['*'] }
        ], skPath);
        if (!result.success || !result.data || !result.data.length) return;

        // Only allow files inside the skin folder; store as skin-relative path.
        const copies = getCopies ? [...getCopies()] : [];
        const copiesBefore = copies.length;
        for (const absPath of result.data) {
          let relPath = '';
          // Case-sensitive prefix match: the skin root's casing is canonical.
          // A case-insensitive match would accept a path whose actual casing
          // differs, storing a relPath with foreign casing that diverges from
          // the canonical path (same file, two strings).
          if (skPath && absPath.startsWith(skPath)) {
            relPath = absPath.slice(skPath.length).replace(/^[/\\]/, '');
          }
          if (!relPath) {
            Toast.warning(i18n.t('file.outsideSkin'));
            continue;
          }
          copies.push({ source: relPath, destination: '', exact: false });
        }
        setCopies(copies);
        render(container);
        // Select the newly added copy rows (flat array: copies region, tail).
        if (sel) {
          const ns = new Set();
          for (let k = 0; k < copies.length - copiesBefore; k++) ns.add(copiesBefore + k);
          if (ns.size) sel.setSelected(ns, copiesBefore);
        }
      } finally {
        fileDialogOpen = false;
        unblockUI();
      }
    });

    const btnAddDelete = container.querySelector('#btn-add-delete');
    if (btnAddDelete) btnAddDelete.addEventListener('click', async () => {
      if (!skinName()) { Toast.warning(i18n.t('file.selectSkinFirst')); return; }
      if (fileDialogOpen) return;
      try {
        fileDialogOpen = true;
        blockUI();
        const defaultPath = await skinPath() || '';
        const result = await api.selectFile([
          { name: 'All files', extensions: ['*'] }
        ], defaultPath);
        if (!result.success || !result.data || !result.data.length) return;

        const filePaths = result.data;
        const skPath = await skinPath();
        const deletes = getDeletes ? [...getDeletes()] : [];
        const deletesBefore = deletes.length;
        for (const filePath of filePaths) {
          let relPath = '';
          if (skPath && filePath.startsWith(skPath)) {
            relPath = filePath.slice(skPath.length).replace(/^[/\\]/, '');
          }
          if (!relPath) {
            Toast.warning(i18n.t('file.outsideSkin'));
            continue;
          }
          deletes.push({ path: relPath, exact: false });
        }
        setDeletes(deletes);
        render(container);
        // Select the newly added delete rows (flat array: deletes region, tail,
        // offset by the full copies region length).
        if (sel) {
          const copiesTotal = (getCopies ? getCopies() : []).length;
          const ns = new Set();
          for (let k = 0; k < deletes.length - deletesBefore; k++) ns.add(copiesTotal + deletesBefore + k);
          if (ns.size) sel.setSelected(ns, copiesTotal + deletesBefore);
        }
      } finally {
        fileDialogOpen = false;
        unblockUI();
      }
    });

    container.querySelectorAll('.file-op-row').forEach(row => {
      sel.bindRow(row);
    });

    // Destination 'change' handler (blur/Enter): convert an absolute path — inside
    // the skin → relative; outside the skin → toast + clear — and rewrite the
    // displayed text. (Group-header rows also bind 'input' for a local-only temp
    // value; see the group-header block below.)
    // ── Multi-select sync (shared skeleton via OpTable.createGroupSync) ──
    // If member index `i` belongs to a FOLDED sequence group, return that group's
    // header element; otherwise null. (A group is folded when its key is NOT in
    // expandedSeqGroups.) A folded header is treated as a virtual sync row.
    function collapsedGroupHeaderFor(i) {
      const headers = container.querySelectorAll('.file-seq-group');
      for (const h of headers) {
        const key = h.dataset.seqKey;
        if (expandedSeqGroups.has(key)) continue; // expanded
        // Members of THIS group only — scoped to its data-range, not a global
        // seqKey scan (same-name groups must not collapse onto each other).
        const range = h.dataset.range;
        if (!range) continue;
        const [a, b] = range.split('-').map(n => parseInt(n, 10));
        if (!isNaN(a) && !isNaN(b) && i >= a && i < b) return h;
      }
      return null;
    }
    // Inject file-copy specifics into the shared sync skeleton. Folded group
    // headers are virtual rows (source + target); expanded headers ignored.
    // file rows are homogeneous per field, so type-match is a constant (no gate).
    const { syncField } = OpTable.createGroupSync({
      getSelected: () => sel ? sel.getSelected() : new Set(),
      isHeaderControl: (el) => !!el.dataset.groupHeader,
      headerRowOf: (el) => el.closest('.file-seq-group'),
      headerIdOf: (headerEl) => headerEl.dataset.seqKey,
      foldedHeaderForIndex: (i) => collapsedGroupHeaderFor(i),
      sourceTypeKey: () => '',   // no type gate (homogeneous per field)
      nodeTypeKey: () => '',
      skipDataNode: (idx) => {
        const ops = currentFileOps ? currentFileOps : buildFileOps();
        return idx < 0 || idx >= ops.length;
      },
      writeSourceData: (idx, field, val) => {
        const ops = currentFileOps ? currentFileOps : buildFileOps();
        if (ops[idx]) ops[idx][field] = val;
      },
      // exact is disabled on non-@2x rows — skip syncing it there (centralized
      // so writeTargetData/applyToData don't each repeat the check).
      disableFieldFor: (idx, field) => {
        if (field !== 'exact') return false;
        const ops = currentFileOps ? currentFileOps : buildFileOps();
        return !ops[idx] || !has2x(ops[idx]);
      },
      writeTargetData: (idx, field, val) => {
        const ops = currentFileOps ? currentFileOps : buildFileOps();
        if (ops[idx]) ops[idx][field] = val;
      },
      onSynced: (n) => Toast.success(i18n.t('editor.synced', { n })),
      applyToHeader: (headerEl, field, val) => {
        if (field === 'destination') {
          const el = headerEl.querySelector('.file-seq-dest');
          // Header keeps the full synced value (index preserved, matches member).
          if (el) el.value = val;
        } else if (field === 'exact') {
          const el = headerEl.querySelector('.file-seq-exact-toggle');
          if (el) el.checked = !!val;
        }
      },
      applyToData: (idx, field, val) => {
        const container2 = document.getElementById('tab-files');
        if (field === 'destination') {
          const el = container2.querySelector(`.copy-dest-input[data-idx="${idx}"]`);
          if (el) el.value = val;
        } else if (field === 'exact') {
          const el = container2.querySelector(`.file-exact-toggle[data-idx="${idx}"]`);
          if (el) el.checked = !!val;
        }
      },
      commit: (touched) => { if (touched) applyFileOpsNoRender(currentFileOps ? [...currentFileOps] : buildFileOps()); },
    });

    // Normalize a file dest's extension to the SOURCE's extension (shared impl
    // in OpTable.appendSrcExt — see the comment there).
    function appendSrcExt(val) {
      return OpTable.appendSrcExt(val);
    }

    async function convertDestDisplayImpl(input) {
      // ESC restored the original value — keep it, skip normalize + sync.
      if (window.InputConfirm && window.InputConfirm.wasEscCancel(input)) return;
      const idx = parseInt(input.dataset.idx);
      if (Number.isNaN(idx)) return;
      const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
      if (idx < 0 || idx >= ops.length || !ops[idx] || ops[idx]._type !== 'copy') return;
      const source = ops[idx].source || '';
      let val = input.value.trim().replace(/^["']|["']$/g, '');
      if (!val) { ops[idx].destination = ''; applyFileOps(ops); return; }
      // If absolute path (any drive letter + :\ or /), try to convert to skin-relative.
      if (/^[a-zA-Z]:[\\/]?/.test(val)) {
        skinPath().then(sp => {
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
          val = appendSrcExt(val);
          input.value = val;
          ops[idx].destination = val;
          syncField(input, 'destination', val);
        });
        return;
      }
      // Already relative: normalize separators for display.
      val = val.replace(/\\/g, '/');
      val = appendSrcExt(val);
      if (val !== input.value) input.value = val;
      ops[idx].destination = val;
      syncField(input, 'destination', val);
    }
    container.querySelectorAll('.copy-dest-input').forEach(input => {
      // Sync only on commit (Enter/blur → change), not per keystroke.
      // Enter/Escape→blur is provided globally by InputConfirm (app.js).
      input.addEventListener('change', () => convertDestDisplayImpl(input));
    });

    // Exact-match toggles (@2x fallback on/off). State is per-op, so toggles
    // inside a collapsed sequence group still persist on save.
    container.querySelectorAll('.file-exact-toggle').forEach(cb => {
      cb.addEventListener('change', () => {
        const idx = parseInt(cb.dataset.idx);
        const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
        if (idx >= 0 && idx < ops.length) { ops[idx].exact = cb.checked; syncField(cb, 'exact', cb.checked); }
      });
    });

    // Sequence-group expand/collapse: double-click anywhere on the header row
    // (except interactive controls) toggles expansion. Fast 250ms double-click.
    // Ignore modifier-key clicks (Shift/Ctrl range/toggle selection) so a quick
    // select-then-shift-select on a header isn't misread as a double-click,
    // which would rerender the table and invalidate the selection anchor.
    // Right-click anywhere on the header also toggles (one-step, no double-click).
    const toggleSeqGroup = (tr) => {
      // Toggle expansion WITHOUT re-rendering (mirrors ini-editor): flip the
      // sub-rows' display + the header's --expanded class. No rerender means
      // the header's temporary value (edited while folded) is preserved,
      // instead of being reset to the first member's value on rebuild.
      const gid = tr.dataset.gid;
      if (!gid) return;
      if (expandedSeqGroups.has(gid)) expandedSeqGroups.delete(gid);
      else expandedSeqGroups.add(gid);
      // data-group-parent is the group's gid (instance), so only THIS
      // group's member rows toggle — never a same-name sibling's.
      const subRows = container.querySelectorAll(`.file-op-row[data-group-parent="${CSS.escape(gid)}"]`);
      const expand = expandedSeqGroups.has(gid);
      if (window.Sfx) Sfx.play(expand ? 'group-open' : 'group-close');
      for (const sr of subRows) sr.style.display = expand ? '' : 'none';
      tr.classList.toggle('file-seq-group--expanded', expand);
    };
    container.querySelectorAll('.file-seq-group').forEach(tr => {
      let last = 0;
      tr.addEventListener('click', (e) => {
        if (e.shiftKey || e.ctrlKey || e.metaKey) { last = 0; return; }
        if (e.target.closest('.copy-dest-input, .file-seq-fill-btn, .file-seq-exact-toggle, .toggle, .toggle__slider')) return;
        const now = Date.now();
        if (now - last < 250) {
          toggleSeqGroup(tr);
          last = 0;
        } else { last = now; }
      });
      tr.addEventListener('contextmenu', (e) => {
        if (e.target.closest('.copy-dest-input, .file-seq-fill-btn, .file-seq-exact-toggle, .toggle, .toggle__slider')) return;
        e.preventDefault();
        toggleSeqGroup(tr);
      });
    });

    // Group-level exact toggle: TEMPORARY value — local only; a FOLDED header
    // also syncs as a virtual row, an EXPANDED header stays local. Commits to
    // members via the fill button.
    container.querySelectorAll('.file-seq-exact-toggle').forEach(cb => {
      cb.addEventListener('change', () => {
        if (expandedSeqGroups.has(cb.dataset.seqKey)) return; // expanded → local only
        syncField(cb, 'exact', cb.checked);
      });
    });

    // Group-level destination input: commit raw on each keystroke, normalize on blur/Enter.
    // Member indices are scoped to THIS group's data-range (from the header row),
    // NOT a global seqKey scan — so same-name groups don't all write together.
    const groupMemberIdx = (headerEl) => {
      const range = headerEl ? headerEl.dataset.range : '';
      if (!range) return [];
      const [a, b] = range.split('-').map(n => parseInt(n, 10));
      if (isNaN(a) || isNaN(b)) return [];
      const out = []; for (let k = a; k < b; k++) out.push(k); return out;
    };
    container.querySelectorAll('.file-seq-dest').forEach(input => {
      // Group-header destination = TEMPORARY value. 'input' is local-only (no
      // member writes). 'change' normalizes the header's own text; a FOLDED
      // header also syncs as a virtual row, an EXPANDED header stays local.
      const isGroupHeader = !!input.dataset.groupHeader;
      const isFolded = () => !expandedSeqGroups.has(input.dataset.seqKey);
      input.addEventListener('input', () => {
        // Temporary: no data write per keystroke.
      });
      input.addEventListener('change', () => {
        let val = input.value.trim().replace(/^["']|["']$/g, '');
        if (val && /^[a-zA-Z]:[\\/]?/.test(val)) {
          skinPath().then(sp => {
            if (sp) {
              const skNorm = sp.replace(/\\/g, '/').toLowerCase();
              const valNorm = val.replace(/\\/g, '/').toLowerCase();
              val = valNorm.startsWith(skNorm) ? val.replace(/\\/g, '/').slice(sp.length).replace(/^\//, '') : val;
            }
            val = appendSrcExt(val);
            input.value = val;
            if (isGroupHeader) { if (isFolded()) syncField(input, 'destination', val); return; }
            // Write the BARE stem (no index) to each member; the backend
            // re-attaches each source's own index at apply time.
            const headerEl = input.closest('.file-seq-group');
            const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
            for (const k of groupMemberIdx(headerEl)) ops[k].destination = val;
            applyFileOps(ops);
          });
          return;
        }
        val = val.replace(/\\/g, '/');
        val = appendSrcExt(val);
        if (val !== input.value) input.value = val;
        if (isGroupHeader) { if (isFolded()) syncField(input, 'destination', val); return; }
        const headerEl = input.closest('.file-seq-group');
        const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
        for (const k of groupMemberIdx(headerEl)) ops[k].destination = val;
        applyFileOps(ops);
      });
      // Enter/Escape→blur is provided globally by InputConfirm (app.js).
    });

    // Fill button on copy sequence groups: commit the group HEADER's current
    // TEMPORARY value (destination + exact) to every member. The header holds a
    // local value (init from first member); the user may have edited it.
    container.querySelectorAll('.file-seq-fill-btn').forEach(btn => {
      btn.addEventListener('click', (e) => {
        e.stopPropagation(); // don't toggle group expansion
        const headerEl = btn.closest('.file-seq-group');
        const memberIdx = groupMemberIdx(headerEl);
        if (memberIdx.length < 2) return;
        // Read the header's current temp controls.
        const headerDest = headerEl ? headerEl.querySelector('.file-seq-dest') : null;
        const headerExact = headerEl ? headerEl.querySelector('.file-seq-exact-toggle') : null;
        // Normalize the header destination to a BARE stem (strip quotes, \→/,
        // ext/@2x via appendSrcExt). The BARE stem is written to every member;
        // the backend re-attaches each source's own index at apply time, so a
        // header "mania/sliderb" → members "mania/sliderb" → outputs sliderb-0/1/2.
        let dest = headerDest ? headerDest.value.trim().replace(/^["']|["']$/g, '') : '';
        dest = dest.replace(/\\/g, '/');
        dest = appendSrcExt(dest);
        const exact = headerExact ? !!headerExact.checked : false;
        const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
        for (const k of memberIdx) { ops[k].destination = dest; ops[k].exact = exact; }
        applyFileOps(ops);
        rerenderTable(container);
        Toast.success(i18n.t('file.filled', { n: memberIdx.length }));
      });
    });


    // ── Tab cycling: scope to the region of the focused element ──
    // Top controls (copy/delete buttons) and the operation table rows each
    // cycle independently — Tab never crosses between them.
    if (!container._ctrlABound) {
      container._ctrlABound = true;
      container.addEventListener('keydown', (e) => {
        if (e.key !== 'Tab' || !container.contains(document.activeElement)) return;
        const active = document.activeElement;
        const inBody = active.closest && active.closest('.files-body-table');
        const regionRoot = inBody
          ? container.querySelector('.files-body-table')
          : container.querySelector('.editor-sticky-header');
        if (!regionRoot) return;
        const focusable = regionRoot.querySelectorAll(
          'input:not([disabled]), select:not([disabled]), button:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
        );
        const visible = Array.from(focusable).filter(el => el.offsetParent !== null);
        if (visible.length === 0) return;
        e.preventDefault();
        const cur = visible.indexOf(active);
        const next = e.shiftKey
          ? (cur <= 0 ? visible.length - 1 : cur - 1)
          : (cur >= visible.length - 1 ? 0 : cur + 1);
        visible[next].focus();
      });
    }

    loadThumbnails();
    enhanceAudioRows();

    // ── Re-source: ordinary rows AND group headers share ONE path ──
    // Clicking any thumbnail (ordinary row or group header) re-sources every
    // SELECTED target: each ordinary row becomes the chosen file group (keeping
    // its own dest/exact); each selected GROUP is replaced wholesale (members
    // removed, chosen files inserted at the header, inheriting the header's
    // current dest/exact). Single-select behaves the same — the clicked row is
    // the only target. Group-member SUB-rows are never bound (changing one frame
    // orphans it; use the group header).
    //
    // A target is the UNIFIED model { removeIdxs, insertAt, value }:
    //   • ordinary row → removeIdxs=[i], insertAt=i, value = that row's dest/exact
    //   • group header → removeIdxs=all member idxs, insertAt=first member,
    //                     value = the header's CURRENT dest/exact (input box DOM)
    // The main loop treats every target identically (no row/group branch); only
    // BUILDING a target differs. `chosen` comes from pickAndReSource so the file
    // dialog opens exactly once.
    function collectTargets(ops, clickedRow) {
      const selSet = sel ? sel.getSelected() : new Set();
      const targets = [];
      const claimedIdx = new Set();   // idxs already claimed (by a group or row)
      const seenHeader = new Set();
      const rowValue = (op) => ({ dest: op.destination || '', exact: !!op.exact, isCopy: op._type === 'copy' });
      const headerValue = (headerRow, firstOp) => {
        const destInput = headerRow.querySelector('.file-seq-dest[data-group-header="1"], [data-group-header="1"].file-seq-dest');
        const exactInput = headerRow.querySelector('.file-seq-exact-toggle[data-group-header="1"], [data-group-header="1"].file-seq-exact-toggle');
        return {
          dest: destInput ? destInput.value : (firstOp ? (firstOp.destination || '') : ''),
          exact: exactInput ? !!exactInput.checked : (firstOp ? !!firstOp.exact : false),
          isCopy: true,   // group headers are copy groups (delete groups have no resrc)
        };
      };
      const addRow = (i) => {
        if (Number.isNaN(i) || i < 0 || i >= ops.length || claimedIdx.has(i)) return;
        claimedIdx.add(i);
        const op = ops[i]; if (!op) return;
        targets.push({ removeIdxs: [i], insertAt: i, value: rowValue(op) });
      };
      const addGroup = (headerRow) => {
        if (!headerRow || seenHeader.has(headerRow.dataset.gid)) return;
        seenHeader.add(headerRow.dataset.gid);
        const idxs = groupMemberIdx(headerRow);
        if (!idxs || !idxs.length) return;
        idxs.forEach(i => claimedIdx.add(i));
        targets.push({ removeIdxs: idxs, insertAt: idxs[0], value: headerValue(headerRow, ops[idxs[0]]) });
      };
      const consider = (v) => {
        const tr = container.querySelector(`[data-idx="${v}"]`);
        if (!tr) return;
        if (tr.classList.contains('file-seq-group')) addGroup(tr);
        else if (tr.dataset.groupParent) {
          // A selected MEMBER row: selecting a group adds the member idxs to the
          // selection (the header is a virtual row), so resolve the member back
          // to its group header and add the WHOLE group. Without this, only the
          // clicked group would be re-sourced.
          const gid = tr.dataset.groupParent;
          const header = container.querySelector(`.file-seq-group[data-gid="${gid}"]`);
          if (header) addGroup(header);
        }
        else addRow(parseInt(v, 10));
      };
      // Re-source scope: if the clicked row is IN the current selection, re-source
      // EVERY selected target (multi re-source). If it's OUTSIDE the selection,
      // re-source ONLY the clicked row (single re-source) — the old selection is
      // discarded. (Clicking the thumbnail img doesn't change the selection — img
      // is in OpTable's interactiveSelector — so we read the pre-click selection
      // and decide scope here.)
      const clickedIdxNum = parseInt(clickedRow.dataset.idx, 10);
      const clickedInSelection = clickedRow.classList.contains('file-seq-group')
        ? groupMemberIdx(clickedRow).some(i => selSet.has(i))
        : (!Number.isNaN(clickedIdxNum) && selSet.has(clickedIdxNum));
      if (selSet.size > 0 && clickedInSelection) [...selSet].forEach(consider);
      else addFromClicked();
      function addFromClicked() {
        if (clickedRow.classList.contains('file-seq-group')) addGroup(clickedRow);
        else addRow(clickedIdxNum);
      }
      return targets;
    }

    function syncReSource(chosen, clickedRow) {
      if (!skinName() || !clickedRow || !chosen || !chosen.length) return;
      const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
      const targets = collectTargets(ops, clickedRow);
      if (!targets.length) return;

      // Unified new-op builder: every target has a `value` of the same shape.
      const makeOps = (v) => chosen.map(src => v.isCopy
        ? { _type: 'copy', source: src, destination: v.dest || '', exact: !!v.exact }
        : { _type: 'delete', path: src, exact: !!v.exact });

      // Build replacements: for each target, removeIdxs[0] inserts the new ops,
      // the rest insert nothing (pure removal). replaceOpsAt splices tail-first.
      const oldPaths = new Set();
      const replacements = [];
      for (const t of targets) {
        for (const i of t.removeIdxs) { const op = ops[i]; if (op) oldPaths.add(op._type === 'copy' ? op.source : op.path); }
        const newOps = makeOps(t.value);
        t.removeIdxs.forEach((i, k) => replacements.push({ idx: i, newOps: k === 0 ? newOps : [] }));
      }
      const next = OpTable.replaceOpsAt(ops, replacements);

      // New selection = every inserted row. Targets ascending; each removes
      // removeIdxs.length and inserts chosen.length, so accumulate net shift.
      const ordered = [...targets].sort((a, b) => a.insertAt - b.insertAt);
      const newSel = new Set();
      let offset = 0;
      for (const t of ordered) {
        for (let k = 0; k < chosen.length; k++) newSel.add(t.insertAt + offset + k);
        offset += chosen.length - t.removeIdxs.length;
      }

      applyFileOps(next);
      for (const p of oldPaths) {
        const stillUsed = next.some(o => (o._type === 'copy' ? o.source : o.path) === p);
        if (!stillUsed) thumbCache.delete(p);
      }
      rerenderTable(container);
      if (sel) sel.setSelected(newSel, ordered[0].insertAt);
    }

    // Open the file dialog ONCE (here), then hand the chosen paths to syncReSource.
    // currentSource = the clicked row's own source (dialog opens in its folder).
    async function pickAndReSource(clickedRow) {
      if (!skinName() || !clickedRow) return;
      // Guard against re-entrancy: a double-click (or any second click before
      // the first native dialog resolves) races into a second dlg.open. On
      // Windows the second call returns empty/null (Win32 IFileOpenDialog
      // re-entrancy), so syncReSource([]) silently does nothing — the click
      // "doesn't respond". The add-file/add-delete buttons guard the same way
      // (fileDialogOpen flag + blockUI overlay); the re-source thumbnail must
      // too. blockUI's overlay also swallows the trailing click of a
      // double-click while the dialog is opening.
      if (fileDialogOpen) return;
      try {
        fileDialogOpen = true;
        blockUI();
        const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
        const idx = parseInt(clickedRow.dataset.idx, 10);
        let currentSource = '';
        if (clickedRow.classList.contains('file-seq-group')) {
          const idxs = groupMemberIdx(clickedRow);
          const op = idxs && idxs.length ? ops[idxs[0]] : null;
          currentSource = op ? (op.source || '') : '';
        } else if (!Number.isNaN(idx)) {
          const op = ops[idx];
          currentSource = op ? (op._type === 'copy' ? op.source : op.path) : '';
        }
        // File ops can be any type (images, audio, ini, …), so re-source with an
        // all-files filter — not the SourcePicker's image default, which would hide
        // audio/other files from the picker.
        const allFilter = () => [
          { name: 'All files', extensions: ['*'] },
        ];
        const chosen = await window.SourcePicker.pickMulti({ getSkinPath: () => skinPath(), currentSource, filters: allFilter() });
        syncReSource(chosen, clickedRow);
      } finally {
        fileDialogOpen = false;
        unblockUI();
      }
    }

    // Bind ordinary-row AND group-header thumbnails to pickAndReSource (one
    // dialog → syncReSource). Ordinary rows skip sub-rows (group members: resrc
    // disabled). The gate uses closest (not matches) because the click target is
    // the INNERmost node — for an icon span that's <svg><use>, for an <img> it's
    // the img itself. matches('img, .file-thumb__icon') would miss the <use>/<svg>
    // inside the icon span and the click would silently no-op.
    const bindResrc = (thumb, getRow) => {
      thumb.addEventListener('click', (e) => {
        if (!e.target.closest('img, .file-thumb__icon')) return;
        pickAndReSource(getRow());
      });
    };
    container.querySelectorAll('.file-thumb[data-path]:not(.file-seq-resrc)').forEach(thumb => {
      const row = thumb.closest('[data-idx]');
      if (row && row.dataset.groupParent) {
        // Sub-row (group member): re-source is disabled — strip the misleading
        // "click to change" title from its thumbnail so it doesn't read as a
        // re-source target (the group header re-sources the whole sequence).
        thumb.querySelectorAll('img, .file-thumb__icon').forEach(el => el.removeAttribute('title'));
        return;
      }
      bindResrc(thumb, () => row);
    });
    container.querySelectorAll('.file-seq-resrc[data-group-resrc]').forEach(thumb => {
      bindResrc(thumb, () => thumb.closest('.file-seq-group'));
    });

    sel.bindDeleteZone(container.querySelector('#file-delete-zone'));

    // Single auto-layout table now sizes its own columns; just collapse fill
    // button labels that overflow their cell.
    adjustFillButtons();

    // Edge-fade overlays (shared).
    window.setupEdgeFade(container, container.querySelector('.files-table-body-scroll'), undefined, '.op-row--head');
  }

  // Indices a row represents: a plain row → [idx]; a sequence-group header →
  // the members of THIS group only (its rendered data-range [i,j)). Scoping to
  // the range — not a global seqKey scan — is what keeps same-name groups
  // (e.g. two sliderb-0,-1 columns) from all selecting together.
  function rowMemberIndices(row) {
    const range = row.dataset.range;
    if (range && row.classList.contains('file-seq-group')) {
      const [a, b] = range.split('-').map(n => parseInt(n, 10));
      if (!isNaN(a) && !isNaN(b)) { const out = []; for (let k = a; k < b; k++) out.push(k); return out; }
    }
    const ri = parseInt(row.dataset.idx);
    return isNaN(ri) ? [] : [ri];
  }
  // Range (Shift) selection member set. A FOLDED group header returns ALL members
  // (a connect-select across it pulls in the whole group, so the header highlights
  // — matches the ini editor); an EXPANDED header returns only its FIRST member
  // (transparent: a connect-select INTO an expanded group lands on the members).
  function rowRangeMemberIndices(row) {
    const key = row.dataset.seqKey;
    if (key && row.classList.contains('file-seq-group')) {
      const members = rowMemberIndices(row);
      if (expandedSeqGroups.has(key)) return members.length ? [members[0]] : []; // expanded → transparent
      return members; // folded → whole group
    }
    const ri = parseInt(row.dataset.idx);
    return isNaN(ri) ? [] : [ri];
  }
  // The anchor index for a row: a plain row → its idx; a group header → its
  // first member's idx (so Shift range math works in data-index space).
  function rowAnchorIndex(row) {
    const members = rowMemberIndices(row);
    return members.length ? members[0] : -1;
  }

  // Parsed frame info for an op's source, or null if it is not a frame.
  // { base, style, index } where style is '-' ("-N") or '' (no-hyphen "N").
  function frameOf(op) { return OpTable.parseFrame(opFile(op)); }
  // Sequence-group key: prefixed with op type (so copies & deletes never merge)
  // + the frame BASE name. '' for non-frames.
  function seqKey(op) { return OpTable.seqKey(opFile(op), op._type); }
  // Whether a path is an animation frame: "-N" style, or no-hyphen "N" style for
  // the fixed allowlist (sliderb, pippidonclear/fail/idle/kiai). @2x ignored.
  function isFrame(op) { return OpTable.isFrame(opFile(op)); }
  // Whether the file path has an @2x HD suffix (the exact/@2x toggle only applies to these).
  function has2x(op) {
    return /@2x\.[^.]+$/i.test(opFile(op) || '');
  }
  // Group label: the base name + a placeholder showing the index slot, keeping
  // @2x/ext. "-N" style shows "foo-{n}", no-hyphen style shows "foo{n}", so the
  // two frame styles are visually distinguishable in the header.
  function groupLabel(op) {
    const f = frameOf(op);
    const b = (opFile(op) || '').replace(/\\/g, '/').split('/').pop() || '';
    if (!f) return b;
    const ext = (b.match(/@2x\.[^.]+$/i) || b.match(/\.[^.]+$/) || [''])[0];
    return f.base + (f.style === '-' ? '-{n}' : '{n}') + ext;
  }
  // Expanded sequence groups (by STABLE per-instance gid). Default: collapsed.
  // gids live on the member objects (_groupId), so reorder preserves them.
  const expandedSeqGroups = new Set();

  function renderFilesTableBody(fileOps) {
    if (fileOps.length === 0) {
      return `<div style="text-align:center;padding:20px;color:var(--text-muted);font-size:13px">${i18n.t('file.empty')}</div>`;
    }
    // Order is user-controlled (drag-reorder); no auto-sort here. buildFileOps()
    // gives copies-then-deletes; the user can drag rows to any order and it
    // persists (applyFileOps preserves within-bucket relative order).
    // Publish the view-model so data-idx consumers (destination input, row
    // selection, delete) index the same order they see.
    currentFileOps = fileOps;

    // Build a render plan: coalesce CONSECUTIVE frame ops into a collapsible
    // group. A group requires: same base (seqKey), same frame STYLE ('-' vs ''),
    // and a STRICTLY ASCENDING index column (0,1,2…) — a repeated or
    // out-of-order index ENDS the group, so a second 0-N run after the first is
    // a SEPARATE group, not a continuation. Length ≥ 2, else singletons.
    const plan = []; // { type:'row', i } | { type:'group', key, indices:[], expanded }
    let i = 0;
    while (i < fileOps.length) {
      const op = fileOps[i];
      const f0 = frameOf(op);
      if (f0) {
        const key = seqKey(op);
        let j = i + 1;
        let prev = f0.index;
        while (j < fileOps.length) {
          const fj = frameOf(fileOps[j]);
          // Continue only while: same base (seqKey), SAME STYLE ('-' vs ''), and
          // index strictly ascending by 1. Any break → end the group here, so a
          // style change (foo-0 then foo0), a repeated/out-of-order index, or a
          // different base all start a fresh group (or a singleton).
          if (!fj || seqKey(fileOps[j]) !== key || fj.style !== f0.style || fj.index !== prev + 1) break;
          prev = fj.index;
          j++;
        }
        if (j - i >= 2) {
          plan.push({ type: 'group', key, indices: [], range: [i, j] });
          i = j;
          continue;
        }
      }
      plan.push({ type: 'row', i });
      i++;
    }

    // Assign stable per-instance gids to each group (writes _groupId onto the
    // member op objects; reuses when a group's members already share one). The
    // members array references the REAL ops, so _groupId persists on them through
    // reorder — expand state survives. Mirror the assigned gid onto each plan
    // entry for renderGroup.
    const groupEntries = [];
    for (const p of plan) if (p.type === 'group') groupEntries.push({ members: fileOps.slice(p.range[0], p.range[1]) });
    OpTable.assignSeqGroupIds(groupEntries);
    let gi = 0;
    for (const p of plan) if (p.type === 'group') p.gid = groupEntries[gi++].gid;
    // Drop expand-state for gids that no longer exist (deleted/re-grouped) so
    // expandedSeqGroups can't accumulate dead keys across renders.
    OpTable.pruneExpanded(expandedSeqGroups, groupEntries.map(e => e.gid));

    const renderRow = (op, idx, groupGid) => {
      const hidden = groupGid && !expandedSeqGroups.has(groupGid) ? ' style="display:none"' : '';
      const parentAttr = groupGid ? ` data-group-parent="${escapeHtml(groupGid)}"` : '';
      // Exact toggle only makes sense for @2x files (fallback target). Non-@2x
      // sources render a dimmed, disabled, unchecked toggle (not an empty cell) —
      // same as the tint editor.
      const is2x = has2x(op);
      const exactCell = `<div class="op-cell" data-col="exact"><label class="toggle${is2x ? '' : ' is-disabled'}">
          <input type="checkbox" class="file-exact-toggle" data-idx="${idx}" ${(is2x && op.exact) ? 'checked' : ''}${is2x ? '' : ' disabled'}>
          <span class="toggle__slider"></span>
        </label></div>`;
      if (op._type === 'copy') {
        const src = op.source || '';
        const cached = thumbHtmlFor(src, pathBasename(src));
        return `<div class="op-row file-op-row" data-idx="${idx}" data-type="copy"${parentAttr}${hidden}>
          <div class="op-cell" data-col="action"><span class="tag tag--accent">${i18n.t('file.tagCopy')}</span></div>
          <div class="op-cell" data-col="file"><span class="file-thumb" data-path="${escapeHtml(src)}" style="display:inline-flex;align-items:center;gap:6px">${cached}</span></div>
          <div class="op-cell" data-col="dest"><input type="text" class="form-input copy-dest-input" data-idx="${idx}" value="${escapeHtml(op.destination)}" autocomplete="off" spellcheck="false" placeholder="${i18n.t('file.destPlaceholder')}"></div>
          ${exactCell}
        </div>`;
      } else {
        const p = op.path || '';
        const cached = thumbHtmlFor(p, pathBasename(p), true);
        return `<div class="op-row file-op-row file-delete-row" data-idx="${idx}" data-type="delete" data-delpath="${escapeHtml(p)}"${parentAttr}${hidden}>
          <div class="op-cell" data-col="action"><span class="tag tag--danger">${i18n.t('file.tagDelete')}</span></div>
          <div class="op-cell" data-col="file"><span class="file-thumb file-del-thumb" data-path="${escapeHtml(p)}" style="display:inline-flex;align-items:center;gap:6px">${cached}</span></div>
          <div class="op-cell" data-col="dest" style="color:var(--danger);font-size:12px">${i18n.t('file.removeLabel')}</div>
          ${exactCell}
        </div>`;
      }
    };

    const renderGroup = (g) => {
      const members = fileOps.slice(g.range[0], g.range[1]);
      // gid = a STABLE per-instance token (assigned from the members' _groupId).
      // Unique per group even for same-name groups; survives reorder. Used as the
      // expand-set key + the data-group-parent link so expanding one group never
      // folds/unfolds a same-name sibling. seqKey is kept only for control sync.
      const gid = g.gid;
      const expanded = expandedSeqGroups.has(gid);
      const first = members[0];
      const isCopy = first._type === 'copy';
      const label = groupLabel(first);
      const groupHas2x = members.every(m => has2x(m));
      const tagCls = isCopy ? 'tag--accent' : 'tag--danger';
      const tagKey = isCopy ? 'file.tagCopy' : 'file.tagDelete';
      // Group-level destination (copy only): TEMPORARY value — init from first
      // member, edits stay local, commits to members via the fill button.
      // data-group-header marks it as a virtual-row control for multi-select sync.
      // data-range scopes member selection to THIS group only (same-name groups
      // must not all select together).
      const ghAttr = `data-group-header="1" data-group="${escapeHtml(g.key)}"`;
      const rangeAttr = `data-range="${g.range[0]}-${g.range[1]}"`;
      const gidAttr = `data-gid="${escapeHtml(gid)}"`;
      // Header dest/exact: folded snapshot (uncommitted folded edit) if set,
      // else the first member's value. Re-source bakes the old header's values
      // into the new rows' own data (collectTargets reads the header input box),
      // so first-member display is correct with no carryStore.
      let headerDest = isCopy ? (first.destination || '') : '';
      let headerExact = isCopy ? !!first.exact : false;
      if (isCopy && !expandedSeqGroups.has(gid) && _headerTempSnapshot[gid] != null) {
        headerDest = _headerTempSnapshot[gid];
      }
      const destCell = isCopy
        ? `<div class="op-cell" data-col="dest" style="padding-right:12px"><input type="text" class="form-input copy-dest-input file-seq-dest" data-seq-key="${escapeHtml(g.key)}" data-idx="G-${escapeHtml(g.key)}" ${ghAttr} data-gid="${escapeHtml(gid)}" value="${escapeHtml(headerDest)}" autocomplete="off" spellcheck="false" placeholder="${i18n.t('file.destPlaceholder')}"></div>`
        : `<div class="op-cell" data-col="dest" style="color:var(--danger);font-size:12px">${i18n.t('file.removeLabel')}</div>`;
      // Group-level exact toggle (only if the group has @2x files) + fill button.
      const fillBtn = `<button type="button" class="btn btn--secondary btn--sm file-seq-fill-btn" data-seq-key="${escapeHtml(g.key)}" title="${escapeHtml(i18n.t('file.fillAllTitle'))}" data-full="${escapeHtml(i18n.t('file.fillAll'))}" style="padding:4px 6px;flex:0 0 auto;white-space:nowrap;margin-left:auto">${i18n.t('file.fillAll')}</button>`;
      // Group-level exact toggle: enabled only when the group has @2x files;
      // otherwise a dimmed, disabled toggle (not empty) — matches member rows.
      const exactToggle = `<label class="toggle${groupHas2x ? '' : ' is-disabled'}" style="flex:0 0 auto">
          <input type="checkbox" class="file-seq-exact-toggle" data-seq-key="${escapeHtml(g.key)}" ${ghAttr} ${(groupHas2x && headerExact) ? 'checked' : ''}${groupHas2x ? '' : ' disabled'}>
          <span class="toggle__slider"></span>
        </label>`;
      const exactCell = `<div class="op-cell" data-col="exact"><div style="display:flex;align-items:center;gap:8px;flex-wrap:nowrap">
          ${exactToggle}
          ${fillBtn}
        </div></div>`;
      const rows = [
        `<div class="op-row file-op-row file-seq-group${expanded ? ' file-seq-group--expanded' : ''}" data-seq-key="${escapeHtml(g.key)}" data-idx="G-${escapeHtml(g.key)}" ${rangeAttr} ${gidAttr}>
          <div class="op-cell" data-col="action"><span class="tag ${tagCls}" style="cursor:pointer">${i18n.t(tagKey)}</span></div>
          <div class="op-cell" data-col="file"><span style="display:flex;align-items:center;gap:6px;width:100%">${isCopy ? `<span class="file-thumb file-seq-resrc" data-group-resrc="${escapeHtml(gid)}" data-path="${escapeHtml(first.source || '')}" title="${escapeHtml(i18n.t('file.resrcGroupTitle'))}" style="display:inline-flex;align-items:center;gap:6px;flex:0 1 auto;min-width:0">${thumbHtmlFor(first.source || '', label)}</span>` : `<span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:0 1 auto;min-width:0">${escapeHtml(label)}</span>`}<span style="color:var(--text-muted);flex:0 0 auto;margin-right:-12px">(${members.length})</span></span></div>
          ${destCell}
          ${exactCell}
        </div>`,
        ...members.map((op, k) => renderRow(op, g.range[0] + k, gid))
      ];
      return rows.join('');
    };

    return `
      <div class="files-body-table">
        <div class="table-wrap">
          <div class="op-grid op-grid--filecopy">
            ${plan.length > 0 ? `<div class="op-row op-row--head">
              <div class="op-cell op-cell--head" data-col="action" style="white-space:nowrap">${i18n.t('file.colAction')}</div>
              <div class="op-cell op-cell--head" data-col="file">${i18n.t('file.colFile')}</div>
              <div class="op-cell op-cell--head" data-col="dest" title="${escapeHtml(i18n.t('file.colDestTitle'))}">${i18n.t('file.colDest')}</div>
              <div class="op-cell op-cell--head" data-col="exact" title="${escapeHtml(i18n.t('file.colExactTitle'))}" style="white-space:nowrap">${i18n.t('file.colExact')}</div>
            </div>` : ''}
            ${plan.map(p => p.type === 'group' ? renderGroup(p) : renderRow(fileOps[p.i], p.i, null)).join('')}
          </div>
        </div>
      </div>
    `;
  }

  const IMG_EXTS = new Set(['.png', '.jpg', '.jpeg', '.gif', '.bmp', '.webp']);
  // rawPath (the value stored in data-path) → data URL. Cached so re-renders
  // (add/delete/save) render the image synchronously instead of flashing the
  // file-icon placeholder first.
  const thumbCache = OpTable.createLruMap(80);

  // Shared thumbnail loader (OpTable.createThumbLoader): owns the cache + the
  // synchronous htmlFor + the async load invariant (DOM-state skip + cache
  // rehydrate) so same-source previews can't be lost the way a per-editor fill
  // loop could drift. Editors pass their own img/placeholder markup for style.
  const thumbLoader = OpTable.createThumbLoader({
    cache: thumbCache,
    isImage: (raw) => isImagePath(raw),
    skinPath: () => skinPath(),
    imgHtml: (dataUrl) => `<img src="${dataUrl}" title="${i18n.t('file.clickToChange')}" style="width:28px;height:28px;object-fit:cover;border-radius:3px;border:1px solid var(--border);background:var(--bg-primary);flex-shrink:0">`,
    placeholderHtml: () => `<span class="file-thumb__icon" title="${i18n.t('file.clickToChange')}">${Icons.use('file')}</span>`,
  });

  // Build the inner markup for a file cell: cached <img> if available, else a
  // file-icon placeholder (loadThumbnails fills it in async on first load).
  // Delete rows (no source / not an image) render a bare label with no icon.
  // Audio rows (copy OR delete) render [music icon] + a waveform wrapper + the
  // filename. The wrapper is an empty skeleton here (reserves the fixed-width
  // slot so layout is stable); the async enhanceAudioRows pass downgrades the
  // row to the file icon if the file is missing, otherwise decodes the waveform
  // and mounts a <canvas> + duration inside/after it.
  function thumbHtmlFor(rawPath, label, isDelete) {
    if (isAudioPath(rawPath)) {
      return `<span class="file-thumb__icon file-thumb__icon--audio" title="${i18n.t('file.clickToChange')}">${Icons.use('music')}</span><span class="file-audio-wave"></span><span class="file-thumb__name" title="${escapeHtml(rawPath)}">${escapeHtml(label || '')}</span>`;
    }
    if (isDelete) {
      return `<span class="file-thumb__icon" title="${i18n.t('file.clickToChange')}">${Icons.use('file')}</span><span class="file-thumb__name" title="${escapeHtml(rawPath)}">${escapeHtml(label || '')}</span>`;
    }
    return thumbLoader.htmlFor(rawPath, label);
  }

  function pathBasename(p) {
    return OpTable.pathBasename(p);
  }

  function isImagePath(p) {
    const ext = p.slice(p.lastIndexOf('.')).toLowerCase();
    return IMG_EXTS.has(ext);
  }

  async function loadThumbnails() {
    // Delegated to the shared loader (OpTable.createThumbLoader): DOM-state
    // skip + cache-rehydrate invariant, shared with the tint editor so the
    // same-source-preview-loss class of bugs can't recur from drift. Query the
    // whole document so all file rows + group sub-rows are covered.
    await thumbLoader.load(document);
  }

  function escapeHtml(str) {
    return OpTable.escapeHtml(str);
  }

  // Return the currently-selected file-copy + file-delete rows as plain
  // objects (deep-cloned), split by _type. Selection indices map into the
  // unified currentFileOps view-model. No anchor fallback (empty = empty).
  function getSelectedActions() {
    const set = sel ? sel.getSelected() : new Set();
    if (set.size === 0) return { fileCopies: [], fileDeletes: [] };
    const ops = currentFileOps ? [...currentFileOps] : buildFileOps();
    const fileCopies = [], fileDeletes = [];
    for (const i of [...set].sort((a, b) => a - b)) {
      const op = ops[i];
      if (!op) continue;
      if (op._type === 'copy') fileCopies.push({ source: op.source, destination: op.destination, exact: !!op.exact });
      else if (op._type === 'delete') fileDeletes.push({ path: op.path, exact: !!op.exact });
    }
    return JSON.parse(JSON.stringify({ fileCopies, fileDeletes }));
  }

  // Select every row touched by a paste (appended + overwrite-replaced), called
  // by PresetEditor.pasteActions after render. copyIdx/deleteIdx are positions
  // WITHIN the copies/deletes arrays; the flat view is copies-then-deletes, so
  // copy idx maps 1:1 and delete idx is offset by the copies region length.
  function selectAdded({ copyIdx, deleteIdx }) {
    if (!sel) return;
    const copiesTotal = (getCopies ? getCopies() : []).length;
    const ns = new Set();
    let anchor = -1;
    for (const i of (copyIdx || [])) { if (i >= 0 && i < copiesTotal) { ns.add(i); if (anchor < 0) anchor = i; } }
    for (const i of (deleteIdx || [])) { const f = copiesTotal + i; ns.add(f); if (anchor < 0) anchor = f; }
    if (anchor < 0) return;
    sel.setSelected(ns, anchor);
  }

  window.FileCopyEditor = { init, render, layoutColumns: adjustFillButtons, getSelectedActions, selectAdded, hasSelection: () => !!(sel && sel.getSelected().size > 0), clearSelection: () => sel && sel.clearSelection(), invalidateCache: () => { thumbCache.clear(); audioExistsCache.clear(); clearAudioElCache(); waveformCache.clear(); } };
})();
