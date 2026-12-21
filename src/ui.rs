use std::path::Path;

use chrono::{DateTime, Local};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Cell, Clear, Paragraph, Row, Table};

use crate::app::{App, Message, Mode, home_dir};
use crate::entry::{Entry, EntryKind, format_size};
use crate::ops::DeleteKind;
use crate::panel::Panel;

const ACCENT: Color = Color::Cyan;
const MARK: Color = Color::Yellow;

pub fn render(frame: &mut Frame, app: &mut App) {
    let [panels_area, status_area] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());
    let panel_areas: [Rect; 2] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .areas(panels_area);

    let active = app.active;
    for (i, (panel, area)) in app.panels.iter_mut().zip(panel_areas).enumerate() {
        render_panel(frame, panel, area, i == active);
    }
    render_status(frame, app, status_area);
    if app.mode == Mode::Confirm {
        render_delete_dialog(frame, app, panels_area);
    }
}

/// Centered confirmation dialog for a recursive delete.
fn render_delete_dialog(frame: &mut Frame, app: &App, area: Rect) {
    const MAX_LISTED: usize = 8;
    let targets = &app.pending_delete;
    let recursive: Vec<&str> = targets
        .iter()
        .filter(|t| t.kind == DeleteKind::Recursive)
        .map(|t| t.name.as_str())
        .collect();

    let warn = Style::new().fg(Color::Red).bold();
    let mut lines = vec![Line::from(if recursive.len() == 1 {
        "This directory is not empty:".to_string()
    } else {
        format!("{} directories are not empty:", recursive.len())
    })];
    for name in recursive.iter().take(MAX_LISTED) {
        lines.push(Line::styled(
            format!("  {name}/"),
            Style::new().fg(Color::Blue).bold(),
        ));
    }
    if recursive.len() > MAX_LISTED {
        lines.push(Line::from(format!(
            "  … and {} more",
            recursive.len() - MAX_LISTED
        )));
    }
    lines.push(Line::from(""));
    let others = targets.len() - recursive.len();
    let what = if others > 0 {
        format!("Delete them recursively, and {others} other item(s)?")
    } else if recursive.len() == 1 {
        "Delete it and everything in it?".to_string()
    } else {
        "Delete them and everything in them?".to_string()
    };
    lines.push(Line::styled(what, warn));
    lines.push(Line::from(""));
    lines.push(
        Line::from(vec![
            Span::styled("[y]", Style::new().fg(MARK).bold()),
            Span::raw(" Yes    "),
            Span::styled("[n]", Style::new().fg(MARK).bold()),
            Span::raw(" No"),
        ])
        .centered(),
    );

    let content_width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let width = (content_width + 4).clamp(30, area.width);
    let height = (lines.len() as u16 + 2).min(area.height);
    let [popup] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(popup);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::Red))
        .title(Line::styled(" Delete ", warn).centered())
        .padding(ratatui::widgets::Padding::horizontal(1));
    frame.render_widget(Clear, popup);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

fn render_panel(frame: &mut Frame, panel: &mut Panel, area: Rect, active: bool) {
    let [header_area, list_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);

    // Current directory header above the panel.
    let path = shorten_path(&display_path(&panel.cwd), header_area.width as usize);
    let header_style = if active {
        Style::new().fg(Color::Black).bg(ACCENT).bold()
    } else {
        Style::new().fg(Color::Gray).bg(Color::DarkGray)
    };
    frame.render_widget(
        Paragraph::new(format!(" {path}")).style(header_style),
        header_area,
    );

    let border_style = if active {
        Style::new().fg(ACCENT)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border_style);

    // Visible rows = height - 2 borders - 1 column header.
    panel.page_size = list_area.height.saturating_sub(3) as usize;

    let rows = panel
        .entries
        .iter()
        .map(|e| entry_row(e, panel.is_marked(e)));
    let highlight = if active {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new().bg(Color::DarkGray)
    };
    let table = Table::new(
        rows,
        [
            Constraint::Fill(1),
            Constraint::Length(7),
            Constraint::Length(16),
        ],
    )
    .header(Row::new(["Name", "Size", "Modified"]).style(Style::new().fg(ACCENT).bold()))
    .block(block)
    .column_spacing(1)
    .row_highlight_style(highlight);

    frame.render_stateful_widget(table, list_area, &mut panel.state);
}

