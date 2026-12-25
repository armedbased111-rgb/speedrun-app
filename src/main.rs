#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod db;
mod engine;
mod games;
mod overlay;
mod saves;

use engine::{Journey, Run, Status};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering::Relaxed}, Mutex, OnceLock}, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

type Res<T> = Result<T, String>;
fn e(x: impl std::fmt::Display) -> String { x.to_string() }

fn now() -> i64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as i64
}

struct Zone { target: i64, name: String, note: String }

/// Un essai, et où en était la boucle avant lui, pour pouvoir l'annuler.
struct Try { id: i64, success: bool, at: usize, streak: i64, laps: i64 }

/// Practice : une zone seule, ou plusieurs qui tournent en boucle.
struct Training {
    zones: Vec<Zone>, at: usize,
    /// Réussites d'affilée sur la zone en cours, et combien il en faut pour passer à la suivante.
    streak: i64, goal: i64, laps: i64,
    /// L'essai suivant démarre tout seul.
    auto: bool,
    since: Option<i64>, tries: Vec<Try>, last: Option<(bool, Option<i64>)>, last_press: i64,
}

impl Training {
    fn new(zones: Vec<Zone>, goal: i64, auto: bool) -> Self {
        Training { zones, at: 0, streak: 0, goal: goal.max(1), laps: 0, auto, since: None, tries: vec![], last: None, last_press: -1000 }
    }
    fn zone(&self) -> &Zone { &self.zones[self.at] }
    fn next(&mut self) {
        self.streak = 0;
        self.at = (self.at + 1) % self.zones.len();
        if self.at == 0 { self.laps += 1; }
    }
    /// (réussites, essais) de la session sur une zone.
    fn score(&self, i: usize) -> (usize, usize) {
        let z = self.tries.iter().filter(|x| x.at == i);
        (z.clone().filter(|x| x.success).count(), z.count())
    }
}

enum Mode { Run { category: i64, run_id: Option<i64>, run: Run }, Training(Training), Discovery(Journey) }

struct Session { game_id: i64, game: String, title: String, note: String, mode: Mode }

/// Ordre des verrous : toujours `session` avant `db`.
struct App {
    dir: PathBuf,
    /// Une seule opération sur les sauvegardes à la fois.
    saving: Mutex<()>,
    db: Mutex<Connection>,
    session: Mutex<Option<Session>>,
    running: Mutex<BTreeSet<i64>>,
    key_errors: Mutex<Vec<String>>,
    /// Commandes de l'overlay : souris dessus, ou gardées ouvertes par la touche.
    hover: AtomicBool,
    pinned: AtomicBool,
    dragging: AtomicBool,
    /// Zone vraiment occupée dans la fenêtre de l'overlay, en pixels logiques.
    hot: Mutex<(f64, f64)>,
}

/// (action, touche par défaut)
const KEYS: [(&str, &str); 11] = [
    ("split", "Numpad1"), ("death", "Numpad2"), ("undo", "Numpad3"), ("skip", "Numpad4"),
    ("pause", "Numpad5"), ("reset", "Numpad9"), ("overlay", "Numpad0"),
    ("help", "Numpad7"), ("end", "Control+Numpad9"), ("save", "NumpadAdd"), ("load", "NumpadSubtract"),
];

fn key_of(c: &Connection, action: &str, default: &str) -> String { db::setting(c, &format!("key.{action}"), default) }

// ---------- Session ----------

