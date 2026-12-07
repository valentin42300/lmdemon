use std::{
    cell::Cell,
    collections::VecDeque,
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use uuid::Uuid;

use crate::{
    alerts::{Alert, AlertManager, BatteryReading},
    config::{AlertThresholds, AppConfig, ConfigStatus, DeckShortcut},
    containers::{ContainerInfo, ContainerSummary, RuntimeKind},
    ports::{SocketInfo, SocketSummary},
    server::{ServerInfo, ServerLog},
    services::{ServiceSummary, ServiceUnit},
    system::{BatteryState, ProcessSnapshot, SystemSnapshot},
    theme::{Theme, ThemeKind},
};

pub const MIN_REFRESH_MS: u64 = 250;
pub const MAX_REFRESH_MS: u64 = 5_000;
pub const REFRESH_STEP_MS: u64 = 250;
pub const LOG_SCROLL_PAGE: usize = 10;
pub const MOUSE_SCROLL_STEP: usize = 3;
pub const HISTORY_LEN: usize = 60;
const MAX_LOG_ENTRIES: usize = 200;
/// How often the alert engine looks for newly failed systemd services.
const ALERT_SERVICE_CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// The dashboard sections shown in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Overview,
    Performance,
    Logs,
    Processes,
    Services,
    Ports,
    Containers,
    Network,
    Settings,
}

impl Section {
    pub const ALL: [Self; 9] = [
        Self::Overview,
        Self::Performance,
        Self::Logs,
        Self::Processes,
        Self::Services,
        Self::Ports,
        Self::Containers,
        Self::Network,
        Self::Settings,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Overview => "Vue d'ensemble",
            Self::Performance => "Performances",
            Self::Logs => "Journaux",
            Self::Processes => "Processus",
            Self::Services => "Services",
            Self::Ports => "Ports & Connexions",
            Self::Containers => "Conteneurs",
            Self::Network => "Réseau & Disques",
            Self::Settings => "Paramètres",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "AVERT",
            Self::Error => "ERREUR",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSort {
    Cpu,
    Memory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessFocus {
    Sidebar,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServicesFocus {
    Sidebar,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortsFocus {
    Sidebar,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainersFocus {
    Sidebar,
    Table,
}

/// Lifecycle action applied to a container, executed by `main`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerActionKind {
    Start,
    Stop,
    Restart,
}

impl ContainerActionKind {
    /// Past participle used in success logs.
    pub const fn past(self) -> &'static str {
        match self {
            Self::Start => "démarré",
            Self::Stop => "arrêté",
            Self::Restart => "redémarré",
        }
    }

    /// Prepositional phrase used in failure logs (`Échec … de …`).
    pub const fn failure(self) -> &'static str {
        match self {
            Self::Start => "du démarrage",
            Self::Stop => "de l'arrêt",
            Self::Restart => "du redémarrage",
        }
    }

    /// Noun used when the action is queued.
    pub const fn request_noun(self) -> &'static str {
        match self {
            Self::Start => "Démarrage",
            Self::Stop => "Arrêt",
            Self::Restart => "Redémarrage",
        }
    }
}

/// A container targeted by a lifecycle action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerTarget {
    pub id: String,
    pub name: String,
}

/// A lifecycle action queued for (or awaiting confirmation before) execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerAction {
    pub kind: ContainerActionKind,
    pub target: ContainerTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillTarget {
    pub pid: u32,
    pub name: String,
}

/// Application state, independent from terminal rendering and system probing.
#[derive(Debug)]
pub struct App {
    selected: usize,
    quit_requested: bool,
    refresh_interval_ms: u64,
    last_refresh: Instant,
    logs: Vec<LogEntry>,
    log_scroll: usize,
    refresh_count: u64,
    system: SystemSnapshot,
    cpu_history: VecDeque<f32>,
    ram_history: VecDeque<f32>,
    temp_history: VecDeque<Option<f32>>,
    process_focus: ProcessFocus,
    process_sort: ProcessSort,
    process_filter: String,
    search_active: bool,
    process_selection: usize,
    pending_kill: Option<KillTarget>,
    kill_request: Option<KillTarget>,
    theme_kind: ThemeKind,
    config_dirty: bool,
    services: Vec<ServiceUnit>,
    services_error: Option<String>,
    services_loaded: bool,
    services_selection: usize,
    services_only_failed: bool,
    services_filter: String,
    services_search_active: bool,
    services_focus: ServicesFocus,
    services_journal: Vec<String>,
    services_journal_error: Option<String>,
    services_journal_unit: Option<String>,
    services_journal_pending: Option<String>,
    services_refresh_requested: bool,
    ports: Vec<SocketInfo>,
    ports_error: Option<String>,
    ports_loaded: bool,
    ports_selection: usize,
    ports_only_listening: bool,
    ports_filter: String,
    ports_search_active: bool,
    ports_focus: PortsFocus,
    ports_refresh_requested: bool,
    containers: Vec<ContainerInfo>,
    containers_error: Option<String>,
    containers_loaded: bool,
    containers_runtime: Option<RuntimeKind>,
    containers_selection: usize,
    containers_only_running: bool,
    containers_filter: String,
    containers_search_active: bool,
    containers_focus: ContainersFocus,
    containers_logs: Vec<String>,
    containers_logs_error: Option<String>,
    containers_logs_id: Option<String>,
    containers_logs_pending: Option<String>,
    containers_refresh_requested: bool,
    pending_container_action: Option<ContainerAction>,
    container_action_request: Option<ContainerAction>,
    alert_thresholds: AlertThresholds,
    alerts: AlertManager,
    pending_notifications: Vec<String>,
    last_alert_service_check: Instant,
    server_token: Option<Uuid>,
    deck_shortcuts: Vec<DeckShortcut>,
    server_info: Option<ServerInfo>,
    server_port: u16,
    server_start_requested: bool,
    server_error: Option<String>,
    show_pairing: bool,
    show_help: bool,
    zen_mode: bool,
    /// Sidebar geometry recorded by `ui` on every frame, for mouse hit-testing.
    sidebar_area: Cell<Option<Rect>>,
}

impl App {
    #[cfg(test)]
    pub fn new(refresh_ms: u64, section: Section, system: SystemSnapshot) -> Self {
        Self::with_theme(
            refresh_ms,
            ThemeKind::Default,
            section,
            system,
            AlertThresholds::default(),
        )
    }

    pub fn with_theme(
        refresh_ms: u64,
        theme_kind: ThemeKind,
        section: Section,
        system: SystemSnapshot,
        alert_thresholds: AlertThresholds,
    ) -> Self {
        let selected = Section::ALL
            .iter()
            .position(|candidate| *candidate == section)
            .unwrap_or(0);
        let refresh_interval_ms = refresh_ms.clamp(MIN_REFRESH_MS, MAX_REFRESH_MS);

        let mut app = Self {
            selected,
            quit_requested: false,
            refresh_interval_ms,
            last_refresh: Instant::now(),
            logs: Vec::new(),
            log_scroll: 0,
            refresh_count: 0,
            system,
            cpu_history: VecDeque::with_capacity(HISTORY_LEN),
            ram_history: VecDeque::with_capacity(HISTORY_LEN),
            temp_history: VecDeque::with_capacity(HISTORY_LEN),
            process_focus: ProcessFocus::Sidebar,
            process_sort: ProcessSort::Cpu,
            process_filter: String::new(),
            search_active: false,
            process_selection: 0,
            pending_kill: None,
            kill_request: None,
            theme_kind,
            config_dirty: false,
            services: Vec::new(),
            services_error: None,
            services_loaded: false,
            services_selection: 0,
            services_only_failed: false,
            services_filter: String::new(),
            services_search_active: false,
            services_focus: if section == Section::Services {
                ServicesFocus::Table
            } else {
                ServicesFocus::Sidebar
            },
            services_journal: Vec::new(),
            services_journal_error: None,
            services_journal_unit: None,
            services_journal_pending: None,
            services_refresh_requested: section == Section::Services,
            ports: Vec::new(),
            ports_error: None,
            ports_loaded: false,
            ports_selection: 0,
            ports_only_listening: false,
            ports_filter: String::new(),
            ports_search_active: false,
            ports_focus: if section == Section::Ports {
                PortsFocus::Table
            } else {
                PortsFocus::Sidebar
            },
            ports_refresh_requested: section == Section::Ports,
            containers: Vec::new(),
            containers_error: None,
            containers_loaded: false,
            containers_runtime: None,
            containers_selection: 0,
            containers_only_running: false,
            containers_filter: String::new(),
            containers_search_active: false,
            containers_focus: if section == Section::Containers {
                ContainersFocus::Table
            } else {
                ContainersFocus::Sidebar
            },
            containers_logs: Vec::new(),
            containers_logs_error: None,
            containers_logs_id: None,
            containers_logs_pending: None,
            containers_refresh_requested: section == Section::Containers,
            pending_container_action: None,
            container_action_request: None,
            alert_thresholds,
            alerts: AlertManager::new(alert_thresholds),
            pending_notifications: Vec::new(),
            server_token: None,
            deck_shortcuts: Vec::new(),
            server_info: None,
            server_port: 8765,
            server_start_requested: false,
            server_error: None,
            show_pairing: false,
            show_help: false,
            zen_mode: false,
            sidebar_area: Cell::new(None),
            last_alert_service_check: Instant::now()
                .checked_sub(ALERT_SERVICE_CHECK_INTERVAL)
                .unwrap_or_else(Instant::now),
        };

        let initial_cpu = app.system().global_cpu_usage;
        push_history(&mut app.cpu_history, initial_cpu);
        let initial_ram = (app.system().memory_ratio() * 100.0) as f32;
        push_history(&mut app.ram_history, initial_ram);
        let initial_temp = app.system().max_temperature();
        push_optional_history(&mut app.temp_history, initial_temp);

        app.push_log(LogLevel::Info, "Démarrage de l'application");
        app.push_log(
            LogLevel::Info,
            format!("Intervalle de rafraîchissement : {refresh_interval_ms} ms"),
        );
        let initial_section = section.title();
        app.push_log(
            LogLevel::Info,
            format!("Section initiale : {initial_section}"),
        );
        let process_count = app.system().processes.len();
        app.push_log(
            LogLevel::Info,
            format!("{process_count} processus détectés"),
        );

        let interface_count = app.system().networks.len();
        app.push_log(
            LogLevel::Info,
            format!("{interface_count} interface(s) réseau détectée(s)"),
        );
        let disk_count = app.system().disks.len();
        app.push_log(
            LogLevel::Info,
            format!("{disk_count} partition(s) montée(s) détectée(s)"),
        );

        let sensor_count = app.system().thermal.len();
        app.push_log(
            LogLevel::Info,
            format!("{sensor_count} sonde(s) thermique(s) détectée(s)"),
        );
        if app.system().battery.is_none() {
            app.push_log(
                LogLevel::Info,
                "Aucune batterie détectée — alimentation secteur",
            );
        }

        if section == Section::Services {
            app.push_log(LogLevel::Info, "Chargement des services systemd…");
        }
        if section == Section::Ports {
            app.push_log(LogLevel::Info, "Chargement des ports et connexions…");
        }

        if app.system().core_usages.is_empty() {
            app.push_log(LogLevel::Error, "Aucun cœur CPU détecté");
        }
        if app.system().memory_total == 0 {
            app.push_log(LogLevel::Warn, "Mémoire totale indisponible");
        }

        app
    }

    pub const fn selected(&self) -> usize {
        self.selected
    }

    pub const fn section(&self) -> Section {
        Section::ALL[self.selected]
    }

    pub const fn should_quit(&self) -> bool {
        self.quit_requested
    }

    pub const fn refresh_ms(&self) -> u64 {
        self.refresh_interval_ms
    }

