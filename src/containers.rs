use std::process::Command;

use serde::Deserialize;

/// Number of log lines shown in the container preview.
pub const CONTAINER_LOG_LINES: usize = 25;

/// Container runtime detected on the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeKind {
    Docker,
    Podman,
}

impl RuntimeKind {
    /// Binary name used to spawn the runtime CLI.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }

    /// Human-readable label shown in the UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Docker => "Docker",
            Self::Podman => "Podman",
        }
    }
}

/// A container row displayed in the Containers tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContainerInfo {
    /// Short 12-character ID shown in the UI and accepted by CLI commands.
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
}

impl ContainerInfo {
    pub fn is_running(&self) -> bool {
        self.state.eq_ignore_ascii_case("running")
    }

    pub fn is_paused(&self) -> bool {
        let state = self.state.to_ascii_lowercase();
        state == "paused" || state == "restarting"
    }

    /// Case-insensitive match on the container name or its image.
    pub fn matches(&self, filter: &str) -> bool {
        if filter.is_empty() {
            return true;
        }

        let filter = filter.to_lowercase();
        self.name.to_lowercase().contains(&filter) || self.image.to_lowercase().contains(&filter)
    }
}

/// Aggregate counters displayed above the container table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContainerSummary {
    pub total: usize,
    pub running: usize,
}

pub fn summarize(containers: &[ContainerInfo]) -> ContainerSummary {
    let mut summary = ContainerSummary {
        total: containers.len(),
        ..ContainerSummary::default()
    };

    for container in containers {
        if container.is_running() {
            summary.running += 1;
        }
    }

    summary
}

/// Filters then keeps the `ps` ordering.
pub fn filter_containers<'a>(
    containers: &'a [ContainerInfo],
    only_running: bool,
    filter: &str,
) -> Vec<&'a ContainerInfo> {
    containers
        .iter()
        .filter(|container| !only_running || container.is_running())
        .filter(|container| container.matches(filter))
        .collect()
}

/// A `docker ps -a --format json` line: one flat JSON object per container.
#[derive(Debug, Deserialize)]
struct DockerContainer {
    #[serde(default, rename = "ID")]
    id: String,
    #[serde(default, rename = "Image")]
    image: String,
    #[serde(default, rename = "Names")]
    names: String,
    #[serde(default, rename = "State")]
    state: String,
    #[serde(default, rename = "Status")]
    status: String,
    #[serde(default, rename = "Ports")]
    ports: String,
}

/// A `podman ps -a --format json` entry: a single JSON array of objects.
#[derive(Debug, Deserialize)]
struct PodmanContainer {
    #[serde(default, rename = "Id")]
    id: String,
    #[serde(default, rename = "Names")]
    names: Vec<String>,
    #[serde(default, rename = "Image")]
    image: String,
    #[serde(default, rename = "State")]
    state: String,
    #[serde(default, rename = "Status")]
    status: String,
    #[serde(default, rename = "Ports")]
    ports: Vec<PodmanPort>,
}

/// One entry of a Podman `Ports` array.
#[derive(Debug, Deserialize)]
struct PodmanPort {
    #[serde(default, rename = "host_ip")]
    host_ip: String,
    #[serde(default, rename = "host_port")]
    host_port: Option<u64>,
    #[serde(default, rename = "container_port")]
    container_port: Option<u64>,
    #[serde(default, rename = "protocol")]
    protocol: String,
}

/// Shortens a 64-character engine ID to the 12 characters CLIs display.
fn short_id(id: &str) -> String {
    id.chars().take(12).collect()
}

