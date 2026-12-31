<p align="center">
  <img src="../../assets/wixen-header.svg" alt="Logo de Wixen-Shell" width="160">
</p>

<h1 align="center">Wixen-Shell</h1>

<p align="center">
  Un shell de bureau et un gestionnaire de fenêtres en mosaïque dynamique pour Windows 11, écrit en Rust.<br>
  Un vrai bureau, dans l'esprit des bureaux Linux.
</p>

<p align="center">
  <a href="https://github.com/wixen-shell/wixen-shell/releases/latest"><img src="https://img.shields.io/github/v/release/wixen-shell/wixen-shell" alt="Dernière version"></a>
  <a href="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml"><img src="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="Licence : GPL-3.0-or-later"></a>
</p>

<p align="center"><a href="../../README.md">English</a> · <b>Français</b></p>

<p align="center">
  <a href="https://www.youtube.com/watch?v=RYWL_NCNMMA"><img src="https://img.youtube.com/vi/RYWL_NCNMMA/maxresdefault.jpg" alt="Wixen-Shell demo video" width="720"></a>
  <br>
  <a href="https://www.youtube.com/watch?v=RYWL_NCNMMA">Voir la démo sur YouTube</a>
</p>

---

Wixen-Shell apporte à Windows 11 le genre de bureau que les utilisateurs de Linux se composent
eux-mêmes. Tout part de la mosaïque : vos fenêtres se rangent d'elles-mêmes, côte à côte, à
mesure que vous les ouvrez et les fermez ; plus besoin de les déplacer, de les redimensionner
ou de chercher celle qui s'est cachée derrière les autres. Tout se pilote au clavier, et la
souris reste là quand vous en avez envie.

Autour, tout le reste du bureau : une barre sur chaque écran, un lanceur sur la touche `Win`,
un dock et une vue d'ensemble de vos espaces de travail.

Et tout bouge avec fluidité, à la fréquence de votre écran.

Tout se règle dans un seul fichier texte, pris en compte dès que vous l'enregistrez. Et quand
vous quittez Wixen-Shell, Windows retrouve exactement l'état où il était.

> Wixen-Shell est un projet indépendant, ni affilié à Microsoft ni approuvé par Microsoft.

## Ce qu'il sait faire

**La mosaïque.** Les fenêtres se partagent l'écran automatiquement, sans jamais passer sous
leur taille minimale : sur un espace plein, une nouvelle fenêtre flotte en attendant de la
place, ou s'ouvre sur un nouvel espace. Une fenêtre peut aussi flotter, rester épinglée ou
passer en plein écran, et des règles décident à l'avance comment s'ouvre telle application.

**Les espaces de travail.** Chaque écran a les siens, qui apparaissent et disparaissent selon
vos besoins. Ils survivent à un redémarrage, et un écran débranché les retrouve quand vous le
rebranchez. Les instantanés mémorisent ce qu'affichent tous vos écrans et le ramènent d'une
touche.

**La barre.** Vos espaces de travail, l'heure, le réseau, le volume, la batterie, la musique en
cours, vos notifications… et un menu pour verrouiller ou éteindre. Un clic droit sur l'heure met à sa
place une barre de menus, que vous remplissez à votre goût ; un clic gauche ouvre le calendrier et
l'activité de l'ordinateur.

**Le lanceur.** Appuyez sur `Win` et tapez : applications, fenêtres ouvertes, calculs,
recherches web. Il retient ce que vous utilisez le plus.

**Le dock et la vue d'ensemble.** Vos applications favorites en bas ou sur un côté de l'écran, et `Win+Espace`
pour voir tous vos espaces d'un coup d'œil et y glisser des fenêtres.

**Les fonds d'écran.** Les images de Windows à la une, mais à votre rythme : passez à la
suivante quand vous voulez, gardez vos préférées, écartez les autres.

**Bien intégré à Windows.** La barre des tâches s'efface et la couleur d'accent suit votre fond
d'écran. En français et en anglais.

## Essayer sans risque

**Libre et ouvert.** Wixen-Shell est distribué sous la licence
[GPL v3 ou ultérieure](../../LICENSE) : tout son code source est dans ce dépôt, chacun peut le
lire, le modifier et le partager.

**Construit au grand jour.** Chaque version est construite par GitHub à partir de ce dépôt, et
[docs/fr/development.md](development.md) explique comment la compiler vous-même.

**Windows tel que vous l'avez laissé.** Quand Wixen-Shell s'arrête, même après un plantage, il
remet en place tout ce qu'il a modifié : la position de vos fenêtres, la barre des tâches, Snap,
les icônes du bureau, la couleur d'accent et les curseurs. Seul le fond d'écran reste le dernier
affiché. S'il est tué net, son prochain démarrage termine le travail.

