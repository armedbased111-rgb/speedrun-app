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

const setNight = on => document.documentElement.classList.toggle('night', on);

/** La run en piste : chaque segment a la longueur de son temps au record. */
function track(splits, names) {
  const known = splits.every(s => s.pb != null), cur = splits.findIndex(s => !s.done);
  return h('div.track', {}, splits.map((s, i) => {
    const bar = h('i' + (s.done ? s.delta > 0 ? '.late' : '.full' : ''));
    const el = h('div' + (i === cur ? '.now' : ''), {}, bar, names && h('small', { title: s.name }, s.name));
    el.style.flexGrow = known ? Math.max(1, s.pb - (splits[i - 1]?.pb ?? 0)) : 1;
    if (i === cur) bar.dataset.cur = '';
    return el;
  }));
}

/** Met à jour tout ce qui vit avec le chrono : [data-t] et le segment en cours. */
function tickLive(root) {
  const s = live.s;
  if (!s) return;
  const t = live.elapsed();
  for (const el of root.querySelectorAll('[data-t]')) el.textContent = fmt(t, s.kind === 'discovery' ? 0 : s.ticking ? 1 : 2);
  const bar = root.querySelector('[data-cur]');
  if (!bar || s.kind !== 'run') return;
  const cur = s.splits.findIndex(x => !x.done), from = s.splits.slice(0, Math.max(0, cur)).findLast(x => x.time != null)?.time ?? 0, pb = s.splits[cur]?.pb;
  bar.style.setProperty('--f', pb > from ? Math.min(100, (t - from) / (pb - from) * 100) + '%' : t ? '50%' : '0%');
  bar.classList.toggle('late', pb != null && t > pb);
}
/** Écart affiché : le retard déjà acquis sur le split en cours, sinon celui du dernier validé. */
function liveDelta(s) {
  const cur = s.splits.find(x => !x.done), t = live.elapsed();
  if (cur?.pb != null && s.status !== 'ready' && t > cur.pb) return { delta: t - cur.pb };
  return s.splits.findLast(x => x.delta != null);
}

/** Session courante : Rust donne le temps exact, on interpole entre deux événements. */
const live = {
  s: null, at: 0,
  set(s) { if (s && s === this.s) return; this.s = s; this.at = performance.now(); },
  elapsed() { return this.s ? this.s.elapsed + (this.s.ticking ? performance.now() - this.at : 0) : 0; },
};

/** « Control+Numpad9 » → « Ctrl Pavé 9 » */
const NAMES = { Control: 'Ctrl', Shift: 'Maj', Space: 'Espace', Decimal: 'point', Add: '+', Subtract: '−', Multiply: '×', Divide: '/', Enter: 'Entrée',
  ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←', ArrowRight: '→', Insert: 'Inser', Delete: 'Suppr', Home: 'Début', End: 'Fin', PageUp: 'Page ↑', PageDown: 'Page ↓' };
const keyName = k => k.split('+').map(p => {
  const n = p.replace(/^(Key|Digit|Numpad)/, '');
  return (p.startsWith('Numpad') ? 'Pavé ' : '') + (NAMES[n] ?? n);
}).join(' ');

/** Les commandes utiles à cet instant : [action, libellé]. Partagé par la barre, le Focus et l'overlay. */
function commands(s) {
  const run = s.kind === 'run', next = s.zones?.length > 1;
  if (s.linked) return [s.byHand && ['death', 'Mort'], s.byHand && ['undo', 'Annuler la mort'], ['end', 'Terminer']].filter(Boolean);
  if (s.kind === 'discovery') return [['split', { ready: 'Départ', running: 'Pause', paused: 'Reprendre' }[s.status]], ['death', 'Mort'], ['undo', 'Annuler la mort'], ['end', 'Terminer']];
  return [['split', s.status === 'ready' ? 'Départ' : s.status === 'paused' ? 'Reprendre' : run ? 'Split' : 'Réussi'], ['death', 'Mort'], ['undo', 'Annuler'],
    run && ['skip', 'Sauter le split'], next && ['skip', 'Zone suivante'], run && ['pause', 'Pause'], s.saves && ['save', 'Enregistrer un point'], s.saves && ['load', 'Recharger le point'], ['reset', 'Remettre à zéro'], ['end', 'Terminer']].filter(Boolean);
}
