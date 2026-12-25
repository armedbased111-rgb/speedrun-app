//! Trouver les exe, leur icône, les lancer, et reconnaître ceux qui tournent.
use serde::Serialize;
use std::{os::windows::process::CommandExt, path::{Path, PathBuf}, process::Command};

const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize)]
pub struct Candidate { pub path: String, pub name: String, pub size: u64 }

const NOISE: [&str; 11] = ["unins", "crash", "redist", "vc_", "setup", "dxsetup", "dotnet",
    "easyanticheat", "installer", "cefprocess", "report"];

pub fn scan(dir: &Path) -> Vec<Candidate> {
    let mut out = vec![];
    walk(dir, 0, &mut out);
    out.sort_by_key(|c| std::cmp::Reverse(c.size));
    out.truncate(30);
    out
}

fn walk(dir: &Path, depth: u8, out: &mut Vec<Candidate>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let (p, Ok(t)) = (e.path(), e.file_type()) else { continue };
        if t.is_dir() {
            if depth < 6 { walk(&p, depth + 1, out); }
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
            let file = e.file_name().to_string_lossy().to_lowercase();
            if NOISE.iter().any(|n| file.contains(n)) { continue; }
            out.push(candidate(&p));
        }
    }
}

pub fn candidate(p: &Path) -> Candidate {
    let name = steam(p).map(|s| s.name)
        .unwrap_or_else(|| p.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    Candidate { path: p.to_string_lossy().into_owned(), name, size: p.metadata().map_or(0, |m| m.len()) }
}

pub struct Steam { pub root: PathBuf, pub name: String, pub appid: Option<String> }

/// Si l'exe est dans une bibliothèque Steam : son dossier, son vrai nom, son appid.
pub fn steam(exe: &Path) -> Option<Steam> {
    let common = exe.ancestors().find(|a| {
        a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("common"))
            && a.parent().and_then(|p| p.file_name()).is_some_and(|n| n.eq_ignore_ascii_case("steamapps"))
    })?;
    let folder = exe.strip_prefix(common).ok()?.components().next()?.as_os_str().to_string_lossy().into_owned();
    let mut s = Steam { root: common.join(&folder), name: folder.clone(), appid: None };
    for f in std::fs::read_dir(common.parent()?).into_iter().flatten().flatten() {
        if !f.path().extension().is_some_and(|x| x == "acf") { continue; }
        let Ok(txt) = std::fs::read_to_string(f.path()) else { continue };
        if acf(&txt, "installdir").is_some_and(|d| d.eq_ignore_ascii_case(&folder)) {
            s.appid = acf(&txt, "appid").filter(|a| a.bytes().all(|b| b.is_ascii_digit()));
            if let Some(n) = acf(&txt, "name") { s.name = n; }
            break;
        }
    }
    Some(s)
}

fn acf(txt: &str, key: &str) -> Option<String> {
    txt.lines().find_map(|l| {
        let p: Vec<_> = l.trim().split('"').collect();
        (p.len() >= 4 && p[1].eq_ignore_ascii_case(key)).then(|| p[3].to_string())
    })
}

/// Icône de l'exe en data URL. None si Windows n'en donne pas.
pub fn icon(exe: &str) -> Option<String> {
    let script = "Add-Type -A System.Drawing; $i=[Drawing.Icon]::ExtractAssociatedIcon($env:SR_EXE); \
        $m=New-Object IO.MemoryStream; $i.ToBitmap().Save($m,[Drawing.Imaging.ImageFormat]::Png); \
        [Convert]::ToBase64String($m.ToArray())";
    let o = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("SR_EXE", exe).creation_flags(NO_WINDOW).output().ok()?;
    let b64 = String::from_utf8(o.stdout).ok()?.trim().to_string();
    (o.status.success() && !b64.is_empty()).then(|| format!("data:image/png;base64,{b64}"))
}

pub fn launch(exe: &str, args: &str) -> Result<(), String> {
    let p = Path::new(exe);
    if !p.exists() { return Err(format!("Introuvable : {exe}")); }
    // Par Steam quand c'est possible : beaucoup de jeux refusent de démarrer sans lui.
    if args.is_empty() {
        if let Some(id) = steam(p).and_then(|s| s.appid) {
            return open::that_detached(format!("steam://rungameid/{id}")).map_err(|e| e.to_string());
        }
    }
    let r = Command::new(p).raw_arg(args).current_dir(p.parent().unwrap_or(p)).spawn();
    match r {
        Ok(_) => Ok(()),
        // 740 : le jeu demande les droits admin, on laisse Windows poser la question.
        Err(e) if e.raw_os_error() == Some(740) && args.is_empty() => open::that_detached(exe).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

pub struct Watched { pub id: i64, exe: String, file: String, root: Option<String> }

impl Watched {
    pub fn new(id: i64, exe: &str) -> Self {
        let p = Path::new(exe);
        Watched {
            id, exe: exe.to_lowercase(),
            file: p.file_name().unwrap_or_default().to_string_lossy().to_lowercase(),
            root: steam(p).map(|s| format!("{}\\", s.root.to_string_lossy().to_lowercase())),
        }
    }

    pub fn same_exe(&self, o: &Watched) -> bool { self.exe == o.exe }
    pub fn exe(&self) -> &str { &self.exe }

    /// `path` et `name` en minuscules. L'anti-triche peut cacher le chemin : on retombe sur le nom.
    pub fn matches(&self, path: Option<&str>, name: &str) -> bool {
        match path {
            Some(p) => p == self.exe || self.root.as_deref().is_some_and(|r| p.starts_with(r)),
            None => name == self.file,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_manifest() {
        let t = "\"AppState\"\n{\n\t\"appid\"\t\t\"42\"\n\t\"name\"\t\t\"Mon Jeu\"\n}";
        assert_eq!(acf(t, "appid").as_deref(), Some("42"));
        assert_eq!(acf(t, "name").as_deref(), Some("Mon Jeu"));
    }

    #[test]
    fn matching() {
        let w = Watched::new(1, "Q:\\SteamLibrary\\steamapps\\common\\Jeu\\start.exe");
        assert!(w.matches(Some("q:\\steamlibrary\\steamapps\\common\\jeu\\bin\\real.exe"), "real.exe"));
        assert!(!w.matches(Some("q:\\steamlibrary\\steamapps\\common\\jeu 2\\real.exe"), "real.exe"));
        assert!(w.matches(None, "start.exe"));
    }
}
