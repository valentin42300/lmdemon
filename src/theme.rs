use ratatui::style::Color;
use serde::{Deserialize, Serialize};

/// Colour palette applied to the whole interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Borders of the focused/active panel.
    pub border_active: Color,
    /// Borders of the other panels.
    pub border_inactive: Color,
    /// Main text.
    pub text: Color,
    /// Secondary text and hints.
    pub dim: Color,
    /// Selected row/menu entry background.
    pub selection: Color,
    /// Text drawn on top of the selection background.
    pub selection_text: Color,
    /// Titles, headings and highlights.
    pub accent: Color,
    /// Healthy state.
    pub ok: Color,
    /// Warning state.
    pub warning: Color,
    /// Critical state.
    pub critical: Color,
}

/// Available colour themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    #[default]
    Default,
    CatppuccinMocha,
    Nord,
    Dracula,
    Matrix,
}

impl ThemeKind {
    #[cfg(test)]
    pub const ALL: [Self; 5] = [
        Self::Default,
        Self::CatppuccinMocha,
        Self::Nord,
        Self::Dracula,
        Self::Matrix,
    ];

    pub const fn next(self) -> Self {
        match self {
            Self::Default => Self::CatppuccinMocha,
            Self::CatppuccinMocha => Self::Nord,
            Self::Nord => Self::Dracula,
            Self::Dracula => Self::Matrix,
            Self::Matrix => Self::Default,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Default => Self::Matrix,
            Self::CatppuccinMocha => Self::Default,
            Self::Nord => Self::CatppuccinMocha,
            Self::Dracula => Self::Nord,
            Self::Matrix => Self::Dracula,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "Défaut",
            Self::CatppuccinMocha => "Catppuccin Mocha",
            Self::Nord => "Nord",
            Self::Dracula => "Dracula",
            Self::Matrix => "Matrix",
        }
    }

    pub const fn theme(self) -> Theme {
        match self {
            Self::Default => Theme {
                border_active: Color::Cyan,
                border_inactive: Color::DarkGray,
                text: Color::Reset,
                dim: Color::DarkGray,
                selection: Color::Cyan,
                selection_text: Color::Black,
                accent: Color::Cyan,
                ok: Color::Green,
                warning: Color::Yellow,
                critical: Color::Red,
            },
            Self::CatppuccinMocha => Theme {
                border_active: Color::Rgb(137, 180, 250),
                border_inactive: Color::Rgb(69, 71, 90),
                text: Color::Rgb(205, 214, 244),
                dim: Color::Rgb(127, 132, 156),
                selection: Color::Rgb(203, 166, 247),
                selection_text: Color::Black,
                accent: Color::Rgb(245, 194, 231),
                ok: Color::Rgb(166, 227, 161),
                warning: Color::Rgb(249, 226, 175),
                critical: Color::Rgb(243, 139, 168),
            },
            Self::Nord => Theme {
                border_active: Color::Rgb(136, 192, 208),
                border_inactive: Color::Rgb(76, 86, 106),
                text: Color::Rgb(216, 222, 233),
                dim: Color::Rgb(97, 110, 136),
                selection: Color::Rgb(94, 129, 172),
                selection_text: Color::Black,
                accent: Color::Rgb(129, 161, 193),
                ok: Color::Rgb(163, 190, 140),
                warning: Color::Rgb(235, 203, 139),
                critical: Color::Rgb(191, 97, 106),
            },
            Self::Dracula => Theme {
                border_active: Color::Rgb(189, 147, 249),
                border_inactive: Color::Rgb(68, 71, 90),
                text: Color::Rgb(248, 248, 242),
                dim: Color::Rgb(98, 114, 164),
                selection: Color::Rgb(255, 121, 198),
                selection_text: Color::Black,
                accent: Color::Rgb(139, 233, 253),
                ok: Color::Rgb(80, 250, 123),
                warning: Color::Rgb(241, 250, 140),
                critical: Color::Rgb(255, 85, 85),
            },
            Self::Matrix => Theme {
                border_active: Color::Rgb(57, 255, 20),
                border_inactive: Color::Rgb(30, 70, 32),
                text: Color::Rgb(182, 255, 182),
                dim: Color::Rgb(63, 122, 63),
                selection: Color::Rgb(57, 255, 20),
                selection_text: Color::Black,
                accent: Color::Rgb(124, 252, 0),
                ok: Color::Rgb(57, 255, 20),
                warning: Color::Rgb(212, 255, 63),
                critical: Color::Rgb(255, 59, 59),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_cycles_through_every_theme() {
        let mut kind = ThemeKind::Default;
        let mut visited = Vec::new();

        for _ in 0..ThemeKind::ALL.len() {
            visited.push(kind);
            kind = kind.next();
        }

        assert_eq!(kind, ThemeKind::Default);
        assert_eq!(visited, ThemeKind::ALL);
    }

    #[test]
    fn prev_is_the_inverse_of_next() {
        for kind in ThemeKind::ALL {
            assert_eq!(kind.next().prev(), kind);
            assert_eq!(kind.prev().next(), kind);
        }
    }

    #[test]
    fn every_theme_has_a_readable_name() {
        for kind in ThemeKind::ALL {
            assert!(!kind.name().is_empty());
        }
    }

    #[test]
    fn serializes_to_kebab_case() {
        #[derive(serde::Serialize)]
        struct Wrapper {
            theme: ThemeKind,
        }

        let contents = toml::to_string(&Wrapper {
            theme: ThemeKind::CatppuccinMocha,
        })
        .expect("theme should serialize");
        assert_eq!(contents.trim(), "theme = \"catppuccin-mocha\"");
    }
}
