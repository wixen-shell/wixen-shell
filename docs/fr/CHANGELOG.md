# Journal des modifications

Ce qui change d'une version de Wixen-Shell à la suivante. Les versions suivent le
[versionnage sémantique](https://semver.org/lang/fr/) : tant que la version commence par 0, une
version mineure (0.x) peut modifier la configuration ou `wxm` d'une façon qui demande votre
attention.

English: [CHANGELOG.md](../../CHANGELOG.md).

## [0.7.0] - 2027-01-02

**Théo, je te souhaite une très bonne année !** 🎉 Pour cette version, je te conseille **Remplacer ma
config** plutôt que **Mettre à jour ma config** : la configuration par défaut a beaucoup changé. La tienne
est gardée à côté de la nouvelle, dans `%APPDATA%\Wixen-Shell`, sous le nom
`wixen-shell.conf.<date>-<heure>.bak` : tu pourras y reprendre tes réglages.

---

### Ajouté

- **Modes** : chaque espace de travail a le sien, `dwindle`, `focus` ou l'un des trois nouveaux.
  `master` : une grande fenêtre, les autres empilées à côté à hauteurs égales. `scrolling` (ruban) : des
  colonnes côte à côte, deux à la fois à l'écran, et une nouvelle fenêtre ne rétrécit pas les autres ;
  `Win+flèches` ou `Win+Alt+molette` font défiler celles qui sont cachées, sans jamais déborder sur
  l'écran voisin.
  `floating` : aucune fenêtre n'est en mosaïque, et chacune retrouve sa place quand l'espace quitte ce
  mode. `Win+T` passe au suivant, et un clic sur le module `layout` de la barre les liste ; son icône montre celui en cours. `layout`, dans la section
  `general`, est celui d'un nouvel espace, `dwindle` par défaut. Un espace garde le sien après un
  redémarrage.
- **Fenêtres de l'écran** : un clic gauche sur le module `title` liste les fenêtres de tous les espaces
  de l'écran, fenêtres réduites comprises. Un clic mène à l'une d'elles ; quand la souris est dessus, deux
  boutons la réduisent ou la restaurent et la ferment, et la liste reste ouverte pour en traiter
  plusieurs. Un clic droit sur une fenêtre l'envoie vers un autre espace, la rend flottante ou la remet
  en tuile, ou l'épingle. Sans fenêtre active sur l'écran, le module affiche combien sont ouvertes. Dans
  une section où se trouve le module `dashboard` ou `menus`, un clic gauche sur `title` n'ouvre plus le
  tableau de bord, et un clic droit n'y affiche plus les menus.
- **Des fichiers dans le lanceur** : il trouve par leur nom les fichiers et les dossiers de votre dossier
  utilisateur, trois au plus parmi les autres résultats, tous après un `/` ; `/` seul montre les derniers
  fichiers enregistrés. Les mots vont dans n'importe quel ordre, sans majuscules ni accents, et un mot du
  dossier convient aussi. `files`, dans la section `launcher`, donne d'autres dossiers, ou `none`. Ce qui
  est caché, et ce que les programmes gardent pour eux, est laissé de côté.
- **Batterie et luminosité dans la barre** : le nouveau module `power`, pour les portables. Une
  batterie qui se remplit, dans la couleur d'alerte quand elle est faible, ou quand elle se vide alors
  que l'ordinateur est branché ; son infobulle donne la charge et le temps restant. La molette change
  la luminosité de l'écran intégré, et un clic droit ouvre un panneau : luminosité, mode de performance de
  Windows, garder l'écran allumé, état de la batterie. Il est dans la configuration par défaut ; dans
  la vôtre, ajoutez `power` à `modules_right` par exemple.
- **Tableau de bord** : un clic gauche sur la section de la barre où se trouve le nouveau module
  `dashboard`, qui n'affiche rien lui-même, en fait sortir un panneau à quatre onglets. Le
  calendrier : heure, date, numéro de la semaine, n'importe quel mois, durée depuis l'ouverture de votre session.
  Les performances : processeur, mémoire, carte graphique et disque sur des jauges et pendant la
  dernière minute, activité de chaque cœur, et d'autres valeurs. Les applications : les six qui
  utilisent le plus le processeur ou la mémoire, Wixen-Shell mis à part ; un clic met leur fenêtre au
  premier plan. Le réseau et les disques : ce qui est reçu et envoyé, l'espace libre de chaque disque, ce
  qui est lu et écrit. Un onglet ne lit que quand il est ouvert. Ce qu'il lit apparaît en fondu et passe
  peu à peu à sa valeur suivante, sauf avec `animate = false`. Le module est dans la configuration par
  défaut ; dans la vôtre, ajoutez `dashboard` à `modules_center` par exemple.
- **Fonds d'écran trop petits pour l'écran** : une nouvelle image est écartée si sa largeur ou sa
  hauteur est inférieure à `min_size` pour cent de celle de l'écran principal, 75 par défaut, même dans
  une configuration qui ne le contient pas (section `wallpaper` ; 0 : quelle que soit sa taille).
  Certains dépôts GitHub contiennent une miniature de chaque image, qui s'affichait floue sur tout
  l'écran. Seul le début d'une telle image est téléchargé, une seule fois. L'historique et les favoris
  ne changent pas.
- **Transitions du fond d'écran** : le fond d'écran suivant arrive avec un effet, `animation = wallpaper`
  dans la section `animations` : un cercle qui s'ouvre depuis son icône dans la barre (`grow`, par
  défaut, y compris dans une configuration qui ne l'a pas), un front qui traverse l'écran (`wipe`),
  `zoom`, `fade`, ou l'un d'eux à chaque fois (`random`). Le fondu de Windows reste là où le bureau
  affiche ses icônes.
- **Fonds d'écran téléchargés d'avance** : quatre par défaut (`preload` dans la section `wallpaper`, de 1
  à 10), au lieu d'un, et sans faire attendre les clics pendant ce temps. « À venir », dans le menu du
  module `wallpaper` de la barre, en donne la liste : chacun peut être affiché tout de suite, ou jamais.
  Quand aucun n'est prêt, un anneau tourne autour de l'icône du module jusqu'à l'arrivée du suivant ; si
  aucun n'arrive, la raison s'affiche dessous. `wallpaper ban` accepte aussi l'identifiant d'une image,
  comme `wallpaper show`.
- **Bouton des fonds d'écran sur le bureau** : il apparaît en fondu quand la souris approche d'un coin de
  l'écran principal, en bas à droite par défaut (`corner` dans la section `wallpaper` ; `none` : pas de
  bouton). Un clic en fait sortir, autour de lui : précédent, suivant, favori, ne plus afficher et galerie.
  Ils ont l'opacité du dock (`dock:opacity`), sans son flou.
- **Galerie des fonds d'écran** : une bande posée sur le fond d'écran, sans cadre, avec les images déjà
  affichées, celle du bureau et celles à venir, ouverte par le bouton du bureau ; elle s'ouvre au-dessus
  des fenêtres et se replie un instant après le départ de la souris. Ce qui est dessous s'assombrit vers le
  bas, et devient flou à mesure (`panels_blur`). D'autres images sont téléchargées à
  mesure que vous avancez vers celles à venir, jusqu'à 20. Un clic affiche une
  image, qui arrive depuis cet endroit ; celles à venir avant elle sont passées et restent à sa gauche ;
  deux boutons l'ajoutent aux favoris ou l'excluent. Les favoris seuls et les images exclues ont leur
  liste, et une image exclue peut revenir : son fichier est maintenant gardé dans le dossier `excluded`,
  pour les `keep` dernières. `wallpaper gallery` l'ouvre de n'importe où, avec le clavier.
  `wallpaper favorite` accepte l'identifiant d'une image, et `wallpaper restore` en fait revenir une
  exclue.

### Modifié

- **Une nouvelle couleur d'accent arrive en fondu** : une fois que Windows l'a tirée du nouveau fond
  d'écran, la barre, le dock, la bordure de la fenêtre active, la galerie et les panneaux y passent en une
  demi-seconde, au lieu de changer d'un coup. Les pointeurs de la souris la prennent à la fin ; les barres de
  titre et les autres programmes sont colorés par Windows, d'un coup.
- **Le focus est un mode comme les autres** : un espace y reste une fois ses fenêtres fermées, et après
  un redémarrage avec une seule fenêtre, alors qu'il s'arrêtait de lui-même. `Win+F` y passe toujours,
  puis revient au mode d'avant. Un clic sur le module `layout`, qui l'activait ou l'arrêtait, liste les
  modes, et un clic droit à cet endroit n'affiche plus les menus de la section.
- **Un lanceur plus léger** : le bas n'affiche plus tous les préfixes. `?` seul les liste, chacun avec son
  nom, et `Entrée` en choisit un ; suivi d'un texte, il cherche toujours sur le web. Pendant la frappe,
  seules les touches qui servent au résultat sélectionné sont affichées.
- **Toujours en administrateur** : Wixen-Shell ne fonctionne plus avec des droits normaux. Il le
  faisait sans rien dire quand **Démarrer avec Windows** était décoché, à l'installation ou dans le
  menu de l'icône, et laissait alors de côté les fenêtres des programmes lancés en administrateur.
  Cette option dit maintenant seulement s'il démarre avec Windows. Lancé à la main, il demande ces
  droits s'il ne peut pas les avoir autrement, une fois par compte. Une mise à jour convertit
  l'installation et garde votre choix. Un compte Windows qui n'est pas administrateur ne peut plus
  l'utiliser. Ce que Wixen-Shell lance garde des droits normaux. `wixen-shell autostart admin` et
  `install.ps1 -NoAdmin` n'existent plus.
- **Historique des fonds d'écran** : les 50 dernières images sont gardées par défaut, et non plus 100.
  Dans une configuration sans `keep` dans sa section `wallpaper`, les fichiers des plus anciennes sont
  supprimés ; les favoris restent.
- **Clics sur `volume`, `network` et `power`** : le clic droit ouvre leur panneau, comme un menu. Il
  ouvrait les paramètres de Windows, auxquels le panneau mène déjà. Le clic gauche, qui ouvrait le
  panneau, ne fait plus que fermer celui qui est ouvert. `user` garde le clic gauche pour son panneau ;
  son clic droit, qui ouvrait lui aussi les paramètres de Windows, ne fait que fermer le panneau ouvert.
