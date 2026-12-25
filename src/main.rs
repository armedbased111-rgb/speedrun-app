#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod db;
mod engine;
mod games;
mod overlay;
mod saves;

use engine::{Run, Status};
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

struct Training { target: i64, since: Option<i64>, tries: Vec<(i64, bool)>, last: Option<(bool, Option<i64>)>, last_press: i64 }

enum Mode { Run { category: i64, run_id: Option<i64>, run: Run }, Training(Training) }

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
                MIN(CASE WHEN success THEN duration_ms END) best FROM attempts WHERE target_id=?1", [tr.target])
                .ok().and_then(|mut r| r.pop()).unwrap_or(Value::Null);
            v["kind"] = "training".into();
            v["saves"] = c.query_row("SELECT save_dir IS NOT NULL FROM games WHERE id=?1", [s.game_id], |r| r.get::<_, bool>(0)).unwrap_or(false).into();
            v["status"] = if tr.since.is_some() { "running" } else { "ready" }.into();
            v["ticking"] = tr.since.is_some().into();
            v["elapsed"] = tr.since.map_or(tr.last.and_then(|l| l.1).unwrap_or(0), |s| t - s).into();
            v["all"] = all;
            v["tries"] = tr.tries.len().into();
            v["wins"] = tr.tries.iter().filter(|x| x.1).count().into();
            v["last"] = tr.last.map(|l| l.0).into();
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
            }
        }
    }
    emit(h);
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
            if let Some((id, _)) = tr.tries.pop() { c.execute("DELETE FROM attempts WHERE id=?1", [id])?; }
            tr.last = None;
            return Ok(());
        }
        "reset" | "pause" => { tr.since = None; tr.last = None; return Ok(()) }
        _ => return Ok(()),
    };
    let ms = tr.since.map(|s| t - s);
    c.execute("INSERT INTO attempts(target_id, at, success, duration_ms) VALUES(?1, unixepoch(), ?2, ?3)",
        params![tr.target, result, ms])?;
    tr.tries.push((c.last_insert_rowid(), result));
    tr.last = Some((result, ms));
    tr.since = None;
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
async fn start_training(h: AppHandle, target: i64) -> Res<()> {
    let s = {
        let app = h.state::<App>();
        let c = app.db.lock().unwrap();
        let (title, note, game, game_id) = c.query_row(
            "SELECT t.name, t.note, g.name, g.id FROM targets t JOIN games g ON g.id=t.game_id WHERE t.id=?1",
            [target], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(e)?;
        Session { game_id, game, title, note, mode: Mode::Training(Training {
            target, since: None, tries: vec![], last: None, last_press: -1000 }) }
    };
    begin(&h, s)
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
    g["weak"] = q(db::WEAK)?.into();
    g["days"] = q(db::DAYS)?.into();
    Ok(g)
}

#[tauri::command]
fn overview(app: State<App>) -> Res<Value> {
    let c = app.db.lock().unwrap();
    let games = db::rows(&c, "SELECT g.id, g.name, g.icon,
        (SELECT COALESCE(SUM(seconds),0) FROM playtime WHERE game_id=g.id) seconds,
        (SELECT COUNT(*) FROM runs r JOIN categories c ON c.id=r.category_id WHERE c.game_id=g.id) runs,
        (SELECT COUNT(r.total_ms) FROM runs r JOIN categories c ON c.id=r.category_id WHERE c.game_id=g.id) done,
        (SELECT COUNT(*) FROM attempts a JOIN targets t ON t.id=a.target_id WHERE t.game_id=g.id) tries,
        (SELECT COALESCE(SUM(a.success),0) FROM attempts a JOIN targets t ON t.id=a.target_id WHERE t.game_id=g.id) wins
        FROM games g WHERE g.archived=0 ORDER BY seconds DESC, g.name", []).map_err(e)?;
    Ok(json!({ "games": games, "days": db::rows(&c, db::DAYS, [None::<i64>]).map_err(e)? }))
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
        Some(Session { game_id, title, mode: Mode::Training(t), .. }) => (*game_id, t.target, title.clone()),
        Some(_) => { notice(h, "Les points de sauvegarde servent en entraînement, pas en run.".into()); return Ok(()) }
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
        let mut cur = app.running.lock().unwrap();
        if *cur != ids {
            let started: Vec<i64> = ids.difference(&cur).copied().collect();
            *cur = ids.clone();
            drop(cur);
            let _ = h.emit("running", json!({ "running": ids, "started": started }));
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
        .invoke_handler(tauri::generate_handler![start_run, start_training, action, end_session, session, hot_overlay, place_overlay, drag_overlay,
            pick_exe, pick_folder, add_game, update_game, archive, launch_game, library, game, overview,
            save_config, set_save_dir, set_save_skip, create_point, load_point, rename_point, delete_point, save_category, save_target, delete_run, set_key, set_corner])
        .run(tauri::generate_context!())
        .expect("démarrage impossible");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_keys_are_valid_and_distinct() {
        let keys: Vec<Shortcut> = KEYS.iter().map(|k| k.1.parse().expect(k.1)).collect();
        for (i, k) in keys.iter().enumerate() { assert!(!keys[..i].contains(k), "{}", KEYS[i].1); }
    }
}
