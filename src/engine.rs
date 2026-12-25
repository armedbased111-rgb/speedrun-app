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

/// Découverte : un chrono sans split, qui reprend d'un jour à l'autre.
pub struct Journey {
    pub id: i64,
    /// Temps déjà enregistré en base.
    pub saved: i64,
    pub deaths: i64,
    /// Morts comptées dans cette session : les seules qu'on peut annuler.
    pub mine: i64,
    /// Suit la sauvegarde du jeu : temps et morts viennent d'elle, le chrono ne fait que combler entre deux.
    pub linked: bool,
    /// Les morts se comptent à la touche (faux si la sauvegarde les donne).
    pub by_hand: bool,
    since: Option<i64>,
    last_press: Option<i64>,
}

/// Enregistré toutes les 5 s : un trou plus long que ça, c'est le PC qui dormait.
const LONGEST_GAP_MS: i64 = 30_000;

impl Journey {
    pub fn new(id: i64, saved: i64, deaths: i64, linked: bool) -> Self { Journey { id, saved, deaths, linked, by_hand: !linked, mine: 0, since: None, last_press: None } }

    pub fn status(&self) -> Status {
        if self.since.is_some() { Status::Running } else if self.saved > 0 { Status::Paused } else { Status::Ready }
    }

    pub fn elapsed(&self, now: i64) -> i64 { self.saved + self.since.map_or(0, |s| now - s) }

    /// Le temps à ajouter en base depuis la dernière fois, et si une veille a été retirée.
    pub fn take(&mut self, now: i64) -> (i64, bool) {
        let Some(s) = self.since.filter(|_| !self.linked) else { return (0, false) };
        let gap = now - s;
        self.since = Some(now);
        self.saved += gap.min(LONGEST_GAP_MS);
        (gap.min(LONGEST_GAP_MS), gap > LONGEST_GAP_MS)
    }

    /// Départ, pause ou reprise. Rend le temps à enregistrer.
    pub fn toggle(&mut self, now: i64) -> i64 {
        if self.linked || self.last_press.is_some_and(|t| now - t < DEBOUNCE_MS) { return 0; }
        self.last_press = Some(now);
        if self.since.is_some() { return self.pause(now); }
        self.since = Some(now);
        0
    }

    pub fn start(&mut self, now: i64) { self.since.get_or_insert(now); }

    /// La sauvegarde vient d'être écrite, il y a `age` ms : on se recale dessus.
    pub fn sync(&mut self, saved: i64, deaths: i64, now: i64, age: i64) {
        (self.saved, self.deaths) = (saved, deaths);
        if self.since.is_some() { self.since = Some(now - age); }
    }

    pub fn pause(&mut self, now: i64) -> i64 {
        let ms = self.take(now).0;
        self.since = None;
        ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journey_pauses_resumes_and_ignores_sleep() {
        let mut j = Journey::new(1, 0, 0, false);
        assert_eq!((j.status(), j.toggle(1000), j.toggle(1100)), (Status::Ready, 0, 0));
        assert_eq!(j.take(6000), (5000, false));
        assert_eq!((j.elapsed(7000), j.toggle(8000), j.status()), (6000, 2000, Status::Paused));
        assert_eq!((j.elapsed(90_000), j.take(90_000)), (7000, (0, false)));
        j.toggle(100_000);
        assert_eq!((j.take(8_000_000), j.saved), ((30_000, true), 37_000));
    }

    #[test]
    fn linked_journey_follows_the_save() {
        let mut j = Journey::new(1, 60_000, 2, true);
        j.start(1000);
        assert_eq!((j.toggle(2000), j.elapsed(11_000), j.take(11_000)), (0, 70_000, (0, false)));
        j.sync(68_000, 3, 12_000, 500);
        assert_eq!((j.elapsed(12_000), j.pause(20_000), j.elapsed(99_000), j.deaths), (68_500, 0, 68_000, 3));
    }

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
