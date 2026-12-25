//! Tout est local : un fichier SQLite, plus une sauvegarde par jour d'utilisation.
use crate::engine::{Run, Split, Status};
use rusqlite::{params, types::ValueRef, Connection, OptionalExtension, Params, Result};
use serde_json::{Map, Value};
use std::path::Path;

pub const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS games(
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, exe TEXT NOT NULL, args TEXT NOT NULL DEFAULT '',
  icon TEXT, notes TEXT NOT NULL DEFAULT '', archived INTEGER NOT NULL DEFAULT 0,
  launched_at INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS categories(
  id INTEGER PRIMARY KEY, game_id INTEGER NOT NULL REFERENCES games(id), name TEXT NOT NULL,
  archived INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS splits(
  id INTEGER PRIMARY KEY, category_id INTEGER NOT NULL REFERENCES categories(id),
  pos INTEGER NOT NULL, name TEXT NOT NULL, note TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS runs(
  id INTEGER PRIMARY KEY, category_id INTEGER NOT NULL REFERENCES categories(id),
  started_at INTEGER NOT NULL, elapsed_ms INTEGER NOT NULL DEFAULT 0, total_ms INTEGER,
  deaths INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS run_splits(
  run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE, pos INTEGER NOT NULL,
  split_id INTEGER NOT NULL, name TEXT NOT NULL, time_ms INTEGER, segment_ms INTEGER,
  PRIMARY KEY(run_id, pos));
CREATE TABLE IF NOT EXISTS targets(
  id INTEGER PRIMARY KEY, game_id INTEGER NOT NULL REFERENCES games(id), name TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '', archived INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS attempts(
  id INTEGER PRIMARY KEY, target_id INTEGER NOT NULL REFERENCES targets(id),
  at INTEGER NOT NULL, success INTEGER NOT NULL, duration_ms INTEGER);
CREATE TABLE IF NOT EXISTS playtime(
  game_id INTEGER NOT NULL REFERENCES games(id), day TEXT NOT NULL, seconds INTEGER NOT NULL,
  PRIMARY KEY(game_id, day));
CREATE TABLE IF NOT EXISTS saves(
  id INTEGER PRIMARY KEY, game_id INTEGER NOT NULL REFERENCES games(id), target_id INTEGER, name TEXT NOT NULL,
  at INTEGER NOT NULL, used_at INTEGER NOT NULL, files INTEGER NOT NULL, size INTEGER NOT NULL, auto INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS journeys(
  id INTEGER PRIMARY KEY, game_id INTEGER NOT NULL REFERENCES games(id), name TEXT NOT NULL,
  started_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, ended INTEGER NOT NULL DEFAULT 0,
  follow INTEGER NOT NULL DEFAULT 1, save_file TEXT, save_ms INTEGER, save_deaths INTEGER, save_at INTEGER);
CREATE TABLE IF NOT EXISTS journey_days(
  journey_id INTEGER NOT NULL REFERENCES journeys(id) ON DELETE CASCADE, day TEXT NOT NULL,
  ms INTEGER NOT NULL, deaths INTEGER NOT NULL, PRIMARY KEY(journey_id, day));
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

pub fn open(dir: &Path) -> Result<Connection> {
    let c = Connection::open(dir.join("speedrun.db"))?;
    c.execute_batch(SCHEMA)?;
    migrate(&c)?;
    Ok(c)
}

/// Ajoute aux bases existantes les colonnes venues après la v0.2.
fn migrate(c: &Connection) -> Result<()> {
    for (table, col, def) in [("run_splits", "deaths", "INTEGER NOT NULL DEFAULT 0"), ("games", "save_dir", "TEXT"), ("games", "save_skip", "TEXT NOT NULL DEFAULT '[]'")] {
        let has: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)", [table, col], |r| r.get(0))?;
        if !has { c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {def}"))?; }
    }
    Ok(())
}

/// Une copie par jour, on garde les 14 dernières.
pub fn backup(c: &Connection, dir: &Path) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let dir = dir.join("backups");
    std::fs::create_dir_all(&dir)?;
    let day: String = c.query_row("SELECT date('now','localtime')", [], |r| r.get(0))?;
    let file = dir.join(format!("speedrun-{day}.db"));
    if !file.exists() { c.execute("VACUUM INTO ?1", [file.to_string_lossy()])?; }
    let mut all: Vec<_> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| {
            let n = n.to_string_lossy();
            n.starts_with("speedrun-") && n.ends_with(".db")
        })).collect();
    all.sort();
    for old in all.iter().rev().skip(14) { std::fs::remove_file(old)?; }
    Ok(())
}

/// Lignes d'une requête en objets JSON, clés = noms de colonnes.
pub fn rows(c: &Connection, sql: &str, p: impl Params) -> Result<Vec<Value>> {
    let mut st = c.prepare(sql)?;
    let names: Vec<String> = st.column_names().map(|s| s.to_string()).collect();
    let out = st.query_map(p, |r| {
        let mut m = Map::new();
        for (i, n) in names.iter().enumerate() {
            m.insert(n.clone(), match r.get_ref(i)? {
                ValueRef::Integer(v) => v.into(),
                ValueRef::Real(v) => v.into(),
                ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                _ => Value::Null,
            });
        }
        Ok(Value::Object(m))
    })?.collect();
    out
}

pub fn setting(c: &Connection, key: &str, default: &str) -> String {
    c.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
        .unwrap_or_else(|_| default.into())
}

pub fn set_setting(c: &Connection, key: &str, value: &str) -> Result<()> {
    c.execute("INSERT INTO settings VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=?2", [key, value])?;
    Ok(())
}

/// Splits d'une catégorie, avec le record et les meilleurs segments à battre.
pub fn load_splits(c: &Connection, category: i64) -> Result<Vec<Split>> {
    let pb: Option<i64> = c.query_row(
        "SELECT id FROM runs WHERE category_id=?1 AND total_ms IS NOT NULL ORDER BY total_ms, id LIMIT 1",
        [category], |r| r.get(0)).optional()?;
    let mut st = c.prepare(
        "SELECT s.id, s.name, s.note,
           (SELECT time_ms FROM run_splits WHERE run_id=?2 AND split_id=s.id),
           (SELECT MIN(rs.segment_ms) FROM run_splits rs JOIN runs r ON r.id=rs.run_id
             WHERE rs.split_id=s.id AND r.category_id=?1)
         FROM splits s WHERE s.category_id=?1 ORDER BY s.pos")?;
    let v = st.query_map(params![category, pb], |r| Ok(Split {
        id: r.get(0)?, name: r.get(1)?, note: r.get(2)?, pb: r.get(3)?, best: r.get(4)?,
    }))?.collect();
    v
}

/// Réécrit la run entière à chaque action : si l'app plante, rien de validé n'est perdu.
pub fn save_run(c: &mut Connection, id: Option<i64>, category: i64, run: &Run, now: i64) -> Result<i64> {
    let tx = c.transaction()?;
    let id = match id {
        Some(id) => id,
        None => {
            tx.execute("INSERT INTO runs(category_id, started_at) VALUES(?1, unixepoch())", [category])?;
            tx.last_insert_rowid()
        }
    };
    let elapsed = run.elapsed(now);
    let total = (run.status == Status::Finished).then_some(elapsed);
    tx.execute("UPDATE runs SET elapsed_ms=?2, total_ms=?3, deaths=?4 WHERE id=?1",
        params![id, elapsed, total, run.deaths])?;
    tx.execute("DELETE FROM run_splits WHERE run_id=?1", [id])?;
    for (i, t) in run.times.iter().enumerate() {
        let s = &run.splits[i];
        tx.execute("INSERT INTO run_splits(run_id,pos,split_id,name,time_ms,segment_ms,deaths) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![id, i as i64, s.id, s.name, t, run.segment(i), run.split_deaths[i]])?;
    }
    tx.commit()?;
    Ok(id)
}

/// Met à jour les splits en gardant leurs identifiants, donc leur historique.
pub fn save_splits(c: &Connection, category: i64, splits: &[(Option<i64>, String, String)]) -> Result<()> {
    let old: Vec<i64> = c.prepare("SELECT id FROM splits WHERE category_id=?1")?
        .query_map([category], |r| r.get(0))?.collect::<Result<_>>()?;
    for id in old.iter().filter(|id| !splits.iter().any(|s| s.0 == Some(**id))) {
        c.execute("DELETE FROM splits WHERE id=?1", [id])?;
    }
    for (pos, (id, name, note)) in splits.iter().enumerate() {
        match id {
            Some(id) => c.execute("UPDATE splits SET pos=?3, name=?4, note=?5 WHERE id=?1 AND category_id=?2",
                params![id, category, pos as i64, name, note])?,
            None => c.execute("INSERT INTO splits(category_id,pos,name,note) VALUES(?1,?2,?3,?4)",
                params![category, pos as i64, name, note])?,
        };
    }
    Ok(())
}

pub fn add_playtime(c: &Connection, game: i64, seconds: i64) -> Result<()> {
    c.execute("INSERT INTO playtime VALUES(?1, date('now','localtime'), ?2)
        ON CONFLICT(game_id, day) DO UPDATE SET seconds = seconds + ?2", [game, seconds])?;
    Ok(())
}

/// Découverte : ajoute du temps et des morts au jour d'aujourd'hui.
pub fn add_journey(c: &Connection, id: i64, ms: i64, deaths: i64) -> Result<()> {
    if ms == 0 && deaths == 0 { return Ok(()); }
    c.execute("INSERT INTO journey_days VALUES(?1, date('now','localtime'), ?2, ?3)
        ON CONFLICT(journey_id, day) DO UPDATE SET ms=ms+?2, deaths=deaths+?3", [id, ms, deaths])?;
    c.execute("UPDATE journeys SET updated_at=unixepoch() WHERE id=?1", [id])?;
    Ok(())
}

/// Compteurs lus dans une sauvegarde, et l'heure (ms) où elle a été écrite.
#[derive(Clone, Copy)]
pub struct Counters { pub at: i64, pub ms: i64, /** Absent si la sauvegarde ne le dit pas. */ pub deaths: Option<i64> }

/// Première lecture : les copies laissées par le jeu donnent aussi les jours d'avant.
pub fn link_journey(c: &Connection, id: i64, file: &str, history: &[Counters], last: Counters) -> Result<()> {
    let mut points: Vec<Counters> = history.iter().copied().filter(|p| p.at <= last.at && p.ms <= last.ms && p.deaths <= last.deaths).collect();
    points.sort_by_key(|p| p.at);
    points.push(last);
    let (mut ms, mut deaths) = (0, 0);
    for p in points {
        let d = p.deaths.unwrap_or(0);
        if p.ms < ms || d < deaths { continue; }
        add_day(c, id, p.at, p.ms - ms, d - deaths)?;
        (ms, deaths) = (p.ms, d);
    }
    c.execute("UPDATE journeys SET save_file=?2, save_ms=?3, save_deaths=?4, save_at=?5, updated_at=?5/1000 WHERE id=?1", params![id, file, last.ms, last.deaths, last.at])?;
    Ok(())
}

fn add_day(c: &Connection, id: i64, at: i64, ms: i64, deaths: i64) -> Result<()> {
    if ms == 0 && deaths == 0 { return Ok(()); }
    c.execute("INSERT INTO journey_days VALUES(?1, date(?2/1000,'unixepoch','localtime'), ?3, ?4)
        ON CONFLICT(journey_id, day) DO UPDATE SET ms=ms+?3, deaths=deaths+?4", [id, at, ms, deaths])?;
    Ok(())
}

/// La sauvegarde a changé. On n'ajoute que du temps vraiment passé : recharger un vieux point n'efface rien,
/// et revenir au plus récent ne compte pas deux fois. `count` faux : pendant une run ou une practice.
pub fn follow_journey(c: &Connection, id: i64, new: Counters, count: bool) -> Result<()> {
    let old: Counters = c.query_row("SELECT save_at, save_ms, save_deaths FROM journeys WHERE id=?1", [id], |r| Ok(Counters { at: r.get(0)?, ms: r.get(1)?, deaths: r.get(2)? }))?;
    let ms = (new.ms - old.ms).min(new.at - old.at + 5000).max(0);
    if count && new.at > old.at { add_day(c, id, new.at, ms, new.deaths.zip(old.deaths).map_or(0, |(n, o)| n - o).max(0))?; }
    c.execute("UPDATE journeys SET save_ms=?2, save_deaths=?3, save_at=MAX(save_at,?4), updated_at=MAX(updated_at,?4/1000) WHERE id=?1", params![id, new.ms, new.deaths, new.at])?;
    Ok(())
}

pub fn journey_total(c: &Connection, id: i64) -> Result<(i64, i64)> {
    c.query_row("SELECT COALESCE(SUM(ms),0), COALESCE(SUM(deaths),0) FROM journey_days WHERE journey_id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
}

/// Annule la dernière mort, même si minuit est passé entre-temps.
pub fn undo_journey_death(c: &Connection, id: i64) -> Result<()> {
    c.execute("UPDATE journey_days SET deaths=deaths-1 WHERE journey_id=?1
        AND day=(SELECT MAX(day) FROM journey_days WHERE journey_id=?1 AND deaths>0)", [id])?;
    Ok(())
}

/// Les parties d'un jeu : celles en cours d'abord, la dernière jouée en tête.
pub const JOURNEYS: &str = "
SELECT j.id, j.name, j.ended, j.follow, j.save_file, date(j.started_at,'unixepoch','localtime') AS started,
  COALESCE(SUM(d.ms),0) AS ms, COALESCE(SUM(d.deaths),0) AS deaths, COUNT(d.day) AS days
FROM journeys j LEFT JOIN journey_days d ON d.journey_id=j.id WHERE j.game_id=?1
GROUP BY j.id ORDER BY j.ended, j.updated_at DESC, j.id DESC";

/// « À bosser » : là où tes 10 derniers passages sont le plus loin de ton meilleur.
pub const WEAK: &str = "
WITH seg AS (
  SELECT s.id, s.name, c.name AS category, g.id AS game_id, g.name AS game, rs.segment_ms AS ms,
    ROW_NUMBER() OVER (PARTITION BY s.id ORDER BY rs.run_id DESC) AS n,
    MIN(rs.segment_ms) OVER (PARTITION BY s.id) AS best
  FROM run_splits rs JOIN splits s ON s.id=rs.split_id JOIN categories c ON c.id=s.category_id
    JOIN games g ON g.id=c.game_id
  WHERE (?1 IS NULL OR g.id=?1) AND g.archived=0 AND c.archived=0 AND rs.segment_ms IS NOT NULL)
SELECT name, category, game_id, game, CAST(AVG(ms)-MIN(best) AS INTEGER) AS loss, MIN(best) AS best, COUNT(*) AS n
FROM seg WHERE n<=10 GROUP BY id HAVING COUNT(*)>=2 AND loss>0 ORDER BY loss DESC LIMIT 5";

/// Accueil : le record de chaque catégorie, et celui qu'il a battu. Le plus récent d'abord.
pub const RECORDS: &str = "
WITH done AS (
  SELECT r.*, ROW_NUMBER() OVER (PARTITION BY category_id ORDER BY total_ms, id) AS n FROM runs r WHERE total_ms IS NOT NULL)
SELECT g.id AS game_id, g.name AS game, g.icon, c.id AS category_id, c.name AS category, d.total_ms AS pb, d.deaths,
  date(d.started_at,'unixepoch','localtime') AS day,
  (SELECT MIN(total_ms) FROM runs WHERE category_id=c.id AND id<d.id) AS before,
  (SELECT COUNT(*) FROM runs WHERE category_id=c.id) AS runs
FROM done d JOIN categories c ON c.id=d.category_id JOIN games g ON g.id=c.game_id
WHERE d.n=1 AND c.archived=0 AND g.archived=0 ORDER BY d.started_at DESC, d.id DESC";

/// Accueil : morts par boss, essais d'entraînement et splits de run réunis sous le même nom.
pub const BOSSES: &str = "
WITH ev AS (
  SELECT t.game_id, t.name, 1 AS tries, a.success AS wins, 1-a.success AS deaths, CASE WHEN a.success THEN a.duration_ms END AS best
    FROM attempts a JOIN targets t ON t.id=a.target_id WHERE t.archived=0
  UNION ALL SELECT c.game_id, rs.name, 0, 0, rs.deaths, NULL
    FROM run_splits rs JOIN runs r ON r.id=rs.run_id JOIN categories c ON c.id=r.category_id WHERE rs.deaths>0 AND c.archived=0)
SELECT g.id AS game_id, g.name AS game, MIN(ev.name) AS name, SUM(tries) AS tries, SUM(wins) AS wins, SUM(deaths) AS deaths, MIN(best) AS best
FROM ev JOIN games g ON g.id=ev.game_id WHERE g.archived=0
GROUP BY g.id, lower(trim(ev.name)) ORDER BY deaths DESC, tries DESC LIMIT 10";

/// Accueil : les jeux, du dernier touché au plus ancien.
pub const GAMES: &str = "
SELECT g.id, g.name, g.icon,
  (SELECT COALESCE(SUM(seconds),0) FROM playtime WHERE game_id=g.id) AS seconds,
  (SELECT COUNT(*) FROM runs r JOIN categories c ON c.id=r.category_id WHERE c.game_id=g.id) AS runs,
  (SELECT COUNT(r.total_ms) FROM runs r JOIN categories c ON c.id=r.category_id WHERE c.game_id=g.id) AS done,
  (SELECT COALESCE(SUM(r.deaths),0) FROM runs r JOIN categories c ON c.id=r.category_id WHERE c.game_id=g.id)
    + (SELECT COUNT(*) FROM attempts a JOIN targets t ON t.id=a.target_id WHERE t.game_id=g.id AND a.success=0)
    + (SELECT COALESCE(SUM(d.deaths),0) FROM journey_days d JOIN journeys j ON j.id=d.journey_id WHERE j.game_id=g.id) AS deaths,
  (SELECT SUM(d.ms) FROM journey_days d WHERE d.journey_id=(SELECT id FROM journeys WHERE game_id=g.id AND ended=0 ORDER BY updated_at DESC, id DESC LIMIT 1)) AS discovery,
  (SELECT COUNT(*) FROM attempts a JOIN targets t ON t.id=a.target_id WHERE t.game_id=g.id) AS tries,
  (SELECT COUNT(DISTINCT t.id) FROM attempts a JOIN targets t ON t.id=a.target_id WHERE t.game_id=g.id AND a.success=1) AS beaten,
  MAX(g.launched_at,
    COALESCE((SELECT MAX(r.started_at) FROM runs r JOIN categories c ON c.id=r.category_id WHERE c.game_id=g.id),0),
    COALESCE((SELECT MAX(a.at) FROM attempts a JOIN targets t ON t.id=a.target_id WHERE t.game_id=g.id),0),
    COALESCE((SELECT MAX(updated_at) FROM journeys WHERE game_id=g.id),0),
    COALESCE((SELECT MAX(used_at) FROM saves WHERE game_id=g.id),0),
    COALESCE((SELECT unixepoch(MAX(day)) FROM playtime WHERE game_id=g.id),0)) AS touched
FROM games g WHERE g.archived=0 ORDER BY touched DESC, g.name";

/// Une ligne par jour et par jeu. ?1 = un jeu, ou NULL pour tous.
pub const DAYS: &str = "
WITH ev AS (
  SELECT day, game_id, seconds, 0 AS runs, 0 AS done, 0 AS tries, 0 AS wins FROM playtime
  UNION ALL SELECT date(r.started_at,'unixepoch','localtime'), c.game_id, 0, 1, r.total_ms IS NOT NULL, 0, 0
    FROM runs r JOIN categories c ON c.id=r.category_id
  UNION ALL SELECT date(a.at,'unixepoch','localtime'), t.game_id, 0, 0, 0, 1, a.success
    FROM attempts a JOIN targets t ON t.id=a.target_id)
SELECT ev.day, g.name AS game, SUM(seconds) AS seconds, SUM(runs) AS runs, SUM(done) AS done,
  SUM(tries) AS tries, SUM(wins) AS wins
FROM ev JOIN games g ON g.id=ev.game_id WHERE ?1 IS NULL OR g.id=?1
GROUP BY ev.day, g.id ORDER BY ev.day DESC, seconds DESC LIMIT 120";

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(SCHEMA).unwrap();
        migrate(&c).unwrap();
        migrate(&c).unwrap(); // sans effet la deuxième fois
        c.execute_batch("INSERT INTO games(id,name,exe) VALUES(1,'G','g.exe');
            INSERT INTO categories(id,game_id,name) VALUES(1,1,'any%');").unwrap();
        save_splits(&c, 1, &[(None, "A".into(), "".into()), (None, "B".into(), "".into())]).unwrap();
        c
    }

    fn play(c: &mut Connection, a: i64, b: i64) {
        let mut r = Run::new(load_splits(c, 1).unwrap());
        r.split(0);
        let id = save_run(c, None, 1, &r, 0).unwrap();
        r.split(a);
        save_run(c, Some(id), 1, &r, a).unwrap();
        r.split(b);
        save_run(c, Some(id), 1, &r, b).unwrap();
    }

    #[test]
    fn record_and_best_segments() {
        let mut c = mem();
        play(&mut c, 1000, 5000);
        play(&mut c, 2000, 4000);
        let s = load_splits(&c, 1).unwrap();
        assert_eq!((s[0].pb, s[1].pb), (Some(2000), Some(4000)));
        assert_eq!((s[0].best, s[1].best), (Some(1000), Some(2000)));
        let w = rows(&c, WEAK, [1]).unwrap();
        assert_eq!((w[0]["name"].as_str(), w[0]["loss"].as_i64()), (Some("B"), Some(1000)));
        let d = rows(&c, DAYS, [Some(1)]).unwrap();
        assert_eq!((d.len(), d[0]["done"].as_i64()), (1, Some(2)));
    }

    #[test]
    fn unfinished_run_is_not_a_record() {
        let mut c = mem();
        let mut r = Run::new(load_splits(&c, 1).unwrap());
        r.split(0);
        r.split(500);
        save_run(&mut c, None, 1, &r, 700).unwrap();
        let s = load_splits(&c, 1).unwrap();
        assert_eq!((s[0].pb, s[0].best), (None, Some(500)));
    }

    #[test]
    fn journey_adds_up_over_days() {
        let c = mem();
        c.execute_batch("INSERT INTO journeys(id,game_id,name,started_at,updated_at,ended) VALUES(1,1,'Partie 1',0,0,0),(2,1,'Finie',0,0,1); INSERT INTO journey_days VALUES(1,'2020-01-01',5000,2);").unwrap();
        add_journey(&c, 1, 3000, 0).unwrap();
        add_journey(&c, 1, 1000, 0).unwrap();
        undo_journey_death(&c, 1).unwrap(); // aucune mort aujourd'hui : c'est celle de la veille
        let j = rows(&c, JOURNEYS, [1]).unwrap();
        assert_eq!((j[0]["ms"].as_i64(), j[0]["deaths"].as_i64(), j[0]["days"].as_i64(), j[1]["ended"].as_i64()), (Some(9000), Some(1), Some(2), Some(1)));
        let g = rows(&c, GAMES, []).unwrap();
        assert_eq!((g[0]["deaths"].as_i64(), g[0]["discovery"].as_i64()), (Some(1), Some(9000)));
        c.execute("DELETE FROM journeys WHERE id=1", []).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM journey_days", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn journey_follows_a_save() {
        let c = mem();
        c.execute_batch("INSERT INTO journeys(id,game_id,name,started_at,updated_at) VALUES(1,1,'P',0,0);").unwrap();
        let day = 86_400_000;
        let p = |at, ms, deaths| Counters { at, ms, deaths: Some(deaths) };
        // Une copie incohérente (plus de temps que la partie) est ignorée.
        link_journey(&c, 1, "f", &[p(20 * day, 5000, 1), p(10 * day, 9_000_000, 0), p(21 * day, 7000, 2)], p(21 * day + 60_000, 8000, 4)).unwrap();
        assert_eq!(journey_total(&c, 1).unwrap(), (8000, 4));
        assert_eq!(c.query_row("SELECT COUNT(*) FROM journey_days", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        let t = 21 * day + 60_000;
        follow_journey(&c, 1, p(t + 10_000, 17_000, 5), true).unwrap();
        assert_eq!(journey_total(&c, 1).unwrap(), (17_000, 5));
        follow_journey(&c, 1, p(t, 8000, 4), true).unwrap(); // vieux point rechargé
        follow_journey(&c, 1, p(t + 10_000, 17_000, 5), true).unwrap(); // puis le récent
        assert_eq!(journey_total(&c, 1).unwrap(), (17_000, 5));
        follow_journey(&c, 1, p(t + 60_000, 40_000, 9), false).unwrap(); // practice
        follow_journey(&c, 1, p(t + 70_000, 48_000, 10), true).unwrap();
        assert_eq!(journey_total(&c, 1).unwrap(), (25_000, 6));
    }

    #[test]
    fn home_page_rankings() {
        let mut c = mem();
        play(&mut c, 1000, 5000);
        play(&mut c, 900, 4000);
        play(&mut c, 900, 4500);
        c.execute_batch("INSERT INTO targets(id,game_id,name) VALUES(1,1,' b ');
            INSERT INTO attempts(target_id,at,success,duration_ms) VALUES(1,0,0,10),(1,0,0,10),(1,0,1,700);
            UPDATE run_splits SET deaths=3 WHERE run_id=1 AND name='B';").unwrap();
        let r = rows(&c, RECORDS, []).unwrap();
        assert_eq!((r.len(), r[0]["pb"].as_i64(), r[0]["before"].as_i64(), r[0]["runs"].as_i64()), (1, Some(4000), Some(5000), Some(3)));
        let b = rows(&c, BOSSES, []).unwrap();
        assert_eq!((b.len(), b[0]["deaths"].as_i64(), b[0]["tries"].as_i64(), b[0]["best"].as_i64()), (1, Some(5), Some(3), Some(700)));
        let g = rows(&c, GAMES, []).unwrap();
        assert_eq!((g[0]["deaths"].as_i64(), g[0]["beaten"].as_i64(), g[0]["done"].as_i64()), (Some(2), Some(1), Some(3)));
        assert_eq!(rows(&c, WEAK, [None::<i64>]).unwrap()[0]["game"].as_str(), Some("G"));
        c.execute_batch("UPDATE games SET archived=1").unwrap();
        assert!(rows(&c, RECORDS, []).unwrap().is_empty() && rows(&c, BOSSES, []).unwrap().is_empty());
    }

    #[test]
    fn editing_splits_keeps_history() {
        let mut c = mem();
        play(&mut c, 1000, 3000);
        let s = load_splits(&c, 1).unwrap();
        save_splits(&c, 1, &[(None, "Intro".into(), "".into()), (Some(s[1].id), "B2".into(), "n".into())]).unwrap();
        let s = load_splits(&c, 1).unwrap();
        assert_eq!((s[0].pb, s[1].pb, s[1].name.as_str()), (None, Some(3000), "B2"));
    }
}
