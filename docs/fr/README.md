<p align="center">
  <img src="../../assets/wixen-logo.png" alt="Logo de Wixen-Shell" width="160">
</p>

<h1 align="center">Wixen-Shell</h1>

<p align="center">
  Un shell de bureau et un gestionnaire de fenêtres en mosaïque dynamique pour Windows 11, écrit en Rust.
</p>

<p align="center">
  <a href="https://github.com/wixen-shell/wixen-shell/releases/latest"><img src="https://img.shields.io/github/v/release/wixen-shell/wixen-shell" alt="Dernière version"></a>
  <a href="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml"><img src="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="Licence : GPL-3.0-or-later"></a>
</p>

<p align="center"><a href="../../README.md">English</a> · <b>Français</b></p>

---

Wixen-Shell change votre façon de travailler avec les fenêtres sous Windows 11.

- **Un gestionnaire de fenêtres en mosaïque dynamique.** Les fenêtres se placent côte à côte à
  mesure qu'elles s'ouvrent et se ferment (disposition dwindle) : rien à déplacer, rien qui se
  chevauche, aucune fenêtre perdue. Chaque écran a ses propres espaces de travail, créés et
  supprimés selon vos besoins. Fenêtres flottantes, épinglées ou en plein écran, règles de
  fenêtres et contrôle au clavier ou à la souris sont là quand la disposition ne vous convient pas.
- **Un shell de bureau.** Une barre sur chaque écran, un lanceur sur la touche `Win`, un dock,
  une vue d'ensemble de vos espaces de travail, et des panneaux pour le réseau, le volume, la
  musique en cours et votre session.

Sa signature, c'est la fluidité : chaque changement de disposition, d'espace de travail ou de
fenêtre est animé à la fréquence de l'écran. Déplacer de vraies applications à chaque image
saccade sous Windows ; Wixen-Shell anime donc des images en direct des fenêtres (une surcouche GPU
de miniatures DWM) et ne déplace les vraies fenêtres qu'une fois par transition.

Tout se règle dans un simple fichier texte, appliqué dès que vous l'enregistrez. Quitter
Wixen-Shell remet en place chaque fenêtre et chaque réglage de Windows.

> Wixen-Shell est un projet indépendant, ni affilié à Microsoft ni approuvé par Microsoft.

## Sommaire

