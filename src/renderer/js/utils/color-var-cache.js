// Per-skin color-variable cache. The three color editors (ini/tint/layer) and
// the toolbar/picker managers all need the resolved values of `var:` references
// to render swatches and populate the variable-mode picker. Rather than each
// site issuing its own IPC fetch (and drifting on staleness), this module owns
// ONE cache per skin, invalidated by any CRUD path.
//
// Invalidation contract: anything that calls api.upsertColorVar / renameColorVar
// / deleteColorVar MUST call ColorVarCache.invalidate(skin) afterward (or use the
// wrapped helpers below). Reads are async; callers re-render on resolve.
(function () {
  // skinName → Map<"kind:name", ColorVar>
  const cache = new Map();
  // skinName → in-flight Promise (dedupes concurrent loads of the same skin)
  const loading = new Map();
  // skinName → Set<listener>. Fired after any CRUD (wrapped helpers below) so
  // the use-mode preview panel + any open editor swatches can repaint live.
  const listeners = new Map();

  /** Subscribe to "vars changed for skin" notifications. Returns an unsubscribe
   *  fn. Listeners are called AFTER the cache is invalidated, so a getMap() call
   *  inside the handler re-fetches the fresh data. */
  function subscribe(skin, fn) {
    if (!skin || typeof fn !== 'function') return () => {};
    if (!listeners.has(skin)) listeners.set(skin, new Set());
    listeners.get(skin).add(fn);
    return () => { const s = listeners.get(skin); if (s) { s.delete(fn); if (!s.size) listeners.delete(skin); } };
  }
  function _notify(skin, info) {
    const s = listeners.get(skin);
    if (s) for (const fn of s) { try { fn(info); } catch (_) { /* listener fault must not break CRUD */ } }
  }

  async function _load(skin) {
    if (!skin) return new Map();
    // `api` is the bare top-level const from api.js (NOT window.api — that's
    // undefined; a plain <script> const isn't attached to window). Same gotcha
    // as `state`. See memory: state-is-bare-const-not-window.
    const res = await api.listColorVars(skin);
    const vars = (res && res.success && Array.isArray(res.data)) ? res.data : [];
    const m = new Map();
    for (const v of vars) m.set(`${v.kind}:${v.name}`, v);
    return m;
  }

  /** Ensure the cache for `skin` is populated; returns the Map. Dedupes
   *  concurrent callers. Never throws — returns an empty Map on failure. */
  async function getMap(skin) {
    if (!skin) return new Map();
    if (cache.has(skin)) return cache.get(skin);
    if (loading.has(skin)) return loading.get(skin);
    const p = _load(skin).then(m => { cache.set(skin, m); loading.delete(skin); return m; })
      .catch(() => { loading.delete(skin); return new Map(); });
    loading.set(skin, p);
    return p;
  }

  /** Force the next getMap to re-fetch (call after any CRUD on this skin's vars). */
  function invalidate(skin) {
    if (!skin) { cache.clear(); loading.clear(); return; }
    cache.delete(skin);
  }

  /** Live-preview a var VALUE change without persisting: mutate the cached
   *  entry in place and notify — no IPC, no invalidation. This is the var-mode
   *  equivalent of a direct color picker's per-tick local write: referencing
   *  previews repaint instantly via the subscribe listeners while the caller
   *  trails the real upsert behind a debounce/throttle. The previewed value is
   *  in-memory only: the caller MUST still flush the persisted upsert (which
   *  invalidates + re-notifies) when edits settle. */
  function previewValue(skin, kind, name, value) {
    const m = cache.get(skin);
    if (!m) return;
    const v = m.get(`${kind}:${name}`);
    if (!v || v.value === value) return;
    v.value = value;
    _notify(skin);
  }

  /** Look up a single resolved ColorVar for a `var:<kind>:<name>` reference,
   *  or null. Waits for the cache to load. */
  async function resolve(skin, stored) {
    const ref = window.VarRef.parseVarRef(stored);
    if (!ref) return null;
    const m = await getMap(skin);
    return m.get(`${ref.kind}:${ref.name}`) || null;
  }

  /** Synchronous lookup against the currently-cached map (no fetch). Returns
   *  null if the cache isn't loaded yet OR the ref is missing. Use in render
   *  paths after getMap has warmed the cache; pair with an async refresh. */
  function resolveSync(skin, stored) {
    const ref = window.VarRef.parseVarRef(stored);
    if (!ref) return null;
    const m = cache.get(skin);
    if (!m) return null;
    return m.get(`${ref.kind}:${ref.name}`) || null;
  }

  /** List vars of one kind (for the picker variable-mode view). Returns []. */
  async function list(skin, kind) {
    const m = await getMap(skin);
    if (!kind) return [...m.values()];
    return [...m.values()].filter(v => v.kind === kind);
  }

  /** Wrapped CRUD helpers: do the IPC call, then invalidate, so callers don't
   *  have to remember the invalidation step. */
  async function upsert(skin, v) {
    const r = await api.upsertColorVar(skin, v);
    // Refresh the cached entry IN PLACE instead of invalidate() dropping the
    // whole map: value editors flush an upsert every 150ms mid-drag, and the
    // dropped map opened a cold-cache window where a concurrently scheduled
    // repaint resolved the `var:` ref to nothing (the raw ref renders black —
    // the mid-drag black flash). The payload we just persisted IS the freshest
    // state, so writing it back keeps every reader hot; a missing map still
    // lazily loads on next getMap.
    const m = cache.get(skin);
    if (m) m.set(`${v.kind}:${v.name}`, v);
    _notify(skin);
    return r;
  }
  async function rename(skin, kind, oldName, newName) {
    const r = await api.renameColorVar(skin, kind, oldName, newName);
    invalidate(skin);
    // Payload: editors rewrite their IN-MEMORY action refs (old → new) so a
    // later save doesn't overwrite the backend's blob rewrite with stale refs.
    _notify(skin, { type: 'rename', kind, oldName, newName });
    return r;
  }
  async function remove(skin, id) {
    const r = await api.deleteColorVar(skin, id);
    invalidate(skin);
    _notify(skin);
    return r;
  }

  window.ColorVarCache = { getMap, invalidate, resolve, resolveSync, list, upsert, rename, remove, previewValue, subscribe };
})();