    pub const fn refresh_count(&self) -> u64 {
        self.refresh_count
    }

    pub const fn system(&self) -> &SystemSnapshot {
        &self.system
    }

    pub const fn log_scroll(&self) -> usize {
        self.log_scroll
    }

    pub fn cpu_history(&self) -> &VecDeque<f32> {
        &self.cpu_history
    }

    pub fn ram_history(&self) -> &VecDeque<f32> {
        &self.ram_history
    }

    pub fn temp_history(&self) -> &VecDeque<Option<f32>> {
        &self.temp_history
    }

    pub const fn process_focus(&self) -> ProcessFocus {
        self.process_focus
    }

    pub const fn process_sort(&self) -> ProcessSort {
        self.process_sort
    }

    pub const fn process_selection(&self) -> usize {
        self.process_selection
    }

    pub fn process_filter(&self) -> &str {
        &self.process_filter
    }

    pub const fn search_active(&self) -> bool {
        self.search_active
    }

    pub const fn show_help(&self) -> bool {
        self.show_help
    }

    pub const fn zen_mode(&self) -> bool {
        self.zen_mode
    }

    /// Sidebar geometry recorded by `ui` on every frame (`None` in Zen mode).
    pub(crate) fn record_sidebar_area(&self, area: Option<Rect>) {
        self.sidebar_area.set(area);
    }

    pub fn pending_kill(&self) -> Option<&KillTarget> {
        self.pending_kill.as_ref()
    }

    pub const fn theme_kind(&self) -> ThemeKind {
        self.theme_kind
    }

    pub fn theme(&self) -> Theme {
        self.theme_kind.theme()
    }

    /// Preferences to persist after a theme, interval or alert change.
    pub fn config(&self) -> AppConfig {
        AppConfig {
            theme: self.theme_kind,
            refresh_ms: self.refresh_interval_ms,
            alerts: self.alert_thresholds,
            server_token: self.server_token,
            deck_shortcuts: self.deck_shortcuts.clone(),
        }
    }

    /// Returns whether the on-disk configuration must be rewritten.
    pub fn take_config_dirty(&mut self) -> bool {
        std::mem::take(&mut self.config_dirty)
    }

    pub fn log_config_status(&mut self, status: ConfigStatus) {
        let message = status.message();

        if status == ConfigStatus::Loaded {
            let path = crate::config::path_label();
            self.push_log(LogLevel::Info, format!("{message} : {path}"));
        } else if status.is_warning() {
            self.push_log(LogLevel::Warn, message);
        } else {
            self.push_log(LogLevel::Info, message);
        }
    }

    pub fn record_config_saved(&mut self, path: &Path) {
        self.push_log(
            LogLevel::Info,
            format!("Configuration enregistrée : {}", path.display()),
        );
    }

    pub fn record_config_error(&mut self, error: &str) {
        self.push_log(
            LogLevel::Error,
            format!("Sauvegarde de la configuration impossible : {error}"),
        );
    }

    pub fn next_theme(&mut self) {
        self.set_theme(self.theme_kind.next());
    }

    pub fn previous_theme(&mut self) {
        self.set_theme(self.theme_kind.prev());
    }

    fn set_theme(&mut self, theme: ThemeKind) {
        if theme == self.theme_kind {
            return;
        }

        self.theme_kind = theme;
        self.config_dirty = true;
        self.push_log(LogLevel::Info, format!("Thème : {}", theme.name()));
    }

    /// Thresholds currently driving the alert engine, shown in Settings.
    pub const fn alert_thresholds(&self) -> AlertThresholds {
        self.alert_thresholds
    }

    /// Alerts currently above their threshold, shown in the header banner.
    pub fn active_alerts(&self) -> &[Alert] {
        self.alerts.active()
    }

    /// Persists the LAN token so the same pairing URL survives a restart.
    pub fn set_server_token(&mut self, token: Uuid) {
        self.server_token = Some(token);
    }

    pub const fn server_token_value(&self) -> Option<Uuid> {
        self.server_token
    }

    pub const fn server_port(&self) -> u16 {
        self.server_port
    }

    pub fn set_server_port(&mut self, port: u16) {
        self.server_port = port;
    }

    /// Asks the event loop to start the LAN server on the next iteration.
    pub fn request_server_start(&mut self) {
        self.server_start_requested = true;
        self.server_error = None;
    }

    pub fn take_server_start_request(&mut self) -> bool {
        std::mem::take(&mut self.server_start_requested)
    }

    /// Keeps the Control Deck shortcuts across configuration saves.
    pub fn set_deck_shortcuts(&mut self, shortcuts: Vec<DeckShortcut>) {
        self.deck_shortcuts = shortcuts;
    }

    pub fn set_server_info(&mut self, info: ServerInfo) {
        self.push_log(LogLevel::Info, format!("Serveur local : {}", info.url));
        self.server_info = Some(info);
        self.server_error = None;
    }

    pub fn server_info(&self) -> Option<&ServerInfo> {
        self.server_info.as_ref()
    }

    /// Last server start failure, shown in the pairing pop-up.
    pub fn server_error(&self) -> Option<&str> {
        self.server_error.as_deref()
    }

    pub const fn show_pairing(&self) -> bool {
        self.show_pairing
    }

    pub fn record_server_log(&mut self, log: &ServerLog) {
        let level = if log.error {
            LogLevel::Error
        } else {
            LogLevel::Info
        };
        self.push_log(level, format!("[SERVEUR] {}", log.message));
    }

    pub fn record_server_error(&mut self, error: &str) {
        self.server_error = Some(error.to_owned());
        self.push_log(
            LogLevel::Error,
            format!("Serveur local indisponible : {error}"),
        );
    }

    fn toggle_pairing(&mut self) {
        if self.show_pairing {
            self.show_pairing = false;
            return;
        }
        if self.server_info.is_none() {
            self.request_server_start();
            self.show_pairing = true;
            self.push_log(LogLevel::Info, "Démarrage du serveur local…");
            return;
        }
        self.show_pairing = true;
    }

    /// Desktop notifications queued by the alert engine, sent by `main`.
    pub fn take_alert_notifications(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_notifications)
    }

    /// Whether the periodic `systemctl` scan for failed services is due.
    pub fn alert_services_check_due(&self) -> bool {
        self.alert_thresholds.enabled
            && self.last_alert_service_check.elapsed() >= ALERT_SERVICE_CHECK_INTERVAL
    }

    fn mark_alert_services_checked(&mut self) {
        self.last_alert_service_check = Instant::now();
    }

    /// Feeds a service list to the alert engine without touching the Services tab.
    pub fn observe_alert_services(&mut self, units: &[ServiceUnit]) {
        self.mark_alert_services_checked();
        if !self.alert_thresholds.enabled {
            return;
        }

        let fired = self.alerts.observe_services(units, Instant::now());
        self.handle_fired_alerts(fired);
    }

    pub fn skip_alert_services_check(&mut self) {
        self.mark_alert_services_checked();
    }

    fn toggle_alerts_enabled(&mut self) {
        self.alert_thresholds.enabled = !self.alert_thresholds.enabled;
        self.alerts.set_thresholds(self.alert_thresholds);
        self.config_dirty = true;

        if self.alert_thresholds.enabled {
            self.last_alert_service_check = Instant::now()
                .checked_sub(ALERT_SERVICE_CHECK_INTERVAL)
                .unwrap_or_else(Instant::now);
            self.push_log(LogLevel::Info, "Alertes activées");
        } else {
            self.push_log(LogLevel::Info, "Alertes désactivées");
        }
    }

    fn toggle_desktop_notifications(&mut self) {
        self.alert_thresholds.desktop_notifications = !self.alert_thresholds.desktop_notifications;
        self.config_dirty = true;

        let label = if self.alert_thresholds.desktop_notifications {
            "Notifications bureau activées"
        } else {
            "Notifications bureau désactivées"
        };
        self.push_log(LogLevel::Info, label);
    }

    fn test_desktop_notification(&mut self) {
        let message = "Notification de test — lmdemon".to_owned();
        self.pending_notifications.push(message);
        self.push_log(LogLevel::Info, "[ALERTE] Notification de test envoyée");
    }

    fn handle_fired_alerts(&mut self, fired: Vec<Alert>) {
        for alert in fired {
            self.push_log(LogLevel::Error, format!("[ALERTE] {}", alert.message));
            if self.alert_thresholds.desktop_notifications {
                self.pending_notifications.push(alert.message);
            }
        }
    }

    fn evaluate_alerts(&mut self) {
        if !self.alert_thresholds.enabled {
            return;
        }

        let cpu = self.system.global_cpu_usage;
        let ram = (self.system.memory_ratio() * 100.0) as f32;
        let temperature = self.system.max_temperature();
        let battery = self.system.battery.as_ref().map(|battery| BatteryReading {
            charge_percent: battery.charge_percent,
            charging: battery.state == BatteryState::Charging,
        });

        let fired = self
            .alerts
            .observe(cpu, ram, temperature, battery, Instant::now());
        self.handle_fired_alerts(fired);
    }

    /// Log entries visible in a viewport of `height` lines, honouring the scroll offset.
    pub fn visible_logs(&self, height: usize) -> &[LogEntry] {
        let end = self.logs.len().saturating_sub(self.log_scroll);
        let start = end.saturating_sub(height);
        &self.logs[start..end]
    }

    /// Processes matching the current filter, sorted according to the active sort.
    pub fn visible_processes(&self) -> Vec<&ProcessSnapshot> {
        let filter = self.process_filter.to_lowercase();
        let mut processes: Vec<&ProcessSnapshot> = self
            .system
            .processes
            .iter()
            .filter(|process| filter.is_empty() || process.name.to_lowercase().contains(&filter))
            .collect();

        match self.process_sort {
            ProcessSort::Cpu => processes.sort_by(|left, right| {
                right
                    .cpu_usage
                    .total_cmp(&left.cpu_usage)
                    .then_with(|| left.pid.cmp(&right.pid))
            }),
            ProcessSort::Memory => processes.sort_by(|left, right| {
                right
                    .memory
                    .cmp(&left.memory)
                    .then_with(|| left.pid.cmp(&right.pid))
            }),
        }

        processes
    }

    /// Services matching the active failed-only and text filters.
    pub fn visible_services(&self) -> Vec<&ServiceUnit> {
        crate::services::filter_services(
            &self.services,
            self.services_only_failed,
            &self.services_filter,
        )
    }

    pub const fn services_loaded(&self) -> bool {
        self.services_loaded
    }

    pub fn services_error(&self) -> Option<&str> {
        self.services_error.as_deref()
    }

    pub const fn services_selection(&self) -> usize {
        self.services_selection
    }

    pub const fn services_only_failed(&self) -> bool {
        self.services_only_failed
    }

    pub fn services_filter(&self) -> &str {
        &self.services_filter
    }

    pub const fn services_search_active(&self) -> bool {
        self.services_search_active
    }

    pub const fn services_focus(&self) -> ServicesFocus {
        self.services_focus
    }

    pub fn services_journal(&self) -> &[String] {
        &self.services_journal
    }

    pub fn services_journal_error(&self) -> Option<&str> {
        self.services_journal_error.as_deref()
    }

    pub fn services_journal_unit(&self) -> Option<&str> {
        self.services_journal_unit.as_deref()
    }

    pub fn services_summary(&self) -> ServiceSummary {
        crate::services::summarize(&self.services)
    }

    /// Asks the event loop to run `systemctl` again on the next iteration.
    pub fn request_services_refresh(&mut self) {
        self.services_refresh_requested = true;
    }

    pub fn take_services_refresh_request(&mut self) -> bool {
        std::mem::take(&mut self.services_refresh_requested)
    }

