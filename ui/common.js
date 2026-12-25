const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

/** h('div.cls', {onclick}, ...enfants) — le texte n'est jamais interprété comme du HTML. */
function h(sel, props, ...kids) {
  const [tag, ...cls] = sel.split('.');
  const el = document.createElement(tag || 'div');
  if (cls.length) el.className = cls.join(' ');
  for (const [k, v] of Object.entries(props || {})) {
    if (k in el) el[k] = v; else if (v != null) el.setAttribute(k, v);
  }
  el.append(...kids.flat(Infinity).filter(k => k != null && k !== false));
  return el;
}

function fmt(ms, dec = 2) {
  if (ms == null) return '–';
  const neg = ms < 0; ms = Math.abs(ms);
  const H = Math.floor(ms / 3600000), M = Math.floor(ms / 60000) % 60, S = Math.floor(ms / 1000) % 60;
  const p = n => String(n).padStart(2, '0');
  let s = H ? `${H}:${p(M)}:${p(S)}` : `${M}:${p(S)}`;
  if (dec) s += ',' + String(ms % 1000 | 0).padStart(3, '0').slice(0, dec);
  return (neg ? '-' : '') + s;
}
/** Un écart sous la minute s'écrit +0,8 : ça se lit d'un coup d'œil. */
const fmtDelta = ms => ms == null ? '' : (ms < 0 ? '−' : '+') + fmt(Math.abs(ms), 1).replace(/^0:0?(?=\d)/, '');
const pct = (a, b) => b ? Math.round(100 * a / b) + ' %' : '–';
function dur(s) {
  if (!s) return '–';
  const m = Math.round(s / 60);
  return m < 1 ? '< 1 min' : m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, '0')}`;
}

/** Style choisi (Cible ou Rond), partagé par l'app et l'overlay. */
function setTheme(night) {
  const c = document.documentElement.classList;
  c.toggle('night', night); c.toggle('round', localStorage.look === 'round');
}

/** Session courante : Rust donne le temps exact, on interpole entre deux événements. */
const live = {
  s: null, at: 0,
  set(s) { if (s && s === this.s) return; this.s = s; this.at = performance.now(); },
  elapsed() { return this.s ? this.s.elapsed + (this.s.ticking ? performance.now() - this.at : 0) : 0; },
};
