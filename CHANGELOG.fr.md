# Journal des modifications

Ce qui change d'une version de Wixen-Shell à la suivante. Les versions suivent le
[versionnage sémantique](https://semver.org/lang/fr/) : tant que la version commence par 0, une
version mineure (0.x) peut modifier la configuration ou `wxm` d'une façon qui demande votre
attention.

English: [CHANGELOG.md](CHANGELOG.md).

## [0.1.0] - Non publiée

Première version.

### Ajouté

- **Pavage** : disposition dwindle, fenêtres flottantes et épinglées, plein écran et mode focus,
  règles de fenêtres, focus qui suit la souris, déplacement et redimensionnement à la souris ou
  au clavier.
- **Animations** à la fréquence de l'écran pour chaque changement de disposition, d'espace de
  travail ou de fenêtre, dessinées à partir d'images en direct des fenêtres.
- **Espaces de travail par écran**, restaurés après un redémarrage ; un écran branché ou
  débranché garde ses espaces. Les instantanés mémorisent puis réaffichent l'espace de chaque
  écran.
- **Barre supérieure** sur chaque écran : espaces de travail, titre de la fenêtre, horloge,
  utilisation du système, réseau, volume, média, notifications, icônes de la zone de
  notification et fenêtres réduites.
- **Lanceur** (`Win` seul) : applications, fenêtres ouvertes, commandes, actions système,
  calculatrice, recherches web et vos propres entrées, avec une recherche approximative classée
  par usage.
- **Dock** avec les applications mises en favori dans le lanceur et les miniatures en direct de
  leurs fenêtres.
- **Vue d'ensemble** (`Win+Espace`) : tous les espaces de travail d'un écran en miniatures en
  direct.
- **Intégration à Windows** : barre des tâches masquable, Snap désactivé et réglages de Windows
  incompatibles ajustés pendant que Wixen-Shell tourne, tout est rétabli à l'arrêt.
- **Mode Windows classique** (`Win+Échap`) : met Wixen-Shell en pause et revient au même état.
- **Anglais et français**, selon la langue de Windows.
- **`wxm`**, un client en ligne de commande pour piloter Wixen-Shell depuis des scripts.