fn snapshot(app: &App) -> Value {
    let t = now();
    let guard = app.session.lock().unwrap();
    let Some(s) = guard.as_ref() else { return Value::Null };
    let c = app.db.lock().unwrap();
    let mut v = json!({ "gameId": s.game_id, "corner": db::setting(&c, "corner", "tr"), "game": s.game, "title": s.title, "note": s.note,
        "overlay": db::setting(&c, "overlay", "mini"),
        "keys": KEYS.iter().map(|(a, d)| (a.to_string(), key_of(&c, a, d).into())).collect::<serde_json::Map<_, _>>(), "keyErrors": *app.key_errors.lock().unwrap() });
    match &s.mode {
        Mode::Run { run, category, run_id } => {
            let (runs, finished): (i64, i64) = c.query_row("SELECT COUNT(*), COUNT(total_ms) FROM runs WHERE category_id=?1", [category],
                |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default();
            v["number"] = (runs + run_id.is_none() as i64).into();
            v["finished"] = finished.into();
            let splits: Vec<Value> = run.splits.iter().enumerate().map(|(i, sp)| json!({
                "name": sp.name, "note": sp.note, "pb": sp.pb, "time": run.times.get(i).copied().flatten(),
                "done": i < run.times.len(), "delta": run.delta(i), "gold": run.is_gold(i), "deaths": run.split_deaths[i],
            })).collect();
            v["kind"] = "run".into();
            v["category"] = (*category).into();
            v["status"] = json!(run.status);
            v["ticking"] = (run.status == Status::Running).into();
            v["elapsed"] = run.elapsed(t).into();
            v["deaths"] = run.deaths.into();
            v["splits"] = splits.into();
        }
        Mode::Training(tr) => {
            let all = db::rows(&c, "SELECT COUNT(*) tries, COALESCE(SUM(success),0) wins,
                MIN(CASE WHEN success THEN duration_ms END) best FROM attempts WHERE target_id=?1", [tr.zone().target])
                .ok().and_then(|mut r| r.pop()).unwrap_or(Value::Null);
            v["kind"] = "training".into();
            v["title"] = tr.zone().name.clone().into();
            v["note"] = tr.zone().note.clone().into();
            v["zones"] = tr.zones.iter().enumerate().map(|(i, z)| { let (wins, tries) = tr.score(i); json!({ "name": z.name, "wins": wins, "tries": tries, "now": i == tr.at }) }).collect::<Vec<_>>().into();
            v["streak"] = tr.streak.into();
            v["goal"] = tr.goal.into();
            v["laps"] = tr.laps.into();
            v["saves"] = c.query_row("SELECT save_dir IS NOT NULL FROM games WHERE id=?1", [s.game_id], |r| r.get::<_, bool>(0)).unwrap_or(false).into();
            v["status"] = if tr.since.is_some() { "running" } else { "ready" }.into();
            v["ticking"] = tr.since.is_some().into();
            v["elapsed"] = tr.since.map_or(tr.last.and_then(|l| l.1).unwrap_or(0), |s| t - s).into();
            v["all"] = all;
            v["tries"] = tr.tries.len().into();
            v["wins"] = tr.tries.iter().filter(|x| x.success).count().into();
            v["last"] = tr.last.map(|l| l.0).into();
        }
        Mode::Discovery(j) => {
            let (days, today): (i64, i64) = c.query_row("SELECT COUNT(*), COALESCE(SUM(CASE WHEN day=date('now','localtime') THEN ms END),0)
                FROM journey_days WHERE journey_id=?1", [j.id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default();
            v["kind"] = "discovery".into();
            v["journey"] = j.id.into();
            v["linked"] = j.linked.into();
            v["byHand"] = j.by_hand.into();
            v["status"] = json!(j.status());
            v["ticking"] = (j.status() == Status::Running).into();
            v["elapsed"] = j.elapsed(t).into();
            v["deaths"] = j.deaths.into();
            v["days"] = days.max(1).into();
            v["today"] = (today + j.elapsed(t) - j.saved).into();
        }
    }
    v
}

/// Montre ou cache les commandes. La souris n'atteint l'overlay que lorsqu'elle est posée dessus :
/// le reste du temps, les clics vont au jeu.
fn show_commands(h: &AppHandle) {
    let app = h.state::<App>();
    let hover = app.hover.load(Relaxed);
    if let Some(w) = h.get_webview_window("overlay") { let _ = w.set_ignore_cursor_events(!hover); }
    let _ = h.emit("commands", hover || app.pinned.load(Relaxed));
}

fn emit(h: &AppHandle) { let _ = h.emit("session", snapshot(&h.state::<App>())); }

fn begin(h: &AppHandle, session: Session) -> Res<()> {
    let app = h.state::<App>();
    // La découverte s'ouvre toute seule : elle laisse la place à une run ou une practice.
    let yields = matches!(app.session.lock().unwrap().as_ref(), Some(Session { mode: Mode::Discovery(_), .. }));
    if yields { finish(h)?; }
    {
        let mut g = app.session.lock().unwrap();
        if g.is_some() { return Err("Une session est déjà ouverte : ferme-la d'abord.".into()); }
        *g = Some(session);
    }
    // Les touches ne sont prises que pendant une session : le reste du temps le clavier est libre.
    let mut errors = vec![];
    for (a, d) in KEYS {
        let k = key_of(&app.db.lock().unwrap(), a, d);
        if h.global_shortcut().register(k.as_str()).is_err() { errors.push(k); }
    }
    *app.key_errors.lock().unwrap() = errors;
    let _ = overlay::place(h);
    if let Some(w) = h.get_webview_window("overlay") {
        let _ = w.show();
        let _ = w.set_always_on_top(true);
    }
    show_commands(h);
    emit(h);
    Ok(())
}

fn act(h: &AppHandle, action: &str) -> Res<()> {
    let t = now(); // pris avant tout verrou : c'est l'instant de l'appui
    let app = h.state::<App>();
    match action {
        "help" => { app.pinned.fetch_xor(true, Relaxed); show_commands(h); return Ok(()) }
        "end" => return finish(h),
        "save" | "load" => return quick_save(h, action == "load"),
        _ => {}
    }
    {
        let mut guard = app.session.lock().unwrap();
        let Some(s) = guard.as_mut() else { return Ok(()) };
        let mut c = app.db.lock().unwrap();
        if action == "overlay" {
            let next = if db::setting(&c, "overlay", "mini") == "mini" { "full" } else { "mini" };
            db::set_setting(&c, "overlay", next).map_err(e)?;
        } else {
            match &mut s.mode {
                Mode::Run { category, run_id, run } => {
                    if action == "reset" {
                        if run.status != Status::Ready {
                            db::save_run(&mut c, *run_id, *category, run, t).map_err(e)?;
                            *run = Run::new(db::load_splits(&c, *category).map_err(e)?);
                            *run_id = None;
                        }
                    } else {
                        let changed = match action {
                            "split" => run.split(t),
                            "skip" => run.skip(),
                            "undo" => run.undo(),
                            "pause" => run.pause(t),
                            "death" => run.death(),
                            _ => false,
                        };
                        if changed { *run_id = Some(db::save_run(&mut c, *run_id, *category, run, t).map_err(e)?); }
                    }
                }
                Mode::Training(tr) => training(tr, action, t, &c).map_err(e)?,
                Mode::Discovery(j) => discovery(j, action, t, &c).map_err(e)?,
            }
        }
    }
    emit(h);
    Ok(())
}

/// split ou pause = départ, pause, reprise. reset = pause : rien ne remet une partie à zéro.
fn discovery(j: &mut Journey, action: &str, t: i64, c: &Connection) -> rusqlite::Result<()> {
    match action {
        "split" | "pause" => { let ms = j.toggle(t); db::add_journey(c, j.id, ms, 0)? }
        "reset" => { let ms = j.pause(t); db::add_journey(c, j.id, ms, 0)? }
        "death" if j.by_hand && j.status() != Status::Ready => { db::add_journey(c, j.id, 0, 1)?; j.deaths += 1; j.mine += 1; }
        "undo" if j.mine > 0 => { db::undo_journey_death(c, j.id)?; j.deaths -= 1; j.mine -= 1; }
        _ => {}
    }
    Ok(())
}

/// split = lance l'essai, puis « réussi ». death = « mort ». undo = efface le dernier essai de la session.
fn training(tr: &mut Training, action: &str, t: i64, c: &Connection) -> rusqlite::Result<()> {
    let result = match action {
        "split" | "death" if t - tr.last_press < 300 => return Ok(()),
        "split" if tr.since.is_none() => { tr.since = Some(t); tr.last_press = t; return Ok(()) }
        "split" => true,
        "death" => false,
        "undo" => {
            if let Some(x) = tr.tries.pop() {
                c.execute("DELETE FROM attempts WHERE id=?1", [x.id])?;
                (tr.at, tr.streak, tr.laps) = (x.at, x.streak, x.laps);
            }
            tr.last = None;
            return Ok(());
        }
        "skip" if tr.zones.len() > 1 => { tr.next(); tr.last = None; tr.since = None; return Ok(()) }
        "reset" | "pause" => { tr.since = None; tr.last = None; return Ok(()) }
        _ => return Ok(()),
    };
    let ms = tr.since.map(|s| t - s);
    c.execute("INSERT INTO attempts(target_id, at, success, duration_ms) VALUES(?1, unixepoch(), ?2, ?3)",
        params![tr.zone().target, result, ms])?;
    tr.tries.push(Try { id: c.last_insert_rowid(), success: result, at: tr.at, streak: tr.streak, laps: tr.laps });
    tr.last = Some((result, ms));
    tr.streak = if result { tr.streak + 1 } else { 0 };
    if tr.zones.len() > 1 && tr.streak >= tr.goal { tr.next(); }
    tr.since = tr.auto.then_some(t);
    tr.last_press = t;
    Ok(())
}

#[tauri::command]
async fn start_run(h: AppHandle, category: i64) -> Res<()> {
    let s = {
        let app = h.state::<App>();
        let c = app.db.lock().unwrap();
        let (title, game, game_id): (String, String, i64) = c.query_row(
            "SELECT c.name, g.name, g.id FROM categories c JOIN games g ON g.id=c.game_id WHERE c.id=?1",
            [category], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?;
        let run = Run::new(db::load_splits(&c, category).map_err(e)?);
        if run.splits.is_empty() { return Err("Ajoute au moins un split.".into()); }
        Session { game_id, game, title, note: String::new(), mode: Mode::Run { category, run_id: None, run } }
    };
    begin(&h, s)
}

#[tauri::command]
async fn start_training(h: AppHandle, target: i64) -> Res<()> { practice(&h, &[target], 1, false) }

#[tauri::command]
async fn start_practice(h: AppHandle, targets: Vec<i64>, goal: i64, auto: bool) -> Res<()> { practice(&h, &targets, goal, auto) }

fn practice(h: &AppHandle, targets: &[i64], goal: i64, auto: bool) -> Res<()> {
    let s = {
        let app = h.state::<App>();
        let c = app.db.lock().unwrap();
        let mut zones = vec![];
        let mut place = None;
        for id in targets {
            let (z, game, game_id) = c.query_row(
                "SELECT t.name, t.note, g.name, g.id FROM targets t JOIN games g ON g.id=t.game_id WHERE t.id=?1",
                [id], |r| Ok((Zone { target: *id, name: r.get(0)?, note: r.get(1)? }, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))).map_err(e)?;
            zones.push(z);
            place = Some((game, game_id));
        }
        let (game, game_id) = place.ok_or("Choisis au moins un boss ou une zone.")?;
        Session { game_id, game, title: String::new(), note: String::new(), mode: Mode::Training(Training::new(zones, goal, auto)) }
    };
    begin(h, s)
}

fn new_journey(c: &Connection, game: i64) -> Res<i64> {
    c.execute("INSERT INTO journeys(game_id,name,started_at,updated_at)
        SELECT ?1, 'Partie ' || (COUNT(*)+1), unixepoch(), unixepoch() FROM journeys WHERE game_id=?1", [game]).map_err(e)?;
    Ok(c.last_insert_rowid())
}

/// Sans id : nouvelle partie, au chrono. Avec : on reprend là où elle en était.
#[tauri::command]
async fn start_discovery(h: AppHandle, game: i64, id: Option<i64>) -> Res<()> {
    let app = h.state::<App>();
    if matches!(app.session.lock().unwrap().as_ref(), Some(s) if !matches!(s.mode, Mode::Discovery(_))) { return Err("Une session est déjà ouverte : ferme-la d'abord.".into()); }
    let id = match id { Some(id) => id, None => new_journey(&app.db.lock().unwrap(), game)? };
    open_journey(&h, id)
}

fn open_journey(h: &AppHandle, id: i64) -> Res<()> {
    let s = {
        let app = h.state::<App>();
        let running = app.running.lock().unwrap().clone();
        let c = app.db.lock().unwrap();
        let (title, game, game_id, linked, by_hand) = c.query_row("SELECT j.name, g.name, g.id, j.save_file IS NOT NULL, j.save_deaths IS NULL FROM journeys j JOIN games g ON g.id=j.game_id WHERE j.id=?1",
            [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(e)?;
        let (ms, deaths) = db::journey_total(&c, id).map_err(e)?;
        let mut j = Journey::new(id, ms, deaths, linked);
        j.by_hand = by_hand;
        if linked && running.contains(&game_id) { j.start(now()); }
        Session { game_id, game, title, note: String::new(), mode: Mode::Discovery(j) }
    };
    begin(h, s)
}

/// Les parties qu'on sait lire dans les sauvegardes du jeu, la dernière jouée d'abord.
fn sources(h: &AppHandle, game: i64) -> Res<Vec<saves::Party>> {
    let app = h.state::<App>();
    let dir = match save_place(&app, game) {
        Ok((d, _)) => Some(d),
        Err(_) => {
            let (exe, name): (String, String) = app.db.lock().unwrap().query_row("SELECT exe, name FROM games WHERE id=?1", [game], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
            saves::suggest(&exe, &name, &roots(h)?).into_iter().next()
        }
    };
    let used: Vec<String> = app.db.lock().unwrap().prepare("SELECT save_file FROM journeys WHERE game_id=?1 AND save_file IS NOT NULL")
        .and_then(|mut s| s.query_map([game], |r| r.get(0))?.collect()).map_err(e)?;
    let mut p = dir.map(|d| saves::parties(&d)).unwrap_or_default();
    p.retain(|p| !saves::is_copy(&p.file) && p.ms > 0 && !used.contains(&p.key));
    // Dans un même fichier, tous les personnages ont la même date : le plus joué d'abord.
    p.sort_by_key(|p| (-p.at, -p.ms));
    Ok(p)
}

#[tauri::command]
async fn journey_sources(h: AppHandle, game: i64) -> Res<Value> {
    let p = sources(&h, game)?;
    Ok(p.iter().map(|p| json!({ "key": p.key, "who": p.name, "level": p.level, "name": p.file.file_name().unwrap_or_default().to_string_lossy(), "at": p.at, "ms": p.ms, "deaths": p.deaths })).collect::<Vec<_>>().into())
}

/// Branche une partie sur sa sauvegarde. Le fichier est seulement lu.
#[tauri::command]
async fn follow_save(h: AppHandle, game: i64, key: String) -> Res<()> {
    let app = h.state::<App>();
    let id = link(&app, game, &key)?;
    let ready = app.running.lock().unwrap().contains(&game) && app.session.lock().unwrap().is_none();
    if ready { open_journey(&h, id)?; }
    Ok(())
}

fn link(app: &App, game: i64, key: &str) -> Res<i64> {
    let file = saves::key_file(key);
    let mut all = saves::parties(file.parent().ok_or("Fichier introuvable.")?);
    let at = all.iter().position(|p| p.key == key).ok_or("Impossible de lire le temps de jeu dans cette sauvegarde.")?;
    let last = all.swap_remove(at);
    let read = |p: &saves::Party| db::Counters { at: p.at, ms: p.ms, deaths: p.deaths };
    // Elden Ring a une sauvegarde par mod (.sl2, .co2) : seules les copies du même fichier racontent la même partie.
    let same = |p: &saves::Party| p.slot == last.slot && (p.name.is_none() || p.file.to_string_lossy().starts_with(&*last.file.to_string_lossy()));
    let history: Vec<_> = all.iter().filter(|p| same(p)).map(read).collect();
    let id = {
        let mut c = app.db.lock().unwrap();
        let tx = c.transaction().map_err(e)?;
        let id = new_journey(&tx, game)?;
        if let Some(n) = last.name.as_ref().filter(|n| !n.trim().is_empty()) { tx.execute("UPDATE journeys SET name=?2 WHERE id=?1", params![id, n]).map_err(e)?; }
        db::link_journey(&tx, id, key, &history, read(&last)).map_err(e)?;
        tx.execute("UPDATE journeys SET started_at=COALESCE((SELECT unixepoch(MIN(day)||' 12:00','utc') FROM journey_days WHERE journey_id=?1), started_at) WHERE id=?1", [id]).map_err(e)?;
        tx.commit().map_err(e)?;
        id
    };
    Ok(id)
}

#[tauri::command]
fn set_follow(app: State<App>, id: i64, on: bool) -> Res<()> {
    app.db.lock().unwrap().execute("UPDATE journeys SET follow=?2 WHERE id=?1", params![id, on]).map_err(e)?;
    Ok(())
}

/// Relit les sauvegardes suivies qui ont changé. Vrai si l'affichage doit suivre.
fn sync_saves(app: &App) -> bool {
    let list: Vec<(i64, i64, String, i64, i64)> = app.db.lock().unwrap()
        .prepare("SELECT id, game_id, save_file, save_at, save_ms FROM journeys WHERE save_file IS NOT NULL AND ended=0")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect()).unwrap_or_default();
    let mut changed = false;
    for (id, game, file, at, ms) in list {
        let Some(m) = saves::modified(saves::key_file(&file)) else { continue };
        if m == at { continue; }
        // Illisible = le jeu est en train d'écrire : on repassera dans 5 s.
        let Some(p) = saves::read(saves::key_file(&file)).into_iter().find(|p| p.key == file) else { continue };
        let (new_ms, deaths) = (p.ms, p.deaths);
        if m < at && new_ms == ms { continue; }
        let mut s = app.session.lock().unwrap();
        let c = app.db.lock().unwrap();
        let other = matches!(s.as_ref(), Some(x) if x.game_id == game && !matches!(x.mode, Mode::Discovery(_)));
        if db::follow_journey(&c, id, db::Counters { at: m, ms: new_ms, deaths }, !other).is_err() { continue; }
        changed = true;
        if let Some(Session { mode: Mode::Discovery(j), .. }) = s.as_mut() {
            if j.id == id {
                let Ok((total, deaths)) = db::journey_total(&c, id) else { continue };
                let age = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64 - m);
                j.sync(total, deaths, now(), age.clamp(0, 15_000));
            }
        }
    }
    changed
}

/// Premier lancement d'un jeu sans run ni partie : on ouvre sa découverte. Une seule fois : si on la supprime, elle ne revient pas.
fn first_journey(h: &AppHandle, game: i64) -> Option<i64> {
    let app = h.state::<App>();
    let flag = format!("first.{game}");
    {
        let c = app.db.lock().unwrap();
        let used: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM journeys WHERE game_id=?1) OR EXISTS(SELECT 1 FROM categories WHERE game_id=?1 AND archived=0)", [game], |r| r.get(0)).ok()?;
        if used || db::setting(&c, &flag, "") == "1" { return None; }
        db::set_setting(&c, &flag, "1").ok()?;
    }
    let last = sources(h, game).ok().and_then(|p| p.into_iter().next());
    match last { Some(p) => link(&app, game, &p.key), None => new_journey(&app.db.lock().unwrap(), game) }.ok()
}

fn journey_open(app: &App, id: i64) -> Res<()> {
    match app.session.lock().unwrap().as_ref() {
        Some(Session { mode: Mode::Discovery(j), .. }) if j.id == id => Err("Cette partie est ouverte : termine la session d'abord.".into()),
        _ => Ok(()),
    }
}

#[tauri::command]
fn save_journey(app: State<App>, id: i64, name: String, ended: bool) -> Res<()> {
    if name.trim().is_empty() { return Err("Il faut un nom.".into()); }
    journey_open(&app, id)?;
    app.db.lock().unwrap().execute("UPDATE journeys SET name=?2, ended=?3 WHERE id=?1", params![id, name.trim(), ended]).map_err(e)?;
    Ok(())
}

#[tauri::command]
fn delete_journey(app: State<App>, id: i64) -> Res<()> {
    journey_open(&app, id)?;
    app.db.lock().unwrap().execute("DELETE FROM journeys WHERE id=?1", [id]).map_err(e)?;
    Ok(())
}

/// La boucle choisie pour un jeu, retrouvée la fois d'après.
#[tauri::command]
fn save_practice(app: State<App>, game: i64, value: Value) -> Res<()> {
    db::set_setting(&app.db.lock().unwrap(), &format!("practice.{game}"), &value.to_string()).map_err(e)
}

#[tauri::command]
async fn action(h: AppHandle, name: String) -> Res<()> { act(&h, &name) }

fn finish(h: &AppHandle) -> Res<()> {
    act(h, "reset")?; // enregistre la run en cours
    let app = h.state::<App>();
    *app.session.lock().unwrap() = None;
    app.hover.store(false, Relaxed);
    app.pinned.store(false, Relaxed);
    show_commands(h);
    let _ = h.global_shortcut().unregister_all();
    if let Some(w) = h.get_webview_window("overlay") { let _ = w.hide(); }
    emit(h);
    Ok(())
}

#[tauri::command]
async fn end_session(h: AppHandle) -> Res<()> { finish(&h) }

#[tauri::command]
fn session(app: State<App>) -> Value { snapshot(&app) }

/// L'overlay annonce la zone qu'il occupe vraiment : le reste de sa fenêtre est transparent.
#[tauri::command]
fn hot_overlay(app: State<App>, width: f64, height: f64) { *app.hot.lock().unwrap() = (width, height); }

#[tauri::command]
async fn place_overlay(h: AppHandle) -> Res<()> { overlay::place(&h).map_err(e) }

#[tauri::command]
async fn drag_overlay(h: AppHandle, width: f64, height: f64) -> Res<String> {
    tauri::async_runtime::spawn_blocking(move || overlay::drag(&h, width, height)).await.map_err(e)?
}

// ---------- Bibliothèque ----------

#[tauri::command]
async fn pick_exe(h: AppHandle) -> Option<games::Candidate> {
    let f = h.dialog().file().add_filter("Jeu", &["exe"]).blocking_pick_file()?;
    Some(games::candidate(&f.into_path().ok()?))
}

#[tauri::command]
async fn pick_folder(h: AppHandle) -> Option<Vec<games::Candidate>> {
    let f = h.dialog().file().blocking_pick_folder()?;
    Some(games::scan(&f.into_path().ok()?))
}

#[tauri::command]
async fn add_game(app: State<'_, App>, exe: String, name: String) -> Res<i64> {
    let exe = exe.replace('/', "\\"); // la détection compare avec les chemins de Windows
    if !Path::new(&exe).is_file() { return Err("Cet exe n'existe pas.".into()); }
    let icon = games::icon(&exe);
    let c = app.db.lock().unwrap();
    c.execute("INSERT INTO games(name, exe, icon) VALUES(?1,?2,?3)", params![name.trim(), exe, icon]).map_err(e)?;
    Ok(c.last_insert_rowid())
}

#[tauri::command]
fn update_game(app: State<App>, id: i64, name: String, args: String, notes: String) -> Res<()> {
    app.db.lock().unwrap().execute("UPDATE games SET name=?2, args=?3, notes=?4 WHERE id=?1",
        params![id, name.trim(), args.trim(), notes]).map_err(e)?;
    Ok(())
}

/// Retirer ne détruit rien : c'est restaurable depuis les réglages.
#[tauri::command]
fn archive(app: State<App>, kind: String, id: i64, archived: bool) -> Res<()> {
    let table = match kind.as_str() { "game" => "games", "category" => "categories", "target" => "targets", _ => return Err("type inconnu".into()) };
    app.db.lock().unwrap().execute(&format!("UPDATE {table} SET archived=?2 WHERE id=?1"), params![id, archived]).map_err(e)?;
    Ok(())
}

#[tauri::command]
async fn launch_game(app: State<'_, App>, id: i64) -> Res<()> {
    let (exe, args): (String, String) = {
        let c = app.db.lock().unwrap();
        c.execute("UPDATE games SET launched_at=unixepoch() WHERE id=?1", [id]).map_err(e)?;
        c.query_row("SELECT exe, args FROM games WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?
    };
    games::launch(&exe, &args)
}

#[tauri::command]
fn library(app: State<App>) -> Res<Value> {
    let running = app.running.lock().unwrap().clone();
    let c = app.db.lock().unwrap();
    let archived = db::rows(&c, "SELECT 'game' kind, id, name, 'jeu' label FROM games WHERE archived=1
        UNION ALL SELECT 'category', c.id, c.name, g.name FROM categories c JOIN games g ON g.id=c.game_id WHERE c.archived=1
        UNION ALL SELECT 'target', t.id, t.name, g.name FROM targets t JOIN games g ON g.id=t.game_id WHERE t.archived=1", []).map_err(e)?;
    let keys: Vec<Value> = KEYS.iter().map(|(a, d)| json!({ "action": a, "key": key_of(&c, a, d) })).collect();
    Ok(json!({
        "games": db::rows(&c, "SELECT id, name, icon FROM games WHERE archived=0 ORDER BY name COLLATE NOCASE", []).map_err(e)?,
        "archived": archived, "running": running, "keys": keys, "corner": db::setting(&c, "corner", "tr"),
    }))
}

#[tauri::command]
fn game(app: State<App>, id: i64) -> Res<Value> {
    let c = app.db.lock().unwrap();
    let q = |sql: &str| db::rows(&c, sql, [id]).map_err(e);
    let mut g = q("SELECT id, name, exe, args, icon, notes, save_dir,
        (SELECT COALESCE(SUM(seconds),0) FROM playtime WHERE game_id=games.id) seconds FROM games WHERE id=?1")?
        .pop().ok_or("jeu introuvable")?;
    let mut cats = q("SELECT c.id, c.name, (SELECT MIN(total_ms) FROM runs WHERE category_id=c.id) pb,
        (SELECT COUNT(*) FROM runs WHERE category_id=c.id) runs,
        (SELECT COUNT(total_ms) FROM runs WHERE category_id=c.id) done
        FROM categories c WHERE c.game_id=?1 AND c.archived=0 ORDER BY c.id")?;
    for cat in &mut cats {
        let cid = cat["id"].as_i64().unwrap_or(0);
        let sp = db::load_splits(&c, cid).map_err(e)?;
        let deaths = |id: i64| c.query_row("SELECT COALESCE(SUM(deaths),0) FROM run_splits WHERE split_id=?1", [id], |r| r.get::<_, i64>(0)).unwrap_or(0);
        cat["splits"] = sp.iter().map(|s| json!({ "id": s.id, "deaths": deaths(s.id), "name": s.name, "note": s.note, "pb": s.pb, "best": s.best })).collect::<Vec<_>>().into();
    }
    g["categories"] = cats.into();
    g["runs"] = q("SELECT r.id, c.name category, datetime(r.started_at,'unixepoch','localtime') at, r.total_ms, r.elapsed_ms, r.deaths,
        (SELECT name FROM run_splits WHERE run_id=r.id ORDER BY pos DESC LIMIT 1) last,
        r.total_ms IS NOT NULL AND r.total_ms=(SELECT MIN(total_ms) FROM runs WHERE category_id=c.id) pb
        FROM runs r JOIN categories c ON c.id=r.category_id WHERE c.game_id=?1 AND c.archived=0 ORDER BY r.id DESC LIMIT 100")?.into();
    g["targets"] = q("SELECT t.id, t.name, t.note, COUNT(a.id) tries, COALESCE(SUM(a.success),0) wins,
        MIN(CASE WHEN a.success THEN a.duration_ms END) best,
        (SELECT COUNT(*) FROM (SELECT success FROM attempts WHERE target_id=t.id ORDER BY id DESC LIMIT 20) WHERE success) recent_wins,
        MIN(COUNT(a.id), 20) recent
        FROM targets t LEFT JOIN attempts a ON a.target_id=t.id WHERE t.game_id=?1 AND t.archived=0 GROUP BY t.id ORDER BY t.id")?.into();
    g["saves"] = q("SELECT s.id, s.name, s.target_id, t.name target, datetime(s.at,'unixepoch','localtime') at, s.files, s.size, s.auto
        FROM saves s LEFT JOIN targets t ON t.id=s.target_id WHERE s.game_id=?1 ORDER BY s.id DESC")?.into();
    g["journeys"] = q(db::JOURNEYS)?.into();
    g["journey_days"] = q("SELECT d.* FROM journey_days d JOIN journeys j ON j.id=d.journey_id WHERE j.game_id=?1 ORDER BY d.day DESC")?.into();
    g["practice"] = serde_json::from_str(&db::setting(&c, &format!("practice.{id}"), "null")).unwrap_or(Value::Null);
    g["weak"] = q(db::WEAK)?.into();
    g["days"] = q(db::DAYS)?.into();
    Ok(g)
}

#[tauri::command]
fn overview(app: State<App>) -> Res<Value> {
    let c = app.db.lock().unwrap();
    let q = |sql: &str| db::rows(&c, sql, []).map_err(e);
    let all = |sql: &str| db::rows(&c, sql, [None::<i64>]).map_err(e);
    Ok(json!({ "games": q(db::GAMES)?, "records": q(db::RECORDS)?, "bosses": q(db::BOSSES)?, "weak": all(db::WEAK)?, "days": all(db::DAYS)? }))
}

#[derive(Deserialize)]
struct SplitIn { id: Option<i64>, name: String, note: String }

#[tauri::command]
fn save_category(app: State<App>, id: Option<i64>, game: i64, name: String, splits: Vec<SplitIn>) -> Res<i64> {
    if let (Some(id), Some(Session { mode: Mode::Run { category, .. }, .. })) = (id, app.session.lock().unwrap().as_ref()) {
        if *category == id { return Err("Ferme la session avant de modifier ses splits.".into()); }
    }
    let splits: Vec<_> = splits.into_iter().map(|s| (s.id, s.name.trim().to_string(), s.note)).filter(|s| !s.1.is_empty()).collect();
    if name.trim().is_empty() || splits.is_empty() { return Err("Il faut un nom et au moins un split.".into()); }
    let mut c = app.db.lock().unwrap();
    let tx = c.transaction().map_err(e)?;
    let id = match id {
        Some(id) => { tx.execute("UPDATE categories SET name=?2 WHERE id=?1", params![id, name.trim()]).map_err(e)?; id }
        None => { tx.execute("INSERT INTO categories(game_id,name) VALUES(?1,?2)", params![game, name.trim()]).map_err(e)?; tx.last_insert_rowid() }
    };
    db::save_splits(&tx, id, &splits).map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(id)
}

/// Sans id : retrouve la cible du même nom, ou la crée.
#[tauri::command]
fn save_target(app: State<App>, id: Option<i64>, game: i64, name: String, note: String) -> Res<i64> {
    let name = name.trim();
    if name.is_empty() { return Err("Il faut un nom.".into()); }
    let c = app.db.lock().unwrap();
    if let Some(id) = id {
        c.execute("UPDATE targets SET name=?2, note=?3 WHERE id=?1", params![id, name, note]).map_err(e)?;
        return Ok(id);
    }
    if let Ok(id) = c.query_row("SELECT id FROM targets WHERE game_id=?1 AND name=?2", params![game, name], |r| r.get(0)) {
        c.execute("UPDATE targets SET archived=0 WHERE id=?1", [id]).map_err(e)?;
        return Ok(id);
    }
    c.execute("INSERT INTO targets(game_id,name,note) VALUES(?1,?2,?3)", params![game, name, note]).map_err(e)?;
    Ok(c.last_insert_rowid())
}

#[tauri::command]
fn delete_run(app: State<App>, id: i64) -> Res<()> {
    if let Some(Session { mode: Mode::Run { run_id: Some(r), .. }, .. }) = app.session.lock().unwrap().as_ref() {
        if *r == id { return Err("Cette run est en cours.".into()); }
    }
    app.db.lock().unwrap().execute("DELETE FROM runs WHERE id=?1", [id]).map_err(e)?;
    Ok(())
}

#[tauri::command]
fn set_key(app: State<App>, action: String, key: String) -> Res<()> {
    if app.session.lock().unwrap().is_some() { return Err("Ferme la session avant de changer les touches.".into()); }
    let new: Shortcut = key.parse().map_err(|_| format!("Touche non prise en charge : {key}"))?;
    let c = app.db.lock().unwrap();
    for (a, d) in KEYS {
        if a != action && key_of(&c, a, d).parse::<Shortcut>().is_ok_and(|s| s == new) { return Err("Touche déjà utilisée.".into()); }
    }
    if !KEYS.iter().any(|k| k.0 == action) { return Err("action inconnue".into()); }
    db::set_setting(&c, &format!("key.{action}"), &key).map_err(e)
}

#[tauri::command]
fn set_corner(h: AppHandle, corner: String) -> Res<()> {
    if !["tl", "tr", "bl", "br"].contains(&corner.as_str()) { return Err("coin inconnu".into()); }
    overlay::save(&h.state::<App>().db.lock().unwrap(), &corner, overlay::MARGIN, overlay::MARGIN).map_err(e)?;
    overlay::place(&h).map_err(e)?;
    emit(&h);
    Ok(())
}

// ---------- Sauvegardes ----------

fn point_dir(app: &App, game: i64, id: i64) -> PathBuf { app.dir.join("saves").join(game.to_string()).join(id.to_string()) }

fn save_place(app: &App, game: i64) -> Res<(PathBuf, BTreeSet<String>)> {
    let (dir, skip): (Option<String>, String) = app.db.lock().unwrap()
        .query_row("SELECT save_dir, save_skip FROM games WHERE id=?1", [game], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
    Ok((dir.ok_or("Choisis d'abord le dossier de sauvegardes du jeu.")?.into(), serde_json::from_str(&skip).unwrap_or_default()))
}

/// Combien de copies automatiques garder par jeu.
const KEEP_AUTO: i64 = 10;

fn capture_point(app: &App, game: i64, target: Option<i64>, name: &str, auto: bool) -> Res<i64> {
    let (dir, skip) = save_place(app, game)?;
    let now: i64 = app.db.lock().unwrap().query_row("SELECT unixepoch()", [], |r| r.get(0)).map_err(e)?;
    // Copié à part puis renommé : un point inscrit en base est toujours complet.
    let tmp = app.dir.join("saves").join(game.to_string()).join("en-cours");
    let files = saves::capture(&dir, &skip, &tmp)?;
    let c = app.db.lock().unwrap();
    c.execute("INSERT INTO saves(game_id,target_id,name,at,used_at,files,size,auto) VALUES(?1,?2,?3,?4,?4,?5,?6,?7)",
        params![game, target, name, now, files.len() as i64, files.iter().map(|f| f.size as i64).sum::<i64>(), auto]).map_err(e)?;
    let id = c.last_insert_rowid();
    if let Err(x) = std::fs::rename(&tmp, point_dir(app, game, id)) {
        let _ = c.execute("DELETE FROM saves WHERE id=?1", [id]);
        return Err(e(x));
    }
    if auto {
        let old: Vec<i64> = c.prepare("SELECT id FROM saves WHERE game_id=?1 AND auto=1 ORDER BY id DESC LIMIT -1 OFFSET ?2")
            .and_then(|mut s| s.query_map([game, KEEP_AUTO], |r| r.get(0))?.collect()).map_err(e)?;
        for o in old { remove_point(app, &c, game, o)?; }
    }
    Ok(id)
}

fn remove_point(app: &App, c: &Connection, game: i64, id: i64) -> Res<()> {
    let d = point_dir(app, game, id);
    if d.exists() { std::fs::remove_dir_all(&d).map_err(e)?; }
    c.execute("DELETE FROM saves WHERE id=?1", [id]).map_err(e)?;
    Ok(())
}

fn load_save(app: &App, id: i64) -> Res<String> {
    let (game, name, auto): (i64, String, bool) = app.db.lock().unwrap()
        .query_row("SELECT game_id, name, auto FROM saves WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?;
    let label = if auto { "Avant un retour en arrière".into() } else { format!("Avant de charger « {name} »") };
    let (dir, _) = save_place(app, game)?;
    // Mis de côté pendant la copie : le ménage des copies automatiques ne doit pas emporter le point demandé.
    let point = point_dir(app, game, id);
    let held = app.dir.join("saves").join(game.to_string()).join("a-charger");
    let _ = std::fs::remove_dir_all(&held);
    saves::capture(&point, &BTreeSet::new(), &held)?;
    let safety = capture_point(app, game, None, &label, true)?;
    let r = saves::restore(&held, &dir, &point_dir(app, game, safety));
    let _ = std::fs::remove_dir_all(&held);
    r?;
    app.db.lock().unwrap().execute("UPDATE saves SET used_at=unixepoch() WHERE id=?1", [id]).map_err(e)?;
    Ok(name)
}

fn notice(h: &AppHandle, text: String) { let _ = h.emit("notice", text); }

/// Touches en entraînement : enregistrer un point pour ce boss, ou recharger le dernier utilisé pour lui.
fn quick_save(h: &AppHandle, load: bool) -> Res<()> {
    let app = h.state::<App>();
    let (game, target, title) = match app.session.lock().unwrap().as_ref() {
        Some(Session { game_id, mode: Mode::Training(t), .. }) => (*game_id, t.zone().target, t.zone().name.clone()),
        Some(_) => { notice(h, "Les points de sauvegarde servent en practice.".into()); return Ok(()) }
        None => return Ok(()),
    };
    let _one = app.saving.lock().unwrap();
    let r = if load {
        let id = app.db.lock().unwrap().query_row("SELECT id FROM saves WHERE target_id=?1 AND auto=0 ORDER BY used_at DESC, id DESC LIMIT 1", [target], |r| r.get(0));
        match id {
            Ok(id) => load_save(&app, id).map(|n| format!("« {n} » en place. Si tu n'étais pas au menu principal, vas-y et recharge : sinon le jeu réécrit par-dessus.")),
            Err(_) => Err("Aucun point pour ce boss. Enregistres-en un d'abord.".into()),
        }
    } else {
        let n: i64 = app.db.lock().unwrap().query_row("SELECT COUNT(*)+1 FROM saves WHERE target_id=?1 AND auto=0", [target], |r| r.get(0)).map_err(e)?;
        capture_point(&app, game, Some(target), &format!("{title} {n}"), false).map(|_| format!("Point « {title} {n} » enregistré."))
    };
    notice(h, r.unwrap_or_else(|x| x));
    emit(h);
    Ok(())
}

fn roots(h: &AppHandle) -> Res<saves::Roots> {
    let p = h.path();
    Ok(saves::Roots { roaming: p.data_dir().map_err(e)?, local: p.local_data_dir().map_err(e)?, documents: p.document_dir().map_err(e)? })
}

#[tauri::command]
async fn save_config(h: AppHandle, game: i64) -> Res<Value> {
    let app = h.state::<App>();
    if let Ok((dir, skip)) = save_place(&app, game) {
        return Ok(match saves::list(&dir) {
            Ok(f) => json!({ "dir": dir, "files": f, "skip": skip }),
            Err(x) => json!({ "dir": dir, "files": [], "skip": skip, "error": x }),
        });
    }
    let (exe, name): (String, String) = app.db.lock().unwrap()
        .query_row("SELECT exe, name FROM games WHERE id=?1", [game], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
    let s: Vec<Value> = saves::suggest(&exe, &name, &roots(&h)?).into_iter().filter_map(|d| {
        let f = saves::list(&d).ok().filter(|f| !f.is_empty())?;
        Some(json!({ "dir": d, "count": f.len(), "modified": f.iter().map(|x| x.modified).max() }))
    }).collect();
    Ok(json!({ "suggestions": s }))
}

/// Sans dossier : ouvre le sélecteur. Rend false si rien n'est choisi.
#[tauri::command]
async fn set_save_dir(h: AppHandle, game: i64, dir: Option<String>) -> Res<bool> {
    let dir = match dir {
        Some(d) => PathBuf::from(d),
        None => match h.dialog().file().blocking_pick_folder() { Some(f) => f.into_path().map_err(e)?, None => return Ok(false) },
    };
    let files = saves::list(&dir)?;
    if files.is_empty() { return Err("Ce dossier ne contient aucun fichier.".into()); }
    let skip: Vec<&str> = files.iter().map(|f| f.rel.as_str()).filter(|r| saves::is_setting(r)).collect();
    h.state::<App>().db.lock().unwrap().execute("UPDATE games SET save_dir=?2, save_skip=?3 WHERE id=?1",
        params![game, dir.to_string_lossy(), json!(skip).to_string()]).map_err(e)?;
    Ok(true)
}

#[tauri::command]
fn set_save_skip(app: State<App>, game: i64, skip: Vec<String>) -> Res<()> {
    app.db.lock().unwrap().execute("UPDATE games SET save_skip=?2 WHERE id=?1", params![game, json!(skip).to_string()]).map_err(e)?;
    Ok(())
}

#[tauri::command]
async fn create_point(app: State<'_, App>, game: i64, name: String, target: Option<i64>) -> Res<i64> {
    if name.trim().is_empty() { return Err("Donne un nom à ce point.".into()); }
    let _one = app.saving.lock().unwrap();
    capture_point(&app, game, target, name.trim(), false)
}

#[tauri::command]
async fn load_point(app: State<'_, App>, id: i64) -> Res<String> {
    let _one = app.saving.lock().unwrap();
    load_save(&app, id)
}

#[tauri::command]
fn rename_point(app: State<App>, id: i64, name: String) -> Res<()> {
    if name.trim().is_empty() { return Err("Il faut un nom.".into()); }
    app.db.lock().unwrap().execute("UPDATE saves SET name=?2 WHERE id=?1", params![id, name.trim()]).map_err(e)?;
    Ok(())
}

#[tauri::command]
async fn delete_point(app: State<'_, App>, id: i64) -> Res<()> {
    let _one = app.saving.lock().unwrap();
    let c = app.db.lock().unwrap();
    let game = c.query_row("SELECT game_id FROM saves WHERE id=?1", [id], |r| r.get(0)).map_err(e)?;
    remove_point(&app, &c, game, id)
}

// ---------- Détection des jeux lancés ----------

fn watch(h: AppHandle) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut sys) = System::new() else { return };
    let mut last = Instant::now();
    let mut watched: Vec<games::Watched> = vec![];
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let app = h.state::<App>();
        // Triés par dernier lancement : deux jeux sur le même exe (émulateur) → le dernier lancé gagne.
        let list: Vec<(i64, String)> = {
            let c = app.db.lock().unwrap();
            let r = c.prepare("SELECT id, exe FROM games WHERE archived=0 ORDER BY launched_at DESC, id")
                .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect());
            r.unwrap_or_default()
        };
        if !list.iter().map(|g| (g.0, g.1.to_lowercase())).eq(watched.iter().map(|w| (w.id, w.exe().to_string()))) {
            watched = list.iter().map(|g| games::Watched::new(g.0, &g.1)).collect();
        }
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet));
        let procs: Vec<(Option<String>, String)> = sys.processes().values().map(|p| (
            p.exe().map(|x| x.to_string_lossy().to_lowercase()).filter(|x| !x.is_empty()),
            p.name().to_string_lossy().to_lowercase(),
        )).collect();
        let mut found: Vec<&games::Watched> = vec![];
        for w in &watched {
            if procs.iter().any(|(p, n)| w.matches(p.as_deref(), n)) && !found.iter().any(|f| f.same_exe(w)) { found.push(w); }
        }
        let ids: BTreeSet<i64> = found.iter().map(|w| w.id).collect();
        // Plafonné : une mise en veille du PC ne compte pas comme du jeu.
        let secs = last.elapsed().as_secs_f64().round().min(15.0) as i64;
        last = Instant::now();
        {
            let c = app.db.lock().unwrap();
            for id in &ids { let _ = db::add_playtime(&c, *id, secs); }
        }
        let before = app.running.lock().unwrap().clone();
        let mut changed = sync_saves(&app);
        let mut leave = false;
        if let Some(Session { game_id, mode: Mode::Discovery(j), .. }) = app.session.lock().unwrap().as_mut() {
            let (ms, slept) = j.take(now());
            let _ = db::add_journey(&app.db.lock().unwrap(), j.id, ms, 0);
            // Jeu fermé : le chrono s'arrête avec lui.
            let closed = before.contains(game_id) && !ids.contains(game_id) && j.status() == Status::Running;
            if closed { let ms = j.pause(now()); let _ = db::add_journey(&app.db.lock().unwrap(), j.id, ms, 0); }
            if j.linked && ids.contains(game_id) && j.status() != Status::Running { j.start(now()); changed = true; }
            changed |= slept || closed;
            leave = closed;
        }
        if leave { let _ = finish(&h); } else if changed { emit(&h); }
        let mut cur = app.running.lock().unwrap();
        if *cur != ids {
            let started: Vec<i64> = ids.difference(&cur).copied().collect();
            *cur = ids.clone();
            drop(cur);
            let _ = h.emit("running", json!({ "running": ids, "started": started }));
            // Le jeu vient de s'ouvrir : sa partie en cours reprend toute seule.
            if app.session.lock().unwrap().is_none() {
                let next = started.iter().find_map(|g| app.db.lock().unwrap().query_row(
                    "SELECT id FROM journeys WHERE game_id=?1 AND ended=0 AND follow=1 ORDER BY updated_at DESC, id DESC LIMIT 1", [g], |r| r.get::<_, i64>(0)).ok());
                let next = next.or_else(|| started.iter().find_map(|g| first_journey(&h, *g)));
                if let Some(id) = next {
                    if let Err(x) = open_journey(&h, id) { let _ = h.emit("problem", x); }
                    let _ = act(&h, "split"); // sans sauvegarde suivie, c'est le chrono qu'on lance
                }
            }
        }
    }
}

fn main() {
    now();
    let mut b = tauri::Builder::default();
    // Une base de test peut tourner à côté de la vraie app.
    if std::env::var_os("SPEEDRUN_DATA").is_none() {
        b = b.plugin(tauri_plugin_single_instance::init(|h, _, _| {
            if let Some(w) = h.get_webview_window("main") { let _ = w.unminimize(); let _ = w.set_focus(); }
        }));
    }
    b
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().with_handler(|h, sc, ev| {
            if ev.state() != ShortcutState::Pressed { return; }
            let action = {
                let app = h.state::<App>();
                let c = app.db.lock().unwrap();
                KEYS.iter().find(|(a, d)| key_of(&c, a, d).parse::<Shortcut>().is_ok_and(|s| s == *sc)).map(|k| k.0)
            };
            match action {
                // Finir libère les touches, et copier prend du temps : pas depuis leur gestionnaire.
                Some(a @ ("end" | "save" | "load")) => { let h = h.clone(); std::thread::spawn(move || if let Err(x) = act(&h, a) { let _ = h.emit("problem", x); }); }
                Some(a) => if let Err(x) = act(h, a) { let _ = h.emit("problem", x); },
                None => {}
            }
        }).build())
        .setup(|a| {
            let dir = match std::env::var_os("SPEEDRUN_DATA") { Some(d) => d.into(), None => a.path().app_data_dir()? };
            std::fs::create_dir_all(&dir)?;
            let c = db::open(&dir)?;
            if let Err(x) = db::backup(&c, &dir) { eprintln!("sauvegarde impossible : {x}"); }
            a.manage(App { dir: dir.clone(), saving: Mutex::default(), db: Mutex::new(c), session: Mutex::new(None), running: Mutex::default(), key_errors: Mutex::default(),
                hover: AtomicBool::new(false), pinned: AtomicBool::new(false), dragging: AtomicBool::new(false), hot: Mutex::default() });
            // Après `manage` seulement : les pages interrogent la base dès leur ouverture.
            for w in &a.config().app.windows { tauri::WebviewWindowBuilder::from_config(a.handle(), w)?.build()?; }
            let h = a.handle().clone();
            std::thread::spawn(move || watch(h));
            let h = a.handle().clone();
            std::thread::spawn(move || overlay::watch(h));
            Ok(())
        })
        .on_window_event(|w, ev| {
            // Fermer la fenêtre principale ferme aussi l'overlay.
            if w.label() == "main" && matches!(ev, WindowEvent::CloseRequested { .. }) {
                let _ = act(w.app_handle(), "reset");
                w.app_handle().exit(0);
            }
        })
        .invoke_handler(tauri::generate_handler![start_run, start_training, start_practice, start_discovery, journey_sources, follow_save, set_follow, save_journey, delete_journey, save_practice, action, end_session, session, hot_overlay, place_overlay, drag_overlay,
            pick_exe, pick_folder, add_game, update_game, archive, launch_game, library, game, overview,
            save_config, set_save_dir, set_save_skip, create_point, load_point, rename_point, delete_point, save_category, save_target, delete_run, set_key, set_corner])
        .run(tauri::generate_context!())
        .expect("démarrage impossible");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn practice_loops_and_undoes() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(db::SCHEMA).unwrap();
        c.execute_batch("INSERT INTO games(id,name,exe) VALUES(1,'G','g'); INSERT INTO targets(id,game_id,name) VALUES(1,1,'A'),(2,1,'B');").unwrap();
        let zone = |target, name: &str| Zone { target, name: name.into(), note: String::new() };
        let mut tr = Training::new(vec![zone(1, "A"), zone(2, "B")], 2, true);
        let mut t = 0;
        let mut press = |tr: &mut Training, a: &str| { t += 1000; training(tr, a, t, &c).unwrap(); (tr.at, tr.streak, tr.laps) };
        press(&mut tr, "split");
        assert_eq!(press(&mut tr, "split"), (0, 1, 0));
        assert_eq!(press(&mut tr, "death"), (0, 0, 0)); // la série repart de zéro
        press(&mut tr, "split");
        assert_eq!(press(&mut tr, "split"), (1, 0, 0));
        assert!(tr.since.is_some());
        assert_eq!(press(&mut tr, "undo"), (0, 1, 0));
        assert_eq!(press(&mut tr, "split"), (1, 0, 0));
        assert_eq!(press(&mut tr, "skip"), (0, 0, 1));
        assert_eq!((tr.score(0), tr.score(1)), ((3, 4), (0, 0)));
        assert_eq!(c.query_row("SELECT COUNT(*) FROM attempts WHERE target_id=1", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        // Une seule zone : elle reste en place.
        let mut one = Training::new(vec![zone(2, "B")], 1, false);
        for _ in 0..4 { press(&mut one, "split"); }
        assert_eq!((press(&mut one, "skip"), one.since), ((0, 2, 0), None));
    }

    #[test]
    fn default_keys_are_valid_and_distinct() {
        let keys: Vec<Shortcut> = KEYS.iter().map(|k| k.1.parse().expect(k.1)).collect();
        for (i, k) in keys.iter().enumerate() { assert!(!keys[..i].contains(k), "{}", KEYS[i].1); }
    }
}
