//! Textes français.

use super::Texts;
use crate::sys::power::Flow;
use wixen_core::actions::{Action, MonTarget, WallpaperCmd, WsTarget};
use wixen_core::config::{DockSide, DockVisible};
use wixen_core::geom::Direction;
use wixen_core::layout::Mode;
use wixen_core::wm::NoticeKind;

/// « 1 fenêtre », « 3 fenêtres » (0 et 1 au singulier, comme en français).
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n <= 1 { one } else { many })
}

pub static TEXTS: Texts = Texts {
    action,
    already_running: "Wixen-Shell est déjà lancé (icône dans la zone de notification).",
    needs_administrator: "Wixen-Shell fonctionne en administrateur, et ce compte Windows ne l'est pas.",
    config_errors: |n| {
        format!(
            "Wixen-Shell : {}",
            plural(n, "erreur de configuration", "erreurs de configuration")
        )
    },
    more_errors: |n| format!("… et {} (voir le journal)", plural(n, "autre", "autres")),
    config_reloaded: "Wixen-Shell : configuration rechargée",
    taskbar_on_top: &[
        "Wixen-Shell : la barre des tâches Windows est en haut, où Windows refuse le masquage automatique",
        "(sa place reste réservée). Mettez-la en bas : Paramètres > Personnalisation > Barre des tâches.",
    ],
    classic_paused: "Wixen-Shell en pause : Windows classique",
    active_again: "Wixen-Shell actif",
    autostart_on: "Wixen-Shell : démarrera avec Windows",
    autostart_off: "Wixen-Shell : démarrage automatique désactivé",
    autostart_failed: |e| format!("Wixen-Shell : impossible de changer le démarrage automatique ({e})"),
    monitors_changed: |n, added, removed| {
        format!(
            "Wixen-Shell : {} ({}, {})",
            plural(n, "écran", "écrans"),
            plural(added, "ajouté", "ajoutés"),
            plural(removed, "retiré", "retirés")
        )
    },
    room: |kind, app, n| match kind {
        NoticeKind::Elsewhere => format!("{app} : placée ailleurs, pas assez de place ici"),
        NoticeKind::Waiting => format!("Espace {n} plein : {app} flottante en attendant de la place"),
        NoticeKind::Tiled => format!("{app} : de retour dans la mosaïque"),
        NoticeKind::NewWorkspace => format!("Espace {n} plein : {app} ouverte sur le nouvel espace {}", n + 1),
        NoticeKind::Kept => format!("{app} : reste flottante"),
    },

    reload_config: "Recharger la configuration",
    open_config: "Ouvrir la configuration",
    open_log: "Ouvrir le journal",
    classic_windows: "Windows classique (Wixen-Shell en pause)",
    start_with_windows: "Démarrer avec Windows",
    quit: "Quitter Wixen-Shell",
    whats_new: "Nouveautés",
    check_updates: "Vérifier les mises à jour",

    whats_new_title: |v| format!("Nouveautés de Wixen-Shell {v}"),
    close: "Fermer",
    replace_config: "Remplacer ma config",
    folder_empty: "(vide)",
    folder_missing: "Dossier introuvable",
    update_config: "Mettre à jour ma config",
    config_choice: "La configuration par défaut a changé : **Mettre à jour ma config** y reporte ses changements en gardant les vôtres ; **Remplacer ma config** la met en place, la vôtre gardée en copie.",

    update_title: |v| format!("Wixen-Shell {v} est disponible"),
    install: "Installer",
    later: "Plus tard",
    update_downloading: |v| format!("Wixen-Shell : téléchargement de la {v}, l'installation suit"),
    update_failed: |e| format!("Wixen-Shell : la mise à jour a échoué ({e})"),
    up_to_date: |v| format!("Wixen-Shell {v} est à jour"),
    check_failed: |e| format!("Wixen-Shell : impossible de vérifier les mises à jour ({e})"),
    config_replaced: |copy| format!("Wixen-Shell : configuration par défaut en place, la vôtre est gardée dans {copy}"),
    config_not_replaced: |e| format!("Wixen-Shell : la configuration n'a pas été remplacée ({e})"),
    config_updated: |copy, n| {
        match n {
        0 => format!("Wixen-Shell : configuration mise à jour, l'ancienne est gardée dans {copy}"),
        1 => format!("Wixen-Shell : configuration mise à jour, une de vos modifications est gardée face à celle par défaut (cherchez « Wixen-Shell » dedans) ; l'ancienne est gardée dans {copy}"),
        n => format!("Wixen-Shell : configuration mise à jour, {n} de vos modifications sont gardées face à celles par défaut (cherchez « Wixen-Shell » dedans) ; l'ancienne est gardée dans {copy}"),
    }
    },
    config_not_updated: |e| format!("Wixen-Shell : la configuration n'a pas été mise à jour ({e})"),
    conflict_default: |v| format!("Wixen-Shell {v} : la configuration par défaut a à la place"),
    conflict_removed: |v| format!("Wixen-Shell {v} : la configuration par défaut retire les lignes ci-dessus"),

    about: "À propos",
    about_title: "À propos de Wixen-Shell",
    welcome_title: "Bienvenue dans Wixen-Shell",
    welcome_intro: "Un shell de bureau et un gestionnaire de fenêtres en mosaïque dynamique pour Windows 11.",
    welcome_points: [
        "**Mosaïque dynamique** : les fenêtres se placent côte à côte à mesure qu'elles s'ouvrent et se \
        ferment, sans chevauchement ni fenêtre perdue. Chaque écran a ses propres espaces de travail, créés et \
        supprimés selon vos besoins.",
        "**Shell de bureau** : une barre sur chaque écran, un lanceur sur la touche `Win`, un dock, une vue \
        d'ensemble de vos espaces de travail, et des panneaux pour le réseau, le volume, la musique en cours \
        et votre session.",
        "**Fluidité** : chaque changement de disposition, d'espace de travail ou de fenêtre est animé à la \
        fréquence de l'écran.",
    ],
    welcome_restore: "Quitter Wixen-Shell remet en place chaque fenêtre et chaque réglage de Windows.",
    welcome_keys: "L'essentiel",
    essentials: [
        "le lanceur : applications, fichiers, fenêtres ouvertes, commandes, calculs",
        "aller à la fenêtre dans cette direction",
        "déplacer la fenêtre",
        "espace de travail précédent / suivant",
        "tous les espaces de travail d'un coup d'œil",
        "rendre la fenêtre flottante, ou la remettre en mosaïque",
        "fermer la fenêtre",
        "tous les raccourcis, avec recherche",
        "Windows classique, et retour",
        "quitter Wixen-Shell (chaque fenêtre est remise en place)",
    ],
    arrows: "flèches",
    key_line: |keys, what| format!("`{keys}` : {what}"),
    welcome_config_heading: "À votre façon",
    welcome_config: |path| {
        format!(
            "Raccourcis, animations, barre, règles de fenêtres : tout est dans `{path}`, appliqué dès que vous \
            l'enregistrez ; une erreur s'affiche avec sa ligne. Le menu de l'icône de la zone de notification \
            l'ouvre, et `Win+K` montre vos raccourcis. `wxm` pilote Wixen-Shell depuis un terminal ou un script."
        )
    },
    about_footer: |v| format!("Wixen-Shell {v} · GPL-3.0-or-later · github.com/wixen-shell/wixen-shell"),
    lets_go: "C'est parti",

    guide: "Personnaliser la disposition",
    guide_title: "Disposition de la barre et du dock",
    guide_rows: [
        "Barre et dock",
        "Position du dock",
        "Longueur du dock",
        "Dock toujours visible",
        "Applications non épinglées",
    ],
    guide_options: [
        &["Détachés", "Collés aux bords"],
        &["Gauche", "Bas", "Droite"],
        &["Ajustée", "Tout le bord"],
        &["Non", "Écran principal", "Écran actif", "Tous"],
        &["Toutes", "Celles de l'écran"],
    ],
    guide_yes: "Oui",
    guide_attached: "Tout le bord quand ils y sont collés",
    guide_one_dock: "Toutes : il n'y a qu'un seul dock",
    guide_caption: |side, visible, several| {
        let edge = match side {
            DockSide::Left => "gauche",
            DockSide::Bottom => "bas",
            DockSide::Right => "droit",
        };
        match visible {
            DockVisible::Off => format!(
                "Le dock apparaît par-dessus les fenêtres (en pointillés) avec la souris sur le bord {edge} de l'écran, \
                ou quand aucune fenêtre ne couvre sa place."
            ),
            DockVisible::Primary if several => format!(
                "Le dock reste affiché sur le bord {edge} de l'écran principal, sa place gardée libre de fenêtres. Les \
                autres écrans n'en ont pas."
            ),
            DockVisible::Active if several => format!(
                "Le dock reste affiché sur le bord {edge} de l'écran actif, sa place gardée libre de fenêtres. Il le \
                suit d'un écran à l'autre, et sa place avec lui."
            ),
            _ if several => {
                format!("Le dock reste affiché sur le bord {edge} de chaque écran, sa place gardée libre de fenêtres.")
            }
            _ => format!("Le dock reste affiché sur le bord {edge} de l'écran, sa place gardée libre de fenêtres."),
        }
    },
    apply: "Appliquer",

    toggle_floating: "Basculer flottant / tuilé",
    fullscreen: "Plein écran",
    focus: "Focus (les autres fenêtres tuilées se réduisent)",
    toggle_split: "Inverser la division",
    close_window: "Fermer la fenêtre active",
    new_workspace: "Nouvel espace de travail",
    previous_workspace: "Espace de travail précédent",
    workspace_overview: "Vue d'ensemble des espaces de travail",

    lock: ("Verrouiller", "Système · verrouiller la session"),
    sleep: ("Mettre en veille", "Système · veille"),
    restart: ("Redémarrer", "Système · redémarrer l'ordinateur"),
    shut_down: ("Éteindre", "Système · arrêter l'ordinateur"),
    sign_out: ("Se déconnecter", "Système · fermer la session"),

    application: "Application",
    store_application: "Application du Store",
    window_subtitle: |exe, minimized| {
        if minimized {
            format!("Fenêtre · {exe} · réduite")
        } else {
            format!("Fenêtre · {exe}")
        }
    },
    minimized: "Réduite",
    workspace_n: |n| format!("Espace {n}"),
    snapshot_tip: |n| format!("Agencement {n} : cliquer pour le rappeler, clic droit pour l'oublier"),
    layout: layout_name,
    layout_tip: |mode, n| match n {
        0 => layout_name(mode).into(),
        _ => {
            let s = if n > 1 { "s" } else { "" };
            format!("{} : {n} fenêtre{s} réduite{s}", layout_name(mode))
        }
    },
    monitor_workspace: |m, n| format!("Écran {m} · Espace {n}"),
    wallpaper_item: |c, on| match c {
        WallpaperCmd::Next => "Suivant",
        WallpaperCmd::Previous => "Précédent",
        WallpaperCmd::Favorite(_) if on => "Retirer des favoris",
        WallpaperCmd::Favorite(_) => "Ajouter aux favoris",
        WallpaperCmd::Restore(_) => "Ne plus exclure",
        WallpaperCmd::Gallery => "Galerie",
        WallpaperCmd::Ban(_) => "Ne plus afficher",
        WallpaperCmd::Info => "En savoir plus",
        WallpaperCmd::Pause if on => "Reprendre le changement",
        WallpaperCmd::Pause => "Suspendre le changement",
        WallpaperCmd::Folder => "Ouvrir le dossier",
        WallpaperCmd::Show(_) => "Afficher",
    },
    favorite_wallpaper: "Fond d'écran favori",
    wallpaper_paused: "Changement suspendu",
    wallpaper_filters: ["Tout", "Favoris", "Exclues"],
    wallpaper_upcoming: "À venir",
    wallpaper_offline: "Impossible de télécharger l'image",
    wallpaper_none: "Aucune nouvelle image n'est assez grande",
    wikipedia: "Wikipédia",
    wikipedia_search_url: "https://fr.wikipedia.org/w/index.php?search=",
    search_on: |q, site| format!("Rechercher « {q} » sur {site}"),
    run_quoted: |what| format!("Exécuter « {what} »"),
    open_target: |what| format!("Ouvrir {what}"),
    folder: "Dossier",
    file: "Fichier",
    type_calculation: "Tapez un calcul",
    calculation_help: "+ − × ÷ ^ %, parenthèses, sqrt, sin, ln, pi…",
    incomplete_expression: "Expression incomplète",
    calculation_subtitle: "Calcul · Entrée : copier le résultat",
    type_command: "Tapez une commande",
    command_help: "Lancée comme Win+R · Ctrl+Entrée : en administrateur",
    command_subtitle: "Commande · Ctrl+Entrée : en administrateur",
    dispatcher_subtitle: "Dispatcher Wixen-Shell",
    type_web_search: "Tapez une recherche web",
    web_search_help: "Ou : g, yt, w, gh, ddg, maps suivis d'un espace",

    search_placeholder: "Rechercher des applications, des fichiers, des commandes…",
    press_enter_to_confirm: "Appuyez de nouveau sur Entrée pour confirmer",
    results: |n| plural(n, "résultat", "résultats"),
    to_workspace: |n| format!("→ Espace {n}"),
    to_new_workspace: "→ Nouvel espace",
    modes: [
        ("Web", "Continuez à taper après le ?"),
        ("Fichiers", "Par leur nom, ou les derniers enregistrés"),
        ("Fenêtres", "Celles qui sont ouvertes"),
        ("Calcul", "+ − × ÷ ^ %, parenthèses, sqrt, sin, ln, pi…"),
        ("Commande", "Lancée comme Win+R"),
        ("Système", "Verrouiller, veille, redémarrer, arrêter, se déconnecter"),
        ("Raccourcis", "Les touches, et ce qu'elles font"),
        ("Fonds d'écran", "Vos favoris"),
        ("Partage", "Votre écran, avec un autre utilisateur de Wixen-Shell"),
        ("Wixen-Shell", "Ses commandes, sa configuration, son journal"),
    ],
    mode_list: "Modes",
    all_modes: "tous les modes",
    share_screen: ("Partager mon écran", "Avec un autre utilisateur de Wixen-Shell du réseau"),
    share_with: |ip| format!("Partager mon écran avec {ip}"),
    share_stop: |n| format!("Arrêter le partage avec {n}"),
    no_peers: (
        "Aucun autre Wixen-Shell sur le réseau",
        "Ils s'affichent ici quand ils tournent sur un réseau privé ; ou tapez une adresse IP",
    ),
    share_asking: |n| format!("Wixen-Shell : en attente de l'accord de {n}…"),
    share_started: |n| format!("Wixen-Shell : votre écran est partagé avec {n}"),
    share_refused: |n| format!("Wixen-Shell : {n} a refusé"),
    share_ended: |n| format!("Wixen-Shell : le partage avec {n} est terminé"),
    share_failed: |n, e| format!("Wixen-Shell : impossible de joindre {n} ({e})"),
    share_view_ended: |n| format!("Wixen-Shell : {n} a arrêté de partager son écran"),
    share_request_title: "Partage d'écran",
    share_request: |n, pc, ip| format!("**{n}** ({pc}, {ip}) veut partager son écran avec vous."),
    accept: "Accepter",
    decline: "Refuser",
    share_window_title: |n| format!("Écran de {n}"),
    no_favorite_wallpaper: (
        "Aucun fond d'écran favori",
        "Un clic du milieu sur le module fond d'écran de la barre met l'image affichée en favori",
    ),
    dock_full: "Le dock est plein (10 applications) : désépinglez-en une d'abord",
    dock_new_window: "Nouvelle fenêtre",
    dock_close_windows: "Fermer toutes les fenêtres",
    dock_reveal: "Ouvrir l'emplacement du fichier",
    dock_unpin: "Désépingler du dock",
    dock_pin: "Épingler au dock",
    dock_attach: |t| format!("Rattacher « {t} » à"),
    dock_detach: "Détacher les fenêtres rattachées",
    peek_minimized: "Réduite",
    enter: "Entrée",
    enter_open: "ouvrir",
    enter_show: "afficher",
    enter_run: "lancer",
    enter_copy: "copier",
    enter_choose: "choisir",
    key_admin: ("Ctrl+Entrée", "admin"),
    key_new_workspace: ("Maj+Entrée", "nouvel espace"),
    key_workspace: ("Tab", "espace"),
    key_reveal: ("Alt+Entrée", "dossier"),

    new_workspace_short: "Nouvel espace",
    empty: "vide",
    windows_count: |n| plural(n, "fenêtre", "fenêtres"),
    overview_help:
        "Clic : afficher  ·  Glisser une fenêtre : la déplacer  ·  Clic molette / Suppr : fermer  ·  Échap : revenir",

    workspace_shown: "affiché",
    send_to_workspace: |n| format!("Envoyer vers l'espace {n}"),
    send_to_new_workspace: "Envoyer vers un nouvel espace",
    float_window: "Rendre flottante",
    tile_window: "Remettre en tuile",
    pin_window: "Épingler sur tous les espaces",
    unpin_window: "Ne plus épingler",
    network: "Réseau",
    not_connected: "Non connecté",
    no_network_connection: "Aucune connexion réseau",
    internet_access: "Accès Internet",
    no_internet_access: "Pas d'accès Internet",
    connected: "Connecté",
    vpn_connected: "VPN connecté",
    wifi_networks: "Réseaux Wi-Fi",
    network_settings: "Paramètres réseau et Internet",
    sound: "Son",
    output: "Sortie",
    volume_mixer: "Mélangeur de volume",
    sound_settings: "Paramètres son",
    audio_device: "Périphérique audio",
    administrator: "Administrateur",
    standard_user: "Utilisateur standard",

    power: "Alimentation",
    battery_status: |b| match (b.flow, b.left) {
        (Flow::Charging, Some(s)) => format!("En charge, pleine dans {}", duration(s)),
        (Flow::Charging, None) => "En charge".into(),
        (Flow::Full, _) => "Chargée".into(),
        (Flow::Steady, _) => "Sur secteur, ne se charge pas".into(),
        (Flow::Draining, _) => "Sur secteur, mais se vide".into(),
        (Flow::OnBattery, Some(s)) => format!("{} restantes", duration(s)),
        (Flow::OnBattery, None) => "Sur batterie".into(),
    },
    watts: |mw| super::watts(mw).replace('.', ","),
    brightness_tip: |n| format!("Luminosité {n} %"),
    power_mode: |plugged| format!("Mode de performance {}", if plugged { "sur secteur" } else { "sur batterie" }),
    power_modes: ["Meilleure autonomie", "Équilibré", "Meilleures performances"],
    keep_screen_on: "Garder l'écran allumé",
    screen_kept_on: "Écran gardé allumé",
    energy_saver: "Économiseur d'énergie",
    battery_health: "État de la batterie",
    battery_health_value: |h| match h.cycles {
        0 => format!("{} %", h.percent),
        n => format!("{} %, {}", h.percent, plural(n as usize, "cycle", "cycles")),
    },
    power_settings: "Paramètres d'alimentation",
    on: "activé",
    off: "désactivé",

    dashboard_tabs: ["Calendrier", "Performances", "Applications", "Réseau et disques"],
    week_n: |n| format!("Semaine {n}"),
    day_n: |n| format!("Jour {n}"),
    signed_in_for: "Session ouverte depuis",
    duration,
    processor: "Processeur",
    memory: "Mémoire",
    graphics_card: "Carte graphique",
    disk: "Disque",
    cores: "Cœurs",
    processes: "Processus",
    threads: "Threads",
    handles: "Descripteurs",
    memory_available: "Mémoire disponible",
    memory_cached: "Mémoire en cache",
    memory_committed: "Mémoire validée",
    peak: |most| format!("pic {most}"),
    count: |n| super::count(n, '\u{202f}'),
    gigahertz: |v| format!("{v:.2} GHz").replace('.', ","),
    percent: |share| super::percent(share).replace('.', ","),
    size,
    rate: |bytes| format!("{}/s", size(bytes)),
    greediest: "Les plus gourmandes",
    received: "Réception",
    sent: "Envoi",
    since_opened: "Depuis l'ouverture de l'onglet",
    received_sent: |received, sent| format!("{} reçus, {} envoyés", size(received), size(sent)),
    disk_free: |free, all| format!("{} libres sur {}", size(free), size(all)),
    disk_activity: "Activité des disques",
    read_written: |read, written| format!("Lecture {}/s · Écriture {}/s", size(read), size(written)),
    memory_used: |used, all| {
        let [used, all] = [used, all].map(|b| super::gigabytes(b).replace('.', ","));
        format!("{used} sur {all} Go")
    },
    last_minute: "60 dernières secondes",
    task_manager: "Gestionnaire des tâches",
};

