use std::{
    net::IpAddr,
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
    config::AlertThresholds,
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
}

struct ServerState {
    token: Uuid,
    payload_tx: broadcast::Sender<String>,
    latest_payload: Mutex<Option<String>>,
    log_tx: mpsc::Sender<ServerLog>,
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
fn qr_ascii(data: &str) -> String {
    const QUIET_ZONE: usize = 2;

    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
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
    thresholds: AlertThresholds,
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
    });

    start_metrics_thread(Arc::clone(&state), thresholds);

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
    let result = tokio::task::spawn_blocking(move || execute_action(&request)).await;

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

fn execute_action(request: &ActionRequest) -> Result<String, String> {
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
        other => Err(format!("action inconnue : {other}")),
    }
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

        let payload = ServerPayload {
            timestamp: unix_timestamp(),
            hostname: snapshot.host_name.clone(),
            system: snapshot,
            alerts: alerts.active().to_vec(),
            service_summary: services::summarize(&services),
            services: services.clone(),
            containers: containers.clone(),
            container_runtime,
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
        };

        let encoded = serde_json::to_string(&payload).expect("payload should serialize");
        let value: Value = serde_json::from_str(&encoded).expect("payload should be valid JSON");

        assert_eq!(value["hostname"], "hôte-test");
        assert_eq!(value["system"]["global_cpu_usage"], 12.5);
        assert_eq!(value["alerts"][0]["message"], "CPU 95%");
        assert_eq!(value["service_summary"]["total"], 1);
        assert_eq!(value["containers"][0]["name"], "web");
        assert_eq!(value["container_runtime"], "Docker");
    }

    #[test]
    fn builds_a_websocket_url_with_the_token() {
        let token = Uuid::new_v4();
        let url = websocket_url(Some(IpAddr::from([192, 168, 1, 42])), 8765, token);
        assert_eq!(url, format!("ws://192.168.1.42:8765/ws?token={token}"));
    }

    #[test]
    fn rejects_unknown_actions_and_missing_targets() {
        let unknown = ActionRequest {
            action: "format_disk".to_owned(),
            target: None,
        };
        assert!(execute_action(&unknown).is_err());

        let missing = ActionRequest {
            action: "restart_service".to_owned(),
            target: None,
        };
        assert!(execute_action(&missing).is_err());
    }
}
