# Bugs rencontrés et corrections

Ce document garde la trace des bugs déjà rencontrés dans Brisane : ce qu'on voyait, pourquoi cela arrivait et comment cela a été réglé. Il sert à reconnaître vite un problème qui revient, et à ne pas retirer par erreur une correction dont la raison n'est pas évidente.

Le plus récent est en haut de chaque partie. Chaque entrée indique le commit de la correction : `git show <commit>` en donne le détail.

## Ajouter une entrée

```markdown
### Titre court, tel que le problème se voit

- **Date et commit :** AAAA-MM-JJ, `abc1234`
- **Symptôme :** ce que voit l'utilisateur, et comment le reproduire.
- **Cause :** la vraie raison, pas seulement l'endroit où cela casse.
- **Correction :** ce qui a changé, et dans quels fichiers.
- **Vérification :** le test qui le couvre, ou l'essai fait à la main.
- **Reste à savoir :** limites, cas non couverts, pistes écartées. À omettre s'il n'y a rien à dire.
```

Si la cause n'a pas été trouvée, l'écrire clairement et mettre l'entrée dans « Problèmes non élucidés ».

## Arrêts et blocages

### Une adresse demandée pendant qu'une autre page arrive est ignorée

- **Date et commit :** 2026-12-29, « fix: let a new address replace a page still on its way »
- **Symptôme :** la nouvelle page ne vient jamais, sans aucun message. Avec un site qui ne répond pas, l'onglet reste bloqué jusqu'à ce que Servo abandonne. Pour le reproduire : demander une adresse dont le serveur ne répond jamais, puis une autre. Vu d'abord dans les tests, environ une fois sur quinze quand l'ordinateur est très occupé.
- **Cause :** Servo abandonne toute nouvelle demande tant que le serveur de la page précédente n'a pas répondu (`load_url` dans `servo-constellation`). Aucun événement ne le signale.
- **Correction :** copie modifiée de ce module dans `vendor/servo-constellation`. La dernière demande remplace celle qui est en route, que ce soit une adresse ou un lien. Une page ne peut pas remplacer une adresse demandée par l'utilisateur, sinon elle pourrait l'empêcher de partir (`from_embedder`).
- **Vérification :** `check_changing_address` dans `tests/servo_engine.rs` : serveur qui ne répond jamais, adresses demandées coup sur coup, deux liens de suite, et page qui essaie sans arrêt d'aller ailleurs. Ce test échoue avec la règle d'origine de Servo.
- **Reste à savoir :** redemander l'adresse depuis Brisane a été écarté : il aurait fallu attendre la réponse du premier serveur.

### Un nouvel onglet est affiché comme planté alors que l'ordinateur est très occupé

- **Date et commit :** 2026-12-29, « fix: do not take slow pages for crashed ones »
- **Symptôme :** la page d'erreur s'affiche dans un onglet qui vient de s'ouvrir, sans que rien ait planté. Vu en lançant trois séries de tests en même temps.
- **Cause :** Brisane interroge chaque page toutes les demi-secondes et la croit perdue après deux échecs. Une page dont le processus n'a pas encore démarré échoue de la même façon.
- **Correction :** une page qui n'a encore jamais répondu a droit à 20 échecs, soit environ 10 secondes (`Health::is_gone` dans `src/engine/servo_adapter.rs`). Les autres gardent la détection rapide.
- **Vérification :** `tests/servo_engine.rs` lancé 44 fois, par groupes de quatre à la fois, sans revoir ce faux plantage. `tests/isolation.rs` vérifie que les vrais plantages sont toujours détectés.

### Brisane se ferme au survol ou au clic d'un bouton de Wikipédia

