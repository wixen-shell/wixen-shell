# Configurer Wixen-Shell

<p><a href="../configuration.md">English</a> · <b>Français</b></p>

Tout Wixen-Shell se règle dans un seul fichier, `%APPDATA%\Wixen-Shell\wixen-shell.conf`. Il est
créé au premier démarrage à partir de la configuration par défaut, et l'icône de la zone de
notification l'ouvre pour vous. Enregistrez-le et le changement s'applique aussitôt ; une ligne
qui contient une erreur s'affiche en haut de l'écran, et le reste s'applique quand même.
Le fichier doit être en UTF-8 : s'il ne peut pas être lu, la configuration en cours est gardée.

Ce guide fait le tour de ce que vous pouvez changer. Pour la liste exhaustive, la
[configuration par défaut](../../config/wixen-shell.conf) commente chaque option (en anglais) :
c'est la référence. Une copie se trouve à côté de `wixen-shell.exe` sous le nom
`wixen-shell.default.conf`.

## Sommaire

- [Syntaxe](#syntaxe)
- [Sections](#sections)
- [Modes](#modes)
- [Fond des panneaux](#fond-des-panneaux)
- [La barre](#la-barre)
- [Menus de la barre](#menus-de-la-barre)
- [Fonds d'écran](#fonds-décran)
- [Raccourcis](#raccourcis)
- [Règles de fenêtres](#règles-de-fenêtres)
- [Le lanceur](#le-lanceur)
- [Partage d'écran](#partage-décran)
- [Raccourcis par défaut](#raccourcis-par-défaut)
- [Ligne de commande : wxm](#ligne-de-commande--wxm)
- [Installation et mises à jour](#installation-et-mises-à-jour)
- [Fichiers](#fichiers)

## Syntaxe

```ini
# Un commentaire
$terminal = wt.exe                  # une variable, utilisée plus bas sous la forme $terminal

general {                           # une section
    gaps = 10
}
decoration:rounding = 8             # équivaut à une ligne dans une section

exec-once = $terminal               # lancé une fois, au démarrage de Wixen-Shell
exec = mon-script.cmd               # lancé à chaque démarrage et rechargement
source = ~/wixen/binds.conf         # inclut un autre fichier (relatif à celui-ci)
```

## Sections

| Section | Ce qu'elle règle |
|---|---|
| `general` | `gaps` (10 par défaut) : espace avec les bords de l'écran et entre les fenêtres (la moitié de chaque côté d'une fenêtre) ; `layout` (`dwindle`, par défaut, `master`, `scrolling`, `focus` ou `floating`) : le [mode](#modes) d'un nouvel espace de travail ; `panels_detached` (true par défaut) : la barre et le dock flottent à distance des bords de l'écran, coins arrondis (la barre à la moitié de `gaps` du haut et à `gaps` des côtés, le dock à la moitié de `gaps` du bas, ou à `gaps` de son côté), false : collés aux bords, coins carrés ; `panels_blur` (true par défaut), `panels_blur_size` (0 à 100, 16 par défaut), `panels_opacity` (0 à 1, 0.85 par défaut) et `panels_light_factor` (0 à 1, 0.8 par défaut) : le [fond des panneaux](#fond-des-panneaux) ; `active_border` (3 par défaut) : comment se distingue la fenêtre active, toutes les fenêtres gardant la bordure 1 px de Windows dans la couleur inactive : 0 rien d'autre, 1 cette bordure dans la couleur d'accent, au-dessus de 1 cette bordure aussi et une bordure de cette épaisseur dessinée autour d'elle par Wixen-Shell dans la couleur d'accent, avec ses coins arrondis (les deux apparaissent en fondu rapide sur la fenêtre suivante) ; `active_border_accent` (`dark`, `normal` : par défaut, `light`) sa nuance de la couleur d'accent ; `active_border_glow` (0 à 60, 0 par défaut : aucun) la largeur d'un halo autour de la fenêtre active, dans la même couleur, quelle que soit la valeur de `active_border`. |
| `decoration` | Coins arrondis ; `dim_inactive` (false par défaut) : les fenêtres sans le focus sont assombries, de `dim_strength` (0 à 1, 0.5 par défaut) ; `dim_behind_floating` (true par défaut) : tant qu'une fenêtre flottante a le focus, son écran est assombri derrière elle, fenêtres tuilées et fond d'écran, de `dim_floating_strength` (0 à 1, 0.25 par défaut), s'il montre des fenêtres tuilées ; pas si toutes les fenêtres flottantes qu'il montre sont plus petites que `dim_floating_min_size` (0 à 100, 25 par défaut, en pourcentage de l'écran ; 0 : quelle que soit leur taille), comme un appel Teams réduit ; `dim_blur` (true par défaut) : derrière cette fenêtre, il est aussi flouté, de `dim_blur_size` (0 à 100, 3 par défaut, en pixels à 100 %), quelle que soit la valeur de `dim_floating_strength` (même 0). La vue des fenêtres d'une application (`appview`) assombrit et floute l'écran de la même façon, quelle que soit la valeur de `dim_behind_floating`. |
| `animations` | Animations actives ou non ; `resized` : ce qu'affiche une fenêtre qui change de taille grossit et rétrécit avec elle (`zoom`, par défaut), ou garde sa taille réelle pendant que la fenêtre s'ouvre ou se referme autour (`true_size`) ; `resized_hold` (0 à 1000 ms, 75 par défaut) : combien de temps elle montre d'abord son image d'avant, à sa taille réelle, pendant que son application la redessine (trop court, une partie est vide en chemin ; 0 : pas du tout) ; courbes `bezier`, lignes `animation` (durée, courbe, style) pour les fenêtres et les espaces de travail. Avec `popin N%`, une fenêtre s'ouvre à partir de N % de sa taille et se ferme en y revenant ; réduite, ou restaurée depuis Wixen-Shell, elle est aussi tirée vers son icône dans la barre (module `minimized`), d'autant plus que N est petit. `windowsMinimize` règle ces deux animations à part de l'ouverture et de la fermeture (sans elle : 250 ms, lente au début et à la fin, `popin 30%`). |
| `dwindle` | Le [mode](#modes) `dwindle` : garder le sens de découpe, proportion de la découpe. |
| `wixen` | Wixen-Shell lui-même : langue, mises à jour, focus et souris, couleurs, pointeurs de la souris, icônes du bureau. |
| `bar` | Hauteur, police, formats de l'heure et de la date, et les modules affichés ; son [fond](#fond-des-panneaux) ; `joined_panels` (true par défaut) : les [panneaux que ses icônes ouvrent](#panneaux) et ses [menus](#menus-de-la-barre) sortent d'elle. |
| `launcher` | Nombre de résultats (`max_results`) ; les dossiers dont il trouve les [fichiers](#le-lanceur) (`files`) ; son [fond](#fond-des-panneaux) ; `joined_dock` (true par défaut) : il [sort du dock](#le-lanceur), d'un seul tenant avec lui ; vos propres entrées (`entry`). |
| `dock` | Taille des icônes ; `position` (`bottom`, par défaut, `left` ou `right`) : le bord de l'écran où il se trouve ; sur un côté, c'est une colonne, alignée sur les côtés de la barre et sur le haut et le bas des fenêtres, qui apparaît et disparaît en fondu ; `extend` (false par défaut) : sur toute la longueur de ce bord, moins `gaps` à ses extrémités en mode détaché (toujours avec `panels_detached = false`), les applications (épinglées, puis les autres) à gauche et les boutons à droite (en haut et en bas sur un côté) ; `always_visible` (`off` : par défaut, affiché quand aucune fenêtre ne couvre sa place ou avec la souris sur son bord d'écran, où elle doit rester un instant si un autre moniteur le prolonge ; `primary` : toujours sur le moniteur principal ; `active` : toujours sur le moniteur qui a le focus, il le suit de l'un à l'autre un instant plus tard (150 ms), et sa place avec lui ; `all` : toujours sur chaque moniteur), sa place étant alors gardée libre de fenêtres, hors de vue sous une fenêtre plein écran ; `per_monitor` (false par défaut) : un dock n'affiche que les applications non épinglées qui ont une fenêtre sur son moniteur (ignoré avec `always_visible = primary`) ; `pinned_windows` (false par défaut) : les fenêtres épinglées sur tous les espaces (`pin`) comptent dans le dock (marques, applications non épinglées, fenêtres affichées au-dessus d'une icône) ; son [fond](#fond-des-panneaux) ; `button = Libellé, icône, dispatcher[, arguments]` (une ligne par bouton, dans l'ordre) : un bouton au bout du dock, derrière un séparateur, qui lance un dispatcher des raccourcis sur le moniteur du dock, son icône un code Segoe Fluent Icons (`E71D`) ou un fichier, son libellé affiché au survol (la configuration par défaut a la vue des espaces et le lanceur). Au-delà du bord de l'écran, les applications non épinglées défilent à la molette. |
| `overview` | La vue des espaces : son [fond](#fond-des-panneaux). |
| `menubar` | Les menus de la barre. |
| `wallpaper` | Fonds d'écran Windows à la une ou GitHub. |

Les options de la section `wixen` que vous changerez le plus probablement :

| Option | Défaut | Effet |
|---|---|---|
| `language` | `auto` | `auto` (la langue de Windows), `en` ou `fr`. |
| `follow_mouse` | `true` | La fenêtre sous la souris prend le focus ; `false` : focus au clic. |
| `follow_mouse_delay` | `0` | Millisecondes avant que la fenêtre survolée prenne le focus (30-50 évite le scintillement). |
| `hide_desktop_icons` | `true` | Masque les icônes du bureau pendant que Wixen-Shell tourne. |
| `update_check` | `true` | Cherche une nouvelle version une fois par jour. |
| `share` | `true` | [Partage d'écran](#partage-décran) : être repéré par les autres Wixen-Shell du réseau. |
| `auto_accent_color` | `true` | Couleur d'accent de Windows tirée du fond d'écran. |
| `accent_title_bars` | `true` | La couleur d'accent sur les barres de titre. |
| `breeze_cursor` | `true` | Les pointeurs de souris Breeze de KDE à la place de ceux de Windows. |
| `breeze_accent_cursor` | `true` | Leur contour à la couleur d'accent. |
| `breeze_theme_cursor` | `auto` | `light` (clair), `dark` (sombre), ou `auto` (suit le mode clair ou sombre de Windows). |
| `pointer_blur` | `true` | Un flou de mouvement pour le pointeur : des copies de lui qui s'estompent le long de son trajet quand il va vite, et quand Wixen-Shell le déplace (`warp_cursor`) (d'après le mod Windhawk [Pointer Afterimage Motion Blur](https://github.com/sidlikesgrapess/CursorMotionBlur), Unlicense). En pause quand une application plein écran est au premier plan. |
| `pointer_blur_sensitivity` | `medium` | À partir de quelle vitesse le flou apparaît : `low` (mouvements rapides seulement), `medium` ou `high` (mouvements plus lents aussi). |
| `urgent_popup` | `bottom_right` | Où une fenêtre cachée qui demande l'attention montre sa miniature (un clic y mène), ou `none` : une fenêtre qui clignote, ou qu'une application active sur un espace qui n'est pas affiché (la fenêtre du navigateur où s'ouvre un lien). |
| `overflow` | `float` | Où va une fenêtre ouverte (ou restaurée) sur un espace qui n'a plus de place, chaque fenêtre gardant sa taille minimale : `float`, elle flotte au milieu de l'écran tant qu'il n'y a pas de place, puis se tuile d'elle-même (`togglefloating` ou `pin` la garde flottante pour de bon) ; `workspace`, sur un nouvel espace juste après celui-ci. Une fenêtre que vous y déplacez ou tuilez vous-même flotte toujours en attendant de la place. Avant cela, une fenêtre qui ne tient pas là où elle devait aller est tuilée là où il y a de la place. Un bandeau signale chaque cas. |
| `minimized_previews` | `top` | Où un espace vide montre les images de ses fenêtres réduites : `top`, `center` ou `bottom`. |

## Modes

Chaque espace de travail range ses fenêtres à sa façon :

- **`dwindle`** : chaque nouvelle fenêtre coupe en deux la place d'une autre.
- **`master`** : une grande fenêtre, et les autres empilées à côté, ou en dessous sur un écran vertical, à
  hauteurs égales. Une nouvelle fenêtre va dans la pile. `Win+Maj+flèche` vers la grande échange avec
  elle, et `Win+Ctrl+flèches` ou la souris changent sa taille, 55 % de l'écran au départ. Quand elle se
  ferme, la première de la pile prend sa place.
- **`scrolling`** (ruban) : une colonne par fenêtre, côte à côte, dont l'écran montre deux ; une fenêtre
  seule le prend en entier. Une nouvelle s'ouvre juste après la fenêtre active, et les autres gardent
  leur largeur. Les colonnes hors de l'écran sont cachées, jamais sur l'écran voisin : `Win+flèches` les
  font défiler, puis passent à l'écran voisin après la dernière ; `Win+Alt+molette` fait défiler d'une
  colonne et reste sur l'écran sous la souris. `Win+Maj+flèches` déplacent la colonne,
  `Win+Ctrl+flèches` ou la souris déplacent la limite entre les deux affichées. Sur un écran vertical, ce
  sont des lignes, l'une au-dessus de l'autre. Quand leurs tailles minimales ne laissent pas la place
  pour deux, une seule est affichée. La vue des espaces montre les colonnes qui sont à l'écran ; le
  module `title` de la barre liste toutes les fenêtres.
- **`focus`** : une seule fenêtre, les autres réduites ; une fenêtre restaurée ou ouverte prend la place.
- **`floating`** (flottant) : aucune fenêtre n'est en mosaïque. Chacune flotte au milieu de la place
  qu'elle avait, ou là où son application l'ouvre ; `Win+F` en agrandit une à tout l'espace, puis la
  remet comme avant. Quand l'espace quitte ce mode, elles reprennent leur place dans la mosaïque, sauf
  celles qui flottaient déjà ; quand il y revient, chacune retourne là où vous l'aviez laissée. `Win+C`
  n'y fait rien.

Un nouvel espace prend celui de `general:layout`. `Win+T` passe ensuite au suivant, et un clic sur le
module `layout` de la barre les liste. `Win+F` passe en `focus`, puis revient au mode d'avant. Un espace
garde son mode après un redémarrage, même quand `general:layout` change.

## Fond des panneaux

Ce qui est derrière un panneau se voit au travers de sa couleur, flouté ou non. Ces options le
règlent pour tout ce que Wixen-Shell dessine : la barre, le dock, le lanceur, la vue des espaces, et
ce qui n'a pas de réglage propre (les étiquettes, les miniatures du dock, les fenêtres de bienvenue et
de disposition). Les panneaux de la barre prennent celui de la barre, ou celui-ci avec
`bar:joined_panels = false`.

| Dans `general` | Défaut | Effet |
|---|---|---|
| `panels_blur` | `true` | Floute ce qui est derrière. `false` : on le voit net (une opacité plus haute garde alors le texte lisible). |
| `panels_blur_size` | `16` | La force du flou, de 0 (aucun) à 100, en pixels à 100 %. |
| `panels_opacity` | `0.85` | L'opacité de la couleur du panneau : de 0 (aucune) à 1 (opaque, rien ne se voit au travers). |
| `panels_light_factor` | `0.8` | En mode clair de Windows, ce par quoi toute opacité autre que 1 est multipliée, celles des sections ci-dessous aussi (0 à 1 ; 1 : comme en mode sombre). Une couleur claire cache davantage ce qui est derrière elle qu'une couleur sombre. |

Les sections `bar`, `dock`, `launcher` et `overview` acceptent `blur`, `blur_size` et `opacity`,
chacun à la place du réglage général (la configuration par défaut donne au dock `blur_size = 8` et
`opacity = 0.6`) :

```ini
general {
    panels_blur_size = 20
}
bar {
    opacity = 1
}
overview {
    blur_size = 60
    opacity = 0.3
}
```

## La barre

La barre a trois sections, à gauche, au centre et à droite, et vous choisissez ce qui va dans
chacune :

```ini
bar {
    modules_left = workspaces layout snapshots space media
    modules_center = title date menus
    modules_right = minimized space cpu ram space tray network volume power notifications wallpaper clock user
}
```

Les modules : `workspaces`, `layout`, `snapshots`, `minimized`, `title`, `clock`, `date`, `cpu`,
`ram`, `disks`, `tray`, `network`, `volume`, `power`, `notifications`, `media`, `user`, `wallpaper`,
`share` (avec qui vous partagez votre écran, voir [Partage d'écran](#partage-décran)), `menus`, `dashboard`
(voir [Tableau de bord](#tableau-de-bord)), et `space` pour ajouter un espace (répétez-le pour l'élargir). Les couleurs suivent
Windows : couleur d'accent, qui arrive en fondu quand elle change (d'un coup avec `animate = false`), mode
clair ou sombre.

Un bloc `primary` donne ses propres listes à la barre de l'écran principal, un bloc `secondary` à
celles des autres écrans ; une liste qu'ils ne donnent pas est celle de `bar` :

```ini
bar {
    modules_right = minimized space cpu ram space tray network volume power notifications clock user
    secondary {
        modules_right = minimized space cpu ram space clock
    }
}
```

Quand la barre de l'écran principal et celles des autres écrans ont toutes `media`, il ne
s'affiche que sur la barre de l'écran actif, et passe de barre en barre avec lui.

### Panneaux

Un clic droit sur `volume`, `network` ou `power`, ou un clic gauche sur `user`, `title` ou `layout`, ouvre un
panneau, de même que la souris posée sur `media`. L'autre bouton ne fait que fermer le panneau ouvert. Un panneau
sort de la barre, qui semble s'étirer vers le bas à cet endroit : un seul fond est derrière les deux,
avec une seule bordure autour. Avec `joined_panels = false`, les panneaux sont des fenêtres à part, un
peu sous la barre, qui apparaissent en fondu :

```ini
bar {
    joined_panels = false
}
```

Quand l'un est ouvert, un autre panneau ou menu qui prend sa place y glisse : le fond se déplace et
change de taille, et le texte passe en fondu. `animate = false` affiche, change et ferme un panneau
joint d'un coup.

Les [menus de la barre](#menus-de-la-barre) et celui du module `wallpaper` sortent d'elle aussi ; avec
`joined_panels = false`, c'est Windows qui les dessine. Les menus des icônes de notification
appartiennent à leurs applications : ils restent détachés de la barre.

### Fenêtres de l'écran

Un clic gauche sur `title` liste les fenêtres de tous les espaces de cet écran, fenêtres réduites
comprises. Sans fenêtre active sur cet écran, le module affiche combien sont ouvertes, pour pouvoir
cliquer quand même. Un clic sur une fenêtre y mène, sur son espace, et la restaure si elle est réduite ;
un clic sur le nom d'un espace affiche cet espace. Quand la souris est sur une fenêtre, deux boutons la
réduisent (ou la restaurent) et la ferment ; un clic du milieu la ferme aussi. La liste reste ouverte
pendant ce temps, pour en traiter plusieurs.

Un clic droit sur une fenêtre montre ce qu'on peut en faire d'autre : l'envoyer vers un autre espace, ou
vers un nouveau, sans quitter celui qui est affiché ; la rendre flottante, ou la remettre en tuile ;
l'épingler sur tous les espaces ; la fermer.

Au clavier : les flèches vont de fenêtre en fenêtre, une lettre à la prochaine application qui commence
par elle, `Entrée` mène à la fenêtre, `Suppr` la ferme, `→` montre ce qu'on peut en faire d'autre,
`Échap` revient en arrière, puis ferme.

### Tableau de bord

Placez le module `dashboard` dans une section de la barre : il n'y affiche rien, mais un clic gauche sur
cette section, de son premier module au dernier, en fait sortir un panneau. Un autre clic gauche,
`Échap` ou un clic ailleurs le ferme. Les modules de la section qui ont un clic ou un panneau à eux les
gardent (le média et le volume par exemple) : l'heure, la date, le processeur, la mémoire, les disques
et les espaces ouvrent le tableau de bord.

```ini
bar {
    modules_center = clock date dashboard
}
```

Il a quatre onglets, et s'ouvre sur le dernier affiché :

- **Calendrier** : l'heure, la date, le numéro de la semaine et du jour, puis un mois. Les flèches, la
  molette ou `↑` `↓` mènent à un autre mois, un clic sur son nom ou `Origine` ramène à celui-ci. Les
  jours et les semaines suivent les paramètres régionaux de Windows. En dessous, depuis combien de
  temps votre session est ouverte.
- **Performances** : le processeur, la mémoire, la carte graphique et le disque, sur des jauges et
  pendant la dernière minute ; l'activité de chaque cœur ; la mémoire disponible, les processus et
  d'autres valeurs. La fréquence du processeur, la mémoire de la carte graphique et le débit des disques
  sont sous les jauges.
- **Applications** : les six qui utilisent le plus le processeur, ou la mémoire : cliquez sur le nom de
  la colonne. Tous les processus d'une application comptent ensemble. Wixen-Shell n'y figure pas : il y
  serait surtout parce qu'il dessine le tableau de bord. Un clic sur l'une d'elles, si elle a une
  fenêtre, la met au premier plan.
- **Réseau et disques** : ce qui est reçu et envoyé, en ce moment et depuis l'ouverture de l'onglet,
  l'espace libre de chaque disque, et ce qui est lu et écrit.

Un onglet ne lit ce qu'il affiche que quand il est ouvert : sauf pour le processeur et la mémoire, ses
courbes commencent à ce moment-là.

`←` et `→` passent d'un onglet à l'autre.

### Batterie et luminosité

Le module `power` est fait pour les portables : une batterie qui se remplit, avec un éclair quand
l'ordinateur est branché. Il prend la couleur d'alerte sous 20 %, ou quand la batterie se vide alors
que l'ordinateur est branché. Son infobulle donne la charge et le temps restant. La molette au-dessus
change la luminosité de l'écran intégré de 5 %, et un clic droit ouvre un panneau :

- la batterie, et la puissance qu'elle gagne ou perd vraiment, mesurée sur sa charge : elle
  s'affiche au bout de quelques minutes ;
- la luminosité de l'écran intégré (pas celle des écrans externes) ;
- le mode de performance de Windows, qui a un choix sur secteur et un autre sur batterie : le
  panneau affiche et change celui en cours ;
- garder l'écran allumé : ni l'écran ni l'ordinateur ne se mettent en veille d'eux-mêmes, jusqu'à ce
  que vous le désactiviez ou quittiez Wixen-Shell. La batterie prend la couleur d'accent pendant ce
  temps ;
- l'état de la batterie : ce qu'elle contient par rapport à neuve, et ses cycles de charge.

Sur un ordinateur sans batterie, le module ne s'affiche pas.

## Menus de la barre

Placez le module `menus` dans une section de la barre : un clic droit sur cette section la transforme en
barre de menus, un autre la ramène (elle revient aussi d'elle-même quelques secondes après que la
souris a quitté la barre). Les modules de la section qui ont un clic droit ou un panneau à eux (volume,
réseau, power, user, title, notifications, média, wallpaper, snapshots, icônes de la zone de notification) ne
la transforment pas. Chaque entrée lance un
dispatcher, comme un raccourci, et affiche la touche liée à la même action.

```ini
menubar {
    menu = Window
    item = Float, togglefloating,
    icon = E7C4                                # un glyphe Segoe Fluent Icons, par son code
    item = ---                                 # un séparateur
    item = Close, killactive,
    icon = %SystemRoot%\System32\shell32.dll   # ou l'icône d'un fichier
}
```

Une entrée qui lance un programme affiche l'icône de ce programme ; `icon =` lui en donne une
autre. Les codes des glyphes sont listés dans la documentation
[Segoe Fluent Icons](https://learn.microsoft.com/windows/apps/design/style/segoe-fluent-icons-font)
de Microsoft.

Un menu peut aussi afficher un dossier : `folder =` ajoute ses fichiers, qui s'ouvrent comme
depuis l'Explorateur, et ses sous-dossiers en sous-menus, lus à chaque ouverture du menu (les
fichiers cachés sont ignorés). Un script PowerShell (`.ps1`) s'exécute dans une fenêtre
PowerShell, qui reste ouverte après lui. Le titre du menu est libre, et entrées et dossiers
peuvent partager un menu :

```ini
menubar {
    menu = Mes scripts
    folder = %USERPROFILE%\Scripts
    extensions = yes                           # affiche les extensions (par défaut : no)
    sort = date                                # name (par défaut), date (récents d'abord) ou type
    exclude = *.ps1, Archives                  # noms masqués (* et ?), sous-dossiers compris
}
```

Les sous-dossiers viennent en tête quel que soit le tri. `exclude` compare les noms complets,
sans tenir compte de la casse, des fichiers comme des sous-dossiers, dans les sous-dossiers
aussi ; plusieurs lignes `exclude` s'additionnent.

Un bloc `submenu { }` dans un menu est un sous-menu, son `title` en premier, puis son `icon` s'il
en a une ; il contient ce que contient un menu, d'autres sous-menus compris :

```ini
menubar {
    menu = Outils
    item = Terminal, exec, wt
    submenu {
        title = Réseau
        icon = E968                            # l'icône du sous-menu (par défaut : ☰, E700)
        item = Connexions, exec, ncpa.cpl
        folder = %USERPROFILE%\Scripts\Réseau
    }
}
```

Quand un menu est ouvert, la souris sur un autre titre ouvre celui-là. Un sous-menu, ou un
sous-dossier, prend la place du menu où il se trouve, avec une ligne en haut pour revenir ; un menu
trop long pour l'écran défile avec la molette. Au clavier : les flèches vont de ligne en ligne et de
menu en menu, une lettre va à la prochaine ligne qui commence par elle, Entrée choisit, Échap revient
en arrière, puis ferme. Avec `joined_panels = false` dans la section `bar`, ce sont les menus de
Windows, dont les sous-menus s'ouvrent à côté.

Les menus par défaut sont écrits dans la langue choisie à l'installation.

## Fonds d'écran

Wixen-Shell peut afficher les images de Windows à la une, mais à votre rythme : la suivante
quand vous le demandez, des favoris, des images à ne plus jamais revoir, et la même image sur
l'écran de verrouillage. Une fois activé, il remplace Windows à la une ; sa dernière image reste
quand vous le quittez. Il peut aussi prendre ses images dans des banques de fonds d'écran sur
GitHub.

```ini
wallpaper {
    enabled = true
    source = spotlight      # ou github : les images des dépôts github ; favorites : les favoris seulement
    github = dharmx/walls   # avec source = github : owner/repo ou owner/repo/dossier, séparés par des virgules
    interval = daily        # daily, weekly, ou une durée comme 2h, 45m (0 : seulement à la demande)
    lock_screen = true      # la même image sur l'écran de verrouillage
    keep = 50               # images gardées dans l'historique (les favoris le sont toujours), et parmi les exclues
    preload = 4             # nouvelles images téléchargées d'avance (1 à 10)
    corner = bottom_right   # où apparaît le bouton du bureau : top_left, top_right, bottom_left, bottom_right ou none
    min_size = 75           # pas de nouvelle image moins large ou moins haute, en pourcentage de l'écran principal
}
```

Le module de barre `wallpaper` sert de télécommande : un clic pour l'image suivante, un clic du
milieu pour l'ajouter aux favoris (ou l'en retirer), un clic droit pour le reste (précédente,
ne plus afficher, en savoir plus, pause, ouvrir le dossier). Son info-bulle vous dit ce que
montre l'image. Le dispatcher `wallpaper` fait de même depuis un raccourci, un menu ou `wxm`,
et `*` dans le lanceur liste vos favoris.

Les images suivantes sont téléchargées d'avance (`preload`, 4 par défaut) : un clic ne les attend pas.
« À venir », dans le menu du module, en donne la liste : chacune peut être affichée tout de suite, ou
jamais. Quand aucune n'est prête, un anneau tourne autour de l'icône du module jusqu'à l'arrivée de la
suivante ; si aucune n'arrive, la raison s'affiche dessous pendant quelques secondes.

Sur le bureau, un bouton apparaît en fondu quand la souris approche d'un coin de l'écran principal
(`corner`, en bas à droite par défaut ; `none` : pas de bouton). Un clic dessus en fait sortir cinq
autres autour de lui : image précédente, image suivante, ajouter aux favoris (ou retirer), ne plus
afficher, et la galerie. Ils restent là tant que la souris est proche. Ils ont l'opacité du dock
(`dock:opacity`), sans son flou.

La galerie montre toutes les images, dans une bande posée sur le fond d'écran lui-même : à gauche les images
déjà affichées, au milieu celle du bureau, à droite celles à venir, avec un anneau sur celle en cours
de téléchargement. La bande s'ouvre au-dessus des fenêtres, et se replie un instant après le départ de
la souris, ou d'un clic ailleurs. Ce qui est dessous s'assombrit vers le bas, et devient flou à mesure
(`panels_blur` et `panels_blur_size`, dans `general`). La molette la fait défiler, et d'autres images sont téléchargées à
mesure que vous avancez vers celles à venir, jusqu'à 20. Un clic affiche une image, qui arrive depuis
cet endroit (`grow`) ; celles à venir avant elle sont passées, et restent à sa gauche. Sur une image, deux
boutons l'ajoutent aux favoris ou l'excluent : elle ne sera plus jamais affichée. Au-dessus de la
bande, les favoris seuls, ou les images exclues, où le bouton en fait revenir une. Les `keep`
dernières exclues peuvent revenir ; les plus anciennes restent seulement exclues.

`wallpaper gallery` (un raccourci, le menu du module ou le lanceur) l'ouvre de n'importe où,
avec le clavier : flèches, Début, Fin et Page haut / bas pour se déplacer, Entrée pour afficher,
Espace pour les favoris, Suppr pour exclure ou faire revenir, Haut / Bas pour les autres listes, Échap
pour fermer.

Avec `source = github`, chaque nouvelle image est tirée au hasard parmi les fichiers JPEG et PNG
des dépôts `github` (publics), dans le dossier donné et ses sous-dossiers, ou tout le dépôt.
`dharmx/walls/nature` ne prend que le dossier `nature` de `dharmx/walls` ; un lien copié depuis
GitHub (`https://github.com/dharmx/walls`) marche aussi. Son info-bulle montre le nom du fichier,
son dossier et son dépôt, et « en savoir plus » ouvre le fichier sur GitHub. La liste des fichiers
de chaque dépôt est téléchargée à nouveau une fois par jour.

Une nouvelle image est écartée si sa largeur ou sa hauteur est inférieure à `min_size` pour cent de
celle de l'écran principal (0 à 100, 75 par défaut ; 0 : quelle que soit sa taille) : agrandie à tout
l'écran, elle serait floue. À 75 sur un écran de 1920 x 1080, cela donne 1440 x 810. Les miniatures
que contiennent certains dépôts sont ainsi écartées. Les images déjà dans l'historique et les favoris
restent.

L'image suivante arrive par-dessus celle affichée, comme le dit
`animation = wallpaper, 1, 900, smooth, grow` dans la section `animations` (active ou non, durée,
courbe, style) :

- `grow` (par défaut) : dans un cercle qui s'ouvre depuis l'icône du module dans la barre ;
- `wipe` : derrière un front incliné qui traverse l'écran ;
- `zoom` : elle se met en place pendant qu'elle apparaît en fondu ;
- `fade` : en fondu ;
- `random` : l'un de ceux-ci à chaque fois.

Sans animation, l'image change d'un coup. Quand le bureau affiche ses icônes
(`hide_desktop_icons = false`), c'est le fondu de Windows qui sert, quel que soit le style : l'effet
les cacherait.

Les images sont gardées dans `%APPDATA%\Wixen-Shell\wallpapers`, les favoris dans son dossier
`favorites`, les exclues dans `excluded`.

## Raccourcis

```ini
bind  = MODS, TOUCHE, DISPATCHER, ARGS   # une touche
binde = MODS, TOUCHE, DISPATCHER, ARGS   # se répète tant qu'elle est maintenue
bindr = , SUPER_L, launcher,             # la touche Win relâchée seule
bindm = MODS, mouse:left, movewindow     # glisser avec un bouton de la souris (movewindow, resizewindow, moveworkspace)
bindc = MODS, mouse:right, minimize      # cliquer avec un bouton de la souris
```

Les modificateurs sont `SUPER` (Win), `SHIFT`, `CTRL` et `ALT`, combinés avec des espaces
(`SUPER SHIFT`). Les touches sont les lettres, les chiffres, `left`, `pageup`, `F1`, `SPACE`,
`Escape`…, et `mouse_up` / `mouse_down` pour la molette.

Un dispatcher est une action. Les mêmes servent dans les raccourcis, les menus de la barre, le
lanceur (`:`) et `wxm dispatch` :

| Dispatcher | Effet |
|---|---|
| `exec CMD` | Lance une commande, dans votre dossier utilisateur. |
| `launcher [TEXTE]` | Ouvre le lanceur, avec du texte déjà saisi (`#` raccourcis, `@` fenêtres ouvertes, `/` fichiers, `=` calculatrice…). |
| `killactive`, `minimize` | Ferme / réduit la fenêtre active. Restaurée, une fenêtre en mosaïque retrouve sa place. |
| `movefocus l\|r\|u\|d`, `movewindow DIR`, `swapwindow DIR` | Focus, déplacement, échange dans une direction. |
| `resizeactive DX DY` | Redimensionne la fenêtre active. |
| `togglefloating`, `pin`, `togglepinned` | Flottante, épinglée (sur tous les espaces de son écran), réduire / ramener les fenêtres épinglées. |
| `layout [dwindle\|master\|scrolling\|focus\|floating]` | Le [mode](#modes) de l'espace de travail ; le suivant sans nom. |
| `focus`, `fullscreen`, `togglesplit` | Mode `focus`, ou retour au mode d'avant (une fenêtre flottante ou épinglée est seulement agrandie à tout l'espace de travail, jusqu'à ce qu'elle soit déplacée ou redimensionnée), plein écran, sens de découpe (`dwindle`). |
| `cyclenext [prev]`, `cyclefloating [prev]` | Fenêtre suivante, faire tourner la pile des fenêtres flottantes. |
| `workspace +1\|-1\|e+1\|e-1` | Espace de travail suivant / précédent (`e` : seulement ceux qui existent). |
| `movetoworkspace +1\|-1`, `movetoworkspacesilent ...` | Envoie la fenêtre vers un autre espace (et la suit, ou non). |
| `rotateworkspaces +1\|-1`, `focusmonitor DIR` | Décale les espaces affichés d'un écran, donne le focus à un autre écran. |
| `scrollcolumns +1\|-1` | Mode `scrolling` : fait défiler jusqu'à la colonne suivante / précédente. |
| `savesnapshot N`, `snapshot N`, `deletesnapshot N` | Mémorise, réaffiche, oublie ce qu'affiche chaque écran. |
| `overview`, `appview`, `dock N`, `focusurgent` | Vue d'ensemble, fenêtres de l'application active, N-ième application du dock, fenêtre qui demande l'attention. |
| `toggletaskbar`, `toggleclassic`, `reload`, `exit` | Afficher ou cacher la barre des tâches de Windows (sans dock entre-temps), Windows classique, rechargement, quitter. |
| `wallpaper next\|prev\|gallery\|favorite\|ban\|info\|pause\|folder` | Image suivante / précédente, ouvrir ou fermer la galerie, mettre l'image en favori, ne plus l'afficher, en savoir plus, suspendre le changement, ouvrir le dossier. |

## Règles de fenêtres

Une règle dit comment s'ouvre une fenêtre. Tous les critères doivent correspondre, et les
valeurs sont des expressions régulières :

```ini
# windowrule = EFFET, CRITÈRE[, CRITÈRE...]
windowrule = float, class:^(CalculatorApp)$
windowrule = size 60% 70%, class:^(notepad)$
windowrule = center, class:^(notepad)$
windowrule = pin, class:^(Taskmgr)$
```

Critères : `class` (le nom de l'exécutable sans `.exe`), `title`, `wclass` (la classe de
fenêtre Win32), `floating`. Effets : `float`, `tile`, `size L H`, `move X Y`, `center`
(fenêtres flottantes et épinglées seulement), `fullscreen`, `focus`, `pin`, `maximize` (son
bouton agrandir est celui de l'application, pas le mode focus). Pour connaître la classe et le titre d'une fenêtre,
lancez `wxm windows`.

## Le lanceur

Le lanceur sort du dock, sur le moniteur utilisé : un seul fond, celui du lanceur, est derrière les
deux, avec une seule bordure autour. Un dock hors de vue vient avec lui, et repart avec lui. Le plus
petit des deux s'adapte : un dock moins large que le lanceur s'élargit tant qu'il est ouvert, sans que
ses icônes bougent, et le lanceur sort au milieu d'un dock plus large.

- Avec le dock en bas, le champ de recherche est juste au-dessus de lui, et les résultats montent à
  partir de là : le meilleur est contre le champ, et `↑` va au suivant.
- Avec le dock à gauche ou à droite, le lanceur sort sur le côté, son champ en haut et ses résultats
  en dessous, comme d'habitude.

On peut toujours cliquer sur les icônes du dock, mais elles ne montrent alors ni nom ni miniatures. Là
où il n'y a pas de dock (une fenêtre est en plein écran, ou `dock:always_visible` le garde sur un autre
moniteur), le lanceur est une fenêtre à part au milieu de l'écran. Pour qu'il le soit partout :

```ini
launcher {
    joined_dock = false
}
```

Il trouve vos fichiers par leur nom : trois au plus parmi les autres résultats, à partir de trois
lettres, et tous ceux qui correspondent après un `/`.

- Tapez des mots du nom, dans n'importe quel ordre, sans vous soucier des majuscules ni des accents ; un
  mot de son dossier convient aussi, si un autre est dans le nom : `/factures juin`.
- `/` seul montre les derniers fichiers enregistrés.
- `Entrée` en ouvre un, `Alt+Entrée` le montre dans son dossier, et `Ctrl+C` copie son chemin.

Il cherche dans votre dossier utilisateur, relu en arrière-plan quand le lanceur s'ouvre. Ce qui est
caché ou commence par un point est laissé de côté, comme ce que les programmes gardent pour eux
(`AppData`) ou refont au besoin (`node_modules`, le `target` de Rust). Il ne cherche pas dans le contenu
des fichiers. Pour chercher dans d'autres dossiers, ou dans aucun :

```ini
launcher {
    files = ~, D:\Projets      # ~ est votre dossier utilisateur ; none : pas de fichiers
}
```

Vous pouvez y ajouter vos propres entrées :

```ini
launcher {
    entry = Mon projet, code C:\Users\moi\mon-projet
}
```

Un préfixe restreint la recherche. `?` seul les liste tous, et `Entrée` en choisit un :

| Préfixe | Cherche parmi |
|---|---|
| `=` | la calculatrice |
| `>` | une commande, comme `Win+R` |
| `:` | les dispatchers de Wixen-Shell |
| `!` | les actions système |
| `@` | les fenêtres ouvertes |
| `/` | les fichiers et les dossiers |
| `?` | le web (ou `g`, `yt`, `w`, `gh`, `ddg`, `maps` suivis d'un espace) |
| `#` | les raccourcis |
| `*` | les fonds d'écran favoris |
| `&` | les utilisateurs de Wixen-Shell avec qui partager votre écran |

`Ctrl+Entrée` lance en administrateur, `Maj+Entrée` ouvre sur un nouvel espace de travail, et
`Ctrl+D` ajoute une application au dock. Pendant la frappe, le lanceur montre les touches qui servent au
résultat sélectionné.

## Partage d'écran

Wixen-Shell peut montrer votre écran à un autre utilisateur de Wixen-Shell de votre réseau local.
Dans le lanceur, `&` liste les utilisateurs repérés (leur nom, leur ordinateur et leur adresse IP ;
vous pouvez aussi taper une adresse IP), et `:` propose *Partager mon écran*. Choisissez
quelqu'un : on lui demande s'il accepte, puis votre écran (le moniteur où vous êtes, pointeur de
la souris compris) s'affiche dans une fenêtre chez lui, que Wixen-Shell range comme les autres. Le
module de barre `share` indique avec qui vous partagez ; un clic dessus l'arrête, tout comme
*Arrêter le partage* dans le lanceur (`&` ou `:`) ou dans le menu de l'icône de la zone de
notification. Fermer la fenêtre l'arrête aussi, comme débrancher l'écran partagé, le
déplacer ou changer sa résolution. `wixen:share_fps` (15 par défaut, de 1 à 30) est
le nombre maximal d'images envoyées par seconde : plus il est grand, plus c'est fluide, mais plus
le réseau et l'ordinateur qui partage sont sollicités.

Seulement sur les réseaux que Windows considère comme privés ou de domaine, jamais publics :
Wixen-Shell n'annonce son utilisateur et n'écoute que là, sur le port 52770 (TCP et UDP ;
l'installateur l'autorise dans le pare-feu Windows pour ces réseaux, et bloque les publics). Votre écran ne part que vers
la personne choisie, une fois qu'elle a accepté, mais il n'est pas chiffré, et les noms affichés
sont ceux que chaque Wixen-Shell annonce.

`wixen:share = false` coupe tout cela : votre ordinateur ne s'annonce plus, le port est fermé, et
personne ne peut demander à vous partager un écran. Vous pouvez toujours partager le vôtre en tapant
une adresse IP.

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
| `Win+Q` / `Alt+F4` | fermer la fenêtre |
| `Win+flèches` / `Win+Maj+flèches` / `Win+Ctrl+flèches` | focus / déplacer / redimensionner |
| `Win+C` / `Win+Maj+C` | flottante / épinglée (affichée sur tous les espaces de son écran) |
| `Win+X` | réduire les fenêtres épinglées de l'écran ; à nouveau : les ramener |
| `Win+T` | mode suivant de l'espace de travail : dwindle, master / stack, ruban, focus, flottant |
| `Win+J` / `Win+F` / `Win+Maj+F` | sens de découpe / mode focus / plein écran |
| `Win+1..0` | N-ième application du dock (maintenez `Win` pour voir les numéros) |
| `Win+molette`, `Win+PgPréc` / `Win+PgSuiv` | espace de travail précédent / suivant de l'écran |
| `Win+Maj+PgPréc` / `Win+Maj+PgSuiv` | envoyer la fenêtre vers l'espace précédent / suivant |
| `Win+Maj+molette` | les espaces affichés passent à l'écran de droite / de gauche |
| `Win+Alt+molette` | défiler jusqu'à la colonne précédente / suivante (mode `scrolling`) |
| `Win+Maj+F1..F4` / `Win+F1..F4` | mémoriser / réafficher ce qu'affiche chaque écran (instantané) |
| `Win+glisser gauche` / `Win+glisser droit` | déplacer / redimensionner |
| `Win+Maj+glisser gauche` | emmener l'espace affiché sur un autre écran (les deux s'échangent) |
| `Win+clic gauche` / `Win+Maj+clic gauche` | faire tourner la pile des fenêtres flottantes comme un jeu de cartes |
| `Win+clic droit` | réduire la fenêtre sous le curseur |
| `Win+B` | afficher la barre des tâches de Windows, ou la cacher |
| `Win+Échap` | Windows classique (Wixen-Shell en pause) et retour |
| `Win+Maj+R` | recharger la configuration |
| `Win+M` | quitter Wixen-Shell (chaque fenêtre est remise en place) |

## Ligne de commande : wxm

`wxm` dialogue avec le Wixen-Shell en cours d'exécution. L'installation le met dans le `PATH`.

```powershell
wxm dispatch workspace +1     # n'importe quel dispatcher
wxm dispatch exec wt.exe
wxm dispatch launcher =       # le lanceur avec du texte déjà saisi
wxm reload                    # recharger la configuration
wxm windows                   # fenêtres gérées (classe, titre…)
wxm activewindow
wxm workspaces
wxm activeworkspace           # l'espace de l'écran actif
wxm monitors
wxm -j windows                # sortie JSON, pour les scripts
wxm version
```

## Installation et mises à jour

**Démarrage avec Windows.** Wixen-Shell fonctionne en administrateur, par une tâche planifiée
(`Wixen-Shell-` suivi de l'identifiant de votre compte) qui vous évite l'invite UAC. Elle le lance à
l'ouverture de session, ou seulement quand vous le lancez vous-même : le menu de l'icône permet de
changer ce choix, de même que `wixen-shell autostart on | off | status`, depuis un terminal
administrateur. Sur un autre compte administrateur de l'ordinateur, Windows ne demande que la
première fois.

**Installation silencieuse :** `Wixen-Shell-Setup-<version>.exe /VERYSILENT`. Par-dessus une version
installée, elle laisse le démarrage avec Windows tel quel.

**Mises à jour.** Une minute après son démarrage, puis toutes les 24 heures, Wixen-Shell
consulte la dernière version publiée sur GitHub. Si elle est plus récente, une fenêtre montre
ses changements : **Installer** télécharge le setup, le lance en silence et démarre la nouvelle
version ; **Plus tard** la propose à nouveau la fois suivante. Sans réseau, rien ne s'affiche.
Vous pouvez aussi lancer vous-même un setup plus récent par-dessus la version installée.

**Guide de disposition.** *Personnaliser la disposition*, dans le menu de l'icône et la fenêtre de
bienvenue, montre la barre et le dock sur un petit schéma de l'écran pendant que vous choisissez
`general:panels_detached` et, pour `dock`, `position`, `extend`, `always_visible` et
`per_monitor`. **Appliquer** règle les options modifiées dans votre configuration, à leur place, et
laisse le reste du fichier tel quel. Après une mise à jour depuis la 0.4.0 ou une version
antérieure, il s'affiche aussi une fois la fenêtre Nouveautés fermée.

**Mettre à jour ou remplacer ma config.** Après une mise à jour, la fenêtre Nouveautés (aussi
dans le menu de l'icône) montre ce qui a changé. Quand une version modifie la configuration par
défaut, elle propose deux boutons. **Remplacer ma config** met la nouvelle en place. **Mettre à
jour ma config** reporte ses changements dans la vôtre en gardant ce que vous avez modifié, comme
le ferait `git merge` : Wixen-Shell garde la configuration par défaut dont la vôtre est partie, et
compare les trois. Là où vous et la nouvelle configuration par défaut avez modifié la même ligne,
la vôtre reste et celle par défaut la suit, en commentaire sous une ligne
`# Wixen-Shell <version> : ...` ; le bandeau en donne le nombre. Dans les deux cas, votre
ancienne configuration est gardée à côté, en copie. Une configuration écrite par une version
précédente n'a pas encore cette base : seul **Remplacer ma config** est alors proposé, et la mise
à jour suivante pourra fusionner.

## Fichiers

| Fichier | |
|---|---|
| `%APPDATA%\Wixen-Shell\wixen-shell.conf` | Votre configuration. |
| `%APPDATA%\Wixen-Shell\wixen-shell.conf.base` | La configuration par défaut dont la vôtre est partie, pour **Mettre à jour ma config**. |
| `%APPDATA%\Wixen-Shell\wixen-shell.log` | Le journal, recréé à chaque démarrage (menu de l'icône > Ouvrir le journal) ; le précédent est gardé sous `wixen-shell.prev.log`. |
| `Program Files\Wixen-Shell\wixen-shell.default.conf` | La configuration par défaut de la version installée. |