fn podman_ports_label(ports: &[PodmanPort]) -> String {
    ports
        .iter()
        .map(|port| match (port.host_port, port.container_port) {
            (Some(host), Some(container)) => {
                let host_ip = if port.host_ip.is_empty() {
                    "0.0.0.0"
                } else {
                    port.host_ip.as_str()
                };
                let protocol = if port.protocol.is_empty() {
                    "tcp"
                } else {
                    port.protocol.as_str()
                };
                format!("{host_ip}:{host}->{container}/{protocol}")
            }
            (None, Some(container)) => {
                if port.protocol.is_empty() {
                    container.to_string()
                } else {
                    format!("{container}/{}", port.protocol)
                }
            }
            _ => String::new(),
        })
        .filter(|label| !label.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn from_docker(container: DockerContainer) -> ContainerInfo {
    ContainerInfo {
        id: short_id(&container.id),
        name: container.names.trim_start_matches('/').to_owned(),
        image: container.image,
        state: container.state,
        status: container.status,
        ports: container.ports,
    }
}

fn from_podman(container: PodmanContainer) -> ContainerInfo {
    let name = container
        .names
        .first()
        .map(|name| name.trim_start_matches('/').to_owned())
        .unwrap_or_default();
    ContainerInfo {
        id: short_id(&container.id),
        name,
        image: container.image,
        state: container.state,
        status: container.status,
        ports: podman_ports_label(&container.ports),
    }
}

/// Parses `ps -a --format json` output: a JSON array (Podman) or one JSON
/// object per line (Docker). Docker output wins on ambiguity since the
/// runtime is detected before parsing.
fn parse_ps(output: &str, runtime: RuntimeKind) -> Result<Vec<ContainerInfo>, serde_json::Error> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    if runtime == RuntimeKind::Podman || trimmed.starts_with('[') {
        return parse_podman_array(trimmed);
    }

    parse_docker_lines(trimmed)
}

fn parse_podman_array(output: &str) -> Result<Vec<ContainerInfo>, serde_json::Error> {
    let containers: Vec<PodmanContainer> = serde_json::from_str(output)?;
    Ok(containers.into_iter().map(from_podman).collect())
}

fn parse_docker_lines(output: &str) -> Result<Vec<ContainerInfo>, serde_json::Error> {
    output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<DockerContainer>(line).map(from_docker))
        .collect()
}

/// Detects the container runtime, preferring Docker when both are installed.
pub fn detect_runtime() -> Option<RuntimeKind> {
    for runtime in [RuntimeKind::Docker, RuntimeKind::Podman] {
        let Ok(output) = Command::new(runtime.name()).arg("--version").output() else {
            continue;
        };
        if output.status.success() {
            return Some(runtime);
        }
    }

    None
}

