const box = document.getElementById('box');
let pill, sig = null, open = false, dragging = false;

function panel(s) {
  if (s.kind === 'run') {
    const cur = s.splits.find(x => !x.done);
    return h('div.panel', {}, h('div.row', {}, h('b', {}, cur ? cur.name : 'Run terminée'), h('small', {}, cur ? `record ${fmt(cur.pb, 0)}` : `record ${fmt(s.splits.at(-1).pb)}`)),
      track(s.splits), s.deaths > 0 && h('small', {}, `${s.deaths} mort${s.deaths > 1 ? 's' : ''}`), cur?.note && h('p', {}, cur.note));
  }
  return h('div.panel', {}, h('div.row', {}, h('b', {}, s.title), h('small', {}, `meilleur ${fmt(s.all.best)}`)),
    h('small', {}, `Cette session ${pct(s.wins, s.tries)} · Depuis le début ${s.all.wins}/${s.all.tries} (${pct(s.all.wins, s.all.tries)})`), s.note && h('p', {}, s.note));
}

const SHORT = { skip: 'Sauter', reset: 'Zéro', overlay: 'Détails', help: 'Épingler' };
/** Les commandes vivent dans la pastille du chrono : elle s'étire pour les montrer. La principale touche le temps. */
const cmds = s => h('div.cmds', { inert: !open }, h('div', {}, [...commands(s), ['overlay'], ['help']].map(([a, label], i) =>
  h('button' + (a === 'split' ? '.main' : ''), { style: `--i:${i}`, onclick: () => invoke('action', { name: a }) }, SHORT[a] ?? label, h('kbd', {}, keyName(s.keys[a]))))));

/** Dit à Rust quelle zone réagit à la souris : le chrono, plus ce qui est ouvert dessous. */
function hot() {
  const time = box.querySelector('.time'), info = box.querySelector('.info');
  if (!time) return;
  const width = closedWidth() + (open ? box.querySelector('.cmds > div').offsetWidth : 0);
  invoke('hot_overlay', { width: Math.max(width, info?.offsetWidth ?? 0), height: time.offsetHeight + (info ? 8 + info.offsetHeight : 0) });
}
/** Largeur du chrono seul, même pendant que la pastille s'étire. */
const closedWidth = () => box.querySelector('.time').offsetWidth - box.querySelector('.cmds').offsetWidth;

const look = () => { box.className = [live.s?.corner, open && 'open', dragging && 'dragging'].filter(Boolean).join(' '); };

/** Attrape le chrono et le pose où on veut ; la liste se cale ensuite vers le centre de l'écran. */
async function drag(ev) {
  if (ev.button || dragging || ev.target.closest('button')) return;
  const time = box.querySelector('.time');
  dragging = true; look();
  try {
    const corner = await invoke('drag_overlay', { width: closedWidth(), height: time.offsetHeight });
    if (corner !== live.s?.corner && live.s) {
      // La fenêtre change de côté : on efface le temps du changement pour ne pas voir le saut.
      box.style.opacity = 0; await wait(110);
      live.s.corner = corner; look();
      await invoke('place_overlay'); await wait(40);
      box.style.opacity = '';
    }
  } finally { dragging = false; look(); hot(); }
}
const wait = ms => new Promise(r => setTimeout(r, ms));

function render(s) {
  live.set(s);
  sig = null;
  if (!s) { open = false; box.replaceChildren(); look(); return; }
  pill = h('span.pill');
  const info = h('div.info', {}, s.keyErrors.length > 0 && h('div.panel.bad', {}, `Touches prises par une autre app : ${s.keyErrors.join(', ')}`), s.overlay === 'full' && panel(s));
  look();
  box.replaceChildren(h('div.time', { onpointerdown: drag }, cmds(s), h('b.' + s.status, { 'data-t': '' }), pill),
    ...(info.childNodes.length ? [info] : []));
  // Largeur mesurée une fois : c'est elle que la pastille anime.
  box.style.setProperty('--w', box.querySelector('.cmds > div').offsetWidth + 'px');
  tick();
  hot();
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
listen('commands', ev => {
  open = ev.payload; look();
  const m = box.querySelector('.cmds');
  if (m) { m.inert = !open; hot(); }
});
invoke('session').then(render);
