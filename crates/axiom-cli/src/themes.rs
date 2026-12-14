use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone)]
pub struct Theme {
    pub name: String,
    pub bg: Color,
    pub panel: Color,
    pub border: Color,
    pub accent: Color,
    pub accent2: Color,
    pub text: Color,
    pub muted: Color,
    pub user: Color,
    pub tool: Color,
    pub success: Color,
    pub warn: Color,
    pub error: Color,
    pub code_bg: Color,
}

impl Theme {
    pub fn get(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "ash" => Self {
                name: "ash".into(),
                bg: Color::Rgb(18, 19, 22),
                panel: Color::Rgb(27, 29, 34),
                border: Color::Rgb(63, 68, 78),
                accent: Color::Rgb(139, 180, 255),
                accent2: Color::Rgb(94, 200, 255),
                text: Color::Rgb(226, 232, 240),
                muted: Color::Rgb(138, 148, 164),
                user: Color::Rgb(139, 180, 255),
                tool: Color::Rgb(94, 200, 255),
                success: Color::Rgb(74, 222, 158),
                warn: Color::Rgb(251, 191, 36),
                error: Color::Rgb(248, 113, 113),
                code_bg: Color::Rgb(24, 26, 31),
            },
            "mono" => Self {
                name: "mono".into(),
                bg: Color::Reset,
                panel: Color::Reset,
                border: Color::DarkGray,
                accent: Color::White,
                accent2: Color::Gray,
                text: Color::White,
                muted: Color::DarkGray,
                user: Color::White,
                tool: Color::Gray,
                success: Color::White,
                warn: Color::Gray,
                error: Color::White,
                code_bg: Color::Reset,
            },
            "high_contrast" => Self {
                name: "high_contrast".into(),
                bg: Color::Black,
                panel: Color::Black,
                border: Color::White,
                accent: Color::Yellow,
                accent2: Color::Cyan,
                text: Color::White,
                muted: Color::Rgb(200, 200, 200),
                user: Color::Yellow,
                tool: Color::Cyan,
                success: Color::Green,
                warn: Color::Yellow,
                error: Color::Red,
                code_bg: Color::Black,
            },
            "none" | "plain" => Self::none(),
            _ => Self::ember(),
        }
    }

    pub fn ember() -> Self {
        Self {
            name: "ember".into(),
            bg: Color::Rgb(16, 14, 12),
            panel: Color::Rgb(26, 22, 19),
            border: Color::Rgb(74, 57, 45),
            accent: Color::Rgb(255, 107, 71),
            accent2: Color::Rgb(255, 183, 71),
            text: Color::Rgb(238, 231, 220),
            muted: Color::Rgb(151, 138, 124),
            user: Color::Rgb(255, 183, 71),
            tool: Color::Rgb(255, 140, 66),
            success: Color::Rgb(110, 231, 168),
            warn: Color::Rgb(251, 191, 36),
            error: Color::Rgb(252, 116, 116),
            code_bg: Color::Rgb(22, 19, 16),
        }
    }

    fn none() -> Self {
        Self {
            name: "none".into(),
            bg: Color::Reset,
            panel: Color::Reset,
            border: Color::Reset,
            accent: Color::Reset,
            accent2: Color::Reset,
            text: Color::Reset,
            muted: Color::Reset,
            user: Color::Reset,
            tool: Color::Reset,
            success: Color::Reset,
            warn: Color::Reset,
            error: Color::Reset,
            code_bg: Color::Reset,
        }
    }

    pub fn bold(&self, c: Color) -> Style {
        Style::default().fg(c).add_modifier(Modifier::BOLD)
    }
    pub fn fg(&self, c: Color) -> Style {
        Style::default().fg(c)
    }
    pub fn dim(&self) -> Style {
        Style::default().fg(self.muted)
    }
}

pub fn theme_names() -> Vec<&'static str> {
    vec!["ember", "ash", "mono", "high_contrast", "none"]
}

pub fn ansi(theme_name: &str, code: &str, text: &str) -> String {
    if theme_name == "none" {
        return text.to_string();
    }
    format!("\x1b[{}m{}\x1b[0m", code, text)
}