- **Menus de la barre** : un clic droit ne les affiche plus que sur la section où se trouve le module
  `menus`, et non partout sur la barre. Un module qui a son propre panneau (`user`, `volume`...) ne
  transforme pas la section où il est.
- **Panneaux de la barre** (son, réseau, batterie, média, utilisateur) : ils sortent de la barre, qui
  semble s'étirer vers le bas à cet endroit : un seul fond, flou compris, est derrière les deux, avec
  une seule bordure autour. C'étaient des fenêtres à part, un peu en dessous, qui apparaissaient en
  fondu : `joined_panels = false` dans la section `bar` y revient. Dans les deux cas, ils restent
  devant les animations des fenêtres, comme la barre.
- **Menus de la barre** (`menubar`, et celui du module `wallpaper`) : ils sortent de la barre comme ses
  panneaux, avec ses couleurs et sa police. C'est Windows qui les dessinait : il le fait toujours avec
  `joined_panels = false`. Un sous-menu, ou un sous-dossier, prend la place du menu où il se trouve,
  avec une ligne pour revenir ; les sous-dossiers ne sont lus qu'une fois ouverts, quelle que soit leur
  profondeur. Un menu trop long pour l'écran défile avec la molette. Le menu du fond d'écran a des
  icônes.
- **D'un menu ou d'un panneau de la barre à l'autre** : le fond glisse jusqu'à la place et à la taille
  du suivant, sous-menus compris, pendant que le texte passe en fondu. `animate = false` les change
  d'un coup.
- **Lanceur** : il sort du dock, en bas de l'écran ou sur un côté : un seul fond, flou compris, est
  derrière les deux, avec une seule bordure autour. Un dock hors de vue vient avec lui, et repart avec
  lui ; un dock moins large que le lanceur s'élargit tant qu'il est ouvert. Avec le dock en bas, le
  champ de recherche est contre lui et les résultats montent à partir de là, le meilleur en premier :
  `↑` va au suivant. Sa hauteur glisse quand le nombre de résultats change. Il reste une fenêtre à part
  au milieu de l'écran, comme avant, là où il n'y a pas de dock, ou partout avec
  `joined_dock = false` dans la section `launcher`.
- **Vue des fenêtres d'une application** (`appview`, `Mod+A`, ou un clic sur son icône du dock) :
  derrière elle, l'écran est assombri et flouté comme derrière une fenêtre flottante
  (`dim_floating_strength`, `dim_blur`, `dim_blur_size`), même avec `dim_behind_floating = false`. Il
  était bien plus assombri, de 65 %, et n'était pas flouté. La barre reste telle quelle, au-dessus de
  la vue comme le dock : elle était assombrie aussi. Chaque fenêtre est maintenant posée sur une
  carte, comme les fenêtres réduites sur un espace vide, pour que son titre reste lisible sur
  n'importe quelle fenêtre.
- **Fenêtre réduite ou restaurée** : elle est tirée vers son icône dans la barre pendant qu'elle
  rétrécit, et en revient quand elle est restaurée depuis la barre, le dock ou au clavier. Plus le N de
  `popin N%` est petit, plus elle s'en approche. Sur place, comme avant, quand la barre ne montre pas son
  icône, ou quand elle est choisie parmi les images d'un espace vide. La nouvelle animation
  `windowsMinimize` donne aux deux une durée, une courbe et une taille à elles : par défaut 250 ms et 30 %,
  aussi dans une configuration où elle n'est pas.
- **Fenêtre en mosaïque restaurée** : elle retrouve la place et la taille qu'elle avait dans la mosaïque,
  quel que soit l'ordre dans lequel plusieurs sont réduites puis restaurées, et aussi après un
  redémarrage de Wixen-Shell. Elle se mettait à côté de la fenêtre active, comme une nouvelle. Les
  fenêtres ouvertes, fermées ou déplacées entre-temps restent comme elles sont ; s'il n'y a plus assez
  de place à cet endroit, elle va ailleurs, comme avant.
- **Ouverture et fermeture des fenêtres** : à partir de 60 % de leur taille et jusqu'à 60 % par défaut
  (`windowsIn`, `windowsOut`). C'était 87 % dans la configuration par défaut, 80 % quand aucune taille
  n'est donnée.

### Corrigé

- **Application qui ne répond plus** : Wixen-Shell ne se fige plus avec elle quand vous fermez sa
  fenêtre (`Win+Q`, `Alt+F4`), ou quand cette fenêtre est flottante. Elle se ferme alors sans animation,
  dès que l'application répond de nouveau.
- **Fenêtre épinglée** : elle reste à l'écran quand son écran est débranché, et `movetoworkspacesilent`
  ne l'envoie plus sur un espace caché.
- **Écran débranché, ou plus petit** : les fenêtres qui refusent d'être étroites ne s'y chevauchent plus.
  Celles qui n'ont pas de place flottent en attendant, comme à l'ouverture. Un espace qui n'a pas été
  affiché entre-temps revient tel quel avec son écran.
- **« Fermer toutes les fenêtres » dans le dock** : seules celles de cette icône se ferment, alors que celles
  d'un autre programme au même nom de fichier, comme `javaw.exe`, se fermaient aussi. Celles d'une
  application web se ferment également.
- **Écran rebranché** : il affiche l'espace que vous y avez utilisé en dernier, et non plus le premier,
  et ses espaces gardent leur ordre.
- **`Win+1` à `Win+9`** : quand toutes les fenêtres de l'application sont réduites, c'est la dernière
  utilisée qui revient, et non plus n'importe laquelle.
- **Vue des fenêtres d'une application (`Win+A`)** : deux crans de molette rapides qui ramenaient à la
  même application la laissaient vide.
- **Calculatrice du lanceur** : plus de faux chiffres à la fin d'un résultat, `1234567,1*2` donnait
  `2469134,2000000002`. Elle donne 15 chiffres au plus, et 0 pour `0,1+0,2-0,3`.
- **Volume et lanceur au pavé tactile** : un geste léger ne change plus le volume, ni ne déplace la
  sélection, autant que de nombreux crans de molette.
- **Texte très long collé dans le lanceur** : il ne fige plus Wixen-Shell pendant des secondes. Le lanceur
  prend 8191 caractères, autant qu'une commande de Windows.
- **Épingles du dock, fonds d'écran, historique du lanceur** : si leur fichier est illisible (abîmé, tenu
  par un autre programme), il est gardé à côté du nouveau, sous le nom `<nom>.<date>-<heure>.bak`, au lieu
  d'être écrasé.
- **Icônes des applications** : le lanceur, le dock et la vue de `Win+A` ne s'arrêtent plus pour les lire,
  ce qui les figeait un instant la première fois (0,14 s pour dix icônes du dock). Chaque icône s'affiche
  dès qu'elle est lue.
- **Mini-lecteur** : une application que Windows ne connaît que par un code, comme Firefox, y a son nom et
  son volume, et un clic sur son nom retrouve sa fenêtre. Les autres ont leur nom complet : Microsoft
  Edge, et non plus MSEdge.
- **Pilote graphique redémarré** (mise à jour, plantage) : le lanceur et les panneaux ne restent plus
  invisibles.
- **Barre des tâches de Windows à l'ouverture de session** : elle ne s'affiche plus pendant quelques
  secondes avant que Wixen-Shell ne la masque.
- **Mises à jour** : Wixen-Shell s'arrête aussitôt. Il pouvait attendre d'autres programmes pendant plus de
  10 s, et l'installeur finissait par le tuer. L'installeur laisse aussi plus de temps à la version qu'il
  remplace.
- **Mises à jour sur un réseau public** : Windows ne demande plus à chaque fois si son pare-feu doit laisser
  passer Wixen-Shell. L'installeur effaçait la réponse ; il bloque maintenant les réseaux publics, où le
  partage d'écran ne fonctionne de toute façon pas.
- **Installation sur un Windows neuf** : Wixen-Shell et `wxm` n'ont plus besoin des paquets
  redistribuables Visual C++ (`vc_redist.x64.exe`). Sur un ordinateur où aucun autre programme ne les
  avait installés, ils ne démarraient pas : `VCRUNTIME140.dll` manquait.
- **Bordure et halo de la fenêtre active** (`active_border` au-dessus de 1, `active_border_glow`) :
  la carte graphique les dessine. Wixen-Shell les repeignait à chaque changement de taille de la
  fenêtre, donc à chaque image d'une animation, ce qui saccadait les animations sur les ordinateurs
  lents.
- **Fenêtres ouvertes ou fermées coup sur coup** : le fond d'écran n'apparaît plus seul pendant une
  image quand une animation commence avant la fin de la précédente.
- **Passage à un espace vide** : le dock arrive une fois l'espace en place. En se préparant pour la
  première fois pendant l'animation, il la figeait (0,1 à 0,5 s sur un ordinateur lent).
- **Fenêtres qui changent de taille** : plus de partie vide ou noire le temps que leur application
  les redessine, sauf si elle est lente à le faire, ni de saut quand une touche de redimensionnement
  reste appuyée. L'animation montre d'abord leur image d'avant, à sa taille réelle : ses boutons, sa
  barre de défilement et ses coins suivent les bords de la fenêtre, et la place ainsi ouverte prend le
  fond trouvé à ces bords, quelle que soit l'application : uni sous du texte, adouci à partir d'une
  photo. Cette image laisse ensuite place en fondu à la fenêtre telle qu'elle est, qui grossit ou
  rétrécit en chemin. `animations:resized_hold` règle combien de temps elle est montrée d'abord (75 ms
  par défaut ; plus convient mieux aux applications lentes). `animations:resized = true_size` garde ce
  qu'affichent les fenêtres à sa taille réelle jusqu'au bout.
- **Fenêtre fermée ou réduite** : celles qui prennent sa place s'agrandissent à leur propre rythme
  (`windowsMove`), et non plus dans le temps de sa fermeture (`windowsOut`), trop court pour qu'on les
  voie faire. Une fenêtre qui n'existe plus une fois fermée joue son animation de fermeture : la
  plupart du temps, elle disparaissait d'un coup.
