use std::collections::VecDeque;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{
        Axis, Block, Cell, Chart, Clear, Dataset, Gauge, GraphType, List, ListItem, ListState,
        Padding, Paragraph, Row, Table, TableState, Wrap,
    },
};

use crate::app::{
    App, ContainerActionKind, ContainersFocus, HISTORY_LEN, LogEntry, LogLevel, PortsFocus,
    ProcessFocus, ProcessSort, Section, ServicesFocus,
};
use crate::config::{MAX_REFRESH_MS, MIN_REFRESH_MS};
use crate::ports::{AddressScope, SocketInfo};
use crate::services::ServiceUnit;
use crate::system::{
    NETWORK_HISTORY_LEN, SystemSnapshot, ThermalLevel, cpu_ratio, format_megabytes, format_rate,
    format_remaining_time, format_size, format_temperature, format_uptime,
};
use crate::theme::Theme;

pub fn render(frame: &mut Frame, app: &App) {
    let theme = app.theme();
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    render_header(frame, header, app, theme);
    render_body(frame, body, app, theme);
    render_footer(frame, footer, app, theme);
    render_kill_popup(frame, app, theme);
    render_container_popup(frame, app, theme);
    render_help_popup(frame, app, theme);
    render_pairing_popup(frame, app, theme);
}

fn render_header(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let block = Block::bordered()
        .border_style(Style::new().fg(theme.border_active))
        .title(
            Line::from(" Tableau de bord CLI ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        );
    let inner = block.inner(area);

    frame.render_widget(block, area);

    let [left, center, right] = Layout::horizontal([
        Constraint::Percentage(40),
        Constraint::Percentage(35),
        Constraint::Percentage(25),
    ])
    .areas(inner);

    let host_name = &app.system().host_name;
    frame.render_widget(
        Paragraph::new(format!("Hôte : {host_name}")).style(Style::new().fg(theme.dim)),
        left,
    );

    let active_alerts = app.active_alerts();
    if !active_alerts.is_empty() {
        let count = active_alerts.len();
        let first = &active_alerts[0].message;
        let text = if count > 1 {
            format!("[! {count} ALERTES : {first} +{}]", count - 1)
        } else {
            format!("[! 1 ALERTE : {first}]")
        };
        frame.render_widget(
            Paragraph::new(text)
                .centered()
                .style(Style::new().fg(theme.critical).add_modifier(Modifier::BOLD)),
            center,
        );
    } else {
        frame.render_widget(Paragraph::new(""), center);
    }

    let refresh_ms = app.refresh_ms();
    // `[ZEN]` first: right-aligned text truncates its tail on narrow screens.
    let refresh_text = if app.zen_mode() {
        format!("[ZEN] Rafraîchissement : {refresh_ms} ms")
    } else {
        format!("Rafraîchissement : {refresh_ms} ms")
    };
    frame.render_widget(
        Paragraph::new(refresh_text)
            .right_aligned()
            .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        right,
    );
}

fn render_body(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if app.zen_mode() {
        app.record_sidebar_area(None);
        render_main(frame, area, app, theme);
        return;
    }

    let [sidebar, main] =
        Layout::horizontal([Constraint::Percentage(25), Constraint::Percentage(75)]).areas(area);

    app.record_sidebar_area(Some(sidebar));
    render_sidebar(frame, sidebar, app, theme);
    render_main(frame, main, app, theme);
}

fn render_sidebar(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let items = Section::ALL
        .iter()
        .map(|section| ListItem::new(section.title()));

    let list = List::new(items)
        .block(
            Block::bordered()
                .title(
                    Line::from(" Navigation ")
                        .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
                )
                .border_style(Style::new().fg(theme.border_inactive)),
        )
        .style(Style::new().fg(theme.text))
        .highlight_symbol("▶ ")
        .highlight_style(
            Style::new()
                .fg(theme.selection_text)
                .bg(theme.selection)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = ListState::default();
    state.select(Some(app.selected()));

    frame.render_stateful_widget(list, area, &mut state);
}

fn render_main(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let title = app.section().title();
    let block = Block::bordered()
        .title(
            Line::from(format!(" {title} "))
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.border_active))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);

    frame.render_widget(block, area);

    match app.section() {
        Section::Overview => render_overview(frame, inner, app, theme),
        Section::Performance => render_performance(frame, inner, app, theme),
        Section::Logs => render_logs(frame, inner, app, theme),
        Section::Processes => render_processes(frame, inner, app, theme),
        Section::Services => render_services(frame, inner, app, theme),
        Section::Ports => render_ports(frame, inner, app, theme),
        Section::Containers => render_containers(frame, inner, app, theme),
        Section::Network => render_network_disks(frame, inner, app, theme),
        Section::Settings => render_settings(frame, inner, app, theme),
    }
}

fn render_overview(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let system = app.system();
    let os = format!("{} {}", system.os_name, system.os_version);
    let cores = system.core_usages.len().to_string();
    let uptime = format_uptime(system.uptime);
    let refresh_count = app.refresh_count().to_string();

    let lines = vec![
        info_line(theme, "OS", &os, theme.accent),
        info_line(theme, "Noyau", &system.kernel_version, theme.accent),
        info_line(theme, "Hôte", &system.host_name, theme.accent),
        info_line(theme, "Processeur", &system.cpu_brand, theme.accent),
        info_line(theme, "Architecture", &system.cpu_arch, theme.dim),
        info_line(theme, "Cœurs logiques", &cores, theme.dim),
        info_line(theme, "Uptime", &uptime, theme.ok),
        info_line(theme, "Rafraîchissements", &refresh_count, theme.dim),
    ];

    let [info_area, summary_area, hardware_area] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(3),
        Constraint::Length(4),
    ])
    .areas(area);

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), info_area);

    render_hardware(frame, hardware_area, app, theme);

    let [cpu_area, ram_area] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .areas(summary_area);

    let cpu_usage = system.global_cpu_usage;
    let cpu_value = cpu_ratio(cpu_usage);
    render_gauge(
        frame,
        cpu_area,
        theme,
        "CPU global",
        cpu_value,
        format!("{cpu_usage:.0}%"),
        gauge_color(theme, cpu_value),
    );

    let ram_value = system.memory_ratio();
    let used = format_size(system.memory_used);
    let total = format_size(system.memory_total);
    render_gauge(
        frame,
        ram_area,
        theme,
        "RAM",
        ram_value,
        format!("{used} / {total}"),
        gauge_color(theme, ram_value),
    );
}

fn render_hardware(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let system = app.system();
    let block = Block::bordered()
        .title(
            Line::from(" Matériel & Énergie ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.border_inactive));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let [temperature_area, battery_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);

    let max_temperature = system.max_temperature();
    let temperature_text = format!("Température max : {}", format_temperature(max_temperature));
    let temperature_style = match max_temperature {
        Some(value) => Style::new()
            .fg(temperature_color(
                theme,
                ThermalLevel::from_temperature(value),
            ))
            .add_modifier(Modifier::BOLD),
        None => Style::new().fg(theme.dim),
    };
    frame.render_widget(
        Paragraph::new(temperature_text).style(temperature_style),
        temperature_area,
    );

    if battery_area.height == 0 {
        return;
    }

    match system.battery.as_ref() {
        Some(battery) => {
            let ratio = (f64::from(battery.charge_percent) / 100.0).clamp(0.0, 1.0);
            let remaining = match battery.time_remaining {
                Some(_) => format!(" · {}", format_remaining_time(battery.time_remaining)),
                None => String::new(),
            };
            let label = format!(
                "{:.0}% — {} — {:.1} W{remaining}",
                battery.charge_percent,
                battery.state.label(),
                battery.power_watts
            );

            let color = battery_color(theme, ratio);
            let gauge = Gauge::default()
                .gauge_style(Style::new().fg(color))
                .ratio(ratio)
                .label(label);
            frame.render_widget(gauge, battery_area);
            contrast_gauge_label(frame, battery_area, theme, color);
        }
        None => frame.render_widget(
            Paragraph::new("Alimentation secteur / Aucune batterie détectée")
                .style(Style::new().fg(theme.dim)),
            battery_area,
        ),
    }
}

fn render_performance(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let system = app.system();
    let [ram_area, history_area, sensors_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(10),
        Constraint::Min(0),
    ])
    .areas(area);

    let ram_value = system.memory_ratio();
    let used = format_size(system.memory_used);
    let total = format_size(system.memory_total);
    let percentage = ram_value * 100.0;
    render_gauge(
        frame,
        ram_area,
        theme,
        "Mémoire RAM",
        ram_value,
        format!("{used} / {total} ({percentage:.0}%)"),
        gauge_color(theme, ram_value),
    );

    render_history(frame, history_area, app, theme);

    let [cores_area, thermal_area] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
            .areas(sensors_area);
    render_cpu_cores(frame, cores_area, system, theme);
    render_thermal(frame, thermal_area, system, theme);
}

fn render_thermal(frame: &mut Frame, area: Rect, system: &SystemSnapshot, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let block = Block::bordered()
        .title(
            Line::from(format!(" Capteurs thermiques — {} ", system.thermal.len()))
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.border_inactive));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if system.thermal.is_empty() {
        frame.render_widget(
            Paragraph::new("Aucune sonde thermique exposée").style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    let header = Row::new(vec![
        Cell::from("Sonde"),
        Cell::from("Temp."),
        Cell::from("Critique"),
    ])
    .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD));

    let rows = system.thermal.iter().map(|sensor| {
        let style = match sensor.temperature {
            Some(value) => Style::new().fg(temperature_color(
                theme,
                ThermalLevel::from_temperature(value),
            )),
            None => Style::new().fg(theme.dim),
        };

        Row::new(vec![
            Cell::from(sensor.label.clone()),
            Cell::from(format_temperature(sensor.temperature)).style(style),
            Cell::from(format_temperature(sensor.critical)).style(Style::new().fg(theme.dim)),
        ])
    });

    let widths = [
        Constraint::Min(8),
        Constraint::Length(9),
        Constraint::Length(9),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .style(Style::new().fg(theme.text));
    frame.render_widget(table, inner);
}

/// X coordinate of the newest sample: histories hold 60 samples, so the
/// present sits at the right edge of the chart.
const CHART_LAST_X: f64 = HISTORY_LEN as f64 - 1.0;

/// Maps history samples to chart coordinates, oldest on the left. Short
/// histories (warm-up) are right-aligned so the present stays at 59.0.
fn history_series(history: &VecDeque<f32>) -> Vec<(f64, f64)> {
    let offset = HISTORY_LEN.saturating_sub(history.len());
    history
        .iter()
        .enumerate()
        .map(|(index, value)| ((index + offset) as f64, f64::from(*value)))
        .collect()
}

/// Same as [`history_series`], skipping missing samples without shifting the
/// X coordinates of the remaining ones.
fn optional_history_series(history: &VecDeque<Option<f32>>) -> Vec<(f64, f64)> {
    let offset = HISTORY_LEN.saturating_sub(history.len());
    history
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            value.map(|sample| ((index + offset) as f64, f64::from(sample)))
        })
        .collect()
}

