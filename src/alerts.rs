use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::{config::AlertThresholds, services::ServiceUnit};

/// A threshold must stay exceeded for this long before an alert fires, which
/// filters out short-lived spikes.
pub const CONFIRMATION_DELAY: Duration = Duration::from_secs(3);

/// Identifies an alert type. The service variant carries the unit name so each
/// failed service has its own cooldown.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub enum AlertKind {
    Cpu,
    Ram,
    Temperature,
    Battery,
    ServiceFailed(String),
}

/// A concrete alert, currently active or just triggered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Alert {
    pub kind: AlertKind,
    pub message: String,
}

/// Battery data needed by the alert engine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryReading {
    pub charge_percent: f32,
    pub charging: bool,
}

/// Evaluates metrics and raises/resolves alerts with persistence and cooldown.
#[derive(Debug)]
pub struct AlertManager {
    thresholds: AlertThresholds,
    active: Vec<Alert>,
    pending_since: HashMap<AlertKind, Instant>,
    last_fired: HashMap<AlertKind, Instant>,
    known_failed: HashSet<String>,
    services_initialized: bool,
}

impl AlertManager {
    pub fn new(thresholds: AlertThresholds) -> Self {
        Self {
            thresholds,
            active: Vec::new(),
            pending_since: HashMap::new(),
            last_fired: HashMap::new(),
            known_failed: HashSet::new(),
            services_initialized: false,
        }
    }

    /// Applies new thresholds. Existing states are dropped so the next sample
    /// is re-evaluated from scratch with the new values.
    pub fn set_thresholds(&mut self, thresholds: AlertThresholds) {
        if thresholds == self.thresholds {
            return;
        }

        self.thresholds = thresholds;
        self.active.clear();
        self.pending_since.clear();
    }

    /// Alerts currently above their threshold.
    pub fn active(&self) -> &[Alert] {
        &self.active
    }

    /// Evaluates CPU, RAM, temperature and battery values.
    pub fn observe(
        &mut self,
        cpu_percent: f32,
        ram_percent: f32,
        max_temperature: Option<f32>,
        battery: Option<BatteryReading>,
        now: Instant,
    ) -> Vec<Alert> {
        if !self.thresholds.enabled {
            return Vec::new();
        }

        let thresholds = self.thresholds;
        let mut fired = Vec::new();

        if let Some(alert) = self.evaluate(
            AlertKind::Cpu,
            cpu_percent.is_finite() && cpu_percent >= thresholds.cpu_percent,
            format!("CPU {cpu_percent:.0}%"),
            now,
        ) {
            fired.push(alert);
        }

        if let Some(alert) = self.evaluate(
            AlertKind::Ram,
            ram_percent.is_finite() && ram_percent >= thresholds.ram_percent,
            format!("RAM {ram_percent:.0}%"),
            now,
        ) {
            fired.push(alert);
        }

        let temperature = max_temperature.filter(|value| value.is_finite());
        if let Some(alert) = self.evaluate(
            AlertKind::Temperature,
            temperature.is_some_and(|value| value >= thresholds.temp_celsius),
            temperature
                .map(|value| format!("Temp CPU {value:.0}°C"))
                .unwrap_or_default(),
            now,
        ) {
            fired.push(alert);
        }

        let battery_exceeded = battery.is_some_and(|reading| {
            !reading.charging
                && reading.charge_percent.is_finite()
                && reading.charge_percent <= thresholds.battery_low_percent
        });
        if let Some(alert) = self.evaluate(
            AlertKind::Battery,
            battery_exceeded,
            battery
                .map(|reading| format!("Batterie {:.0}%", reading.charge_percent))
                .unwrap_or_default(),
            now,
        ) {
            fired.push(alert);
        }

        fired
    }

    /// Detects services that newly entered the `failed` state.
    ///
    /// The first observation seeds the baseline: pre-existing failures do not
    /// alert at startup, only units that fail afterwards do.
    pub fn observe_services(&mut self, units: &[ServiceUnit], now: Instant) -> Vec<Alert> {
        let failed: HashSet<String> = units
            .iter()
            .filter(|unit| unit.is_failed())
            .map(|unit| unit.unit.clone())
            .collect();

        if !self.services_initialized {
            self.services_initialized = true;
            self.known_failed = failed;
            return Vec::new();
        }

        if !self.thresholds.enabled {
            self.active
                .retain(|alert| !matches!(alert.kind, AlertKind::ServiceFailed(_)));
            self.known_failed = failed;
            return Vec::new();
        }

        let new_failures: Vec<String> = failed.difference(&self.known_failed).cloned().collect();
        let cooldown = Duration::from_secs(self.thresholds.cooldown_secs);
        let mut fired = Vec::new();

        for unit in new_failures {
            let kind = AlertKind::ServiceFailed(unit.clone());
            let cooling_down = self
                .last_fired
                .get(&kind)
                .is_some_and(|last| now.saturating_duration_since(*last) < cooldown);
            if cooling_down {
                continue;
            }

            let alert = Alert {
                kind: kind.clone(),
                message: format!("Service {unit} en échec"),
            };
            self.active.push(alert.clone());
            self.last_fired.insert(kind, now);
            fired.push(alert);
        }

        // A recovered service stops being an active alert.
        self.active.retain(|alert| match &alert.kind {
            AlertKind::ServiceFailed(unit) => failed.contains(unit),
            _ => true,
        });
        self.known_failed = failed;

        fired
    }