    /// Unit whose `journalctl` output should be fetched next, if any.
    pub fn take_services_journal_request(&mut self) -> Option<String> {
        self.services_journal_pending.take()
    }

    /// Stores a fresh service list, keeping the previously selected unit when possible.
    pub fn apply_services(&mut self, units: Vec<ServiceUnit>) {
        self.observe_alert_services(&units);

        let previous_unit = self.selected_service_unit();
        self.services = units;
        self.services_error = None;
        self.services_loaded = true;

        let selection = match previous_unit {
            Some(unit) => self
                .visible_services()
                .iter()
                .position(|service| service.unit == unit)
                .unwrap_or(0),
            None => 0,
        };
        let count = self.visible_services().len();
        self.services_selection = selection.min(count.saturating_sub(1));

        let summary = self.services_summary();
        let message = format!(
            "{} service(s) systemd — {} actif(s), {} en échec",
            summary.total, summary.active, summary.failed
        );
        let level = if summary.failed > 0 {
            LogLevel::Warn
        } else {
            LogLevel::Info
        };
        self.push_log(level, message);

        self.services_journal.clear();
        self.services_journal_error = None;
        self.services_journal_unit = None;
        self.request_journal_for_selection();
    }

    pub fn record_services_error(&mut self, error: &str) {
        self.services_loaded = true;
        self.services_error = Some(error.to_owned());
        self.push_log(
            LogLevel::Warn,
            format!("Services systemd indisponibles : {error}"),
        );
    }

    pub fn apply_services_journal(&mut self, unit: &str, lines: Vec<String>) {
        if self.selected_service_unit().as_deref() != Some(unit) {
            return;
        }

        self.services_journal = lines;
        self.services_journal_error = None;
        self.services_journal_unit = Some(unit.to_owned());
    }

    pub fn record_services_journal_error(&mut self, unit: &str, error: &str) {
        if self.selected_service_unit().as_deref() != Some(unit) {
            return;
        }

        self.services_journal.clear();
        self.services_journal_error = Some(error.to_owned());
        self.services_journal_unit = Some(unit.to_owned());
        self.push_log(
            LogLevel::Warn,
            format!("Aperçu journalctl indisponible pour {unit} : {error}"),
        );
    }

    fn selected_service_unit(&self) -> Option<String> {
        self.visible_services()
            .get(self.services_selection)
            .map(|service| service.unit.clone())
    }

    fn request_journal_for_selection(&mut self) {
        match self.selected_service_unit() {
            Some(unit) => {
                if self.services_journal_unit.as_deref() != Some(unit.as_str()) {
                    self.services_journal.clear();
                    self.services_journal_error = None;
                    self.services_journal_unit = Some(unit.clone());
                }
                self.services_journal_pending = Some(unit);
            }
            None => {
                self.services_journal_pending = None;
                self.services_journal.clear();
                self.services_journal_error = None;
                self.services_journal_unit = None;
            }
        }
    }

    fn select_service_next(&mut self) {
        let count = self.visible_services().len();
        if count == 0 {
            return;
        }

        let next = (self.services_selection + 1) % count;
        if next != self.services_selection {
            self.services_selection = next;
            self.request_journal_for_selection();
        }
    }

    fn select_service_previous(&mut self) {
        let count = self.visible_services().len();
        if count == 0 {
            return;
        }

        let previous = (self.services_selection + count - 1) % count;
        if previous != self.services_selection {
            self.services_selection = previous;
            self.request_journal_for_selection();
        }
    }

    fn toggle_services_failed_filter(&mut self) {
        self.services_only_failed = !self.services_only_failed;
        self.services_selection = 0;
        self.request_journal_for_selection();

        let label = if self.services_only_failed {
            "échecs uniquement"
        } else {
            "tous les services"
        };
        self.push_log(LogLevel::Info, format!("Filtre services : {label}"));
    }

    fn toggle_services_focus(&mut self) {
        self.services_focus = match self.services_focus {
            ServicesFocus::Sidebar => ServicesFocus::Table,
            ServicesFocus::Table => ServicesFocus::Sidebar,
        };
    }

    /// Sockets matching the active listening-only and text filters.
    pub fn visible_ports(&self) -> Vec<&SocketInfo> {
        crate::ports::filter_sockets(&self.ports, self.ports_only_listening, &self.ports_filter)
    }

    pub const fn ports_loaded(&self) -> bool {
        self.ports_loaded
    }

    pub fn ports_error(&self) -> Option<&str> {
        self.ports_error.as_deref()
    }

    pub const fn ports_selection(&self) -> usize {
        self.ports_selection
    }

    pub const fn ports_only_listening(&self) -> bool {
        self.ports_only_listening
    }

    pub fn ports_filter(&self) -> &str {
        &self.ports_filter
    }

    pub const fn ports_search_active(&self) -> bool {
        self.ports_search_active
    }

    pub const fn ports_focus(&self) -> PortsFocus {
        self.ports_focus
    }

    pub fn ports_summary(&self) -> SocketSummary {
        crate::ports::summarize(&self.ports)
    }

    /// Asks the event loop to run `ss` again on the next iteration.
    pub fn request_ports_refresh(&mut self) {
        self.ports_refresh_requested = true;
    }

    pub fn take_ports_refresh_request(&mut self) -> bool {
        std::mem::take(&mut self.ports_refresh_requested)
    }

    /// Stores a fresh socket list and clamps the selection to the new view.
    pub fn apply_ports(&mut self, sockets: Vec<SocketInfo>) {
        self.ports = sockets;
        self.ports_error = None;
        self.ports_loaded = true;

        let count = self.visible_ports().len();
        self.ports_selection = self.ports_selection.min(count.saturating_sub(1));

        let summary = self.ports_summary();
        self.push_log(
            LogLevel::Info,
            format!(
                "{} socket(s) — {} en écoute, {} établie(s)",
                summary.total, summary.listening, summary.established
            ),
        );
    }

    pub fn record_ports_error(&mut self, error: &str) {
        self.ports_loaded = true;
        self.ports_error = Some(error.to_owned());
        self.push_log(
            LogLevel::Warn,
            format!("Ports et connexions indisponibles : {error}"),
        );
    }

    fn select_port_next(&mut self) {
        let count = self.visible_ports().len();
        if count == 0 {
            return;
        }

        self.ports_selection = (self.ports_selection + 1) % count;
    }

    fn select_port_previous(&mut self) {
        let count = self.visible_ports().len();
        if count == 0 {
            return;
        }

        self.ports_selection = (self.ports_selection + count - 1) % count;
    }

    fn toggle_ports_listening(&mut self) {
        self.ports_only_listening = !self.ports_only_listening;
        self.ports_selection = 0;

        let label = if self.ports_only_listening {
            "écoute uniquement"
        } else {
            "tous les sockets"
        };
        self.push_log(LogLevel::Info, format!("Filtre ports : {label}"));
    }

    fn toggle_ports_focus(&mut self) {
        self.ports_focus = match self.ports_focus {
            PortsFocus::Sidebar => PortsFocus::Table,
            PortsFocus::Table => PortsFocus::Sidebar,
        };
    }

    /// Containers matching the active running-only and text filters.
    pub fn visible_containers(&self) -> Vec<&ContainerInfo> {
        crate::containers::filter_containers(
            &self.containers,
            self.containers_only_running,
            &self.containers_filter,
        )
    }

    pub const fn containers_loaded(&self) -> bool {
        self.containers_loaded
    }

    pub fn containers_error(&self) -> Option<&str> {
        self.containers_error.as_deref()
    }

    pub const fn containers_runtime(&self) -> Option<RuntimeKind> {
        self.containers_runtime
    }

    pub const fn containers_selection(&self) -> usize {
        self.containers_selection
    }

    pub const fn containers_only_running(&self) -> bool {
        self.containers_only_running
    }

    pub fn containers_filter(&self) -> &str {
        &self.containers_filter
    }

    pub const fn containers_search_active(&self) -> bool {
        self.containers_search_active
    }

    pub const fn containers_focus(&self) -> ContainersFocus {
        self.containers_focus
    }

    pub fn containers_logs(&self) -> &[String] {
        &self.containers_logs
    }

    pub fn containers_logs_error(&self) -> Option<&str> {
        self.containers_logs_error.as_deref()
    }

    pub fn containers_logs_id(&self) -> Option<&str> {
        self.containers_logs_id.as_deref()
    }

    pub fn containers_summary(&self) -> ContainerSummary {
        crate::containers::summarize(&self.containers)
    }

    pub fn pending_container_action(&self) -> Option<&ContainerAction> {
        self.pending_container_action.as_ref()
    }

    /// Asks the event loop to run `ps -a` again on the next iteration.
    pub fn request_containers_refresh(&mut self) {
        self.containers_refresh_requested = true;
    }

    pub fn take_containers_refresh_request(&mut self) -> bool {
        std::mem::take(&mut self.containers_refresh_requested)
    }

    /// ID whose `logs` output should be fetched next, if any.
    pub fn take_containers_logs_request(&mut self) -> Option<String> {
        self.containers_logs_pending.take()
    }

    /// Stores a fresh container list, keeping the previously selected ID.
    pub fn apply_containers(&mut self, runtime: RuntimeKind, containers: Vec<ContainerInfo>) {
        self.containers_runtime = Some(runtime);
        self.containers = containers;
        self.containers_error = None;
        self.containers_loaded = true;

        let previous_id = self.selected_container_id();
        let selection = match previous_id {
            Some(id) => self
                .visible_containers()
                .iter()
                .position(|container| container.id == id)
                .unwrap_or(0),
            None => 0,
        };
        let count = self.visible_containers().len();
        self.containers_selection = selection.min(count.saturating_sub(1));

        let summary = self.containers_summary();
        let label = runtime.label();
        self.push_log(
            LogLevel::Info,
            format!(
                "{label} : {} conteneur(s) — {} actif(s)",
                summary.total, summary.running
            ),
        );

        self.containers_logs.clear();
        self.containers_logs_error = None;
        self.request_logs_for_selection();
    }

    pub fn record_containers_error(&mut self, error: &str) {
        self.containers_runtime = None;
        self.containers_loaded = true;
        self.containers_error = Some(error.to_owned());
        self.push_log(
            LogLevel::Warn,
            format!("Conteneurs indisponibles : {error}"),
        );
    }

    pub fn apply_containers_logs(&mut self, id: &str, lines: Vec<String>) {
        if self.selected_container_id().as_deref() != Some(id) {
            return;
        }

        self.containers_logs = lines;
        self.containers_logs_error = None;
        self.containers_logs_id = Some(id.to_owned());
    }

    pub fn record_containers_logs_error(&mut self, id: &str, error: &str) {
        if self.selected_container_id().as_deref() != Some(id) {
            return;
        }

        self.containers_logs.clear();
        self.containers_logs_error = Some(error.to_owned());
        self.containers_logs_id = Some(id.to_owned());
        self.push_log(
            LogLevel::Warn,
            format!("Logs indisponibles pour {id} : {error}"),
        );
    }

    fn selected_container_id(&self) -> Option<String> {
        self.visible_containers()
            .get(self.containers_selection)
            .map(|container| container.id.clone())
    }

    fn request_logs_for_selection(&mut self) {
        match self.selected_container_id() {
            Some(id) => {
                if self.containers_logs_id.as_deref() != Some(id.as_str()) {
                    self.containers_logs.clear();
                    self.containers_logs_error = None;
                    self.containers_logs_id = Some(id.clone());
                }
                self.containers_logs_pending = Some(id);
            }
            None => {
                self.containers_logs_pending = None;
                self.containers_logs.clear();
                self.containers_logs_error = None;
                self.containers_logs_id = None;
            }
        }
    }

    fn select_container_next(&mut self) {
        let count = self.visible_containers().len();
        if count == 0 {
            return;
        }

        let next = (self.containers_selection + 1) % count;
        if next != self.containers_selection {
            self.containers_selection = next;
            self.request_logs_for_selection();
        }
    }

