use std::path::Path;

use chrono::{DateTime, Local};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Cell, Clear, Paragraph, Row, Table};

use crate::app::{App, Message, Mode, home_dir};
use crate::dialog::{Confirm, DetailsView, Dialog, FIELD_LABELS, HelpView, Pending, RenameDialog};
use crate::entry::{Entry, EntryKind, format_size};
use crate::job::CopyJob;
use crate::ops::DeleteKind;
use crate::panel::Panel;
use crate::rename::Status;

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
    let verb = app.job.as_ref().map_or("Copy", |j| j.kind.verb());
    match &mut app.dialog {
        Some(Dialog::Confirm(c)) => {
            let source_dir = app.panels[app.active].cwd.clone();
            render_confirm(frame, c, &source_dir, panels_area);
        }
        Some(Dialog::RenameMany(d)) => render_rename_many(frame, d, panels_area),
        Some(Dialog::Help(h)) => {
            render_help(frame, h, &app.commands, &app.key_bindings, panels_area)
        }
        Some(Dialog::Details(d)) => render_details(frame, d, panels_area),
        Some(Dialog::CopyConflicts { conflicts, target }) => {
            render_copy_conflicts(frame, verb, conflicts, target, panels_area)
        }
        None => {}
    }
}

/// A `width` × `height` rectangle centered in `area`.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [popup] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(Flex::Center)
        .areas(popup);
    popup
}

/// OK/Cancel dialog for `:cp`, `:mv`, `:rm` and their shortcuts.
fn render_confirm(frame: &mut Frame, c: &Confirm, source_dir: &Path, area: Rect) {
    const MAX_LISTED: usize = 8;
    let warn = Style::new().fg(Color::Red).bold();
    let label = Style::new().fg(Color::DarkGray);
    let (color, target, recursive) = match &c.pending {
        Pending::Job {
            target, new_name, ..
        } => (
            ACCENT,
            Some(match new_name {
                Some(name) => target.join(name),
                None => target.clone(),
            }),
            Vec::new(),
        ),
        Pending::Rename { to, .. } => (ACCENT, Some(to.clone()), Vec::new()),
        Pending::Delete(targets) => (
            Color::Red,
            None,
            targets
                .iter()
                .map(|t| t.kind == DeleteKind::Recursive)
                .collect(),
        ),
    };

    let what = if c.names.len() == 1 {
        "1 entry".to_string()
    } else {
        format!("{} entries", c.names.len())
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled(format!("{} ", c.title()), Style::new().bold()),
            Span::raw(what),
        ]),
        Line::from(vec![
            Span::styled("from ", label),
            Span::raw(display_path(source_dir)),
        ]),
    ];
    for (i, name) in c.names.iter().enumerate().take(MAX_LISTED) {
        let style = if name.ends_with('/') {
            Style::new().fg(Color::Blue).bold()
        } else {
            Style::new()
        };
        let mut spans = vec![Span::raw("  "), Span::styled(name.clone(), style)];
        if recursive.get(i) == Some(&true) {
            spans.push(Span::styled("  not empty", warn));
        }
        lines.push(Line::from(spans));
    }
    if c.names.len() > MAX_LISTED {
        lines.push(Line::from(format!(
            "  … and {} more",
            c.names.len() - MAX_LISTED
        )));
    }
    if let Some(target) = target {
        lines.push(Line::from(vec![
            Span::styled("to   ", label),
            Span::raw(display_path(&target)),
        ]));
    }
    if recursive.contains(&true) {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            "Non-empty directories are deleted with everything in them.",
            warn,
        ));
    }
    lines.push(Line::from(""));
    let button = |text: &'static str, selected: bool| {
        if selected {
            Span::styled(text, Style::new().fg(Color::Black).bg(color).bold())
        } else {
            Span::raw(text)
        }
    };
    lines.push(
        Line::from(vec![
            button("[ OK ]", c.ok),
            Span::raw("   "),
            button("[ Cancel ]", !c.ok),
        ])
        .centered(),
    );

    let content_width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let popup = centered(area, (content_width + 4).max(30), lines.len() as u16 + 2);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color))
        .title(Line::styled(format!(" {} ", c.title()), Style::new().fg(color).bold()).centered())
        .padding(ratatui::widgets::Padding::horizontal(1));
    frame.render_widget(Clear, popup);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// Asks what to do with files that already exist in the copy target.
