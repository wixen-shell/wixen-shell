# Journal des modifications

Ce qui change d'une version de Wixen-Shell à la suivante. Les versions suivent le
[versionnage sémantique](https://semver.org/lang/fr/) : tant que la version commence par 0, une
version mineure (0.x) peut modifier la configuration ou `wxm` d'une façon qui demande votre
attention.

English: [CHANGELOG.md](CHANGELOG.md).

## [0.1.0] - Non publiée

La première version numérotée. Votre configuration peut demander des retouches : voir **Modifié**.

### Ajouté

- **Installateur** : Wixen-Shell-Setup installe Wixen-Shell pour tous les utilisateurs de
  l'ordinateur, peut le lancer au démarrage de Windows en administrateur, met à jour une version
  installée sur place et fournit un programme de désinstallation. Votre configuration est
  conservée.
- **Bienvenue** : une fenêtre au premier lancement présente Wixen-Shell, les raccourcis
  essentiels tels que votre configuration les définit, et l'emplacement de la configuration. Le
  menu de la zone de notification la réaffiche.
- **Nouveautés** : cette fenêtre, affichée au premier lancement d'une nouvelle version et depuis
  le menu de la zone de notification, qui indique aussi la version. Après une mise à jour, son
  bouton « Remplacer ma configuration » met en place la nouvelle configuration par défaut ; la
  vôtre est gardée à côté, en copie `.bak`.
- **Instantanés** : `Win+Maj+F1` à `F4` mémorisent l'espace de travail affiché sur chaque
  écran, `Win+F1` à `F4` les réaffichent tous. Un module de la barre montre un carré par
  instantané : un clic le rappelle, un clic droit l'oublie. Les instantanés survivent à un
  redémarrage.
- **Module de disposition** dans la barre : indique si l'espace affiché est en mosaïque ou en
  mode focus (le nombre de fenêtres qu'il garde réduites dans son info-bulle) ; un clic bascule
  le mode focus.

### Modifié

- **Configuration** : les espaces de travail et les écrans ne se désignent plus par numéro,
  dans les raccourcis comme dans les règles de fenêtres : utilisez `+1` / `-1`, `e+1` / `e-1`,
  `previous` ou `empty`.
- **Configuration** : une option ou un mot-clé que Wixen-Shell ne gère pas est désormais signalé
  comme une erreur au lieu d'être ignoré. `follow_mouse`, `warp_cursor`, `focus_on_activate`,
  `drag_threshold` et `scroll_event_delay` vont dans la section `wixen` ; les durées
  d'animation sont en millisecondes.
- **Configuration par défaut** : flottant / épinglé sur `Win+S` / `Win+Maj+S` ;
  `Win+Maj+PgPréc` / `Win+Maj+PgSuiv` envoient la fenêtre sur l'espace précédent / suivant ;
  `Win+Maj+molette` déplace les espaces affichés vers l'écran voisin.
- **`wxm`** : `wxm windows` remplace `wxm clients` ; les champs JSON sont en snake_case
  (`hwnd`, `index`, `work_area`...).
- **Fenêtres centrées** (règle de fenêtre `center`) : elles restent centrées. Déposées,
  envoyées sur un autre espace ou redimensionnées, elles reviennent au centre de leur écran.
- **Redémarrage et mode Windows classique** : tout l'état revient, fenêtres réduites comprises :
  en mosaïque ou flottantes, épinglées, la disposition de chaque espace, sa fenêtre en plein
  écran et le mode focus.

### Corrigé

- **Centre de notifications** : « Tout effacer » ne ferme plus la fenêtre située sous le bouton.