- **Date et commit :** 2026-12-28, `18f19c2`
- **Symptôme :** la fenêtre disparaît d'un coup, sans message, en allant sur le menu ☰ de Wikipédia. Le programme se termine avec le code `0xc0000409` (vu comme 127 depuis Git Bash). Rien dans le journal de Windows.
- **Cause :** le pilote graphique Intel (`ig9icd64.dll`, vu avec une HD Graphics 520, version 27.20.100.9416) arrête tout le programme pendant qu'il prépare un shader de WebRender : `brush_image` avec l'option `DUAL_SOURCE_BLENDING`. WebRender ne s'en sert que pour `mix-blend-mode: multiply`, que Wikipédia applique à ses boutons. L'arrêt a lieu dans le processus principal, donc l'isolation des pages ne protège pas.
- **Correction :** copie modifiée de WebRender dans `vendor/webrender`. Ce mode passe par un autre shader (voir `from_mix_blend_mode` dans `src/renderer/mod.rs`), pour le même résultat. Le texte garde le « dual source blending », nécessaire à sa netteté.
- **Vérification :** `check_drawing` dans `tests/servo_engine.rs`. À la main sur le PC concerné : les 16 modes de fusion, des filtres, des dégradés et des ombres.
- **Reste à savoir :** les machines Windows de la CI n'ont pas de carte graphique, ce cas ne peut donc être vérifié que sur une vraie machine. Désactiver complètement le « dual source blending » aurait aussi évité l'arrêt, mais avec un texte moins net. Pour trouver la cause d'un arrêt sans message, il a fallu lire la pile d'appels avec un débogueur, puis afficher le nom de chaque shader préparé.

### Une page occupée continue de tourner après la fermeture de Brisane

- **Date et commit :** 2026-12-27, `bdefe6f`, puis `00d35fd` pour Linux
- **Symptôme :** des processus restent en mémoire sans aucune fenêtre après la fermeture, si une page était dans une boucle sans fin. Sous Windows, une page plantée semblait aussi figée pendant de longues secondes.
- **Cause :** les processus des pages se ferment normalement d'eux-mêmes, mais pas s'ils sont occupés. Sous Linux, une première correction ne suffisait pas : `process::exit` fait d'abord un nettoyage, bloqué par ce que le moteur de script utilisait encore. Sous Windows, le système gardait le processus planté le temps d'écrire sa mémoire dans un rapport.
- **Correction :** `src/lifeline.rs`. Le processus principal tient un verrou sur un fichier, que le système libère quoi qu'il arrive à sa fin. Les pages attendent ce verrou et s'arrêtent avec `_exit`, sans nettoyage. Le rapport de Windows est désactivé pour ces processus, ce qui évite aussi d'écrire sur le disque des données privées.
- **Vérification :** `check_abrupt_end` dans `tests/isolation.rs`, lancé trois fois de suite car le blocage n'arrivait que de temps en temps.

### Une page avec beaucoup d'éléments imbriqués ferme Brisane

- **Date et commit :** 2026-12-26, `07587db`, puis `1531818`
- **Symptôme :** Brisane se ferme sur Facebook, puis sur toute page ayant environ 400 éléments les uns dans les autres.
- **Cause :** Servo met en page de façon récursive, sur des threads dont la pile ne fait que 512 Ko. Elle déborde, ce qui arrête le processus entier.
- **Correction :** pile de 64 Mo, avec `SERVO_STYLE_THREAD_STACK_SIZE_KB` dans `.cargo/config.toml`. Cette mémoire est seulement réservée : elle n'est utilisée que par les pages qui en ont besoin. Une première valeur de 4 Mo réglait Facebook, mais pas le cas général.
- **Vérification :** page `/deep` dans `tests/servo_engine.rs`.
- **Reste à savoir :** plus loin, c'est la pile du thread de script qui déborde, et Servo en fixe la taille. Mesuré le 2026-12-29 en version optimisée sous Windows : 1500 niveaux passent, 2500 débordent. En version de développement sous Windows, la limite est entre 600 et 700, d'où une page de test moins profonde. Depuis l'isolation des pages, seul l'onglet concerné est perdu.

### Une adresse ouverte dès le démarrage est perdue

- **Date et commit :** 2026-12-18, `d98ff21`
- **Symptôme :** la page demandée juste après le lancement ne s'affiche jamais.
- **Cause :** Servo charge d'abord une page blanche. Une demande faite avant la fin de ce chargement était perdue.
- **Correction :** `ServoEngine::new` attend la fin de la page blanche avant de rendre la main.
- **Vérification :** `tests/servo_engine.rs`, qui charge une page dès la création du moteur.

## Affichage des pages

### Des carrés noirs à la place des icônes

