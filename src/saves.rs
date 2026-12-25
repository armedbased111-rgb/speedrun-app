//! Points de sauvegarde : un point = tous les fichiers suivis du jeu, copiés ensemble.
//! Règle : rien n'est écrasé sans qu'une copie de l'état actuel ait été faite et vérifiée juste avant.
use serde::Serialize;
use std::{collections::BTreeSet, fs, io, path::{Path, PathBuf}, time::{Duration, UNIX_EPOCH}};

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
    fn refuses_a_whole_drive() { assert!(list(Path::new("C:\\")).is_err() && list(Path::new("C:\\Users")).is_err()); }
}
