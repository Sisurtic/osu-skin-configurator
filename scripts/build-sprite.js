// Merge every icon source file in src/renderer/assets/icons/*.svg into a single
// inline <symbol> sprite inside src/renderer/index.html.
//
// Why a build step: the app is static-served via Tauri (no bundler, no dev
// server). An inline sprite is the only reliable way to serve <use>-referenced
// icons in WebView2 — cross-file <use> loses currentColor through the shadow
// boundary, and runtime fetch() of assets is blocked under tauri://. Keeping
// each icon as its own .svg file makes them individually viewable/editable;
// this script folds them back into the one inline sprite the runtime needs.
//
// Sanitizing: source .svg files may come straight from Adobe Illustrator (or
// similar), which emits an XML prolog, <style> + class= indirection, hardcoded
// #000000, id="Layer_1", enable-background, etc. The sanitizer normalizes all
// of that to sprite-friendly markup so authors can export-and-drop without
// hand-cleaning: <style> rules are inlined onto elements, AI cruft attributes
// are dropped, and hardcoded black/white resolve to currentColor so icons
// follow the theme. A hand-written minimal .svg passes through unchanged.
//
// Idempotent: if index.html already matches the regenerated sprite, nothing is
// written. The sprite region is delimited by ICON_SPRITE_START / ICON_SPRITE_END
// sentinel comments — anything between them is replaced wholesale on each run,
// so never hand-edit inside the sentinels (edit the source files + re-run).
//
// Usage:
//   node scripts/build-sprite.js         # write the merged sprite into index.html
//   node scripts/build-sprite.js --check  # exit 1 if index.html is out of sync (no writes)
//   node scripts/build-sprite.js --watch  # rebuild whenever an icon source file changes
const fs = require('fs');
const path = require('path');

const root = path.resolve(__dirname, '..');
const ICONS_DIR = path.join(root, 'src/renderer/assets/icons');
const INDEX = path.join(root, 'src/renderer/index.html');
const args = process.argv.slice(2);
const checkOnly = args.includes('--check');
const watch = args.includes('--watch');

// Files in icons/ that are NOT sprite symbols (referenced directly via <img>,
// not through <use>). Add standalone image assets here as needed.
const NON_SPRITE = new Set(['logo.svg']);

const START = '<!-- ICON_SPRITE_START - auto-generated from src/renderer/assets/icons/*.svg';
const END = '<!-- ICON_SPRITE_END -->';

// ── Sanitizer ──
// All regex transforms operate on the raw .svg text. Source files are authored
// by us or exported from Illustrator — controlled, well-formed input — so a
// regex pipeline is appropriate (no DOM parser needed).

// Strip the XML prolog, AI generator comments, and whitespace before <svg>.
function stripHeader(raw) {
  return raw.replace(/^\s*<\?xml[^>]*\?>\s*/i, '')
    .replace(/<!--[\s\S]*?-->\s*/g, '');
}

// Parse a <style> block's ".clsN{prop:val;...}" rules into a map of
// className → { prop: val }. Illustrator writes class names like .st0, .cls-1.
function parseStyles(inner) {
  const rules = {};
  const styleBlock = inner.match(/<style[^>]*>([\s\S]*?)<\/style>/i);
  if (!styleBlock) return { rules, inner: inner.replace(/<style[^>]*>[\s\S]*?<\/style>/gi, '') };
  const body = styleBlock[1];
  let m;
  const ruleRe = /\.([A-Za-z0-9_-]+)\s*\{([^}]*)\}/g;
  while ((m = ruleRe.exec(body)) !== null) {
    const cls = m[1];
    const decls = {};
    m[2].split(';').forEach((d) => {
      const i = d.indexOf(':');
      if (i > 0) decls[d.slice(0, i).trim()] = d.slice(i + 1).trim();
    });
    rules[cls] = decls;
  }
  return { rules, inner: inner.replace(/<style[^>]*>[\s\S]*?<\/style>/gi, '') };
}

// Inline a style map onto every class="..." element, then drop the class attr.
// e.g. class="st0" + {st0:{fill:none,stroke:#000}} → fill="none" stroke="#000".
function inlineClasses(inner, rules) {
  if (Object.keys(rules).length === 0) return inner;
  return inner.replace(/<([a-z]+)([^>]*?)\sclass="([^"]*)"([^>]*)>/gi, (full, tag, pre, clsList, post) => {
    // Illustrator typically uses one class per element; merge if several.
    const merged = {};
    clsList.split(/\s+/).forEach((cls) => {
      const r = rules[cls];
      if (r) Object.assign(merged, r);
    });
    // CSS declarations → attributes. Existing element attributes win over CSS
    // (CSS has lower specificity than inline attrs), so don't overwrite.
    const have = (pre + post).toLowerCase();
    const inlined = Object.entries(merged)
      .filter(([k]) => !new RegExp(`\\b${k}=`).test(have))
      .map(([k, v]) => ` ${k}="${v}"`)
      .join('');
    return `<${tag}${pre}${inlined}${post}>`;
  });
}

