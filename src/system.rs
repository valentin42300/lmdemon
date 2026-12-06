use std::{
    cmp::Ordering,
    collections::VecDeque,
    time::{Duration, Instant},
};

use serde::Serialize;
use starship_battery::{
    Manager,
    units::{power, ratio, time},
};
use sysinfo::{
    Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, Pid, ProcessRefreshKind,
    ProcessStatus, ProcessesToUpdate, RefreshKind, Signal, System,
};

pub const NETWORK_HISTORY_LEN: usize = 60;
const VIRTUAL_FILESYSTEMS: [&str; 4] = ["tmpfs", "devtmpfs", "squashfs", "overlay"];

/// A process row displayed in the Processes tab.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProcessSnapshot {
    pub pid: u32,
    pub name: String,
    pub cpu_usage: f32,
    pub memory: u64,
    pub status: &'static str,
}

/// A network interface row displayed in the Network & Disks tab.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NetworkSnapshot {
    pub name: String,
    pub download_rate: u64,
    pub upload_rate: u64,
    pub total_received: u64,
    pub total_transmitted: u64,
}

/// A mounted partition displayed in the Network & Disks tab.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DiskSnapshot {
    pub mount_point: String,
    pub file_system: String,
    pub used_space: u64,
    pub available_space: u64,
    pub total_space: u64,
}

impl DiskSnapshot {
    pub fn usage_ratio(&self) -> f64 {
        memory_ratio(self.used_space, self.total_space)
    }
}

/// A thermal sensor row displayed in the Performance tab.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ThermalSnapshot {
    pub label: String,
    pub temperature: Option<f32>,
    pub critical: Option<f32>,
}

/// Severity of a temperature, used for the UI colour code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalLevel {
    Normal,
    Warm,
    Hot,
}

impl ThermalLevel {
    /// Green below 65 °C, yellow from 65 to 80 °C, red above 80 °C.
    pub fn from_temperature(temperature: f32) -> Self {
        if !temperature.is_finite() || temperature < 65.0 {
            Self::Normal
        } else if temperature <= 80.0 {
            Self::Warm
        } else {
            Self::Hot
        }
    }
}

/// Battery state labels shown in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BatteryState {
    Charging,
    Discharging,
    Full,
    Empty,
    Paused,
    Unknown,
}

impl BatteryState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Charging => "En charge",
            Self::Discharging => "Sur batterie",
            Self::Full => "Pleine",
            Self::Empty => "Vide",
            Self::Paused => "En pause",
            Self::Unknown => "Inconnue",
        }
    }

    fn from_starship(state: starship_battery::State) -> Self {
        match state {
            starship_battery::State::Charging => Self::Charging,
            starship_battery::State::Discharging => Self::Discharging,
            starship_battery::State::Full => Self::Full,
            starship_battery::State::Empty => Self::Empty,
            starship_battery::State::Paused => Self::Paused,
            starship_battery::State::Unknown => Self::Unknown,
        }
    }
}

/// Battery metrics displayed in the Overview tab.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatterySnapshot {
    pub charge_percent: f32,
    pub state: BatteryState,
    pub power_watts: f32,
    pub time_remaining: Option<Duration>,
}

/// A snapshot of the system metrics displayed by the dashboard.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SystemSnapshot {
    pub os_name: String,
    pub os_version: String,
    pub kernel_version: String,
    pub host_name: String,
    pub cpu_brand: String,
    pub cpu_arch: String,
    pub global_cpu_usage: f32,
    pub core_usages: Vec<f32>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub uptime: u64,
    pub processes: Vec<ProcessSnapshot>,
    pub networks: Vec<NetworkSnapshot>,
    pub network_download_history: VecDeque<u64>,
    pub network_upload_history: VecDeque<u64>,
    pub disks: Vec<DiskSnapshot>,
    pub thermal: Vec<ThermalSnapshot>,
    pub battery: Option<BatterySnapshot>,
}

impl SystemSnapshot {
    pub fn memory_ratio(&self) -> f64 {
        memory_ratio(self.memory_used, self.memory_total)
    }

    /// Highest finite temperature across all sensors, if any is available.
    pub fn max_temperature(&self) -> Option<f32> {
        self.thermal
            .iter()
            .filter_map(|sensor| sensor.temperature)
            .filter(|temperature| temperature.is_finite())
            .reduce(f32::max)
    }
}

/// Owns the `sysinfo` handle and produces fresh snapshots.
pub struct SystemMonitor {
    system: System,
    networks: Networks,
    disks: Disks,
    components: Components,
    battery_manager: Option<Manager>,
    batteries: Vec<starship_battery::Battery>,
    last_network_refresh: Instant,
    snapshot: SystemSnapshot,
}

