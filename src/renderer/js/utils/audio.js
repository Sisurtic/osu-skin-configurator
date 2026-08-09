// Central audio manager. Owns the in-memory volume (0-100) + muted state and
// applies it to every audio playback site in the app:
//   - HTMLAudioElement singletons (apply chimes) via registerHtmlAudio()
//   - Web Audio API graphs (heartbeat, hitsound preview) via masterGain(ctx)
//
// Web Audio sites connect their source through the GainNode this returns
// instead of straight to ctx.destination, so a single volume knob scales them
// all. Each AudioContext gets its OWN gain node: file-copy-editor closes +
// nulls its context on cache invalidation, so we key the cache by context
// (WeakMap) — a closed context's entry is GC'd, and the next fresh context
// builds a fresh gain at the current effective volume.
//
// Muting preserves the stored volume (effective output becomes 0 while muted,
// restored on unmute) — callers persist volume + muted separately.
(function () {
  const DEFAULT_VOLUME = 70;

  let volume = DEFAULT_VOLUME;
  let muted = false;

  // GainNodes keyed by AudioContext. WeakMap so a closed/dropped context's
  // entry doesn't leak (file-copy-editor recreates its context on invalidate).
  const gainByCtx = new WeakMap();
  // Parallel strong set so applyAll() can iterate gains. An entry whose context
  // was later closed throws on .value= — applyAll swallows that.
  const gainNodes = new Set();
  const htmlEls = new Set();

  function clamp100(v) {
    v = Number(v);
    if (!isFinite(v)) v = DEFAULT_VOLUME;
    if (v < 0) v = 0;
    if (v > 100) v = 100;
    return Math.round(v);
  }

  function effectiveVolume() {
    return muted ? 0 : volume;
  }

  // Push the current effective volume to every registered HTMLAudioElement and
  // GainNode. HTMLAudioElement.volume is 0..1; GainNode.gain.value is 0..1.
  function applyAll() {
    const lvl = effectiveVolume() / 100;
    for (const el of htmlEls) {
      try { el.volume = lvl; el.muted = muted; } catch (_) { /* inert element */ }
    }
    for (const g of gainNodes) {
      try { g.gain.value = lvl; } catch (_) { /* closed-context gain */ }
    }
  }

  window.AudioMgr = {
    init(v, m) {
      volume = clamp100(v);
      muted = !!m;
      applyAll();
    },
    getVolume() { return volume; },
    getMuted() { return muted; },
    getEffectiveVolume() { return effectiveVolume(); },

    // Returns the 4-state icon stage: 0 (silent), 1 (low), 2 (med), 3 (full).
    stage() {
      const e = effectiveVolume();
      if (e === 0) return 0;
      if (e <= 33) return 1;
      if (e <= 66) return 2;
      return 3;
    },

    setVolume(v) {
      volume = clamp100(v);
      // Dragging above 0 is an explicit "make sound" gesture — unmute.
      if (volume > 0 && muted) muted = false;
      applyAll();
    },
    setMuted(m) {
      muted = !!m;
      applyAll();
    },
    toggleMuted() {
      muted = !muted;
      applyAll();
      return muted;
    },

    // Register an HTMLAudioElement whose volume should track the knob
    // (e.g. the pre-warmed apply-chime elements). Idempotent.
    registerHtmlAudio(el) {
      if (el) {
        htmlEls.add(el);
        const lvl = effectiveVolume() / 100;
        try { el.volume = lvl; el.muted = muted; } catch (_) { /* ignore */ }
      }
    },

    // Web Audio sites call this instead of ctx.destination:
    //   src.connect(AudioMgr.masterGain(ctx))
    // Lazily creates + caches one GainNode per context, pre-seeded to the
    // current effective volume.
    masterGain(ctx) {
      if (!ctx) return null;
      let g = gainByCtx.get(ctx);
      if (!g) {
        try {
          g = ctx.createGain();
          g.gain.value = effectiveVolume() / 100;
          g.connect(ctx.destination);
          gainByCtx.set(ctx, g);
          gainNodes.add(g);
        } catch (_) {
          g = null;
        }
      }
      return g;
    },
  };
})();