fn size(bytes: u64) -> String {
    super::size(bytes, ["Ko", "Mo", "Go", "To"]).replace('.', ",")
}

/// "1 h 50", "3 h", "8 min".
fn duration(secs: u32) -> String {
    match (secs / 3600, secs / 60 % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

fn layout_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Dwindle => "Dwindle",
        Mode::Master => "Master / stack",
        Mode::Scrolling => "Ruban",
        Mode::Focus => "Focus",
        Mode::Floating => "Flottant",
    }
}

fn workspace(t: &WsTarget) -> String {
    match t {
        WsTarget::Index(n) => format!("l'espace {n}"),
        WsTarget::Relative(n) | WsTarget::RelativeExisting(n) if *n > 0 => "l'espace suivant".into(),
        WsTarget::Relative(_) | WsTarget::RelativeExisting(_) => "l'espace précédent".into(),
        WsTarget::Previous => "l'espace affiché avant".into(),
        WsTarget::Empty => "un nouvel espace".into(),
    }
}

/// L'action d'un raccourci, telle que la liste des raccourcis du lanceur la dit.
fn action(a: &Action) -> String {
    let t = &TEXTS;
    let dir = |d: &Direction, l: &str, r: &str, u: &str, b: &str| -> String {
        match d {
            Direction::Left => l,
            Direction::Right => r,
            Direction::Up => u,
            Direction::Down => b,
        }
        .into()
    };
    match a {
        Action::Exec(c) => format!("Lancer {c}"),
        Action::KillActive => t.close_window.into(),
        Action::Exit => t.quit.into(),
        Action::Reload => t.reload_config.into(),
        Action::Workspace(w) => format!("Aller à {}", workspace(w)),
        Action::MoveToWorkspace(w) => format!("Déplacer la fenêtre vers {}", workspace(w)),
        Action::MoveToWorkspaceSilent(w) => format!("Envoyer la fenêtre vers {} (sans la suivre)", workspace(w)),
        Action::MoveFocus(d) => dir(
            d,
            "Activer la fenêtre de gauche",
            "Activer la fenêtre de droite",
            "Activer la fenêtre du dessus",
            "Activer la fenêtre du dessous",
        ),
        Action::MoveWindow(d) => dir(
            d,
            "Déplacer la fenêtre à gauche",
            "Déplacer la fenêtre à droite",
            "Déplacer la fenêtre en haut",
            "Déplacer la fenêtre en bas",
        ),
        Action::SwapWindow(d) => dir(
            d,
            "Échanger avec la fenêtre de gauche",
            "Échanger avec la fenêtre de droite",
            "Échanger avec la fenêtre du dessus",
            "Échanger avec la fenêtre du dessous",
        ),
        Action::ToggleFloating => t.toggle_floating.into(),
        Action::Fullscreen => t.fullscreen.into(),
        Action::Focus => t.focus.into(),
        Action::Layout(None) => "Mode suivant de l'espace de travail".into(),
        Action::Layout(Some(mode)) => format!("Mode : {}", layout_name(*mode)),
        Action::ToggleSplit => t.toggle_split.into(),
        Action::ResizeActive(x, y) => match (x.signum(), y.signum()) {
            (-1, 0) => "Rétrécir la fenêtre",
            (1, 0) => "Élargir la fenêtre",
            (0, -1) => "Réduire la hauteur de la fenêtre",
            (0, 1) => "Augmenter la hauteur de la fenêtre",
            _ => "Redimensionner la fenêtre",
        }
        .into(),
        Action::FocusMonitor(MonTarget::Dir(d)) => dir(
            d,
            "Activer l'écran de gauche",
            "Activer l'écran de droite",
            "Activer l'écran du dessus",
            "Activer l'écran du dessous",
        ),
        Action::FocusMonitor(MonTarget::Relative(n)) if *n > 0 => "Activer l'écran suivant".into(),
        Action::FocusMonitor(MonTarget::Relative(_)) => "Activer l'écran précédent".into(),
        Action::CycleNext { prev: false } => "Activer la fenêtre suivante".into(),
        Action::CycleNext { prev: true } => "Activer la fenêtre précédente".into(),
        Action::CycleFloating { prev: false } => "Tourner la pile des fenêtres flottantes".into(),
        Action::CycleFloating { prev: true } => "Tourner les fenêtres flottantes dans l'autre sens".into(),
        Action::Launcher(s) => match s.chars().next() {
            None => "Ouvrir le lanceur".into(),
            Some('@') => "Chercher parmi les fenêtres ouvertes".into(),
            Some('#') => "Afficher les raccourcis clavier".into(),
            Some('*') => "Afficher les fonds d'écran favoris".into(),
            Some('/') => "Chercher parmi les fichiers".into(),
            Some('=') => "Ouvrir la calculatrice".into(),
            Some('>') => "Lancer une commande".into(),
            Some(':') => "Commandes Wixen-Shell".into(),
            Some('!') => "Actions système".into(),
            Some('?') if s == "?" => "Afficher les modes du lanceur".into(),
            Some('?') => "Chercher sur le web".into(),
            Some(_) => format!("Ouvrir le lanceur sur « {s} »"),
        },
        Action::ToggleTaskbar => "Afficher la barre des tâches Windows".into(),
        Action::Pin => "Épingler la fenêtre sur tous les espaces".into(),
        Action::Minimize => "Réduire la fenêtre".into(),
        Action::TogglePinned => "Masquer ou ramener les fenêtres épinglées".into(),
        Action::ToggleClassic => t.classic_windows.into(),
        Action::Overview => t.workspace_overview.into(),
        Action::RotateWorkspaces(n) if *n > 0 => "Décaler les espaces d'un écran vers la droite".into(),
        Action::RotateWorkspaces(_) => "Décaler les espaces d'un écran vers la gauche".into(),
        Action::ScrollColumns(n) if *n > 0 => "Faire défiler jusqu'à la colonne suivante".into(),
        Action::ScrollColumns(_) => "Faire défiler jusqu'à la colonne précédente".into(),
        Action::Dock(n) => format!("Ouvrir l'application {n} du dock"),
        Action::FocusUrgent => "Aller à la fenêtre qui demande l'attention".into(),
        Action::AppView => "Afficher les fenêtres de l'application".into(),
        Action::SaveSnapshot(n) => format!("Enregistrer les espaces affichés comme agencement {n}"),
        Action::Snapshot(n) => format!("Rappeler les espaces de l'agencement {n}"),
        Action::DeleteSnapshot(n) => format!("Oublier l'agencement {n}"),
        Action::Wallpaper(c) => match c {
            WallpaperCmd::Next => "Fond d'écran suivant".into(),
            WallpaperCmd::Previous => "Fond d'écran précédent".into(),
            WallpaperCmd::Favorite(None) => "Ajouter le fond d'écran aux favoris, ou l'en retirer".into(),
            WallpaperCmd::Favorite(Some(id)) => format!("Ajouter le fond d'écran {id} aux favoris, ou l'en retirer"),
            WallpaperCmd::Restore(id) => format!("Ne plus exclure le fond d'écran {id}"),
            WallpaperCmd::Gallery => "Ouvrir ou fermer la galerie des fonds d'écran".into(),
            WallpaperCmd::Ban(None) => "Ne plus jamais afficher ce fond d'écran".into(),
            WallpaperCmd::Ban(Some(id)) => format!("Ne plus jamais afficher le fond d'écran {id}"),
            WallpaperCmd::Info => "En savoir plus sur le fond d'écran".into(),
            WallpaperCmd::Pause => "Suspendre ou reprendre le changement de fond d'écran".into(),
            WallpaperCmd::Folder => "Ouvrir le dossier des fonds d'écran".into(),
            WallpaperCmd::Show(id) => format!("Afficher le fond d'écran {id}"),
        },
    }
}