impl SystemMonitor {
    pub fn new() -> Result<Self, sysinfo::Error> {
        let system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        )?;
        let networks = Networks::new_with_refreshed_list()?;
        let disks = Disks::new_with_refreshed_list()?;
        let components = Components::new_with_refreshed_list()?;

        // A missing battery (desktop) or a permission error must never be fatal.
        let battery_manager = Manager::new().ok();
        let batteries = battery_manager
            .as_ref()
            .and_then(|manager| manager.batteries().ok())
            .map(|batteries| batteries.filter_map(Result::ok).collect())
            .unwrap_or_default();

        let cpu_brand = system
            .cpus()
            .first()
            .map(|cpu| cpu.brand().trim().to_owned())
            .filter(|brand| !brand.is_empty())
            .unwrap_or_else(|| "Inconnu".to_owned());

        let snapshot = SystemSnapshot {
            os_name: System::name().unwrap_or_else(|_| "Inconnu".to_owned()),
            os_version: System::os_version().unwrap_or_default(),
            kernel_version: System::kernel_version().unwrap_or_else(|_| "Inconnu".to_owned()),
            host_name: System::host_name().unwrap_or_else(|_| "Inconnu".to_owned()),
            cpu_brand,
            cpu_arch: System::cpu_arch(),
            global_cpu_usage: 0.0,
            core_usages: vec![0.0; system.cpus().len()],
            memory_used: system.used_memory(),
            memory_total: system.total_memory(),
            uptime: System::uptime().unwrap_or(0),
            processes: Vec::new(),
            networks: Vec::new(),
            network_download_history: VecDeque::with_capacity(NETWORK_HISTORY_LEN),
            network_upload_history: VecDeque::with_capacity(NETWORK_HISTORY_LEN),
            disks: Vec::new(),
            thermal: Vec::new(),
            battery: None,
        };

        let mut monitor = Self {
            system,
            networks,
            disks,
            components,
            battery_manager,
            batteries,
            last_network_refresh: Instant::now(),
            snapshot,
        };

        // CPU usage is computed from a diff and needs a short warm-up period.
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        monitor.refresh();