fn render_copy_conflicts(
    frame: &mut Frame,
    verb: &str,
    conflicts: &[String],
    target: &str,
    area: Rect,
) {
    const MAX_LISTED: usize = 8;
    let key = Style::new().fg(MARK).bold();
    let mut lines = vec![Line::from(if conflicts.len() == 1 {
        format!("This already exists in {target}:")
    } else {
        format!("{} entries already exist in {target}:", conflicts.len())
    })];
    for name in conflicts.iter().take(MAX_LISTED) {
        lines.push(Line::from(format!("  {name}")));
    }
    if conflicts.len() > MAX_LISTED {
        lines.push(Line::from(format!(
            "  … and {} more",
            conflicts.len() - MAX_LISTED
        )));
    }
    lines.push(Line::from(""));
    lines.push(
        Line::from(vec![
            Span::styled("[o]", key),
            Span::raw(" Overwrite all   "),
            Span::styled("[s]", key),
            Span::raw(" Skip existing   "),
            Span::styled("[c]", key),
            Span::raw(" Cancel"),
        ])
        .centered(),
    );
    let content_width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let popup = centered(area, (content_width + 4).max(30), lines.len() as u16 + 2);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(MARK))
        .title(
            Line::styled(
                format!(" {verb}: files exist "),
                Style::new().fg(MARK).bold(),
            )
            .centered(),
        )
        .padding(ratatui::widgets::Padding::horizontal(1));
    frame.render_widget(Clear, popup);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// Status-line text for a running copy.
fn copy_progress(job: &CopyJob) -> Vec<Span<'static>> {
    let dim = Style::new().fg(Color::DarkGray);
    if job.awaiting_decision {
        return vec![Span::raw(" waiting for your decision…")];
    }
    let Some(p) = &job.progress else {
        return vec![Span::raw(" scanning…  "), Span::styled("Esc: cancel", dim)];
    };
    let pct = (p.bytes_done * 100)
        .checked_div(p.bytes_total)
        .map(|v| v as usize)
        .or_else(|| (p.files_done * 100).checked_div(p.files_total))
        .unwrap_or(100);
    const BAR: usize = 12;
    let filled = pct.min(100) * BAR / 100;
    vec![
        Span::raw(" ▕"),
        Span::styled("█".repeat(filled), Style::new().fg(Color::Green)),
        Span::styled("░".repeat(BAR - filled), dim),
        Span::raw(format!(
            "▏ {pct:>3}%  {}/{} files  {}/{}  {}  ",
            p.files_done,
            p.files_total,
            format_size(p.bytes_done),
            format_size(p.bytes_total),
            p.current
        )),
        Span::styled("Esc: cancel", dim),
    ]
}

/// Scrollable help overlay.
fn render_help(
    frame: &mut Frame,
    h: &mut HelpView,
    commands: &std::collections::BTreeMap<String, String>,
    keys: &std::collections::BTreeMap<crate::keys::Key, String>,
    area: Rect,
) {
    let lines = crate::help::lines(commands, keys);
    let content_width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let popup = centered(area, content_width + 4, lines.len() as u16 + 3);

    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Line::styled(" mfm help ", Style::new().fg(ACCENT).bold()).centered())
        .padding(ratatui::widgets::Padding::horizontal(1));
    let inner = block.inner(popup);
    h.page = inner.height as usize;
    h.len = lines.len();
    h.scroll_by(0);

    let more_below = h.scroll + h.page < h.len;
    let hint = if h.scroll > 0 || more_below {
        format!(
            " {}{}j/k scroll · q close ",
            if h.scroll > 0 { "↑ " } else { "" },
            if more_below { "↓ " } else { "" }
        )
    } else {
        " q close ".to_string()
    };
    block =
        block.title_bottom(Line::styled(hint, Style::new().fg(Color::DarkGray)).right_aligned());

    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((h.scroll as u16, 0)),
        popup,
    );
}

