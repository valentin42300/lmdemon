use std::{
    net::IpAddr,
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{
        Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower_http::cors::{Any, CorsLayer};
use uuid::Uuid;

use crate::{
    alerts::{Alert, AlertManager, BatteryReading},
    config::{AlertThresholds, AppConfig, DeckShortcut},
    containers::{self, ContainerInfo, RuntimeKind},
    services::{self, ServiceSummary, ServiceUnit},
    system::{BatteryState, SystemMonitor, SystemSnapshot},
};

/// Informations needed by the TUI to display the pairing pop-up.
#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub url: String,
    pub token: Uuid,
    /// Compact half-block QR used by the TUI pairing pop-up.
    pub qr_ascii: String,
}

/// A log line produced by a remote action, forwarded to the TUI.
#[derive(Debug, Clone)]
pub struct ServerLog {
    pub error: bool,
    pub message: String,
}

impl ServerLog {
    pub fn info(message: impl Into<String>) -> Self {
        Self {
            error: false,
            message: message.into(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            error: true,
            message: message.into(),
        }
    }
}

/// Current media player state exposed to the Control Deck.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MediaInfo {
    pub status: String,
    pub title: String,
    pub artist: String,
}

/// Shortcut metadata sent to the mobile app (never the raw command).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShortcutInfo {
    pub id: String,
    pub label: String,
    pub icon: String,
}

impl From<&DeckShortcut> for ShortcutInfo {
    fn from(shortcut: &DeckShortcut) -> Self {
        Self {
            id: shortcut.id.clone(),
            label: shortcut.label.clone(),
            icon: shortcut.icon.clone(),
        }
    }
}

/// Everything pushed to mobile clients once per second.
#[derive(Debug, Clone, Serialize)]
pub struct ServerPayload {
    pub timestamp: u64,
    pub hostname: String,
    pub system: SystemSnapshot,
    pub alerts: Vec<Alert>,
    pub services: Vec<ServiceUnit>,
    pub service_summary: ServiceSummary,
    pub containers: Vec<ContainerInfo>,
    pub container_runtime: Option<RuntimeKind>,
    pub media: Option<MediaInfo>,
    pub mic_muted: bool,
    pub ping_ms: Option<f32>,
    pub shortcuts: Vec<ShortcutInfo>,
}

struct ServerState {
    token: Uuid,
    payload_tx: broadcast::Sender<String>,
    latest_payload: Mutex<Option<String>>,
    log_tx: mpsc::Sender<ServerLog>,
    shortcuts: Arc<Vec<DeckShortcut>>,
    ping_ms: Arc<Mutex<Option<f32>>>,
}