        Ok(monitor)
    }

    pub fn snapshot(&self) -> &SystemSnapshot {
        &self.snapshot
    }

    pub fn refresh(&mut self) -> SystemSnapshot {
        let now = Instant::now();
        let network_elapsed = now.saturating_duration_since(self.last_network_refresh);
        self.last_network_refresh = now;

        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        self.networks.refresh(true);
        self.disks.refresh(true);
        self.components.refresh(true);

        if let Some(manager) = &self.battery_manager {
            for battery in &mut self.batteries {
                // Refresh errors only mean stale values for this sample.
                let _ = manager.refresh(battery);
            }
        }

        self.snapshot.global_cpu_usage = self.system.global_cpu_usage();
        self.snapshot.core_usages = self.system.cpus().iter().map(|cpu| cpu.usage()).collect();
        self.snapshot.memory_used = self.system.used_memory();
        self.snapshot.memory_total = self.system.total_memory();
        self.snapshot.uptime = System::uptime().unwrap_or(self.snapshot.uptime);
        self.snapshot.processes = self
            .system
            .processes()
            .values()
            .map(process_snapshot)
            .collect();

        let (networks, download_rate, upload_rate) = self.collect_networks(network_elapsed);
        self.snapshot.networks = networks;
        push_network_history(&mut self.snapshot.network_download_history, download_rate);
        push_network_history(&mut self.snapshot.network_upload_history, upload_rate);

        self.snapshot.disks = self.collect_disks();
        self.snapshot.thermal = self.collect_thermal();
        self.snapshot.battery = self.collect_battery();

        self.snapshot.clone()
    }

    /// Sends SIGTERM so the process can shut down cleanly.
    pub fn terminate_process(&self, pid: u32) -> Result<(), String> {
        let process = self
            .system
            .process(Pid::from_u32(pid))
            .ok_or_else(|| "processus introuvable".to_owned())?;

        match process.kill_with(Signal::Term) {
            Some(true) => Ok(()),
            Some(false) => Err("le signal SIGTERM a été refusé".to_owned()),
            None => Err("SIGTERM n'est pas supporté".to_owned()),
        }
    }

    fn collect_networks(&self, elapsed: Duration) -> (Vec<NetworkSnapshot>, u64, u64) {
        let mut interfaces: Vec<NetworkSnapshot> = self
            .networks
            .iter()
            .map(|(name, data)| NetworkSnapshot {
                name: name.to_string_lossy().into_owned(),
                download_rate: bytes_per_second(data.received(), elapsed),
                upload_rate: bytes_per_second(data.transmitted(), elapsed),
                total_received: data.total_received(),
                total_transmitted: data.total_transmitted(),
            })
            .collect();

        let has_non_loopback = interfaces.iter().any(|interface| interface.name != "lo");
        if has_non_loopback {
            interfaces.retain(|interface| interface.name != "lo");
        }
        interfaces.sort_by(|left, right| left.name.cmp(&right.name));

        let download_rate = interfaces.iter().fold(0_u64, |sum, interface| {
            sum.saturating_add(interface.download_rate)
        });
        let upload_rate = interfaces.iter().fold(0_u64, |sum, interface| {
            sum.saturating_add(interface.upload_rate)
        });

        (interfaces, download_rate, upload_rate)
    }

    fn collect_disks(&self) -> Vec<DiskSnapshot> {
        let mut disks: Vec<DiskSnapshot> = self
            .disks
            .iter()
            .filter(|disk| {
                let file_system = disk.file_system().to_string_lossy();
                !is_virtual_filesystem(&file_system)
            })
            .map(|disk| {
                let total_space = disk.total_space();
                let available_space = disk.available_space();

                DiskSnapshot {
                    mount_point: disk.mount_point().display().to_string(),
                    file_system: disk.file_system().to_string_lossy().into_owned(),
                    used_space: total_space.saturating_sub(available_space),
                    available_space,
                    total_space,
                }
            })
            .collect();

        disks.sort_by(|left, right| left.mount_point.cmp(&right.mount_point));

        disks
    }

    fn collect_thermal(&self) -> Vec<ThermalSnapshot> {
        let mut sensors: Vec<ThermalSnapshot> = self
            .components
            .iter()
            .map(|component| {
                let label = component.label().trim();
                ThermalSnapshot {
                    label: if label.is_empty() {
                        "Sonde inconnue".to_owned()
                    } else {
                        label.to_owned()
                    },
                    temperature: finite(component.temperature()),
                    critical: finite(component.critical()),
                }
            })
            .collect();

        sensors.sort_by(|left, right| match (left.temperature, right.temperature) {
            (Some(left_value), Some(right_value)) => right_value.total_cmp(&left_value),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => left.label.cmp(&right.label),
        });

        sensors
    }

    fn collect_battery(&self) -> Option<BatterySnapshot> {
        let battery = self.batteries.first()?;

        let raw_charge = battery.state_of_charge().get::<ratio::percent>();
        let charge_percent = if raw_charge.is_finite() {
            raw_charge.clamp(0.0, 100.0)
        } else {
            0.0
        };

        let raw_power = battery.energy_rate().get::<power::watt>();
        let power_watts = if raw_power.is_finite() {
            raw_power.abs()
        } else {
            0.0
        };

        let state = BatteryState::from_starship(battery.state());
        let time_remaining = match state {
            BatteryState::Discharging => battery.time_to_empty(),
            BatteryState::Charging => battery.time_to_full(),
            _ => None,
        }
        .and_then(duration_from_time);

        Some(BatterySnapshot {
            charge_percent,
            state,
            power_watts,
            time_remaining,
        })
    }
}

fn finite(value: Option<f32>) -> Option<f32> {
    value.filter(|value| value.is_finite())
}

fn duration_from_time(value: starship_battery::units::Time) -> Option<Duration> {
    let seconds = value.get::<time::second>();
    if seconds.is_finite() && seconds > 0.0 {
        Some(Duration::from_secs_f32(seconds))
    } else {
        None
    }
}

fn process_snapshot(process: &sysinfo::Process) -> ProcessSnapshot {
    let pid = process.pid().as_u32();
    let raw_name = process.name().to_string_lossy().into_owned();
    let name = if raw_name.is_empty() {
        format!("pid-{pid}")
    } else {
        raw_name
    };

    ProcessSnapshot {
        pid,
        name,
        cpu_usage: process.cpu_usage(),
        memory: process.memory(),
        status: process_status_label(process.status()),
    }
}

fn process_status_label(status: ProcessStatus) -> &'static str {
    match status {
        ProcessStatus::Idle => "Inactif",
        ProcessStatus::Run => "En cours",
        ProcessStatus::Sleep => "Sommeil",
        ProcessStatus::Stop => "Arrêté",
        ProcessStatus::Zombie => "Zombie",
        ProcessStatus::Tracing => "Traçage",
        ProcessStatus::Dead => "Mort",
        ProcessStatus::Wakekill => "Wakekill",
        ProcessStatus::Waking => "Réveil",
        ProcessStatus::Parked => "Parqué",
        ProcessStatus::LockBlocked => "Bloqué",
        ProcessStatus::UninterruptibleDiskSleep => "I/O",
        ProcessStatus::Suspended => "Suspendu",
        ProcessStatus::Unknown(_) => "Inconnu",
    }
}

