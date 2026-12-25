//! L'overlay laisse passer les clics, donc il ne voit pas la souris : on regarde sa position nous-mêmes.
use crate::{db, show_commands, App};
use std::{sync::atomic::Ordering::Relaxed, time::Duration};
use tauri::{AppHandle, Manager};

#[repr(C)]
#[derive(Default)]
struct Point { x: i32, y: i32 }

#[link(name = "user32")]
extern "system" { fn GetCursorPos(p: *mut Point) -> i32; }

/// Position de la souris, même invisible : à la manette, beaucoup de jeux cachent le curseur.
fn cursor() -> Option<(i32, i32)> {
    let mut p = Point::default();
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

const STEP: Duration = Duration::from_millis(50);
/// Traverser l'overlay ne l'ouvre pas ; en sortir un instant ne le ferme pas.
const OPEN_AFTER: u32 = 3;
const CLOSE_AFTER: u32 = 6;

pub fn watch(h: AppHandle) {
    let mut count = 0;
    loop {
        std::thread::sleep(STEP);
        let app = h.state::<App>();
        if app.session.lock().unwrap().is_none() { count = 0; std::thread::sleep(STEP * 4); continue; }
        let open = app.hover.load(Relaxed);
        if inside(&h) == open { count = 0; continue; }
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
    let hot = (*app.hot_width.lock().unwrap() * k) as i32;
    let right = db::setting(&app.db.lock().unwrap(), "corner", "tr").ends_with('r');
    let left = if right { p.x + s.width as i32 - hot } else { p.x };
    (left..left + hot).contains(&x) && (p.y..p.y + s.height as i32).contains(&y)
}
