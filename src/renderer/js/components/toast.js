// Toast notification system
(function () {
  const container = document.getElementById('toast-container');
  let toastId = 0;

  // Notification-sound dedup: when two toasts fire back-to-back (e.g. apply
  // partial-success emits success THEN warning synchronously), only the most
  // severe should sound. Each play is deferred ~30ms; if a same-or-higher
  // priority sound is queued AFTER it within the window, the earlier one is
  // cancelled (the later, more-severe one wins). error > warning > success/info.
  const SND_PRIORITY = { 'notify-error': 3, 'notify-default': 2, 'notify-success': 1 };
  let pendingSounds = []; // { snd, prio, seq, timer }
  let soundSeq = 0;
  function playToastSound(snd) {
    if (!snd || !window.Sfx) return;
    const prio = SND_PRIORITY[snd] || 0;
    const entry = { snd, prio, seq: ++soundSeq };
    entry.timer = setTimeout(() => {
      // Cancel self if a same-or-higher priority sound queued after us.
      const superseded = pendingSounds.some(o => o.seq > entry.seq && o.prio >= entry.prio);
      pendingSounds = pendingSounds.filter(o => o !== entry);
      if (!superseded) Sfx.play(snd);
    }, 30);
    pendingSounds.push(entry);
  }

  // Coalesce rapid repeats per type. The last live toast of each type is
  // tracked; a follow-up `show` of the same type reuses it instead of stacking:
  //   - SAME message → bump an "xN" counter badge (don't rewrite the text).
  //   - DIFFERENT message → fade the old one out, then show the new one.
  // onClick toasts (e.g. apply-warning details) are one-shot, never coalesced.
  const lastByType = {};
  window.Toast = {
    show(message, type = 'info', duration = 3500, onClick) {
      const icon = { success: 'check', error: 'x', warning: 'warn' }[type];
      const iconHtml = icon ? Icons.use(icon) : '';
      // Notification sound per type. warning/info use the neutral
      // notify-default; success/error keep their own.
      const snd = { success: 'notify-success', error: 'notify-error', warning: 'notify-default', info: 'notify-default' }[type];
      // playToastSound dedups back-to-back toasts (see helper above) and is
      // called only on branches that actually pop a toast (identical-bump and
      // new-toast) — NOT the "fade old, show new in 200ms" branch, which
      // recurses into show and would replay.
      const renderBody = (rec) => {
        rec.el.querySelector('.toast__msg').innerHTML = `${iconHtml}${message}`;
        let badge = rec.el.querySelector('.toast__count');
        if (rec.count > 1) {
          if (!badge) {
            badge = document.createElement('span');
            badge.className = 'toast__count';
            rec.el.appendChild(badge);
          }
          badge.textContent = `x${rec.count}`;
        } else if (badge) {
          badge.remove();
        }
      };

      if (!onClick && lastByType[type] && lastByType[type].el.parentNode && !lastByType[type].el._dismissing) {
        const rec = lastByType[type];
        if (rec.message === message) {
          // Identical repeat: increment the counter, keep the original text.
          rec.count++;
          playToastSound(snd);
          renderBody(rec);
          clearTimeout(rec.timer);
          if (duration > 0) rec.timer = setTimeout(() => Toast.dismiss(rec.el, false), duration);
          return rec.id;
        }
        // Same type, different message: clear the old record so a fresh toast
        // is created, and fade the old one out first. The new one appears only
        // after the old finishes fading (sequential, not overlapping).
        lastByType[type] = null;
        setTimeout(() => Toast.show(message, type, duration, onClick), 200);
        Toast.dismiss(rec.el, false);
        return rec.id;
      }

      const id = ++toastId;
      const el = document.createElement('div');
      el.className = `toast toast--${type}`;
      el.innerHTML = `<span class="toast__msg"></span>`;
      const rec = { el, id, message, count: 1 };
      renderBody(rec);
      el.addEventListener('click', () => {
        if (onClick) onClick();
        else Toast.dismiss(el, true);
      });
      container.appendChild(el);
      playToastSound(snd);

      let timer = null;
      if (duration > 0) {
        timer = setTimeout(() => Toast.dismiss(el, false), duration);
      }
      rec.timer = timer;
      if (!onClick) lastByType[type] = rec;
      return id;
    },

    success(msg, onClick) { return this.show(msg, 'success', 3000, onClick); },
    error(msg, onClick) { return this.show(msg, 'error', 6000, onClick); },
    warning(msg, onClick) { return this.show(msg, 'warning', 4500, onClick); },
    info(msg, onClick) { return this.show(msg, 'info', 3000, onClick); },

    // Auto-dismiss (manual=false): simple fade-out to the right.
    // Manual dismiss (manual=true): a smooth parabolic toss computed per-frame
    // via rAF — rises to the upper-left, crests, then falls off the lower-left.
    dismiss(el, manual) {
      if (!el || !el.parentNode) return;
      if (el._dismissing) return;
      el._dismissing = true;
      el.style.pointerEvents = 'none';
      if (!manual) {
        el.style.opacity = '0';
        el.style.transform = 'translateX(40px)';
        el.style.transition = 'all 0.2s ease';
        setTimeout(() => el.remove(), 200);
        return;
      }
      const duration = 600;
      const start = performance.now();
      const xEnd = -180, yEnd = 90, yPeak = -90; // arc: rise then fall
      const step = (now) => {
        const t = Math.min(1, (now - start) / duration);
        // x: steady move left. y: a clean parabola through (0,0)→(0.5,peak)→(1,end).
        const x = xEnd * t;
        const y = 4 * yPeak * t * (1 - t) + yEnd * t * t;
        const rot = -14 * t;
        el.style.transform = `translate(${x}px, ${y}px) rotate(${rot}deg)`;
        el.style.opacity = String(1 - t * t);
        if (t < 1) requestAnimationFrame(step);
        else el.remove();
      };
      requestAnimationFrame(step);
    },
  };
})();