fn rate_series(history: &VecDeque<u64>) -> Vec<(f64, f64)> {
    let offset = NETWORK_HISTORY_LEN.saturating_sub(history.len());
    history
        .iter()
        .enumerate()
        .map(|(index, value)| ((index + offset) as f64, *value as f64))
        .collect()
}

/// Upper Y bound for the RX/TX chart: the observed peak, at least 1 Kio/s so
/// the chart keeps a sane scale when the link is idle.
fn network_y_max(download: &VecDeque<u64>, upload: &VecDeque<u64>) -> f64 {
    let peak = download
        .iter()
        .chain(upload.iter())
        .copied()
        .max()
        .unwrap_or(0) as f64;
    peak.max(1024.0)
}

fn render_history(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height < 4 || area.width < 16 {
        return;
    }

    let system = app.system();
    let cpu_points = history_series(app.cpu_history());
    let ram_points = history_series(app.ram_history());
    let temp_points = optional_history_series(app.temp_history());

    let cpu = system.global_cpu_usage;
    let ram = (system.memory_ratio() * 100.0) as f32;
    let temp_label = match system.max_temperature() {
        Some(temp) if temp.is_finite() => format!("Temp {temp:.0}°C"),
        _ => "Temp N/D".to_owned(),
    };

    let mut datasets = vec![
        Dataset::default()
            .name("CPU")
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(theme.accent))
            .data(&cpu_points),
        Dataset::default()
            .name("RAM")
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(theme.ok))
            .data(&ram_points),
    ];
    if !temp_points.is_empty() {
        datasets.push(
            Dataset::default()
                .name("Temp")
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(theme.critical))
                .data(&temp_points),
        );
    }

    let legend = format!("CPU {cpu:.1}% | RAM {ram:.1}% | {temp_label}");
    let chart = Chart::new(datasets)
        .block(
            Block::bordered()
                .title(
                    Line::from(" Historique — 60 mesures ")
                        .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
                )
                .title_bottom(Line::from(legend).style(Style::new().fg(theme.dim)))
                .border_style(Style::new().fg(theme.border_inactive)),
        )
        .x_axis(
            Axis::default()
                .bounds([0.0, CHART_LAST_X])
                .labels(["-60s", "Maintenant"]),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, 100.0])
                .labels(["0%", "50%", "100%"]),
        )
        .legend_position(None);
    frame.render_widget(chart, area);
}

fn render_cpu_cores(frame: &mut Frame, area: Rect, system: &SystemSnapshot, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    if system.core_usages.is_empty() {
        frame.render_widget(
            Paragraph::new("Aucun cœur CPU détecté").style(Style::new().fg(theme.dim)),
            area,
        );
        return;
    }

    const GAUGE_HEIGHT: u16 = 3;
    let gauge_height = GAUGE_HEIGHT.min(area.height);
    let rows = (area.height / gauge_height).max(1) as usize;
    let columns = system.core_usages.len().div_ceil(rows);
    let column_width = area.width / columns as u16;

    for (index, usage) in system.core_usages.iter().enumerate() {
        let row = index % rows;
        let column = index / rows;
        let offset_x = column as u16 * column_width;
        let width = if column + 1 == columns {
            area.width.saturating_sub(offset_x)
        } else {
            column_width
        };
        let rect = Rect::new(
            area.x + offset_x,
            area.y + row as u16 * gauge_height,
            width,
            gauge_height,
        );

        let value = cpu_ratio(*usage);
        let percentage = value * 100.0;
        render_gauge(
            frame,
            rect,
            theme,
            &format!("Cœur {index}"),
            value,
            format!("{percentage:.0}%"),
            gauge_color(theme, value),
        );
    }
}

fn render_containers(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let [table_area, preview_area] =
        Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(area);

    render_container_table(frame, table_area, app, theme);
    render_container_preview(frame, preview_area, app, theme);
}

fn render_container_table(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let [status_area, table_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);

    let summary = app.containers_summary();
    let filter = app.containers_filter();
    let runtime_label = app
        .containers_runtime()
        .map(|runtime| runtime.label())
        .unwrap_or("Aucun runtime");
    let status_text = if app.containers_search_active() {
        format!("/ Recherche : {filter}_")
    } else if let Some(error) = app.containers_error() {
        format!("moteur indisponible — {error}")
    } else if !app.containers_loaded() {
        "Chargement des conteneurs…".to_owned()
    } else {
        let mode = if app.containers_only_running() {
            "en cours uniquement"
        } else {
            "tous les conteneurs"
        };
        let filter_label = if filter.is_empty() {
            String::new()
        } else {
            format!(" — filtre « {filter} »")
        };
        format!(
            "{runtime_label} — {} conteneur(s), {} actif(s) — {mode}{filter_label}",
            summary.total, summary.running
        )
    };

    let status_style = if app.containers_search_active() {
        Style::new().fg(theme.warning).add_modifier(Modifier::BOLD)
    } else if app.containers_error().is_some() {
        Style::new().fg(theme.critical)
    } else if !app.containers_loaded() {
        Style::new().fg(theme.dim)
    } else if summary.running == 0 && summary.total > 0 {
        Style::new().fg(theme.warning)
    } else {
        Style::new().fg(theme.ok).add_modifier(Modifier::BOLD)
    };
    frame.render_widget(Paragraph::new(status_text).style(status_style), status_area);

    let containers = app.visible_containers();
    let focused = app.containers_focus() == ContainersFocus::Table;
    let block = Block::bordered()
        .title(
            Line::from(" Conteneurs ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(if focused {
            theme.border_active
        } else {
            theme.border_inactive
        }));
    let inner = block.inner(table_area);
    frame.render_widget(block, table_area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if containers.is_empty() {
        let message = if !app.containers_loaded() {
            "Chargement des conteneurs…"
        } else if app.containers_error().is_some() {
            "Liste des conteneurs indisponible"
        } else if app.containers_only_running() && filter.is_empty() {
            "Aucun conteneur en cours d'exécution"
        } else {
            "Aucun conteneur ne correspond aux filtres"
        };
        frame.render_widget(
            Paragraph::new(message).style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    let header = Row::new(vec![
        Cell::from("ID"),
        Cell::from("Nom"),
        Cell::from("Image"),
        Cell::from("État"),
        Cell::from("Statut"),
        Cell::from("Ports"),
    ])
    .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD));

    let rows = containers.iter().map(|container| {
        let ports = if container.ports.trim().is_empty() {
            "—".to_owned()
        } else {
            container.ports.clone()
        };
        // The whole row stays in the theme text color so every container
        // remains readable; names are bolded as the primary identifier.
        let name = Span::styled(
            container.name.clone(),
            Style::new().fg(theme.text).add_modifier(Modifier::BOLD),
        );

        Row::new(vec![
            Cell::from(container.id.clone()),
            Cell::from(name),
            Cell::from(container.image.clone()),
            Cell::from(container.state.clone()),
            Cell::from(container.status.clone()),
            Cell::from(ports),
        ])
        .style(Style::new().fg(theme.text))
    });

    let widths = [
        Constraint::Length(13),
        Constraint::Min(10),
        Constraint::Min(12),
        Constraint::Length(10),
        Constraint::Min(14),
        Constraint::Min(10),
    ];

    let highlight_style = if focused {
        Style::new()
            .fg(theme.selection_text)
            .bg(theme.selection)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text)
    };

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .style(Style::new().fg(theme.text))
        .row_highlight_style(highlight_style)
        .highlight_symbol(if focused { "▶ " } else { "  " });

    let mut state = TableState::default();
    state.select(Some(
        app.containers_selection()
            .min(containers.len().saturating_sub(1)),
    ));
    frame.render_stateful_widget(table, inner, &mut state);
}

