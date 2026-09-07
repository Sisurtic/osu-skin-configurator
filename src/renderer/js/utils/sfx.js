// Sound effects (SFX). Plays named sounds for UI interactions AND app events
// (clicks, tab switches, check on/off, dropdown open/close/select, sliders,
// list selection, drag start/end, modal open/close, apply chimes, the logo
// heartbeat, etc.).
//
// This module is a CONSUMER of AudioMgr — it never touches gain directly. Every
// sound routes through AudioMgr.masterGain(ctx), so the global volume knob and
// mute apply automatically.
//
// Playback uses Web Audio (decodeAudioData + a fresh AudioBufferSourceNode per
// play). Clips decode once into a cached AudioBuffer; each play mints a new
// source so rapid re-triggers overlap freely instead of cutting each other.
//
// Entry model: every sound is ONE named entry in SOUNDS — "write a name, play
// it". An entry declares its source with keys:
//   file — bundled file under assets/audio/ (the baseline)
//   skin — optional; a basename with no extension (resolveFromSkin probes
//          .wav > .mp3 > .ogg in the active skin). When present, the skin
//          source is PREFERRED; `file` is the fallback when the skin has none.
// So { file } = bundled only, { skin, file } = skin-preferred with bundled
// fallback, { skin } = skin only (silent if the skin lacks it).
(function () {
  // Each entry declares file (bundled) and/or skin (skin basename, no
  // extension; resolved per active skin, preferred over file when present).
  // Missing sources degrade to a silent no-op (one warning per file on first
  // failed decode, never per play). throttle is the per-sound minimum interval
  // (ms); 0 = no throttle (discrete human-paced actions).
  const SOUNDS = {
    // ── bundled sources ──
    'dropdown-open':  { file: 'menu-open.wav',              throttle: 0 },
    'dropdown-close': { file: 'menu-close.wav',             throttle: 0 },
    // Text-input focus/blur — same clips as the dropdown pair (an input taking
    // focus "opens" an editing surface, blurring "closes" it). Fired by the
    // delegated focusin/focusout listener below, so every text field in the
    // app is covered from one place.
    'input-focus':    { file: 'menu-open.wav',              throttle: 0 },
    'input-blur':     { file: 'menu-close.wav',             throttle: 0 },
    'dropdown-select':{ file: 'menu-open-select.wav',       throttle: 0 },
    'modal-open':     { file: 'metadata-wedge-pop-in.wav',  throttle: 0 },
    'modal-close':    { file: 'metadata-wedge-pop-out.wav', throttle: 0 },
    'notify-success': { file: 'notification-done.wav',      throttle: 0 },
    'notify-error':   { file: 'notification-error.wav',     throttle: 0 },
    'notify-default': { file: 'notification-default.wav',   throttle: 0 },
    // ── skin-preferred (skin source first, else bundled fallback) ──
    'heartbeat':      { file: 'osu-logo-heartbeat.wav',     throttle: 0,    skin: 'heartbeat' },
    'tick':           { file: 'notch-tick.wav',             throttle: 30,   skin: 'sliderbar' },
    'tab':            { file: 'tabselect-select.wav',       throttle: 0,    skin: 'click-short-confirm' },
    'check-on':       { file: 'check-on.wav',               throttle: 0,    skin: 'check-on' },
    'check-off':      { file: 'check-off.wav',              throttle: 0,    skin: 'check-off' },
    'group-open':     { file: 'dropdown-open.wav',          throttle: 0,    skin: 'check-on' },
    'group-close':    { file: 'dropdown-close.wav',         throttle: 0,    skin: 'check-off' },
    'btn-click':      { file: 'select-expand.wav',          throttle: 0,    skin: 'select-expand' },
    'group-click':    { file: 'select-difficulty.wav',      throttle: 0,    skin: 'select-difficulty' },
    'hover-btn':      { file: 'toolbar-hover.wav',          throttle: 30,   skin: 'pause-hover' },
    'hover-list':     { file: 'default-hover.wav',          throttle: 30,   skin: 'menuclick'  }
  };
  const ASSET_DIR = 'assets/audio/';

  let ctx = null;                  // lazy shared AudioContext
  const buffers = new Map();       // name -> decoded AudioBuffer
  const decoding = new Map();      // name -> in-flight decode Promise
  const failed = new Set();        // names whose source couldn't be decoded
  const lastPlayed = new Map();    // name -> last play timestamp (throttle)
  let enabled = true;              // master kill, separate from AudioMgr mute

  // Probe the active skin dir for <basename>.{wav,mp3,ogg} in priority order,
  // returning an asset: URL for the first that exists, or null. Used by every
  // entry with a `skin` key (resolveUrl prefers it over `file`).
  async function resolveFromSkin(basename) {
    const convert = window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.convertFileSrc;
    const skin = state.get('selectedSkin');
    if (!skin || !convert) return null;
    try {
      const sp = await api.getSkinPath(skin);
      if (!sp || !sp.success || !sp.data) return null;
      const dir = sp.data.replace(/\\/g, '/').replace(/\/$/, '');
      for (const ext of ['.wav', '.mp3', '.ogg']) {
        const abs = dir + '/' + basename + ext;
        const r = await tauriAPI.fileExists(abs);
        if (r && r.success && r.data) return convert(abs);
      }
    } catch (_) { /* fall through to null */ }
    return null;
  }

  function audioCtx() {
    if (!ctx) {
      const Ctor = window.AudioContext || window.webkitAudioContext;
      if (Ctor) ctx = new Ctor();
    }
    return ctx;
  }

  // Where does name's audio come from? An entry may declare:
  //   skin — probe the active skin (preferred when present)
  //   file — bundled fallback (assets/audio/)
  // skin wins if it resolves; otherwise file; otherwise null (silent no-op).
  async function resolveUrl(name) {
    const def = SOUNDS[name];
    if (!def) return null;
    if (def.skin) {
      const skinUrl = await resolveFromSkin(def.skin);
      if (skinUrl) return skinUrl;
    }
    if (def.file) return ASSET_DIR + def.file;
    return null;
  }

  // Fetch + decode a named sound once, cache the buffer. Deduped so concurrent
  // callers share one decode. A failure is recorded so we don't retry every play.
  async function loadBuffer(name) {
    if (buffers.has(name)) return buffers.get(name);
    if (failed.has(name)) return null;
    if (decoding.has(name)) return decoding.get(name);
    const p = (async () => {
      const c = audioCtx();
      if (!c) return null;
      const url = await resolveUrl(name);
      if (!url) { failed.add(name); return null; }
      try {
        // Same fetch path as file-copy-editor's decodeWaveform (proven to load
        // asset: URLs). No cache option — it can mis-handle asset.localhost.
        const resp = await fetch(url);
        if (!resp.ok) throw new Error('fetch status ' + resp.status);
        const raw = await resp.arrayBuffer();
        const buf = await c.decodeAudioData(raw);
        buffers.set(name, buf);
        return buf;
      } catch (e) {
        console.warn('[sfx] could not load', url, e && e.message ? e.message : e);
        failed.add(name);
        return null;
      } finally {
        decoding.delete(name);
      }
    })();
    decoding.set(name, p);
    return p;
  }

  function play(name, opts) {
    opts = opts || {};
    if (!enabled) return;
    // bypassMute plays through a one-shot gain straight to destination, so it
    // survives the masterGain being zeroed (e.g. the check-off right before a
    // synchronous mute). Still scales by effective volume for loudness parity.
    if (!opts.bypassMute && AudioMgr.getEffectiveVolume() === 0) return;
    const def = SOUNDS[name];
    if (!def) return;

    // Throttle: drop plays inside the min interval. Keeps slider drags / held
    // arrow keys from becoming machine-gun noise. Call sites stay dumb.
    if (def.throttle > 0) {
      const now = (typeof performance !== 'undefined' && performance.now) ? performance.now() : Date.now();
      const last = lastPlayed.get(name) || 0;
      if (now - last < def.throttle) return;
      lastPlayed.set(name, now);
    }

    const c = audioCtx();
    if (!c) return;
    // Every SFX trigger is a user gesture, so resume unlocks the context.
    if (c.state === 'suspended') { try { c.resume(); } catch (_) { /* ignore */ } }

    const buf = buffers.get(name);
    if (buf) {
      playBuffer(c, buf, opts);
    } else if (!failed.has(name)) {
      // First play kicks off the decode; once ready it won't be silent next time.
      loadBuffer(name).then(b => { if (b) playBuffer(c, b, opts); });
    }
  }

  function playBuffer(c, buf, opts) {
    try {
      const src = c.createBufferSource();
      src.buffer = buf;
      let dest;
      if (opts && opts.bypassMute) {
        // One-shot gain straight to destination — immune to the muted
        // masterGain, but still scaled to the current volume for loudness.
        const g = c.createGain();
        g.gain.value = AudioMgr.getEffectiveVolume() / 100;
        g.connect(c.destination);
        dest = g;
      } else {
        // Route through AudioMgr so the global volume/mute apply.
        dest = AudioMgr.masterGain(c) || c.destination;
      }
      src.connect(dest);
      src.start();
    } catch (_) { /* inert */ }
  }

  function preload(name) {
    if (name == null) { Object.keys(SOUNDS).forEach(preload); return; }
    if (SOUNDS[name]) loadBuffer(name);
  }

  function setEnabled(v) { enabled = !!v; }

  // Clear the decode cache so sources are re-resolved. name omitted = drop every
  // buffer. Entries with a `skin` key must be invalidated when the skin changes
  // (their resolved URL depends on the active skin); pure-file entries don't.
  function invalidate(name) {
    if (name == null) {
      buffers.clear();
      failed.clear();
      decoding.clear();
    } else {
      buffers.delete(name);
      failed.delete(name);
      decoding.delete(name);
    }
  }

  // ── Delegated listeners (cover every .btn click + .toggle change from one
  // place each, instead of editing ~15 call sites) ──
  // Capture phase so we fire before any handler that calls stopImmediatePropagation.
  // Skip the generic click sound for triggers that play their OWN open sound, so
  // opening a dropdown/modal doesn't stack btn-click + open sound:
  //   dropdown triggers (#btn-lang, #btn-volume, .dd-trigger) → dropdown-open
  //   modal triggers (#btn-settings, #btn-apply-preset) → modal-open
  document.addEventListener('click', (e) => {
    if (!e.target.closest) return;
    const btn = e.target.closest('.btn, .dd-trigger');
    if (!btn) return;
    if (btn.id === 'btn-lang' || btn.id === 'btn-volume'
        || btn.id === 'btn-settings' || btn.id === 'btn-apply-preset'
        || btn.id === 'btn-vars'
        || btn.classList.contains('dd-trigger')) return;
    play('btn-click');
  }, true);
  // `change` fires once per toggle interaction (not `input`), and never for
  // programmatic .checked assignment — so state restores stay silent. The
  // checked state picks the on/off variant. The app's toggle switches are
  // <label class="toggle"><input type="checkbox" ...> — the .toggle class is on
  // the LABEL, not the input, so we match the input by its label ancestor.
  document.addEventListener('change', (e) => {
    if (e.target && e.target.matches && e.target.matches('input[type="checkbox"]')
        && e.target.closest && e.target.closest('label.toggle')) {
      play(e.target.checked ? 'check-on' : 'check-off');
    }
  }, false);
  // Hover sounds — mouseover bubbles (unlike mouseenter), so one delegated
  // listener covers every button / list item without per-element wiring. To
  // avoid re-triggering when the pointer crosses CHILD elements inside the same
  // button/row, we track the last matched element and only play on a real enter
  // of a DIFFERENT element. mouseout clears that tracker when the pointer
  // LEAVES a matched element, so leaving a button and re-entering it plays again
  // (without the clear, lastHover would still point at the button and the
  // re-enter would be deduped away). The 60ms throttle is a backstop for sweeps.
  //
  // GESTURE GATE: mouseover is NOT a user-activation event, so before the first
  // real gesture the AudioContext is still suspended and c.resume() is a no-op —
  // the first hover would decode fine but play silently. We wait for one
  // pointerdown (a true activation) before allowing hover sounds; by then the
  // context is unlocked and every hover is audible.
  const HOVER_SEL = '.btn, .skin-item, .preset-tree__item, .preset-tree__group-header, .preset-group__item, .preset-group__header, .dd-menu__item, .lang-switch__item';
  let lastHover = null;
  let lastClickAt = 0;           // timestamp of the most recent click (document-wide)
  const POST_CLICK_HOVER_MS = 150; // suppress hover replays in this window after a click
  let hoverUnlocked = false;
  window.addEventListener('pointerdown', () => { hoverUnlocked = true; }, { once: true, capture: true });
  // Stamp clicks so the mouseover handler can tell a synthetic re-entry (from a
  // click-triggered re-render that replaced the hovered node) apart from a real
  // mouse move. Capture phase so we see the click before component handlers.
  document.addEventListener('click', () => {
    lastClickAt = (typeof performance !== 'undefined' && performance.now) ? performance.now() : Date.now();
  }, true);
  // contextmenu (right-click) doesn't fire a `click` event, but it can trigger a
  // re-render (e.g. right-click a preset group to expand/collapse) whose fresh
  // node under the pointer emits a synthetic mouseover. Without stamping here,
  // that mouseover would pass the POST_CLICK_HOVER_MS gate and replay a hover
  // sound on top of the action's own sound.
  document.addEventListener('contextmenu', () => {
    lastClickAt = (typeof performance !== 'undefined' && performance.now) ? performance.now() : Date.now();
  }, true);
  document.addEventListener('mouseover', (e) => {
    if (!hoverUnlocked || !e.target.closest) return;
    const hit = e.target.closest(HOVER_SEL);
    if (!hit || hit === lastHover) return;
    // A click that re-renders the hovered element (e.g. selecting a preset row
    // rebuilds the list) mints a fresh DOM node under the pointer, so the
    // synthetic mouseover that follows has hit !== lastHover even though the
    // pointer never moved away. If this fires right after a click, treat it as
    // a re-render re-entry: adopt the new node but don't replay the sound.
    const now = (typeof performance !== 'undefined' && performance.now) ? performance.now() : Date.now();
    const afterClick = (now - lastClickAt) < POST_CLICK_HOVER_MS;
    lastHover = hit;
    if (afterClick) return;
    if (hit.classList.contains('btn')) play('hover-btn');
    else play('hover-list');
  }, false);
  // Clear the tracker when the pointer leaves a matched element (relatedTarget
  // is where the pointer is headed; if it's outside the element, we've left).
  // This is what lets leave→re-enter the same button replay the hover sound.
  document.addEventListener('mouseout', (e) => {
    if (!lastHover) return;
    const leaving = e.target.closest && e.target.closest(HOVER_SEL);
    if (leaving && !(e.relatedTarget && leaving.contains(e.relatedTarget))) {
      lastHover = null;
    }
  }, false);

  // Text-input focus/blur sounds — delegated focusin/focusout cover every text
  // field (form inputs, number inputs, textareas, inline rename/add fields)
  // from one place, including PROGRAMMATIC focus (rename autofocus) since
  // focusin fires for .focus() too. Checkboxes/radios/ranges/files are not
  // text entry and are excluded; <select>s have their own dropdown sounds.
  // focusout fires even when the element is removed mid-blur (relatedTarget
  // null) — exactly the "input vanished" cancel case we still want to hear.
  const TEXT_INPUT_SEL = 'input:not([type="checkbox"]):not([type="radio"]):not([type="range"]):not([type="file"]):not([type="hidden"]), textarea';
  document.addEventListener('focusin', (e) => {
    if (e.target && e.target.matches && e.target.matches(TEXT_INPUT_SEL)) {
      play('input-focus');
    }
  }, true);
  document.addEventListener('focusout', (e) => {
    if (e.target && e.target.matches && e.target.matches(TEXT_INPUT_SEL)) {
      play('input-blur');
    }
  }, true);

  window.Sfx = { play, preload, setEnabled, invalidate, resolveFromSkin };

  // Entries with a `skin` key depend on the active skin — drop their decoded
  // buffers (and failure marks) on switch so they re-resolve against the new
  // skin. Pure-file entries are unaffected (their URLs don't change).
  // NOTE: `state` is the module-global from state.js (a top-level const, NOT on
  // window) — reference it bare, like resolveFromSkin does, not as window.state.
  if (typeof state !== 'undefined' && state && typeof state.on === 'function') {
    state.on('selectedSkin', () => {
      for (const n of Object.keys(SOUNDS)) if (SOUNDS[n].skin) invalidate(n);
    });
  }
})();
