const $ = id => document.getElementById(id);
/** detail : la tuile ouverte · cat : catégorie choisie · from : tuile d'où l'on revient (pour l'animation) */
const st = { page: 'all', id: null, detail: null, cat: null, from: null, lib: null, game: null, editing: false, focus: false };
const LABELS = { split: 'Départ / split / réussi / pause en découverte', death: 'Mort', undo: 'Annuler le dernier', skip: 'Sauter le split / zone suivante',
  pause: 'Pause', reset: 'Remettre à zéro', overlay: 'Overlay minimal / complet', help: 'Afficher les commandes en jeu', end: 'Terminer la session',
  save: 'Enregistrer un point (practice)', load: 'Recharger le point (practice)' };

const night = () => !!localStorage.night;
const theme = () => setNight(night());
theme();

let toastTimer;
function toast(msg) {
  $('toast').textContent = msg; $('toast').className = 'on';
  clearTimeout(toastTimer); toastTimer = setTimeout(() => $('toast').className = '', 5000);
}
/** Appelle Rust ; une erreur s'affiche et rend undefined. */
async function call(cmd, args) {
  try { const r = await invoke(cmd, args); return r === null ? true : r; } catch (x) { toast(String(x)); }
}
const btn = (label, onclick, cls = '') => h('button' + cls, { onclick }, label);
/** Deux clics pour les actions qui retirent quelque chose. */
function sure(label, fn) {
  const b = btn(label, () => {
    if (b.dataset.armed) return fn();
    b.dataset.armed = 1; b.textContent = 'Sûr ?';
    setTimeout(() => { delete b.dataset.armed; b.textContent = label; }, 3000);
  }, '.quiet');
  return b;
}
const table = (heads, rows, empty) => rows.length
  ? h('div.card', {}, h('table', {}, h('thead', {}, h('tr', {}, heads.map(x => h('th', {}, x)))), h('tbody', {}, rows.map(r => h('tr', {}, r.map(c => h('td', {}, c ?? '–')))))))
  : h('p.empty', {}, empty);
const field = (label, input) => h('label.field', {}, h('span', {}, label), input);
const icon = g => g.icon ? h('img', { src: g.icon, alt: '' }) : h('i.noicon', {}, g.name[0]);
const plural = (n, w) => `${n} ${w}${n > 1 ? 's' : ''}`;
const remove = (kind, id) => sure('Retirer', async () => { await call('archive', { kind, id, archived: true }); refresh(); });

// ---------- Navigation ----------
function go(page, id = null, detail = null, cat = null) {
  Object.assign(st, { page, id, cat, detail, from: null, editing: false });
  if (page !== 'game') st.focus = false;
  refresh();
}
/** La tuile cliquée grandit jusqu'à devenir la vue détaillée, et inversement. */
function morph(change) {
  const run = async () => { change(); st.editing = false; await refresh(); };
  if (!document.startViewTransition || matchMedia('(prefers-reduced-motion: reduce)').matches) return run();
  document.startViewTransition(run);
}
function open(key, tile) {
  document.querySelectorAll('.tile').forEach(t => t.style.viewTransitionName = '');
  if (tile) tile.style.viewTransitionName = 'tile';
  morph(() => { st.detail = key; st.from = null; });
}
const back = () => morph(() => { st.from = st.detail; st.detail = null; });
const setFocus = on => morph(() => { st.focus = on; });
addEventListener('keydown', ev => {
  if (ev.key !== 'Escape' || st.editing || st.page !== 'game') return;
  if (st.focus) setFocus(false); else if (st.detail) back();
});

let turn = 0;
async function refresh() {
  const mine = ++turn;
  const lib = await call('library');
  if (!lib || mine !== turn) return;
  st.lib = lib;
  let v;
  if (st.page === 'game') {
    const g = await call('game', { id: st.id });
    if (!g || mine !== turn) return;
    st.game = g;
    v = st.detail ? detailView(g) : mosaic(g);
  } else v = st.page === 'add' ? addView() : st.page === 'settings' ? settingsView() : await allView();
  if (!v || mine !== turn) return;
  side();
  $('view').replaceChildren(...[v].flat(Infinity).filter(Boolean));
  focusView();
}

function side() {
  const item = (on, fn, ...k) => h('button.item' + (on ? '.on' : ''), { onclick: fn }, ...k);
  $('side').replaceChildren(
    item(st.page === 'all', () => go('all'), 'Accueil'),
    h('div.games', {}, st.lib.games.map(g => item(st.page === 'game' && st.id === g.id, () => go('game', g.id), icon(g),
      h('span', {}, g.name), st.lib.running.includes(g.id) && h('em', {}, 'en jeu')))),
    item(st.page === 'add', () => go('add'), '+ Ajouter un jeu'),
    item(st.page === 'settings', () => go('settings'), 'Réglages'));
}

// ---------- Accueil ----------
const dayTable = (days, withGame) => table(
  ['Jour', ...(withGame ? ['Jeu'] : []), 'Temps de jeu', 'Runs', 'Terminées', 'Essais', 'Réussis'],
  days.map(d => [new Date(d.day + 'T12:00').toLocaleDateString('fr-FR', { weekday: 'short', day: 'numeric', month: 'short' }),
    ...(withGame ? [d.game] : []), dur(d.seconds), d.runs || '–', d.done || '–', d.tries || '–', d.tries ? `${d.wins} (${pct(d.wins, d.tries)})` : '–']),
  'Rien encore. Les jours se remplissent dès que tu joues, fais une run ou un essai.');

