# LMDemon

**LMDemon** est un tableau de bord de monitoring et d'administration système en temps réel dans le terminal (TUI), écrit en **Rust** avec `ratatui` et conçu pour **Linux (LMDE 7 / Debian)**.

Léger (~1 Mo), réactif et pensé pour le quotidien, il regroupe la supervision matérielle, les graphiques haute définition Braille, la gestion des processus, les services `systemd`, les ports réseau, les conteneurs Docker/Podman et les alertes bureau natives.

---

## Fonctionnalités

- **Vue d'ensemble & Matériel** : informations système (OS, noyau, processeur, uptime), charge CPU/RAM, capteurs thermiques (`coretemp`, `nvme`, `acpitz`) et état de la batterie (pourcentage, puissance en Watts, autonomie).
- **Performances & Graphiques HD** : courbes haute résolution en caractères Braille (`Marker::Braille`) superposant CPU, RAM et température sur 60 secondes, accompagnées des jauges individuelles par cœur logique.
- **Gestionnaire de processus** : tableau triable par CPU (`c`) ou mémoire (`m`), recherche en direct (`/`), et arrêt sécurisé d'un processus (`x`) avec fenêtre de confirmation.
- **Réseau & Disques** : débits descendant/montant (RX/TX) en temps réel avec graphique Braille dynamique, total transféré par interface et occupation des partitions montées.
- **Services `systemd`** : liste des unités système avec filtre rapide sur les services en échec (`f`) et aperçu en direct des 25 dernières lignes `journalctl`.
- **Ports & Connexions** : inspection des sockets TCP/UDP actifs (`LISTEN`, `ESTAB`), mise en évidence des ports exposés sur le réseau et identification du processus/PID associé.
- **Conteneurs (Docker & Podman)** : détection automatique du runtime disponible, suivi de l'état des conteneurs, aperçu des logs (`--tail 25`) et contrôle (`start`, `stop`, `restart`) avec confirmation.
- **Alertes & Notifications bureau** : seuils configurables (CPU, RAM, température, batterie, services `failed`) avec confirmation sur 3 secondes, anti-rebond (*cooldown*) et notifications natives D-Bus (Cinnamon / GNOME / KDE).
- **Thèmes & Persistance** : 5 thèmes intégrés (*Default*, *Catppuccin Mocha*, *Nord*, *Dracula*, *Matrix*) commutables à la volée (`t`) et sauvegardés automatiquement dans `~/.config/lmdemon/config.toml`.
- **Ergonomie complète** : aide contextuelle (`?`), mode plein écran Zen (`z`) et support complet de la souris (clic sur les onglets et défilement à la molette).


![Aperçu de LMDemon](assets/screenshot.png)


---

## Installation

### Option 1 : Paquet `.deb` (LMDE 7 / Debian / Ubuntu / Linux Mint)