#[derive(Deserialize)]
struct WsQuery {
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ActionRequest {
    action: String,
    #[serde(default)]
    target: Option<String>,
}

/// Generates the connection URL shown in the terminal and the pairing pop-up.
fn websocket_url(ip: Option<IpAddr>, port: u16, token: Uuid) -> String {
    let host = ip
        .map(|ip| match ip {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        })
        .unwrap_or_else(|| "127.0.0.1".to_owned());
    format!("ws://{host}:{port}/ws?token={token}")
}

/// Renders a compact half-block QR code that fits in a TUI pop-up.
///
/// Uses `EcLevel::L` so a typical `ws://<IPv4>:<port>/ws?token=<uuid>` URL
/// stays on QR version 4 (33x33) and the pop-up fits on a standard 80x24
/// terminal once rendered with two rows per text line.
fn qr_ascii(data: &str) -> String {
    const QUIET_ZONE: usize = 2;

    let Ok(code) = qrcode::QrCode::with_error_correction_level(data.as_bytes(), qrcode::EcLevel::L)
    else {
        return String::new();
    };
    let width = code.width();
    let colors = code.to_colors();
    let size = width + QUIET_ZONE * 2;
    let mut output = String::with_capacity((size + 1) * size.div_ceil(2));

    for row in (0..size).step_by(2) {
        for column in 0..size {
            let top = module_color(&colors, width, row, column, QUIET_ZONE);
            let bottom = module_color(&colors, width, row + 1, column, QUIET_ZONE);
            output.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        output.push('\n');
    }

    output
}

fn module_color(
    colors: &[qrcode::types::Color],
    width: usize,
    row: usize,
    column: usize,
    quiet_zone: usize,
) -> bool {
    if row < quiet_zone
        || column < quiet_zone
        || row >= width + quiet_zone
        || column >= width + quiet_zone
    {
        return false;
    }

    colors[(row - quiet_zone) * width + (column - quiet_zone)] == qrcode::types::Color::Dark
}

fn token_matches(expected: Uuid, provided: Option<&str>) -> bool {
    provided.is_some_and(|value| value == expected.to_string())
}

fn authorized(headers: &HeaderMap, token: Uuid) -> bool {
    let expected = format!("Bearer {token}");
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == expected)
}

/// Starts the HTTP/WebSocket server on its own thread. Returns immediately.
pub fn spawn(
    port: u16,
    token: Uuid,
    config: &AppConfig,
    log_tx: mpsc::Sender<ServerLog>,
) -> Result<ServerInfo, String> {
    let listener = std::net::TcpListener::bind(("0.0.0.0", port))
        .map_err(|error| format!("écoute sur le port {port} impossible : {error}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("configuration du serveur impossible : {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("adresse du serveur illisible : {error}"))?
        .port();

    let ip = local_ip_address::local_ip().ok();
    let url = websocket_url(ip, port, token);
    let qr_ascii = qr_ascii(&url);

    let (payload_tx, _) = broadcast::channel(32);
    let state = Arc::new(ServerState {
        token,
        payload_tx,
        latest_payload: Mutex::new(None),
        log_tx,
        shortcuts: Arc::new(config.deck_shortcuts.clone()),
        ping_ms: Arc::new(Mutex::new(None)),
    });

    start_ping_thread(Arc::clone(&state));
    start_metrics_thread(Arc::clone(&state), config.alerts);

    std::thread::Builder::new()
        .name("lmdemon-server".to_owned())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = state
                        .log_tx
                        .send(ServerLog::error(format!("runtime serveur : {error}")));
                    return;
                }
            };

            runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(error) => {
                        let _ = state
                            .log_tx
                            .send(ServerLog::error(format!("serveur TCP : {error}")));
                        return;
                    }
                };
                let app = router(Arc::clone(&state));
                if let Err(error) = axum::serve(listener, app).await {
                    let _ = state
                        .log_tx
                        .send(ServerLog::error(format!("serveur arrêté : {error}")));
                }
            });
        })
        .map_err(|error| format!("lancement du serveur impossible : {error}"))?;

    Ok(ServerInfo {
        url,
        token,
        qr_ascii,
    })
}

/// Prints the pairing URL and its ASCII QR code (used by `--headless`).
pub fn print_pairing(info: &ServerInfo) {
    println!("Serveur local : {}", info.url);
    println!("Jeton : {}", info.token);
    if let Err(error) = qr2term::print_qr(&info.url) {
        eprintln!("QR code indisponible : {error}");
    }
}

fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/action", post(action))
        .route("/ws", get(ws))
        .with_state(state)
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
}

async fn health(State(_state): State<Arc<ServerState>>) -> Json<Value> {
    let hostname = sysinfo::System::host_name().unwrap_or_else(|_| "inconnu".to_owned());
    Json(json!({
        "status": "ok",
        "hostname": hostname,
    }))
}