async function allView() {
  const o = await call('overview');
  if (!o) return;
  if (!o.games.length) return h('div.start', {}, h('h1', {}, 'Ajoute ton premier jeu'),
    h('p', {}, 'Choisis son exe, ou son dossier si tu ne sais pas quel exe prendre.'), btn('Ajouter un jeu', () => go('add'), '.main'));
  const sum = k => o.games.reduce((a, g) => a + g[k], 0);
  const last = o.games[0], pb = o.records.find(r => r.game_id === last.id), w = o.weak[0], b = o.bosses[0];
  const day = d => new Date(d + 'T12:00').toLocaleDateString('fr-FR', { day: 'numeric', month: 'short' });
  /** Un classement : chaque ligne ouvre l'endroit concerné. */
  const rank = (title, note, rows, empty) => h('div.tile.wide.rank', {}, h('div.row', {}, h('span', {}, title), h('small', {}, note)),
    rows.length ? h('div', {}, rows) : h('p.empty', {}, empty));
  const line = (fn, ...k) => h('button.line', { onclick: fn }, ...k);
  const two = (a, b) => h('span.two', {}, h('b', {}, a), h('small', {}, b));
  const launch = btn('Lancer', () => call('launch_game', { id: last.id }), '.white');
  return h('div.mosaic.home', {},
    tile(() => go('game', last.id), '.hero', st.lib.running.includes(last.id) ? 'En jeu' : 'Reprendre', last.name,
      pb ? `Record ${pb.category} : ${fmt(pb.pb)}` : last.discovery ? `Découverte : ${dur(last.discovery / 1000)}` : 'Pas encore de record', st.lib.running.includes(last.id) ? null : launch),
    tile(() => w ? go('game', w.game_id, 'weak') : go('game', last.id), '.ink', 'À bosser en premier', w ? fmtDelta(w.loss) : '–', w ? `${w.name}, ${w.game}` : 'Après deux runs, ton point faible apparaît ici'),
    tile(() => b ? go('game', b.game_id, b.tries ? 'train' : 'record') : go('game', last.id, 'train'), '', 'Le boss qui te tue le plus', b?.deaths ? plural(b.deaths, 'mort') : '–', b?.deaths ? `${b.name}, ${b.game}` : 'Aucune mort comptée'),
    rank('Records', o.records.length > 1 ? 'Le plus récent en haut' : '', o.records.map(r => line(() => go('game', r.game_id, 'record', r.category_id), icon({ icon: r.icon, name: r.game }),
      two(r.game, r.category), h('b.time-cell', {}, fmt(r.pb)), h('span', {}, r.before ? h('b.good', {}, fmtDelta(r.pb - r.before)) : 'premier temps'), h('small', {}, plural(r.runs, 'run')), h('small', {}, day(r.day)))),
      'Termine une run dans un jeu : ton record arrive ici.'),
    tile(null, '.small', 'Temps de jeu', dur(sum('seconds')), plural(o.games.length, 'jeu').replace('jeus', 'jeux')),
    tile(null, '.small', 'Runs', String(sum('runs')), `${sum('done')} terminée${sum('done') > 1 ? 's' : ''}`),
    tile(null, '.small', 'Morts', String(sum('deaths')), plural(sum('tries'), 'essai')),
    tile(null, '.small', 'Boss battus', String(sum('beaten')), 'en practice'),
    rank('Classement des boss', o.bosses.length > 1 ? 'Du plus meurtrier au moins meurtrier' : '', o.bosses.map((x, i) => line(() => go('game', x.game_id, x.tries ? 'train' : 'record'), h('i.pos', {}, String(i + 1)),
      two(x.name, x.game), h('b.time-cell', {}, plural(x.deaths, 'mort')), h('span', {}, x.tries ? `${pct(x.wins, x.tries)} de réussite` : 'en run'), h('small', {}, x.tries ? plural(x.tries, 'essai') : ''), h('small', {}, x.best ? `meilleur ${fmt(x.best, 1)}` : ''))),
      "Lance une practice ou une run, et compte tes morts avec Pavé 2 : le classement se fait tout seul."),
    rank('Tes jeux', '', [...o.games].sort((a, b) => b.seconds - a.seconds).map((g, i) => line(() => go('game', g.id), h('i.pos', {}, String(i + 1)), h('span.two.with', {}, icon(g), h('b', {}, g.name)),
      h('b.time-cell', {}, dur(g.seconds)), h('span', {}, plural(g.runs, 'run')), h('small', {}, plural(g.deaths, 'mort')), h('small', {}, `${g.beaten} boss battu${g.beaten > 1 ? 's' : ''}`)))),
    h('div.span', {}, h('h2', {}, 'Jour par jour'), dayTable(o.days.slice(0, 21), true)));
}

