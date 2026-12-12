# Compiler Wixen-Shell depuis les sources

<p><a href="../development.md">English</a> · <b>Français</b></p>

## Prérequis

[Rust](https://rustup.rs) 1.88 ou plus récent avec la chaîne MSVC, et le SDK Windows (installé
avec les outils de compilation C++ de Visual Studio ; il fournit `rc.exe`, qui intègre l'icône).

```powershell
cargo build --release
cargo test --workspace
```

## Installer sa compilation

`install.ps1` compile et installe votre copie de travail. Lancez-le depuis un PowerShell normal
(pas administrateur), et à nouveau après chaque `git pull` :

```powershell
.\install.ps1                 # compile, installe dans Program Files, démarre avec Windows en administrateur, lance
.\install.ps1 -NoAdmin        # pareil avec des droits normaux, dans %LOCALAPPDATA%\Programs (pas d'invite UAC)
.\install.ps1 -NoAutostart    # sans démarrage avec Windows (droits normaux)
.\install.ps1 -Uninstall      # désinstalle (votre configuration est conservée)
```

Une compilation installée ainsi se met à jour avec `install.ps1`, pas par la recherche de mises
à jour. Mettez `update_check = false` dans votre configuration, sinon la recherche installerait
une version publiée par-dessus votre compilation (ou à côté, avec `-NoAdmin`).

## Mode test

Le mode test lance une instance séparée sur des fenêtres de synthèse, sans toucher aux vôtres :

```powershell
.\target\release\wixen-shell.exe --test 3 --no-keys
.\target\release\wixen-shell.exe --test 2 --script "workspace +1; sleep 500; snap out.bmp; quit"
```

## Organisation du code

- `crates/wixen-core` : la partie indépendante de la plateforme (espaces de travail, disposition
  dwindle, dispatchers, lecture de la configuration), couverte par des tests unitaires.
- `crates/wixen-shell` : l'application. `app/` est le gestionnaire de fenêtres lui-même, `ui/` ce
  qu'il dessine (barre, panneaux, lanceur, vue d'ensemble, dock), `sys/` le côté Windows
  (fenêtres, écrans, hooks, barre des tâches, réglages), `compositor/` la surcouche d'animation.
- `crates/wxm` : le client en ligne de commande.

Déplacer de vraies fenêtres à chaque image saccade sous Windows ; les animations sont donc
dessinées par `compositor/` : une surcouche GPU de miniatures DWM en direct, pendant que les
vraies fenêtres ne bougent qu'une fois par transition.

## Le setup et les versions

`.\installer\build.ps1` construit le setup avec [Inno Setup 6](https://jrsoftware.org/isinfo.php)
(`winget install JRSoftware.InnoSetup`). Une version se publie en poussant un tag `vX.Y.Z` :
voir [RELEASING.md](../../RELEASING.md) (en anglais).
