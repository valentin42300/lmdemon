use std::process::Command;

use serde::{Deserialize, Serialize};

/// Number of journal lines shown in the Services preview.
pub const JOURNAL_LINES: usize = 25;

/// A `systemd` service unit as reported by `systemctl list-units`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ServiceUnit {
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub load: String,
    #[serde(default)]
    pub active: String,
    #[serde(default)]
    pub sub: String,
    #[serde(default)]
    pub description: String,
}

impl ServiceUnit {
    /// A unit is considered failed as soon as either of its states says so.
    pub fn is_failed(&self) -> bool {
        self.active.eq_ignore_ascii_case("failed") || self.sub.eq_ignore_ascii_case("failed")
    }

    pub fn is_running(&self) -> bool {
        self.active.eq_ignore_ascii_case("active") && self.sub.eq_ignore_ascii_case("running")
    }

    pub fn is_inactive(&self) -> bool {
        self.active.eq_ignore_ascii_case("inactive")
            || self.load.eq_ignore_ascii_case("not-found")
            || self.load.eq_ignore_ascii_case("masked")
    }

    /// Case-insensitive match on the unit name or its description.
    pub fn matches(&self, filter: &str) -> bool {
        if filter.is_empty() {
            return true;
        }

        let filter = filter.to_lowercase();
        self.unit.to_lowercase().contains(&filter)
            || self.description.to_lowercase().contains(&filter)
    }
}

/// Aggregate counters displayed above the service table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ServiceSummary {
    pub total: usize,
    pub active: usize,
    pub failed: usize,
}

pub fn summarize(services: &[ServiceUnit]) -> ServiceSummary {
    let mut summary = ServiceSummary {
        total: services.len(),
        ..ServiceSummary::default()
    };

    for service in services {
        if service.active.eq_ignore_ascii_case("active") {
            summary.active += 1;
        }
        if service.is_failed() {
            summary.failed += 1;
        }
    }

    summary
}

/// Filters then keeps the `systemctl` ordering (units are already sorted).
pub fn filter_services<'a>(
    services: &'a [ServiceUnit],
    only_failed: bool,
    filter: &str,
) -> Vec<&'a ServiceUnit> {
    services
        .iter()
        .filter(|service| !only_failed || service.is_failed())
        .filter(|service| service.matches(filter))
        .collect()
}

/// Deserialises the `systemctl --output=json` payload.
pub fn parse_units(json: &str) -> Result<Vec<ServiceUnit>, serde_json::Error> {
    serde_json::from_str(json)
}

/// Runs `systemctl list-units` and returns the available service units.
pub fn fetch_services() -> Result<Vec<ServiceUnit>, String> {
    let output = Command::new("systemctl")
        .args([
            "list-units",
            "--type=service",
            "--all",
            "--output=json",
            "--no-pager",
        ])
        .output()
        .map_err(|error| format!("systemctl introuvable : {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!("systemctl a échoué (code {})", output.status)
        } else {
            format!("systemctl a échoué : {stderr}")
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_units(&stdout).map_err(|error| format!("JSON systemctl invalide : {error}"))
}

/// Returns the last `lines` journal entries of a unit.
pub fn fetch_journal(unit: &str, lines: usize) -> Result<Vec<String>, String> {
    if !is_safe_unit_name(unit) {
        return Err("nom d'unité invalide".to_owned());
    }

    let output = Command::new("journalctl")
        .arg("-u")
        .arg(unit)
        .arg("-n")
        .arg(lines.to_string())
        .arg("--no-pager")
        .arg("--output=short")
        .output()
        .map_err(|error| format!("journalctl introuvable : {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!("journalctl a échoué (code {})", output.status)
        } else {
            format!("journalctl a échoué : {stderr}")
        });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_journal(&stdout))
}

/// Restarts a systemd unit on behalf of the companion app.
pub fn restart_service(unit: &str) -> Result<String, String> {
    if !is_safe_unit_name(unit) {
        return Err("nom d'unité invalide".to_owned());
    }

    let output = Command::new("systemctl")
        .args(["restart", unit])
        .output()
        .map_err(|error| format!("systemctl introuvable : {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(if stderr.is_empty() {
            format!("systemctl restart a échoué (code {})", output.status)
        } else {
            format!("systemctl restart a échoué : {stderr}")
        });
    }

    Ok(format!("Service {unit} redémarré"))
}