fn is_virtual_filesystem(file_system: &str) -> bool {
    VIRTUAL_FILESYSTEMS
        .iter()
        .any(|virtual_fs| file_system.eq_ignore_ascii_case(virtual_fs))
}

fn push_network_history(history: &mut VecDeque<u64>, value: u64) {
    if history.len() >= NETWORK_HISTORY_LEN {
        history.pop_front();
    }
    history.push_back(value);
}

/// Instantaneous rate in bytes per second, rounded to the nearest byte.
pub fn bytes_per_second(bytes: u64, elapsed: Duration) -> u64 {
    let seconds = elapsed.as_secs_f64();
    if seconds <= 0.0 {
        0
    } else {
        (bytes as f64 / seconds).round() as u64
    }
}

/// Ratio in `0.0..=1.0`, safe when the total is unknown (zero).
pub fn memory_ratio(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64).clamp(0.0, 1.0)
    }
}

/// Converts a CPU percentage to a gauge ratio in `0.0..=1.0`.
pub fn cpu_ratio(percent: f32) -> f64 {
    (f64::from(percent) / 100.0).clamp(0.0, 1.0)
}

/// Formats a size with readable binary units: `o`, `Ko`, `Mo`, `Go`.
pub fn format_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;

    let value = bytes as f64;
    if value >= GIB {
        format!("{:.1} Go", value / GIB)
    } else if value >= MIB {
        format!("{:.1} Mo", value / MIB)
    } else if value >= KIB {
        format!("{:.1} Ko", value / KIB)
    } else {
        format!("{bytes} o")
    }
}

/// Formats a byte rate with readable binary units: `o/s`, `Ko/s`, `Mo/s`, `Go/s`.
pub fn format_rate(bytes_per_second: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;

    let value = bytes_per_second as f64;
    if value >= GIB {
        format!("{:.1} Go/s", value / GIB)
    } else if value >= MIB {
        format!("{:.1} Mo/s", value / MIB)
    } else if value >= KIB {
        format!("{:.1} Ko/s", value / KIB)
    } else {
        format!("{bytes_per_second} o/s")
    }
}

pub fn format_megabytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    let mib = bytes as f64 / MIB;
    format!("{mib:.1}")
}

/// Formats a temperature, falling back to `N/D` for missing or non-finite values.
pub fn format_temperature(temperature: Option<f32>) -> String {
    match temperature {
        Some(value) if value.is_finite() => format!("{value:.1} °C"),
        _ => "N/D".to_owned(),
    }
}

/// Formats the estimated battery time left (or time to full).
pub fn format_remaining_time(remaining: Option<Duration>) -> String {
    let Some(duration) = remaining else {
        return "—".to_owned();
    };
    if duration.is_zero() {
        return "—".to_owned();
    }

    let total_minutes = duration.as_secs().div_ceil(60);
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;

    if hours > 0 {
        format!("{hours} h {minutes:02} min")
    } else {
        format!("{minutes} min")
    }
}