// ---------- Ajout ----------
function addView() {
  const list = h('div.cands');
  const show = cs => list.replaceChildren(...(cs.length ? cs.map(c => {
    const name = h('input', { value: c.name, ariaLabel: 'Nom du jeu' });
    return h('div.cand', {}, h('div', {}, name, h('small', {}, `${c.path} · ${Math.max(1, Math.round(c.size / 1e6))} Mo`)),
      btn('Ajouter', async () => {
        if (!name.value.trim()) return toast('Donne un nom au jeu.');
        const id = await call('add_game', { exe: c.path, name: name.value });
        if (id) go('game', id);
      }, '.main'));
  }) : [h('p.empty', {}, 'Aucun exe trouvé dans ce dossier.')]));
  const pick = async cmd => { const r = await call(cmd); if (r && r !== true) show([r].flat()); };
  return [h('h1', {}, 'Ajouter un jeu'), h('div.actions', {}, btn('Choisir un exe', () => pick('pick_exe'), '.main'), btn('Choisir un dossier', () => pick('pick_folder'))),
    h('p.hint', {}, 'Avec un dossier, les exe sont triés du plus gros au plus petit : le jeu est presque toujours en haut. Pour un émulateur, choisis son exe et donne le nom du jeu.'), list];
}

// ---------- Un jeu : la mosaïque ----------
const category = g => g.categories.find(c => c.id === st.cat) ?? g.categories[0];
const startRun = c => call('start_run', { category: c.id });
const viewToggle = () => h('div.toggle', {}, btn('Mosaïque', () => st.focus && setFocus(false), st.focus ? '' : '.on'), btn('Focus', () => st.focus || setFocus(true), st.focus ? '.on' : ''));
const catPills = g => g.categories.length > 1 && h('div.pills', {}, g.categories.map(c =>
  btn(c.name, () => { st.cat = c.id; refresh(); }, c === category(g) ? '.on' : '')));

// ---------- Les trois modes ----------
const MODES = { run: 'Run', discover: 'Découverte', practice: 'Practice' };
const KIND = { run: 'run', discovery: 'discover', training: 'practice' };
/** Le mode suit la session ouverte, sinon le dernier choisi ; un jeu sans catégorie s'ouvre en découverte. */
const modeOf = g => live.s?.gameId === g.id ? KIND[live.s.kind] : MODES[localStorage['mode' + g.id]] ? localStorage['mode' + g.id] : g.categories.length ? 'run' : 'discover';
const modePills = g => h('div.toggle.modes', { role: 'group', ariaLabel: 'Mode' }, Object.entries(MODES).map(([k, l]) =>
  h('button' + (modeOf(g) === k ? '.on' : ''), { disabled: live.s?.gameId === g.id, onclick: () => { localStorage['mode' + g.id] = k; refresh(); } }, l)));
/** La boucle choisie, sans les zones retirées depuis. */
function loopOf(g) {
  const p = g.practice ?? {}, ids = (p.ids ?? []).filter(id => g.targets.some(t => t.id === id));
  return { ids, goal: p.goal ?? 1, auto: !!p.auto };
}
const startLoop = g => { const l = loopOf(g); return call('start_practice', { targets: l.ids, goal: l.goal, auto: l.auto }); };
const startJourney = (g, j) => call('start_discovery', { game: g.id, id: j?.id ?? null });

/** Ce que le mode choisi montre en grand, et son bouton : partagé par la tuile bleue et le Focus. */
function lead(g) {
  const c = category(g), mode = modeOf(g), s = live.s?.gameId === g.id ? live.s : null;
  if (mode === 'discover') {
    const j = s ? g.journeys.find(x => x.id === s.journey) : g.journeys.find(x => !x.ended);
    return { key: 'discover', title: j ? `Découverte, ${j.name}` : 'Découverte', big: j ? fmt(j.ms, 0) : null, words: 'Suis ta partie en cours', clock: !!s,
      sub: j ? `${plural(s ? s.deaths : j.deaths, 'mort')}, ${plural(j.days, 'jour')} de jeu` : 'Le temps et les morts suivent ta sauvegarde', start: j ? [j.ms ? 'Continuer' : 'Commencer', () => startJourney(g, j)] : ['Choisir ma partie', () => { st.focus = false; open('discover'); }] };
  }
  if (mode === 'practice') {
    const l = loopOf(g), names = l.ids.map(id => g.targets.find(t => t.id === id).name);
    return { key: 'train', title: names.length ? 'Practice en boucle' : 'Practice', big: null, words: s ? s.title : names.length ? names.join(', ') : 'Choisis tes boss et tes zones',
      sub: s ? `${s.wins} sur ${plural(s.tries, 'essai')} cette session` : names.length ? `Suivant après ${plural(l.goal, 'réussite')}${l.goal > 1 ? " d'affilée" : ''}` : 'Ils tournent en boucle',
      start: names.length ? ['Démarrer', () => startLoop(g)] : ['Choisir', () => { st.focus = false; open('train'); }] };
  }
  return c ? { key: 'record', title: `Record ${c.name}`, big: fmt(c.pb), sub: `${plural(c.runs, 'run')}, ${plural(c.done, 'terminée')}`, start: ['Démarrer', () => startRun(c)] }
    : { key: null, title: 'Première étape', big: null, words: 'Crée ta première catégorie', sub: '', start: ['Nouvelle catégorie', () => { st.focus = false; focusView(); editCategory(g, null); }] };
}