    fn select_container_previous(&mut self) {
        let count = self.visible_containers().len();
        if count == 0 {
            return;
        }

        let previous = (self.containers_selection + count - 1) % count;
        if previous != self.containers_selection {
            self.containers_selection = previous;
            self.request_logs_for_selection();
        }
    }

    fn toggle_containers_running_filter(&mut self) {
        self.containers_only_running = !self.containers_only_running;
        self.containers_selection = 0;
        self.request_logs_for_selection();

        let label = if self.containers_only_running {
            "en cours d'exécution uniquement"
        } else {
            "tous les conteneurs"
        };
        self.push_log(LogLevel::Info, format!("Filtre conteneurs : {label}"));
    }

    fn toggle_containers_focus(&mut self) {
        self.containers_focus = match self.containers_focus {
            ContainersFocus::Sidebar => ContainersFocus::Table,
            ContainersFocus::Table => ContainersFocus::Sidebar,
        };
    }

    /// Starts (or asks to stop) the selected container, from the `s` key.
    fn begin_container_stop_or_start(&mut self) {
        let Some((running, target)) = self
            .visible_containers()
            .get(self.containers_selection)
            .map(|container| {
                (
                    container.is_running(),
                    ContainerTarget {
                        id: container.id.clone(),
                        name: container.name.clone(),
                    },
                )
            })
        else {
            return;
        };

        if running {
            let name = target.name.clone();
            self.pending_container_action = Some(ContainerAction {
                kind: ContainerActionKind::Stop,
                target,
            });
            self.push_log(
                LogLevel::Info,
                format!("Confirmation demandée pour arrêter {name}"),
            );
        } else {
            let name = target.name.clone();
            self.push_log(LogLevel::Info, format!("Démarrage demandé : {name}"));
            self.container_action_request = Some(ContainerAction {
                kind: ContainerActionKind::Start,
                target,
            });
        }
    }

    /// Asks to restart the selected container (always confirmed).
    fn begin_container_restart(&mut self) {
        let Some(target) = self
            .visible_containers()
            .get(self.containers_selection)
            .map(|container| ContainerTarget {
                id: container.id.clone(),
                name: container.name.clone(),
            })
        else {
            return;
        };

        let name = target.name.clone();
        self.pending_container_action = Some(ContainerAction {
            kind: ContainerActionKind::Restart,
            target,
        });
        self.push_log(
            LogLevel::Info,
            format!("Confirmation demandée pour redémarrer {name}"),
        );
    }