fn render_container_preview(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let title = match app.containers_logs_id() {
        Some(id) => format!(" Logs conteneur — {id} "),
        None => " Logs conteneur ".to_owned(),
    };
    let block = Block::bordered()
        .title(Line::from(title).style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)))
        .border_style(Style::new().fg(theme.border_inactive));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if app.visible_containers().is_empty() {
        frame.render_widget(
            Paragraph::new("Aucun conteneur sélectionné").style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    if let Some(error) = app.containers_logs_error() {
        frame.render_widget(
            Paragraph::new(format!("logs indisponibles : {error}"))
                .style(Style::new().fg(theme.critical)),
            inner,
        );
        return;
    }

    let logs = app.containers_logs();
    if logs.is_empty() {
        frame.render_widget(
            Paragraph::new("Aucune sortie récente").style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    let height = inner.height as usize;
    let start = logs.len().saturating_sub(height);
    let lines: Vec<Line> = logs[start..]
        .iter()
        .map(|line| Line::from(Span::styled(line.clone(), Style::new().fg(theme.text))))
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_network_disks(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let [network_area, disks_area] =
        Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area);

    render_networks(frame, network_area, app, theme);
    render_disks(frame, disks_area, app, theme);
}

fn render_networks(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let system = app.system();
    let [history_area, table_area] =
        Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(area);

    render_throughput_chart(frame, history_area, app, theme);

    if table_area.height == 0 {
        return;
    }

    if system.networks.is_empty() {
        frame.render_widget(
            Paragraph::new("Aucune interface réseau active détectée")
                .style(Style::new().fg(theme.dim)),
            table_area,
        );
        return;
    }

    let header = Row::new(vec![
        Cell::from("Interface"),
        Cell::from("↓ Débit"),
        Cell::from("↑ Débit"),
        Cell::from("Reçu"),
        Cell::from("Envoyé"),
    ])
    .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD));

    let rows = system.networks.iter().map(|interface| {
        Row::new(vec![
            Cell::from(interface.name.clone()),
            Cell::from(format_rate(interface.download_rate)),
            Cell::from(format_rate(interface.upload_rate)),
            Cell::from(format_size(interface.total_received)),
            Cell::from(format_size(interface.total_transmitted)),
        ])
    });

    let widths = [
        Constraint::Min(8),
        Constraint::Length(11),
        Constraint::Length(11),
        Constraint::Length(10),
        Constraint::Length(10),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .style(Style::new().fg(theme.text));
    frame.render_widget(table, table_area);
}

fn render_throughput_chart(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height < 4 || area.width < 16 {
        return;
    }

    let system = app.system();
    let download_points = rate_series(&system.network_download_history);
    let upload_points = rate_series(&system.network_upload_history);
    let y_max = network_y_max(
        &system.network_download_history,
        &system.network_upload_history,
    );

    let current_download = system.network_download_history.back().copied().unwrap_or(0);
    let current_upload = system.network_upload_history.back().copied().unwrap_or(0);

    let datasets = vec![
        Dataset::default()
            .name("RX")
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(theme.accent))
            .data(&download_points),
        Dataset::default()
            .name("TX")
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(theme.ok))
            .data(&upload_points),
    ];

    let legend = format!(
        "↓ {} | ↑ {}",
        format_rate(current_download),
        format_rate(current_upload)
    );
    let chart = Chart::new(datasets)
        .block(
            Block::bordered()
                .title(
                    Line::from(" Débits réseau — 60 mesures ")
                        .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
                )
                .title_bottom(Line::from(legend).style(Style::new().fg(theme.dim)))
                .border_style(Style::new().fg(theme.border_inactive)),
        )
        .x_axis(
            Axis::default()
                .bounds([0.0, CHART_LAST_X])
                .labels(["-60s", "Maintenant"]),
        )
        .y_axis(Axis::default().bounds([0.0, y_max]).labels([
            format_rate(0),
            format_rate((y_max / 2.0).round() as u64),
            format_rate(y_max.round() as u64),
        ]))
        .legend_position(None);
    frame.render_widget(chart, area);
}

fn render_disks(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let disks = &app.system().disks;
    let block = Block::bordered()
        .title(
            Line::from(format!(" Disques — {} partition(s) ", disks.len()))
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.border_inactive));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if disks.is_empty() {
        frame.render_widget(
            Paragraph::new("Aucune partition montée détectée").style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    const GAUGE_HEIGHT: u16 = 3;
    let visible = inner.height / GAUGE_HEIGHT;
    if visible == 0 {
        return;
    }

    for (index, disk) in disks.iter().take(visible as usize).enumerate() {
        let rect = Rect::new(
            inner.x,
            inner.y + index as u16 * GAUGE_HEIGHT,
            inner.width,
            GAUGE_HEIGHT,
        );

        let ratio = disk.usage_ratio();
        let used = format_size(disk.used_space);
        let total = format_size(disk.total_space);
        let free = format_size(disk.available_space);
        let title = format!("{} — {}", disk.mount_point, disk.file_system);
        render_gauge(
            frame,
            rect,
            theme,
            &title,
            ratio,
            format!("{used} / {total} ({:.0}%) — {free} libres", ratio * 100.0),
            disk_gauge_color(theme, ratio),
        );
    }
}

fn render_ports(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let [summary_area, table_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);

    render_ports_summary(frame, summary_area, app, theme);
    render_ports_table(frame, table_area, app, theme);
}

fn render_ports_summary(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let filter = app.ports_filter();
    let line = if app.ports_search_active() {
        Line::from(Span::styled(
            format!("/ Recherche : {filter}_"),
            Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
        ))
    } else if let Some(error) = app.ports_error() {
        Line::from(Span::styled(
            format!("ss indisponible — {error}"),
            Style::new().fg(theme.critical),
        ))
    } else if !app.ports_loaded() {
        Line::from(Span::styled(
            "Chargement des ports et connexions…",
            Style::new().fg(theme.dim),
        ))
    } else {
        let summary = app.ports_summary();
        let mode = if app.ports_only_listening() {
            "écoute uniquement"
        } else {
            "tous les sockets"
        };

        let mut spans = vec![
            Span::styled(
                format!("{} port(s) en écoute", summary.listening),
                Style::new().fg(theme.ok).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ·  ", Style::new().fg(theme.dim)),
            Span::styled(
                format!("{} connexion(s) établie(s)", summary.established),
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  ·  {} socket(s) — {mode}", summary.total),
                Style::new().fg(theme.dim),
            ),
        ];

        if !filter.is_empty() {
            spans.push(Span::styled(
                format!(" — filtre « {filter} »"),
                Style::new().fg(theme.dim),
            ));
        }

        Line::from(spans)
    };

    frame.render_widget(Paragraph::new(line), area);
}

fn render_ports_table(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let sockets = app.visible_ports();
    let focused = app.ports_focus() == PortsFocus::Table;
    let block = Block::bordered()
        .title(
            Line::from(" Sockets ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(if focused {
            theme.border_active
        } else {
            theme.border_inactive
        }));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if sockets.is_empty() {
        let message = if !app.ports_loaded() {
            "Chargement des ports et connexions…"
        } else if app.ports_error().is_some() {
            "Liste des sockets indisponible"
        } else {
            "Aucun socket ne correspond aux filtres"
        };
        frame.render_widget(
            Paragraph::new(message).style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    let header = Row::new(vec![
        Cell::from("Proto"),
        Cell::from("État"),
        Cell::from("Adresse locale"),
        Cell::from("Port"),
        Cell::from("Adresse distante"),
        Cell::from("Processus (PID)"),
    ])
    .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD));

    let rows = sockets.iter().map(|socket| {
        let port = if socket.local_port == 0 {
            "*".to_owned()
        } else {
            socket.local_port.to_string()
        };
        let process_style = if socket.pid.is_some() {
            Style::new().fg(theme.text)
        } else {
            Style::new().fg(theme.dim)
        };

        Row::new(vec![
            Cell::from(socket.protocol.clone()),
            Cell::from(socket.state.clone()).style(socket_state_style(theme, socket)),
            Cell::from(socket.local_addr.clone())
                .style(address_scope_style(theme, socket.address_scope())),
            Cell::from(port),
            Cell::from(socket.peer_addr.clone()),
            Cell::from(socket.process_label()).style(process_style),
        ])
        .style(Style::new().fg(theme.text))
    });

    let widths = [
        Constraint::Length(5),
        Constraint::Length(10),
        Constraint::Min(10),
        Constraint::Length(5),
        Constraint::Min(10),
        Constraint::Min(10),
    ];

    let highlight_style = if focused {
        Style::new()
            .fg(theme.selection_text)
            .bg(theme.selection)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text)
    };

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .style(Style::new().fg(theme.text))
        .row_highlight_style(highlight_style)
        .highlight_symbol(if focused { "▶ " } else { "  " });

    let mut state = TableState::default();
    state.select(Some(
        app.ports_selection().min(sockets.len().saturating_sub(1)),
    ));
    frame.render_stateful_widget(table, inner, &mut state);
}