pub fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;

    if days > 0 {
        format!("{days} j {hours:02} h {minutes:02} min")
    } else {
        format!("{hours:02} h {minutes:02} min")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_ratio_handles_zero_and_clamps() {
        assert!((memory_ratio(0, 0) - 0.0).abs() < f64::EPSILON);
        assert!((memory_ratio(50, 100) - 0.5).abs() < f64::EPSILON);
        assert!((memory_ratio(200, 100) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn cpu_ratio_clamps_percentages() {
        assert!((cpu_ratio(0.0) - 0.0).abs() < f64::EPSILON);
        assert!((cpu_ratio(42.0) - 0.42).abs() < 0.000_001);
        assert!((cpu_ratio(150.0) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn formats_uptime_with_optional_days() {
        assert_eq!(format_uptime(0), "00 h 00 min");
        assert_eq!(format_uptime(90_061), "1 j 01 h 01 min");
    }

    #[test]
    fn formats_sizes_with_readable_units() {
        assert_eq!(format_size(0), "0 o");
        assert_eq!(format_size(1023), "1023 o");
        assert_eq!(format_size(1024), "1.0 Ko");
        assert_eq!(format_size(1024 * 1024), "1.0 Mo");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 Go");
    }

    #[test]
    fn formats_rates_with_readable_units() {
        assert_eq!(format_rate(0), "0 o/s");
        assert_eq!(format_rate(1024), "1.0 Ko/s");
        assert_eq!(format_rate(2 * 1024 * 1024), "2.0 Mo/s");
    }

    #[test]
    fn computes_network_rates_from_elapsed_time() {
        assert_eq!(bytes_per_second(2048, Duration::from_secs(2)), 1024);
        assert_eq!(bytes_per_second(500, Duration::from_millis(500)), 1000);
        assert_eq!(bytes_per_second(1000, Duration::ZERO), 0);
    }

    #[test]
    fn filters_virtual_filesystems() {
        assert!(is_virtual_filesystem("tmpfs"));
        assert!(is_virtual_filesystem("DEVtmpfs"));
        assert!(is_virtual_filesystem("squashfs"));
        assert!(is_virtual_filesystem("overlay"));
        assert!(!is_virtual_filesystem("ext4"));
        assert!(!is_virtual_filesystem("btrfs"));
    }

    #[test]
    fn formats_memory_in_mebibytes() {
        assert_eq!(format_megabytes(2 * 1024 * 1024), "2.0");
    }

    #[test]
    fn disk_usage_ratio_is_clamped_and_safe() {
        let disk = DiskSnapshot {
            mount_point: "/".to_owned(),
            file_system: "ext4".to_owned(),
            used_space: 75,
            available_space: 25,
            total_space: 100,
        };
        assert!((disk.usage_ratio() - 0.75).abs() < f64::EPSILON);

        let empty = DiskSnapshot::default();
        assert!((empty.usage_ratio() - 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn maps_process_statuses_to_french_labels() {
        assert_eq!(process_status_label(ProcessStatus::Run), "En cours");
        assert_eq!(process_status_label(ProcessStatus::Sleep), "Sommeil");
        assert_eq!(process_status_label(ProcessStatus::Zombie), "Zombie");
        assert_eq!(process_status_label(ProcessStatus::Unknown(42)), "Inconnu");
    }

    #[test]
    fn formats_temperatures_and_handles_missing_values() {
        assert_eq!(format_temperature(Some(45.04)), "45.0 °C");
        assert_eq!(format_temperature(Some(80.0)), "80.0 °C");
        assert_eq!(format_temperature(None), "N/D");
        assert_eq!(format_temperature(Some(f32::NAN)), "N/D");
        assert_eq!(format_temperature(Some(f32::INFINITY)), "N/D");
    }

    #[test]
    fn classifies_temperature_thresholds() {
        assert_eq!(ThermalLevel::from_temperature(64.9), ThermalLevel::Normal);
        assert_eq!(ThermalLevel::from_temperature(65.0), ThermalLevel::Warm);
        assert_eq!(ThermalLevel::from_temperature(80.0), ThermalLevel::Warm);
        assert_eq!(ThermalLevel::from_temperature(80.1), ThermalLevel::Hot);
        assert_eq!(
            ThermalLevel::from_temperature(f32::NAN),
            ThermalLevel::Normal
        );
    }

    #[test]
    fn formats_battery_remaining_time() {
        assert_eq!(format_remaining_time(None), "—");
        assert_eq!(format_remaining_time(Some(Duration::ZERO)), "—");
        assert_eq!(
            format_remaining_time(Some(Duration::from_secs(90))),
            "2 min"
        );
        assert_eq!(
            format_remaining_time(Some(Duration::from_secs(8_100))),
            "2 h 15 min"
        );
    }

    #[test]
    fn max_temperature_ignores_missing_and_non_finite_sensors() {
        let snapshot = SystemSnapshot {
            thermal: vec![
                ThermalSnapshot {
                    label: "coretemp".to_owned(),
                    temperature: Some(72.0),
                    critical: Some(100.0),
                },
                ThermalSnapshot {
                    label: "nvme".to_owned(),
                    temperature: None,
                    critical: None,
                },
                ThermalSnapshot {
                    label: "acpitz".to_owned(),
                    temperature: Some(f32::NAN),
                    critical: Some(90.0),
                },
            ],
            ..SystemSnapshot::default()
        };

        assert_eq!(snapshot.max_temperature(), Some(72.0));

        let empty = SystemSnapshot::default();
        assert_eq!(empty.max_temperature(), None);
    }

    #[test]
    fn maps_battery_states_to_french_labels() {
        assert_eq!(BatteryState::Charging.label(), "En charge");
        assert_eq!(BatteryState::Discharging.label(), "Sur batterie");
        assert_eq!(BatteryState::Full.label(), "Pleine");
        assert_eq!(BatteryState::Unknown.label(), "Inconnue");
    }
}
