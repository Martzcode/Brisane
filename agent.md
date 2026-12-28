# Brisane — Instructions pour l'agent

> Les instructions vivent uniquement dans ce fichier (`agent.md`). `CLAUDE.md` ne fait que l'importer : ne rien y ajouter. Toute nouvelle instruction va ici.

## Règles de workflow

- À chaque ajout de nouvelle fonctionnalité, créer une branche depuis `main` avant de commencer, nommée `feature/nom-court` (minuscules, mots séparés par des tirets).
- Les branches doivent exister en ligne (sur `origin`), pas seulement en local : pousser la branche dès sa création (`git push -u origin <branche>`), puis après chaque commit.
- Attendre la validation des modifications par l'utilisateur avant d'ouvrir une PR et avant tout merge.
- Une fois les modifications validées par l'utilisateur, enchaîner sans redemander de validation : PR, merge, puis push de `main`.
- À chaque bug corrigé, ajouter une entrée détaillée dans `docs/bugs.md` (symptôme, cause, correction, vérification), dans la même branche que la correction et en suivant le modèle du document. Un bug dont la cause reste inconnue y est noté aussi.
- Avant de chercher la cause d'un bug, consulter `docs/bugs.md` : il a peut-être déjà été rencontré.

## Projet

Brisane est un navigateur web léger et sécurisé.

### Stack

- Langage : Rust.
- Moteur de rendu web : Servo.
- Interface : egui.

### Architecture

- Servo et egui doivent rester isolés derrière des abstractions (traits) propres au projet, pour pouvoir les remplacer plus tard.
- Le cœur de l'application ne dépend jamais directement de Servo ni d'egui : seuls des modules d'adaptation dédiés les utilisent.
- Aucun type de Servo ou d'egui ne doit apparaître dans les interfaces publiques du cœur.

### Langue

- Code et commentaires en anglais.
- Échanges avec l'utilisateur en français et/ou en anglais (suivre la langue utilisée par l'utilisateur).

## Conventions

### Sécurité

- Ne jamais désactiver une protection (sandbox, isolation des processus, vérification TLS, CSP) sans accord explicite de l'utilisateur.
- Toute entrée externe (URL, contenu de page, réponse réseau) est non fiable et doit être validée.
- Pas de secrets, tokens ou données utilisateur dans les logs ni dans le dépôt.
- Ajouter une dépendance demande la validation de l'utilisateur (surface d'attaque et poids).

### Légèreté

- Privilégier peu de dépendances et une faible empreinte mémoire et disque.
- Signaler tout ajout qui alourdit sensiblement le démarrage ou la taille du binaire.

### Qualité du code

- Formater avec `cargo fmt` (rustfmt) et analyser avec `cargo clippy -- -D warnings` (les avertissements sont traités comme des erreurs).
- Avant de soumettre des modifications pour validation, lancer `cargo fmt`, `cargo clippy -- -D warnings`, puis `cargo test`, et corriger ce qui échoue.

### Git

- Messages de commit au format `type: description` (`feat`, `fix`, `refactor`, `docs`, `test`, `chore`).
- Un commit par changement logique.
