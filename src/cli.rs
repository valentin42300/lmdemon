use clap::{Parser, ValueEnum};

use crate::{
    app::Section,
    config::{MAX_REFRESH_MS, MIN_REFRESH_MS},
};

#[derive(Debug, Clone, Parser)]
#[command(
    name = "lmdemon",
    version,
    about = "Tableau de bord de monitoring système en temps réel"
)]
pub struct Cli {
    /// Intervalle de rafraîchissement en millisecondes (250-5000, sinon config)
    #[arg(
        long,
        value_parser = clap::value_parser!(u64).range(MIN_REFRESH_MS..=MAX_REFRESH_MS)
    )]
    pub refresh_ms: Option<u64>,

    /// Section ouverte au démarrage
    #[arg(long, value_enum, default_value = "overview")]
    pub tab: Tab,

    /// Démarre le serveur HTTP/WebSocket pour l'application mobile compagnon
    #[arg(long)]
    pub serve: bool,

    /// Port d'écoute du serveur local
    #[arg(long, default_value_t = 8765)]
    pub port: u16,

    /// Lance uniquement le serveur, sans interface TUI
    #[arg(long)]
    pub headless: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Tab {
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

impl Tab {
    pub const fn section(self) -> Section {
        match self {
            Self::Overview => Section::Overview,
            Self::Performance => Section::Performance,
            Self::Logs => Section::Logs,
            Self::Processes => Section::Processes,
            Self::Services => Section::Services,
            Self::Ports => Section::Ports,
            Self::Containers => Section::Containers,
            Self::Network => Section::Network,
            Self::Settings => Section::Settings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults() {
        let cli = Cli::try_parse_from(["lmdemon"]).expect("defaults should parse");
        assert_eq!(cli.refresh_ms, None);
        assert_eq!(cli.tab, Tab::Overview);
        assert!(!cli.serve);
        assert!(!cli.headless);
        assert_eq!(cli.port, 8765);
    }

    #[test]
    fn parses_server_options() {
        let cli = Cli::try_parse_from(["lmdemon", "--serve", "--port", "9000", "--headless"])
            .expect("server options should parse");
        assert!(cli.serve);
        assert!(cli.headless);
        assert_eq!(cli.port, 9000);
    }

    #[test]
    fn parses_explicit_options() {
        let cli = Cli::try_parse_from(["lmdemon", "--refresh-ms", "500", "--tab", "logs"])
            .expect("options should parse");
        assert_eq!(cli.refresh_ms, Some(500));
        assert_eq!(cli.tab, Tab::Logs);
    }

    #[test]
    fn parses_services_tab() {
        let cli = Cli::try_parse_from(["lmdemon", "--tab", "services"])
            .expect("services tab should parse");
        assert_eq!(cli.tab.section(), Section::Services);
    }

    #[test]
    fn parses_ports_tab() {
        let cli =
            Cli::try_parse_from(["lmdemon", "--tab", "ports"]).expect("ports tab should parse");
        assert_eq!(cli.tab.section(), Section::Ports);
    }

    #[test]
    fn parses_containers_tab() {
        let cli = Cli::try_parse_from(["lmdemon", "--tab", "containers"])
            .expect("containers tab should parse");
        assert_eq!(cli.tab.section(), Section::Containers);
    }

    #[test]
    fn rejects_out_of_range_refresh_interval() {
        assert!(Cli::try_parse_from(["lmdemon", "--refresh-ms", "100"]).is_err());
        assert!(Cli::try_parse_from(["lmdemon", "--refresh-ms", "9999"]).is_err());
    }
}