fn socket_state_style(theme: Theme, socket: &SocketInfo) -> Style {
    if socket.is_listening() {
        Style::new().fg(theme.ok).add_modifier(Modifier::BOLD)
    } else if socket.is_established() {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.dim)
    }
}

fn address_scope_style(theme: Theme, scope: AddressScope) -> Style {
    match scope {
        AddressScope::Exposed => Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
        AddressScope::Loopback => Style::new().fg(theme.dim),
        AddressScope::Specific => Style::new().fg(theme.text),
    }
}

fn render_services(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let [table_area, preview_area] =
        Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(area);

    render_service_table(frame, table_area, app, theme);
    render_service_preview(frame, preview_area, app, theme);
}

fn render_service_table(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let [status_area, table_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);

    let summary = app.services_summary();
    let filter = app.services_filter();
    let status_text = if app.services_search_active() {
        format!("/ Recherche : {filter}_")
    } else if let Some(error) = app.services_error() {
        format!("systemctl indisponible — {error}")
    } else if !app.services_loaded() {
        "Chargement des services systemd…".to_owned()
    } else {
        let mode = if app.services_only_failed() {
            "échecs uniquement"
        } else {
            "tous les services"
        };
        let filter_label = if filter.is_empty() {
            String::new()
        } else {
            format!(" — filtre « {filter} »")
        };
        format!(
            "{} services — {} actif(s) · {} en échec — {mode}{filter_label}",
            summary.total, summary.active, summary.failed
        )
    };

    let status_style = if app.services_search_active() {
        Style::new().fg(theme.warning).add_modifier(Modifier::BOLD)
    } else if app.services_error().is_some() {
        Style::new().fg(theme.critical)
    } else {
        Style::new().fg(theme.dim)
    };
    frame.render_widget(Paragraph::new(status_text).style(status_style), status_area);

    let services = app.visible_services();
    let focused = app.services_focus() == ServicesFocus::Table;
    let block = Block::bordered()
        .title(
            Line::from(" Services ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(if focused {
            theme.border_active
        } else {
            theme.border_inactive
        }));
    let inner = block.inner(table_area);
    frame.render_widget(block, table_area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if services.is_empty() {
        let message = if !app.services_loaded() {
            "Chargement des services systemd…"
        } else if app.services_error().is_some() {
            "Liste des services indisponible"
        } else if app.services_only_failed() && filter.is_empty() {
            "Aucun service en échec"
        } else {
            "Aucun service ne correspond aux filtres"
        };
        frame.render_widget(
            Paragraph::new(message).style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    let header = Row::new(vec![
        Cell::from("Service"),
        Cell::from("Chargement"),
        Cell::from("Actif"),
        Cell::from("Sous-état"),
        Cell::from("Description"),
    ])
    .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD));

    let rows = services.iter().map(|service| {
        let description = if service.description.trim().is_empty() {
            "—".to_owned()
        } else {
            service.description.clone()
        };

        Row::new(vec![
            Cell::from(service.unit.clone()),
            Cell::from(service.load.clone()),
            Cell::from(service.active.clone()),
            Cell::from(service.sub.clone()),
            Cell::from(description),
        ])
        .style(service_row_style(theme, service))
    });

    let widths = [
        Constraint::Min(20),
        Constraint::Length(10),
        Constraint::Length(8),
        Constraint::Length(10),
        Constraint::Min(12),
    ];

    let highlight_style = if focused {
        Style::new()
            .fg(theme.selection_text)
            .bg(theme.selection)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text)
    };

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .style(Style::new().fg(theme.text))
        .row_highlight_style(highlight_style)
        .highlight_symbol(if focused { "▶ " } else { "  " });

    let mut state = TableState::default();
    state.select(Some(
        app.services_selection()
            .min(services.len().saturating_sub(1)),
    ));
    frame.render_stateful_widget(table, inner, &mut state);
}

fn render_service_preview(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let unit = app.services_journal_unit();
    let title = match unit {
        Some(unit) => format!(" Aperçu journalctl — {unit} "),
        None => " Aperçu journalctl ".to_owned(),
    };
    let block = Block::bordered()
        .title(Line::from(title).style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)))
        .border_style(Style::new().fg(theme.border_inactive));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    if app.visible_services().is_empty() {
        frame.render_widget(
            Paragraph::new("Aucun service sélectionné").style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    if let Some(error) = app.services_journal_error() {
        frame.render_widget(
            Paragraph::new(format!("journalctl indisponible : {error}"))
                .style(Style::new().fg(theme.critical)),
            inner,
        );
        return;
    }

    let journal = app.services_journal();
    if journal.is_empty() {
        frame.render_widget(
            Paragraph::new("Aucune entrée récente").style(Style::new().fg(theme.dim)),
            inner,
        );
        return;
    }

    let height = inner.height as usize;
    let start = journal.len().saturating_sub(height);
    let lines: Vec<Line> = journal[start..]
        .iter()
        .map(|line| Line::from(Span::styled(line.clone(), Style::new().fg(theme.text))))
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn service_row_style(theme: Theme, service: &ServiceUnit) -> Style {
    if service.is_failed() {
        Style::new().fg(theme.critical).add_modifier(Modifier::BOLD)
    } else if service.is_running() {
        Style::new().fg(theme.ok)
    } else if service.is_inactive() {
        Style::new().fg(theme.dim)
    } else {
        Style::new().fg(theme.text)
    }
}

fn render_logs(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let [list_area, status_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);

    let entries = app.visible_logs(list_area.height as usize);
    let items = entries.iter().map(|entry| log_item(entry, theme));
    frame.render_widget(
        List::new(items).style(Style::new().fg(theme.text)),
        list_area,
    );

    let scroll = app.log_scroll();
    let status = if scroll == 0 {
        "Derniers événements — PgUp/u pour remonter".to_owned()
    } else {
        format!("{scroll} ligne(s) au-dessus — PgDn/d pour redescendre")
    };
    frame.render_widget(
        Paragraph::new(status)
            .right_aligned()
            .style(Style::new().fg(theme.dim)),
        status_area,
    );
}

fn log_item(entry: &LogEntry, theme: Theme) -> ListItem<'_> {
    let timestamp = &entry.timestamp;
    let level = entry.level.label();

    ListItem::new(Line::from(vec![
        Span::styled(format!("[{timestamp}] "), Style::new().fg(theme.dim)),
        Span::styled(format!("{level:<6} "), level_style(theme, entry.level)),
        Span::styled(entry.message.as_str(), Style::new().fg(theme.text)),
    ]))
}

fn level_style(theme: Theme, level: LogLevel) -> Style {
    match level {
        LogLevel::Error => Style::new().fg(theme.critical).add_modifier(Modifier::BOLD),
        LogLevel::Warn => Style::new().fg(theme.warning),
        LogLevel::Info => Style::new().fg(theme.accent),
        LogLevel::Debug => Style::new().fg(theme.dim),
    }
}

fn render_processes(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let processes = app.visible_processes();
    let [status_area, table_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);

    render_process_status(frame, status_area, app, theme, processes.len());

    let sort = app.process_sort();
    let cpu_header = if sort == ProcessSort::Cpu {
        "CPU % ▼"
    } else {
        "CPU %"
    };
    let memory_header = if sort == ProcessSort::Memory {
        "Mémoire (Mo) ▼"
    } else {
        "Mémoire (Mo)"
    };

    let header = Row::new(vec![
        Cell::from("PID"),
        Cell::from("Nom"),
        Cell::from(cpu_header),
        Cell::from(memory_header),
        Cell::from("Statut"),
    ])
    .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD))
    .bottom_margin(1);

    let rows = processes.iter().map(|process| {
        Row::new(vec![
            Cell::from(process.pid.to_string()),
            Cell::from(process.name.clone()),
            Cell::from(format!("{:.1}", process.cpu_usage)),
            Cell::from(format_megabytes(process.memory)),
            Cell::from(process.status),
        ])
    });

    let widths = [
        Constraint::Length(7),
        Constraint::Min(12),
        Constraint::Length(10),
        Constraint::Length(14),
        Constraint::Length(12),
    ];

    let highlight_style = if app.process_focus() == ProcessFocus::Table {
        Style::new()
            .fg(theme.selection_text)
            .bg(theme.selection)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text)
    };

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .style(Style::new().fg(theme.text))
        .row_highlight_style(highlight_style)
        .highlight_symbol(if app.process_focus() == ProcessFocus::Table {
            "▶ "
        } else {
            "  "
        });

    let mut state = TableState::default();
    state.select(Some(app.process_selection()));
    frame.render_stateful_widget(table, table_area, &mut state);
}