- [Fonctionnalités](#fonctionnalités)
- [Installation](#installation)
- [Prise en main](#prise-en-main)
- [Configuration](#configuration)
- [Raccourcis par défaut](#raccourcis-par-défaut)
- [Mises à jour](#mises-à-jour)
- [Ligne de commande : wxm](#ligne-de-commande--wxm)
- [Compiler depuis les sources](#compiler-depuis-les-sources)
- [Licence](#licence)

## Fonctionnalités

| | |
|---|---|
| **Mosaïque** | Disposition dwindle, fenêtres flottantes et épinglées, mode focus et plein écran, règles de fenêtres, focus qui suit la souris, déplacement et redimensionnement au clavier ou à la souris. |
| **Espaces de travail** | Par écran et dynamiques, animés, restaurés après un redémarrage ; un écran débranché puis rebranché retrouve ses espaces. Les instantanés mémorisent ce qu'affiche chaque écran et le ramènent d'une touche. |
| **Barre** | Espaces de travail, disposition, titre de la fenêtre, heure, date, CPU, RAM, disques, réseau (Ethernet, Wi-Fi, VPN), volume, média (pochette, titre, progression), notifications, icônes de la zone de notification, fenêtres réduites avec leurs pastilles, le fond d'écran, et votre compte avec verrouiller, veille, déconnexion, redémarrer et arrêter. La molette change une section en rangée de menus. |
| **Fonds d'écran** | Les images de Windows à la une comme vous le voulez : la suivante à la demande ou chaque jour, historique, favoris, images à ne plus afficher, la même sur l'écran de verrouillage. |
| **Lanceur** | `Win` seul : applications, fenêtres ouvertes, commandes de Wixen-Shell, actions système, calculatrice, recherches web et vos propres entrées, avec une recherche approximative classée par usage. |
| **Dock** | Les applications que vous mettez en favori, en bas de l'écran ; les applications ouvertes, des miniatures en direct de leurs fenêtres, `Win+1..0` pour les ouvrir. |
| **Vue d'ensemble** | `Win+Espace` : tous les espaces de travail d'un écran en miniatures vivantes ; glissez une fenêtre vers un autre espace. |
| **Intégration à Windows** | La barre des tâches masquée, la couleur d'accent de Windows tirée du fond d'écran et sur les barres de titre, les pointeurs de souris Breeze de KDE ; Windows Snap et les réglages de Windows qui gêneraient les animations sont désactivés pendant qu'il tourne et remis à son arrêt, même après un plantage. Peut aussi gérer les fenêtres administrateur. |
| **Langues** | Anglais et français : la langue choisie dans l'installation, ou celle de Windows. |
| **Scripts** | `wxm` pilote Wixen-Shell depuis un terminal ou un script. |

## Installation

**Prérequis :** Windows 11, 64 bits.

1. Téléchargez `Wixen-Shell-Setup-<version>.exe` depuis la
   [dernière version](https://github.com/wixen-shell/wixen-shell/releases/latest).
2. Lancez-le. Le setup n'est pas signé : Windows SmartScreen peut d'abord vous avertir
   (**Informations complémentaires**, puis **Exécuter quand même**).
3. Laissez **Démarrer avec Windows, en administrateur** coché, sauf raison particulière (voir
   ci-dessous).

Le setup installe Wixen-Shell dans `Program Files\Wixen-Shell` pour tous les utilisateurs de
l'ordinateur, ajoute `wxm` au `PATH`, crée un raccourci dans le menu Démarrer et lance
Wixen-Shell. Une fenêtre de bienvenue montre les raccourcis essentiels et l'emplacement de votre
configuration.

**Pourquoi en administrateur ?** Windows interdit à un programme normal de déplacer, de placer en
mosaïque ou d'envoyer des touches aux fenêtres d'un programme lancé en administrateur. Démarré
avec Windows en administrateur (par la tâche planifiée `Wixen-Shell` : une invite UAC pendant
l'installation, aucune à l'ouverture de session), Wixen-Shell gère toutes les fenêtres. Ce qu'il
lance pour vous (lanceur, raccourcis, `exec`) garde des droits normaux. Le menu de l'icône, ou
`wixen-shell autostart on | admin | off | status`, permet de changer ce choix plus tard.

**Installation silencieuse :** `Wixen-Shell-Setup-<version>.exe /VERYSILENT`.

**Désinstallation :** Paramètres Windows > Applications > Applications installées > Wixen-Shell.
Votre configuration (`%APPDATA%\Wixen-Shell`) est conservée.

## Prise en main

| Touches | Action |
|---|---|
| `Win` | lanceur |
| `Win+W` / `Win+E` | terminal / Explorateur |
| `Win+flèches` | déplacer le focus |
| `Win+Maj+flèches` | déplacer la fenêtre |
| `Win+Q` | fermer la fenêtre |
| `Win+C` | fenêtre flottante / en mosaïque |
| `Win+molette`, `Win+PgPréc` / `Win+PgSuiv` | espace de travail précédent / suivant |
| `Win+Espace` | vue d'ensemble des espaces de travail |
| `Win+K` | chercher parmi tous les raccourcis |
| `Win+Échap` | Windows classique (Wixen-Shell en pause) et retour |

La liste complète est dans [Raccourcis par défaut](#raccourcis-par-défaut) ; `Win+K` affiche
toujours les raccourcis de votre propre configuration.

Le menu de l'**icône de la zone de notification** recharge ou ouvre la configuration, ouvre le
journal, met Wixen-Shell en pause (Windows classique), règle le démarrage avec Windows, affiche
les fenêtres À propos et Nouveautés, et quitte. Quitter (`Win+M`) remet chaque fenêtre là où
Windows l'aurait mise.

## Configuration

Votre configuration est `%APPDATA%\Wixen-Shell\wixen-shell.conf`, créée au premier démarrage à
partir de celle par défaut. Ouvrez-la depuis le menu de l'icône. Elle s'applique dès que vous
l'enregistrez ; une erreur s'affiche en haut de l'écran avec sa ligne, et le reste s'applique
quand même.

La configuration par défaut, [`config/wixen-shell.conf`](../../config/wixen-shell.conf), documente
chaque option en commentaire (en anglais) : c'est la référence. Une copie est installée à côté de
`wixen-shell.exe` sous le nom `wixen-shell.default.conf`.

### Syntaxe

```ini
# Un commentaire
$terminal = wt.exe                  # une variable, utilisée plus bas sous la forme $terminal

general {                           # une section
    gaps_in = 5
    gaps_out = 10
}
decoration:rounding = 8             # équivaut à une ligne dans une section

exec-once = $terminal               # lancé une fois, au démarrage de Wixen-Shell
exec = mon-script.cmd               # lancé à chaque démarrage et rechargement
source = ~/wixen/binds.conf         # inclut un autre fichier (relatif à celui-ci)
```

### Sections

| Section | Ce qu'elle règle |
|---|---|
| `general` | Espaces entre les fenêtres et avec les bords de l'écran, bordure des fenêtres. |
| `decoration` | Coins arrondis, assombrissement des fenêtres sans le focus. |
| `animations` | Animations actives ou non, courbes `bezier`, lignes `animation` (durée, courbe, style) pour les fenêtres, les bordures et les espaces de travail. |
| `dwindle` | Disposition en mosaïque : garder le sens de découpe, proportion de la découpe. |
| `wixen` | Wixen-Shell lui-même : langue, recherche de mises à jour, focus et souris, couleur d'accent, pointeurs de la souris, Windows Snap, icônes du bureau, fenêtres qui demandent l'attention. |
| `bar` | Hauteur, marges, police, formats de l'heure et de la date, et les modules à gauche, au centre et à droite. |
| `launcher` | Nombre de résultats, fond translucide, vos propres entrées. |
| `dock` | Taille des icônes. |
| `menubar` | Les menus de l'autre face de la barre (voir [Menus de la barre](#menus-de-la-barre)). |
| `wallpaper` | Fonds d'écran Windows à la une (voir [Fonds d'écran](#fonds-décran)). |

Les options de la section `wixen` que vous changerez le plus probablement :

| Option | Défaut | Effet |
|---|---|---|
| `language` | `auto` | `auto` (la langue de Windows), `en` ou `fr`. |
| `follow_mouse` | `true` | La fenêtre sous la souris prend le focus ; `false` : focus au clic. |
| `follow_mouse_delay` | `0` | Millisecondes avant que la fenêtre survolée prenne le focus (30-50 évite le scintillement). |
| `hide_desktop_icons` | `true` | Masque les icônes du bureau pendant que Wixen-Shell tourne. |
| `update_check` | `true` | Cherche une nouvelle version une fois par jour (voir [Mises à jour](#mises-à-jour)). |
| `auto_accent_color` | `true` | Couleur d'accent de Windows tirée du fond d'écran. |
| `accent_title_bars` | `true` | Couleur d'accent de Windows sur les barres de titre et les bordures des fenêtres. |
| `breeze_cursor` | `true` | Les pointeurs de souris Breeze de KDE à la place de ceux de Windows. |
| `breeze_accent_cursor` | `true` | Leur contour à la couleur d'accent de Windows. |
| `breeze_theme_cursor` | `auto` | `light` (clair), `dark` (sombre), ou `auto` (clair quand Windows est en mode clair). |
| `urgent_popup` | `bottom_right` | Coin où une fenêtre cachée qui demande l'attention montre sa miniature, ou `none`. |

### Modules de la barre

```ini
bar {
    modules_left = workspaces layout snapshots space media
    modules_center = title menus
    modules_right = minimized space cpu ram space tray network volume notifications wallpaper clock user
}
```

Modules disponibles : `workspaces`, `layout`, `snapshots`, `minimized`, `title`, `clock`, `date`,
`cpu`, `ram`, `disks`, `tray`, `network`, `volume`, `notifications`, `media`, `user`,
`wallpaper` (voir [Fonds d'écran](#fonds-décran)), `space` (un espace de plus ; répétez-le pour
en ajouter) et `menus` (voir [Menus de la barre](#menus-de-la-barre)). `tray`, `network`,
`volume`, `notifications`, `media`, `user` et `wallpaper` ne s'affichent que sur l'écran
principal. Les couleurs suivent Windows (couleur
d'accentuation, mode clair ou sombre).

### Menus de la barre

La molette vers le bas sur la barre (ailleurs que sur les pastilles des espaces, le volume et le
média) fait basculer la section qui contient le module `menus` (gauche, centre ou droite ; sa
place dans la section ne compte pas) sur une rangée de menus, les autres sections restant
affichées ; la molette vers le haut la ramène, de même que quitter la barre quelques secondes.
Un clic sur un titre ouvre son menu ; un menu ouvert, survoler un autre titre ouvre celui-ci.
Chaque entrée fait ce que fait un raccourci et affiche la touche liée à la même action, ainsi que
l'icône du programme que lance un `exec` ; `icon =` sous une entrée lui en donne une autre, un
glyphe [Segoe Fluent Icons](https://learn.microsoft.com/windows/apps/design/style/segoe-fluent-icons-font)
par son code ou l'icône d'un fichier :

```ini
menubar {
    menu = Window
    item = Float, togglefloating,
    icon = E7C4                           # un glyphe
    item = ---                            # un séparateur
    item = Close, killactive,
    icon = %SystemRoot%\System32\shell32.dll   # l'icône d'un fichier
}
```

Installé en français, Wixen-Shell écrit ses menus par défaut en français, et `language = fr` dans
la section `wixen` (de même `language = en` installé en anglais) ; **Remplacer ma configuration**
fait de même.

Sans aucun `menu` ni module `menus`, la molette sur la barre change d'espace de travail, comme
avant.

### Fonds d'écran

Wixen-Shell peut afficher les images de Windows à la une (celles que Windows montre avec
« Windows à la une ») comme vous le voulez : l'image suivante quand vous le demandez, des
favoris, des images à ne plus jamais revoir, et la même image sur l'écran de verrouillage.
Activé, il remplace Windows à la une de Windows ; sa dernière image reste à la sortie.

```ini
wallpaper {
    enabled = true
    source = spotlight      # ou favorites : les favoris seulement
    interval = daily        # daily / weekly (au changement de date / de semaine), ou 2h, 45m (0 : seulement à la demande)
    lock_screen = true      # la même image sur l'écran de verrouillage
    keep = 100              # images gardées dans l'historique (les favoris le sont toujours)
}
```

Le module de barre `wallpaper` l'affiche, à la couleur d'accent quand c'est un favori ; son
info-bulle dit ce que montre l'image. Clic : image suivante ; clic du milieu : ajouter aux
favoris ou en retirer ; clic droit : un menu (précédente, ne plus afficher, en savoir plus,
suspendre le changement, ouvrir le dossier). Le dispatcher `wallpaper` fait de même depuis un
raccourci, un menu ou `wxm`. Dans le lanceur, `*` liste les favoris en miniatures, les plus
récents d'abord (tapez pour chercher leur titre ou leur lieu) ; Entrée affiche celui choisi. Les images s'enchaînent en fondu, et la suivante est téléchargée d'avance : elle s'affiche
aussitôt. Les images sont
gardées dans `%APPDATA%\Wixen-Shell\wallpapers`, les favoris dans son dossier `favorites`.

### Raccourcis

```ini
bind  = MODS, TOUCHE, DISPATCHER, ARGS   # une touche
binde = MODS, TOUCHE, DISPATCHER, ARGS   # se répète tant qu'elle est maintenue
bindr = , SUPER_L, launcher,             # la touche Win relâchée seule
bindm = MODS, mouse:left, movewindow     # glisser avec un bouton de la souris (movewindow, resizewindow, moveworkspace)
bindc = MODS, mouse:right, minimize      # cliquer avec un bouton de la souris
```

Modificateurs : `SUPER` (Win), `SHIFT`, `CTRL`, `ALT`, combinés avec des espaces (`SUPER SHIFT`).
Touches : lettres, chiffres, `left`, `pageup`, `F1`, `SPACE`, `Escape`..., et `mouse_up` /
`mouse_down` pour la molette.

Dispatchers (aussi utilisables avec `wxm dispatch`) :

| Dispatcher | Effet |
|---|---|
| `exec CMD` | Lance une commande. |
| `launcher [TEXTE]` | Ouvre le lanceur, avec du texte déjà saisi (`#` raccourcis, `@` fenêtres ouvertes, `=` calculatrice...). |
| `killactive`, `minimize` | Ferme / réduit la fenêtre active. |
| `movefocus l\|r\|u\|d`, `movewindow DIR`, `swapwindow DIR` | Focus, déplacement, échange dans une direction. |
| `resizeactive DX DY` | Redimensionne la fenêtre active. |
| `togglefloating`, `pin`, `togglepinned` | Flottante, épinglée (sur tous les espaces de son écran), réduire / ramener les fenêtres épinglées. |
| `focus`, `fullscreen`, `togglesplit` | Mode focus, plein écran, sens de découpe. |
| `cyclenext [prev]`, `cyclefloating [prev]` | Fenêtre suivante, faire tourner la pile des fenêtres flottantes. |
| `workspace +1\|-1\|e+1\|e-1` | Espace de travail suivant / précédent (`e` : seulement ceux qui existent). |
| `movetoworkspace +1\|-1`, `movetoworkspacesilent ...` | Envoie la fenêtre vers un autre espace (et la suit, ou non). |
| `rotateworkspaces +1\|-1`, `focusmonitor DIR` | Décale les espaces affichés d'un écran, donne le focus à un autre écran. |
| `savesnapshot N`, `snapshot N`, `deletesnapshot N` | Mémorise, réaffiche, oublie ce qu'affiche chaque écran. |
| `overview`, `appview`, `dock N`, `focusurgent` | Vue d'ensemble, fenêtres de l'application active, N-ième application du dock, fenêtre qui demande l'attention. |
| `toggletaskbar`, `toggleclassic`, `reload`, `exit` | Barre des tâches de Windows un instant, Windows classique, rechargement, quitter. |
| `wallpaper next\|prev\|favorite\|ban\|info\|pause\|folder` | Image suivante / précédente, la mettre en favori, ne plus l'afficher, en savoir plus, suspendre le changement, ouvrir le dossier (voir [Fonds d'écran](#fonds-décran)). |

### Règles de fenêtres

```ini
# windowrule = EFFET, CRITÈRE[, CRITÈRE...]   (tous les critères doivent correspondre ; valeurs en regex)
windowrule = float, class:^(CalculatorApp)$
windowrule = size 60% 70%, class:^(notepad)$
windowrule = center, class:^(notepad)$
windowrule = pin, class:^(Taskmgr)$
```

Critères : `class` (nom de l'exécutable sans `.exe`), `title`, `wclass` (classe de fenêtre
Win32), `floating`. Effets : `float`, `tile`, `size L H`, `move X Y`, `center`, `fullscreen`,
`focus`, `pin`, `notitle`. `wxm windows` affiche la classe et le titre de chaque fenêtre ouverte.

### Entrées du lanceur

```ini
launcher {
    entry = Mon projet, code C:\Users\moi\mon-projet
}
```

Préfixes dans le lanceur : `=` calculatrice, `>` commande (comme `Win+R`), `:` dispatcher de
Wixen-Shell, `!` actions système, `@` fenêtres ouvertes, `?` recherche web, `#` raccourcis, `*` fonds d'écran favoris. Mots-clés
web : `g`, `yt`, `w`, `gh`, `ddg`, `maps` suivis d'un espace. `Ctrl+Entrée` lance en
administrateur, `Maj+Entrée` sur un nouvel espace de travail, `Ctrl+D` met une application en
favori dans le dock.

### Fichiers

| Fichier | |
|---|---|
| `%APPDATA%\Wixen-Shell\wixen-shell.conf` | Votre configuration. |
| `%APPDATA%\Wixen-Shell\wixen-shell.log` | Le journal, recréé à chaque démarrage (menu de l'icône > Ouvrir le journal). |
| `Program Files\Wixen-Shell\wixen-shell.default.conf` | La configuration par défaut de la version installée. |

## Raccourcis par défaut

| Touches | Action |
|---|---|
| `Win+W` / `Win+E` | terminal / Explorateur |
| `Win` seul | lanceur |
| `Win+Tab` | lanceur sur les fenêtres ouvertes |
| `Win+K` | lanceur sur les raccourcis (tapez pour filtrer, Entrée en lance un) |
| `Win+Espace` | vue d'ensemble des espaces de travail |
| `Win+U` | aller à la fenêtre qui demande l'attention |
| `Win+A` | les fenêtres de l'application active (molette : application suivante / précédente) |
| `Win+Q` / `Alt+F4` | fermer la fenêtre (animé) |
| `Win+flèches` / `Win+Maj+flèches` / `Win+Ctrl+flèches` | focus / déplacer / redimensionner |
| `Win+C` / `Win+Maj+C` | flottante / épinglée (affichée sur tous les espaces de son écran) |
| `Win+X` | réduire les fenêtres épinglées de l'écran ; à nouveau : les ramener |
| `Win+J` / `Win+F` / `Win+Maj+F` | sens de découpe / mode focus / plein écran |
| `Win+1..0` | N-ième application du dock (maintenez `Win` pour voir les numéros) |
| `Win+molette`, `Win+PgPréc` / `Win+PgSuiv` | espace de travail précédent / suivant de l'écran |
| `Win+Maj+PgPréc` / `Win+Maj+PgSuiv` | envoyer la fenêtre vers l'espace précédent / suivant |
| `Win+Maj+molette` | les espaces affichés passent à l'écran de droite / de gauche |
| `Win+Maj+F1..F4` / `Win+F1..F4` | mémoriser / réafficher ce qu'affiche chaque écran (instantané) |
| `Win+glisser gauche` / `Win+glisser droit` | déplacer / redimensionner |
| `Win+Maj+glisser gauche` | emmener l'espace affiché sur un autre écran (les deux s'échangent) |
| `Win+clic gauche` / `Win+Maj+clic gauche` | faire tourner la pile des fenêtres flottantes comme un jeu de cartes |
| `Win+clic droit` | réduire la fenêtre sous le curseur |
| `Win+B` | afficher un instant la barre des tâches de Windows |
| `Win+Échap` | Windows classique (Wixen-Shell en pause) et retour |
| `Win+Maj+R` | recharger la configuration |
| `Win+M` | quitter Wixen-Shell (chaque fenêtre est remise en place) |

## Mises à jour

Une fois par jour (une minute après son démarrage, puis toutes les 24 heures), Wixen-Shell cherche
une version plus récente sur GitHub. S'il en trouve une, une fenêtre montre ses changements dans
votre langue : **Installer** télécharge le setup et le lance en silence, puis Wixen-Shell redémarre
sur la nouvelle version. **Plus tard** la propose à nouveau à la vérification suivante. Il ne lit
sur GitHub que la dernière version et son journal des modifications ; sans réseau, rien ne
s'affiche.

Après une mise à jour, la fenêtre **Nouveautés** montre ce qui a changé (le menu de l'icône
l'affiche à nouveau). Quand une version modifie la configuration, son bouton **Remplacer ma
configuration** met en place la nouvelle configuration par défaut et garde la vôtre à côté, en
copie.

Vous pouvez aussi mettre à jour à la main : téléchargez le dernier setup et lancez-le par-dessus
la version installée. Pour désactiver la recherche :

```ini
wixen {
    update_check = false
}
```

Chaque changement est noté dans le [journal des modifications](CHANGELOG.md)
([in English](../../CHANGELOG.md)). Tant que la version commence par `0.`, une version mineure
(`0.x`) peut modifier la configuration ou `wxm` d'une façon qui demande votre attention : son
journal dit quoi faire.

## Ligne de commande : wxm

`wxm` dialogue avec le Wixen-Shell en cours d'exécution ; il est dans le `PATH` après
l'installation.

```powershell
wxm dispatch workspace +1     # n'importe quel dispatcher de la configuration
wxm dispatch exec wt.exe
wxm dispatch launcher =       # le lanceur avec du texte déjà saisi
wxm reload                    # recharger la configuration
wxm windows                   # fenêtres gérées (classe, titre...)
wxm activewindow
wxm workspaces
wxm activeworkspace           # l'espace de l'écran actif
wxm monitors
wxm -j windows                # sortie JSON, pour les scripts
wxm version
```

## Compiler depuis les sources

**Prérequis :** [Rust](https://rustup.rs) 1.88 ou plus récent avec la chaîne MSVC, et le SDK
Windows (installé avec les outils de compilation C++ de Visual Studio ; il fournit `rc.exe`, qui
intègre l'icône).

```powershell
cargo build --release
cargo test --workspace
```

`install.ps1` compile et installe votre copie de travail, pour développer ou utiliser une version
non publiée. Lancez-le depuis un PowerShell normal (pas administrateur), et à nouveau après chaque
`git pull` :

```powershell
.\install.ps1                 # compile, installe dans Program Files, démarre avec Windows en administrateur, lance
.\install.ps1 -NoAdmin        # pareil avec des droits normaux, dans %LOCALAPPDATA%\Programs (pas d'invite UAC)
.\install.ps1 -NoAutostart    # sans démarrage avec Windows (droits normaux)
.\install.ps1 -Uninstall      # désinstalle (votre configuration est conservée)
```

Une installation faite ainsi se met à jour avec `install.ps1`, pas par la recherche de mises à
jour : mettez-y `update_check = false`, sinon le setup proposé installerait une version publiée
par-dessus votre compilation (ou à côté, avec `-NoAdmin`).

Le mode test lance une instance séparée sur des fenêtres de synthèse, sans toucher aux vôtres :

```powershell
.\target\release\wixen-shell.exe --test 3 --no-keys
.\target\release\wixen-shell.exe --test 2 --script "workspace +1; sleep 500; snap out.bmp; quit"
```

Le code est réparti en trois crates :

- `crates/wixen-core` : la partie indépendante de la plateforme (espaces de travail, disposition
  dwindle, dispatchers, lecture de la configuration), couverte par des tests unitaires.
- `crates/wixen-shell` : l'application. `app/` est le gestionnaire de fenêtres lui-même, `ui/` ce
  qu'il dessine (barre, panneaux, lanceur, vue d'ensemble, dock), `sys/` le côté Windows
  (fenêtres, écrans, hooks, barre des tâches, réglages), `compositor/` la surcouche d'animation.
- `crates/wxm` : le client en ligne de commande.

`.\installer\build.ps1` construit le setup avec [Inno Setup 6](https://jrsoftware.org/isinfo.php)
(`winget install JRSoftware.InnoSetup`). Les versions se publient en poussant un tag `vX.Y.Z` :
voir [RELEASING.md](../../RELEASING.md) (en anglais).

## Licence

Wixen-Shell est un logiciel libre : vous pouvez le redistribuer et/ou le modifier selon les termes
de la [Licence publique générale GNU](../../LICENSE) publiée par la Free Software Foundation, en
version 3 ou (à votre choix) toute version ultérieure.

Le nom « Wixen-Shell » et le logo Wixen (`assets/wixen-logo.png`, `assets/wixen.ico`) ne sont pas
couverts par cette licence : ils ne peuvent pas servir à nommer ou promouvoir un autre produit, y
compris une version modifiée de celui-ci, sans autorisation.
