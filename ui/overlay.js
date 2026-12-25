const box = document.getElementById('box');
let pill, sig = null, open = false, dragging = false, note = '', noteTimer;

/** 5 splits au plus : deux faits, celui en cours, le suivant, et toujours le dernier (le temps à battre). */
function rows(splits) {
  const n = splits.length, max = 5, at = splits.findIndex(x => !x.done), cur = at < 0 ? n - 1 : at;
  const from = Math.max(0, Math.min(cur - 2, n - max)), seen = splits.slice(from, from + max);
  const cut = from + max < n;
  if (cut) seen[max - 1] = splits[n - 1];
  return h('div.splits', {}, seen.map((x, i) => h('div' + (x === splits[at] ? '.now' : x.done ? '.done' : '') + (cut && i === max - 1 ? '.end' : ''), {},
    h('span', {}, x.name), h('small', {}, x.deaths ? `${x.deaths} ${word(x.deaths, 'mort')}` : ''), h('b' + (x.gold ? '.gold' : x.delta == null ? '' : x.delta <= 0 ? '.good' : '.bad'), {}, x.done ? fmtDelta(x.delta) : ''),
    h('span', {}, x.done ? x.time == null ? 'sauté' : fmt(x.time, 0) : fmt(x.pb, 0)))));
}

/** 5 zones au plus, autour de celle en cours. */
const around = zones => { const from = Math.max(0, Math.min(zones.findIndex(z => z.now) - 2, zones.length - 5)); return zones.slice(from, from + 5); };

/** Une rangée de chiffres : la valeur, et ce que c'est dessous. */
const figures = list => h('div.figures', {}, list.map(([value, label, cls = '']) => h('div', {}, h('b' + cls, {}, value), h('small', {}, label))));
const word = (n, w) => `${w}${n > 1 ? 's' : ''}`;

function panel(s) {
  if (s.kind === 'run') {
    const cur = s.splits.find(x => !x.done);
    return h('div.panel', {}, figures([[s.deaths, word(s.deaths, 'mort')], ['nº ' + s.number, 'run'], [s.finished, word(s.finished, 'terminée')]]),
      track(s.splits), rows(s.splits), cur?.note && h('p', {}, cur.note));
  }
  if (s.kind === 'discovery') return h('div.panel', {}, h('b', {}, s.title), figures([[s.deaths, word(s.deaths, 'mort')], [s.days, word(s.days, 'jour')], [dur((s.today + live.elapsed() - s.elapsed) / 1000), "aujourd'hui"]]));
  if (s.zones.length > 1) return h('div.panel', {}, figures([[s.tries, word(s.tries, 'essai')], [pct(s.wins, s.tries), 'réussite'], [s.laps, word(s.laps, 'tour')]]),
    h('div.splits', {}, around(s.zones).map(z => h('div' + (z.now ? '.now' : z.tries ? '.done' : ''), {}, h('span', {}, z.name), h('small', {}, z.now && s.goal > 1 ? `${s.streak}/${s.goal} d'affilée` : ''), h('b'), h('span', {}, z.tries ? `${z.wins}/${z.tries}` : '–')))),
    s.note && h('p', {}, s.note));
  const lost = s.tries - s.wins;
  return h('div.panel', {}, h('b', {}, s.title), figures([[s.tries, word(s.tries, 'essai')], [lost, word(lost, 'mort')], [pct(s.wins, s.tries), 'réussite']]),
    h('small', {}, `Depuis le début : ${s.all.wins}/${s.all.tries} (${pct(s.all.wins, s.all.tries)}) · Meilleur ${fmt(s.all.best)}`), s.note && h('p', {}, s.note));
}

const SHORT = { save: 'Sauver', load: 'Recharger', skip: 'Sauter', reset: 'Zéro', overlay: 'Détails', help: 'Épingler' };
/** Les commandes vivent dans la pastille du chrono : elle s'étire pour les montrer. La principale touche le temps. */
const cmds = s => h('div.cmds', { inert: !open }, h('div', {}, [...commands(s), ['overlay'], ['help']].map(([a, label], i) =>
  h('button' + (a === 'split' ? '.main' : ''), { style: `--i:${i}`, onclick: () => invoke('action', { name: a }) }, a === 'skip' && s.zones ? 'Suivant' : a === 'undo' ? 'Annuler' : SHORT[a] ?? label, h('kbd', {}, keyName(s.keys[a]))))));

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
  const info = h('div.info', {}, note && h('div.panel.notice', {}, note), s.keyErrors.length > 0 && h('div.panel.bad', {}, `Touches prises par une autre app : ${s.keyErrors.join(', ')}`), s.overlay === 'full' && panel(s));
  look();
  box.replaceChildren(h('div.time', { onpointerdown: drag }, cmds(s), h('b.' + s.status, { 'data-t': '' }), pill, s.kind !== 'training' && s.deaths > 0 && h('span.pill.deaths', {}, `${s.deaths} ${word(s.deaths, 'mort')}`)),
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
  } else if (s.kind === 'discovery') { text = s.status === 'ready' ? 'prêt' : s.status === 'paused' ? 'pause' : ''; cls = ''; }
  else { text = s.zones.length > 1 ? s.title + (s.goal > 1 ? ` ${s.streak}/${s.goal}` : '') : `${s.wins}/${s.tries}`; cls = s.last == null ? '' : s.last ? ' good' : ' bad'; }
  if (text + cls === sig) return;
  sig = text + cls; pill.textContent = text; pill.className = 'pill' + cls; pill.hidden = !text;
}
const theme = () => setNight(!localStorage.overlayWhite);
addEventListener('storage', theme);
theme();
setInterval(tick, 50);
listen('session', ev => render(ev.payload));
listen('notice', ev => {
  note = ev.payload; if (live.s) render(live.s);
  clearTimeout(noteTimer); noteTimer = setTimeout(() => { note = ''; if (live.s) render(live.s); }, 5000);
});
listen('commands', ev => {
  open = ev.payload; look();
  const m = box.querySelector('.cmds');
  if (m) { m.inert = !open; hot(); }
});
invoke('session').then(render);
