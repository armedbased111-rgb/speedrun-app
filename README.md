# Speedrun

App locale pour s'entraîner et speedrunner : bibliothèque de jeux, splitter, entraînement par boss, progression, overlay.
Tauri 2 : moteur en Rust (`src/`), interface en HTML/CSS/JS sans dépendance (`ui/`).

Page d'un jeu : barre latérale, mosaïque (chaque tuile ouvre son détail, Échap revient), vue Focus.
L'ancien design « Cible » est à l'étiquette git `cible`.

- `engine.rs` : le chrono, sans horloge ni base, testé seul
- `db.rs` : SQLite · `games.rs` : exe, Steam, détection · `main.rs` : session, touches, commandes

    cargo test
    cargo build --release

Données : `%APPDATA%\local.speedrun.app\speedrun.db`, une sauvegarde par jour dans `backups\` (14 gardées).
`SPEEDRUN_DATA=<dossier>` fait tourner l'app sur une autre base, pour tester sans toucher aux vraies runs.

Le jeu doit être en fenêtré sans bordure pour voir l'overlay.
