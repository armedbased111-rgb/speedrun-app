//! Points de sauvegarde : un point = tous les fichiers suivis du jeu, copiés ensemble.
//! Règle : rien n'est écrasé sans qu'une copie de l'état actuel ait été faite et vérifiée juste avant.
use serde::Serialize;
use std::{collections::BTreeSet, fs, io::{self, Read, Seek}, path::{Path, PathBuf}, time::{Duration, UNIX_EPOCH}};

const MAX_FILES: usize = 300;
const MAX_BYTES: u64 = 1 << 30;

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Entry { pub rel: String, pub size: u64, pub modified: u64 }

/// Les réglages du jeu ne font pas partie de la progression.
pub fn is_setting(rel: &str) -> bool {
    let r = rel.to_lowercase();
    ["setting", "config", "autocloud"].iter().any(|w| r.contains(w))
}

pub fn list(dir: &Path) -> Result<Vec<Entry>, String> {
    if dir.parent().is_none() || dir.components().count() < 4 { return Err("Ce dossier est trop large pour être un dossier de sauvegardes.".into()); }
    let mut out = vec![];
    walk(dir, dir, 0, &mut out).map_err(|e| format!("Dossier illisible : {e}"))?;
    if out.len() > MAX_FILES || out.iter().map(|e| e.size).sum::<u64>() > MAX_BYTES {
        return Err("Trop de fichiers : choisis le dossier des sauvegardes, pas celui du jeu.".into());
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

fn walk(root: &Path, dir: &Path, depth: u8, out: &mut Vec<Entry>) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let (p, t) = (e.path(), e.file_type()?);
        if t.is_dir() && depth < 3 { walk(root, &p, depth + 1, out)?; }
        if !t.is_file() || p.extension().is_some_and(|x| x == TMP) || out.len() > MAX_FILES { continue; }
        let m = e.metadata()?;
        out.push(Entry {
            rel: p.strip_prefix(root).unwrap_or(&p).to_string_lossy().into_owned(), size: m.len(),
            modified: m.modified()?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64),
        });
    }
    Ok(())
}

pub fn tracked(dir: &Path, skip: &BTreeSet<String>) -> Result<Vec<Entry>, String> {
    Ok(list(dir)?.into_iter().filter(|e| !skip.contains(&e.rel)).collect())
}

fn copy_all(from: &Path, to: &Path, files: &[Entry]) -> Result<(), String> {
    for f in files {
        let (src, dst) = (from.join(&f.rel), to.join(&f.rel));
        if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())?; }
        fs::copy(&src, &dst).map_err(|e| format!("Copie de {} impossible : {e}", f.rel))?;
        if fs::read(&src).ok() != fs::read(&dst).ok() { return Err(format!("{} a changé pendant la copie.", f.rel)); }
    }
    Ok(())
}

/// Copie l'état actuel dans dest. Si le jeu écrit au même moment, on recommence.
pub fn capture(dir: &Path, skip: &BTreeSet<String>, dest: &Path) -> Result<Vec<Entry>, String> {
    let mut error = String::new();
    for _ in 0..5 {
        let before = tracked(dir, skip)?;
        if before.is_empty() { return Err("Aucun fichier de sauvegarde dans ce dossier.".into()); }
        let _ = fs::remove_dir_all(dest);
        match copy_all(dir, dest, &before) {
            Ok(()) if tracked(dir, skip)? == before => return Ok(before),
            Ok(()) => error = "Le jeu est en train d'écrire.".into(),
            Err(e) => error = e,
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = fs::remove_dir_all(dest);
    Err(format!("{error} Réessaie dans un instant."))
}

const TMP: &str = "speedruntmp";

/// Remet un point en place. safety : la copie de l'état actuel, déjà faite, pour revenir en arrière en cas d'échec.
/// Les fichiers absents du point sont laissés tels quels.
pub fn restore(point: &Path, dir: &Path, safety: &Path) -> Result<usize, String> {
    let files = files_of(point)?;
    if files.is_empty() { return Err("Ce point est vide.".into()); }
    if let Err(e) = put(point, dir, &files) {
        let back = files_of(safety).and_then(|s| put(safety, dir, &s));
        return Err(match back {
            Ok(()) => format!("{e} Ta sauvegarde d'avant est intacte."),
            Err(x) => format!("{e} Retour en arrière incomplet ({x}) : ta sauvegarde d'avant est dans {}", safety.display()),
        });
    }
    Ok(files.len())
}

fn files_of(dir: &Path) -> Result<Vec<Entry>, String> {
    let mut v = vec![];
    walk(dir, dir, 0, &mut v).map_err(|e| format!("Point illisible : {e}"))?;
    Ok(v)
}

/// D'abord tout à côté, puis on échange : le jeu ne voit jamais un fichier à moitié écrit.
fn put(from: &Path, dir: &Path, files: &[Entry]) -> Result<(), String> {
    let tmp = |f: &Entry| { let mut p = dir.join(&f.rel).into_os_string(); p.push(format!(".{TMP}")); PathBuf::from(p) };
    let run = || -> Result<(), String> {
        for f in files {
            let t = tmp(f);
            if let Some(p) = t.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())?; }
            fs::copy(from.join(&f.rel), &t).map_err(|e| format!("Écriture de {} impossible : {e}.", f.rel))?;
            if t.metadata().map_or(0, |m| m.len()) != f.size { return Err(format!("{} mal copié.", f.rel)); }
        }
        for f in files { fs::rename(tmp(f), dir.join(&f.rel)).map_err(|e| format!("{} est bloqué par le jeu : {e}.", f.rel))?; }
        Ok(())
    };
    let r = run();
    if r.is_err() { for f in files { let _ = fs::remove_file(tmp(f)); } }
    r
}

