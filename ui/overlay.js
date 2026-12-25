const box = document.getElementById('box');
let pill, sig = '', open = false;

function panel(s) {
  if (s.kind === 'run') {
    const cur = s.splits.find(x => !x.done);
    return h('div.panel', {}, h('div.row', {}, h('b', {}, cur ? cur.name : 'Run terminée'), h('small', {}, cur ? `record ${fmt(cur.pb, 0)}` : `record ${fmt(s.splits.at(-1).pb)}`)),
      track(s.splits), s.deaths > 0 && h('small', {}, `${s.deaths} mort${s.deaths > 1 ? 's' : ''}`), cur?.note && h('p', {}, cur.note));
  }
  return h('div.panel', {}, h('div.row', {}, h('b', {}, s.title), h('small', {}, `meilleur ${fmt(s.all.best)}`)),
    h('small', {}, `Cette session ${pct(s.wins, s.tries)} · Depuis le début ${s.all.wins}/${s.all.tries} (${pct(s.all.wins, s.all.tries)})`), s.note && h('p', {}, s.note));
}

/** Chaque commande avec sa touche. Cliquable quand la souris est sur l'overlay. */
const menu = s => h('div.panel.menu', {}, [...commands(s), ['overlay', s.overlay === 'full' ? 'Moins de détails' : 'Plus de détails'], ['help', 'Garder / cacher cette liste']].map(([a, label]) =>
  h('button' + (a === 'split' ? '.main' : ''), { onclick: () => invoke('action', { name: a }) }, h('span', {}, label), h('kbd', {}, keyName(s.keys[a])))));

function fit() {
  const r = box.getBoundingClientRect(), hot = Math.max(0, ...[...box.children].map(c => c.offsetWidth));
  invoke('fit_overlay', { width: 320, height: Math.ceil(r.height), hot });
}

function render(s) {
  live.set(s);
  sig = '';
  if (!s) { box.replaceChildren(); return; }
  pill = h('span.pill');
  box.className = s.corner;
  box.replaceChildren(h('div.time', {}, h('b.' + s.status, { 'data-t': '' }), pill));
  if (open) box.append(menu(s));
  if (s.overlay === 'full') box.append(panel(s));
  if (s.keyErrors.length) box.append(h('div.panel.bad', {}, `Touches prises par une autre app : ${s.keyErrors.join(', ')}`));
  tick();
  fit();
}

function tick() {
  const s = live.s;
  if (!s) return;
  tickLive(box);
  let text, cls;
  if (s.kind === 'run') {
    const d = liveDelta(s);
    text = d ? fmtDelta(d.delta) : s.status === 'ready' ? 'prêt' : '';
    cls = !d ? '' : d.gold ? ' gold' : d.delta <= 0 ? ' good' : ' bad';
  } else { text = `${s.wins}/${s.tries}`; cls = s.last == null ? '' : s.last ? ' good' : ' bad'; }
  if (text + cls === sig) return;
  sig = text + cls; pill.textContent = text; pill.className = 'pill' + cls; pill.hidden = !text;
}
const theme = () => setNight(!localStorage.overlayWhite);
addEventListener('storage', theme);
theme();
setInterval(tick, 50);
listen('session', ev => render(ev.payload));
listen('commands', ev => { open = ev.payload; if (live.s) render(live.s); });
invoke('session').then(render);