fn entry_row(entry: &Entry, marked: bool) -> Row<'_> {
    let (name, style) = match entry.kind {
        EntryKind::Parent => ("/..".to_string(), Style::new().fg(Color::Blue).bold()),
        EntryKind::Dir => (
            format!("/{}", entry.name),
            Style::new().fg(Color::Blue).bold(),
        ),
        EntryKind::Symlink { to_dir: true } => {
            (format!("~{}", entry.name), Style::new().fg(Color::Cyan))
        }
        EntryKind::Symlink { to_dir: false } => {
            (format!("@{}", entry.name), Style::new().fg(Color::Cyan))
        }
        EntryKind::File => (format!(" {}", entry.name), Style::new()),
        EntryKind::Other => (format!("?{}", entry.name), Style::new().fg(Color::Magenta)),
    };
    let size = match entry.kind {
        EntryKind::Parent => "UP".to_string(),
        _ if entry.is_dir() => "DIR".to_string(),
        _ => format_size(entry.size),
    };
    let modified = entry
        .modified
        .map(|t| {
            DateTime::<Local>::from(t)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    // Marked entries get a leading `*` and a distinct colour.
    let (name, style) = if marked {
        (format!("*{name}"), Style::new().fg(MARK).bold())
    } else {
        (format!(" {name}"), style)
    };
    Row::new([
        Cell::from(name),
        Cell::from(Line::from(size).right_aligned()),
        Cell::from(modified),
    ])
    .style(style)
}

fn render_status(frame: &mut Frame, app: &App, area: Rect) {
    if app.mode == Mode::Command {
        let line = format!(":{}", app.cmdline.text());
        let before = Span::raw(app.cmdline.before_cursor()).width() as u16 + 1;
        let cursor_x = area.x + before.min(area.width.saturating_sub(1));
        frame.render_widget(Paragraph::new(line), area);
        frame.set_cursor_position(Position::new(cursor_x, area.y));
        return;
    }

    let panel = app.active_panel();
    let mode = match app.mode {
        Mode::Confirm => Span::styled(
            " CONFIRM ",
            Style::new().fg(Color::Black).bg(Color::Red).bold(),
        ),
        _ => Span::styled(" NORMAL ", Style::new().fg(Color::Black).bg(ACCENT).bold()),
    };

    let middle = match &app.message {
        Some(Message::Error(msg)) => Span::styled(format!(" {msg}"), Style::new().fg(Color::Red)),
        Some(Message::Info(msg)) => Span::styled(format!(" {msg}"), Style::new().fg(Color::Green)),
        None => match panel.selected() {
            Some(e) if e.kind == EntryKind::File => {
                Span::raw(format!(" {}  {}", e.name, format_size(e.size)))
            }
            Some(e) => Span::raw(format!(" {}", e.name)),
            None => Span::raw(" (empty)"),
        },
    };

    let mut right = String::new();
    if panel.marked_count() > 0 {
        let size: u64 = panel
            .marked_entries()
            .filter(|e| e.kind == EntryKind::File)
            .map(|e| e.size)
            .sum();
        right.push_str(&format!(
            "{} marked ({})  ",
            panel.marked_count(),
            format_size(size)
        ));
    }
    if panel.show_hidden {
        right.push_str("[hidden] ");
    }
    let count = panel.entries.len();
    let pos = if count == 0 {
        0
    } else {
        panel.selected_index() + 1
    };
    right.push_str(&format!("{pos}/{count} "));

    let [left_area, right_area] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(right.chars().count() as u16),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(Line::from(vec![mode, middle])), left_area);
    frame.render_widget(Paragraph::new(right).right_aligned(), right_area);
}

/// Show the path with the home directory replaced by `~`.
fn display_path(path: &Path) -> String {
    if let Some(home) = home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

/// Fit `path` into `width` columns (minus the leading space) by cutting from the left.
fn shorten_path(path: &str, width: usize) -> String {
    let max = width.saturating_sub(1);
    let len = path.chars().count();
    if len <= max {
        return path.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let keep = max - 1;
    let tail: String = path.chars().skip(len - keep).collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorten() {
        assert_eq!(shorten_path("/usr/lib", 20), "/usr/lib");
        assert_eq!(shorten_path("/usr/local/share", 9), "…l/share");
        assert_eq!(shorten_path("/abc", 1), "");
    }
}