/// Temps de jeu (ms) et morts écrits par le jeu dans sa sauvegarde Unreal. Vérifié sur Mortal Shell 2.
pub fn counters(b: &[u8]) -> Option<(i64, Option<i64>)> {
    if !b.starts_with(b"GVAS") { return None; }
    let float = |n| property(b, n, "FloatProperty").map(|v| f32::from_le_bytes(v) as f64);
    let s = float("TotalPlayTimeSeconds").filter(|s| (0.0..4e7).contains(s))?;
    let deaths = property(b, "TotalDeaths", "IntProperty").map(|v| (i32::from_le_bytes(v) as i64).max(0));
    Some(((s * 1000.0) as i64, deaths))
}

/// nom\0, longueur du type, type\0, 8 octets de taille, 1 drapeau, puis la valeur.
fn property(b: &[u8], name: &str, kind: &str) -> Option<[u8; 4]> {
    let mut key = [name.as_bytes(), &[0]].concat();
    key.extend((kind.len() as i32 + 1).to_le_bytes());
    key.extend([kind.as_bytes(), &[0]].concat());
    let at = b.windows(key.len()).position(|w| w == key)? + key.len() + 9;
    b.get(at..at + 4)?.try_into().ok()
}

pub fn modified(p: &Path) -> Option<i64> {
    Some(p.metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

/// key : le fichier, plus « |n » quand il contient plusieurs personnages.
pub struct Party { pub key: String, pub file: PathBuf, pub slot: String, pub name: Option<String>, pub level: Option<u32>, pub at: i64, pub ms: i64, pub deaths: Option<i64> }

/// Elden Ring : dix personnages dans un fichier. Vérifié sur une vraie sauvegarde ; les morts n'ont pas de place fixe, on ne les lit pas.
const ER_HEADS: u64 = 0x1901D04;
const ER_HEAD: usize = 0x24C;

fn elden_ring(f: &mut fs::File) -> Option<Vec<(usize, String, u32, i64)>> {
    let mut b = vec![0u8; 10 + 10 * ER_HEAD];
    f.seek(io::SeekFrom::Start(ER_HEADS)).ok()?;
    f.read_exact(&mut b).ok()?;
    Some((0..10).filter(|i| b[*i] == 1).filter_map(|i| {
        let h = &b[10 + i * ER_HEAD..];
        let name: Vec<u16> = h[..32].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        let n = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
        let (level, secs) = (n(0x22), n(0x26));
        ((1..=713).contains(&level) && secs < 40_000_000).then(|| (i, String::from_utf16_lossy(&name), level, secs as i64 * 1000))
    }).collect())
}

/// Les parties lisibles d'un fichier. Vide si on ne connaît pas ce jeu, ou s'il est en train d'écrire.
pub fn read(file: &Path) -> Vec<Party> {
    let go = || -> Option<Vec<Party>> {
        let at = modified(file)?;
        let mut f = fs::File::open(file).ok()?;
        let mut head = [0u8; 16];
        f.read_exact(&mut head).ok()?;
        let key = file.to_string_lossy().into_owned();
        if &head[..4] == b"BND4" && head[12] == 12 && f.metadata().ok()?.len() > 0x1960000 {
            return Some(elden_ring(&mut f)?.into_iter().map(|(i, name, level, ms)| Party {
                key: format!("{key}|{i}"), file: file.into(), slot: format!("{i}{name}"), name: Some(name), level: Some(level), at, ms, deaths: None }).collect());
        }
        if &head[..4] != b"GVAS" { return None; }
        let (ms, deaths) = counters(&fs::read(file).ok()?)?;
        let slot = file.file_name()?.to_string_lossy().chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
        Some(vec![Party { key, file: file.into(), slot, name: None, level: None, at, ms, deaths }])
    };
    go().unwrap_or_default()
}

pub fn key_file(key: &str) -> &Path { Path::new(key.split('|').next().unwrap_or(key)) }

/// Tous les fichiers du dossier dont on sait lire le temps de jeu.
pub fn parties(dir: &Path) -> Vec<Party> {
    list(dir).unwrap_or_default().iter().filter(|e| e.size < 50_000_000).flat_map(|e| read(&dir.join(&e.rel))).collect()
}

/// Une copie gardée par le jeu, pas la partie elle-même.
pub fn is_copy(p: &Path) -> bool {
    let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    ["backup", "lastgood", ".bak", "demo_"].iter().any(|w| n.contains(w))
}

pub struct Roots { pub roaming: PathBuf, pub local: PathBuf, pub documents: PathBuf }

fn norm(s: &str) -> String { s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect() }

/// Dossiers probables : les emplacements connus de FromSoftware, puis ceux des jeux Unreal au nom proche.
pub fn suggest(exe: &str, name: &str, r: &Roots) -> Vec<PathBuf> {
    let p = Path::new(exe);
    let stem = norm(&p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase().replace("-win64-shipping", ""));
    let keys: Vec<String> = [stem, norm(name)].into_iter().filter(|k| k.len() >= 4).collect();
    let near = |folder: &str| { let f = norm(folder); f.len() >= 4 && keys.iter().any(|k| k.contains(&f) || f.contains(k.as_str())) };
    let mut out = vec![];
    for root in [r.roaming.clone(), r.documents.join("NBGI")] {
        for d in subdirs(&root) {
            let known = ["EldenRing", "Nightreign", "DarkSoulsII", "DarkSoulsIII", "Sekiro", "ArmoredCore6", "DarkSouls", "DARK SOULS REMASTERED"]
                .iter().any(|k| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case(k)));
            if known && d.file_name().is_some_and(|n| keys.contains(&norm(&n.to_string_lossy()))) { out.push(d); }
        }
    }
    for d in subdirs(&r.local) {
        let s = d.join("Saved").join("SaveGames");
        if s.is_dir() && d.file_name().is_some_and(|n| near(&n.to_string_lossy())) { out.push(s); }
    }
    // Certains jeux Unreal gardent leurs sauvegardes dans leur propre dossier.
    if let Some(home) = p.parent() {
        let mut roots = vec![home.to_path_buf()];
        roots.extend(subdirs(home));
        roots.extend(home.ancestors().skip(1).take(2).map(Path::to_path_buf));
        out.extend(roots.into_iter().map(|d| d.join("Saved").join("SaveGames")).filter(|d| d.is_dir()));
    }
    out.dedup();
    out
}

fn subdirs(d: &Path) -> Vec<PathBuf> {
    fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("speedrun-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    fn write(d: &Path, files: &[(&str, &str)]) {
        for (n, t) in files { let p = d.join(n); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, t).unwrap(); }
    }
    fn read(d: &Path, n: &str) -> String { fs::read_to_string(d.join(n)).unwrap() }

    #[test]
    fn all_files_come_back_together() {
        let t = tmp("ensemble");
        let (game, a, safe) = (t.0.join("g"), t.0.join("a"), t.0.join("s"));
        write(&game, &[("World_1.sav", "w1"), ("id/Meta.sav", "m1"), ("GameSettings.sav", "son")]);
        let skip: BTreeSet<_> = ["GameSettings.sav".to_string()].into();
        assert_eq!(capture(&game, &skip, &a).unwrap().len(), 2);
        write(&game, &[("World_1.sav", "w2 plus long"), ("id/Meta.sav", "m2"), ("GameSettings.sav", "son2"), ("Neuf.sav", "n")]);
        capture(&game, &skip, &safe).unwrap();
        assert_eq!(restore(&a, &game, &safe), Ok(2));
        assert_eq!((read(&game, "World_1.sav"), read(&game, "id/Meta.sav")), ("w1".into(), "m1".into()));
        assert_eq!((read(&game, "GameSettings.sav"), read(&game, "Neuf.sav")), ("son2".into(), "n".into()));
        restore(&safe, &game, &a).unwrap();
        assert_eq!(read(&game, "World_1.sav"), "w2 plus long");
        assert!(list(&game).unwrap().iter().all(|e| !e.rel.ends_with(TMP)));
    }

    /// Un fichier tenu par le jeu : tout doit revenir à l'état d'avant, jamais un mélange.
    #[test]
    fn locked_file_rolls_everything_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tmp("bloque");
        let (game, a, safe) = (t.0.join("g"), t.0.join("a"), t.0.join("s"));
        write(&game, &[("a.sav", "vieux"), ("b.sav", "vieux")]);
        capture(&game, &BTreeSet::new(), &a).unwrap();
        write(&game, &[("a.sav", "neuf"), ("b.sav", "neuf")]);
        capture(&game, &BTreeSet::new(), &safe).unwrap();
        let hold = fs::OpenOptions::new().read(true).share_mode(1).open(game.join("b.sav")).unwrap();
        let e = restore(&a, &game, &safe).unwrap_err();
        drop(hold);
        assert_eq!((read(&game, "a.sav"), read(&game, "b.sav")), ("neuf".into(), "neuf".into()), "{e}");
    }

    #[test]
    fn finds_save_folders() {
        let t = tmp("trouve");
        let r = Roots { roaming: t.0.join("r"), local: t.0.join("l"), documents: t.0.join("d") };
        for d in ["r/EldenRing/765", "r/Autre", "l/MortalShell2/Saved/SaveGames", "l/Wardogs/Saved/SaveGames", "jeu/b1/Saved/SaveGames/1"] { fs::create_dir_all(t.0.join(d)).unwrap(); }
        assert_eq!(suggest("C:\\Games\\Mortal Shell II\\MortalShell2.exe", "x", &r), [r.local.join("MortalShell2/Saved/SaveGames")]);
        assert_eq!(suggest("C:\\J\\eldenring.exe", "ELDEN RING", &r), [r.roaming.join("EldenRing")]);
        let shim = t.0.join("jeu/b1.exe");
        assert_eq!(suggest(&shim.to_string_lossy(), "Wukong", &r), [t.0.join("jeu/b1/Saved/SaveGames")]);
    }

    #[test]
    fn reads_the_game_clock() {
        let prop = |n: &str, k: &str, v: [u8; 4]| [n.as_bytes(), &[0], &(k.len() as i32 + 1).to_le_bytes(), k.as_bytes(), &[0, 0, 0, 0, 0, 4, 0, 0, 0, 0], &v].concat();
        let b = [b"GVAS....TotalDeaths\0\x05\0\0\0None\0".to_vec(), prop("TotalPlayTimeSeconds", "FloatProperty", 20476.5f32.to_le_bytes()), prop("TotalDeaths", "IntProperty", 28i32.to_le_bytes())].concat();
        assert_eq!(counters(&b), Some((20_476_500, Some(28))));
        assert_eq!((counters(&b[4..]), counters(&b[..60])), (None, None));
        assert!(is_copy(Path::new("a/WorldState_Backup_1_0.sav")) && is_copy(Path::new("WorldState_1.sav.bak")) && !is_copy(Path::new("Backup/WorldState_1.sav")));
    }

    #[test]
    fn reads_elden_ring_characters() {
        let t = tmp("er");
        let mut b = vec![0u8; 0x1960001];
        b[..4].copy_from_slice(b"BND4");
        b[12] = 12;
        let at = ER_HEADS as usize;
        b[at + 3] = 1;
        let h = at + 10 + 3 * ER_HEAD;
        for (i, c) in "Élu".encode_utf16().enumerate() { b[h + i * 2..h + i * 2 + 2].copy_from_slice(&c.to_le_bytes()); }
        b[h + 0x22] = 42;
        b[h + 0x26..h + 0x2A].copy_from_slice(&3600u32.to_le_bytes());
        let f = t.0.join("ER0000.sl2");
        fs::write(&f, &b).unwrap();
        let p = super::read(&f);
        assert_eq!((p.len(), p[0].name.as_deref(), p[0].level, p[0].ms, p[0].deaths), (1, Some("Élu"), Some(42), 3_600_000, None));
        assert!(p[0].key.ends_with("ER0000.sl2|3") && key_file(&p[0].key) == f);
        fs::write(&f, b"BND4").unwrap();
        assert!(super::read(&f).is_empty());
    }

    #[test]
    fn refuses_a_whole_drive() { assert!(list(Path::new("C:\\")).is_err() && list(Path::new("C:\\Users")).is_err()); }
}
