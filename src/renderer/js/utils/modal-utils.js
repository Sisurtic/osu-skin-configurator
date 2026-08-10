// Shared helpers for the app's modal-overlay dialogs.
//
// bindOverlayDismiss: "click outside to close" that does NOT misfire when the
//   user drags a text selection from an input out onto the overlay (the old
//   `if (e.target === overlay) close()` fired on mouseup alone). We track the
//   mousedown target and only dismiss when BOTH mousedown and mouseup land on
//   the overlay itself — i.e. a real click on empty space.
//
// fadeOutOverlay: plays the `.modal-overlay--closing` fade-out animation, then
//   calls `done` (remove + resolve + side effects). Mirrors the info-dialog
//   `--closing` convention so every dialog opens/closes the same way. `done` is
//   deferred until the animation ends (with a fallback timer) so callers' await
//   resolves exactly when the dialog visually disappears.

(function () {
  // Centralized open: stamps the overlay class (so every dialog opens the same
  // way) and plays the modal-open sound, so an open sound is guaranteed for
  // every dialog without each call site remembering to wire it.
  function showOverlay(overlay) {
    if (!overlay) return;
    overlay.className = 'modal-overlay';
    if (window.Sfx) Sfx.play('modal-open');
  }

  function bindOverlayDismiss(overlay, onDismiss) {
    if (!overlay || typeof onDismiss !== 'function') return;
    let mouseDownOnOverlay = false;
    overlay.addEventListener('mousedown', (e) => {
      mouseDownOnOverlay = (e.target === overlay);
    });
    overlay.addEventListener('click', (e) => {
      if (e.target === overlay && mouseDownOnOverlay) {
        mouseDownOnOverlay = false;
        onDismiss();
      }
    });
  }

  function fadeOutOverlay(overlay, done) {
    if (!overlay) { if (done) done(); return; }
    if (window.Sfx) Sfx.play('modal-close');
    overlay.classList.add('modal-overlay--closing');
    const finish = () => {
      overlay.classList.remove('modal-overlay--closing');
      if (done) done();
    };
    // animationend ties to the CSS duration; the 220ms timer is a fallback for
    // the rare case animationend doesn't fire (e.g. tab was backgrounded).
    let fired = false;
    const timer = setTimeout(() => {
      if (fired) return;
      fired = true;
      finish();
    }, 220);
    const handler = (e) => {
      if (e.target !== overlay) return;   // only the overlay's own animation
      if (fired) return;
      fired = true;
      clearTimeout(timer);
      overlay.removeEventListener('animationend', handler);
      finish();
    };
    overlay.addEventListener('animationend', handler);
  }

  // Focus an element as if the user had reached it via keyboard, so the
  // :focus-visible ring shows. A plain JS .focus() does NOT trigger
  // :focus-visible (that pseudo-class matches only keyboard-initiated focus),
  // so a programmatically focused button (e.g. a dialog's default action)
  // would be focused yet show no ring. focus({ focusVisible: true }) tells the
  // browser to treat this as keyboard-visible focus. Ships in Chrome 145+;
  // older WebView2 ignores the option (silent degrade — focused, no ring,
  // Enter still works). Honors the project rule that the focus ring is a
  // keyboard-position indicator and must not appear for mouse-initiated focus.
  function focusForKeyboard(el) {
    if (!el || !el.focus) return;
    try {
      el.focus({ focusVisible: true });
    } catch (_) {
      // Older engines without FocusOptions support: fall back to plain focus.
      el.focus();
    }
  }

  window.ModalUtils = { showOverlay, bindOverlayDismiss, fadeOutOverlay, focusForKeyboard };
})();