    fn handle_container_confirmation(&mut self, key: KeyCode) {
        match key {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.confirm_container_action();
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.cancel_container_action();
            }
            _ => {}
        }
    }

    fn confirm_container_action(&mut self) {
        let Some(action) = self.pending_container_action.take() else {
            return;
        };

        let noun = action.kind.request_noun();
        let name = action.target.name.as_str();
        self.push_log(LogLevel::Info, format!("{noun} demandé : {name}"));
        self.container_action_request = Some(action);
    }

    fn cancel_container_action(&mut self) {
        let Some(action) = self.pending_container_action.take() else {
            return;
        };

        let name = action.target.name.as_str();
        self.push_log(LogLevel::Info, format!("Action annulée : {name}"));
    }

    pub fn take_container_action_request(&mut self) -> Option<ContainerAction> {
        self.container_action_request.take()
    }

    pub fn record_container_action_result(
        &mut self,
        action: &ContainerAction,
        result: Result<String, String>,
    ) {
        let name = action.target.name.as_str();

        match result {
            Ok(_) => self.push_log(
                LogLevel::Info,
                format!("Conteneur {} : {name}", action.kind.past()),
            ),
            Err(error) => self.push_log(
                LogLevel::Error,
                format!("Échec {} de {name} : {error}", action.kind.failure()),
            ),
        }
    }

    fn handle_containers_search_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => {
                self.containers_search_active = false;
                self.containers_filter.clear();
                self.containers_selection = 0;
                self.request_logs_for_selection();
                self.push_log(LogLevel::Info, "Recherche conteneurs effacée");
            }
            KeyCode::Enter => {
                self.containers_search_active = false;
                if !self.containers_filter.is_empty() {
                    let filter = self.containers_filter.clone();
                    self.push_log(
                        LogLevel::Info,
                        format!("Filtre conteneurs appliqué : {filter}"),
                    );
                }
            }
            KeyCode::Backspace => {
                if self.containers_filter.pop().is_some() {
                    self.containers_selection = 0;
                    self.request_logs_for_selection();
                }
            }
            KeyCode::Char(character) if !character.is_control() => {
                self.containers_filter.push(character);
                self.containers_selection = 0;
                self.request_logs_for_selection();
            }
            _ => {}
        }
    }

    fn after_section_change(&mut self) {
        self.services_search_active = false;
        self.ports_search_active = false;

        match self.section() {
            Section::Services => {
                self.services_focus = ServicesFocus::Table;
                self.request_services_refresh();
                if !self.services_loaded {
                    self.push_log(LogLevel::Info, "Chargement des services systemd…");
                }
            }
            Section::Ports => {
                self.ports_focus = PortsFocus::Table;
                self.request_ports_refresh();
                if !self.ports_loaded {
                    self.push_log(LogLevel::Info, "Chargement des ports et connexions…");
                }
            }
            Section::Containers => {
                self.containers_focus = ContainersFocus::Table;
                self.request_containers_refresh();
                if !self.containers_loaded {
                    self.push_log(LogLevel::Info, "Chargement des conteneurs…");
                }
            }
            _ => {}
        }
    }

    pub fn time_until_refresh(&self) -> Duration {
        self.refresh_duration()
            .saturating_sub(self.last_refresh.elapsed())
    }

    pub fn should_refresh(&self) -> bool {
        self.last_refresh.elapsed() >= self.refresh_duration()
    }

    /// Stores a new system snapshot and records the refresh in the internal log.
    pub fn apply_snapshot(&mut self, system: SystemSnapshot) {
        self.system = system;
        self.last_refresh = Instant::now();
        self.refresh_count = self.refresh_count.saturating_add(1);

        push_history(&mut self.cpu_history, self.system.global_cpu_usage);
        let ram_percentage = (self.system.memory_ratio() * 100.0) as f32;
        push_history(&mut self.ram_history, ram_percentage);
        let max_temperature = self.system.max_temperature();
        push_optional_history(&mut self.temp_history, max_temperature);

        let process_count = self.visible_processes().len();
        self.process_selection = self.process_selection.min(process_count.saturating_sub(1));

        self.evaluate_alerts();

        let count = self.refresh_count;
        self.push_log(
            LogLevel::Debug,
            format!("Métriques système mises à jour (#{count})"),
        );
    }

    pub fn take_kill_request(&mut self) -> Option<KillTarget> {
        self.kill_request.take()
    }

    pub fn record_kill_result(&mut self, target: &KillTarget, result: Result<(), String>) {
        let pid = target.pid;
        let name = target.name.as_str();

        match result {
            Ok(()) => self.push_log(
                LogLevel::Info,
                format!("Processus terminé : {name} (PID {pid})"),
            ),
            Err(error) => self.push_log(
                LogLevel::Error,
                format!("Échec de la terminaison de {name} (PID {pid}) : {error}"),
            ),
        }
    }

    fn toggle_help(&mut self) {
        self.show_help = !self.show_help;
    }

    fn toggle_zen(&mut self) {
        self.zen_mode = !self.zen_mode;
        let label = if self.zen_mode {
            "Mode Zen activé"
        } else {
            "Mode Zen désactivé"
        };
        self.push_log(LogLevel::Info, label);
    }

    fn handle_help_key(&mut self, key: KeyCode) {
        // The help popup is modal: only these keys close it, nothing else acts.
        if matches!(key, KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q')) {
            self.show_help = false;
        }
    }

    /// Routes a crossterm mouse event to selection or scrolling.
    pub fn handle_mouse(&mut self, event: MouseEvent) {
        if self.show_help || self.show_pairing {
            return;
        }

        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.handle_mouse_click(event.column, event.row);
            }
            MouseEventKind::ScrollDown => self.handle_mouse_scroll(true, event.column, event.row),
            MouseEventKind::ScrollUp => self.handle_mouse_scroll(false, event.column, event.row),
            _ => {}
        }
    }

    fn sidebar_hit(&self, column: u16, row: u16) -> bool {
        self.sidebar_area.get().is_some_and(|area| {
            column >= area.x
                && column < area.x.saturating_add(area.width)
                && row > area.y
                && row < area.y.saturating_add(area.height)
        })
    }

    fn handle_mouse_click(&mut self, column: u16, row: u16) {
        let Some(area) = self.sidebar_area.get() else {
            return;
        };
        if !self.sidebar_hit(column, row) {
            return;
        }

        // One list row per section, right below the top border/title.
        let index = usize::from(row - area.y - 1);
        if index >= Section::ALL.len() || index == self.selected {
            return;
        }

        self.selected = index;
        self.log_section_change();
        self.after_section_change();
    }

    fn handle_mouse_scroll(&mut self, down: bool, column: u16, row: u16) {
        if self.sidebar_hit(column, row) {
            if down {
                self.select_next();
            } else {
                self.select_previous();
            }
            return;
        }

        match self.section() {
            Section::Processes if self.process_focus == ProcessFocus::Table => {
                if down {
                    self.select_process_next();
                } else {
                    self.select_process_previous();
                }
            }
            Section::Services if self.services_focus == ServicesFocus::Table => {
                if down {
                    self.select_service_next();
                } else {
                    self.select_service_previous();
                }
            }
            Section::Ports if self.ports_focus == PortsFocus::Table => {
                if down {
                    self.select_port_next();
                } else {
                    self.select_port_previous();
                }
            }
            Section::Containers if self.containers_focus == ContainersFocus::Table => {
                if down {
                    self.select_container_next();
                } else {
                    self.select_container_previous();
                }
            }
            Section::Logs => {
                if down {
                    self.scroll_logs_down(MOUSE_SCROLL_STEP);
                } else {
                    self.scroll_logs_up(MOUSE_SCROLL_STEP);
                }
            }
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyCode) {
        if self.show_pairing {
            if matches!(key, KeyCode::Esc | KeyCode::Char('P') | KeyCode::Char('q')) {
                self.show_pairing = false;
            }
            return;
        }

        if self.show_help {
            self.handle_help_key(key);
            return;
        }

        if self.pending_kill.is_some() {
            self.handle_kill_confirmation(key);
            return;
        }

        if self.pending_container_action.is_some() {
            self.handle_container_confirmation(key);
            return;
        }

        if self.services_search_active {
            self.handle_services_search_key(key);
            return;
        }

        if self.ports_search_active {
            self.handle_ports_search_key(key);
            return;
        }

        if self.containers_search_active {
            self.handle_containers_search_key(key);
            return;
        }

        if self.search_active {
            self.handle_search_key(key);
            return;
        }

        match key {
            KeyCode::Up | KeyCode::Char('k') => self.navigate_up(),
            KeyCode::Down | KeyCode::Char('j') => self.navigate_down(),
            KeyCode::Tab if self.section() == Section::Processes => self.toggle_process_focus(),
            KeyCode::Left if self.section() == Section::Processes => {
                self.process_focus = ProcessFocus::Sidebar;
            }
            KeyCode::Right if self.section() == Section::Processes => {
                self.process_focus = ProcessFocus::Table;
            }
            KeyCode::Tab if self.section() == Section::Services => self.toggle_services_focus(),
            KeyCode::Left if self.section() == Section::Services => {
                self.services_focus = ServicesFocus::Sidebar;
            }
            KeyCode::Right if self.section() == Section::Services => {
                self.services_focus = ServicesFocus::Table;
            }
            KeyCode::Tab if self.section() == Section::Ports => self.toggle_ports_focus(),
            KeyCode::Left if self.section() == Section::Ports => {
                self.ports_focus = PortsFocus::Sidebar;
            }
            KeyCode::Right if self.section() == Section::Ports => {
                self.ports_focus = PortsFocus::Table;
            }
            KeyCode::Tab if self.section() == Section::Containers => {
                self.toggle_containers_focus();
            }
            KeyCode::Left if self.section() == Section::Containers => {
                self.containers_focus = ContainersFocus::Sidebar;
            }
            KeyCode::Right if self.section() == Section::Containers => {
                self.containers_focus = ContainersFocus::Table;
            }
            KeyCode::Left if self.section() == Section::Settings => self.previous_theme(),
            KeyCode::Right if self.section() == Section::Settings => self.next_theme(),
            KeyCode::Char('/') if self.section() == Section::Processes => {
                self.process_focus = ProcessFocus::Table;
                self.search_active = true;
            }
            KeyCode::Char('/') if self.section() == Section::Services => {
                self.services_focus = ServicesFocus::Table;
                self.services_search_active = true;
            }
            KeyCode::Char('f') if self.section() == Section::Services => {
                self.toggle_services_failed_filter();
            }
            KeyCode::Char('/') if self.section() == Section::Ports => {
                self.ports_focus = PortsFocus::Table;
                self.ports_search_active = true;
            }
            KeyCode::Char('/') if self.section() == Section::Containers => {
                self.containers_focus = ContainersFocus::Table;
                self.containers_search_active = true;
            }
            KeyCode::Char('a') if self.section() == Section::Containers => {
                self.toggle_containers_running_filter();
            }
            KeyCode::Char('s') if self.section() == Section::Containers => {
                self.begin_container_stop_or_start();
            }
            KeyCode::Char('R') if self.section() == Section::Containers => {
                self.begin_container_restart();
            }
            KeyCode::Char('r') if self.section() == Section::Containers => {
                self.push_log(LogLevel::Info, "Rafraîchissement des conteneurs demandé");
                self.request_containers_refresh();
            }
            KeyCode::Char('l') if self.section() == Section::Ports => {
                self.toggle_ports_listening();
            }
            KeyCode::Char('r') if self.section() == Section::Ports => {
                self.push_log(LogLevel::Info, "Rafraîchissement des ports demandé");
                self.request_ports_refresh();
            }
            KeyCode::Char('r') if self.section() == Section::Services => {
                self.push_log(LogLevel::Info, "Rafraîchissement des services demandé");
                self.request_services_refresh();
            }
            KeyCode::Char('c') if self.section() == Section::Processes => {
                self.set_process_sort(ProcessSort::Cpu);
            }
            KeyCode::Char('m') if self.section() == Section::Processes => {
                self.set_process_sort(ProcessSort::Memory);
            }
            KeyCode::Char('x') | KeyCode::Delete
                if self.section() == Section::Processes
                    && self.process_focus == ProcessFocus::Table =>
            {
                self.begin_kill_confirmation();
            }
            KeyCode::PageUp | KeyCode::Char('u') if self.section() == Section::Logs => {
                self.scroll_logs_up(LOG_SCROLL_PAGE);
            }
            KeyCode::PageDown | KeyCode::Char('d') if self.section() == Section::Logs => {
                self.scroll_logs_down(LOG_SCROLL_PAGE);
            }
            KeyCode::Char('+') | KeyCode::Char('=') if self.section() == Section::Settings => {
                self.increase_refresh();
            }
            KeyCode::Char('-') if self.section() == Section::Settings => {
                self.decrease_refresh();
            }
            KeyCode::Char('a') if self.section() == Section::Settings => {
                self.toggle_alerts_enabled();
            }
            KeyCode::Char('n') if self.section() == Section::Settings => {
                self.toggle_desktop_notifications();
            }
            KeyCode::Char('T') if self.section() == Section::Settings => {
                self.test_desktop_notification();
            }
            KeyCode::Char('P') => self.toggle_pairing(),
            KeyCode::Char('z') => self.toggle_zen(),
            KeyCode::Char('?') => self.toggle_help(),
            KeyCode::Char('t') => self.next_theme(),
            KeyCode::Char('q') | KeyCode::Esc => self.quit_requested = true,
            _ => {}
        }
    }

    fn refresh_duration(&self) -> Duration {
        Duration::from_millis(self.refresh_interval_ms)
    }

    fn navigate_up(&mut self) {
        if self.section() == Section::Processes && self.process_focus == ProcessFocus::Table {
            self.select_process_previous();
        } else if self.section() == Section::Services && self.services_focus == ServicesFocus::Table
        {
            self.select_service_previous();
        } else if self.section() == Section::Ports && self.ports_focus == PortsFocus::Table {
            self.select_port_previous();
        } else if self.section() == Section::Containers
            && self.containers_focus == ContainersFocus::Table
        {
            self.select_container_previous();
        } else {
            self.select_previous();
        }
    }

    fn navigate_down(&mut self) {
        if self.section() == Section::Processes && self.process_focus == ProcessFocus::Table {
            self.select_process_next();
        } else if self.section() == Section::Services && self.services_focus == ServicesFocus::Table
        {
            self.select_service_next();
        } else if self.section() == Section::Ports && self.ports_focus == PortsFocus::Table {
            self.select_port_next();
        } else if self.section() == Section::Containers
            && self.containers_focus == ContainersFocus::Table
        {
            self.select_container_next();
        } else {
            self.select_next();
        }
    }

    fn select_next(&mut self) {
        self.selected = (self.selected + 1) % Section::ALL.len();
        self.log_section_change();
        self.after_section_change();
    }

    fn select_previous(&mut self) {
        self.selected = (self.selected + Section::ALL.len() - 1) % Section::ALL.len();
        self.log_section_change();
        self.after_section_change();
    }

    fn log_section_change(&mut self) {
        let title = self.section().title();
        self.push_log(LogLevel::Info, format!("Section : {title}"));
    }

    fn toggle_process_focus(&mut self) {
        self.process_focus = match self.process_focus {
            ProcessFocus::Sidebar => ProcessFocus::Table,
            ProcessFocus::Table => ProcessFocus::Sidebar,
        };
    }

    fn select_process_next(&mut self) {
        let count = self.visible_processes().len();
        if count > 0 {
            self.process_selection = (self.process_selection + 1) % count;
        }
    }

    fn select_process_previous(&mut self) {
        let count = self.visible_processes().len();
        if count > 0 {
            self.process_selection = (self.process_selection + count - 1) % count;
        }
    }

    fn selected_process(&self) -> Option<&ProcessSnapshot> {
        self.visible_processes()
            .into_iter()
            .nth(self.process_selection)
    }

    fn set_process_sort(&mut self, sort: ProcessSort) {
        self.process_sort = sort;
        self.process_selection = 0;

        let label = match sort {
            ProcessSort::Cpu => "CPU",
            ProcessSort::Memory => "Mémoire",
        };
        self.push_log(
            LogLevel::Info,
            format!("Tri des processus : {label} décroissant"),
        );
    }

    fn reset_process_selection(&mut self) {
        self.process_selection = 0;
    }

    fn begin_kill_confirmation(&mut self) {
        let target = self.selected_process().map(|process| KillTarget {
            pid: process.pid,
            name: process.name.clone(),
        });
        let Some(target) = target else {
            return;
        };

        let pid = target.pid;
        let name = target.name.as_str();
        self.push_log(
            LogLevel::Info,
            format!("Confirmation demandée pour terminer {name} (PID {pid})"),
        );
        self.pending_kill = Some(target);
    }

    fn handle_kill_confirmation(&mut self, key: KeyCode) {
        match key {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.confirm_kill();
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.cancel_kill();
            }
            _ => {}
        }
    }

    fn confirm_kill(&mut self) {
        let Some(target) = self.pending_kill.take() else {
            return;
        };

        let pid = target.pid;
        let name = target.name.as_str();
        self.push_log(
            LogLevel::Info,
            format!("Terminaison demandée : {name} (PID {pid})"),
        );
        self.kill_request = Some(target);
    }

    fn cancel_kill(&mut self) {
        let Some(target) = self.pending_kill.take() else {
            return;
        };

        let pid = target.pid;
        let name = target.name.as_str();
        self.push_log(
            LogLevel::Info,
            format!("Terminaison annulée : {name} (PID {pid})"),
        );
    }

    fn handle_search_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => {
                self.search_active = false;
                self.process_filter.clear();
                self.reset_process_selection();
                self.push_log(LogLevel::Info, "Recherche effacée");
            }
            KeyCode::Enter => {
                self.search_active = false;
                if !self.process_filter.is_empty() {
                    let filter = self.process_filter.clone();
                    self.push_log(LogLevel::Info, format!("Filtre appliqué : {filter}"));
                }
            }
            KeyCode::Backspace => {
                if self.process_filter.pop().is_some() {
                    self.reset_process_selection();
                }
            }
            KeyCode::Char(character) if !character.is_control() => {
                self.process_filter.push(character);
                self.reset_process_selection();
            }
            _ => {}
        }
    }

    fn handle_services_search_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => {
                self.services_search_active = false;
                self.services_filter.clear();
                self.services_selection = 0;
                self.request_journal_for_selection();
                self.push_log(LogLevel::Info, "Recherche services effacée");
            }
            KeyCode::Enter => {
                self.services_search_active = false;
                if !self.services_filter.is_empty() {
                    let filter = self.services_filter.clone();
                    self.push_log(
                        LogLevel::Info,
                        format!("Filtre services appliqué : {filter}"),
                    );
                }
            }
            KeyCode::Backspace => {
                if self.services_filter.pop().is_some() {
                    self.services_selection = 0;
                    self.request_journal_for_selection();
                }
            }
            KeyCode::Char(character) if !character.is_control() => {
                self.services_filter.push(character);
                self.services_selection = 0;
                self.request_journal_for_selection();
            }
            _ => {}
        }
    }

    fn handle_ports_search_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => {
                self.ports_search_active = false;
                self.ports_filter.clear();
                self.ports_selection = 0;
                self.push_log(LogLevel::Info, "Recherche ports effacée");
            }
            KeyCode::Enter => {
                self.ports_search_active = false;
                if !self.ports_filter.is_empty() {
                    let filter = self.ports_filter.clone();
                    self.push_log(LogLevel::Info, format!("Filtre ports appliqué : {filter}"));
                }
            }
            KeyCode::Backspace => {
                if self.ports_filter.pop().is_some() {
                    self.ports_selection = 0;
                }
            }
            KeyCode::Char(character) if !character.is_control() => {
                self.ports_filter.push(character);
                self.ports_selection = 0;
            }
            _ => {}
        }
    }

    fn increase_refresh(&mut self) {
        self.set_refresh_ms(self.refresh_interval_ms.saturating_add(REFRESH_STEP_MS));
    }

    fn decrease_refresh(&mut self) {
        self.set_refresh_ms(self.refresh_interval_ms.saturating_sub(REFRESH_STEP_MS));
    }

    fn set_refresh_ms(&mut self, ms: u64) {
        let clamped = ms.clamp(MIN_REFRESH_MS, MAX_REFRESH_MS);
        if clamped == self.refresh_interval_ms {
            return;
        }

        self.refresh_interval_ms = clamped;
        self.config_dirty = true;
        self.push_log(
            LogLevel::Info,
            format!("Intervalle de rafraîchissement : {clamped} ms"),
        );
    }

    fn scroll_logs_up(&mut self, lines: usize) {
        self.log_scroll = (self.log_scroll + lines).min(self.logs.len());
    }

    fn scroll_logs_down(&mut self, lines: usize) {
        self.log_scroll = self.log_scroll.saturating_sub(lines);
    }

    fn push_log(&mut self, level: LogLevel, message: impl Into<String>) {
        self.logs.push(LogEntry {
            timestamp: timestamp(),
            level,
            message: message.into(),
        });

        let overflow = self.logs.len().saturating_sub(MAX_LOG_ENTRIES);
        if overflow > 0 {
            self.logs.drain(..overflow);
        }

        if self.log_scroll > 0 {
            self.log_scroll = (self.log_scroll + 1).min(self.logs.len());
        }
    }
}