fn render_process_status(frame: &mut Frame, area: Rect, app: &App, theme: Theme, count: usize) {
    let filter = app.process_filter();
    let text = if app.search_active() {
        format!("/ Recherche : {filter}_")
    } else if filter.is_empty() {
        let sort = match app.process_sort() {
            ProcessSort::Cpu => "CPU",
            ProcessSort::Memory => "Mémoire",
        };
        format!("{count} processus — tri {sort} ▼ — c/m trier  / rechercher  x terminer")
    } else {
        format!("Filtre : « {filter} » — {count} résultat(s) — / puis Échap pour effacer")
    };

    let style = if app.search_active() {
        Style::new().fg(theme.warning).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.dim)
    };

    frame.render_widget(Paragraph::new(text).style(style), area);
}

fn render_settings(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let refresh_ms = app.refresh_ms();
    let min = MIN_REFRESH_MS;
    let max = MAX_REFRESH_MS;
    let refreshes = app.refresh_count().to_string();
    let theme_name = app.theme_kind().name();

    let alerts = app.alert_thresholds();
    let (alerts_state, alerts_color) = if alerts.enabled {
        ("activées", theme.ok)
    } else {
        ("désactivées", theme.dim)
    };
    let (desktop_state, desktop_color) = if alerts.desktop_notifications {
        ("activées", theme.ok)
    } else {
        ("désactivées", theme.dim)
    };

    let lines = vec![
        info_line(
            theme,
            "Rafraîchissement",
            &format!("{refresh_ms} ms"),
            theme.warning,
        ),
        info_line(theme, "Minimum", &format!("{min} ms"), theme.dim),
        info_line(theme, "Maximum", &format!("{max} ms"), theme.dim),
        info_line(theme, "Mises à jour", &refreshes, theme.dim),
        Line::from(""),
        heading(theme, "Ajuster la vitesse"),
        Line::from("+ : augmenter l'intervalle de 250 ms"),
        Line::from("- : diminuer l'intervalle de 250 ms"),
        Line::from(""),
        heading(theme, "Alertes"),
        info_line(theme, "Alertes", alerts_state, alerts_color),
        info_line(
            theme,
            "Seuil CPU",
            &format!("{:.0} %", alerts.cpu_percent),
            theme.warning,
        ),
        info_line(
            theme,
            "Seuil RAM",
            &format!("{:.0} %", alerts.ram_percent),
            theme.warning,
        ),
        info_line(
            theme,
            "Seuil température",
            &format!("{:.0} °C", alerts.temp_celsius),
            theme.warning,
        ),
        info_line(
            theme,
            "Batterie faible",
            &format!("{:.0} %", alerts.battery_low_percent),
            theme.warning,
        ),
        info_line(
            theme,
            "Répétition",
            &format!("{} s", alerts.cooldown_secs),
            theme.dim,
        ),
        info_line(theme, "Notifications", desktop_state, desktop_color),
        info_line(
            theme,
            "Serveur local",
            &match (app.server_info(), app.server_error()) {
                (Some(info), _) => info.url.clone(),
                (None, Some(error)) => format!("échec : {error}"),
                (None, None) => "désactivé (P ou --serve)".to_owned(),
            },
            theme.accent,
        ),
        Line::from("a : activer/désactiver les alertes (sauvegardé)"),
        Line::from("n : activer/désactiver les notifications (sauvegardé)"),
        Line::from("T : envoyer une notification de test"),
        Line::from("P : afficher l'URL/QR code d'appairage mobile"),
        Line::from(""),
        heading(theme, "Apparence"),
        info_line(theme, "Thème actif", theme_name, theme.accent),
        theme_preview(theme),
        Line::from("←/→ ou t : changer de thème (sauvegardé automatiquement)"),
        Line::from(""),
        Line::from("Les modifications sont appliquées immédiatement."),
    ];

    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::new().fg(theme.text))
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn theme_preview(theme: Theme) -> Line<'static> {
    let swatches = [
        ("Bordures", theme.border_active),
        ("Sélection", theme.selection),
        ("Accent", theme.accent),
        ("OK", theme.ok),
        ("Attention", theme.warning),
        ("Critique", theme.critical),
    ];

    let mut spans = vec![Span::styled("Palette  ", Style::new().fg(theme.dim))];
    for (label, color) in swatches {
        spans.push(Span::styled("██", Style::new().fg(color)));
        spans.push(Span::raw(format!(" {label}  ")));
    }

    Line::from(spans)
}

fn render_footer(frame: &mut Frame, area: Rect, app: &App, theme: Theme) {
    let key_style = Style::new()
        .fg(theme.selection_text)
        .bg(theme.accent)
        .add_modifier(Modifier::BOLD);

    let mut spans = vec![
        Span::styled(" ↑/↓ j/k ", key_style),
        Span::raw("naviguer   "),
    ];

    match app.section() {
        Section::Processes => {
            if app.process_focus() == ProcessFocus::Table {
                spans.extend([
                    Span::styled(" Tab ", key_style),
                    Span::raw("menu   "),
                    Span::styled(" / ", key_style),
                    Span::raw("rechercher   "),
                    Span::styled(" c/m ", key_style),
                    Span::raw("trier   "),
                    Span::styled(" x ", key_style),
                    Span::raw("terminer   "),
                ]);
            } else {
                spans.extend([Span::styled(" Tab/→ ", key_style), Span::raw("tableau   ")]);
            }
        }
        Section::Services => {
            if app.services_focus() == ServicesFocus::Table {
                spans.extend([
                    Span::styled(" f ", key_style),
                    Span::raw("échecs   "),
                    Span::styled(" / ", key_style),
                    Span::raw("rechercher   "),
                    Span::styled(" r ", key_style),
                    Span::raw("rafraîchir   "),
                    Span::styled(" Tab ", key_style),
                    Span::raw("menu   "),
                ]);
            } else {
                spans.extend([Span::styled(" Tab/→ ", key_style), Span::raw("services   ")]);
            }
        }
        Section::Ports => {
            if app.ports_focus() == PortsFocus::Table {
                spans.extend([
                    Span::styled(" l ", key_style),
                    Span::raw("écoute   "),
                    Span::styled(" / ", key_style),
                    Span::raw("rechercher   "),
                    Span::styled(" r ", key_style),
                    Span::raw("rafraîchir   "),
                    Span::styled(" Tab ", key_style),
                    Span::raw("menu   "),
                ]);
            } else {
                spans.extend([Span::styled(" Tab/→ ", key_style), Span::raw("sockets   ")]);
            }
        }
        Section::Containers => {
            if app.containers_focus() == ContainersFocus::Table {
                spans.extend([
                    Span::styled(" a ", key_style),
                    Span::raw("tous   "),
                    Span::styled(" / ", key_style),
                    Span::raw("rechercher   "),
                    Span::styled(" s ", key_style),
                    Span::raw("démarrer/arrêter   "),
                    Span::styled(" R ", key_style),
                    Span::raw("redémarrer   "),
                    Span::styled(" r ", key_style),
                    Span::raw("rafraîchir   "),
                    Span::styled(" Tab ", key_style),
                    Span::raw("menu   "),
                ]);
            } else {
                spans.extend([
                    Span::styled(" Tab/→ ", key_style),
                    Span::raw("conteneurs   "),
                ]);
            }
        }
        Section::Logs => {
            spans.extend([
                Span::styled(" PgUp/PgDn ", key_style),
                Span::raw("défiler   "),
            ]);
        }
        Section::Settings => {
            spans.extend([
                Span::styled(" +/- ", key_style),
                Span::raw("vitesse   "),
                Span::styled(" ←/→ t ", key_style),
                Span::raw("thème   "),
                Span::styled(" a/n ", key_style),
                Span::raw("alertes   "),
                Span::styled(" T ", key_style),
                Span::raw("test   "),
            ]);
        }
        Section::Overview | Section::Performance | Section::Network => {}
    }

    spans.extend([
        Span::styled(" t ", key_style),
        Span::raw("thème   "),
        Span::styled(" q/Échap ", key_style),
        Span::raw("quitter"),
    ]);

    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::new().fg(theme.text)),
        area,
    );
}

fn render_gauge(
    frame: &mut Frame,
    area: Rect,
    theme: Theme,
    title: &str,
    ratio: f64,
    label: String,
    color: Color,
) {
    let block = Block::bordered()
        .title(Line::from(format!(" {title} ")).style(Style::new().fg(theme.dim)))
        .border_style(Style::new().fg(theme.border_inactive));
    let inner = block.inner(area);
    let gauge = Gauge::default()
        .block(block)
        .gauge_style(Style::new().fg(color))
        .ratio(ratio)
        .label(label);

    frame.render_widget(gauge, area);
    contrast_gauge_label(frame, inner, theme, color);
}

/// `Gauge` paints its label in the bar colour: restyle it so the text stays
/// distinct, both on the filled part and beside it.
fn contrast_gauge_label(frame: &mut Frame, area: Rect, theme: Theme, bar: Color) {
    if area.is_empty() {
        return;
    }
    let row = area.top() + area.height / 2;
    let buffer = frame.buffer_mut();
    for column in area.left()..area.right() {
        let cell = &mut buffer[(column, row)];
        if cell.bg == bar {
            cell.set_fg(Color::Black);
        } else if cell.symbol() != "█" {
            cell.set_fg(theme.text);
        }
    }
}

