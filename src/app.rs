use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::widgets::ListState;

use crate::export::write_json;
use crate::scan::{scan, DuplicateGroup, ScanEvent};
use crate::ui;

pub enum WizardStep {
    Selecting,
    Confirming,
    Result {
        kept: PathBuf,
        deleted_paths: Vec<PathBuf>,
        failed: usize,
    },
}

pub enum AppState {
    Discovering,
    Scanning {
        hashed: u64,
        total: u64,
        current: PathBuf,
    },
    Wizard {
        groups: Vec<DuplicateGroup>,
        current_idx: usize,
        list_state: ListState,
        step: WizardStep,
        deleted_count: u64,
        bytes_freed: u64,
        total_groups: usize,
        total_wasted: u64,
    },
    Summary {
        total_groups: usize,
        deleted_count: u64,
        bytes_freed: u64,
    },
}

pub struct App {
    pub json_out: PathBuf,
    pub state: AppState,
}

impl App {
    pub fn new(json_out: PathBuf) -> Self {
        Self {
            json_out,
            state: AppState::Discovering,
        }
    }

    pub fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }

        let mut transition_to_summary = false;

        match &mut self.state {
            AppState::Discovering | AppState::Scanning { .. } => {
                if key.code == KeyCode::Char('q') || key.code == KeyCode::Esc {
                    return true;
                }
            }
            AppState::Wizard {
                groups,
                current_idx,
                list_state,
                step,
                deleted_count,
                bytes_freed,
                ..
            } => {
                let group = &groups[*current_idx];

                match step {
                    WizardStep::Selecting => match key.code {
                        KeyCode::Char('q') | KeyCode::Esc => {
                            transition_to_summary = true;
                        }
                        KeyCode::Char('s') => {
                            *current_idx += 1;
                            if *current_idx >= groups.len() {
                                transition_to_summary = true;
                            } else {
                                *step = WizardStep::Selecting;
                                list_state.select(Some(0));
                            }
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            let i = match list_state.selected() {
                                Some(i) => {
                                    if i >= group.files.len() - 1 {
                                        group.files.len() - 1
                                    } else {
                                        i + 1
                                    }
                                }
                                None => 0,
                            };
                            list_state.select(Some(i));
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            let i = match list_state.selected() {
                                Some(i) => {
                                    if i == 0 {
                                        0
                                    } else {
                                        i - 1
                                    }
                                }
                                None => 0,
                            };
                            list_state.select(Some(i));
                        }
                        KeyCode::Enter => {
                            if list_state.selected().is_some() {
                                *step = WizardStep::Confirming;
                            }
                        }
                        _ => {}
                    },
                    WizardStep::Confirming => match key.code {
                        KeyCode::Char('y') | KeyCode::Enter => {
                            let kept_idx = list_state.selected().unwrap_or(0);
                            let kept_path = group.files[kept_idx].clone();
                            let mut deleted_paths = Vec::new();
                            let mut failed = 0;

                            for (i, f) in group.files.iter().enumerate() {
                                if i != kept_idx {
                                    match fs::remove_file(f) {
                                        Ok(_) => {
                                            deleted_paths.push(f.clone());
                                            *deleted_count += 1;
                                            *bytes_freed += group.size;
                                        }
                                        Err(e) => {
                                            if e.kind() != std::io::ErrorKind::NotFound {
                                                failed += 1;
                                            }
                                        }
                                    }
                                }
                            }
                            *step = WizardStep::Result {
                                kept: kept_path,
                                deleted_paths,
                                failed,
                            };
                        }
                        KeyCode::Char('n') | KeyCode::Esc => {
                            *step = WizardStep::Selecting;
                        }
                        _ => {}
                    },
                    WizardStep::Result { .. } => match key.code {
                        KeyCode::Enter | KeyCode::Char(' ') => {
                            *current_idx += 1;
                            if *current_idx >= groups.len() {
                                transition_to_summary = true;
                            } else {
                                *step = WizardStep::Selecting;
                                list_state.select(Some(0));
                            }
                        }
                        _ => {}
                    },
                }
            }
            AppState::Summary { .. } => {
                if key.code == KeyCode::Char('q') || key.code == KeyCode::Esc || key.code == KeyCode::Enter {
                    return true;
                }
            }
        }

        if transition_to_summary {
            if let AppState::Wizard { deleted_count, bytes_freed, total_groups, .. } = self.state {
                self.state = AppState::Summary { total_groups, deleted_count, bytes_freed };
            }
        }

        false
    }
}

pub fn run(paths: Vec<PathBuf>, json_out: PathBuf) -> Result<()> {
    let mut terminal = ratatui::init();
    let res = run_app(&mut terminal, paths, json_out);
    ratatui::restore();
    res
}

fn run_app(terminal: &mut ratatui::DefaultTerminal, paths: Vec<PathBuf>, json_out: PathBuf) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    scan(paths.clone(), tx);

    let mut app = App::new(json_out);
    let tick_rate = Duration::from_millis(100);
    let mut last_tick = Instant::now();

    loop {
        terminal.draw(|f| ui::draw(f, &mut app))?;

        while let Ok(event) = rx.try_recv() {
            match event {
                ScanEvent::Started(total) => {
                    app.state = AppState::Scanning {
                        hashed: 0,
                        total,
                        current: PathBuf::new(),
                    };
                }
                ScanEvent::Progress {
                    hashed,
                    total,
                    current,
                } => {
                    app.state = AppState::Scanning {
                        hashed,
                        total,
                        current,
                    };
                }
                ScanEvent::Finished(groups) => {
                    let _ = write_json(&groups, &app.json_out);

                    let total_groups = groups.len();
                    let total_wasted = groups.iter().map(|g| g.size * (g.files.len() as u64 - 1)).sum();

                    if groups.is_empty() {
                        app.state = AppState::Summary {
                            total_groups: 0,
                            deleted_count: 0,
                            bytes_freed: 0,
                        };
                    } else {
                        let mut list_state = ListState::default();
                        list_state.select(Some(0));
                        app.state = AppState::Wizard {
                            groups,
                            current_idx: 0,
                            list_state,
                            step: WizardStep::Selecting,
                            deleted_count: 0,
                            bytes_freed: 0,
                            total_groups,
                            total_wasted,
                        };
                    }
                }
            }
        }

        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if app.handle_key(key) {
                    return Ok(());
                }
            }
        }

        if last_tick.elapsed() >= tick_rate {
            last_tick = Instant::now();
        }
    }
}