async fn ws(
    ws: WebSocketUpgrade,
    Query(query): Query<WsQuery>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    if !token_matches(state.token, query.token.as_deref()) {
        return (StatusCode::UNAUTHORIZED, "jeton invalide").into_response();
    }

    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(mut socket: WebSocket, state: Arc<ServerState>) {
    let mut receiver = state.payload_tx.subscribe();

    let latest = state
        .latest_payload
        .lock()
        .ok()
        .and_then(|payload| payload.clone());
    if let Some(payload) = latest
        && socket.send(Message::Text(payload.into())).await.is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            payload = receiver.recv() => match payload {
                Ok(payload) => {
                    if socket.send(Message::Text(payload.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None => break,
                Some(Err(_)) => break,
                _ => {}
            },
        }
    }
}

async fn action(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<ActionRequest>,
) -> Response {
    if !authorized(&headers, state.token) {
        return (StatusCode::UNAUTHORIZED, "jeton invalide").into_response();
    }

    let log_tx = state.log_tx.clone();
    let shortcuts = Arc::clone(&state.shortcuts);
    let result = tokio::task::spawn_blocking(move || execute_action(&request, &shortcuts)).await;

    let result = match result {
        Ok(result) => result,
        Err(error) => Err(format!("action interrompue : {error}")),
    };

    let _ = log_tx.send(match &result {
        Ok(message) => ServerLog::info(message.clone()),
        Err(error) => ServerLog::error(error.clone()),
    });

    match result {
        Ok(message) => (
            StatusCode::OK,
            Json(json!({ "status": "ok", "message": message })),
        )
            .into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "status": "error", "message": error })),
        )
            .into_response(),
    }
}

fn execute_action(request: &ActionRequest, shortcuts: &[DeckShortcut]) -> Result<String, String> {
    match request.action.as_str() {
        "restart_container" | "start_container" | "stop_container" => {
            let target = request
                .target
                .as_deref()
                .filter(|target| !target.is_empty())
                .ok_or_else(|| "cible conteneur manquante".to_owned())?;
            let runtime = containers::detect_runtime()
                .ok_or_else(|| "ni docker ni podman détecté".to_owned())?;
            match request.action.as_str() {
                "start_container" => containers::start_container(runtime, target),
                "stop_container" => containers::stop_container(runtime, target),
                _ => containers::restart_container(runtime, target),
            }
        }
        "restart_service" => {
            let target = request
                .target
                .as_deref()
                .filter(|target| !target.is_empty())
                .ok_or_else(|| "cible service manquante".to_owned())?;
            services::restart_service(target)
        }
        "volume_up" => pactl(&["set-sink-volume", "@DEFAULT_SINK@", "+5%"]),
        "volume_down" => pactl(&["set-sink-volume", "@DEFAULT_SINK@", "-5%"]),
        "volume_mute" => pactl(&["set-sink-mute", "@DEFAULT_SINK@", "toggle"]),
        "media_play_pause" => run_program("playerctl", &["play-pause"], "Lecture/pause"),
        "media_next" => run_program("playerctl", &["next"], "Piste suivante"),
        "media_prev" => run_program("playerctl", &["previous"], "Piste précédente"),
        "mic_toggle" => pactl(&["set-source-mute", "@DEFAULT_SOURCE@", "toggle"]),
        "lock_screen" => run_program("loginctl", &["lock-session"], "Session verrouillée"),
        "run_shortcut" => {
            let target = request
                .target
                .as_deref()
                .filter(|target| !target.is_empty())
                .ok_or_else(|| "identifiant de raccourci manquant".to_owned())?;
            run_shortcut(shortcuts, target)
        }
        other => Err(format!("action inconnue : {other}")),
    }
}

