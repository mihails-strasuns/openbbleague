//! Terminal rendering: colours, tables, value formatting.

use bbgit_core::Role;
use comfy_table::{Attribute, Cell, CellAlignment, Color, ContentArrangement, Table, presets};
use owo_colors::OwoColorize;

/// Output settings for one session.
#[derive(Clone, Copy, Debug)]
pub struct Out {
    pub color: bool,
}

impl Out {
    pub fn table(&self, headers: &[&str]) -> Table {
        let mut table = Table::new();
        table.load_style(presets::UTF8_FULL_CONDENSED);
        table.set_content_arrangement(ContentArrangement::Dynamic);
        if self.color {
            table.enforce_styling();
        } else {
            table.force_no_tty();
        }
        table.set_header(headers.iter().map(|h| self.header_cell(h)));
        table
    }

    fn header_cell(&self, text: &str) -> Cell {
        if self.color {
            Cell::new(text).add_attribute(Attribute::Bold)
        } else {
            Cell::new(text)
        }
    }

    /// A table cell with an optional colour (ignored when colours are off).
    pub fn cell(&self, text: impl ToString, color: Option<Color>) -> Cell {
        match (self.color, color) {
            (true, Some(c)) => Cell::new(text).fg(c),
            _ => Cell::new(text),
        }
    }

    pub fn role_color(role: Role) -> Color {
        match role {
            Role::SiteAdmin => Color::Magenta,
            Role::Commissioner => Color::Yellow,
            Role::Coach => Color::Cyan,
            Role::Observer => Color::DarkGrey,
            Role::Server => Color::Green,
        }
    }

    pub fn role_cell(&self, role: Role) -> Cell {
        self.cell(role, Some(Self::role_color(role)))
    }

    /// A role name, coloured.
    pub fn role(&self, role: Role) -> String {
        if !self.color {
            return role.to_string();
        }
        match role {
            Role::SiteAdmin => role.magenta().bold().to_string(),
            Role::Commissioner => role.yellow().bold().to_string(),
            Role::Coach => role.cyan().bold().to_string(),
            Role::Observer => role.bright_black().to_string(),
            Role::Server => role.green().to_string(),
        }
    }

    pub fn bold(&self, s: &str) -> String {
        if self.color {
            s.bold().to_string()
        } else {
            s.to_owned()
        }
    }

    pub fn dim(&self, s: &str) -> String {
        if self.color {
            s.bright_black().to_string()
        } else {
            s.to_owned()
        }
    }

    pub fn ok(&self, s: &str) -> String {
        if self.color {
            format!("{} {s}", "✔".green())
        } else {
            format!("✔ {s}")
        }
    }

    pub fn error(&self, s: &str) -> String {
        if self.color {
            format!("{} {s}", "error:".red().bold())
        } else {
            format!("error: {s}")
        }
    }

    pub fn warning(&self, s: &str) -> String {
        if self.color {
            format!("{} {s}", "⚠ warning:".yellow().bold())
        } else {
            format!("⚠ warning: {s}")
        }
    }

    /// A word for something settled, e.g. a complete result.
    pub fn ok_word(&self, s: &str) -> String {
        if self.color {
            s.green().to_string()
        } else {
            s.to_owned()
        }
    }

    /// A word for something waiting on someone, e.g. a pending result.
    pub fn warning_word(&self, s: &str) -> String {
        if self.color {
            s.yellow().to_string()
        } else {
            s.to_owned()
        }
    }

    pub fn highlight(&self, s: &str) -> String {
        if self.color {
            s.magenta().to_string()
        } else {
            s.to_owned()
        }
    }

    /// Right-align the given columns (numbers and money).
    pub fn align_right(table: &mut Table, columns: &[usize]) {
        for &i in columns {
            if let Some(c) = table.column_mut(i) {
                c.set_cell_alignment(CellAlignment::Right);
            }
        }
    }

    pub fn print(&self, table: &Table) {
        println!("{table}");
    }
}

/// A stored timestamp (`2026-12-12T07:25:49.330Z`) to the minute: `2026-12-12 07:25`.
pub fn when(ts: &str) -> String {
    match (ts.get(..10), ts.get(11..16)) {
        (Some(d), Some(t)) if ts.as_bytes().get(10) == Some(&b'T') => format!("{d} {t}"),
        _ => ts.to_owned(),
    }
}

/// The date of a stored timestamp: `2026-12-12`.
pub fn date(ts: &str) -> &str {
    ts.get(..10).unwrap_or(ts)
}

/// A target-number characteristic: 3 -> "3+", missing -> "-".
pub fn target(value: Option<u8>) -> String {
    value.map(|v| format!("{v}+")).unwrap_or_else(|| "-".into())
}