fn parse_journal(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Refuses empty names and options so user input can never be injected.
fn is_safe_unit_name(unit: &str) -> bool {
    !unit.is_empty() && !unit.starts_with('-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"[
        {
            "unit": "nginx.service",
            "load": "loaded",
            "active": "active",
            "sub": "running",
            "description": "A high performance web server"
        },
        {
            "unit": "broken.service",
            "load": "loaded",
            "active": "failed",
            "sub": "failed",
            "description": "Broken unit"
        },
        {
            "unit": "old.service",
            "load": "not-found",
            "active": "inactive",
            "sub": "dead",
            "description": "Old unit"
        },
        {
            "unit": "masked.service",
            "load": "masked",
            "active": "inactive",
            "sub": "dead",
            "description": "Masked unit"
        }
    ]"#;

    fn sample_units() -> Vec<ServiceUnit> {
        parse_units(SAMPLE).expect("sample JSON should parse")
    }

    #[test]
    fn parses_systemctl_json() {
        let units = sample_units();
        assert_eq!(units.len(), 4);
        assert_eq!(units[0].unit, "nginx.service");
        assert_eq!(units[0].load, "loaded");
        assert_eq!(units[0].active, "active");
        assert_eq!(units[0].sub, "running");
        assert_eq!(units[0].description, "A high performance web server");
    }

    #[test]
    fn ignores_unknown_json_fields() {
        let json = r#"[{"unit":"a.service","load":"loaded","active":"active","sub":"running","description":"A","job":null,"type":"service"}]"#;
        let units = parse_units(json).expect("extra fields should be ignored");
        assert_eq!(units.len(), 1);
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_units("not json").is_err());
        assert!(parse_units(r#"{"unit":"a.service"}"#).is_err());
    }

    #[test]
    fn classifies_failed_and_running_units() {
        let units = sample_units();
        assert!(units[1].is_failed());
        assert!(!units[0].is_failed());
        assert!(units[0].is_running());
        assert!(units[2].is_inactive());
        assert!(units[3].is_inactive());
    }

    #[test]
    fn filters_failed_services_only() {
        let units = sample_units();
        let failed = filter_services(&units, true, "");
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].unit, "broken.service");
    }

    #[test]
    fn searches_unit_name_and_description_case_insensitively() {
        let units = sample_units();

        let by_name = filter_services(&units, false, "NGINX");
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].unit, "nginx.service");

        let by_description = filter_services(&units, false, "web");
        assert_eq!(by_description.len(), 1);
        assert_eq!(by_description[0].unit, "nginx.service");

        let combined = filter_services(&units, true, "web");
        assert!(combined.is_empty());
    }

    #[test]
    fn summary_counts_active_and_failed_services() {
        let summary = summarize(&sample_units());
        assert_eq!(
            summary,
            ServiceSummary {
                total: 4,
                active: 1,
                failed: 1,
            }
        );
        assert_eq!(summarize(&[]), ServiceSummary::default());
    }

    #[test]
    fn parses_journal_output_and_drops_blank_lines() {
        let journal = parse_journal("ligne 1\r\n\r\nligne 2\n  \n");
        assert_eq!(journal, ["ligne 1", "ligne 2"]);
        assert!(parse_journal("").is_empty());
    }

    #[test]
    fn refuses_unsafe_unit_names() {
        assert!(is_safe_unit_name("nginx.service"));
        assert!(is_safe_unit_name("getty@tty1.service"));
        assert!(!is_safe_unit_name(""));
        assert!(!is_safe_unit_name("--all"));
    }
}