**Une désinstallation propre.** Le désinstalleur arrête d'abord Wixen-Shell, qui remet vos
fenêtres en place, puis retire son démarrage avec Windows et son entrée dans le `PATH`. Seule
votre configuration, dans `%APPDATA%\Wixen-Shell`, reste, prête pour une réinstallation.

## Installation

Il vous faut Windows 11, 64 bits.

Téléchargez `Wixen-Shell-Setup-<version>.exe` depuis la
[dernière version](https://github.com/wixen-shell/wixen-shell/releases/latest) et lancez-le. Le
setup n'est pas signé : si Windows SmartScreen proteste, cliquez sur **Informations
complémentaires**, puis **Exécuter quand même**. Chaque version donne le SHA-256 du setup et
une attestation GitHub, qui prouve qu'il a été construit à partir de ce dépôt.

<details>
<summary>Vérifier le setup</summary>

**Le SHA-256**, sans rien installer : dans PowerShell, depuis le dossier du setup,

```powershell
Get-FileHash Wixen-Shell-Setup-<version>.exe
```

doit afficher le SHA-256 donné dans les notes de la version (majuscules ou minuscules, peu
importe).

**L'attestation** va plus loin : elle prouve que GitHub a construit le setup à partir de ce
dépôt. Avec la [CLI GitHub](https://cli.github.com), connectée à GitHub :

```powershell
gh attestation verify Wixen-Shell-Setup-<version>.exe -R wixen-shell/wixen-shell
```

</details>

Laissez cochée l'option **Démarrer avec Windows, en administrateur**. Windows empêche un
programme ordinaire de toucher aux fenêtres d'un programme lancé en administrateur ; avec cette
option, Wixen-Shell peut toutes les gérer. Ce qu'il lance pour vous garde des droits normaux,
et vous pourrez changer d'avis plus tard depuis l'icône de la zone de notification.

Une fois installé, une fenêtre de bienvenue vous montre les raccourcis essentiels, et son bouton
**Personnaliser la disposition** ouvre un guide pour agencer la barre et le dock.

Pour désinstaller : Paramètres Windows > Applications > Applications installées.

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

`Win+K` retrouve n'importe quel raccourci, y compris les vôtres. Besoin du Windows classique un
instant ? `Win+Échap` met Wixen-Shell en pause et vous y ramène ; `Win+M` le quitte.

L'icône de la zone de notification donne accès au reste : le guide de disposition, ouvrir ou
recharger la configuration, le journal, le démarrage avec Windows, les nouveautés.

## Configuration

Votre configuration se trouve dans `%APPDATA%\Wixen-Shell\wixen-shell.conf`, et l'icône de la
zone de notification l'ouvre pour vous. Enregistrez, c'est appliqué. Si une ligne contient une
erreur, Wixen-Shell vous la signale en haut de l'écran et applique le reste.

Un petit aperçu :

```ini
$terminal = wt.exe

general {
    gaps = 10
}

bind = SUPER, W, exec, $terminal
windowrule = float, class:^(CalculatorApp)$
```

Tout est expliqué dans le [guide de configuration](configuration.md), et la
[configuration par défaut](../../config/wixen-shell.conf) commente chaque option (en anglais).

## Mises à jour

Une fois par jour, Wixen-Shell regarde si une nouvelle version est sortie. Si c'est le cas, il
vous montre ce qui a changé, et un clic suffit pour l'installer. `update_check = false` dans la
section `wixen` désactive cette vérification ; **Vérifier les mises à jour** dans le menu de
l'icône de la zone de notification regarde tout de suite.

Chaque changement est noté dans le [journal des modifications](CHANGELOG.md). Tant que la
version commence par `0.`, une nouvelle version mineure (`0.x`) peut vous demander d'adapter
votre configuration : le journal vous dit quoi faire.

## Ligne de commande

`wxm` pilote Wixen-Shell depuis un terminal ou un script :

```powershell
wxm dispatch workspace +1
wxm windows
```

La liste complète est dans le [guide de configuration](configuration.md#ligne-de-commande--wxm).

## Compiler depuis les sources

Voir [docs/fr/development.md](development.md).

## Licence

Wixen-Shell est distribué sous la licence [GPL v3 ou ultérieure](../../LICENSE).

Le nom « Wixen-Shell » et le logo Wixen ne sont pas couverts par cette licence : ils ne peuvent
pas servir à nommer ou promouvoir un autre produit, y compris une version modifiée de celui-ci,
sans autorisation.