/** Une tuile entière est cliquable ; ses propres boutons restent au-dessus. */
function tile(key, cls, title, big, sub, extra) {
  const t = h('div.tile' + cls, {}, h('div.row', {}, h('span', {}, title), extra), big != null && (big.nodeType ? big : h('div.big', {}, big)), sub && h('div.under', {}, sub));
  if (key) t.prepend(h('button.cover', { ariaLabel: `Ouvrir : ${title}`, onclick: () => typeof key === 'function' ? key() : open(key, t) }));
  if (st.from && st.from === key && cls !== '.wide') { t.style.viewTransitionName = 'tile'; st.from = null; }
  return t;
}

function mosaic(g) {
  const m = lead(g), c = category(g), s = live.s?.gameId === g.id && live.s.kind === 'run' && live.s.category === c?.id ? live.s : null;
  const w = g.weak[0], tr = g.targets.reduce((a, t) => !a || t.tries > a.tries ? t : a, null), last = g.runs[s && s.status !== 'ready' ? 1 : 0], today = g.days[0];
  const points = g.saves.filter(p => !p.auto);
  const cells = s ? s.splits : c?.splits ?? [], cur = s ? s.splits.findIndex(x => !x.done) : -1;
  return [h('header', {}, icon(g), h('h1', {}, g.name), h('div.actions', {}, viewToggle(), btn('Lancer le jeu', () => call('launch_game', { id: g.id })))),
    h('div.pills', {}, modePills(g), modeOf(g) === 'run' && catPills(g)),
    h('div.mosaic', {},
      tile(m.key, '.hero', m.title, m.big != null ? h('div.big', m.clock ? { 'data-t': '' } : {}, m.big) : h('div.big.words', {}, m.words), m.sub,
        live.s ? null : btn(...m.start, '.white')),
      tile('weak', '.ink', 'À bosser', w ? fmtDelta(w.loss) : '–', w ? w.name : 'Après deux runs, ton point faible apparaît ici'),
      tile('train', '', tr ? `Réussite sur ${tr.name}` : 'Practice', tr ? pct(tr.wins, tr.tries) : '–', tr ? tr.tries ? `${tr.wins} sur ${plural(tr.tries, 'essai')}` : 'Aucun essai' : 'Ajoute un boss ou un passage'),
      modeOf(g) === 'run' && cells.length > 0 && tile('record', '.wide', s ? s.status === 'finished' ? 'Run terminée' : 'Run en cours' : 'Splits', null,
        h('div.cells', {}, cells.map((x, i) => h('div' + (i === cur ? '.now' : ''), {}, h('small', { title: x.name }, x.name),
          s && x.done ? h('b.' + (x.delta == null ? 'none' : x.delta <= 0 ? 'good' : 'bad'), {}, x.delta == null ? fmt(x.time, 0) : fmtDelta(x.delta)) : h('b', {}, fmt(x.pb, 0))))),
        s && h('b', { 'data-t': '' })),
      tile('history', '.small', 'Dernière run', last ? last.total_ms != null ? fmt(last.total_ms, 0) : 'Abandon' : '–', last ? `${last.category}, ${plural(last.deaths, 'mort')}` : 'Aucune run'),
      tile('days', '.small', 'Temps de jeu', dur(g.seconds), today ? `Dernier jour : ${dur(today.seconds)}` : 'Se compte en jeu'),
      tile('saves', '.small', 'Sauvegardes', String(points.length), points[0] ? `Dernier : ${points[0].name}` : g.save_dir ? 'Aucun point' : 'À configurer'),
      tile('notes', '.small', 'Notes', null, h('p', {}, g.notes || 'Routes, stratégies, builds, liens vidéo. Et les options du jeu.')))];
}

