# Speedrun

App locale pour s'entraîner et speedrunner : bibliothèque de jeux, splitter, entraînement par boss, progression, overlay.

## Installer (Windows)

1. Télécharge `Speedrun.exe` dans les [Releases](https://github.com/armedbased111-rgb/speedrun-app/releases) et mets-le où tu veux.
2. Lance-le. L'app n'est pas signée : si Windows affiche un avertissement, « Informations complémentaires » puis « Exécuter quand même ».
3. « + Ajouter un jeu », puis choisis l'exe ou le dossier du jeu.

Tout reste sur ton PC : pas de compte, pas d'envoi de données.

## Trois modes

- **Run** : splits, record, écarts.
- **Découverte** : ta première partie sur un jeu. Le chrono démarre et s'arrête avec le jeu, jour après jour.
  Mortal Shell 2 : temps et morts lus dans la sauvegarde. Elden Ring : temps lu, morts à la touche. Autres jeux : chrono, morts à la touche.
- **Practice** : un boss, ou plusieurs zones en boucle. On passe à la suivante après 1, 2, 3 ou 5 réussites d'affilée.

Les sauvegardes suivies sont seulement lues, jamais modifiées.

## Touches (modifiables dans Réglages, actives pendant une session)

| Touche | Action |
|---|---|
| Pavé 1 | Départ, puis split (ou réussi, ou pause en découverte) |
| Pavé 2 | Mort |
| Pavé 3 / 4 | Annuler / sauter un split ou une zone |
| Pavé 5 | Pause |
| Pavé 9 | Remettre à zéro |
| Pavé + / − | Enregistrer / recharger un point (practice) |
| Pavé 0 / 7 | Épingler l'overlay / détails |
| Ctrl + Pavé 9 | Terminer la session |

Pour recharger un point de sauvegarde : reviens d'abord au menu principal du jeu.

## Pour développer

Tauri 2 : moteur en Rust (`src/`), interface en HTML/CSS/JS sans dépendance (`ui/`).

Accueil : dernier jeu, records, classement des boss, totaux, jours. Page d'un jeu : barre latérale, mosaïque (chaque tuile ouvre son détail, Échap revient), vue Focus.
L'ancien design « Cible » est à l'étiquette git `cible`.

- `engine.rs` : le chrono, sans horloge ni base, testé seul
- `db.rs` : SQLite · `games.rs` : exe, Steam, détection · `main.rs` : session, touches, commandes

    cargo test
    cargo build --release

Données : `%APPDATA%\local.speedrun.app\speedrun.db`, une sauvegarde par jour dans `backups\` (14 gardées).
`SPEEDRUN_DATA=<dossier>` fait tourner l'app sur une autre base, pour tester sans toucher aux vraies runs.

Le jeu doit être en fenêtré sans bordure pour voir l'overlay.

## Sauvegardes

`saves.rs`. Un point copie tous les fichiers suivis du jeu dans `%APPDATA%\local.speedrun.app\saves\<jeu>\<point>\`.
Avant chaque chargement, l'état actuel est copié (10 gardés). Si un fichier est bloqué, tout revient à l'état d'avant.
Idée reprise de SoulsSpeedruns Save Organizer (Kahmul) ; aucun code repris, son dépôt n'a pas de licence.