fn push_history(history: &mut VecDeque<f32>, value: f32) {
    if history.len() >= HISTORY_LEN {
        history.pop_front();
    }
    history.push_back(value);
}

fn push_optional_history(history: &mut VecDeque<Option<f32>>, value: Option<f32>) {
    if history.len() >= HISTORY_LEN {
        history.pop_front();
    }
    history.push_back(value);
}

fn timestamp() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_seconds = elapsed.as_secs();
    let hours = (total_seconds / 3_600) % 24;
    let minutes = (total_seconds / 60) % 60;
    let seconds = total_seconds % 60;

    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn test_app(section: Section) -> App {
        App::new(1000, section, SystemSnapshot::default())
    }

    fn process(pid: u32, name: &str, cpu_usage: f32, memory: u64) -> ProcessSnapshot {
        ProcessSnapshot {
            pid,
            name: name.to_owned(),
            cpu_usage,
            memory,
            status: "En cours",
        }
    }

    fn test_app_with_processes() -> App {
        let system = SystemSnapshot {
            global_cpu_usage: 10.0,
            core_usages: vec![10.0; 4],
            memory_used: 4 * 1024 * 1024 * 1024,
            memory_total: 16 * 1024 * 1024 * 1024,
            processes: vec![
                process(10, "alpha", 1.0, 300),
                process(20, "beta", 25.0, 100),
                process(30, "gamma", 5.0, 500),
                process(40, "firefox", 2.0, 200),
            ],
            ..SystemSnapshot::default()
        };

        App::new(1000, Section::Processes, system)
    }

    fn process_names(app: &App) -> Vec<&str> {
        app.visible_processes()
            .iter()
            .map(|process| process.name.as_str())
            .collect()
    }

    #[test]
    fn starts_on_requested_section() {
        let app = test_app(Section::Logs);
        assert_eq!(app.section(), Section::Logs);
    }

    #[test]
    fn next_wraps_around() {
        let mut app = test_app(Section::Settings);
        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.section(), Section::Overview);
    }

    #[test]
    fn previous_wraps_around() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Up);
        assert_eq!(app.section(), Section::Settings);
    }

    #[test]
    fn navigation_logs_section_changes() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Down);
        let last = app.logs.last().expect("a log entry should exist");
        assert_eq!(last.message, "Section : Performances");
    }

    #[test]
    fn q_and_escape_request_quit() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Char('q'));
        assert!(app.should_quit());

        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Esc);
        assert!(app.should_quit());
    }

    #[test]
    fn p_toggles_pairing_popup_and_escape_closes_it() {
        let mut app = test_app(Section::Overview);
        assert!(!app.show_pairing());

        // Sans serveur : le premier appui ouvre la pop-up et demande le démarrage.
        app.handle_key(KeyCode::Char('P'));
        assert!(app.show_pairing());
        assert!(app.take_server_start_request());

        // Simulation du serveur démarré par `main`.
        let token = Uuid::new_v4();
        app.set_server_info(ServerInfo {
            url: format!("ws://127.0.0.1:8765/ws?token={token}"),
            token,
            qr_ascii: "██\n██".to_owned(),
        });

        // `P` referme, `P` rouvre sans redemander le serveur.
        app.handle_key(KeyCode::Char('P'));
        assert!(!app.show_pairing());
        app.handle_key(KeyCode::Char('P'));
        assert!(app.show_pairing());
        assert!(!app.take_server_start_request());

        // `Échap` referme.
        app.handle_key(KeyCode::Esc);
        assert!(!app.show_pairing());
    }

    #[test]
    fn failed_server_start_is_kept_until_the_next_attempt() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Char('P'));
        assert!(app.take_server_start_request());

        app.record_server_error("port occupé");
        assert_eq!(app.server_error(), Some("port occupé"));

        // `P` referme, puis `P` relance un essai sans l'ancienne erreur.
        app.handle_key(KeyCode::Char('P'));
        app.handle_key(KeyCode::Char('P'));
        assert!(app.take_server_start_request());
        assert_eq!(app.server_error(), None);
    }

    #[test]
    fn mouse_is_ignored_behind_the_pairing_popup() {
        let mut app = test_app(Section::Overview);
        app.sidebar_area.set(Some(Rect::new(0, 0, 20, 12)));
        app.handle_key(KeyCode::Char('P'));

        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 1,
            row: 1,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        assert_eq!(app.section(), Section::Overview);
    }

    #[test]
    fn refresh_interval_is_clamped_to_bounds() {
        let mut app = test_app(Section::Settings);
        app.set_refresh_ms(0);
        assert_eq!(app.refresh_ms(), MIN_REFRESH_MS);
        app.set_refresh_ms(u64::MAX);
        assert_eq!(app.refresh_ms(), MAX_REFRESH_MS);
    }

    #[test]
    fn plus_and_minus_stay_within_bounds() {
        let mut app = test_app(Section::Settings);
        app.set_refresh_ms(MIN_REFRESH_MS);
        app.handle_key(KeyCode::Char('-'));
        assert_eq!(app.refresh_ms(), MIN_REFRESH_MS);

        app.set_refresh_ms(MAX_REFRESH_MS);
        app.handle_key(KeyCode::Char('+'));
        assert_eq!(app.refresh_ms(), MAX_REFRESH_MS);
    }

    #[test]
    fn plus_and_minus_only_change_settings_section() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Char('+'));
        assert_eq!(app.refresh_ms(), 1000);
    }

    #[test]
    fn logs_scroll_and_come_back_to_latest() {
        let mut app = test_app(Section::Logs);
        for index in 0..30 {
            app.push_log(LogLevel::Info, format!("entrée {index}"));
        }

        assert_eq!(
            app.visible_logs(5)
                .last()
                .map(|entry| entry.message.as_str()),
            Some("entrée 29")
        );

        app.handle_key(KeyCode::PageUp);
        assert_eq!(
            app.visible_logs(5)
                .last()
                .map(|entry| entry.message.as_str()),
            Some("entrée 19")
        );

        app.handle_key(KeyCode::PageDown);
        assert_eq!(
            app.visible_logs(5)
                .last()
                .map(|entry| entry.message.as_str()),
            Some("entrée 29")
        );
    }

    #[test]
    fn processes_are_sorted_by_cpu_descending_by_default() {
        let app = test_app_with_processes();
        assert_eq!(process_names(&app), ["beta", "gamma", "firefox", "alpha"]);
    }

    #[test]
    fn m_sorts_processes_by_memory_descending() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Char('m'));
        assert_eq!(process_names(&app), ["gamma", "alpha", "firefox", "beta"]);
    }

    #[test]
    fn process_search_filters_by_name_case_insensitively() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Char('/'));
        assert!(app.search_active());

        for character in "FIRE".chars() {
            app.handle_key(KeyCode::Char(character));
        }

        assert_eq!(process_names(&app), ["firefox"]);

        app.handle_key(KeyCode::Esc);
        assert!(!app.search_active());
        assert!(app.process_filter().is_empty());
        assert_eq!(app.visible_processes().len(), 4);
    }

    #[test]
    fn process_table_navigation_moves_the_selection() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Tab);
        assert_eq!(app.process_focus(), ProcessFocus::Table);

        app.handle_key(KeyCode::Down);
        assert_eq!(app.process_selection(), 1);

        app.handle_key(KeyCode::Up);
        assert_eq!(app.process_selection(), 0);

        app.handle_key(KeyCode::Left);
        assert_eq!(app.process_focus(), ProcessFocus::Sidebar);
    }

    #[test]
    fn x_opens_confirmation_and_n_cancels_it() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Tab);
        app.handle_key(KeyCode::Char('x'));
        assert!(app.pending_kill().is_some());

        app.handle_key(KeyCode::Char('n'));
        assert!(app.pending_kill().is_none());
        assert!(app.take_kill_request().is_none());
    }

    #[test]
    fn confirming_with_y_queues_the_kill_request() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Tab);
        app.handle_key(KeyCode::Char('x'));
        app.handle_key(KeyCode::Char('y'));

        let request = app.take_kill_request().expect("a kill should be queued");
        assert_eq!(request.name, "beta");
        assert_eq!(request.pid, 20);
    }

    #[test]
    fn temperature_history_tracks_maxima_and_stays_bounded() {
        let mut app = test_app(Section::Performance);
        assert_eq!(app.temp_history().len(), 1);

        for _ in 0..100 {
            app.apply_snapshot(SystemSnapshot::default());
        }

        assert_eq!(app.temp_history().len(), HISTORY_LEN);
        assert!(app.temp_history().iter().all(|value| value.is_none()));
    }

    #[test]
    fn history_keeps_the_last_sixty_measurements() {
        let mut app = test_app_with_processes();

        for index in 0..100_u64 {
            let snapshot = SystemSnapshot {
                global_cpu_usage: index as f32,
                memory_used: index,
                memory_total: 100,
                ..SystemSnapshot::default()
            };
            app.apply_snapshot(snapshot);
        }

        assert_eq!(app.cpu_history().len(), HISTORY_LEN);
        assert_eq!(app.cpu_history().back().copied(), Some(99.0));
        assert_eq!(app.ram_history().len(), HISTORY_LEN);
        assert_eq!(app.ram_history().back().copied(), Some(99.0));
    }

    fn service(unit: &str, active: &str, sub: &str) -> ServiceUnit {
        ServiceUnit {
            unit: unit.to_owned(),
            load: "loaded".to_owned(),
            active: active.to_owned(),
            sub: sub.to_owned(),
            description: format!("Description de {unit}"),
        }
    }

    fn test_app_with_services() -> App {
        let mut app = App::new(1000, Section::Services, SystemSnapshot::default());
        app.apply_services(vec![
            service("nginx.service", "active", "running"),
            service("broken.service", "failed", "failed"),
            service("old.service", "inactive", "dead"),
        ]);
        let _ = app.take_services_journal_request();
        let _ = app.take_services_refresh_request();
        app
    }

    fn service_names(app: &App) -> Vec<String> {
        app.visible_services()
            .iter()
            .map(|service| service.unit.clone())
            .collect()
    }

    #[test]
    fn services_tab_starts_focused_and_requests_a_refresh() {
        let mut app = App::new(1000, Section::Services, SystemSnapshot::default());
        assert_eq!(app.services_focus(), ServicesFocus::Table);
        assert!(app.take_services_refresh_request());
    }

    #[test]
    fn service_navigation_moves_the_selection_and_queues_the_journal() {
        let mut app = test_app_with_services();
        assert_eq!(app.services_selection(), 0);

        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.services_selection(), 1);
        assert_eq!(
            app.take_services_journal_request().as_deref(),
            Some("broken.service")
        );

        app.handle_key(KeyCode::Up);
        assert_eq!(app.services_selection(), 0);
        assert_eq!(
            app.take_services_journal_request().as_deref(),
            Some("nginx.service")
        );
    }

    #[test]
    fn f_toggles_failed_services_only() {
        let mut app = test_app_with_services();
        app.handle_key(KeyCode::Char('j'));

        app.handle_key(KeyCode::Char('f'));
        assert!(app.services_only_failed());
        assert_eq!(service_names(&app), ["broken.service"]);
        assert_eq!(app.services_selection(), 0);

        app.handle_key(KeyCode::Char('f'));
        assert!(!app.services_only_failed());
        assert_eq!(app.visible_services().len(), 3);
    }

    #[test]
    fn services_search_filters_name_and_description() {
        let mut app = test_app_with_services();
        app.handle_key(KeyCode::Char('/'));
        assert!(app.services_search_active());

        for character in "BROKEN".chars() {
            app.handle_key(KeyCode::Char(character));
        }
        assert_eq!(service_names(&app), ["broken.service"]);
        assert_eq!(
            app.take_services_journal_request().as_deref(),
            Some("broken.service")
        );

        app.handle_key(KeyCode::Esc);
        assert!(!app.services_search_active());
        assert!(app.services_filter().is_empty());
        assert_eq!(app.visible_services().len(), 3);
        assert_eq!(
            app.take_services_journal_request().as_deref(),
            Some("nginx.service")
        );
    }

    #[test]
    fn r_requests_an_immediate_services_refresh() {
        let mut app = test_app_with_services();
        assert!(!app.take_services_refresh_request());

        app.handle_key(KeyCode::Char('r'));

        assert!(app.take_services_refresh_request());
    }

    #[test]
    fn apply_services_keeps_the_selected_unit_when_possible() {
        let mut app = test_app_with_services();
        app.handle_key(KeyCode::Char('j'));
        let _ = app.take_services_journal_request();

        app.apply_services(vec![
            service("new.service", "active", "running"),
            service("broken.service", "failed", "failed"),
            service("old.service", "inactive", "dead"),
        ]);

        assert_eq!(app.services_selection(), 1);
        assert_eq!(
            app.take_services_journal_request().as_deref(),
            Some("broken.service")
        );
    }

    #[test]
    fn journal_results_for_another_unit_are_ignored() {
        let mut app = test_app_with_services();

        app.apply_services_journal("old.service", vec!["hors sujet".to_owned()]);

        assert!(app.services_journal().is_empty());
        assert_eq!(app.services_journal_unit(), Some("nginx.service"));
    }

    fn socket(port: u16, state: &str, process_name: &str) -> SocketInfo {
        SocketInfo {
            protocol: "tcp".to_owned(),
            state: state.to_owned(),
            local_addr: "0.0.0.0".to_owned(),
            local_port: port,
            peer_addr: "0.0.0.0:*".to_owned(),
            process_name: process_name.to_owned(),
            pid: if process_name == "-" {
                None
            } else {
                Some(1_000 + u32::from(port))
            },
        }
    }

    fn test_app_with_ports() -> App {
        let mut app = App::new(1000, Section::Ports, SystemSnapshot::default());
        app.apply_ports(vec![
            socket(22, "LISTEN", "sshd"),
            socket(11434, "LISTEN", "ollama"),
            socket(50000, "ESTAB", "chrome"),
            socket(5353, "UNCONN", "-"),
        ]);
        let _ = app.take_ports_refresh_request();
        app
    }

    fn socket_ports(app: &App) -> Vec<u16> {
        app.visible_ports()
            .iter()
            .map(|socket| socket.local_port)
            .collect()
    }

    #[test]
    fn ports_tab_starts_focused_and_requests_a_refresh() {
        let mut app = App::new(1000, Section::Ports, SystemSnapshot::default());
        assert_eq!(app.ports_focus(), PortsFocus::Table);
        assert!(app.take_ports_refresh_request());
    }

    #[test]
    fn port_navigation_moves_the_selection() {
        let mut app = test_app_with_ports();
        assert_eq!(app.ports_selection(), 0);

        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.ports_selection(), 1);

        app.handle_key(KeyCode::Up);
        assert_eq!(app.ports_selection(), 0);
    }

    #[test]
    fn l_toggles_listening_sockets_only() {
        let mut app = test_app_with_ports();

        app.handle_key(KeyCode::Char('l'));
        assert!(app.ports_only_listening());
        assert_eq!(socket_ports(&app), [22, 11434]);
        assert_eq!(app.ports_selection(), 0);

        app.handle_key(KeyCode::Char('l'));
        assert!(!app.ports_only_listening());
        assert_eq!(app.visible_ports().len(), 4);
    }

    #[test]
    fn ports_search_filters_by_port_or_process() {
        let mut app = test_app_with_ports();
        app.handle_key(KeyCode::Char('/'));
        assert!(app.ports_search_active());

        for character in "11434".chars() {
            app.handle_key(KeyCode::Char(character));
        }
        assert_eq!(socket_ports(&app), [11434]);

        app.handle_key(KeyCode::Esc);
        assert!(!app.ports_search_active());
        assert!(app.ports_filter().is_empty());
        assert_eq!(app.visible_ports().len(), 4);

        app.handle_key(KeyCode::Char('/'));
        for character in "CHROME".chars() {
            app.handle_key(KeyCode::Char(character));
        }
        assert_eq!(socket_ports(&app), [50000]);
    }

    #[test]
    fn r_requests_an_immediate_ports_refresh() {
        let mut app = test_app_with_ports();
        assert!(!app.take_ports_refresh_request());

        app.handle_key(KeyCode::Char('r'));

        assert!(app.take_ports_refresh_request());
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Char('x'));
        assert_eq!(app.section(), Section::Overview);
        assert!(!app.should_quit());
    }

    #[test]
    fn t_cycles_theme_globally_and_marks_config_dirty() {
        let mut app = test_app(Section::Overview);
        assert_eq!(app.theme_kind(), ThemeKind::Default);
        assert!(!app.take_config_dirty());

        app.handle_key(KeyCode::Char('t'));

        assert_eq!(app.theme_kind(), ThemeKind::CatppuccinMocha);
        assert!(app.take_config_dirty());
        assert!(!app.take_config_dirty());
        assert_eq!(
            app.logs.last().map(|entry| entry.message.as_str()),
            Some("Thème : Catppuccin Mocha")
        );
    }

    #[test]
    fn settings_arrows_switch_theme() {
        let mut app = test_app(Section::Settings);

        app.handle_key(KeyCode::Left);
        assert_eq!(app.theme_kind(), ThemeKind::Matrix);

        app.handle_key(KeyCode::Right);
        assert_eq!(app.theme_kind(), ThemeKind::Default);
    }

    #[test]
    fn search_mode_swallows_the_theme_shortcut() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('t'));

        assert_eq!(app.theme_kind(), ThemeKind::Default);
        assert_eq!(app.process_filter(), "t");
    }

    #[test]
    fn refresh_change_marks_config_dirty() {
        let mut app = test_app(Section::Settings);
        assert!(!app.take_config_dirty());

        app.handle_key(KeyCode::Char('+'));

        assert_eq!(app.refresh_ms(), 1250);
        assert!(app.take_config_dirty());
    }

    #[test]
    fn with_theme_applies_persisted_alert_thresholds() {
        let thresholds = AlertThresholds {
            enabled: false,
            cpu_percent: 50.0,
            ..AlertThresholds::default()
        };
        let app = App::with_theme(
            1000,
            ThemeKind::Default,
            Section::Overview,
            SystemSnapshot::default(),
            thresholds,
        );

        assert_eq!(app.alert_thresholds(), thresholds);
        assert!(!app.alert_services_check_due());
    }

    #[test]
    fn disabled_persisted_thresholds_suppress_service_alerts() {
        let thresholds = AlertThresholds {
            enabled: false,
            ..AlertThresholds::default()
        };
        let mut app = App::with_theme(
            1000,
            ThemeKind::Default,
            Section::Overview,
            SystemSnapshot::default(),
            thresholds,
        );

        app.apply_services(vec![service("ok.service", "active", "running")]);
        app.apply_services(vec![
            service("ok.service", "active", "running"),
            service("broken.service", "failed", "failed"),
        ]);

        assert!(app.active_alerts().is_empty());
        assert!(app.take_alert_notifications().is_empty());
    }

    #[test]
    fn new_service_failure_is_logged_with_alert_tag() {
        let mut app = App::new(1000, Section::Services, SystemSnapshot::default());
        app.apply_services(vec![service("ok.service", "active", "running")]);
        app.apply_services(vec![
            service("ok.service", "active", "running"),
            service("broken.service", "failed", "failed"),
        ]);

        assert!(!app.active_alerts().is_empty());
        assert!(
            app.logs
                .iter()
                .any(|entry| entry.message == "[ALERTE] Service broken.service en échec")
        );
        assert_eq!(
            app.take_alert_notifications(),
            vec!["Service broken.service en échec".to_owned()]
        );
    }

    #[test]
    fn a_toggles_alerts_and_marks_config_dirty() {
        let mut app = test_app(Section::Settings);
        assert!(!app.take_config_dirty());

        app.handle_key(KeyCode::Char('a'));
        assert!(!app.alert_thresholds().enabled);
        assert!(app.take_config_dirty());

        app.handle_key(KeyCode::Char('a'));
        assert!(app.alert_thresholds().enabled);
        assert!(app.take_config_dirty());
    }

    #[test]
    fn n_toggles_desktop_notifications_and_marks_config_dirty() {
        let mut app = test_app(Section::Settings);
        assert!(app.alert_thresholds().desktop_notifications);

        app.handle_key(KeyCode::Char('n'));
        assert!(!app.alert_thresholds().desktop_notifications);
        assert!(app.take_config_dirty());
    }

    #[test]
    fn capital_t_queues_a_test_desktop_notification() {
        let mut app = test_app(Section::Settings);
        app.handle_key(KeyCode::Char('T'));

        assert_eq!(
            app.take_alert_notifications(),
            vec!["Notification de test — lmdemon".to_owned()]
        );
        assert!(
            app.logs
                .last()
                .is_some_and(|entry| entry.message.contains("[ALERTE]"))
        );
    }

    #[test]
    fn alert_shortcuts_are_ignored_outside_settings() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Char('a'));
        app.handle_key(KeyCode::Char('n'));
        app.handle_key(KeyCode::Char('T'));

        assert!(app.alert_thresholds().enabled);
        assert!(app.alert_thresholds().desktop_notifications);
        assert!(app.take_alert_notifications().is_empty());
    }

    #[test]
    fn question_mark_toggles_help_popup() {
        let mut app = test_app(Section::Overview);
        assert!(!app.show_help());

        app.handle_key(KeyCode::Char('?'));
        assert!(app.show_help());

        app.handle_key(KeyCode::Char('?'));
        assert!(!app.show_help());
        assert!(!app.should_quit());
    }

    #[test]
    fn help_close_keys_do_not_quit() {
        for key in [KeyCode::Esc, KeyCode::Char('?'), KeyCode::Char('q')] {
            let mut app = test_app(Section::Processes);
            app.handle_key(KeyCode::Char('?'));
            assert!(app.show_help());

            app.handle_key(key);
            assert!(!app.show_help());
            assert!(!app.should_quit());
        }
    }

    #[test]
    fn other_keys_are_swallowed_while_help_is_open() {
        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Char('?'));

        app.handle_key(KeyCode::Char('j'));
        app.handle_key(KeyCode::Char('t'));
        app.handle_key(KeyCode::Char('z'));

        assert!(app.show_help());
        assert_eq!(app.section(), Section::Overview);
        assert_eq!(app.theme_kind(), ThemeKind::Default);
        assert!(!app.zen_mode());
        assert!(!app.should_quit());
    }

    #[test]
    fn question_mark_in_search_types_into_filter() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('?'));

        assert!(!app.show_help());
        assert_eq!(app.process_filter(), "?");
    }

    #[test]
    fn z_toggles_zen_mode() {
        let mut app = test_app(Section::Overview);
        assert!(!app.zen_mode());

        app.handle_key(KeyCode::Char('z'));
        assert!(app.zen_mode());

        app.handle_key(KeyCode::Char('z'));
        assert!(!app.zen_mode());
    }

    #[test]
    fn z_is_ignored_in_search_mode_and_help_popup() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('z'));

        assert!(!app.zen_mode());
        assert_eq!(app.process_filter(), "z");

        let mut app = test_app(Section::Overview);
        app.handle_key(KeyCode::Char('?'));
        app.handle_key(KeyCode::Char('z'));

        assert!(!app.zen_mode());
        assert!(app.show_help());
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn click(column: u16, row: u16) -> MouseEvent {
        mouse(MouseEventKind::Down(MouseButton::Left), column, row)
    }

    fn wheel_down(column: u16, row: u16) -> MouseEvent {
        mouse(MouseEventKind::ScrollDown, column, row)
    }

    fn wheel_up(column: u16, row: u16) -> MouseEvent {
        mouse(MouseEventKind::ScrollUp, column, row)
    }

    /// Sidebar from columns 0-30 starting at row 3, sections listed from row 4.
    fn test_app_with_sidebar(section: Section) -> App {
        let app = App::new(1000, section, SystemSnapshot::default());
        app.record_sidebar_area(Some(Rect::new(0, 3, 30, 21)));
        app
    }

    #[test]
    fn left_click_in_sidebar_selects_the_clicked_section() {
        let mut app = test_app_with_sidebar(Section::Overview);

        // Fifth list row (Services), right below the top border.
        app.handle_mouse(click(5, 8));

        assert_eq!(app.section(), Section::Services);
        assert_eq!(app.services_focus(), ServicesFocus::Table);
    }

    #[test]
    fn clicks_outside_sidebar_or_on_current_section_change_nothing() {
        let mut app = test_app_with_sidebar(Section::Overview);
        let log_count = app.logs.len();

        app.handle_mouse(click(50, 10));
        app.handle_mouse(click(5, 3));
        app.handle_mouse(click(5, 4));

        assert_eq!(app.section(), Section::Overview);
        assert_eq!(app.logs.len(), log_count);
    }

    #[test]
    fn clicks_are_ignored_without_sidebar_or_with_help_open() {
        let mut app = test_app(Section::Overview);
        app.handle_mouse(click(5, 8));
        assert_eq!(app.section(), Section::Overview);

        let mut app = test_app_with_sidebar(Section::Overview);
        app.handle_key(KeyCode::Char('?'));
        app.handle_mouse(click(5, 8));
        assert_eq!(app.section(), Section::Overview);
        assert!(app.show_help());
    }

    #[test]
    fn wheel_over_sidebar_navigates_sections() {
        let mut app = test_app_with_sidebar(Section::Overview);

        app.handle_mouse(wheel_down(5, 10));
        assert_eq!(app.section(), Section::Performance);

        app.handle_mouse(wheel_up(5, 10));
        assert_eq!(app.section(), Section::Overview);
    }

    #[test]
    fn wheel_scrolls_process_selection() {
        let mut app = test_app_with_processes();
        app.handle_key(KeyCode::Tab);

        app.handle_mouse(wheel_down(60, 10));
        assert_eq!(app.process_selection(), 1);

        app.handle_mouse(wheel_up(60, 10));
        assert_eq!(app.process_selection(), 0);
    }

    #[test]
    fn wheel_in_sidebar_navigates_instead_of_scrolling_lists() {
        let mut app = test_app_with_processes();
        app.record_sidebar_area(Some(Rect::new(0, 3, 30, 21)));
        app.handle_key(KeyCode::Tab);

        app.handle_mouse(wheel_down(5, 10));

        assert_eq!(app.section(), Section::Services);
        assert_eq!(app.process_selection(), 0);
    }

    #[test]
    fn wheel_scrolls_services_and_ports_selections() {
        let mut app = test_app_with_services();
        app.handle_mouse(wheel_down(60, 10));
        assert_eq!(app.services_selection(), 1);
        assert_eq!(
            app.take_services_journal_request().as_deref(),
            Some("broken.service")
        );

        let mut app = test_app_with_ports();
        app.handle_mouse(wheel_down(60, 10));
        assert_eq!(app.ports_selection(), 1);
        app.handle_mouse(wheel_up(60, 10));
        assert_eq!(app.ports_selection(), 0);
    }

    #[test]
    fn wheel_scrolls_logs() {
        let mut app = test_app(Section::Logs);
        for index in 0..30 {
            app.push_log(LogLevel::Info, format!("entrée {index}"));
        }

        app.handle_mouse(wheel_up(60, 10));
        assert_eq!(app.log_scroll(), MOUSE_SCROLL_STEP);

        app.handle_mouse(wheel_down(60, 10));
        assert_eq!(app.log_scroll(), 0);
    }

    fn container(id: &str, name: &str, image: &str, state: &str) -> ContainerInfo {
        ContainerInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            image: image.to_owned(),
            state: state.to_owned(),
            status: if state == "running" {
                "Up 2 hours".to_owned()
            } else {
                "Exited (0) 5 minutes ago".to_owned()
            },
            ports: String::new(),
        }
    }

    fn test_app_with_containers() -> App {
        let mut app = App::new(1000, Section::Containers, SystemSnapshot::default());
        app.apply_containers(
            RuntimeKind::Docker,
            vec![
                container("a1b2c3d4e5f6", "web", "nginx:latest", "running"),
                container("f1e2d3c4b5a6", "cache", "redis:7", "exited"),
                container("b1c2d3e4f5a6", "worker", "worker:1", "running"),
            ],
        );
        let _ = app.take_containers_logs_request();
        let _ = app.take_containers_refresh_request();
        app
    }

    #[test]
    fn containers_tab_starts_focused_and_requests_a_refresh() {
        let mut app = App::new(1000, Section::Containers, SystemSnapshot::default());
        assert_eq!(app.containers_focus(), ContainersFocus::Table);
        assert!(app.take_containers_refresh_request());
    }

    #[test]
    fn container_navigation_moves_selection_and_queues_logs() {
        let mut app = test_app_with_containers();
        assert_eq!(app.containers_selection(), 0);

        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.containers_selection(), 1);
        assert_eq!(
            app.take_containers_logs_request().as_deref(),
            Some("f1e2d3c4b5a6")
        );

        app.handle_key(KeyCode::Up);
        assert_eq!(app.containers_selection(), 0);
    }

    #[test]
    fn a_toggles_running_containers_only() {
        let mut app = test_app_with_containers();
        assert_eq!(app.visible_containers().len(), 3);

        app.handle_key(KeyCode::Char('a'));
        assert!(app.containers_only_running());
        let names: Vec<&str> = app
            .visible_containers()
            .iter()
            .map(|container| container.name.as_str())
            .collect();
        assert_eq!(names, ["web", "worker"]);
        assert_eq!(app.containers_selection(), 0);

        app.handle_key(KeyCode::Char('a'));
        assert!(!app.containers_only_running());
        assert_eq!(app.visible_containers().len(), 3);
    }

    #[test]
    fn containers_search_filters_name_and_image() {
        let mut app = test_app_with_containers();
        app.handle_key(KeyCode::Char('/'));
        assert!(app.containers_search_active());

        for character in "NGINX".chars() {
            app.handle_key(KeyCode::Char(character));
        }
        assert_eq!(app.visible_containers().len(), 1);
        assert_eq!(
            app.take_containers_logs_request().as_deref(),
            Some("a1b2c3d4e5f6")
        );

        app.handle_key(KeyCode::Esc);
        assert!(!app.containers_search_active());
        assert!(app.containers_filter().is_empty());
        assert_eq!(app.visible_containers().len(), 3);
    }

    #[test]
    fn s_on_running_container_opens_stop_confirmation() {
        let mut app = test_app_with_containers();
        app.handle_key(KeyCode::Char('s'));

        let pending = app
            .pending_container_action()
            .expect("a confirmation should be pending");
        assert_eq!(pending.kind, ContainerActionKind::Stop);
        assert_eq!(pending.target.name, "web");
        assert!(app.take_container_action_request().is_none());

        app.handle_key(KeyCode::Char('y'));
        assert!(app.pending_container_action().is_none());
        let request = app
            .take_container_action_request()
            .expect("the stop should be queued");
        assert_eq!(request.kind, ContainerActionKind::Stop);
        assert_eq!(request.target.id, "a1b2c3d4e5f6");
    }

    #[test]
    fn s_on_stopped_container_starts_immediately() {
        let mut app = test_app_with_containers();
        app.handle_key(KeyCode::Char('j'));
        app.handle_key(KeyCode::Char('s'));

        assert!(app.pending_container_action().is_none());
        let request = app
            .take_container_action_request()
            .expect("the start should be queued");
        assert_eq!(request.kind, ContainerActionKind::Start);
        assert_eq!(request.target.name, "cache");
    }

    #[test]
    fn restart_always_asks_for_confirmation() {
        let mut app = test_app_with_containers();
        app.handle_key(KeyCode::Char('R'));

        let pending = app
            .pending_container_action()
            .expect("a confirmation should be pending");
        assert_eq!(pending.kind, ContainerActionKind::Restart);

        app.handle_key(KeyCode::Char('n'));
        assert!(app.pending_container_action().is_none());
        assert!(app.take_container_action_request().is_none());

        app.handle_key(KeyCode::Char('R'));
        app.handle_key(KeyCode::Esc);
        assert!(app.pending_container_action().is_none());
        assert!(app.take_container_action_request().is_none());
    }

    #[test]
    fn container_actions_do_nothing_without_selection() {
        let mut app = App::new(1000, Section::Containers, SystemSnapshot::default());
        app.handle_key(KeyCode::Char('s'));
        app.handle_key(KeyCode::Char('R'));

        assert!(app.pending_container_action().is_none());
        assert!(app.take_container_action_request().is_none());
    }

    #[test]
    fn r_requests_an_immediate_containers_refresh() {
        let mut app = test_app_with_containers();
        assert!(!app.take_containers_refresh_request());

        app.handle_key(KeyCode::Char('r'));

        assert!(app.take_containers_refresh_request());
    }

    #[test]
    fn apply_containers_keeps_the_selected_id() {
        let mut app = test_app_with_containers();
        app.handle_key(KeyCode::Char('j'));
        let _ = app.take_containers_logs_request();

        app.apply_containers(
            RuntimeKind::Docker,
            vec![
                container("b1c2d3e4f5a6", "worker", "worker:1", "running"),
                container("f1e2d3c4b5a6", "cache", "redis:7", "exited"),
            ],
        );

        assert_eq!(app.containers_selection(), 1);
        assert_eq!(
            app.take_containers_logs_request().as_deref(),
            Some("f1e2d3c4b5a6")
        );
    }

    #[test]
    fn record_action_result_logs_outcome() {
        let mut app = test_app_with_containers();
        let action = ContainerAction {
            kind: ContainerActionKind::Stop,
            target: ContainerTarget {
                id: "a1b2c3d4e5f6".to_owned(),
                name: "web".to_owned(),
            },
        };

        app.record_container_action_result(&action, Ok("web".to_owned()));
        assert_eq!(
            app.logs.last().map(|entry| entry.message.as_str()),
            Some("Conteneur arrêté : web")
        );

        app.record_container_action_result(&action, Err("boom".to_owned()));
        assert_eq!(
            app.logs.last().map(|entry| entry.message.as_str()),
            Some("Échec de l'arrêt de web : boom")
        );
    }

    #[test]
    fn wheel_scrolls_container_selection() {
        let mut app = test_app_with_containers();

        app.handle_mouse(wheel_down(60, 10));
        assert_eq!(app.containers_selection(), 1);
        assert_eq!(
            app.take_containers_logs_request().as_deref(),
            Some("f1e2d3c4b5a6")
        );

        app.handle_mouse(wheel_up(60, 10));
        assert_eq!(app.containers_selection(), 0);
    }
}