/// Lists every container (`ps -a`) with the detected runtime.
pub fn fetch_containers() -> Result<(RuntimeKind, Vec<ContainerInfo>), String> {
    let Some(runtime) = detect_runtime() else {
        return Err("ni docker ni podman détecté — installez Docker ou Podman".to_owned());
    };

    let output = Command::new(runtime.name())
        .args(["ps", "-a", "--format", "json"])
        .output()
        .map_err(|error| format!("{} introuvable : {error}", runtime.name()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!("{} ps a échoué (code {})", runtime.name(), output.status)
        } else {
            format!("{} ps a échoué : {stderr}", runtime.name())
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ps(&stdout, runtime)
        .map_err(|error| format!("JSON {} invalide : {error}", runtime.name()))
        .map(|containers| (runtime, containers))
}

/// Returns the last `CONTAINER_LOG_LINES` log lines, `stdout` then `stderr`.
pub fn fetch_logs(runtime: RuntimeKind, id: &str) -> Result<Vec<String>, String> {
    if !is_safe_container_id(id) {
        return Err("identifiant de conteneur invalide".to_owned());
    }

    let output = Command::new(runtime.name())
        .args(["logs", "--tail", &CONTAINER_LOG_LINES.to_string(), id])
        .output()
        .map_err(|error| format!("{} introuvable : {error}", runtime.name()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!("{} logs a échoué (code {})", runtime.name(), output.status)
        } else {
            format!("{} logs a échoué : {stderr}", runtime.name())
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    Ok(parse_logs(&stdout, &stderr))
}

fn parse_logs(stdout: &str, stderr: &str) -> Vec<String> {
    stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Runs a lifecycle command (`start`, `stop`, `restart`) on a container.
fn run_action(runtime: RuntimeKind, action: &str, id: &str) -> Result<String, String> {
    if !is_safe_container_id(id) {
        return Err("identifiant de conteneur invalide".to_owned());
    }

    let output = Command::new(runtime.name())
        .args([action, id])
        .output()
        .map_err(|error| format!("{} introuvable : {error}", runtime.name()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!(
                "{} {action} a échoué (code {})",
                runtime.name(),
                output.status
            )
        } else {
            format!("{} {action} a échoué : {stderr}", runtime.name())
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub fn start_container(runtime: RuntimeKind, id: &str) -> Result<String, String> {
    run_action(runtime, "start", id)
}

pub fn stop_container(runtime: RuntimeKind, id: &str) -> Result<String, String> {
    run_action(runtime, "stop", id)
}

pub fn restart_container(runtime: RuntimeKind, id: &str) -> Result<String, String> {
    run_action(runtime, "restart", id)
}

/// Refuses empty IDs and options so user input can never be injected.
fn is_safe_container_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCKER_PS: &str = concat!(
        "{\"Command\":\"nginx -g daemon\",\"CreatedAt\":\"2026-11-01\",\"ID\":\"a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90\",\"Image\":\"nginx:latest\",\"Labels\":\"-\",\"LocalVolumes\":\"0\",\"Mounts\":\"-\",\"Names\":\"web\",\"Networks\":\"bridge\",\"Ports\":\"0.0.0.0:8080->80/tcp\",\"RunningFor\":\"Up 2 hours\",\"Size\":\"0B\",\"State\":\"running\",\"Status\":\"Up 2 hours\"}\n",
        "{\"Command\":\"redis-server\",\"CreatedAt\":\"2026-10-01\",\"ID\":\"f1e2d3c4b5a69788796a5b4c3d2e1f00a1b2c3d4e5f60718293a4b5c6d7e8f90\",\"Image\":\"redis:7\",\"Labels\":\"-\",\"LocalVolumes\":\"1\",\"Mounts\":\"-\",\"Names\":\"cache\",\"Networks\":\"bridge\",\"Ports\":\"\",\"RunningFor\":\"Exited\",\"Size\":\"0B\",\"State\":\"exited\",\"Status\":\"Exited (0) 5 minutes ago\"}\n",
    );

    const PODMAN_PS: &str = r#"[
        {
            "Id": "b1c2d3e4f5a60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "Names": ["/api"],
            "Image": "my-registry/api:2",
            "State": "running",
            "Status": "Up 3 days",
            "Ports": [
                {"host_ip": "", "host_port": 3000, "container_port": 3000, "protocol": "tcp"}
            ]
        },
        {
            "Id": "c1d2e3f4a5b60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "Names": ["/worker"],
            "Image": "my-registry/worker:2",
            "State": "created",
            "Status": "Created",
            "Ports": []
        }
    ]"#;

    fn docker_containers() -> Vec<ContainerInfo> {
        parse_ps(DOCKER_PS, RuntimeKind::Docker).expect("docker sample should parse")
    }

    fn podman_containers() -> Vec<ContainerInfo> {
        parse_ps(PODMAN_PS, RuntimeKind::Podman).expect("podman sample should parse")
    }

    #[test]
    fn parses_docker_lines_with_short_ids() {
        let containers = docker_containers();
        assert_eq!(containers.len(), 2);

        assert_eq!(containers[0].id, "a1b2c3d4e5f6");
        assert_eq!(containers[0].name, "web");
        assert_eq!(containers[0].image, "nginx:latest");
        assert_eq!(containers[0].state, "running");
        assert_eq!(containers[0].status, "Up 2 hours");
        assert_eq!(containers[0].ports, "0.0.0.0:8080->80/tcp");
        assert!(containers[0].is_running());

        assert_eq!(containers[1].id, "f1e2d3c4b5a6");
        assert_eq!(containers[1].state, "exited");
        assert_eq!(containers[1].status, "Exited (0) 5 minutes ago");
        assert!(containers[1].ports.is_empty());
        assert!(!containers[1].is_running());
    }

    #[test]
    fn parses_podman_array_with_names_and_ports() {
        let containers = podman_containers();
        assert_eq!(containers.len(), 2);

        assert_eq!(containers[0].id, "b1c2d3e4f5a6");
        assert_eq!(containers[0].name, "api");
        assert_eq!(containers[0].image, "my-registry/api:2");
        assert!(containers[0].is_running());
        assert_eq!(containers[0].ports, "0.0.0.0:3000->3000/tcp");

        assert_eq!(containers[1].name, "worker");
        assert!(!containers[1].is_running());
        assert!(containers[1].ports.is_empty());
    }

    #[test]
    fn empty_output_yields_no_containers() {
        assert!(parse_ps("", RuntimeKind::Docker).expect("empty").is_empty());
        assert!(
            parse_ps("  \n ", RuntimeKind::Podman)
                .expect("blank")
                .is_empty()
        );
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_ps("not json", RuntimeKind::Docker).is_err());
        assert!(parse_ps("[{\"Id\":", RuntimeKind::Podman).is_err());
    }

    #[test]
    fn paused_or_restarting_counts_as_paused() {
        let paused = ContainerInfo {
            state: "paused".to_owned(),
            ..ContainerInfo::default()
        };
        let restarting = ContainerInfo {
            state: "Restarting".to_owned(),
            ..ContainerInfo::default()
        };
        let exited = ContainerInfo {
            state: "exited".to_owned(),
            ..ContainerInfo::default()
        };
        assert!(paused.is_paused());
        assert!(restarting.is_paused());
        assert!(!exited.is_paused());
        assert!(!exited.is_running());
    }

    #[test]
    fn filters_running_containers_only() {
        let containers = docker_containers();
        let running = filter_containers(&containers, true, "");
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].name, "web");
    }

    #[test]
    fn searches_name_and_image_case_insensitively() {
        let containers = docker_containers();

        let by_name = filter_containers(&containers, false, "WEB");
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].name, "web");

        let by_image = filter_containers(&containers, false, "redis");
        assert_eq!(by_image.len(), 1);
        assert_eq!(by_image[0].name, "cache");

        let combined = filter_containers(&containers, true, "redis");
        assert!(combined.is_empty());
    }

    #[test]
    fn summary_counts_running_containers() {
        assert_eq!(
            summarize(&docker_containers()),
            ContainerSummary {
                total: 2,
                running: 1,
            }
        );
        assert_eq!(summarize(&[]), ContainerSummary::default());
    }

    #[test]
    fn parses_logs_and_drops_blank_lines() {
        let logs = parse_logs("ligne 1\r\n\r\nligne 2\n  \n", "erreur 1\n\n");
        assert_eq!(logs, ["ligne 1", "ligne 2", "erreur 1"]);
        assert!(parse_logs("", "").is_empty());
    }

    #[test]
    fn refuses_unsafe_container_ids() {
        assert!(is_safe_container_id("a1b2c3d4e5f6"));
        assert!(!is_safe_container_id(""));
        assert!(!is_safe_container_id("--format"));
        assert!(fetch_logs(RuntimeKind::Docker, "--format").is_err());
        assert!(start_container(RuntimeKind::Docker, "").is_err());
    }

    #[test]
    fn runtime_names_match_cli_binaries() {
        assert_eq!(RuntimeKind::Docker.name(), "docker");
        assert_eq!(RuntimeKind::Podman.name(), "podman");
        assert_eq!(RuntimeKind::Docker.label(), "Docker");
        assert_eq!(RuntimeKind::Podman.label(), "Podman");
    }
}
