// Icon helper. Icons are defined once as <symbol> in the sprite at the top of
// index.html (see .icon-sprite). This builds the <svg><use> markup that clones
// a symbol into place, so callers write Icons.use('file') instead of repeating
// the verbose SVG string. Strokes inherit currentColor → icons follow theme.
(function () {
  window.Icons = {
    use(name, cls) {
      return `<svg class="${cls == null ? 'icon' : cls}" aria-hidden="true"><use href="#icon-${name}"/></svg>`;
    },
  };
})();