fn gauge_color(theme: Theme, ratio: f64) -> Color {
    if ratio >= 0.85 {
        theme.critical
    } else if ratio >= 0.65 {
        theme.warning
    } else {
        theme.ok
    }
}

fn disk_gauge_color(theme: Theme, ratio: f64) -> Color {
    if ratio > 0.90 {
        theme.critical
    } else if ratio >= 0.70 {
        theme.warning
    } else {
        theme.ok
    }
}

fn temperature_color(theme: Theme, level: ThermalLevel) -> Color {
    match level {
        ThermalLevel::Normal => theme.ok,
        ThermalLevel::Warm => theme.warning,
        ThermalLevel::Hot => theme.critical,
    }
}

fn battery_color(theme: Theme, ratio: f64) -> Color {
    if ratio < 0.20 {
        theme.critical
    } else if ratio < 0.50 {
        theme.warning
    } else {
        theme.ok
    }
}

fn info_line(theme: Theme, label: &str, value: &str, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<18}"), Style::new().fg(theme.dim)),
        Span::styled(
            value.to_owned(),
            Style::new().fg(color).add_modifier(Modifier::BOLD),
        ),
    ])
}

fn heading(theme: Theme, text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_owned(),
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    ))
}

fn render_kill_popup(frame: &mut Frame, app: &App, theme: Theme) {
    let Some(target) = app.pending_kill() else {
        return;
    };

    let area = centered_rect(frame.area(), 60, 7);
    frame.render_widget(Clear, area);

    let pid = target.pid;
    let name = target.name.as_str();
    let lines = vec![
        Line::from(vec![
            Span::styled("Terminer ", Style::new().fg(theme.text)),
            Span::styled(
                name.to_owned(),
                Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" (PID {pid}) ?"), Style::new().fg(theme.text)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("y", Style::new().fg(theme.ok).add_modifier(Modifier::BOLD)),
            Span::styled(" : confirmer    ", Style::new().fg(theme.text)),
            Span::styled(
                "n / Échap",
                Style::new().fg(theme.critical).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" : annuler", Style::new().fg(theme.text)),
        ]),
    ];

    let block = Block::bordered()
        .title(
            Line::from(" Confirmation ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.warning))
        .padding(Padding::horizontal(2));

    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .style(Style::new().fg(theme.text))
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn render_pairing_popup(frame: &mut Frame, app: &App, theme: Theme) {
    if !app.show_pairing() {
        return;
    }
    let Some(info) = app.server_info() else {
        let (status, status_color, hint, close) = match app.server_error() {
            Some(error) => (
                format!("Échec du démarrage : {error}"),
                theme.critical,
                "Si le port est occupé, relancez avec --port <PORT>.",
                "P / Échap : fermer, puis P pour réessayer",
            ),
            None => (
                "Démarrage du serveur local…".to_owned(),
                theme.text,
                "",
                "P / Échap : fermer",
            ),
        };
        let lines = vec![
            Line::from(Span::styled(status, Style::new().fg(status_color))),
            Line::from(Span::styled(hint, Style::new().fg(theme.dim))),
            Line::from(Span::styled(close, Style::new().fg(theme.dim))),
        ];
        let block = Block::bordered()
            .title(
                Line::from(" Appairage mobile ")
                    .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
            )
            .border_style(Style::new().fg(theme.border_active))
            .padding(Padding::horizontal(1));
        // Hauteur suffisante pour un message d'erreur replié sur plusieurs lignes.
        let area = centered_rect(frame.area(), 60, 10);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: true }).block(block),
            area,
        );
        return;
    };

    let qr_lines: Vec<Line<'static>> = info
        .qr_ascii
        .lines()
        .map(|line| Line::from(line.to_owned()))
        .collect();
    let qr_width = info
        .qr_ascii
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0) as u16;
    let width = (qr_width.max(info.url.chars().count() as u16) + 6).min(100);
    // 3 lignes de texte + 2 bordures : dimension exacte pour ne pas
    // tronquer le QR sur un terminal standard 80x24.
    let height = (qr_lines.len() as u16 + 5).min(frame.area().height);
    let area = centered_rect(frame.area(), width, height);
    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .title(
            Line::from(" Appairage mobile ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.border_active))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [text_area, qr_area] =
        Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).areas(inner);

    let lines = vec![
        Line::from(Span::styled(
            "Scannez ce QR code avec l'application compagnon.",
            Style::new().fg(theme.text),
        )),
        Line::from(Span::styled(
            info.url.clone(),
            Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
        )),
        Line::from(vec![
            Span::styled("P / Échap : fermer. ", Style::new().fg(theme.dim)),
            Span::styled(
                "Serveur actif jusqu'à la sortie.",
                Style::new().fg(theme.warning),
            ),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines), text_area);

    frame.render_widget(
        Paragraph::new(qr_lines)
            .centered()
            .style(Style::new().fg(Color::Black).bg(Color::White)),
        qr_area,
    );
}

fn render_help_popup(frame: &mut Frame, app: &App, theme: Theme) {
    if !app.show_help() {
        return;
    }

    let mut lines = vec![
        heading(theme, "Raccourcis globaux"),
        Line::from("↑/↓ ou j/k : naviguer"),
        Line::from("Tab / ←/→ : focus tableau / menu"),
        Line::from("t : changer de thème"),
        Line::from("z : mode Zen"),
        Line::from("P : appairer l'application mobile"),
        Line::from("souris : clic = onglet, molette = défiler"),
        Line::from("? : aide"),
        Line::from("q / Échap : quitter"),
        Line::from(""),
        heading(theme, app.section().title()),
    ];
    lines.extend(section_help_lines(app.section()));
    lines.push(Line::from(""));
    lines.push(Line::from("Échap / ? / q : fermer l'aide"));

    let block = Block::bordered()
        .title(
            Line::from(" Aide ").style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.border_active))
        .padding(Padding::horizontal(2));

    let height = lines.len().saturating_add(4) as u16;
    let area = centered_rect(frame.area(), 56, height);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .style(Style::new().fg(theme.text))
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn section_help_lines(section: Section) -> Vec<Line<'static>> {
    match section {
        Section::Processes => vec![
            Line::from("c : trier par CPU"),
            Line::from("m : trier par mémoire"),
            Line::from("x : terminer le processus"),
            Line::from("/ : rechercher"),
        ],
        Section::Services => vec![
            Line::from("f : échecs uniquement"),
            Line::from("/ : rechercher"),
            Line::from("r : rafraîchir"),
        ],
        Section::Ports => vec![
            Line::from("l : écoute uniquement"),
            Line::from("/ : rechercher"),
            Line::from("r : rafraîchir"),
        ],
        Section::Containers => vec![
            Line::from("a : tous / en cours"),
            Line::from("/ : rechercher"),
            Line::from("s : démarrer / arrêter"),
            Line::from("R : redémarrer"),
            Line::from("r : rafraîchir"),
        ],
        Section::Logs => vec![Line::from("PgHaut/PgBas ou u/d : défiler")],
        Section::Settings => vec![
            Line::from("+ / - : vitesse de rafraîchissement"),
            Line::from("←/→ : changer de thème"),
            Line::from("a : activer/désactiver les alertes"),
            Line::from("n : activer/désactiver les notifications"),
            Line::from("T : envoyer une notification de test"),
        ],
        Section::Overview | Section::Performance | Section::Network => {
            vec![Line::from("(aucun raccourci spécifique)")]
        }
    }
}

