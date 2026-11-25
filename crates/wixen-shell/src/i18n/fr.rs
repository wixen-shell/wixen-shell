//! Textes français.

use super::Texts;

/// « 1 fenêtre », « 3 fenêtres » (0 et 1 au singulier, comme en français).
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n <= 1 { one } else { many })
}

pub static TEXTS: Texts = Texts {
    already_running: "Wixen-Shell est déjà lancé (icône dans la zone de notification).",
    config_errors: |n| {
        format!(
            "Wixen-Shell : {}",
            plural(n, "erreur de configuration", "erreurs de configuration")
        )
    },
    more_errors: |n| format!("… et {} (voir le journal)", plural(n, "autre", "autres")),
    config_reloaded: "Wixen-Shell : configuration rechargée",
    hyprland_options_ignored: |n| {
        if n <= 1 {
            format!(" ({n} option Hyprland ignorée sous Windows)")
        } else {
            format!(" ({n} options Hyprland ignorées sous Windows)")
        }
    },
    taskbar_on_top: &[
        "Wixen-Shell : la barre des tâches Windows est en haut, où Windows refuse le masquage automatique",
        "(sa place reste réservée). Mettez-la en bas : Paramètres > Personnalisation > Barre des tâches.",
    ],
    classic_paused: "Wixen-Shell en pause : Windows classique",
    active_again: "Wixen-Shell actif",
    autostart_on: "Wixen-Shell : démarrera avec Windows",
    autostart_off: "Wixen-Shell : démarrage automatique désactivé",
    monitors_changed: |n, added, removed| {
        format!(
            "Wixen-Shell : {} ({}, {})",
            plural(n, "écran", "écrans"),
            plural(added, "ajouté", "ajoutés"),
            plural(removed, "retiré", "retirés")
        )
    },

    reload_config: "Recharger la configuration",
    open_config: "Ouvrir la configuration",
    open_log: "Ouvrir le journal",
    classic_windows: "Windows classique (Wixen-Shell en pause)",
    start_with_windows: "Démarrer avec Windows",
    start_with_windows_admin: "Démarrer avec Windows (administrateur)",
    quit: "Quitter Wixen-Shell",

    toggle_floating: "Basculer flottant / tuilé",
    fullscreen: "Plein écran",
    maximize: "Maximiser (garde les marges)",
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
    monitor_workspace: |m, n| format!("Écran {m} · Espace {n}"),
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

    search_placeholder: "Rechercher des applications, des fenêtres, des commandes…",
    press_enter_to_confirm: "Appuyez de nouveau sur Entrée pour confirmer",
    results: |n| plural(n, "résultat", "résultats"),
    to_workspace: |n| format!("→ Espace {n}"),
    to_new_workspace: "→ Nouvel espace",
    mode_calculator: "Calcul",
    mode_command: "Commande",
    mode_system: "Système",
    mode_windows: "Fenêtres",
    hint_calculator: "calcul",
    hint_command: "commande",
    hint_system: "système",
    hint_windows: "fenêtres",
    dock_full: "Le dock est plein (10 applications) : désépinglez-en une d'abord",
    dock_new_window: "Nouvelle fenêtre",
    dock_close_windows: "Fermer toutes les fenêtres",
    dock_reveal: "Ouvrir l'emplacement du fichier",
    dock_unpin: "Désépingler du dock",
    dock_pin: "Épingler au dock",
    peek_minimized: "Réduite",
    key_hints: &[
        ("Entrée", "ouvrir"),
        ("Ctrl+Entrée", "admin"),
        ("Maj+Entrée", "nouvel espace"),
        ("Tab", "espace"),
        ("Alt+Entrée", "dossier"),
    ],

    new_workspace_short: "Nouvel espace",
    empty: "vide",
    windows_count: |n| plural(n, "fenêtre", "fenêtres"),
    overview_help:
        "Clic : afficher  ·  Glisser une fenêtre : la déplacer  ·  Clic molette / Suppr : fermer  ·  Échap : revenir",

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
};