/// The `:details` view: labels on the left, values on the right.
fn render_details(frame: &mut Frame, d: &mut DetailsView, area: Rect) {
    let dim = Style::new().fg(Color::DarkGray);
    let label_width = d
        .details
        .rows
        .iter()
        .map(|(label, _)| label.chars().count())
        .max()
        .unwrap_or(0);
    let lines: Vec<Line> = d
        .details
        .rows
        .iter()
        .map(|(label, value)| {
            let value_style = if value == crate::details::NA {
                dim
            } else {
                Style::new()
            };
            Line::from(vec![
                Span::styled(format!("{label:<label_width$}  "), dim),
                Span::styled(value.clone(), value_style),
            ])
        })
        .collect();
    let content_width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let title = format!(" Details: {} ", d.details.title);
    let title_width = Span::raw(&title).width() as u16;
    let popup = centered(
        area,
        (content_width + 4).max(title_width + 4).max(40),
        lines.len() as u16 + 2,
    );

    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Line::styled(title, Style::new().fg(ACCENT).bold()).centered())
        .padding(ratatui::widgets::Padding::horizontal(1));
    let inner = block.inner(popup);
    let h = &mut d.scroll;
    h.page = inner.height as usize;
    h.len = lines.len();
    h.scroll_by(0);
    let hint = if h.scroll + h.page < h.len || h.scroll > 0 {
        " j/k scroll · q close "
    } else {
        " q close "
    };
    block = block.title_bottom(Line::styled(hint, dim).right_aligned());

    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((h.scroll as u16, 0)),
        popup,
    );
}

