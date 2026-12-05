//! Drawing the console with ratatui.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};
use ratatui::Frame;

use crate::app::{App, Mode, Purpose, SCREEN_COLS, SCREEN_ROWS};

/// PC colours 0–15 for vt100 indexed colours (same values as DOSBox's palette).
fn pc_color(idx: u8, bold: bool) -> Color {
    const PALETTE: [(u8, u8, u8); 16] = [
        (0x00, 0x00, 0x00),
        (0xAA, 0x00, 0x00),
        (0x00, 0xAA, 0x00),
        (0xAA, 0x55, 0x00),
        (0x00, 0x00, 0xAA),
        (0xAA, 0x00, 0xAA),
        (0x00, 0xAA, 0xAA),
        (0xAA, 0xAA, 0xAA),
        (0x55, 0x55, 0x55),
        (0xFF, 0x55, 0x55),
        (0x55, 0xFF, 0x55),
        (0xFF, 0xFF, 0x55),
        (0x55, 0x55, 0xFF),
        (0xFF, 0x55, 0xFF),
        (0x55, 0xFF, 0xFF),
        (0xFF, 0xFF, 0xFF),
    ];
    let i = if bold && idx < 8 { idx + 8 } else { idx };
    let (r, g, b) = PALETTE[usize::from(i.min(15))];
    Color::Rgb(r, g, b)
}

fn vt_color(c: vt100::Color, bold: bool, default: Color) -> Color {
    match c {
        vt100::Color::Default => {
            if bold && default == pc_color(7, false) {
                pc_color(15, false)
            } else {
                default
            }
        }
        vt100::Color::Idx(i) => pc_color(i, bold),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// The watched caller's screen as styled lines.
fn screen_lines(app: &App) -> Vec<Line<'static>> {
    let screen = app.screen.screen();
    let gray = pc_color(7, false);
    let black = pc_color(0, false);
    (0..SCREEN_ROWS)
        .map(|r| {
            let spans: Vec<Span> = (0..SCREEN_COLS)
                .map(|c| {
                    let (text, style) = match screen.cell(r, c) {
                        Some(cell) => {
                            let t = cell.contents();
                            let t = if t.is_empty() {
                                " ".to_owned()
                            } else {
                                t.to_owned()
                            };
                            let fg = vt_color(cell.fgcolor(), cell.bold(), gray);
                            let bg = vt_color(cell.bgcolor(), false, black);
                            (t, Style::default().fg(fg).bg(bg))
                        }
                        None => (" ".to_owned(), Style::default().bg(black)),
                    };
                    Span::styled(text, style)
                })
                .collect();
            Line::from(spans)
        })
        .collect()
}

fn node_table(app: &App) -> Table<'static> {
    let header = Row::new(["Node", "Caller", "Doing", "Via"])
        .style(Style::default().add_modifier(Modifier::BOLD));
    let rows: Vec<Row> = app
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let paging = app.pages.iter().any(|(p, _)| *p == n.node);
            let watched = app.watching == Some(n.node);
            let mut style = Style::default();
            if i == app.selected {
                style = style.bg(Color::Blue).fg(Color::White);
            }
            if paging {
                style = style.fg(Color::LightRed).add_modifier(Modifier::BOLD);
            }
            Row::new(vec![
                Cell::from(format!("{}{}", n.node, if watched { "*" } else { "" })),
                Cell::from(n.user.clone().unwrap_or_else(|| "(signing in)".into())),
                Cell::from(n.activity.replace('_', " ")),
                Cell::from(n.transport.clone()),
            ])
            .style(style)
        })
        .collect();
    Table::new(
        rows,
        [
            Constraint::Length(5),
            Constraint::Min(12),
            Constraint::Length(12),
            Constraint::Length(7),
        ],
    )
    .header(header)
    .block(Block::default().borders(Borders::ALL).title(format!(
        " Nodes ({}/{}) ",
        app.nodes.len(),
        app.max_nodes
    )))
}