- **Date et commit :** 2026-12-28, `759e614`
- **Symptôme :** sur Wikipédia, le menu ☰ et les flèches pour dérouler sont des carrés pleins. D'autres sites sont touchés.
- **Cause :** ces icônes sont une couleur unie vue à travers un dessin, grâce à `mask-image`. Servo sait lire cette propriété, mais elle est désactivée et rien ne la dessine : il ne reste que la couleur.
- **Correction :** copie modifiée de `servo-layout` dans `vendor/servo-layout`. L'image du masque est dessinée avec la couleur du fond à la place des siennes (voir `is_masked_color` dans `display_list/mod.rs`), et la propriété est activée dans `layout_impl.rs`. Tant que l'image n'est pas chargée, rien n'est affiché.
- **Vérification :** `check_drawing` dans `tests/servo_engine.rs`, et à la main sur Wikipédia, GitHub et MDN.
- **Reste à savoir :** les masques sur du texte, des photos ou un fond en image restent ignorés.

### Le QR code de connexion de Facebook ne s'affiche pas

- **Date et commit :** 2026-12-26, `ffff129`
- **Symptôme :** un espace vide à la place du QR code.
- **Cause :** le site attend la réponse de `document.fonts.load()` avant de dessiner. Servo a cette fonction, mais ne l'active pas par défaut.
- **Correction :** option `dom_fontface_enabled` dans `src/engine/servo_adapter.rs`.
- **Vérification :** page `/fonts` dans `tests/servo_engine.rs`.

### Les grandes pages mettent très longtemps à apparaître, ou n'apparaissent pas

- **Date et commit :** 2026-12-18, `6401dd7`
- **Symptôme :** aucune image pour un long article de Wikipédia.
- **Cause :** `WebView::take_screenshot` attend que la page soit totalement stable : images, polices, mise en page.
- **Correction :** les pixels sont lus directement après chaque dessin, dans `request_frame` (`src/engine/servo_adapter.rs`).
- **Vérification :** mesures avec `examples/measure_load.rs`.

## Listes, fichiers et saisie

### Un champ de fichier affiche toujours « No file chosen »

- **Date et commit :** 2026-12-28, `157b545`
- **Symptôme :** le fichier choisi est bien reçu par la page, mais son nom n'apparaît pas.
- **Cause :** Servo ne redessine ce champ que lorsqu'un de ses attributs change.
- **Correction :** le script de Brisane bascule deux fois un attribut (`data-refresh`) après le choix, dans `src/engine/servo_downloads.rs`.
- **Vérification :** à la main, dans l'application.

### Une option de liste déroulante cliquée n'est pas prise en compte

- **Date et commit :** 2026-12-25, `00ebac3`
- **Symptôme :** la liste se ferme, mais la valeur ne change pas.
- **Cause :** la liste est dessinée par egui au-dessus de la page. Le clic retirait le focus à la page, et Servo ignore le choix dès que l'élément perd le focus.
- **Correction :** la page garde le focus tant qu'une liste est ouverte, dans `src/ui/egui_adapter.rs`.
- **Vérification :** `a_list_option_is_chosen_with_a_click` dans `src/ui/egui_adapter.rs`.

### Une liste déroulante se referme au premier clic

- **Date et commit :** 2026-12-25, `3bd92ad`
- **Symptôme :** il faut cliquer deux fois pour ouvrir une liste.
- **Cause :** bug de Servo. La liste s'ouvre à l'appui, puis se ferme quand ce même appui donne le focus à l'élément.
- **Correction :** si la liste se ferme moins de 100 ms après son ouverture, l'appui est rejoué une seule fois (`reopen_select` dans `src/engine/servo_adapter.rs`).
- **Vérification :** `tests/servo_engine.rs`, avec une vraie liste.

### Le copier-coller ne marche pas avec les autres programmes

- **Date et commit :** 2026-12-25, `5bf7e5d`
- **Symptôme :** Ctrl+C et Ctrl+V dans l'interface n'échangent rien avec le reste du système.
- **Cause :** la prise en charge du presse-papiers est une option d'eframe, laissée de côté avec les options par défaut.
- **Correction :** option `clipboard` d'eframe pour Windows et macOS, dans `Cargo.toml`.
- **Vérification :** à la main.
- **Reste à savoir :** pas activée sous Linux, où elle ajouterait plusieurs dépendances pour Wayland.

