//! La fenêtre de l'overlay : sa place, le glisser, et le survol.
//! Elle a une taille fixe et laisse passer les clics ; le chrono est calé dans l'un de ses coins.
//! Ce coin dépend de la moitié d'écran où il se trouve, donc les commandes s'ouvrent toujours vers le centre.
use crate::{db, show_commands, App};
use rusqlite::Connection;
use std::{sync::atomic::Ordering::Relaxed, time::Duration};
use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, WebviewWindow};

pub const MARGIN: f64 = 16.0;
const SIZE: (f64, f64) = (960.0, 420.0);

#[repr(C)]
#[derive(Default)]
struct Point { x: i32, y: i32 }

#[link(name = "user32")]
extern "system" {
    fn GetCursorPos(p: *mut Point) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn GetSystemMetrics(index: i32) -> i32;
}

/// Position de la souris, même invisible : à la manette, beaucoup de jeux cachent le curseur.
fn cursor() -> Option<(i32, i32)> {
    let mut p = Point::default();
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

/// Le bouton principal de la souris est-il enfoncé (gaucher compris) ?
fn pressed() -> bool {
    const SWAPPED: i32 = 23;
    unsafe { GetAsyncKeyState(if GetSystemMetrics(SWAPPED) != 0 { 2 } else { 1 }) < 0 }
}

pub fn save(c: &Connection, corner: &str, dx: f64, dy: f64) -> rusqlite::Result<()> {
    db::set_setting(c, "corner", corner)?;
    db::set_setting(c, "offset", &format!("{dx},{dy}"))
}

/// Coin d'ancrage, et distance du chrono aux deux bords de ce coin.
fn load(c: &Connection) -> (String, f64, f64) {
    let o = db::setting(c, "offset", "");
    let (dx, dy) = o.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))).unwrap_or((MARGIN, MARGIN));
    (db::setting(c, "corner", "tr"), dx, dy)
}

/// Début d'un segment de longueur len, collé à gauche ou à droite d'un espace [from, from+space].
fn align(end: bool, from: i32, space: i32, len: i32, gap: i32) -> i32 {
    if end { from + space - len - gap } else { from + gap }
}

/// Bord le plus proche et distance à ce bord.
fn nearest(pos: i32, len: i32, from: i32, space: i32) -> (bool, i32) {
    let end = pos + len / 2 >= from + space / 2;
    (end, if end { from + space - pos - len } else { pos - from })
}

struct Screen { x: i32, y: i32, w: i32, h: i32, k: f64 }

fn screen(w: &WebviewWindow) -> tauri::Result<Screen> {
    let m = w.primary_monitor()?.ok_or(tauri::Error::WindowNotFound)?;
    Ok(Screen { x: m.position().x, y: m.position().y, w: m.size().width as i32, h: m.size().height as i32, k: m.scale_factor() })
}

pub fn place(h: &AppHandle) -> tauri::Result<()> {
    let w = h.get_webview_window("overlay").ok_or(tauri::Error::WindowNotFound)?;
    let (corner, dx, dy) = load(&h.state::<App>().db.lock().unwrap());
    let s = screen(&w)?;
    let px = |v: f64| (v * s.k).round() as i32;
    w.set_size(LogicalSize::new(SIZE.0, SIZE.1))?;
    w.set_position(PhysicalPosition::new(
        align(corner.ends_with('r'), s.x, s.w, px(SIZE.0), px(dx)),
        align(corner.starts_with('b'), s.y, s.h, px(SIZE.1), px(dy))))
}

/// Suit la souris jusqu'au relâchement, puis rend le nouveau coin d'ancrage. width, height : le chrono.
pub fn drag(h: &AppHandle, width: f64, height: f64) -> Result<String, String> {
    let e = |x: tauri::Error| x.to_string();
    let app = h.state::<App>();
    let w = h.get_webview_window("overlay").ok_or("pas d'overlay")?;
    let (corner, ..) = load(&app.db.lock().unwrap());
    let s = screen(&w).map_err(e)?;
    let (p, size) = (w.outer_position().map_err(e)?, w.outer_size().map_err(e)?);
    let (pw, ph) = ((width * s.k).round() as i32, (height * s.k).round() as i32);
    // Place du chrono dans sa fenêtre.
    let inner = (align(corner.ends_with('r'), 0, size.width as i32, pw, 0), align(corner.starts_with('b'), 0, size.height as i32, ph, 0));
    let mut pill = (p.x + inner.0, p.y + inner.1);
    let start = cursor().ok_or("souris introuvable")?;
    let grab = (start.0 - pill.0, start.1 - pill.1);
    app.dragging.store(true, Relaxed);
    while pressed() {
        if let Some((x, y)) = cursor() {
            let next = ((x - grab.0).clamp(s.x, s.x + s.w - pw), (y - grab.1).clamp(s.y, s.y + s.h - ph));
            if next != pill {
                pill = next;
                let _ = w.set_position(PhysicalPosition::new(pill.0 - inner.0, pill.1 - inner.1));
            }
        }
        std::thread::sleep(Duration::from_millis(7));
    }
    app.dragging.store(false, Relaxed);
    let ((right, dx), (bottom, dy)) = (nearest(pill.0, pw, s.x, s.w), nearest(pill.1, ph, s.y, s.h));
    let corner = format!("{}{}", if bottom { 'b' } else { 't' }, if right { 'r' } else { 'l' });
    save(&app.db.lock().unwrap(), &corner, dx as f64 / s.k, dy as f64 / s.k).map_err(|x| x.to_string())?;
    Ok(corner)
}

const STEP: Duration = Duration::from_millis(40);
/// Traverser l'overlay ne l'ouvre pas ; en sortir un instant ne le ferme pas.
const OPEN_AFTER: u32 = 3;
const CLOSE_AFTER: u32 = 7;

pub fn watch(h: AppHandle) {
    let mut count = 0;
    loop {
        std::thread::sleep(STEP);
        let app = h.state::<App>();
        if app.session.lock().unwrap().is_none() { count = 0; std::thread::sleep(STEP * 4); continue; }
        let open = app.hover.load(Relaxed);
        if app.dragging.load(Relaxed) || inside(&h) == open { count = 0; continue; }
        count += 1;
        if count >= if open { CLOSE_AFTER } else { OPEN_AFTER } {
            count = 0;
            app.hover.store(!open, Relaxed);
            show_commands(&h);
        }
    }
}

fn inside(h: &AppHandle) -> bool {
    let (Some((x, y)), Some(w)) = (cursor(), h.get_webview_window("overlay")) else { return false };
    let (Ok(p), Ok(s), Ok(k)) = (w.outer_position(), w.outer_size(), w.scale_factor()) else { return false };
    let app = h.state::<App>();
    let hot = *app.hot.lock().unwrap();
    let (hw, hh) = ((hot.0 * k) as i32, (hot.1 * k) as i32);
    let (corner, ..) = load(&app.db.lock().unwrap());
    let left = align(corner.ends_with('r'), p.x, s.width as i32, hw, 0);
    let top = align(corner.starts_with('b'), p.y, s.height as i32, hh, 0);
    (left..left + hw).contains(&x) && (top..top + hh).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lâché n'importe où, le chrono se retrouve au même pixel une fois ré-ancré.
    #[test]
    fn dropping_keeps_the_same_spot() {
        for pos in [0, 300, 879, 880, 1500, 1760] {
            let (end, gap) = nearest(pos, 160, 0, 1920);
            let window = align(end, 0, 1920, 320, gap);
            assert_eq!(window + align(end, 0, 320, 160, 0), pos);
            assert_eq!(end, pos + 80 >= 960);
        }
    }
}
