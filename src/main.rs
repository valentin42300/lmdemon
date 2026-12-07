mod alerts;
mod app;
mod cli;
mod config;
mod containers;
mod ports;
mod server;
mod services;
mod system;
mod theme;
mod ui;

use std::{
    io,
    sync::mpsc::{self, TryRecvError},
};

use app::App;
use clap::Parser;
use cli::Cli;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use ratatui::DefaultTerminal;
use system::SystemMonitor;
use uuid::Uuid;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let (mut saved_config, config_status) = config::load();

    // Reuse the persisted token so the mobile pairing URL survives restarts.
    let (token, token_generated) = match saved_config.server_token {
        Some(token) => (token, false),
        None => {
            let token = Uuid::new_v4();
            saved_config.server_token = Some(token);
            (token, true)
        }
    };
    let token_save = token_generated.then(|| config::save(&saved_config));

    let mut monitor = SystemMonitor::new()?;
    let initial_section = cli.tab.section();
    let refresh_ms = cli.refresh_ms.unwrap_or(saved_config.refresh_ms);
    let mut app = App::with_theme(
        refresh_ms,
        saved_config.theme,
        initial_section,
        monitor.snapshot().clone(),
        saved_config.alerts,
    );
    app.log_config_status(config_status);
    app.set_server_token(token);
    app.set_server_port(cli.port);
    app.set_deck_shortcuts(saved_config.deck_shortcuts.clone());
    if let Some(result) = token_save {
        match result {
            Ok(path) => app.record_config_saved(&path),
            Err(error) => app.record_config_error(&error),
        }
    }

    let mut server_logs = None;
    if cli.serve || cli.headless {
        let (sender, receiver) = mpsc::channel();
        match server::spawn(cli.port, token, &saved_config, sender) {
            Ok(info) => {
                if cli.headless {
                    server::print_pairing(&info);
                }
                app.set_server_info(info);
                server_logs = Some(receiver);
            }
            Err(error) => {
                app.record_server_error(&error);
                if cli.headless {
                    return Err(error.into());
                }
            }
        }
    }

    if cli.headless {
        return match server_logs {
            Some(receiver) => run_headless(receiver),
            None => Err("le serveur n'a pas pu démarrer".into()),
        };
    }

    let mut terminal = ratatui::init();

    // Restaure la souris et le terminal même en cas de panique, pour ne jamais
    // laisser le terminal rempli de caractères parasites à la fermeture.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        ratatui::restore();
        default_hook(info);
    }));

    if let Err(error) = execute!(io::stdout(), EnableMouseCapture) {
        ratatui::restore();
        return Err(error.into());
    }

    let result = run(&mut terminal, &mut monitor, app, server_logs);
    // Désactive la capture souris avant de restaurer le terminal, même si
    // `run` a échoué.
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result?;

    Ok(())
}

fn run(
    terminal: &mut DefaultTerminal,
    monitor: &mut SystemMonitor,
    mut app: App,
    mut server_logs: Option<mpsc::Receiver<server::ServerLog>>,
) -> io::Result<()> {
    loop {
        if app.should_quit() {
            break;
        }

        if let Some(receiver) = server_logs.as_ref() {
            let mut disconnected = false;
            loop {
                match receiver.try_recv() {
                    Ok(log) => app.record_server_log(&log),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                server_logs = None;
            }
        }

        if app.take_config_dirty() {
            persist_config(&mut app);
        }

        // `systemctl`/`journalctl` run here, never from the pure `App` state.
        if app.take_services_refresh_request() {
            match services::fetch_services() {
                Ok(units) => app.apply_services(units),
                Err(error) => app.record_services_error(&error),
            }
        }

        if let Some(unit) = app.take_services_journal_request() {
            match services::fetch_journal(&unit, services::JOURNAL_LINES) {
                Ok(lines) => app.apply_services_journal(&unit, lines),
                Err(error) => app.record_services_journal_error(&unit, &error),
            }
        }

        if app.take_ports_refresh_request() {
            match ports::fetch_sockets() {
                Ok(sockets) => app.apply_ports(sockets),
                Err(error) => app.record_ports_error(&error),
            }
        }

        // `docker/podman ps`, `logs` and lifecycle actions run here, never
        // from the pure `App` state.
        if app.take_containers_refresh_request() {
            match containers::fetch_containers() {
                Ok((runtime, list)) => app.apply_containers(runtime, list),
                Err(error) => app.record_containers_error(&error),
            }
        }

        if let Some(id) = app.take_containers_logs_request()
            && let Some(runtime) = app.containers_runtime()
        {
            match containers::fetch_logs(runtime, &id) {
                Ok(lines) => app.apply_containers_logs(&id, lines),
                Err(error) => app.record_containers_logs_error(&id, &error),
            }
        }

        if let Some(action) = app.take_container_action_request() {
            if let Some(runtime) = app.containers_runtime() {
                let result = match action.kind {
                    app::ContainerActionKind::Start => {
                        containers::start_container(runtime, &action.target.id)
                    }
                    app::ContainerActionKind::Stop => {
                        containers::stop_container(runtime, &action.target.id)
                    }
                    app::ContainerActionKind::Restart => {
                        containers::restart_container(runtime, &action.target.id)
                    }
                };
                app.record_container_action_result(&action, result);
            }
            app.request_containers_refresh();
        }

        // On-demand LAN server for the `P` pairing pop-up: start it on
        // first use even when lmdemon was launched without `--serve`.
        if app.take_server_start_request() && app.server_info().is_none() {
            let port = app.server_port();
            match app.server_token_value() {
                Some(token) => {
                    let config = app.config();
                    let (sender, receiver) = mpsc::channel();
                    match server::spawn(port, token, &config, sender) {
                        Ok(info) => {
                            app.set_server_info(info);
                            server_logs = Some(receiver);
                        }
                        Err(error) => app.record_server_error(&error),
                    }
                }
                None => app.record_server_error("jeton serveur manquant"),
            }
        }

        if app.alert_services_check_due() {
            match services::fetch_services() {
                Ok(units) => app.observe_alert_services(&units),
                Err(_) => app.skip_alert_services_check(),
            }
        }

        for message in app.take_alert_notifications() {
            alerts::notify_desktop(&message);
        }

        if let Some(target) = app.take_kill_request() {
            let result = monitor.terminate_process(target.pid);
            app.record_kill_result(&target, result);

            let snapshot = monitor.refresh();
            app.apply_snapshot(snapshot);
        }

        if app.should_refresh() {
            let snapshot = monitor.refresh();
            app.apply_snapshot(snapshot);
        }

        terminal.draw(|frame| ui::render(frame, &app))?;

        let timeout = app.time_until_refresh();
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    app.handle_key(key.code);
                }
                Event::Mouse(mouse) => {
                    app.handle_mouse(mouse);
                }
                _ => {}
            }
        }
    }

    Ok(())
}

fn run_headless(
    receiver: mpsc::Receiver<server::ServerLog>,
) -> Result<(), Box<dyn std::error::Error>> {
    println!("Serveur lmdemon en mode headless — Ctrl+C pour arrêter.");
    loop {
        match receiver.recv() {
            Ok(log) if log.error => eprintln!("[SERVEUR] {}", log.message),
            Ok(log) => println!("[SERVEUR] {}", log.message),
            Err(_) => break,
        }
    }

    Ok(())
}

fn persist_config(app: &mut App) {
    let preferences = app.config();
    match config::save(&preferences) {
        Ok(path) => app.record_config_saved(&path),
        Err(error) => app.record_config_error(&error),
    }
}