fn user_table(app: &App, selected: usize) -> Table<'static> {
    let header = Row::new(["Name", "Access", "Files", "Time", "Calls", "Location"])
        .style(Style::default().add_modifier(Modifier::BOLD));
    let rows: Vec<Row> = app
        .users
        .iter()
        .enumerate()
        .map(|(i, u)| {
            let style = if i == selected {
                Style::default().bg(Color::Blue).fg(Color::White)
            } else {
                Style::default()
            };
            Row::new(vec![
                u.name.clone(),
                u.bbs_access.to_string(),
                u.files_access.to_string(),
                u.time_limit_minutes.to_string(),
                u.total_calls.to_string(),
                u.location.clone(),
            ])
            .style(style)
        })
        .collect();
    Table::new(
        rows,
        [
            Constraint::Min(16),
            Constraint::Length(7),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Min(10),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Users - Enter edits, ESC returns "),
    )
}

fn chat_view(app: &App, area: Rect, name: &str, frame: &mut Frame) {
    let halves = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);
    let tail = |lines: &[String], h: u16| -> Vec<Line<'static>> {
        let h = usize::from(h.saturating_sub(2));
        lines
            .iter()
            .skip(lines.len().saturating_sub(h))
            .map(|l| Line::from(l.clone()))
            .collect()
    };
    frame.render_widget(
        Paragraph::new(tail(&app.chat_theirs, halves[0].height))
            .style(Style::default().fg(Color::LightGreen))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" {name} ")),
            ),
        halves[0],
    );
    frame.render_widget(
        Paragraph::new(tail(&app.chat_mine, halves[1].height))
            .style(Style::default().fg(Color::Yellow))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" You (ESC ends) "),
            ),
        halves[1],
    );
}

pub fn draw(frame: &mut Frame, app: &App) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(5),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(frame.area());
    let title = format!(" Lantern sysop console - {} ", app.bbs);
    frame.render_widget(
        Paragraph::new(title).style(Style::default().bg(Color::Blue).fg(Color::White)),
        outer[0],
    );

    // Side by side when the terminal is wide enough for the 80-column screen.
    let wide = outer[1].width >= SCREEN_COLS + 2 + 34;
    let body = Layout::default()
        .direction(if wide {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .constraints(if wide {
            [Constraint::Min(34), Constraint::Length(SCREEN_COLS + 2)]
        } else {
            [Constraint::Length(8), Constraint::Min(5)]
        })
        .split(outer[1]);

    // The user editor gets the whole body; it has more columns than the node table.
    match &app.mode {
        Mode::Users { selected } => {
            frame.render_widget(user_table(app, *selected), outer[1]);
            draw_footer(frame, app, &outer);
            return;
        }
        Mode::Input {
            purpose: Purpose::EditUser { .. },
            ..
        } => {
            frame.render_widget(user_table(app, 0), outer[1]);
            draw_footer(frame, app, &outer);
            return;
        }
        _ => frame.render_widget(node_table(app), body[0]),
    }

    match &app.mode {
        Mode::Chat { name, .. } => chat_view(app, body[1], name, frame),
        _ => {
            let title = match app.watching {
                Some(n) => format!(" Node {n} "),
                None => " Select a node and press W to watch ".into(),
            };
            let lines = if app.watching.is_some() {
                screen_lines(app)
            } else {
                Vec::new()
            };
            frame.render_widget(
                Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)),
                body[1],
            );
        }
    }

    draw_footer(frame, app, &outer);
}

fn draw_footer(frame: &mut Frame, app: &App, outer: &[Rect]) {
    let status_style = if app.status.starts_with("Error") || !app.pages.is_empty() {
        Style::default().fg(Color::LightRed)
    } else {
        Style::default().fg(Color::Gray)
    };
    frame.render_widget(
        Paragraph::new(app.status.clone()).style(status_style),
        outer[2],
    );

    let help = match &app.mode {
        Mode::Nodes => {
            " ↑↓ select  W watch  C chat  M message  K disconnect  U users  Q quit ".to_owned()
        }
        Mode::Input { prompt, text, .. } => format!(" {prompt}{text}_"),
        Mode::Chat { .. } => " Type to chat. ESC ends the chat. ".to_owned(),
        Mode::Users { .. } => " ↑↓ select  Enter edit  ESC back ".to_owned(),
    };
    frame.render_widget(
        Paragraph::new(help).style(Style::default().bg(Color::Blue).fg(Color::White)),
        outer[3],
    );
}