- **Début des animations** : une fenêtre part une fois sa première image à l'écran. Quand Windows
  tardait à l'afficher (fenêtres réduites, `focus`), l'animation s'arrêtait puis sautait. Quand le
  focus, la barre et le dock changent à cet instant, l'image des fenêtres passe d'abord.
- **Ouverture des fenêtres** : une fenêtre n'est plus vue un instant là où Windows la place d'abord,
  avant son animation d'ouverture : sa place est couverte dès qu'elle est créée, ou qu'elle prend le
  focus (Terminal Windows, Explorateur de fichiers), jusqu'au début de cette animation. On la voyait
  surtout pour la première fenêtre d'une application : Windows met plus de temps à la laisser cacher
  (jusqu'à 0,16 s) que pour les suivantes.
- **Lanceur ouvert pendant que des fenêtres bougent** : il reste devant leurs animations. Ouvert avant
  l'arrivée de la fenêtre d'une application, il passait derrière l'animation d'ouverture et ne
  revenait devant qu'à la fin.
- **Fenêtre fermée pendant une animation** : l'icône de son application n'apparaît plus un instant au
  milieu de sa place. Windows la dessine, sur fond gris, pour une fenêtre qui vient d'être cachée.
  Constaté quand une application fermait sa fenêtre alors que d'autres bougeaient encore, pas avec
  `killactive`.
- **Fenêtres flottantes qui se chevauchent** : chacune garde sa place dans la pile, juste sous celles
  utilisées depuis. Celle qui perdait le focus repassait sous des fenêtres qu'elle recouvrait. Une
  fenêtre s'ouvre devant les autres, et non plus derrière jusqu'à la fin de son animation. Quand une
  fenêtre se ferme ou est réduite, celles du dessous ne passent plus devant elle, ni les unes devant les
  autres.
- **`togglefloating`** sur une petite tuile : la fenêtre prend au moins sa taille minimale. Plus
  petite, son application la refusait, et la fenêtre s'agrandissait d'un coup à la fin de l'animation.
  Les touches qui redimensionnent une fenêtre flottante s'arrêtent aussi à cette taille.
- **`dim_behind_floating`** : toutes les fenêtres flottantes affichées sur l'écran comptent, et non
  plus seulement la dernière à avoir eu le focus : une seule d'au moins `dim_floating_min_size` suffit.
  Avec le focus sur une petite, le voile partait même à côté d'une grande. Il part aussi, ou revient,
  pendant qu'une fenêtre flottante est redimensionnée, à la souris ou au clavier, dès qu'elle passe
  cette taille, et non plus une fois que c'est fini.
- **Barre** : la dessiner faisait sauter des images aux animations des fenêtres (constaté avec une
  carte graphique Intel), car Wixen-Shell attendait des fils du pilote graphique. Il s'en passe. La
  barre change aussi d'un coup tant que des fenêtres bougent, sans fondu : chaque image de ses
  fondus prenait du temps aux leurs. Ce qu'elle mesure chaque seconde attend aussi.
- **Icônes de la barre** (titre, fenêtres réduites) : l'icône d'un programme se charge en
  arrière-plan et s'affiche dès qu'elle est prête. Windows met 20 à 60 ms à la lire la première
  fois, des secondes pour un gros programme : l'animation d'ouverture de sa fenêtre s'arrêtait
  pendant ce temps.
- **Dock, lanceur, panneaux** : ils ne se redessinent plus à chaque étape de leur glissement ou de
  leur fondu, et les icônes du dock restent immobiles tant que des fenêtres bougent : chaque dessin
  prenait du temps aux images des fenêtres. Appelé en maintenant `Win`, le dock arrive une fois
  qu'elles sont en place.
- **Couleur d'accent tirée du fond d'écran** (`auto_accent_color`) : elle est là dès que Wixen-Shell
  redémarre, après une mise à jour par exemple. La couleur propre à Windows, bleue par défaut, restait
  jusqu'au fond d'écran suivant, car Windows ne cherche une couleur qu'à ce moment-là. C'est encore le
  cas la première fois, ou quand le fond d'écran a changé pendant que Wixen-Shell ne tournait pas.
- **Bordure de la fenêtre active** : elle garde la couleur d'`active_border` après l'écran de
  verrouillage ou le lanceur. Une application qui colore sa propre bordure le fait à chaque fois
  qu'elle reçoit le focus, et Wixen-Shell ne remettait sa couleur que si le focus venait d'une autre
  fenêtre. Elle a aussi cette couleur dès le démarrage de Wixen-Shell, et non plus la couleur inactive
  jusqu'au premier changement de focus.
- **Lanceur** : une icône demandée pendant que Windows en préparait d'autres pouvait manquer une
  demi-minute. Elle est redemandée aussitôt.
- **Instantanés** : en rappeler un, enregistré avec un espace vide sur un écran, n'arrête plus
  Wixen-Shell une fois l'autre écran débranché.
- **Fenêtre tenue à la souris** : rendue flottante avec `togglefloating`, puis emmenée sur un autre
  espace, elle ne disparaît plus là où elle est lâchée. Wixen-Shell pouvait aussi s'arrêter une fois
  cette fenêtre fermée. Et une fenêtre qui s'ouvre pendant qu'une autre est tenue ne disparaît plus
  quand celle-ci est remise là où elle était.
- **Fichier de configuration absent un instant** (éditeur qui enregistre, synchronisation) : il n'est
  plus remplacé par celui par défaut. Wixen-Shell garde la configuration en cours, le signale, et
  charge le fichier dès qu'il est revenu. Un fichier nommé par `source` et créé après coup est chargé
  lui aussi.
- **Programmes lancés par Wixen-Shell** (`exec`, lanceur, dock) : ils reçoivent le `PATH` et les autres
  variables d'environnement tels qu'ils sont maintenant, et non plus tels qu'ils étaient au démarrage
  de Wixen-Shell : un programme installé depuis restait introuvable dans un terminal. Ils démarrent
  aussi dans votre dossier utilisateur, et non plus dans celui de Wixen-Shell.
- **Deux comptes ouverts en même temps** : `wxm` parle toujours au Wixen-Shell de sa propre session.
- **Partage d'écran** : quand un autre programme occupe son port, Wixen-Shell réessaie toutes les
  quelques secondes, alors que le partage restait coupé jusqu'au démarrage suivant.
- **Session** : le fichier qui garde la place des fenêtres n'est écrit que si quelque chose a changé, et
  non plus toutes les dix secondes.

### Sécurité

- **Mises à jour** : le téléchargement ne suit plus les réglages de `curl` de votre dossier utilisateur
  (`.curlrc`), où un programme sans droits administrateur pouvait le faire venir d'ailleurs, et obtenir
  ainsi ces droits.
- **Fichiers et adresses ouverts** depuis le lanceur, un menu de la barre, le dock ou un panneau :
  exactement comme ils sont écrits. Windows prenait ce qui est entre deux `%` pour une variable, et un
  fichier ou une adresse nommés exprès pouvaient lancer une commande.
- **Partage d'écran** : il s'arrête si l'écran partagé est débranché, déplacé ou change de résolution. Un
  autre écran pouvait prendre sa place, et était montré à la place du premier.
- **Fonds d'écran** : une image de plus de 100 Mo n'est plus téléchargée en entier en mémoire.
- **Icônes de la zone de notification** : un clic n'envoie plus de message propre à Windows, comme une
  commande de menu. Un programme sans droits administrateur pouvait désigner la fenêtre d'un programme
  qui les a.
- **Installateur** : les actions GitHub qui le fabriquent sont désormais fixées à une version exacte,
  que personne ne peut remplacer par une autre.

## [0.6.2] - 2026-12-24

### Ajouté

- **`share`** (section `wixen`, true par défaut) : `false` coupe le partage d'écran, aussitôt : cet
  ordinateur ne s'annonce plus sur le réseau, son port est fermé, et personne ne peut demander à lui
  partager un écran.

### Corrigé

- **Snap** revient quand Wixen-Shell s'arrête. Il restait coupé jusqu'à la prochaine ouverture de
  session.
- **Wixen-Shell tué net** : son prochain démarrage remet aussi Snap, le suivi du focus de Windows,
  l'animation de réduction, les ombres des fenêtres et le contenu des fenêtres déplacées, comme il
  le faisait pour les réglages de la barre des tâches. Ils restaient modifiés jusqu'à la prochaine
  ouverture de session.
- **Configuration illisible** (pas en UTF-8, ou verrouillée par un autre programme) : celle en cours
  est gardée, et un bandeau le signale. Celle par défaut prenait sa place, raccourcis et règles
  compris.
- **`wxm`** : un programme connecté à Wixen-Shell sans rien demander ne bloque plus les commandes
  des autres.
- **Demande de partage d'écran** restée une minute sans réponse : sa fenêtre se ferme. Elle restait
  là, son bouton Accepter sans effet.
- **Démarrer avec Windows** dans le menu de l'icône : un bandeau signale quand le changement a échoué.
- **Configuration qui est un lien** (vers un dossier de dotfiles) : le guide de disposition et les
  mises à jour de la configuration écrivent dans le fichier vers lequel il mène, au lieu de mettre un
  fichier séparé à sa place.
- **Mise à jour et démarrage avec Windows** : une mise à jour garde le choix fait dans le menu de
  l'icône. Elle revenait à celui coché la dernière fois que le setup avait été lancé à la main : un
  démarrage désactivé revenait.
- **Fond d'écran** : quand aucune nouvelle image n'est disponible (pas de réseau,
  `source = favorites` sans favori), Wixen-Shell réessaie une minute plus tard au lieu de le faire
  sans pause, ce qui occupait le processeur, le disque et le réseau.
- **`dim_behind_floating`** : les fenêtres tuilées ne laissent plus de traînées sous le voile flouté
  pendant que les workspaces glissent, vers un workspace vide ou lui aussi assombri.

### Sécurité

- **Wixen-Shell en administrateur** : la mise à jour téléchargée et le fichier qui crée la tâche de
  démarrage sont écrits dans son dossier d'installation, et non plus dans le dossier temporaire, où
  un programme sans droits administrateur pouvait les remplacer juste avant leur utilisation, et
  obtenir ainsi ces droits.
- Ce que Wixen-Shell écrit dans votre dossier utilisateur (ses réglages, son journal, les pointeurs
  de souris, les fonds d'écran) ne suit plus les liens : un tel programme pouvait en créer un qui
  menait ces écritures, faites en administrateur, vers un fichier protégé.

## [0.6.1] - 2026-12-24

### Ajouté

- **`dim_floating_min_size`** (section `decoration`, 0 à 100, 25 par défaut) : `dim_behind_floating`
  n'assombrit plus rien derrière une fenêtre flottante qui occupe moins de ce pourcentage de son
  écran, comme un appel Teams réduit, laissé là pendant que vous travaillez dans une autre fenêtre.
  0 pour le comportement d'avant.
- **`dim_floating_strength`** (section `decoration`, 0 à 1, 0.25 par défaut) : de combien
  `dim_behind_floating` assombrit. `dim_strength` ne vaut plus que pour `dim_inactive` : si vous
  l'aviez modifié, donnez-lui la même valeur pour garder le même rendu derrière les fenêtres
  flottantes.

### Modifié

- **`dim_behind_floating`** : un seul voile sur tout l'écran, fond d'écran compris, sous la barre,
  le dock et les fenêtres flottantes, au lieu d'un sur chaque fenêtre tuilée. Il ne bouge pas
  pendant que les espaces de travail glissent dessous.
- `dim_blur` et `dim_blur_size` ne valent que pour `dim_behind_floating` : les fenêtres assombries
  par `dim_inactive` ne sont plus floutées.

### Corrigé

- **Fenêtre flottante tenue à la souris pendant que son écran change d'espace de travail** : elle
  suit et garde le focus, comme une fenêtre tuilée. Elle était rangée avec son ancien espace
  pendant que la souris la ramenait : elle clignotait et pouvait finir loin du curseur, même sur un
  autre écran. `dim_behind_floating` assombrit donc aussi l'espace où elle arrive.

## [0.6.0] - 2026-12-24

### Ajouté

- **`active_border_glow`** (section `general`, 0 à 60, 0 par défaut : aucun) : un halo de cette
  largeur autour de la fenêtre active, dans la couleur de sa bordure, qui s'estompe vers
  l'extérieur, quelle que soit la valeur de `active_border` (même 0).
- **Mode focus sur une fenêtre flottante ou épinglée** (`Win+F`, ou son bouton agrandir) : elle
  occupe tout l'espace de travail, comme une fenêtre tuilée qui y serait seule, et reste flottante ;
  aucune autre fenêtre n'est réduite. Déplacée, elle retrouve sa taille d'avant ; redimensionnée,
  elle garde la nouvelle ; un nouveau `Win+F` la remet comme elle était. Elle reste agrandie une
  fois réduite puis restaurée, sur un autre espace de travail et après un redémarrage de
  Wixen-Shell. Une fenêtre non redimensionnable (une boîte de dialogue) est laissée telle quelle.
- **Fond des panneaux** : `panels_blur` (true par défaut), `panels_blur_size` (0 à 100, 16 par
  défaut) et `panels_opacity` (0 à 1, 0.85 par défaut), dans la section `general`, règlent la façon
  dont on voit ce qui est derrière la barre, le dock, le lanceur, la vue des espaces, et leurs
  menus, étiquettes et miniatures. Les sections `bar`, `dock`, `launcher` et `overview` (nouvelle)
  acceptent leurs propres `blur`, `blur_size` et `opacity` (8 et 0.6 pour le dock dans la
  configuration par défaut). Le flou est désormais celui de Wixen-Shell, et non plus l'acrylique de
  Windows, dont la force est fixe : il se règle, et suit en direct ce qui bouge derrière,
  animations comprises.
- **`panels_light_factor`** (section `general`, 0 à 1, 0.8 par défaut) : en mode clair de Windows,
  les opacités des panneaux, leurs surcharges comprises, sont multipliées par lui, pour qu'on voie
  au travers aussi bien qu'en mode sombre. Une opacité de 1 reste opaque.
- **`dim_blur`** (section `decoration`, true par défaut) et `dim_blur_size` (0 à 100, 3 par
  défaut) : les fenêtres assombries par `dim_inactive` ou `dim_behind_floating` sont aussi floutées.

### Modifié

- La barre laisse voir ce qui est derrière elle, comme les autres panneaux : `bar:opacity = 1` pour
  une barre opaque, comme avant.
- En mode clair de Windows, le texte secondaire (la date, par exemple) est plus foncé, plus lisible.
- `launcher:blur = false` et `dock:blur = false` ne les rendent plus opaques : on voit net ce qui est
  derrière. Ajoutez `opacity = 1` pour retrouver l'aspect d'avant. Les étiquettes et les miniatures
  du dock, et la vue des espaces, ne suivent plus ces deux sections, mais `general` et `overview`.
- Quand une fenêtre flottante a le focus, `focus` ne met plus fin au mode focus des fenêtres
  tuilées : il agit sur la flottante. Le module `layout` de la barre bascule toujours le mode des
  fenêtres tuilées.
- **Barre des tâches de Windows** (`Win+B`, `toggletaskbar`) : elle reste affichée jusqu'au `Win+B`
  suivant, au lieu de disparaître dès que la souris passe sur une fenêtre. Pendant ce temps, les
  fenêtres lui laissent sa place et le dock ne s'affiche sur aucun écran. Les fenêtres glissent
  pendant qu'elle entre ou sort, comme lors d'un changement de disposition, et les animations
  passent dessous au lieu de la masquer un instant.

### Corrigé

- **Dock qui clignote quand il est collé aux bords** (`panels_detached = false`) : son fond ne
  devient plus gris uni par endroits, puis de nouveau translucide, au gré de la souris, des fenêtres
  et des espaces de travail. Windows le prenait pour une fenêtre opaque, à cause de ses coins carrés,
  et ne dessinait rien dessous : il n'utilise plus l'acrylique de Windows.
- **Fenêtre flottante quittant le plein écran** : elle retrouve toujours sa taille. Elle pouvait
  être prise pour une fenêtre refusant sa place, et garder la taille de l'écran.
- **Focus après la réduction d'une fenêtre flottante ou épinglée** : la fenêtre flottante juste en
  dessous prend le focus. Il allait à une fenêtre tuilée, parfois sur un autre écran : celle que
  Windows active pendant l'animation, ou la dernière à avoir eu le focus.
- **Fenêtre flottante ou épinglée seule sur son écran** (`follow_mouse`) : elle reprend le focus
  quand la souris revient sur son écran, si elle y était la dernière à l'avoir. Il fallait une
  fenêtre tuilée sous la souris.
- **Carré blanc pendant les animations** : un petit carré blanc n'apparaît plus en haut à gauche de
  l'écran principal pendant le changement d'espace de travail. C'était la fenêtre cachée d'une
  application (faite avec Tauri, par exemple) : Windows ne l'affiche jamais, car rien n'y est
  dessiné, mais l'animation le faisait.
- **Carré blanc derrière une fenêtre déplacée** : il n'apparaît plus là où la fenêtre a été saisie.
  C'était le flou du pointeur (`wixen:pointer_blur`), dessiné dans l'animation alors qu'il avait
  disparu entre-temps ; une infobulle ou un menu fermé pendant une animation pouvait l'être aussi.
- **`Win+B` à presser deux fois pour afficher la barre des tâches de Windows** : une seule suffit.
  Wixen-Shell la croyait encore affichée alors qu'elle avait disparu.

## [0.5.0] - 2026-12-22

### Ajouté

- **Guide de disposition** : une fenêtre pour agencer la barre et le dock, avec un petit schéma
  de l'écran qui suit chaque choix : détachés ou collés aux bords, position et longueur du dock,
  dock toujours visible ou non, et applications non épinglées sur le dock de chaque écran. Rien
  ne change avant *Appliquer*, qui règle ces options dans votre configuration et laisse le reste
  du fichier tel quel, commentaires compris. Il est proposé par la fenêtre de bienvenue, s'affiche
  une fois la fenêtre Nouveautés fermée après une mise à jour depuis la 0.4.0 ou une version
  antérieure, et se trouve dans le menu de l'icône de la zone de notification (*Personnaliser la
  disposition*). Il s'utilise aussi au clavier (flèches, Entrée, Échap).
- **Espaces pleins** : les fenêtres tuilées ne se chevauchent plus quand leurs tailles minimales
  ne laissent plus de place pour une de plus. Une fenêtre qui ne tient pas là où elle devait
  aller (sous la souris, à côté de la fenêtre active) est tuilée là où il y a de la place. S'il
  n'y en a plus, `wixen:overflow` décide : `float` (par défaut), elle flotte au milieu de
  l'écran en attendant de la place, puis se tuile d'elle-même (quand une tuile se ferme, est
  réduite, déplacée ou rendue flottante), sauf si `togglefloating` ou `pin` la garde
  flottante ; `workspace`, elle s'ouvre sur un nouvel espace juste après celui qui est plein. Une
  fenêtre restaurée suit la même règle ; déplacée ou tuilée à la main, elle flotte toujours en
  attendant de la place. Un bandeau signale chaque cas, sur l'écran concerné. Documenté dans la
  configuration par défaut et docs/configuration.md (en, fr).
- **Liens ouverts sur un autre espace** : quand une application active une fenêtre d'un espace
  qui n'est pas affiché (un lien ouvert dans un navigateur), cette fenêtre demande désormais
  l'attention, comme une fenêtre qui clignote : marquée dans la barre, sa miniature dans un coin
  (`wixen:urgent_popup`), un clic dessus ou `focusurgent` (`Win+U`) y mène. L'espace affiché
  reste le même. Pas quand Windows l'active de lui-même (après une fermeture, une réduction), ni
  quand son application ouvre ensuite une nouvelle fenêtre. Documenté dans la configuration par
  défaut et docs/configuration.md (en, fr).
- **Boutons du dock** : `dock:button = Libellé, icône, dispatcher[, arguments]` ajoute un bouton
  au bout du dock, derrière un séparateur, qui lance un dispatcher des raccourcis sur le moniteur
  du dock ; son icône est un code Segoe Fluent Icons ou un fichier (un glyphe en couleur
  d'accent), son libellé s'affiche au survol, et les boutons restent en place pendant que les
  applications non épinglées défilent. La configuration par défaut en a deux : la vue des espaces
  et le lanceur. Documenté dans docs/configuration.md (en, fr).
- **Dock sur un côté** : `dock:position = left` ou `right` place le dock en colonne sur ce côté
  de l'écran (`bottom`, par défaut : comme avant), les noms et les fenêtres de ses icônes à côté
  de lui. Détaché, il est à `gaps` du bord, aligné sur les côtés de la barre, et étendu il va du
  haut au bas des fenêtres ; la barre et la vue des espaces gardent toute la largeur de l'écran,
  et le lanceur reste en son milieu. Il apparaît et disparaît en fondu, d'un bloc, au lieu de
  glisser, et là où un autre moniteur prolonge ce bord, la souris l'appelle en y restant un
  instant (150 ms).
  Documenté dans la configuration par défaut et docs/configuration.md (en, fr).
- **Dock toujours visible** : `dock:always_visible = primary` garde le dock affiché sur le
  moniteur principal, `all` sur chaque moniteur (`off`, par défaut : il apparaît et disparaît
  comme avant). Sa place est alors gardée libre de fenêtres, comme celle de la barre : les
  fenêtres s'arrêtent à `gaps` au-dessus. Il passe hors de vue sous une fenêtre plein écran
  (de Wixen-Shell ou d'une application). Avec `active`, un seul dock suit le focus d'un moniteur
  à l'autre, et sa place avec lui : les fenêtres des deux glissent pour lui faire de la place ou
  la reprendre. Il attend un instant (150 ms), pour ne pas s'arrêter sur un moniteur que la
  souris ne fait que traverser, et reste où il est tant que la souris est dessus.
- **Dock par moniteur** : avec `dock:per_monitor`, un dock n'affiche que les applications non
  épinglées qui ont une fenêtre sur son moniteur (ignoré avec `always_visible = primary`, un
  seul dock).
- **Fenêtres épinglées dans le dock** : les fenêtres épinglées sur tous les espaces (`pin`) ne
  comptent plus dans le dock (marques, applications non épinglées, fenêtres affichées au-dessus
  d'une icône), et « Fermer ses fenêtres » de son menu les épargne, sauf avec
  `dock:pinned_windows = true`.
- **`dock:blur`** (activé par défaut) : le fond translucide (acrylique) du dock, de ses noms et de
  ses miniatures. Ils suivaient `launcher:blur`, qui ne concerne plus que le lanceur et la vue des
  espaces : avec `launcher:blur = false`, ajoutez `dock:blur = false` pour un dock opaque.
  Documenté dans la configuration par défaut et docs/configuration.md (en, fr).
- **Défilement du dock** : les applications non épinglées ne sont plus limitées à 10 ; au-delà
  de la largeur de l'écran, elles défilent à la molette, en fondu là où elles sont coupées, et
  celle qui prend le focus ou demande l'attention vient en vue. Documenté dans la configuration
  par défaut et docs/configuration.md (en, fr).
- **Fonds d'écran depuis GitHub** : `wallpaper:source = github` prend les nouvelles images dans
  des banques de fonds d'écran sur GitHub, tirées au hasard parmi les fichiers JPEG et PNG des
  dépôts listés dans `wallpaper:github` (`owner/repo` ou `owner/repo/dossier`, séparés par des
  virgules ; `dharmx/walls` dans la configuration par défaut). Favoris, images bannies,
  historique et écran de verrouillage marchent comme avec Windows à la une ; l'info-bulle montre
  le fichier, son dossier et son dépôt, et « en savoir plus » l'ouvre sur GitHub.

- **`dim_behind_floating`** (section `decoration`) : tant qu'une fenêtre flottante (ou épinglée)
  a le focus, les fenêtres tuilées de son écran sont assombries (de `dim_strength`), jusqu'à ce
  qu'une fenêtre tuilée reprenne le focus ; elles le restent quand le focus passe d'elle à un
  autre écran. Une boîte de dialogue (« Enregistrer sous », propriétés...) compte comme la
  fenêtre à laquelle elle appartient : au-dessus d'une fenêtre tuilée, elle n'assombrit rien.
  Activé par défaut ; `dim_strength` passe de 0.2 à 0.5 dans la configuration par défaut.
- **Assombrissement en fondu** : les voiles de `dim_inactive` et `dim_behind_floating`
  apparaissent et disparaissent en fondu (aussi vite que la bordure de la fenêtre active) au lieu
  d'apparaître et de partir d'un coup ; quand des fenêtres s'animent (une fenêtre flottante
  restaurée), une fois qu'elles sont arrivées. Les voiles des fenêtres qui quittent l'écran
  (changement d'espace de travail) partent d'un coup, sans flash sur le nouvel espace.

### Modifié

- **Changements d'agencement fluides** : quand la configuration ou le guide d'agencement déplace
  la barre, le dock ou les espaces, la barre et les fenêtres glissent ensemble vers leur nouvelle
  place, en un seul mouvement, et le dock passe en fondu de son ancien aspect au nouveau. La
  barre était recréée, le dock disparaissait, et les fenêtres sautaient jusqu'à trois fois en
  deux secondes.
- **Fondus des petites fenêtres** : les panneaux de la barre (son, réseau, lecteur, utilisateur)
  et les noms affichés au survol (dock, barre) apparaissent et disparaissent en fondu, et le
  lanceur se ferme en fondu. Le clavier revient aussitôt à la fenêtre qui l'avait, et d'une icône
  à l'autre le nom change toujours immédiatement.
- **Les fenêtres tuilées se déplacent et se redimensionnent de nouveau par leur barre de titre
  et leurs bords**, comme avec les raccourcis souris : déplacée, une fenêtre sort du tuilage, les
  autres comblent sa place, et elle se pose là où elle est lâchée (l'aperçu montre où) ;
  redimensionnée, ses voisines suivent, et le bord ne va pas au-delà de leurs tailles
  minimales ; au relâchement, toutes restent telles qu'affichées, sans rebond. Contrairement à
  `Win+glisser gauche`, une fenêtre garde sa taille pendant le déplacement. Échap remet tout en
  place.
- **Bordure active** : avec `general:active_border` au-dessus de 1, la bordure Windows de la
  fenêtre active est désormais elle aussi dans la couleur d'accent (nuancée par
  `active_border_accent`), à l'intérieur de la bordure plus épaisse de Wixen-Shell, au lieu du gris.
- **Plantages dans le journal** : une panique est désormais écrite dans `wixen-shell.log` (avec
  l'endroit où elle s'est produite), pas seulement dans la console qu'une session lancée à
  l'ouverture de session n'a pas.
- **Espaces et panneaux** : `general:gaps` (10 par défaut) remplace `gaps_in` et `gaps_out` :
  c'est l'espace avec les bords de l'écran, et entre deux fenêtres (la moitié de chaque côté
  d'une fenêtre). `general:panels_detached` (actif par défaut) fait flotter la barre et le dock
  à distance des bords de l'écran, coins arrondis : la barre à la moitié de `gaps` du haut et à
  `gaps` des côtés, le dock à la moitié de `gaps` du bas. Désactivé, ils sont collés aux bords,
  coins carrés. Remplace `bar:margin`. `dock:extend` (désactivé par défaut) étend le dock sur
  toute la largeur de l'écran (moins `gaps` sur ses côtés en mode détaché), les applications
  (épinglées, puis les autres) à gauche et les boutons à droite ; collé, le dock est
  toujours étendu. `gaps_in`, `gaps_out` et `bar:margin` sont désormais des options inconnues :
  remplacez-les dans votre configuration. Documenté dans la configuration par défaut et
  docs/configuration.md (en, fr).
- **Journal précédent conservé** : à chaque démarrage, le journal de la session précédente est
  gardé sous `%APPDATA%\Wixen-Shell\wixen-shell.prev.log`, pour qu'un gel ou un plantage reste
  analysable après le redémarrage de Wixen-Shell.

### Corrigé

- **Fonds acryliques** : le dock n'était jamais translucide, et le lanceur seulement une fois sa
  taille changée (une recherche saisie) : Windows peint en gris uni l'acrylique d'une fenêtre qui
  n'a pas le focus quand elle s'affiche. Tous deux le sont désormais dès le début. Les noms, les
  miniatures et les panneaux de la barre s'affichent de la même façon. La vue des espaces restait
  grise elle aussi : elle est maintenant translucide, ses coins légèrement arrondis (carrés,
  Windows peut ne rien dessiner derrière elle).
- **Fondus des miniatures du dock et du lanceur** : la fenêtre entière passe en fondu, fond
  acrylique compris. Le fond apparaissait et disparaissait d'un coup, seul son contenu était en
  fondu.
- **Fenêtres déplacées sur la barre et le dock** : une fenêtre ou un espace déplacé à la souris
  passe désormais par-dessus, dès la prise et jusqu'au lâcher. Une fenêtre tuilée passait dessous
  pendant une seconde, puis dessus ; une flottante, ou un espace, toujours dessous.
- **Onglets de navigateur détachés** : un onglet ne pouvait plus être sorti d'une fenêtre
  tuilée de Brave, Chrome ou Edge (ni une fenêtre à un onglet déposée sur une autre) : la
  nouvelle fenêtre était tuilée aussitôt, et son déplacement annulé comme celui d'une barre de
  titre. Elle suit désormais la souris et se pose là où elle est lâchée, comme toute fenêtre
  déplacée par sa barre de titre (en mode `focus` : tuilée comme une nouvelle fenêtre une fois
  lâchée).
- **Nouvelles fenêtres sur l'espace précédent** : une nouvelle fenêtre d'une application lancée
  quelques secondes plus tôt (un terminal, dont les fenêtres partagent un processus) s'ouvrait
  sur l'espace de ses autres fenêtres au lieu de celui affiché. Seule la fenêtre d'une autre
  application l'y suit désormais.
- **Coins des fenêtres assombries** : le voile de `dim_inactive` a maintenant les coins arrondis
  de la fenêtre qu'il couvre, au lieu de coins carrés qui les dépassaient.

## [0.4.0] - 2026-12-18

### Ajouté

- **Partage d'écran** avec un autre utilisateur de Wixen-Shell du réseau local. Dans le lanceur,
  `&` liste les utilisateurs repérés (nom, ordinateur, adresse IP ; on peut aussi taper une
  adresse IP) et `:` propose *Partager mon écran*. La personne choisie doit accepter, puis voit
  votre moniteur, pointeur de la souris compris, dans une fenêtre que Wixen-Shell range comme les
  autres ; la fermer arrête le partage. Le nouveau module de barre `share` (dans la configuration
  par défaut) indique avec qui vous partagez, et un clic dessus l'arrête ; tout comme *Arrêter le
  partage* dans le lanceur (`&` ou `:`) et dans le menu de l'icône de la zone de notification.
  `wixen:share_fps` (15 par défaut, de 1 à 30) fixe le nombre maximal d'images envoyées par seconde.
  Seulement sur les réseaux privés et de domaine (port 52770, autorisé dans le pare-feu Windows
  par l'installateur pour ces réseaux) ; non chiffré.
- **`active_border`** (section `general`, 3 par défaut) : comment se distingue la fenêtre active.
  Toutes les fenêtres gardent la bordure 1 px de Windows, dans la couleur inactive tant que
  Wixen-Shell tourne (ses couleurs reviennent à la sortie) ; 0 n'affiche rien d'autre, 1 cette
  bordure dans la couleur d'accent sur la fenêtre active, et au-dessus de 1 une bordure plus
  épaisse que Wixen-Shell dessine autour d'elle dans la couleur d'accent, avec ses coins
  arrondis, qui suit sa fenêtre pendant les animations de fenêtres et se masque dans l'aperçu et
  pour une fenêtre agrandie ou plein écran (sans `decoration:rounding`, les fenêtres prennent les
  coins arrondis de Windows 11). Les deux apparaissent en fondu rapide sur la fenêtre suivante
  quand le focus change. `active_border_accent = dark | normal | light` (par défaut `normal`,
  `light` dans la configuration par défaut) prend la couleur d'accent une nuance plus sombre ou
  plus claire (les nuances de Windows).
- **`pointer_blur`** (section `wixen`, activé par défaut) : un flou de mouvement pour le
  pointeur, des copies de votre propre pointeur qui s'estompent le long de son trajet quand il
  va vite, et quand Wixen-Shell le déplace sur une fenêtre (`warp_cursor`), les copies assez
  proches sur ce long saut aussi pour se fondre en une traînée floue ; en pause quand une application plein écran est au premier plan ;
  `pointer_blur_sensitivity = low | medium | high` (par défaut `medium`) règle à partir de
  quelle vitesse il apparaît. D'après le mod Windhawk Pointer Afterimage Motion Blur (Unlicense).
- **`minimized_previews`** (section `wixen`) : où s'affichent les images des fenêtres réduites
  d'un espace vide, `top` (par défaut), `center` ou `bottom` (au-dessus du dock). Elles étaient
  au milieu.
- **Menus de dossier** : `folder = chemin` dans un menu de la barre ajoute les fichiers d'un
  dossier, qui s'ouvrent comme depuis l'Explorateur (un script PowerShell s'exécute, dans une
  fenêtre PowerShell laissée ouverte), et ses sous-dossiers en sous-menus, lus à l'ouverture du
  menu ; sous lui, `extensions = yes` affiche les extensions des fichiers et
  `sort = name | date | type` les trie et `exclude = *.ps1, Archives` masque des noms. Le titre
  du menu est libre.
- **Sous-menus** : un bloc `submenu { title = ... }` dans un menu de la barre est un sous-menu,
  qui contient des entrées, des dossiers et d'autres sous-menus ; `icon =` juste sous son titre
  lui donne une icône (sans elle : le glyphe menu, ☰).

### Modifié

- **Bordures des fenêtres** : `general:border` et `animation = border` disparaissent (laissés
  dans une configuration, ils sont ignorés) : la bordure de Windows est toujours affichée, sa
  couleur réglée par `active_border`. `accent_title_bars` ne colore plus que les barres de titre.
- **Menus de la barre** : un clic droit sur la barre, là où il ne fait rien d'autre, fait
  basculer la section `menus` sur les menus et la ramène, au lieu de la molette ; la molette
  change de nouveau d'espace de travail partout sur la barre. Les modules qui ont leur propre
  clic droit le gardent.
- **Dock** : un clic sur une application épinglée ouvre de nouveau une nouvelle fenêtre (une
  application à instance unique affiche sa fenêtre), même si elle en a déjà. La vue de ses
  fenêtres reste sur `Mod+A`, et sur un clic pour les applications non épinglées.

### Corrigé

- **Réduire une fenêtre qui se réactive au passage** (Teams) : la fenêtre du dessous garde le
  focus pour Wixen-Shell aussi (sa bordure, le titre de la barre), comme c'était déjà le cas pour
  Windows.
- **Fermer une fenêtre réduite** depuis l'aperçu, le dock ou la barre : quand son application
  la masque à la place (Teams, Arke : fermée dans la zone de notification), son cadre vide ne
  reste plus dans l'aperçu ni au-dessus de l'icône du dock.
- **Vue du dock** : fermer la dernière fenêtre d'une application non épinglée (Arke...) ne
  laisse plus sa carte vide dans la vue.
- **Fermer depuis le dock ou l'aperçu** : la carte de la fenêtre part tout de suite, au lieu de
  montrer la fenêtre pendant que son application la ferme (Teams clignotait en blanc, ou avec
  son icône). La vue du dock reste ouverte quand l'application active ensuite une autre de ses
  fenêtres (Arke).

## [0.3.0] - 2026-12-15

### Ajouté

- **Vérifier les mises à jour** dans le menu de l'icône de la zone de notification : cherche
  une nouvelle version tout de suite, même avec `update_check = false`, et le dit quand
  Wixen-Shell est à jour ou que la vérification n'a pas pu se faire.
- **Fenêtres réduites sur un espace vide** : un espace affiché sans fenêtre à l'écran, gardé
  seulement par des fenêtres réduites, montre de petites images de celles-ci (sauf les fenêtres
  épinglées) au milieu de son bureau, pour rappel. Un clic restaure la fenêtre ; son bouton de
  fermeture (sur l'image survolée) ou un clic du milieu la ferme. Les images sont juste
  au-dessus du fond d'écran, sous toutes les fenêtres.
- **Règle de fenêtre `maximize`** : le bouton agrandir des fenêtres qu'elle désigne est celui de
  leur application, au lieu du mode `focus`. La configuration par défaut la donne au Bureau à
  distance, dont le bouton agrandir est son plein écran (comme Ctrl+Alt+Pause) : le mode focus de
  Wixen-Shell et le plein écran du Bureau à distance y répondaient tous les deux, et la fenêtre
  se réduisait ou passait en plein écran selon lequel arrivait le premier.
- **Modules de la barre par écran** : des blocs `primary { }` et `secondary { }` dans `bar`
  donnent à la barre de l'écran principal et à celles des autres écrans leurs propres
  `modules_left`, `modules_center` et `modules_right` ; une liste qu'ils ne donnent pas est celle
  de `bar`. Les barres des autres écrans ne laissent plus de côté `tray`, `network`, `volume`,
  `notifications`, `media`, `user` et `wallpaper` : sans ces blocs, toutes les barres ont les
  mêmes modules. Quand la barre de l'écran principal et celles des autres écrans ont toutes
  `media`, il ne s'affiche que sur la barre de l'écran actif, et passe de barre en barre avec
  lui.

### Modifié

- **Barre par défaut** : le titre de la fenêtre à gauche, l'heure, la date, le média et les menus
  au centre ; les barres des autres écrans laissent de côté les modules système (bloc
  `secondary`), et le média suit l'écran actif.
- **Nouveau logo et nouvelle icône** : les fenêtres de bienvenue, Nouveautés et À propos et le
  README montrent le nouveau logo (`assets/wixen-header.svg`) ; l'icône de l'application est
  tirée de `assets/wixen-ico.svg`, dessinée pour les petites tailles.
- **La barre glisse** : elle descend du haut de l'écran au démarrage de Wixen-Shell et en
  quittant le mode classique, et remonte pour laisser la place à une fenêtre en plein écran puis
  redescend après elle, comme le dock depuis le bas. Elle ne disparaît et ne réapparaît plus d'un
  coup.
- **Bureau à distance tuilé par défaut** : la configuration par défaut ne le fait plus flotter
  ni le centre, maintenant que son plein écran et sa taille maximale sont gérés ; il garde sa
  règle `maximize`.
- **Mettre à jour ma config** : après une mise à jour qui modifie la configuration par défaut, la
  fenêtre Nouveautés propose, à côté de **Remplacer ma config**, un bouton qui fusionne ces
  changements dans la vôtre en gardant ce que vous avez modifié ; une ligne sous les notes dit ce
  que fait chacun. Wixen-Shell garde désormais la configuration par défaut dont la vôtre est
  partie (`wixen-shell.conf.base`) et compare les trois ; là où vous et la nouvelle configuration
  par défaut avez modifié la même ligne, la vôtre reste et celle par défaut la suit en commentaire
  (`# Wixen-Shell <version> : ...`). Votre ancienne configuration
  est toujours gardée en copie `.bak`. Une configuration d'une version précédente n'a pas encore
  de base : seul **Remplacer ma config** est proposé une fois, la mise à jour suivante fusionne.
  Sans changement de la configuration par défaut, aucun des deux.

### Supprimé

- **La règle de fenêtre `notitle`** : Wixen-Shell ne retire plus la barre de titre et le cadre
  de redimensionnement d'une fenêtre. Le Bureau à distance retrouve sa barre de titre. Une
  règle `notitle` restée dans votre configuration est signalée comme une erreur et ignorée.

### Corrigé

- **Les fenêtres réduites d'un espace vide restent avec une fenêtre épinglée** : restaurer une
  fenêtre épinglée ne fait plus disparaître les images des fenêtres réduites, avec un flash
  blanc ; une fenêtre épinglée suit tous les espaces et ne remplit pas celui-ci.
- **Le module `title` suit l'alignement de sa section** : pendant que le titre d'une fenêtre
  laisse place en fondu à celui de la suivante, les deux sont alignés à gauche dans
  `modules_left`, à droite dans `modules_right` et centrés dans `modules_center` ; ils étaient
  toujours centrés, et un titre plus court sautait contre son bord une fois l'autre disparu.
- **Une fenêtre réduite restaurée à une autre taille** (la seule restante de son espace, par
  exemple) revient à sa taille d'avant la réduction puis est redimensionnée à sa place : Arke
  dessinait son contenu à son ancienne taille dans le coin de la fenêtre restaurée.
- **Les fenêtres flottantes réduites gardent leur place d'un redémarrage à l'autre** : une
  fenêtre flottante réduite (une fenêtre épinglée) ne suivait pas l'aire de travail de son
  écran, comme quand la barre réserve sa place au démarrage : restaurée, elle revenait plus
  haut de la hauteur de la barre à chaque redémarrage.
- **Nouvelle fenêtre depuis le dock sur le bureau courant** : une application qui ramène sa
  dernière fenêtre au premier plan avant d'ouvrir la nouvelle (Brave), lancée avec « + » dans
  sa vue ou « Nouvelle fenêtre », n'emmène plus sur le bureau de cette fenêtre, où la nouvelle
  s'ouvrait aussi, et n'est plus prise pour une application à instance unique. Une application
  qui ne fait que ramener sa fenêtre y est toujours suivie, un instant plus tard.
- **Fenêtre réduite affichée depuis son alerte ou l'aperçu du dock** : un clic sur la miniature
  d'une fenêtre réduite (alerte, aperçu au-dessus d'une icône du dock) la restaure comme son
  icône dans la barre, avec son animation, là où est son icône. Une fenêtre épinglée réduite sur
  un autre écran revenait sur l'écran actif, mais le curseur partait sur l'autre écran, là où
  elle était affichée en dernier.
- **Boutons de la barre de titre tels qu'ils sont dessinés** : un clic sur le bouton réduire,
  agrandir ou fermer d'une fenêtre est pris d'après les boutons que Windows dessine, pour les
  fenêtres à la barre de titre standard. Le Bureau à distance annonce des boutons plus étroits
  que dessinés : un clic sur la moitié gauche de son bouton agrandir le réduisait.
- **Les fenêtres possédées suivent un bureau ou une fenêtre plein écran déplacés** : les
  fenêtres que possèdent les fenêtres d'un bureau déplacé, ou une fenêtre plein écran déplacée,
  et que Wixen-Shell ne gère pas (la barre de connexion du Bureau à distance en plein écran) sont
  rangées pendant le glisser, puis remises près de leur propriétaire à sa nouvelle place. Une
  fenêtre passée d'elle-même en plein écran le reste là où elle est déposée (Bureau à distance :
  sa barre de connexion descendait de la hauteur de la barre à chaque déplacement).
- **Glisser une fenêtre qui refuse sa taille** : son image suit le curseur à la taille demandée,
  au lieu de rester là où est la fenêtre (un navigateur en plein écran, qui garde son écran
  jusqu'au relâché, ne bougeait pas et sautait à la fin). L'image d'une fenêtre en plein écran
  reste affichée jusqu'au relâché, au lieu de disparaître après l'animation de réduction, sur
  tous les écrans (emmenée sur un autre écran, elle était coupée au bord du sien). La barre
  s'affiche pendant ce temps, même par-dessus la fenêtre en plein écran.
- **Sortie de son propre plein écran sur un autre écran** : une fenêtre passée d'elle-même en
  plein écran et déplacée sur un autre écran rejoint sa place depuis l'écran qu'elle couvrait,
  au lieu de partir de son ancienne place sur le premier.
- **Les fenêtres passées d'elles-mêmes en plein écran partent avec leur bureau** : elles sont
  rangées hors écran sans leur demander leur avis (un navigateur en plein écran le refusait et
  restait sur tous les bureaux de son écran). Une fenêtre rangée qui revient d'elle-même sur un
  écran est rangée de nouveau (un navigateur en plein écran, perdant le focus hors écran, passait
  en plein écran sur l'écran principal). Une fenêtre en plein écran qui part avec son bureau
  perd d'abord le focus, encore sur son écran.
- **Fenêtres qui passent elles-mêmes en plein écran** (Bureau à distance, le F11 d'un
  navigateur, un jeu sans bordure) : une fenêtre qui retire sa barre de titre et son cadre pour
  passer en plein écran est désormais en plein écran sur son bureau pour Wixen-Shell aussi, sur
  tout son écran par-dessus la barre, et part avec son bureau ; quand elle retrouve sa barre de
  titre, elle reprend sa place. Une fenêtre ouverte en plein écran (le mode plein écran du Bureau
  à distance) est désormais gérée : elle était laissée de côté, visible sur tous les bureaux de
  son écran et sous la barre et le dock. Les fenêtres qu'elle possède et que Wixen-Shell ne gère
  pas (la barre de connexion du Bureau à distance) partent désormais avec son bureau et
  reviennent avec lui, même affichées ou remises à l'écran entre-temps.
- **Fenêtres tuilées qui ont une taille maximale** (Bureau à distance : la taille de sa
  session) : pendant un redimensionnement des fenêtres tuilées à la souris, une telle fenêtre
  reste désormais dans sa taille maximale. Elle occupait toute sa tuile jusqu'au relâché du
  bouton, puis se réduisait. Déplacée à la souris (réduite pendant le glisser), ou mise dans une
  tuile plus grande, elle retourne désormais à sa place : affiché plus petit que sa session, le
  Bureau à distance compte ses barres de défilement dans sa taille maximale, refusait cette
  taille et restait là où il avait été lâché. Dans une tuile plus étroite que sa session, il est
  désormais plus haut de l'épaisseur de sa barre de défilement horizontale, pour qu'une barre
  verticale n'apparaisse pas. S'il garde une autre taille que celle demandée, il est désormais
  centré sur sa place à cette taille, au lieu de rester là où il a été lâché.
- **`cyclefloating` sur un Win + clic** : il tourne désormais la pile comme au clavier, quelle que
  soit la carte cliquée. Un clic sur une fenêtre flottante qui n'avait pas le focus la mettait
  dessus pour aussitôt la renvoyer dessous, et elle revenait dessus une fois l'animation finie.
- **Fenêtres flottantes qui se placent ou se dimensionnent elles-mêmes** : une fenêtre flottante
  qui se déplace ou se redimensionne d'elle-même après son ouverture (la boîte d'identification de
  Sécurité Windows, qui s'ajuste à son contenu), ou qui garde sa taille quoi que Wixen-Shell
  demande, est désormais laissée où elle est. Elle jouait une animation vers son ancien cadre,
  défaite à la fin, chaque fois qu'une fenêtre bougeait, qu'un workspace changeait ou que le focus
  passait à un autre moniteur. Wixen-Shell la suit désormais dès qu'elle change : avec la règle
  `center`, elle est recentrée à sa nouvelle taille (Bureau à distance qui affiche ses options), et
  elle garde cette taille quand son workspace est de nouveau affiché, au lieu de revenir à
  l'ancienne.
- **`resizewindow` sur une fenêtre de taille fixe** : Win + glisser avec le bouton droit ne
  redimensionne plus une fenêtre flottante sans bordure de redimensionnement (une boîte de
  dialogue), que Windows ne laisse pas redimensionner non plus. Son image changeait de taille
  pendant le glisser, et la fenêtre revenait à sa propre taille à la fin.

## [0.2.2] - 2026-12-13

### Modifié

- **Installeur** : l'éditeur affiché dans Paramètres Windows > Applications > Applications
  installées est désormais Wixen-Shell.
- **Versions** : chaque version donne maintenant le SHA-256 du setup, et une attestation GitHub
  permet de vérifier qu'il a été construit à partir de ce dépôt :
  `gh attestation verify Wixen-Shell-Setup-<version>.exe -R wixen-shell/wixen-shell`.

## [0.2.1] - 2026-12-11

### Modifié

- **Configuration par défaut** : les fenêtres de Teams ne sont plus centrées (la règle
  `windowrule = center, class:^(ms-teams)$` est retirée) ; elles restent épinglées.

## [0.2.0] - 2026-12-11

### Ajouté

- **Fonds d'écran** : la nouvelle section `wallpaper` affiche les images de Windows à la une
  comme vous le voulez, la même sur tous les écrans : la suivante à la demande et à intervalle
  régulier (`interval = daily`, `weekly` : au changement de date ou de
  semaine ; ou une durée comme `2h`, `45m`), retour dans l'historique, favoris (`source = favorites` n'affiche
  qu'eux), images à ne plus jamais afficher, et la même image sur l'écran de verrouillage
  (`lock_screen`). Les images s'enchaînent en fondu, et la suivante est téléchargée d'avance. Le nouveau module de barre
  `wallpaper` l'affiche (info-bulle : ce que montre l'image ; clic suivante, clic du milieu
  favori, clic droit un menu), le nouveau dispatcher `wallpaper` (`next`, `prev`, `favorite`,
  `ban`, `info`, `pause`, `folder`) fait de même depuis un raccourci, un menu ou `wxm`, et le
  nouveau préfixe `*` du lanceur liste les favoris en miniatures (Entrée en affiche un). Activé dans la configuration par défaut (le module
  avant l'horloge) ; une configuration sans la section le laisse désactivé (`enabled = true`
  pour l'activer). Activé, il remplace la fonction Windows à la une de Windows. Les images sont gardées dans
  `%APPDATA%\Wixen-Shell\wallpapers`.
- **Pointeurs Breeze** : les pointeurs de la souris sont ceux de Breeze (KDE) pendant que
  Wixen-Shell tourne, les pointeurs d'attente animés ; les pointeurs de Windows reviennent à la
  sortie (`breeze_cursor = false` dans la section `wixen` garde ceux de Windows). `breeze_accent_cursor` (activé par défaut) leur donne un contour à la
  couleur d'accent de Windows, et `breeze_theme_cursor` choisit les clairs ou les sombres
  (`auto` : clairs quand Windows est en mode clair). Ils suivent la couleur d'accent et le mode
  quand ils changent. Les pointeurs sont ceux de KDE, sous LGPL 3.0 ou ultérieure
  (`assets/cursors/COPYING-ICONS`).
- **Couleur d'accent** : pendant que Wixen-Shell tourne, la couleur d'accent de Windows est tirée
  du fond d'écran et affichée sur les barres de titre et les bordures des fenêtres
  (`auto_accent_color` et `accent_title_bars` dans la section `wixen`, activés par défaut). Les
  réglages de Windows reviennent à la sortie, y compris une couleur choisie à la main. Activée
  alors qu'une couleur était choisie à la main, la couleur automatique apparaît au prochain
  changement de fond d'écran.
- **Menus de la barre** : la molette vers le bas sur la barre fait basculer la section qui
  contient le nouveau module `menus` (le centre par défaut) sur une rangée de menus, les autres
  sections restant affichées : par défaut Système, Réseau, Sécurité et Outils, les consoles
  d'administration et les paramètres de Windows. La molette vers le haut la ramène, de même que
  quitter la barre quelques secondes. Un clic sur un titre ouvre son menu ; un menu ouvert,
  survoler un autre titre ouvre celui-ci, comme dans une barre de menus. Chaque entrée lance un
  dispatcher, comme un raccourci, et affiche sa touche et l'icône du programme qu'elle lance, ou
  celle que donne une ligne `icon =` sous elle (un glyphe Segoe Fluent Icons par son code, ou
  l'icône d'un fichier). Installé en français, les menus par défaut sont en français. Les menus sont dans la nouvelle section
  `menubar` ; la molette sur les pastilles des espaces change toujours d'espace de travail.
  Copiez la section `menubar` de la configuration par défaut dans la vôtre et ajoutez `menus` à
  l'une de vos lignes `modules_*` pour les avoir.
- **Mises à jour** : une fois par jour, Wixen-Shell cherche une nouvelle version sur GitHub et
  la propose avec ses changements ; **Installer** la télécharge et l'installe, puis
  Wixen-Shell redémarre. `update_check = false` dans la section `wixen` la désactive.
- **Barre** : un module `user` affiche la photo de votre compte dans un rond. Son panneau
  montre votre nom, votre compte et s'il est administrateur, et permet de verrouiller, mettre
  en veille, fermer la session, redémarrer ou éteindre ; un clic du milieu verrouille, un clic
  droit ouvre les paramètres du compte. Il est au bout à droite de la configuration par défaut ;
  ajoutez `user` à l'une de vos lignes `modules_*` pour l'avoir.
- **Documentation** : le README est réécrit (installation, configuration, mises à jour) et a
  une version française, dans `docs/fr` avec ce journal des modifications.

### Modifié

- **Langue** : l'installation garde la langue choisie ; la configuration que Wixen-Shell écrit à
  son premier démarrage, ou avec **Remplacer ma configuration**, a ses menus dans cette langue et
  `language` réglé sur elle (`en` ou `fr`) au lieu de `auto`.
- **Les fenêtres en mosaïque se déplacent et se redimensionnent uniquement avec les raccourcis
  souris** (`Win+glisser gauche`, `Win+glisser droit`) : faire glisser leur barre de titre ou leur
  bord ne fait plus rien. Les fenêtres flottantes se déplacent et se redimensionnent toujours
  comme dans Windows.
- **Le pointeur pendant un glisser avec les raccourcis souris** : le pointeur de déplacement
  quand une fenêtre ou un espace de travail est déplacé, le pointeur de redimensionnement du coin
  saisi quand une fenêtre est redimensionnée.
- **La barre des tâches de Windows est toujours masquée** pendant que Wixen-Shell tourne :
  `hide_taskbar`, `taskbar_per_workspace` et `taskbar_where_window_open` disparaissent (laissées
  dans une configuration, elles sont ignorées : les lignes peuvent être supprimées). `Win+B`
  l'affiche toujours un instant.
- **Nouveautés et À propos** : leur texte s'affiche comme du Markdown rendu : le code en police
  à chasse fixe sur fond gris, les liens en couleur d'accent, le titre de chaque version
  souligné d'un trait.
- **À propos** (anciennement Présentation dans le menu de l'icône) : réécrit d'après le README,
  avec la version en bas. Au premier lancement, la fenêtre s'intitule toujours Bienvenue.
- **Configuration par défaut** : flottant / épinglé sur `Win+C` / `Win+Maj+C` (au lieu de
  `Win+S` / `Win+Maj+S`) ; faire tourner la pile des fenêtres flottantes passe sur
  `Win+clic gauche` / `Win+Maj+clic gauche` (au lieu de `Win+C` / `Win+Maj+C`), et
  `Win+clic gauche` n'épingle plus. Les configurations existantes gardent leurs raccourcis.

### Corrigé

- **Icône de la zone de notification** : quand Wixen-Shell démarre avec Windows, son icône est
  dans la barre, et non plus dans la barre des tâches de l'Explorateur.
- **Fenêtres d'un espace caché** : si le fond d'écran ou la couleur d'accent changeait pendant
  qu'elles étaient cachées, certaines (applications Electron comme Claude) revenaient quelques
  pixels trop petites de chaque côté.

## [0.1.0] - 2026-12-09

La première version numérotée. Votre configuration demande sans doute des retouches : voir
**Modifié**, ou laissez le bouton **Remplacer ma configuration** de la fenêtre Nouveautés
mettre en place la nouvelle configuration par défaut.

### Ajouté

- **Installateur** : Wixen-Shell-Setup installe Wixen-Shell pour tous les utilisateurs de
  l'ordinateur, peut le lancer au démarrage de Windows en administrateur, met à jour une version
  installée sur place et fournit un programme de désinstallation. Votre configuration est
  conservée.
- **Bienvenue** : une fenêtre au premier lancement présente Wixen-Shell, les raccourcis
  essentiels tels que votre configuration les définit, et l'emplacement de la configuration. Le
  menu de la zone de notification la réaffiche.
- **Nouveautés** : une fenêtre affichée au premier lancement d'une nouvelle version et depuis
  le menu de la zone de notification. Après une mise à jour, son bouton « Remplacer ma
  configuration » met en place la nouvelle configuration par défaut ; la vôtre est gardée à
  côté, en copie `.bak`.
- **Version** en première ligne du menu de la zone de notification et dans l'info-bulle de son
  icône.
- **Instantanés** : `Win+Maj+F1` à `F4` mémorisent l'espace de travail affiché sur chaque écran
  et l'écran actif, `Win+F1` à `F4` les réaffichent tous (un espace fermé depuis est ignoré :
  son écran garde ce qu'il affiche). Les instantanés survivent à un redémarrage.
- **Module d'instantanés** dans la barre : un carré par instantané, en couleur d'accent tant que
  ses espaces sont affichés ; un clic le rappelle, un clic droit l'oublie.
- **Module de disposition** dans la barre : une icône indique si l'espace affiché est en
  mosaïque ou en mode focus ; un clic bascule le mode focus. Son info-bulle donne le nombre de
  fenêtres que le mode focus garde réduites.
- **Règles de fenêtres par défaut** : Outil Capture d'écran, Gestionnaire des tâches et Teams
  sont épinglés (Teams centré) ; Bureau à distance est flottant, centré et sans barre de titre.

### Modifié

- **Configuration, espaces de travail et écrans** : ils ne se désignent plus par numéro.
  `workspace`, `movetoworkspace`, `focusmonitor` et les règles de fenêtres `workspace` et
  `monitor` prennent `+1` / `-1`, `e+1` / `e-1`, `previous` ou `empty` (`m+1` devient `+1`).
- **Configuration, options déplacées dans la section `wixen`** : `follow_mouse = true | false`,
  `warp_cursor` (remplace `cursor:no_warps`, dans l'autre sens), `focus_on_activate`,
  `drag_threshold` et `scroll_event_delay`. Les sections `input`, `cursor` et `misc`
  disparaissent.
- **Configuration, écriture** : `windowrule` seulement (plus de `windowrulev2`) ; boutons de
  souris `mouse:left` / `mouse:right` (plus de `mouse:272` / `mouse:273`) ; touches `pageup` /
  `pagedown` ; durées d'animation en millisecondes (`4.79` devient `479`) ; le préfixe des
  raccourcis dans le lanceur s'écrit `##` (un `#` seul commence un commentaire).
- **Configuration, erreurs** : une option, un mot-clé, un indicateur de raccourci, une animation
  ou un style d'animation que Wixen-Shell ne gère pas est signalé comme une erreur au lieu
  d'être ignoré.
- **Configuration par défaut** : flottant / épinglé sur `Win+S` / `Win+Maj+S` (au lieu de
  `Win+V` / `Win+Maj+V`) ; `Win+Maj+1` à `0` (envoyer la fenêtre sur l'espace N) disparaissent,
  `Win+Maj+PgPréc` / `Win+Maj+PgSuiv` l'envoient sur l'espace précédent / suivant. La barre
  montre à gauche les espaces, la disposition, les instantanés et le média, au centre le titre
  de la fenêtre, et à droite les fenêtres réduites, l'utilisation du système, les icônes de la
  zone de notification, le réseau, le volume, les notifications et l'horloge.
- **`wxm`** : `wxm windows` remplace `wxm clients` ; les champs JSON sont en snake_case
  (`hwnd`, `index`, `work_area`...).
- **Fenêtres centrées** (règle de fenêtre `center`) : elles restent centrées. Déposées n'importe
  où (sur un autre écran compris), envoyées sur un autre espace ou redimensionnées, elles
  reviennent au centre de leur écran. Redimensionnées à la souris, les deux bords bougent.
- **Redémarrage et mode Windows classique** : tout l'état revient, fenêtres réduites comprises :
  en mosaïque ou flottantes, épinglées, la position flottante, la disposition de chaque espace,
  sa fenêtre en plein écran et le mode focus.

### Corrigé

- **Démarrer, recherche et centre de notifications** : un clic dedans n'atteint plus la fenêtre
  située dessous (« Tout effacer » fermait la fenêtre sous le bouton).
- **Fenêtres réduites au démarrage** : restaurées plus tard, elles ne reviennent plus décalées
  (leurs bordures invisibles comptées deux fois) ni sur un autre écran que celui de leur espace.