#### Depuis les Releases GitHub (sans compiler)
Téléchargez le fichier `lmdemon_0.1.0-1_amd64.deb` depuis la page [Releases](https://github.com), puis installez-le :

```bash
sudo apt install ./lmdemon_0.1.0-1_amd64.deb
```

#### En générant le paquet `.deb` depuis les sources
Prérequis : chaîne d'outils Rust (`rustc` et `cargo`).

```bash
git clone https://github.com
cd lmdemon

# 1. Installer cargo-deb (une seule fois) et construire le paquet .deb
cargo install cargo-deb
cargo deb

# 2. Installer le paquet généré
sudo apt install ./target/debian/lmdemon_0.1.0-1_amd64.deb
```

Le paquet installe automatiquement :
- Le binaire dans `/usr/bin/lmdemon`
- L'icône vectorielle dans `/usr/share/icons/hicolor/scalable/apps/lmdemon.svg`
- Le lanceur d'application dans `/usr/share/applications/lmdemon.desktop`

### Option 2 : Installation directe via Cargo

```bash
git clone https://github.com
cd lmdemon
cargo install --path .
```

---

## Utilisation

Lancez l'application depuis n'importe quel terminal ou depuis le menu démarrer de Cinnamon (**LMDemon**) :

```bash
lmdemon
```

### Options en ligne de commande

```bash
# Modifier la fréquence de rafraîchissement (entre 250 ms et 5000 ms, défaut : 1000 ms)
lmdemon --refresh-ms 500

# Ouvrir directement sur un onglet spécifique
lmdemon --tab processes

# Afficher l'aide complète
lmdemon --help
```

---

## Raccourcis clavier et souris

### Navigation globale

| Touche / Action | Description |
| :--- | :--- |
| `↑` / `↓` ou `j` / `k` | Naviguer dans le menu ou dans la liste active |
| `Tab` ou `←` / `→` | Basculer le focus entre la barre latérale et le panneau principal |
| `Clic gauche` | Sélectionner directement un onglet dans la barre latérale |
| `Molette souris` | Faire défiler le tableau ou les journaux actifs |
| `t` | Changer de thème de couleurs à la volée |
| `z` | Activer / désactiver le mode **Zen** (panneau principal en pleine largeur) |
| `?` | Afficher / fermer la fenêtre d'aide des raccourcis |
| `q` ou `Échap` | Fermer la fenêtre active ou quitter proprement l'application |

### Raccourcis par onglet
- **Processus** : `c` trier par CPU, `m` trier par mémoire, `/` rechercher, `x` terminer le processus sélectionné.
- **Services (`systemd`)** : `f` filtrer les services `failed`, `/` rechercher, `r` rafraîchir.
- **Ports & Connexions** : `l` filtrer les ports `LISTEN`, `/` rechercher, `r` rafraîchir.
- **Conteneurs** : `a` basculer tous / actifs uniquement, `/` rechercher, `s` démarrer/arrêter, `R` redémarrer, `r` rafraîchir.
- **Journaux** : `PageUp` / `PageDown` ou `u` / `d` faire défiler l'historique.
- **Paramètres** : `+` / `-` ajuster la vitesse de rafraîchissement, `a` activer/désactiver les alertes, `n` activer/désactiver les notifications bureau, `T` envoyer une notification de test.

---

## Configuration

Au premier démarrage, **LMDemon** génère automatiquement son fichier de configuration dans `~/.config/lmdemon/config.toml` :

```toml
theme = "CatppuccinMocha"
refresh_ms = 1000

[alerts]
enabled = true
desktop_notifications = true
cpu_percent = 85.0
ram_percent = 90.0
temp_celsius = 85.0
battery_low_percent = 15.0
cooldown_secs = 300
```

---

## Architecture du projet

```text
lmdemon/
├── assets/
│   ├── icon.svg           # Icône vectorielle de l'application
│   └── lmdemon.desktop    # Entrée de menu freedesktop / Cinnamon
├── src/
│   ├── main.rs            # Point d'entrée, gestion du terminal et boucle d'événements
│   ├── cli.rs             # Analyse des arguments CLI (clap)
│   ├── config.rs          # Lecture/écriture de config.toml et seuils d'alertes
│   ├── theme.rs           # Palettes de couleurs et thèmes TUI
│   ├── app.rs             # État global de l'application et historiques
│   ├── system.rs          # Collecte CPU, RAM, disques, réseau, capteurs et batterie
│   ├── alerts.rs          # Moteur d'alertes avec persistance et notifications D-Bus
│   ├── services.rs        # Intégration systemctl et journalctl
│   ├── ports.rs           # Analyse des sockets réseau (ss)
│   ├── containers.rs      # Intégration Docker et Podman
│   └── ui.rs              # Rendu graphique Ratatui (tableaux, jauges, graphiques Braille)
├── tests/                 # Tests d'intégration et tests de rendu TestBackend
├── Cargo.toml             # Dépendances et métadonnées du paquet Debian
└── LICENSE                # Licence Apache-2.0
```

---

## Développement et Tests

```bash
# Vérification rapide et analyse statique stricte
cargo check --all-targets
cargo clippy --all-targets -- -D warnings

# Exécuter l'ensemble des tests unitaires et d'intégration UI
cargo test

# Formater le code
cargo fmt
```

---

## Licence

Ce projet est distribué sous licence **Apache-2.0**. Voir le fichier [LICENSE](LICENSE) pour plus de détails.
