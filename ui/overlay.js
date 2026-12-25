const box = document.getElementById('box');
let clock, liveDelta, step = '';

const row = (s, cls) => h('div.row' + cls, {},
  h('span.name', {}, s.name),
  h('span.delta' + (s.gold ? '.gold' : s.delta == null ? '' : s.delta < 0 ? '.good' : '.bad'), {}, fmtDelta(s.delta)),
  h('span.t', {}, s.done ? (s.time == null ? 'sauté' : fmt(s.time, 1)) : fmt(s.pb, 1)));

function runView(s, full, moved) {
  const cur = s.splits.findIndex(x => !x.done);
  const now = cur < 0 ? null : s.splits[cur];
  const last = [...s.splits].reverse().find(x => x.done && x.delta != null);
  liveDelta = h('span.delta', { title: '' });
  const out = [h('div.head', {}, h('span', {}, full ? `${s.game} · ${s.title}` : now ? now.name : 'Terminé'),
    s.deaths > 0 && h('span.deaths', {}, `${s.deaths} mort${s.deaths > 1 ? 's' : ''}`))];
  if (full) {
    // 12 lignes au plus, centrées sur le split en cours, le dernier toujours visible.
    const n = s.splits.length, max = 12, c = cur < 0 ? n : cur;
    const from = Math.max(0, Math.min(c - 6, n - max));
    out.push(h('div.rows', {}, s.splits.slice(from, from + max).map((x, i) => row(x, from + i === cur ? '.cur.aim' + (moved ? '.lock' : '') : x.done ? '.done' : ''))));
  }
  clock = h('span.clock.' + s.status);
  out.push(h('div.big', {}, clock, liveDelta));
  if (!full && last) out.push(h('div.sub', {}, last.name, ' ', h('b.' + (last.gold ? 'gold' : last.delta < 0 ? 'good' : 'bad'), {}, fmtDelta(last.delta))));
  if (full) {
    const pb = s.splits.at(-1).pb;
    out.push(h('div.sub', {}, 'Record ', h('b', {}, fmt(pb))));
    if (now?.note) out.push(h('div.note', {}, now.note));
  }
  return out;
}

function trainView(s, full) {
  liveDelta = null;
  clock = h('span.clock.' + (s.ticking ? 'running' : s.last == null ? 'ready' : s.last ? 'win' : 'lose'));
  const out = [
    h('div.head', {}, h('span', {}, full ? `${s.game} · ${s.title}` : s.title)),
    h('div.big', {}, clock),
    h('div.sub', {}, `Essais ${s.tries}`, ' · Réussis ', h('b', {}, `${s.wins} (${pct(s.wins, s.tries)})`)),
  ];
  if (full) {
    out.push(h('div.sub', {}, `Depuis le début : ${s.all.wins}/${s.all.tries} (${pct(s.all.wins, s.all.tries)}) · Meilleur ${fmt(s.all.best)}`));
    if (s.note) out.push(h('div.note', {}, s.note));
  }
  return out;
}

function render(s) {
  live.set(s);
  if (!s) { box.replaceChildren(); clock = null; return; }
  const full = s.overlay === 'full';
  // Les crochets se verrouillent quand on avance, jamais sans raison.
  const at = s.kind === 'run' ? s.splits.filter(x => x.done).length + s.status : `${s.tries}${s.ticking}`;
  const moved = at !== step; step = at;
  const last = s.kind === 'run' ? s.splits.findLast(x => x.delta != null)?.delta : s.last == null ? null : s.last ? -1 : 1;
  box.className = (full ? 'full' : 'mini') + (full && s.kind === 'run' ? '' : ' aim' + (moved ? ' lock' : '')) + (last == null ? '' : last <= 0 ? ' ahead' : ' late');
  box.replaceChildren(...(s.kind === 'run' ? runView(s, full, moved) : trainView(s, full)));
  if (s.keyErrors.length) box.append(h('div.sub.bad', {}, `Touches prises par une autre app : ${s.keyErrors.join(', ')}`));
  tick();
  invoke('fit_overlay', { width: full ? 340 : 270, height: Math.ceil(box.getBoundingClientRect().height) });
}

function tick() {
  if (!clock || !live.s) return;
  const t = live.elapsed();
  clock.textContent = fmt(t, live.s.ticking ? 1 : 2);
  // Tant que le split n'est pas validé, l'écart ne s'affiche que si le retard est déjà acquis.
  const cur = live.s.kind === 'run' && live.s.splits.find(x => !x.done);
  if (liveDelta) {
    const late = cur && cur.pb != null && live.s.status !== 'ready' && t > cur.pb;
    liveDelta.textContent = late ? fmtDelta(t - cur.pb) : '';
    liveDelta.className = 'delta bad';
  }
}
const theme = () => document.documentElement.classList.toggle('night', !localStorage.overlayWhite);
addEventListener('storage', theme);
theme();
setInterval(tick, 50);
listen('session', ev => render(ev.payload));
invoke('session').then(render);