/// The mass-rename dialog: input fields, a live old → new preview and a summary.
fn render_rename_many(frame: &mut Frame, d: &mut RenameDialog, area: Rect) {
    const LABEL_WIDTH: u16 = 11;
    let dim = Style::new().fg(Color::DarkGray);

    let popup = centered(
        area,
        (area.width * 9 / 10).max(50),
        (area.height * 9 / 10).max(14),
    );
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Line::styled(" Rename many ", Style::new().fg(ACCENT).bold()).centered())
        .padding(ratatui::widgets::Padding::horizontal(1));
    let inner = block.inner(popup);
    frame.render_widget(Clear, popup);
    frame.render_widget(block, popup);

    let [f0, f1, f2, info, sep1, preview, sep2, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    // Input fields.
    for (i, row) in [f0, f1, f2].into_iter().enumerate() {
        let focused = i == d.focus;
        let label_style = if focused {
            Style::new().fg(ACCENT).bold()
        } else {
            Style::new().fg(Color::Gray)
        };
        let label = format!("{:<width$}", FIELD_LABELS[i], width = LABEL_WIDTH as usize);
        let line = Line::from(vec![
            Span::styled(label, label_style),
            Span::raw(d.fields[i].text()),
        ]);
        frame.render_widget(Paragraph::new(line), row);
        if focused {
            let before = Span::raw(d.fields[i].before_cursor()).width() as u16;
            let x = (row.x + LABEL_WIDTH + before).min(row.right().saturating_sub(1));
            frame.set_cursor_position(Position::new(x, row.y));
        }
    }

    // Error, or a reminder of the template tokens.
    let info_line = match &d.error {
        Some(e) => Line::styled(format!("✗ {e}"), Style::new().fg(Color::Red)),
        None => Line::styled(
            "{name} {ext} {file}   {n} {n:3} {n:0}=auto width   {1} {2}… = * or ? in Match",
            dim,
        ),
    };
    frame.render_widget(Paragraph::new(info_line), info);
    let rule = "─".repeat(inner.width as usize);
    frame.render_widget(Paragraph::new(rule.clone()).style(dim), sep1);
    frame.render_widget(Paragraph::new(rule).style(dim), sep2);

    // Preview.
    d.page = preview.height as usize;
    let items = &d.plan.items;
    let from_width = items
        .iter()
        .map(|i| Span::raw(i.from.as_str()).width())
        .max()
        .unwrap_or(0)
        .min(inner.width as usize / 2) as u16;
    let rows = items.iter().skip(d.scroll).take(d.page).map(|item| {
        let (to, style) = match &item.status {
            Status::Ok => (
                Line::styled(item.to.as_str(), Style::new().fg(Color::Green)),
                Style::new(),
            ),
            Status::Unchanged => (Line::from(item.to.as_str()), dim),
            Status::Problem(why) => (
                Line::from(vec![
                    Span::raw(item.to.as_str()),
                    Span::styled(
                        format!("  ✗ {why}"),
                        Style::new().add_modifier(Modifier::BOLD),
                    ),
                ]),
                Style::new().fg(Color::Red),
            ),
        };
        Row::new([
            Cell::from(item.from.as_str()),
            Cell::from("→"),
            Cell::from(to),
        ])
        .style(style)
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(from_width),
            Constraint::Length(1),
            Constraint::Fill(1),
        ],
    );
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new("No entries match the pattern").style(dim),
            preview,
        );
    } else {
        frame.render_widget(table, preview);
    }

    // Summary and key help.
    let mut summary = vec![Span::raw(format!(
        "{} matched, {} to rename",
        items.len(),
        d.plan.changes()
    ))];
    if d.plan.problems > 0 {
        summary.push(Span::styled(
            format!(", {} problem(s)", d.plan.problems),
            Style::new().fg(Color::Red).bold(),
        ));
    }
    if items.len() > d.page {
        let end = (d.scroll + d.page).min(items.len());
        summary.push(Span::styled(
            format!("  [{}-{end}/{}]", d.scroll + 1, items.len()),
            dim,
        ));
    }
    let enter_style = if d.can_apply() {
        Style::new().fg(MARK).bold()
    } else {
        dim
    };
    let help = Line::from(vec![
        Span::styled("Tab", Style::new().fg(MARK).bold()),
        Span::raw(" field  "),
        Span::styled("↑↓", Style::new().fg(MARK).bold()),
        Span::raw(" scroll  "),
        Span::styled("Enter", enter_style),
        Span::raw(" rename  "),
        Span::styled("Esc", Style::new().fg(MARK).bold()),
        Span::raw(" cancel"),
    ]);
    let [left, right] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(help.width() as u16)])
            .areas(footer);
    frame.render_widget(Paragraph::new(Line::from(summary)), left);
    frame.render_widget(Paragraph::new(help), right);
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
    let verb = app.job.as_ref().map_or("Copy", |j| j.kind.verb());
    let mode = match app.mode {
        Mode::Dialog => match app.dialog {
            Some(Dialog::RenameMany(_)) => {
                Span::styled(" RENAME ", Style::new().fg(Color::Black).bg(MARK).bold())
            }
            Some(Dialog::Help(_)) => {
                Span::styled(" HELP ", Style::new().fg(Color::Black).bg(ACCENT).bold())
            }
            Some(Dialog::Details(_)) => {
                Span::styled(" DETAILS ", Style::new().fg(Color::Black).bg(ACCENT).bold())
            }
            Some(Dialog::CopyConflicts { .. }) => Span::styled(
                format!(" {} ", verb.to_uppercase()),
                Style::new().fg(Color::Black).bg(MARK).bold(),
            ),
            _ => Span::styled(
                " CONFIRM ",
                Style::new().fg(Color::Black).bg(Color::Red).bold(),
            ),
        },
        _ if app.job.is_some() => Span::styled(
            format!(" {} ", verb.to_uppercase()),
            Style::new().fg(Color::Black).bg(Color::Green).bold(),
        ),
        _ => Span::styled(" NORMAL ", Style::new().fg(Color::Black).bg(ACCENT).bold()),
    };

    let middle = match (&app.message, &app.job) {
        (Some(Message::Error(msg)), _) => {
            vec![Span::styled(format!(" {msg}"), Style::new().fg(Color::Red))]
        }
        (Some(Message::Info(msg)), _) => {
            vec![Span::styled(
                format!(" {msg}"),
                Style::new().fg(Color::Green),
            )]
        }
        (None, Some(job)) => copy_progress(job),
        (None, None) => vec![match panel.selected() {
            Some(e) if e.kind == EntryKind::File => {
                Span::raw(format!(" {}  {}", e.name, format_size(e.size)))
            }
            Some(e) => Span::raw(format!(" {}", e.name)),
            None => Span::raw(" (empty)"),
        }],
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
    let mut spans = vec![mode];
    spans.extend(middle);
    frame.render_widget(Paragraph::new(Line::from(spans)), left_area);
    frame.render_widget(Paragraph::new(right).right_aligned(), right_area);
}

/// Show the path with the home directory replaced by `~`.
pub fn display_path(path: &Path) -> String {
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