// Hardcoded black/white → currentColor so icons follow theme text color.
// Matches #000, #000000, #fff, #ffffff, and the named colors black/white.
function toCurrentColor(text) {
  return text
    .replace(/(fill|stroke)\s*=\s*"(#000(?:000)?|#fff(?:fff)?|black|white)"/gi, '$1="currentColor"');
}

// Infer fill="currentColor" on shapes that don't declare a fill and can't
// inherit one. SVG's default fill is black; AI exports often omit fill on
// solid shapes, so a bare <rect .../> renders black instead of the theme color.
//
// Inheritance rule: if the ROOT <symbol> carries a fill attribute, every shape
// without its own fill inherits it (e.g. outline icons set fill="none" on the
// root and let shapes inherit) — those are left alone. Only when the root has
// NO fill do bare shapes fall through to the SVG default (black), and those get
// fill="currentColor" so they track the theme. A shape's own stroke doesn't
// count as a fill declaration — a stroke-only path with no fill still needs a
// fill to avoid the black default (it just won't be visible behind the stroke).
const PAINT_TAGS = new Set(['path', 'rect', 'circle', 'ellipse', 'line', 'polyline', 'polygon', 'use']);
function inferPaint(attrs, inner) {
  if (/\bfill\s*=/.test(attrs)) return inner; // root fill → shapes inherit it
  return inner.replace(/<([a-zA-Z][\w:-]*)((?:[^>]*?))\/?>/g, (full, tag, attrStr) => {
    if (!PAINT_TAGS.has(tag)) return full;
    if (/\bfill\s*=/.test(attrStr)) return full; // shape declares its own fill
    return `<${tag}${attrStr} fill="currentColor">`;
  });
}

// Remove elements that AI marks as hidden. Illustrator exports hidden layers
// and guide lines as <g display="none">…</g> (after class inlining turns
// .cls{display:none} into a display="none" attribute). These are editor cruft,
// not part of the icon — drop the whole subtree. Self-closing hidden tags
// (<foo ... display="none"/>) are removed too.
//
// Handles nested groups by matching balanced open/close tags: from a
// display="none" opener, scan forward counting same-name open vs close tags
// until balanced, then cut that span.
function stripHidden(inner) {
  // Self-closing hidden elements.
  let out = inner.replace(/<[a-zA-Z][\w:-]*[^>]*\bdisplay\s*=\s*"none"[^>]*\/>/g, '');
  // Paired hidden elements (with possible nested same-name children).
  const openRe = /<([a-zA-Z][\w:-]*)\b[^>]*\bdisplay\s*=\s*"none"[^>]*>/g;
  let guard = 0;
  for (;;) {
    if (++guard > 200) break; // pathological input safety valve
    const m = openRe.exec(out);
    if (!m) break;
    const tag = m[1];
    const start = m.index;
    // Walk forward from after the opener, counting same-name open/close depth.
    let i = start + m[0].length;
    let depth = 1;
    const tagRe = new RegExp(`</?${tag}\\b[^>]*>`, 'g');
    tagRe.lastIndex = i;
    let tm;
    while ((tm = tagRe.exec(out)) !== null) {
      depth += tm[0].startsWith('</') ? -1 : 1;
      if (depth === 0) { i = tm.index + tm[0].length; break; }
    }
    // Cut the hidden element + its subtree. If no closing tag was found, cut
    // just the opener (malformed input — don't eat the rest of the file).
    out = out.slice(0, start) + out.slice(i);
    openRe.lastIndex = start; // re-scan from here (input shortened)
  }
  return out;
}

// Attributes to KEEP on the <svg> (carried onto <symbol>). Everything else
// (id, version, x, y, style, enable-background, xml:space, xmlns:xlink, …) is
// Illustrator noise. xmlns* are stripped separately below.
const KEEP_SVG_ATTRS = new Set(['viewBox', 'fill', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin', 'stroke-miterlimit']);

// Normalize the <svg> opening-tag attributes: keep only presentation attrs,
// drop xmlns*, drop AI editor cruft.
function cleanSvgAttrs(attrStr) {
  const kept = [];
  const re = /([a-zA-Z:][\w:-]*)\s*=\s*"([^"]*)"/g;
  let m;
  while ((m = re.exec(attrStr)) !== null) {
    const name = m[1];
    if (name.startsWith('xmlns')) continue;
    if (KEEP_SVG_ATTRS.has(name)) kept.push(`${name}="${m[2]}"`);
  }
  return kept.join(' ');
}