// ---------- Vues détaillées ----------
const DETAILS = {
  record: ['Catégories et splits', g => [g.categories.map(c => h('section', {},
      h('div.cardhead', {}, h('h2', {}, c.name), h('div.actions', {}, btn('Démarrer', () => startRun(c), '.main'), btn('Modifier', () => editCategory(g, c)), remove('category', c.id))),
      h('p.stats', {}, 'Record ', h('b', {}, fmt(c.pb)), ` · ${plural(c.runs, 'run')}, ${plural(c.done, 'terminée')}`,
        c.splits.every(s => s.best != null) && [' · Meilleurs segments cumulés ', h('b', {}, fmt(c.splits.reduce((a, s) => a + s.best, 0)))]),
      table(['Split', 'Record', 'Meilleur segment', 'Morts'], c.splits.map(s => [s.name, fmt(s.pb), fmt(s.best), s.deaths])))),
    btn('+ Nouvelle catégorie', () => editCategory(g, null))]],
  weak: ['À bosser', g => [h('p.hint', {}, 'Ce que tu perds en moyenne par rapport à ton meilleur segment, sur tes 10 derniers passages.'),
    table(['Passage', 'Catégorie', 'Perte moyenne', 'Meilleur', ''], g.weak.map(w => [w.name, w.category, h('b.bad', {}, fmtDelta(w.loss)), fmt(w.best),
      btn("S'entraîner", async () => { if (await call('save_target', { id: null, game: g.id, name: w.name, note: '' })) open('train'); })]),
    'Il faut au moins deux passages sur un split pour mesurer ce que tu y perds.')]],
  discover: ['Découverte', discoverView],
  train: ['Practice', g => [loopView(g), !g.targets.length && h('p.empty', {}, 'Rien à travailler pour le moment. Ajoute un boss ou un passage.'),
    g.targets.map(t => h('section.card', {},
      h('div.cardhead', {}, h('h2', {}, t.name), h('div.actions', {}, btn('Démarrer', () => call('start_training', { target: t.id }), '.main'), btn('Modifier', () => editTarget(g, t)), remove('target', t.id))),
      h('p.stats', {}, `${plural(t.tries, 'essai')} · Réussite `, h('b', {}, pct(t.wins, t.tries)),
        t.recent > 0 && [` · Sur les ${t.recent} derniers `, h('b', {}, pct(t.recent_wins, t.recent))], ' · Meilleur temps ', h('b', {}, fmt(t.best))),
      t.note && h('p.note', {}, t.note))),
    btn('+ Boss ou passage', () => editTarget(g, null))]],
  history: ['Historique des runs', g => table(['Date', 'Catégorie', 'Temps', 'Morts', 'Arrivée à', ''], g.runs.map(r => [
    r.at.slice(0, 16), r.category, r.total_ms != null ? h('b' + (r.pb ? '.gold' : ''), {}, fmt(r.total_ms) + (r.pb ? ' record' : '')) : `abandon à ${fmt(r.elapsed_ms, 0)}`,
    r.deaths, r.last, sure('Supprimer', async () => { await call('delete_run', { id: r.id }); refresh(); })]), 'Aucune run pour le moment.')],
  days: ['Progression', g => dayTable(g.days, false)],
  saves: ['Sauvegardes', savesView],
  notes: ['Notes et options', notesView],
};
function detailView(g) {
  const [title, body] = DETAILS[st.detail];
  return h('div.detail', {}, h('div.cardhead', {}, h('h1', {}, title), btn('← ' + g.name, back)), body(g));
}
function discoverView(g) {
  const open = live.s?.kind === 'discovery' ? live.s.journey : null;
  const save = (j, name, ended) => call('save_journey', { id: j.id, name, ended });
  return [h('p.hint', {}, 'Pour la première fois où tu fais un jeu : pas de split. Le chrono démarre quand tu lances le jeu, s’arrête quand tu le quittes, et reprend les jours suivants.'),
    g.journeys.map(j => {
      const name = h('input.bare', { value: j.name, ariaLabel: 'Nom de la partie', disabled: j.id === open });
      name.onfocus = () => st.editing = true; name.onblur = () => st.editing = false; name.onchange = () => save(j, name.value, !!j.ended);
      return h('section.card', {}, h('div.cardhead', {}, h('h2', {}, name), h('div.actions', {},
          j.id === open ? h('span.pill', {}, 'En cours') : [!j.ended && btn(j.ms ? 'Continuer' : 'Commencer', () => startJourney(g, j), '.main'),
            !j.ended && btn('Démarre avec le jeu', async () => { await call('set_follow', { id: j.id, on: !j.follow }); refresh(); }, j.follow ? '.picked' : ''), btn(j.ended ? 'Rouvrir' : 'Partie finie', async () => { await save(j, name.value, !j.ended); refresh(); }), sure('Supprimer', async () => { await call('delete_journey', { id: j.id }); refresh(); })])),
        h('p.stats', {}, j.ended ? 'Finie en ' : 'Temps ', h('b', {}, fmt(j.ms, 0)), ' · ', h('b', {}, plural(j.deaths, 'mort')), ` · ${plural(j.days, 'jour')} de jeu, commencée le ${new Date(j.started + 'T12:00').toLocaleDateString('fr-FR')}`, j.save_file && ` · Suit ${j.save_file.split('|')[0].split('\\').pop()}`),
        j.days > 0 && h('table', {}, h('thead', {}, h('tr', {}, ['Jour', 'Temps', 'Morts'].map(x => h('th', {}, x)))), h('tbody', {}, g.journey_days.filter(d => d.journey_id === j.id).map(d => h('tr', {},
          h('td', {}, new Date(d.day + 'T12:00').toLocaleDateString('fr-FR', { weekday: 'short', day: 'numeric', month: 'short' })), h('td', {}, fmt(d.ms, 0)), h('td', {}, String(d.deaths)))))));
    }),
    sourcesView(g), btn('+ Partie au chrono, sans sauvegarde', () => startJourney(g, null))];
}
/** Les parties trouvées dans les sauvegardes et pas encore suivies. Se remplit après coup : lecture du disque. */
function sourcesView(g) {
  const root = h('div.sources');
  call('journey_sources', { game: g.id }).then(list => {
    if (!Array.isArray(list)) return;
    if (!list.length) return g.journeys.length || root.replaceChildren(h('p.empty', {}, 'Aucune sauvegarde lisible trouvée pour ce jeu. Tu peux quand même suivre ta partie au chrono.'));
    root.replaceChildren(...list.map(p => h('div.cand', {}, h('div', {}, h('b', {}, [p.who && `${p.who}, niveau ${p.level}`, `${dur(p.ms / 1000)} de jeu`, p.deaths != null && plural(p.deaths, 'mort')].filter(Boolean).join(', ')),
        h('small', {}, `${p.name}, sauvegardée le ${new Date(p.at).toLocaleString('fr-FR', { dateStyle: 'short', timeStyle: 'short' })}`)),
      btn('Suivre cette partie', async () => { if (await call('follow_save', { game: g.id, key: p.key })) { toast('Partie suivie. Le chrono démarre avec le jeu.'); refresh(); } }, '.main'))));
  });
  return root;
}