fn render_container_popup(frame: &mut Frame, app: &App, theme: Theme) {
    let Some(action) = app.pending_container_action() else {
        return;
    };

    let verb = match action.kind {
        ContainerActionKind::Stop => "Arrêter",
        ContainerActionKind::Restart => "Redémarrer",
        ContainerActionKind::Start => "Démarrer",
    };
    let name = action.target.name.as_str();
    let id = action.target.id.as_str();
    let lines = vec![
        Line::from(vec![
            Span::styled(format!("{verb} "), Style::new().fg(theme.text)),
            Span::styled(
                name.to_owned(),
                Style::new().fg(theme.warning).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" ({id}) ?"), Style::new().fg(theme.text)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("y", Style::new().fg(theme.ok).add_modifier(Modifier::BOLD)),
            Span::styled(" : confirmer    ", Style::new().fg(theme.text)),
            Span::styled(
                "n / Échap",
                Style::new().fg(theme.critical).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" : annuler", Style::new().fg(theme.text)),
        ]),
    ];

    let block = Block::bordered()
        .title(
            Line::from(" Conteneur ")
                .style(Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)),
        )
        .border_style(Style::new().fg(theme.warning))
        .padding(Padding::horizontal(2));

    let area = centered_rect(frame.area(), 60, 7);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .style(Style::new().fg(theme.text))
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);

    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::containers::{ContainerInfo, RuntimeKind};
    use crate::system::{
        BatterySnapshot, BatteryState, DiskSnapshot, NetworkSnapshot, ProcessSnapshot,
        ThermalSnapshot,
    };
    use crate::theme::ThemeKind;
    use crossterm::event::KeyCode;
    use ratatui::{Terminal, backend::TestBackend};
    use std::collections::VecDeque;

    fn test_snapshot() -> SystemSnapshot {
        SystemSnapshot {
            os_name: "Linux".to_owned(),
            os_version: "6.8".to_owned(),
            kernel_version: "6.8.0-test".to_owned(),
            host_name: "test-host".to_owned(),
            cpu_brand: "Test CPU".to_owned(),
            cpu_arch: "x86_64".to_owned(),
            global_cpu_usage: 42.0,
            core_usages: (0..16).map(|index| (index * 7 % 100) as f32).collect(),
            memory_used: 8 * 1024 * 1024 * 1024,
            memory_total: 32 * 1024 * 1024 * 1024,
            uptime: 90_061,
            processes: vec![
                ProcessSnapshot {
                    pid: 1,
                    name: "systemd".to_owned(),
                    cpu_usage: 0.5,
                    memory: 12 * 1024 * 1024,
                    status: "Sommeil",
                },
                ProcessSnapshot {
                    pid: 42,
                    name: "firefox".to_owned(),
                    cpu_usage: 12.5,
                    memory: 512 * 1024 * 1024,
                    status: "En cours",
                },
            ],
            networks: vec![
                NetworkSnapshot {
                    name: "eth0".to_owned(),
                    download_rate: 2 * 1024 * 1024,
                    upload_rate: 128 * 1024,
                    total_received: 3 * 1024 * 1024 * 1024,
                    total_transmitted: 512 * 1024 * 1024,
                },
                NetworkSnapshot {
                    name: "wlan0".to_owned(),
                    download_rate: 1024,
                    upload_rate: 2048,
                    total_received: 4 * 1024 * 1024,
                    total_transmitted: 2 * 1024 * 1024,
                },
            ],
            network_download_history: (0..60).map(|index| index * 1024).collect(),
            network_upload_history: (0..60).map(|index| index * 512).collect(),
            disks: vec![
                DiskSnapshot {
                    mount_point: "/".to_owned(),
                    file_system: "ext4".to_owned(),
                    used_space: 50 * 1024 * 1024 * 1024,
                    available_space: 50 * 1024 * 1024 * 1024,
                    total_space: 100 * 1024 * 1024 * 1024,
                },
                DiskSnapshot {
                    mount_point: "/home".to_owned(),
                    file_system: "btrfs".to_owned(),
                    used_space: 950 * 1024 * 1024 * 1024,
                    available_space: 50 * 1024 * 1024 * 1024,
                    total_space: 1000 * 1024 * 1024 * 1024,
                },
            ],
            thermal: vec![
                ThermalSnapshot {
                    label: "coretemp".to_owned(),
                    temperature: Some(72.0),
                    critical: Some(100.0),
                },
                ThermalSnapshot {
                    label: "nvme".to_owned(),
                    temperature: Some(48.0),
                    critical: Some(85.0),
                },
                ThermalSnapshot {
                    label: "acpitz".to_owned(),
                    temperature: None,
                    critical: None,
                },
            ],
            battery: Some(BatterySnapshot {
                charge_percent: 76.0,
                state: BatteryState::Discharging,
                power_watts: 12.3,
                time_remaining: Some(std::time::Duration::from_secs(8_100)),
            }),
        }
    }

    fn render_section(width: u16, height: u16, selected: usize) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let app = App::new(1000, Section::ALL[selected], test_snapshot());

        terminal
            .draw(|frame| render(frame, &app))
            .expect("dashboard should render");
    }

    #[test]
    fn renders_every_section_at_various_sizes() {
        for selected in 0..Section::ALL.len() {
            render_section(120, 40, selected);
            render_section(80, 24, selected);
            render_section(40, 12, selected);
        }
    }

    #[test]
    fn renders_every_theme() {
        for kind in ThemeKind::ALL {
            let backend = TestBackend::new(100, 30);
            let mut terminal = Terminal::new(backend).expect("test backend");
            let app = App::with_theme(
                1000,
                kind,
                Section::Settings,
                test_snapshot(),
                crate::config::AlertThresholds::default(),
            );

            terminal
                .draw(|frame| render(frame, &app))
                .expect("themed dashboard should render");
        }
    }

    #[test]
    fn renders_services_tab_with_selected_journal() {
        let mut app = App::new(1000, Section::Services, test_snapshot());
        app.apply_services(vec![
            ServiceUnit {
                unit: "nginx.service".to_owned(),
                load: "loaded".to_owned(),
                active: "active".to_owned(),
                sub: "running".to_owned(),
                description: "Serveur web".to_owned(),
            },
            ServiceUnit {
                unit: "broken.service".to_owned(),
                load: "loaded".to_owned(),
                active: "failed".to_owned(),
                sub: "failed".to_owned(),
                description: "Service en échec".to_owned(),
            },
        ]);
        app.apply_services_journal("nginx.service", vec!["ligne de journal récente".to_owned()]);

        for (width, height) in [(120, 40), (80, 24), (40, 12)] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).expect("test backend");
            terminal
                .draw(|frame| render(frame, &app))
                .expect("services tab should render");
        }
    }

    #[test]
    fn renders_ports_tab_with_listening_and_established_sockets() {
        let mut app = App::new(1000, Section::Ports, test_snapshot());
        app.apply_ports(vec![
            SocketInfo {
                protocol: "tcp".to_owned(),
                state: "LISTEN".to_owned(),
                local_addr: "0.0.0.0".to_owned(),
                local_port: 22,
                peer_addr: "0.0.0.0:*".to_owned(),
                process_name: "sshd".to_owned(),
                pid: Some(1234),
            },
            SocketInfo {
                protocol: "tcp6".to_owned(),
                state: "LISTEN".to_owned(),
                local_addr: "[::]".to_owned(),
                local_port: 11434,
                peer_addr: "[::]:*".to_owned(),
                process_name: "ollama".to_owned(),
                pid: Some(999),
            },
            SocketInfo {
                protocol: "tcp".to_owned(),
                state: "ESTAB".to_owned(),
                local_addr: "192.168.1.10".to_owned(),
                local_port: 22,
                peer_addr: "192.168.1.5:54321".to_owned(),
                process_name: "sshd".to_owned(),
                pid: Some(1234),
            },
        ]);

        for (width, height) in [(120, 40), (80, 24), (40, 12)] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).expect("test backend");
            terminal
                .draw(|frame| render(frame, &app))
                .expect("ports tab should render");
        }
    }

    #[test]
    fn disk_gauge_colors_follow_fill_thresholds() {
        let theme = ThemeKind::Default.theme();
        assert_eq!(disk_gauge_color(theme, 0.0), theme.ok);
        assert_eq!(disk_gauge_color(theme, 0.699), theme.ok);
        assert_eq!(disk_gauge_color(theme, 0.70), theme.warning);
        assert_eq!(disk_gauge_color(theme, 0.90), theme.warning);
        assert_eq!(disk_gauge_color(theme, 0.901), theme.critical);
    }

    #[test]
    fn history_series_spans_zero_to_fifty_nine() {
        let history: VecDeque<f32> = (0..60).map(|index| index as f32).collect();
        let points = history_series(&history);

        assert_eq!(points.len(), 60);
        assert_eq!(points.first(), Some(&(0.0, 0.0)));
        assert_eq!(points.last(), Some(&(59.0, 59.0)));
    }

    #[test]
    fn short_histories_are_right_aligned_on_fifty_nine() {
        let history: VecDeque<f32> = vec![10.0, 20.0].into_iter().collect();
        assert_eq!(history_series(&history), vec![(58.0, 10.0), (59.0, 20.0)]);
        assert!(history_series(&VecDeque::new()).is_empty());
    }

    #[test]
    fn optional_series_skips_missing_samples_without_shifting_x() {
        let history: VecDeque<Option<f32>> = vec![None, Some(50.0), None, Some(70.0)]
            .into_iter()
            .collect();
        assert_eq!(
            optional_history_series(&history),
            vec![(57.0, 50.0), (59.0, 70.0)]
        );
    }

    #[test]
    fn rate_series_maps_bytes_to_coordinates() {
        let history: VecDeque<u64> = vec![0, 1024, 2048].into_iter().collect();
        assert_eq!(
            rate_series(&history),
            vec![(57.0, 0.0), (58.0, 1024.0), (59.0, 2048.0)]
        );
    }

    #[test]
    fn network_y_max_uses_peak_with_idle_floor() {
        let empty: VecDeque<u64> = VecDeque::new();
        assert_eq!(network_y_max(&empty, &empty), 1024.0);

        let idle: VecDeque<u64> = vec![100, 200].into_iter().collect();
        assert_eq!(network_y_max(&idle, &empty), 1024.0);

        let busy: VecDeque<u64> = vec![3000, 1500].into_iter().collect();
        let other: VecDeque<u64> = vec![500].into_iter().collect();
        assert_eq!(network_y_max(&busy, &other), 3000.0);
        assert_eq!(network_y_max(&other, &busy), 3000.0);
    }

    #[test]
    fn performance_chart_shows_live_legend_values() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let app = App::new(1000, Section::Performance, test_snapshot());

        terminal
            .draw(|frame| render(frame, &app))
            .expect("performance tab should render");

        let text = buffer_text(&terminal);
        assert!(text.contains("-60s"));
        assert!(text.contains("Maintenant"));
        assert!(text.contains("CPU 42.0%"));
        assert!(text.contains("RAM 25.0%"));
        assert!(text.contains("Temp 72"));
    }

    #[test]
    fn network_chart_shows_throughput_legend() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let app = App::new(1000, Section::Network, test_snapshot());

        terminal
            .draw(|frame| render(frame, &app))
            .expect("network tab should render");

        let text = buffer_text(&terminal);
        assert!(text.contains("-60s"));
        assert!(text.contains("Ko/s"));
        assert!(text.contains("59.0 Ko/s"));
    }

    #[test]
    fn pairing_popup_shows_the_server_start_error() {
        let mut app = App::new(1000, Section::Overview, test_snapshot());
        app.handle_key(KeyCode::Char('P'));
        app.record_server_error("port occupé");

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| render(frame, &app)).unwrap();
        let text = buffer_text(&terminal);

        assert!(text.contains("Échec du démarrage : port occupé"));
        assert!(!text.contains("Démarrage du serveur local…"));
        assert!(text.contains("P pour réessayer"));
    }

    #[test]
    fn gauge_label_never_uses_the_bar_colour() {
        let theme = ThemeKind::Default.theme();
        let mut terminal = Terminal::new(TestBackend::new(22, 3)).unwrap();
        terminal
            .draw(|frame| {
                let label = "ABCDEFGH".to_owned();
                render_gauge(frame, frame.area(), theme, "CPU", 0.5, label, theme.ok);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let letters: Vec<_> = buffer
            .content()
            .iter()
            .skip(22)
            .take(22)
            .filter(|cell| "ABCDEFGH".contains(cell.symbol()))
            .collect();
        assert_eq!(letters.len(), 8);
        assert!(letters.iter().all(|cell| cell.fg != theme.ok));
        assert!(letters.iter().any(|cell| cell.fg == Color::Black));
        assert!(letters.iter().any(|cell| cell.fg == theme.text));
    }

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn failed_service(unit: &str) -> ServiceUnit {
        ServiceUnit {
            unit: unit.to_owned(),
            load: "loaded".to_owned(),
            active: "failed".to_owned(),
            sub: "failed".to_owned(),
            description: format!("Service {unit} en échec"),
        }
    }

    #[test]
    fn settings_tab_shows_alert_thresholds_and_shortcuts() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let app = App::new(1000, Section::Settings, test_snapshot());

        terminal
            .draw(|frame| render(frame, &app))
            .expect("settings tab should render");

        let text = buffer_text(&terminal);
        assert!(text.contains("Alertes"));
        assert!(text.contains("Seuil CPU"));
        assert!(text.contains("85 %"));
        assert!(text.contains("Seuil RAM"));
        assert!(text.contains("a : activer"));
        assert!(text.contains("notification de test"));
    }

    #[test]
    fn renders_help_popup_and_zen_mode() {
        for section in [Section::Processes, Section::Settings] {
            let mut app = App::new(1000, section, test_snapshot());
            app.handle_key(KeyCode::Char('z'));
            app.handle_key(KeyCode::Char('?'));
            assert!(app.zen_mode());
            assert!(app.show_help());

            for (width, height) in [(120, 40), (80, 24), (40, 12)] {
                let backend = TestBackend::new(width, height);
                let mut terminal = Terminal::new(backend).expect("test backend");
                terminal
                    .draw(|frame| render(frame, &app))
                    .expect("help popup should render");
            }

            let backend = TestBackend::new(120, 40);
            let mut terminal = Terminal::new(backend).expect("test backend");
            terminal
                .draw(|frame| render(frame, &app))
                .expect("help popup should render");
            let text = buffer_text(&terminal);
            assert!(text.contains("Aide"));
            assert!(text.contains("[ZEN]"));
            assert!(!text.contains("Navigation"));
        }
    }

    fn container_row(
        id: &str,
        name: &str,
        image: &str,
        state: &str,
        status: &str,
        ports: &str,
    ) -> ContainerInfo {
        ContainerInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            image: image.to_owned(),
            state: state.to_owned(),
            status: status.to_owned(),
            ports: ports.to_owned(),
        }
    }

    fn test_app_with_containers() -> App {
        let mut app = App::new(1000, Section::Containers, test_snapshot());
        app.apply_containers(
            RuntimeKind::Docker,
            vec![
                container_row(
                    "a1b2c3d4e5f6",
                    "web",
                    "nginx:latest",
                    "running",
                    "Up 2 hours",
                    "0.0.0.0:8080->80/tcp",
                ),
                container_row(
                    "f1e2d3c4b5a6",
                    "cache",
                    "redis:7",
                    "exited",
                    "Exited (0) 5 minutes ago",
                    "",
                ),
            ],
        );
        app.apply_containers_logs(
            "a1b2c3d4e5f6",
            vec![
                "nginx started".to_owned(),
                "listening on port 80".to_owned(),
            ],
        );
        let _ = app.take_containers_logs_request();
        let _ = app.take_containers_refresh_request();
        app
    }

    #[test]
    fn renders_containers_tab_with_logs_preview() {
        let app = test_app_with_containers();

        for (width, height) in [(120, 40), (80, 24), (40, 12)] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).expect("test backend");
            terminal
                .draw(|frame| render(frame, &app))
                .expect("containers tab should render");
        }

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        terminal
            .draw(|frame| render(frame, &app))
            .expect("containers tab should render");
        let text = buffer_text(&terminal);
        assert!(text.contains("Docker"));
        assert!(text.contains("1 actif"));
        assert!(text.contains("web"));
        assert!(text.contains("nginx:latest"));
        assert!(text.contains("Up 2 hours"));
        assert!(text.contains("nginx started"));
    }

    #[test]
    fn renders_containers_tab_without_runtime() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let mut app = App::new(1000, Section::Containers, test_snapshot());
        app.record_containers_error("ni docker ni podman détecté");

        terminal
            .draw(|frame| render(frame, &app))
            .expect("containers tab should render without a runtime");

        let text = buffer_text(&terminal);
        assert!(text.contains("moteur indisponible"));
        assert!(text.contains("Liste des conteneurs indisponible"));
    }

    #[test]
    fn renders_containers_tab_loading() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let app = App::new(1000, Section::Containers, test_snapshot());

        terminal
            .draw(|frame| render(frame, &app))
            .expect("containers tab should render while loading");

        assert!(buffer_text(&terminal).contains("Chargement des conteneurs"));
    }

    #[test]
    fn container_rows_use_readable_text_color() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let mut app = test_app_with_containers();
        // Move the selection away so `web` is rendered with its base style,
        // not the selection highlight.
        app.handle_key(KeyCode::Char('j'));
        terminal
            .draw(|frame| render(frame, &app))
            .expect("containers tab should render");

        // The whole row (name and every other cell) must stay in the bright
        // theme text color, whatever the container state.
        let theme = app.theme();
        let buffer = terminal.backend().buffer();
        let width = buffer.area.width as usize;
        let cells = buffer.content();
        let text_at = |index: usize| cells[index].fg;

        let mut found_name = false;
        let mut found_id = false;
        for (index, cell) in cells.iter().enumerate() {
            let x = index % width;
            if x + 2 < width
                && cell.symbol() == "w"
                && cells[index + 1].symbol() == "e"
                && cells[index + 2].symbol() == "b"
            {
                assert_eq!(text_at(index), theme.text);
                assert_eq!(text_at(index + 1), theme.text);
                assert_eq!(text_at(index + 2), theme.text);
                found_name = true;
            }
            if x + 3 < width
                && cell.symbol() == "a"
                && cells[index + 1].symbol() == "1"
                && cells[index + 2].symbol() == "b"
                && cells[index + 3].symbol() == "2"
            {
                assert_eq!(text_at(index), theme.text);
                assert_eq!(text_at(index + 3), theme.text);
                found_id = true;
            }
        }
        assert!(found_name, "the web container row should be rendered");
        assert!(found_id, "the web container ID should be rendered");
    }

    #[test]
    fn renders_container_stop_confirmation() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        let mut app = test_app_with_containers();
        app.handle_key(KeyCode::Char('s'));

        terminal
            .draw(|frame| render(frame, &app))
            .expect("confirmation popup should render");

        let text = buffer_text(&terminal);
        assert!(text.contains("Arrêter"));
        assert!(text.contains("web"));
    }

    #[test]
    fn header_shows_active_alert_banner() {
        let mut app = App::new(1000, Section::Overview, test_snapshot());
        app.apply_services(vec![ServiceUnit {
            unit: "ok.service".to_owned(),
            load: "loaded".to_owned(),
            active: "active".to_owned(),
            sub: "running".to_owned(),
            description: "Service sain".to_owned(),
        }]);
        app.apply_services(vec![failed_service("broken.service")]);
        assert!(!app.active_alerts().is_empty());

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).expect("test backend");
        terminal
            .draw(|frame| render(frame, &app))
            .expect("overview should render with an active alert");

        assert!(buffer_text(&terminal).contains("ALERTE"));
    }
}
