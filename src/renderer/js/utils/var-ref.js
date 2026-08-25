// Color-variable reference helpers — the JS half of the `var:<kind>:<name>`
// contract. The Rust mirror lives in preset_manager::parse_var_ref (same regex,
// same three kinds). This is a wire-format contract between frontend and
// backend, NOT duplicated logic (see memory: no-duplicate-frontend-backend-logic).
//
// A color field stores either a literal ("R,G,B" / "R,G,B,A") or a reference
// ("var:rgb:name" / "var:rgba:name" / "var:tint:name"). The backend resolves
// references to literals at apply time.
(function () {
  // kinds the backend accepts (preset_manager::parse_var_ref must match this set).
  const VAR_KINDS = ['rgb', 'rgba', 'tint'];

  // `^var:([a-z]+):(.+)$` — name may contain any char (slashes, spaces, dots).
  // The kind must be one of the three known kinds; anything else is treated as a
  // literal (not a ref), matching the Rust side which returns None for unknown kinds.
  const VAR_REF_RE = /^var:([a-z]+):(.+)$/;

  /** Parse a stored value into {kind, name}, or null if it's a literal. */
  function parseVarRef(stored) {
    if (typeof stored !== 'string') return null;
    const m = stored.match(VAR_REF_RE);
    if (!m) return null;
    if (!VAR_KINDS.includes(m[1])) return null;
    if (!m[2]) return null; // empty name — treat as literal (Rust rejects too)
    return { kind: m[1], name: m[2] };
  }

  /** True if the stored value is a variable reference of any kind. */
  function isVarRef(stored) {
    return parseVarRef(stored) !== null;
  }

  /** Format a (kind, name) pair into the `var:<kind>:<name>` storage form. */
  function formatVarRef(kind, name) {
    return `var:${kind}:${name}`;
  }

  window.VarRef = { VAR_KINDS, VAR_REF_RE, parseVarRef, isVarRef, formatVarRef };
})();