## Interface

### Des carrés à la place des icônes de la barre d'outils

- **Date et commit :** 2026-12-25, `dbc88f1`
- **Symptôme :** les boutons Précédent, Suivant et Recharger affichent un carré vide.
- **Cause :** les polices d'emojis d'egui ne sont pas incluses, pour garder un programme léger. Les caractères choisis n'existaient pas dans les polices restantes.
- **Correction :** d'autres caractères, affichés avec la police à largeur fixe, la seule à contenir des flèches (`icon_button` dans `src/ui/egui_adapter.rs`).
- **Vérification :** `toolbar_icons_exist_in_the_bundled_fonts`. Toute nouvelle icône doit y être ajoutée.

### Une fenêtre de console s'ouvre avec Brisane sous Windows

- **Date et commit :** 2026-12-27, `9e80c81`
- **Symptôme :** une fenêtre noire accompagne celle du navigateur.
- **Cause :** Windows ouvre une console pour tout programme qui n'est pas déclaré comme graphique.
- **Correction :** déclaration en tête de `src/main.rs`, sauf en version de développement où la console sert aux messages. Les erreurs de démarrage s'affichent dans une boîte de dialogue.
- **Vérification :** à la main.

## Construction, tests et publication

### Les tests de Servo échouent sur les machines Windows de GitHub

- **Date et commit :** 2026-12-25, `ed8abee`
- **Symptôme :** la CI échoue sous Windows alors que tout passe sur un PC.
- **Cause :** ces machines n'ont pas de carte graphique, et Servo ne démarre pas avec leur pilote OpenGL de base.
- **Correction :** sous Windows, la CI compile tout mais ne lance que les tests unitaires (`.github/workflows/ci.yml`). Les tests complets tournent sous Linux.
- **Reste à savoir :** les tests complets sont donc à lancer sur un vrai PC Windows avant chaque PR.

### La construction des tests échoue avec « required to be available in rlib format »

- **Date :** 2026-12-29
- **Symptôme :** `cargo test` s'arrête sur des fichiers prétendument introuvables, alors qu'ils existent.
- **Cause :** très probablement un manque de mémoire. Chaque programme de test demande 5 à 6 Go pendant sa liaison, et cargo en lie plusieurs à la fois.
- **Correction :** sur un PC de 16 Go, lancer `cargo test -j 1`, ou `-j 2` si rien d'autre ne tourne.

### Un test échoue parfois sur la couleur de la page

- **Date et commit :** 2026-12-25, `0117325`
- **Symptôme :** échec de temps en temps, avec une image blanche.
- **Cause :** les premières images peuvent encore montrer la page blanche qui précède.
- **Correction :** le test attend la bonne couleur au lieu de se fier à la première image. Même principe à suivre pour tout nouveau test d'affichage.

### Brisane ne se compile pas pour Linux

- **Date et commit :** 2026-12-18, `4d6f71a`
- **Symptôme :** échec de la construction du programme sous Linux.
- **Cause :** les options par défaut d'eframe sont désactivées, et winit a besoin d'au moins un système de fenêtres.
- **Correction :** options `x11` et `wayland` d'eframe pour Linux, dans `Cargo.toml`.

### Le paquet `.msix` n'est pas signé

- **Date et commit :** 2026-12-18, `564760d`
- **Symptôme :** la signature échoue pendant la publication.
- **Cause :** la liste d'arguments avait été renommée `$signArgs`, mais l'appel utilisait encore `@args`, une variable réservée de PowerShell, donc vide.
- **Correction :** appel avec `@signArgs`, dans `.github/workflows/release.yml`.

## Problèmes non élucidés

### Le test d'isolation échoue très rarement

- **Date :** 2026-12-28
- **Symptôme :** `tests/isolation.rs` a échoué une fois avec « Le canal de communication a été fermé », pendant que d'autres tests tournaient : une page n'a pas démarré.
- **Ce qui a été essayé :** 20 autres passages réussis, et 16 sur 16 avec la version précédente. Aucun lien trouvé avec un changement du code.
- **Si cela revient :** noter la charge de la machine et relever la pile du processus de la page.