fn run_program(program: &str, arguments: &[&str], success: &str) -> Result<String, String> {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .map_err(|error| format!("{program} introuvable : {error}"))?;

    if output.status.success() {
        Ok(success.to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        Err(if stderr.is_empty() {
            format!("{program} a échoué (code {})", output.status)
        } else {
            format!("{program} a échoué : {stderr}")
        })
    }
}

/// Only shortcuts explicitly declared in `config.toml` can be launched.
fn run_shortcut(shortcuts: &[DeckShortcut], id: &str) -> Result<String, String> {
    let shortcut = shortcuts
        .iter()
        .find(|shortcut| shortcut.id == id)
        .ok_or_else(|| format!("raccourci inconnu : {id}"))?;

    let mut child = Command::new("sh")
        .arg("-c")
        .arg(&shortcut.command)
        // Never let a shortcut draw over the TUI or steal its keyboard input.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("lancement de {} impossible : {error}", shortcut.label))?;

    // Reap the background process so it never becomes a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    Ok(format!("Raccourci lancé : {}", shortcut.label))
}

fn pactl(arguments: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("pactl")
        .args(arguments)
        .output()
        .map_err(|error| format!("pactl introuvable : {error}"))?;

    if output.status.success() {
        Ok("Volume mis à jour".to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        Err(if stderr.is_empty() {
            format!("pactl a échoué (code {})", output.status)
        } else {
            format!("pactl a échoué : {stderr}")
        })
    }
}

fn fetch_media() -> Option<MediaInfo> {
    let output = Command::new("playerctl")
        .args(["metadata", "--format", "{{status}}|{{title}}|{{artist}}"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    parse_playerctl_output(&String::from_utf8_lossy(&output.stdout))
}

fn parse_playerctl_output(output: &str) -> Option<MediaInfo> {
    let line = output.lines().find(|line| !line.trim().is_empty())?;
    let mut parts = line.splitn(3, '|');
    let status = parts.next()?.trim();
    if status.is_empty() {
        return None;
    }

    Some(MediaInfo {
        status: normalize_media_status(status),
        title: parts.next().unwrap_or_default().trim().to_owned(),
        artist: parts.next().unwrap_or_default().trim().to_owned(),
    })
}

fn normalize_media_status(status: &str) -> String {
    match status.to_ascii_lowercase().as_str() {
        "playing" => "Playing",
        "paused" => "Paused",
        _ => "Stopped",
    }
    .to_owned()
}

fn fetch_mic_muted() -> Option<bool> {
    let output = Command::new("pactl")
        .args(["get-source-mute", "@DEFAULT_SOURCE@"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    parse_mic_muted(&String::from_utf8_lossy(&output.stdout))
}

fn parse_mic_muted(output: &str) -> Option<bool> {
    let output = output.to_ascii_lowercase();
    if output.contains("mute: yes") {
        Some(true)
    } else if output.contains("mute: no") {
        Some(false)
    } else {
        None
    }
}

fn ping_once() -> Option<f32> {
    let output = Command::new("ping")
        .args(["-c", "1", "-W", "1", "1.1.1.1"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    parse_ping_ms(&String::from_utf8_lossy(&output.stdout))
}

fn parse_ping_ms(output: &str) -> Option<f32> {
    for token in output.split_whitespace() {
        let Some(value) = token.strip_prefix("time=") else {
            continue;
        };
        let value = value.trim_end_matches("ms");
        if let Ok(milliseconds) = value.parse::<f32>()
            && milliseconds.is_finite()
        {
            return Some(milliseconds);
        }
    }

    None
}

fn start_ping_thread(state: Arc<ServerState>) {
    let _ = std::thread::Builder::new()
        .name("lmdemon-ping".to_owned())
        .spawn(move || {
            loop {
                let value = ping_once();
                if let Ok(mut slot) = state.ping_ms.lock() {
                    *slot = value;
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
}

fn start_metrics_thread(state: Arc<ServerState>, thresholds: AlertThresholds) {
    let _ = std::thread::Builder::new()
        .name("lmdemon-metrics".to_owned())
        .spawn(move || metrics_loop(state, thresholds));
}

fn metrics_loop(state: Arc<ServerState>, thresholds: AlertThresholds) {
    let mut monitor = match SystemMonitor::new() {
        Ok(monitor) => monitor,
        Err(error) => {
            let _ = state
                .log_tx
                .send(ServerLog::error(format!("métriques serveur : {error}")));
            return;
        }
    };

    let mut alerts = AlertManager::new(thresholds);
    let mut services = Vec::new();
    let mut containers = Vec::new();
    let mut container_runtime = None;
    let mut last_services = Instant::now()
        .checked_sub(Duration::from_secs(31))
        .unwrap_or_else(Instant::now);
    let mut last_containers = Instant::now()
        .checked_sub(Duration::from_secs(6))
        .unwrap_or_else(Instant::now);
    let shortcuts: Vec<ShortcutInfo> = state.shortcuts.iter().map(ShortcutInfo::from).collect();

    loop {
        let snapshot = monitor.refresh();
        let ram = (snapshot.memory_ratio() * 100.0) as f32;
        let battery = snapshot.battery.as_ref().map(|battery| BatteryReading {
            charge_percent: battery.charge_percent,
            charging: battery.state == BatteryState::Charging,
        });
        let _ = alerts.observe(
            snapshot.global_cpu_usage,
            ram,
            snapshot.max_temperature(),
            battery,
            Instant::now(),
        );

        if last_services.elapsed() >= Duration::from_secs(30) {
            last_services = Instant::now();
            if let Ok(units) = services::fetch_services() {
                let _ = alerts.observe_services(&units, Instant::now());
                services = units;
            }
        }

        if last_containers.elapsed() >= Duration::from_secs(5) {
            last_containers = Instant::now();
            if let Ok((runtime, list)) = containers::fetch_containers() {
                container_runtime = Some(runtime);
                containers = list;
            }
        }

        let media = fetch_media();
        let mic_muted = fetch_mic_muted().unwrap_or(false);
        let ping_ms = state.ping_ms.lock().ok().and_then(|slot| *slot);

        let payload = ServerPayload {
            timestamp: unix_timestamp(),
            hostname: snapshot.host_name.clone(),
            system: snapshot,
            alerts: alerts.active().to_vec(),
            service_summary: services::summarize(&services),
            services: services.clone(),
            containers: containers.clone(),
            container_runtime,
            media,
            mic_muted,
            ping_ms,
            shortcuts: shortcuts.clone(),
        };

        if let Ok(encoded) = serde_json::to_string(&payload) {
            if let Ok(mut latest) = state.latest_payload.lock() {
                *latest = Some(encoded.clone());
            }
            let _ = state.payload_tx.send(encoded);
        }

        std::thread::sleep(Duration::from_secs(1));
    }
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_generated_token() {
        let token = Uuid::new_v4();
        assert!(token_matches(token, Some(&token.to_string())));
        assert!(!token_matches(token, Some("token-invalide")));
        assert!(!token_matches(token, None));
    }

    #[test]
    fn bearer_header_must_match_exactly() {
        let token = Uuid::new_v4();
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            format!("Bearer {token}").parse().expect("valid header"),
        );
        assert!(authorized(&headers, token));
        assert!(!authorized(&headers, Uuid::new_v4()));
        assert!(!authorized(&HeaderMap::new(), token));
    }

    #[test]
    fn payload_serializes_every_required_section() {
        let payload = ServerPayload {
            timestamp: 42,
            hostname: "hôte-test".to_owned(),
            system: SystemSnapshot {
                host_name: "hôte-test".to_owned(),
                global_cpu_usage: 12.5,
                ..SystemSnapshot::default()
            },
            alerts: vec![Alert {
                kind: crate::alerts::AlertKind::Cpu,
                message: "CPU 95%".to_owned(),
            }],
            services: vec![ServiceUnit {
                unit: "nginx.service".to_owned(),
                active: "active".to_owned(),
                ..ServiceUnit::default()
            }],
            service_summary: ServiceSummary {
                total: 1,
                active: 1,
                failed: 0,
            },
            containers: vec![ContainerInfo {
                id: "abc123".to_owned(),
                name: "web".to_owned(),
                ..ContainerInfo::default()
            }],
            container_runtime: Some(RuntimeKind::Docker),
            media: Some(MediaInfo {
                status: "Playing".to_owned(),
                title: "Morceau".to_owned(),
                artist: "Artiste".to_owned(),
            }),
            mic_muted: true,
            ping_ms: Some(12.5),
            shortcuts: vec![ShortcutInfo {
                id: "browser".to_owned(),
                label: "Navigateur".to_owned(),
                icon: "web".to_owned(),
            }],
        };

        let encoded = serde_json::to_string(&payload).expect("payload should serialize");
        let value: Value = serde_json::from_str(&encoded).expect("payload should be valid JSON");

        assert_eq!(value["hostname"], "hôte-test");
        assert_eq!(value["system"]["global_cpu_usage"], 12.5);
        assert_eq!(value["alerts"][0]["message"], "CPU 95%");
        assert_eq!(value["service_summary"]["total"], 1);
        assert_eq!(value["containers"][0]["name"], "web");
        assert_eq!(value["container_runtime"], "Docker");
        assert_eq!(value["media"]["status"], "Playing");
        assert_eq!(value["mic_muted"], true);
        assert_eq!(value["ping_ms"], 12.5);
        assert_eq!(value["shortcuts"][0]["id"], "browser");
        assert!(value["shortcuts"][0].get("command").is_none());
    }

    #[test]
    fn builds_a_websocket_url_with_the_token() {
        let token = Uuid::new_v4();
        let url = websocket_url(Some(IpAddr::from([192, 168, 1, 42])), 8765, token);
        assert_eq!(url, format!("ws://192.168.1.42:8765/ws?token={token}"));
    }

    #[test]
    fn pairing_qr_fits_a_standard_80x24_terminal() {
        let token = Uuid::new_v4();
        let url = websocket_url(Some(IpAddr::from([192, 168, 1, 42])), 8765, token);
        let qr = qr_ascii(&url);
        let lines: Vec<&str> = qr.lines().collect();
        let width = lines
            .iter()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        let popup_width = width.max(url.chars().count()) + 6;
        let popup_height = lines.len() + 5;
        assert!(popup_width <= 80, "pop-up trop large : {popup_width}");
        assert!(popup_height <= 24, "pop-up trop haute : {popup_height}");
    }

    #[test]
    fn rejects_unknown_actions_and_missing_targets() {
        let unknown = ActionRequest {
            action: "format_disk".to_owned(),
            target: None,
        };
        assert!(execute_action(&unknown, &[]).is_err());

        let missing = ActionRequest {
            action: "restart_service".to_owned(),
            target: None,
        };
        assert!(execute_action(&missing, &[]).is_err());

        let missing_shortcut = ActionRequest {
            action: "run_shortcut".to_owned(),
            target: None,
        };
        assert!(execute_action(&missing_shortcut, &[]).is_err());
    }

    #[test]
    fn parses_playerctl_metadata_output() {
        let media = parse_playerctl_output("Playing|Morceau|Artiste\n")
            .expect("valid playerctl output should parse");
        assert_eq!(
            media,
            MediaInfo {
                status: "Playing".to_owned(),
                title: "Morceau".to_owned(),
                artist: "Artiste".to_owned(),
            }
        );

        assert_eq!(
            parse_playerctl_output("Paused|Titre|").map(|media| media.status),
            Some("Paused".to_owned())
        );
        assert_eq!(
            parse_playerctl_output("Unknown|Titre|Artiste").map(|media| media.status),
            Some("Stopped".to_owned())
        );
        assert!(parse_playerctl_output("").is_none());
        assert!(parse_playerctl_output("|Titre|Artiste").is_none());
    }

    #[test]
    fn parses_pactl_mute_state() {
        assert_eq!(parse_mic_muted("Mute: yes\n"), Some(true));
        assert_eq!(parse_mic_muted("Mute: no\n"), Some(false));
        assert_eq!(parse_mic_muted("erreur"), None);
    }

    #[test]
    fn parses_ping_latency() {
        let output = "64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=12.3 ms\n";
        assert_eq!(parse_ping_ms(output), Some(12.3));
        assert_eq!(parse_ping_ms("time=8ms"), Some(8.0));
        assert_eq!(parse_ping_ms("Destination unreachable"), None);
    }

    #[test]
    fn run_shortcut_only_accepts_declared_ids() {
        let shortcuts = crate::config::default_shortcuts();
        assert!(run_shortcut(&shortcuts, "commande-arbitraire").is_err());
        assert!(run_shortcut(&shortcuts, "").is_err());

        let custom = [DeckShortcut {
            id: "test".to_owned(),
            label: "Test".to_owned(),
            icon: "bolt".to_owned(),
            command: "true".to_owned(),
        }];
        assert!(run_shortcut(&custom, "test").is_ok());
    }

    #[test]
    fn shortcut_payload_never_leaks_commands() {
        let shortcut = DeckShortcut {
            id: "terminal".to_owned(),
            label: "Terminal".to_owned(),
            icon: "terminal".to_owned(),
            command: "x-terminal-emulator".to_owned(),
        };
        let encoded = serde_json::to_string(&ShortcutInfo::from(&shortcut))
            .expect("shortcut should serialize");
        assert!(encoded.contains("\"id\":\"terminal\""));
        assert!(!encoded.contains("x-terminal-emulator"));
    }
}