/** Choix de la boucle : les zones s'enchaînent dans l'ordre où on les touche. */
function loopView(g) {
  if (!g.targets.length) return null;
  const l = loopOf(g);
  const set = async change => { await call('save_practice', { game: g.id, value: { ...l, ...change } }); refresh(); };
  const choice = (label, key, options) => h('div.row.choice', {}, h('span', {}, label), h('div.toggle', {}, options.map(([v, t]) => btn(t, () => set({ [key]: v }), l[key] === v ? '.on' : ''))));
  return h('section.card.loop', {}, h('div.cardhead', {}, h('h2', {}, 'En boucle'), l.ids.length > 0 && btn('Démarrer la boucle', () => startLoop(g), '.main')),
    h('p.hint', {}, "Touche les boss et les zones à enchaîner, dans l'ordre que tu veux. Après la dernière, ça repart à la première."),
    h('div.pills', {}, g.targets.map(t => { const n = l.ids.indexOf(t.id); return h('button' + (n < 0 ? '' : '.on'), { ariaPressed: String(n >= 0), onclick: () => set({ ids: n < 0 ? [...l.ids, t.id] : l.ids.filter(x => x !== t.id) }) }, n < 0 ? t.name : `${n + 1}. ${t.name}`); })),
    choice('Zone suivante après', 'goal', [[1, '1 réussite'], [2, "2 d'affilée"], [3, "3 d'affilée"], [5, "5 d'affilée"]]),
    choice("Chrono de l'essai suivant", 'auto', [[false, 'Je le lance'], [true, 'Repart tout seul']]));
}
const megas = b => b < 1e6 ? Math.max(1, Math.round(b / 1e3)) + ' Ko' : (b / 1e6).toFixed(1).replace('.', ',') + ' Mo';
/** Rend tout de suite, puis se remplit : la liste des fichiers se lit sur le disque. */
function savesView(g) {
  const root = h('div');
  fillSaves(g, root);
  return root;
}
async function fillSaves(g, root) {
  const conf = await call('save_config', { game: g.id });
  if (!conf) return;
  const choose = async dir => { if (await call('set_save_dir', { game: g.id, dir }) === true) refresh(); };
  if (!conf.dir) return root.replaceChildren(
    h('p.hint', {}, "Un point de sauvegarde garde tous les fichiers de ta partie. Tu reviens devant un boss autant de fois que tu veux, et rien n'est écrasé sans copie."),
    ...conf.suggestions.map(s => h('div.cand', {}, h('div', {}, h('b', {}, 'Dossier trouvé'), h('small', {}, `${s.dir} · ${plural(s.count, 'fichier')}, modifié le ${new Date(s.modified).toLocaleString('fr-FR', { dateStyle: 'short', timeStyle: 'short' })}`)), btn('Utiliser ce dossier', () => choose(s.dir), '.main'))),
    btn('Choisir un autre dossier', () => choose(null)));
  const load = p => btn('Charger', async () => { const n = await call('load_point', { id: p.id }); if (n) { toast(`« ${n} » en place. Si tu n'étais pas au menu principal du jeu, vas-y et recharge.`); refresh(); } });
  const del = p => sure('Supprimer', async () => { await call('delete_point', { id: p.id }); refresh(); });
  const name = h('input', { placeholder: 'Avant tel boss…', ariaLabel: 'Nom du point' });
  const boss = h('select', { ariaLabel: 'Boss lié' }, h('option', { value: '' }, 'Sans boss'), g.targets.map(t => h('option', { value: t.id }, t.name)));
  for (const el of [name]) { el.onfocus = () => st.editing = true; el.onblur = () => st.editing = false; }
  const save = async () => { if (await call('create_point', { game: g.id, name: name.value, target: boss.value ? +boss.value : null })) { st.editing = false; toast('Point enregistré.'); refresh(); } };
  name.onkeydown = ev => { if (ev.key === 'Enter') save(); };
  const label = p => { const i = h('input.bare', { value: p.name, ariaLabel: 'Renommer' }); i.onfocus = () => st.editing = true; i.onblur = () => st.editing = false; i.onchange = () => call('rename_point', { id: p.id, name: i.value }); return i; };
  const mine = g.saves.filter(p => !p.auto), auto = g.saves.filter(p => p.auto), when = p => p.at.slice(0, 16);
  const skip = new Set(conf.skip);
  root.replaceChildren(
    ...(conf.error ? [h('p.bad', {}, conf.error)] : []),
    h('div.newpoint', {}, name, boss, btn('Enregistrer un point', save, '.main')),
    h('p.hint', {}, "Pour charger : va d'abord au menu principal du jeu, charge ici, puis continue ta partie. En pleine partie, le jeu réécrirait par-dessus. Pour enregistrer, le menu est aussi le plus sûr."),
    table(['Nom', 'Boss', 'Date', 'Taille', '', ''], mine.map(p => [label(p), p.target, when(p), megas(p.size), load(p), del(p)]), 'Aucun point pour le moment.'),
    ...(auto.length ? [h('h2', {}, 'Copies automatiques'), h('p.hint', {}, 'Ta partie telle qu’elle était juste avant chaque chargement. Les 10 dernières sont gardées.'),
      table(['Copie', 'Date', 'Taille', ''], auto.map(p => [p.name, when(p), megas(p.size), load(p)]))] : []),
    h('details', {}, h('summary', {}, `Dossier et fichiers suivis (${conf.files.length - conf.files.filter(f => skip.has(f.rel)).length} sur ${conf.files.length})`),
      h('p.hint', {}, conf.dir), h('div', {}, conf.files.map(f => h('label.check', {}, h('input', { type: 'checkbox', checked: !skip.has(f.rel), onchange: ev => {
        ev.target.checked ? skip.delete(f.rel) : skip.add(f.rel); call('set_save_skip', { game: g.id, skip: [...skip] }); } }), h('span', {}, f.rel), h('small', {}, megas(f.size))))),
      btn('Changer de dossier', () => choose(null))));
}
const endEdit = () => { st.editing = false; refresh(); };

