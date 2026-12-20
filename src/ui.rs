use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, List, ListItem, Paragraph};

use crate::app::{App, AppState, WizardStep};

pub fn draw(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0)])
        .split(f.area());

    match &mut app.state {
        AppState::Discovering => {
            let p = Paragraph::new("Discovering files…")
                .block(Block::default().borders(Borders::ALL).title("Scanning"));
            f.render_widget(p, chunks[0]);
        }
        AppState::Scanning {
            hashed,
            total,
            current,
        } => {
            let layout = Layout::default()
                .direction(Direction::Vertical)
                .margin(2)
                .constraints([Constraint::Length(3), Constraint::Length(1)])
                .split(f.area());

            let ratio = if *total == 0 {
                0.0
            } else {
                *hashed as f64 / *total as f64
            };
            let gauge = Gauge::default()
                .block(Block::default().title("Progress").borders(Borders::ALL))
                .gauge_style(Style::default().fg(Color::Cyan))
                .ratio(ratio)
                .label(format!("{}/{}", hashed, total));
            f.render_widget(gauge, layout[0]);

            let path_str = current.to_string_lossy();
            let p = Paragraph::new(Line::from(vec![
                Span::raw("Hashing: "),
                Span::styled(path_str, Style::default().fg(Color::DarkGray)),
            ]));
            f.render_widget(p, layout[1]);
        }
        AppState::Wizard {
            groups,
            current_idx,
            list_state,
            step,
            total_groups,
            total_wasted,
            ..
        } => {
            let group = &groups[*current_idx];
            let filename = group
                .files
                .first()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("Desconhecido");

            let header = format!(
                "{} duplicate groups — {} wasted",
                total_groups,
                format_size(*total_wasted)
            );

            let layout = Layout::default()
                .direction(Direction::Vertical)
                .margin(1)
                .constraints([
                    Constraint::Length(1), // Header
                    Constraint::Length(2), // Title
                    Constraint::Min(0),    // List or Confirm/Result
                    Constraint::Length(1), // Footer instructions
                ])
                .split(f.area());

            f.render_widget(
                Paragraph::new(header).style(Style::default().fg(Color::Yellow)),
                layout[0],
            );

            let title = format!("Arquivo '{}' encontrado em:", filename);
            f.render_widget(
                Paragraph::new(title).style(Style::default().add_modifier(Modifier::BOLD)),
                layout[1],
            );

            match step {
                WizardStep::Selecting => {
                    let items: Vec<ListItem> = group
                        .files
                        .iter()
                        .map(|f| ListItem::new(format!("- {}", f.display())))
                        .collect();

                    let list = List::new(items)
                        .highlight_style(
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        )
                        .highlight_symbol("> ");

                    f.render_stateful_widget(list, layout[2], list_state);

                    let footer = Paragraph::new("Arrows to select • Enter to keep • 's' to skip • 'q' to quit")
                        .style(Style::default().fg(Color::DarkGray));
                    f.render_widget(footer, layout[3]);
                }
                WizardStep::Confirming => {
                    let kept_idx = list_state.selected().unwrap_or(0);
                    let mut text = vec![
                        Line::from("Are you sure you want to KEEP this file and DELETE the others?"),
                        Line::from(""),
                        Line::from(Span::styled(
                            format!("Keep: {}", group.files[kept_idx].display()),
                            Style::default().fg(Color::Green),
                        )),
                        Line::from(""),
                    ];
                    for (i, file) in group.files.iter().enumerate() {
                        if i != kept_idx {
                            text.push(Line::from(Span::styled(
                                format!("Delete: {}", file.display()),
                                Style::default().fg(Color::Red),
                            )));
                        }
                    }

                    f.render_widget(Paragraph::new(text), layout[2]);

                    let footer = Paragraph::new("'y' or Enter to confirm • 'n' or Esc to cancel")
                        .style(Style::default().fg(Color::DarkGray));
                    f.render_widget(footer, layout[3]);
                }
                WizardStep::Result {
                    kept,
                    deleted_paths,
                    failed,
                } => {
                    let mut text = vec![Line::from(Span::styled(
                        format!("{}", kept.display()),
                        Style::default().fg(Color::Green),
                    ))];
                    for p in deleted_paths {
                        text.push(Line::from(Span::styled(
                            format!("- {} deletado", p.display()),
                            Style::default().fg(Color::DarkGray),
                        )));
                    }
                    if *failed > 0 {
                        text.push(Line::from(Span::styled(
                            format!("{} files failed to delete.", failed),
                            Style::default().fg(Color::Red),
                        )));
                    }

                    f.render_widget(Paragraph::new(text), layout[2]);

                    let footer = Paragraph::new("Press Enter to continue")
                        .style(Style::default().fg(Color::DarkGray));
                    f.render_widget(footer, layout[3]);
                }
            }
        }
        AppState::Summary {
            total_groups,
            deleted_count,
            bytes_freed,
        } => {
            if *total_groups == 0 {
                let p = Paragraph::new("No duplicates found.")
                    .block(Block::default().borders(Borders::ALL).title("Finished"));
                f.render_widget(p, chunks[0]);
            } else {
                let text = format!(
                    "Deleted {} files, freed {}",
                    deleted_count,
                    format_size(*bytes_freed)
                );
                let p = Paragraph::new(text)
                    .block(Block::default().borders(Borders::ALL).title("Finished"));
                f.render_widget(p, chunks[0]);
            }
        }
    }
}

fn format_size(size: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut size = size as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < units.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{} {}", size as u64, units[unit_idx])
    } else {
        format!("{:.1} {}", size, units[unit_idx])
    }
}