// Full sanitize pipeline for one .svg file's text. Returns { attrs, inner }.
function sanitize(raw, file) {
  let text = stripHeader(raw);
  const open = text.match(/^<svg\b([^>]*)>/);
  if (!open) throw new Error(`[build-sprite] ${file}: no <svg> opening tag found`);
  let inner = text.slice(open[0].length).replace(/<\/svg>\s*$/, '').trim();
  if (!inner) throw new Error(`[build-sprite] ${file}: empty <svg> body`);
  // Order matters: strip <style> → inline its rules onto elements → drop
  // hidden layers → THEN map hardcoded colors to currentColor. currentColor
  // runs last so it sees post-inline attributes (stroke="#000000" on the
  // path), not just the CSS source (stroke:#000000 inside <style>).
  const { rules, inner: stripped } = parseStyles(inner);
  inner = inlineClasses(stripped, rules);
  inner = stripHidden(inner);
  // Normalize colors on BOTH the <svg> attrs and the inner markup, now that
  // every style is in attribute form: hardcoded black/white → currentColor so
  // icons follow the theme. fill/stroke presence and placement are preserved.
  const attrs = toCurrentColor(cleanSvgAttrs(open[1]));
  inner = toCurrentColor(inner);
  // Only after color normalization do we know whether the icon declares any
  // paint at all. If nothing anywhere has fill or stroke (typical of AI solid
  // exports where shapes are bare), infer fill="currentColor" on each shape so
  // they don't fall back to the SVG default (black).
  inner = inferPaint(attrs, inner);
  return { attrs, inner };
}

// Read one icon .svg, sanitize it, return its <symbol> markup.
function toSymbol(file) {
  const name = file.replace(/\.svg$/, '');
  const raw = fs.readFileSync(path.join(ICONS_DIR, file), 'utf8');
  const { attrs, inner } = sanitize(raw, file);
  return `<symbol id="icon-${name}"${attrs ? ' ' + attrs : ''}>${inner}</symbol>`;
}

function buildSprite() {
  const files = fs.readdirSync(ICONS_DIR)
    .filter(f => f.endsWith('.svg') && !NON_SPRITE.has(f))
    .sort(); // alphabetical → stable output regardless of FS order
  if (files.length === 0) {
    throw new Error(`[build-sprite] no .svg icon files found in ${ICONS_DIR}`);
  }
  const symbols = files.map(toSymbol);
  return [
    START,
    '     (do not edit between sentinels — run `npm run build:sprite`). -->',
    '  <svg xmlns="http://www.w3.org/2000/svg" class="icon-sprite" aria-hidden="true">',
    ...symbols,
    '  </svg>',
    END,
  ].join('\n');
}

function patch() {
  const before = fs.readFileSync(INDEX, 'utf8');
  // Match the whole sentinel-delimited region (DOTALL across newlines).
  const re = new RegExp(`${START.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}[\\s\\S]*?${END.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`);
  if (!re.test(before)) {
    throw new Error(`[build-sprite] sentinels not found in ${INDEX}. Add ${START} ... ${END} around the sprite <svg>.`);
  }
  const after = before.replace(re, buildSprite());
  if (after === before) return false; // already in sync
  if (!checkOnly) fs.writeFileSync(INDEX, after);
  return true;
}

// One-shot merge + report. Returns true if a write happened (or would have,
// under --check). Exits the process on error or when --check/--watch aren't set.
function run() {
  try {
    const changed = patch();
    if (checkOnly) {
      if (changed) {
        console.error('[build-sprite] index.html sprite is out of sync with assets/icons/*.svg — run `npm run build:sprite`.');
        process.exit(1);
      }
      console.log('[build-sprite] OK — sprite in sync.');
    } else {
      console.log(changed ? `[build-sprite] updated sprite in index.html.` : '[build-sprite] already in sync, no changes.');
    }
  } catch (e) {
    console.error(e.message);
    if (!watch) process.exit(1);
  }
}

if (watch) {
  // Recompile the sprite whenever an icon source file changes. Editors and
  // Illustrator exports often fire several events per save (write + rename,
  // or one per changed file in a bulk edit), so debounce: wait until the burst
  // settles, then merge once. fs.watch recursive is supported natively on
  // Windows (the project's only target platform).
  run();
  let timer = null;
  fs.watch(ICONS_DIR, { recursive: true }, (event, filename) => {
    if (!filename || !filename.endsWith('.svg')) return;
    clearTimeout(timer);
    timer = setTimeout(() => {
      console.log(`[build-sprite] ${filename} changed — rebuilding...`);
      run();
    }, 150);
  });
  console.log('[build-sprite] watching assets/icons/*.svg for changes (Ctrl+C to stop)');
} else {
  run();
}