function editCategory(g, c) {
  st.editing = true;
  const name = h('input', { value: c?.name ?? '', placeholder: 'any%, tous les boss…' });
  const rows = h('div.splits');
  const add = (s = { id: null, name: '', note: '' }, focus) => {
    const n = h('input', { value: s.name, placeholder: 'Nom du split' });
    const r = h('div.split', {}, n, h('input', { value: s.note, placeholder: 'Note affichée en jeu (facultatif)' }),
      btn('↑', () => r.previousSibling && r.previousSibling.before(r), '.quiet'), btn('↓', () => r.nextSibling && r.nextSibling.after(r), '.quiet'),
      btn('✕', () => r.remove(), '.quiet'));
    r.split = s.id;
    n.onkeydown = ev => { if (ev.key === 'Enter') add(undefined, true); };
    rows.append(r); if (focus) n.focus();
  };
  (c?.splits ?? [undefined]).forEach(s => add(s));
  $('view').replaceChildren(h('h1', {}, c ? `Modifier ${c.name}` : 'Nouvelle catégorie'), field('Nom', name),
    h('h2', {}, 'Splits, dans l’ordre'), h('p.hint', {}, 'Entrée ajoute une ligne. Le dernier split arrête le chrono.'), rows,
    h('div.actions', {}, btn('+ Split', () => add(undefined, true)), btn('Enregistrer', async () => {
      const splits = [...rows.children].map(r => ({ id: r.split, name: r.children[0].value, note: r.children[1].value }));
      const id = await call('save_category', { id: c?.id ?? null, game: g.id, name: name.value, splits });
      if (id) { st.cat = id; endEdit(); }
    }, '.main'), btn('Annuler', endEdit)));
  name.focus();
}

function editTarget(g, t) {
  st.editing = true;
  const name = h('input', { value: t?.name ?? '', placeholder: 'Nom du boss ou du passage' });
  const note = h('textarea', { value: t?.note ?? '', rows: 5, placeholder: 'Patterns, fenêtres, build… affiché dans l’overlay complet' });
  $('view').replaceChildren(h('h1', {}, t ? `Modifier ${t.name}` : 'Nouveau boss ou passage'), field('Nom', name), field('Note', note),
    h('div.actions', {}, btn('Enregistrer', async () => {
      if (await call('save_target', { id: t?.id ?? null, game: g.id, name: name.value, note: note.value })) endEdit();
    }, '.main'), btn('Annuler', endEdit)));
  name.focus();
}

function notesView(g) {
  st.editing = true; // une session en fond ne doit pas effacer la saisie
  const notes = h('textarea', { value: g.notes, rows: 14, placeholder: 'Routes, stratégies, builds, liens vidéo…' });
  const name = h('input', { value: g.name }), args = h('input', { value: g.args, placeholder: 'vide dans la plupart des cas' });
  return [field('Notes', notes), field('Nom du jeu', name), field('Arguments de lancement (utile pour un émulateur)', args), h('p.hint', {}, g.exe),
    h('div.actions', {}, btn('Enregistrer', async () => {
      if (!name.value.trim()) return toast('Donne un nom au jeu.');
      if (await call('update_game', { id: g.id, name: name.value, args: args.value, notes: notes.value })) { toast('Enregistré.'); refresh(); }
    }, '.main'), sure('Retirer ce jeu', async () => { await call('archive', { kind: 'game', id: g.id, archived: true }); go('all'); }))];
}

// ---------- Focus ----------
/** Boutons de session ; la touche est écrite dans le Focus, en infobulle dans la barre où la place manque. */
const controls = (s, keys) => commands(s).filter(([a]) => keys || a !== 'skip' || s.zones).map(([a, label]) =>
  h('button' + (a === 'split' ? '.main' : ''), { title: keyName(s.keys[a]), onclick: () => call('action', { name: a }) }, label, keys && h('kbd', {}, keyName(s.keys[a]))));