    fn evaluate(
        &mut self,
        kind: AlertKind,
        exceeded: bool,
        message: String,
        now: Instant,
    ) -> Option<Alert> {
        if !exceeded {
            self.pending_since.remove(&kind);
            self.active.retain(|alert| alert.kind != kind);
            return None;
        }

        let since = match self.pending_since.get(&kind).copied() {
            Some(since) => since,
            None => {
                self.pending_since.insert(kind.clone(), now);
                now
            }
        };

        if now.saturating_duration_since(since) < CONFIRMATION_DELAY
            || self.active.iter().any(|alert| alert.kind == kind)
        {
            return None;
        }

        let cooldown = Duration::from_secs(self.thresholds.cooldown_secs);
        let cooling_down = self
            .last_fired
            .get(&kind)
            .is_some_and(|last| now.saturating_duration_since(*last) < cooldown);
        if cooling_down {
            return None;
        }

        let alert = Alert {
            kind: kind.clone(),
            message,
        };
        self.active.push(alert.clone());
        self.last_fired.insert(kind, now);

        Some(alert)
    }
}

/// Sends a desktop notification, ignoring every D-Bus/notification-server error.
pub fn notify_desktop(message: &str) {
    let _ = notify_rust::Notification::new()
        .summary("lmdemon — Alerte")
        .body(message)
        .icon("dialog-warning")
        .timeout(notify_rust::Timeout::Milliseconds(5_000))
        .show();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::ServiceUnit;

    fn manager() -> AlertManager {
        AlertManager::new(AlertThresholds::default())
    }

    fn service(unit: &str, active: &str) -> ServiceUnit {
        ServiceUnit {
            unit: unit.to_owned(),
            load: "loaded".to_owned(),
            active: active.to_owned(),
            sub: if active == "failed" {
                "failed"
            } else {
                "running"
            }
            .to_owned(),
            description: format!("Description de {unit}"),
        }
    }

    #[test]
    fn waits_three_seconds_before_raising_an_alert() {
        let mut manager = manager();
        let start = Instant::now();

        assert!(manager.observe(95.0, 10.0, None, None, start).is_empty());
        assert!(
            manager
                .observe(95.0, 10.0, None, None, start + Duration::from_secs(2))
                .is_empty()
        );
        assert!(manager.active().is_empty());

        let fired = manager.observe(95.0, 10.0, None, None, start + Duration::from_secs(3));
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].kind, AlertKind::Cpu);
        assert_eq!(fired[0].message, "CPU 95%");
        assert_eq!(manager.active().len(), 1);
    }

    #[test]
    fn a_short_spike_does_not_raise_an_alert() {
        let mut manager = manager();
        let start = Instant::now();

        let _ = manager.observe(99.0, 10.0, None, None, start);
        let _ = manager.observe(10.0, 10.0, None, None, start + Duration::from_secs(2));
        let fired = manager.observe(99.0, 10.0, None, None, start + Duration::from_secs(4));

        assert!(fired.is_empty());
        assert!(manager.active().is_empty());
    }

    #[test]
    fn respects_the_cooldown_between_identical_alerts() {
        let mut manager = manager();
        let start = Instant::now();

        let _ = manager.observe(95.0, 10.0, None, None, start);
        assert_eq!(
            manager
                .observe(95.0, 10.0, None, None, start + Duration::from_secs(3))
                .len(),
            1
        );

        // Metric returns below the threshold: the alert resolves.
        let _ = manager.observe(10.0, 10.0, None, None, start + Duration::from_secs(4));
        assert!(manager.active().is_empty());

        // Still inside the 300 s cooldown, even after the 3 s confirmation.
        let _ = manager.observe(95.0, 10.0, None, None, start + Duration::from_secs(5));
        let fired = manager.observe(95.0, 10.0, None, None, start + Duration::from_secs(8));
        assert!(fired.is_empty());

        // Once the cooldown elapses, the sustained alert fires again.
        let fired = manager.observe(95.0, 10.0, None, None, start + Duration::from_secs(305));
        assert_eq!(fired.len(), 1);
    }

    #[test]
    fn resolves_an_alert_when_the_metric_drops() {
        let mut manager = manager();
        let start = Instant::now();

        let _ = manager.observe(95.0, 10.0, None, None, start);
        let _ = manager.observe(95.0, 10.0, None, None, start + Duration::from_secs(3));
        assert_eq!(manager.active().len(), 1);

        let fired = manager.observe(20.0, 10.0, None, None, start + Duration::from_secs(4));
        assert!(fired.is_empty());
        assert!(manager.active().is_empty());
    }

    #[test]
    fn evaluates_every_metric_and_its_direction() {
        let mut manager = manager();
        let start = Instant::now();

        let _ = manager.observe(
            95.0,
            95.0,
            Some(90.0),
            Some(BatteryReading {
                charge_percent: 10.0,
                charging: false,
            }),
            start,
        );

        let fired = manager.observe(
            95.0,
            95.0,
            Some(90.0),
            Some(BatteryReading {
                charge_percent: 10.0,
                charging: false,
            }),
            start + Duration::from_secs(3),
        );

        let kinds: Vec<&AlertKind> = fired.iter().map(|alert| &alert.kind).collect();
        assert_eq!(kinds.len(), 4);
        assert!(kinds.contains(&&AlertKind::Cpu));
        assert!(kinds.contains(&&AlertKind::Ram));
        assert!(kinds.contains(&&AlertKind::Temperature));
        assert!(kinds.contains(&&AlertKind::Battery));
        assert_eq!(manager.active().len(), 4);
    }

    #[test]
    fn charging_battery_never_raises_a_low_battery_alert() {
        let mut manager = manager();
        let start = Instant::now();
        let battery = Some(BatteryReading {
            charge_percent: 5.0,
            charging: true,
        });

        let _ = manager.observe(10.0, 10.0, None, battery, start);
        let fired = manager.observe(10.0, 10.0, None, battery, start + Duration::from_secs(3));

        assert!(fired.is_empty());
        assert!(manager.active().is_empty());
    }

    #[test]
    fn missing_temperature_is_ignored() {
        let mut manager = manager();
        let start = Instant::now();

        let _ = manager.observe(10.0, 10.0, None, None, start);
        let fired = manager.observe(10.0, 10.0, None, None, start + Duration::from_secs(3));

        assert!(fired.is_empty());
        assert!(manager.active().is_empty());
    }

    #[test]
    fn detects_new_failed_services_and_resolves_recovered_ones() {
        let mut manager = manager();
        let start = Instant::now();

        // First observation is the baseline: nothing fires.
        assert!(
            manager
                .observe_services(&[service("old.service", "failed")], start)
                .is_empty()
        );

        let units = [
            service("old.service", "failed"),
            service("new.service", "failed"),
        ];
        let fired = manager.observe_services(&units, start + Duration::from_secs(1));
        assert_eq!(fired.len(), 1);
        assert_eq!(
            fired[0].kind,
            AlertKind::ServiceFailed("new.service".to_owned())
        );
        assert_eq!(fired[0].message, "Service new.service en échec");

        // Re-observing the same list does not duplicate the alert.
        let fired = manager.observe_services(&units, start + Duration::from_secs(2));
        assert!(fired.is_empty());
        assert_eq!(manager.active().len(), 1);

        // The service recovers: the alert disappears.
        let units = [service("new.service", "active")];
        let fired = manager.observe_services(&units, start + Duration::from_secs(3));
        assert!(fired.is_empty());
        assert!(manager.active().is_empty());
    }

    #[test]
    fn service_alerts_obey_the_cooldown() {
        let mut manager = manager();
        let start = Instant::now();
        let failed = [service("flap.service", "failed")];

        let _ = manager.observe_services(&[], start);
        assert_eq!(manager.observe_services(&failed, start).len(), 1);
        let _ = manager.observe_services(&[], start + Duration::from_secs(1));

        // Fails again immediately: the cooldown suppresses the notification.
        let fired = manager.observe_services(&failed, start + Duration::from_secs(2));
        assert!(fired.is_empty());
        assert!(manager.active().is_empty());

        // Re-appearing after the cooldown fires again.
        let _ = manager.observe_services(&[], start + Duration::from_secs(301));
        let fired = manager.observe_services(&failed, start + Duration::from_secs(302));
        assert_eq!(fired.len(), 1);
    }

    #[test]
    fn disabled_alerts_never_fire_and_clear_active_ones() {
        let mut manager = manager();
        let start = Instant::now();
        manager.set_thresholds(AlertThresholds {
            enabled: false,
            ..AlertThresholds::default()
        });

        let _ = manager.observe(100.0, 100.0, Some(150.0), None, start);
        let fired = manager.observe(
            100.0,
            100.0,
            Some(150.0),
            None,
            start + Duration::from_secs(5),
        );

        assert!(fired.is_empty());
        assert!(manager.active().is_empty());
    }
}
