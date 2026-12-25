//! Le chrono. Aucune horloge ni base ici : le temps (ms) est toujours passé en paramètre.
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status { Ready, Running, Paused, Finished }

#[derive(Clone)]
pub struct Split {
    pub id: i64,
    pub name: String,
    pub note: String,
    /// Temps cumulé du record à ce split.
    pub pb: Option<i64>,
    /// Meilleur segment jamais fait sur ce split.
    pub best: Option<i64>,
}

/// Un double appui involontaire ne doit pas valider deux splits.
const DEBOUNCE_MS: i64 = 300;

pub struct Run {
    pub splits: Vec<Split>,
    pub times: Vec<Option<i64>>,
    pub deaths: i64,
    /// Morts sur chaque split.
    pub split_deaths: Vec<i64>,
    pub status: Status,
    acc: i64,
    since: Option<i64>,
    last_press: Option<i64>,
}

impl Run {
    pub fn new(splits: Vec<Split>) -> Self {
        Run { split_deaths: vec![0; splits.len()], splits, times: vec![], deaths: 0, status: Status::Ready, acc: 0, since: None, last_press: None }
    }

    fn clock(&self, now: i64) -> i64 { self.acc + self.since.map_or(0, |s| now - s) }

    pub fn elapsed(&self, now: i64) -> i64 {
        match self.status {
            Status::Finished => self.times.last().copied().flatten().unwrap_or(0),
            _ => self.clock(now),
        }
    }

    /// Démarre, valide le split en cours, ou reprend après une pause.
    pub fn split(&mut self, now: i64) -> bool {
        if self.last_press.is_some_and(|t| now - t < DEBOUNCE_MS) { return false; }
        match self.status {
            Status::Ready if !self.splits.is_empty() => {
                self.since = Some(now);
                self.status = Status::Running;
            }
            Status::Running => {
                self.times.push(Some(self.clock(now)));
                // L'horloge continue de tourner derrière : annuler le dernier split reprend sans perte.
                if self.times.len() == self.splits.len() { self.status = Status::Finished; }
            }
            Status::Paused => { self.pause(now); }
            _ => return false,
        }
        self.last_press = Some(now);
        true
    }

    /// Le dernier split ne se saute pas : sans lui, pas de temps final.
    pub fn skip(&mut self) -> bool {
        let ok = self.status == Status::Running && self.times.len() + 1 < self.splits.len();
        if ok { self.times.push(None); }
        ok
    }

    pub fn undo(&mut self) -> bool {
        if self.times.pop().is_none() { return false; }
        if self.status == Status::Finished { self.status = Status::Running; }
        self.last_press = None;
        true
    }

    pub fn pause(&mut self, now: i64) -> bool {
        match self.status {
            Status::Running => { self.acc = self.clock(now); self.since = None; self.status = Status::Paused; }
            Status::Paused => { self.since = Some(now); self.status = Status::Running; }
            _ => return false,
        }
        true
    }

    pub fn death(&mut self) -> bool {
        let ok = matches!(self.status, Status::Running | Status::Paused);
        if ok {
            self.deaths += 1;
            if let Some(d) = self.split_deaths.get_mut(self.times.len()) { *d += 1; }
        }
        ok
    }

    /// Durée du split i seul. Inconnue si le précédent a été sauté.
    pub fn segment(&self, i: usize) -> Option<i64> {
        let t = (*self.times.get(i)?)?;
        if i == 0 { Some(t) } else { Some(t - self.times[i - 1]?) }
    }

    pub fn delta(&self, i: usize) -> Option<i64> {
        Some((*self.times.get(i)?)? - self.splits[i].pb?)
    }

    pub fn is_gold(&self, i: usize) -> bool {
        matches!((self.segment(i), self.splits[i].best), (Some(s), Some(b)) if s < b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(n: usize) -> Run {
        Run::new((0..n).map(|i| Split {
            id: i as i64, name: format!("s{i}"), note: String::new(),
            pb: Some(1000 * (i as i64 + 1)), best: Some(900),
        }).collect())
    }

    #[test]
    fn full_run() {
        let mut r = run(2);
        assert!(r.split(5000));
        assert!(r.split(5800));
        assert!(r.split(7000));
        assert_eq!(r.status, Status::Finished);
        assert_eq!(r.elapsed(99_999), 2000);
        assert_eq!((r.delta(0), r.delta(1)), (Some(-200), Some(0)));
        assert!(r.is_gold(0) && !r.is_gold(1));
        assert!(!r.split(9000));
    }

    #[test]
    fn deaths_go_to_the_current_split() {
        let mut r = run(2);
        assert!(!r.death());
        r.split(0);
        r.death();
        r.split(1000);
        r.death();
        r.death();
        assert_eq!((r.deaths, r.split_deaths.as_slice()), (3, &[1, 2][..]));
    }

    #[test]
    fn double_press_ignored() {
        let mut r = run(2);
        r.split(0);
        assert!(!r.split(100));
        assert!(r.times.is_empty());
    }

    #[test]
    fn pause_stops_clock() {
        let mut r = run(1);
        r.split(0);
        r.pause(1000);
        assert_eq!(r.elapsed(50_000), 1000);
        r.split(60_000);
        assert_eq!(r.status, Status::Running);
        assert_eq!(r.elapsed(60_500), 1500);
    }

    #[test]
    fn undo_finish_keeps_clock_running() {
        let mut r = run(1);
        r.split(0);
        r.split(1000);
        assert!(r.undo());
        assert_eq!(r.elapsed(3000), 3000);
        assert!(r.split(3100));
        assert_eq!(r.elapsed(9000), 3100);
    }

    #[test]
    fn skip_blanks_next_segment() {
        let mut r = run(2);
        r.split(0);
        assert!(r.skip());
        assert!(!r.skip());
        r.split(1500);
        assert_eq!((r.segment(0), r.segment(1)), (None, None));
        assert_eq!(r.delta(1), Some(-500));
    }
}