function focusView() {
  const on = st.focus && st.page === 'game', g = st.game;
  document.body.classList.toggle('focused', on);
  if (!on) return $('focus').replaceChildren();
  const s = live.s?.gameId === g.id ? live.s : null, c = category(g), m = lead(g);
  let top, big, under, bottom;
  if (s?.kind === 'run') {
    const cur = s.splits.find(x => !x.done), last = s.splits.findLast(x => x.delta != null);
    top = cur ? cur.name : 'Run terminée'; bottom = track(s.splits, true);
    under = last ? h('span.pill' + (last.gold ? '.gold' : last.delta <= 0 ? '.good' : '.bad'), {}, `${fmtDelta(last.delta)} sur ${last.name}`) : h('span.pill', {}, plural(s.deaths, 'mort'));
  } else if (s?.kind === 'discovery') {
    top = m.title; under = h('span.pill', {}, plural(s.deaths, 'mort'));
  } else if (s) {
    top = s.title; under = h('span.pill' + (s.last == null ? '' : s.last ? '.good' : '.bad'), {}, `${s.wins} sur ${plural(s.tries, 'essai')} cette session`);
    bottom = s.note && h('p.note', {}, s.note);
  } else {
    top = m.title; big = m.big ?? h('span.words', {}, m.words); under = m.sub;
    bottom = modeOf(g) === 'run' && c && track(c.splits, true);
  }
  $('focus').replaceChildren(
    h('div.row', {}, h('b', {}, g.name), viewToggle()),
    h('div.mid', {}, h('h2', {}, top), s ? h('div.giant', { 'data-t': '' }) : h('div.giant', {}, big), h('div', {}, under)),
    h('div', {}, bottom), h('div.dock', {}, s ? controls(s, true) : [btn(...m.start, '.main'), modePills(g), modeOf(g) === 'run' && catPills(g)].filter(Boolean)));
  tickLive($('focus'));
}

// ---------- Réglages ----------
const pick = (title, key, options) => [h('h2', {}, title), h('div.toggle', {}, options.map(([v, l]) =>
  btn(l, () => { localStorage[key] = v; theme(); refresh(); }, (localStorage[key] || '') === v ? '.on' : '')))];

function settingsView() {
  const keyBtn = k => {
    const b = btn(keyName(k.key), () => {
      b.textContent = 'Appuie sur une touche…';
      const on = async ev => {
        ev.preventDefault();
        if (['Control', 'Shift', 'Alt', 'Meta'].includes(ev.key)) return;
        removeEventListener('keydown', on, true);
        if (ev.key !== 'Escape') {
          const mods = [ev.ctrlKey && 'Control', ev.altKey && 'Alt', ev.shiftKey && 'Shift'].filter(Boolean);
          // Une lettre est lue telle qu'elle est écrite sur le clavier (AZERTY compris), pas par sa position américaine.
          const code = /^[a-z]$/i.test(ev.key) ? 'Key' + ev.key.toUpperCase() : ev.code;
          if (/^(Key[A-Z]|Digit\d|Numpad\w+|F\d+|Arrow\w+|Space|Insert|Delete|Home|End|PageUp|PageDown)$/.test(code))
            await call('set_key', { action: k.action, key: [...mods, code].join('+') });
          else toast('Touche non prise en charge. Prends une lettre, un chiffre, une touche F ou le pavé numérique.');
        }
        refresh();
      };
      addEventListener('keydown', on, true);
    }, '.key');
    return b;
  };
  const corners = { tl: 'Haut gauche', tr: 'Haut droite', bl: 'Bas gauche', br: 'Bas droite' };
  return [h('h1', {}, 'Réglages'), h('h2', {}, 'Touches'),
    h('p.hint', {}, 'Actives seulement pendant une session. Pour le pavé numérique, Verr Num doit être allumé. Clique sur une touche pour la changer, Échap pour annuler.'),
    table(['Action', 'Touche'], st.lib.keys.map(k => [LABELS[k.action], keyBtn(k)])),
    pick("Fond de l'app", 'night', [['', 'Blanc'], ['1', 'Noir']]), pick("Fond de l'overlay", 'overlayWhite', [['', 'Noir'], ['1', 'Blanc']]),
    h('h2', {}, "Position de l'overlay"), h('p.hint', {}, 'En jeu, attrape le chrono à la souris et pose-le où tu veux. Ces boutons le remettent dans un coin.'), h('div.toggle', {}, Object.entries(corners).map(([k, l]) =>
      btn(l, async () => { await call('set_corner', { corner: k }); refresh(); }, st.lib.corner === k ? '.on' : ''))),
    st.lib.archived.length > 0 && [h('h2', {}, 'Retirés'), table(['Nom', 'Où', ''], st.lib.archived.map(a => [a.name, a.label,
      btn('Remettre', async () => { await call('archive', { kind: a.kind, id: a.id, archived: false }); refresh(); })]))]];
}

// ---------- Session en cours ----------
function bar(s) {
  live.set(s);
  $('bar').replaceChildren(...(s ? [h('div.session', {}, h('span', {}, `${s.game} · ${s.title}${s.zones?.length > 1 && s.goal > 1 ? ` ${s.streak}/${s.goal}` : ''}`), h('b.clock', { 'data-t': '' }), h('div.actions', {}, controls(s))),
    s.keyErrors.length > 0 && h('p.bad', {}, `Touches prises par une autre app : ${s.keyErrors.join(', ')}. Change-les dans les réglages.`)].filter(Boolean) : []));
  tickLive(document);
}
setInterval(() => tickLive(document), 50);

listen('session', ev => {
  bar(ev.payload);
  if (st.focus) focusView();
  if (!st.editing && st.page !== 'settings' && st.page !== 'add') refresh();
});
listen('notice', ev => toast(ev.payload));
listen('problem', ev => toast(ev.payload));
listen('running', ev => {
  if (!st.lib) return;
  st.lib.running = ev.payload.running;
  const started = ev.payload.started[0];
  if (started && started !== st.id && !st.editing && !live.s && st.page !== 'add') go('game', started); else side();
});
invoke('session').then(bar);
refresh();
