mod strata;
mod ui;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use strata::{WorkerEvent, load_presets};
use ui::{App, Tab};

fn main() -> io::Result<()> {
    let presets = load_presets();
    let initial_url = presets
        .first()
        .map(|p| p.base_url())
        .unwrap_or_else(|| "http://127.0.0.1:8080".into());
    let initial_log = presets.first().map(|p| p.log_path());

    let shared_url = Arc::new(Mutex::new(initial_url));
    let shared_log = Arc::new(Mutex::new(initial_log));

    let (tx, rx): (Sender<WorkerEvent>, Receiver<WorkerEvent>) = mpsc::channel();
    spawn_pollers(tx.clone(), shared_url.clone(), shared_log.clone());

    let mut app = App {
        tab: Tab::Dashboard,
        presets,
        selected: 0,
        health: Default::default(),
        gpu: None,
        mem: Default::default(),
        logs: vec!["Loading log...".into()],
        log_scroll: 0,
        log_follow: true,
        status: "Ready.".into(),
        status_ok: true,
        busy: false,
        last_bench: None,
        messages: Vec::new(),
        input: String::new(),
        chat_streaming: false,
        chat_thinking: false,
        last_chat_tps: None,
        chat_scroll: 0,
    };

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = run_loop(&mut terminal, &mut app, tx, rx, shared_url, shared_log);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    res
}

fn spawn_pollers(
    tx: Sender<WorkerEvent>,
    shared_url: Arc<Mutex<String>>,
    shared_log: Arc<Mutex<Option<std::path::PathBuf>>>,
) {
    // Health + RAM poller (1s)
    let tx_sys = tx.clone();
    std::thread::spawn(move || loop {
        let url = shared_url.lock().unwrap().clone();
        let _ = tx_sys.send(WorkerEvent::Health(strata::fetch_health(&url)));
        let _ = tx_sys.send(WorkerEvent::Mem(strata::read_mem_stats()));
        std::thread::sleep(Duration::from_millis(1000));
    });

    // GPU poller (1.5s)
    let tx_gpu = tx.clone();
    std::thread::spawn(move || loop {
        let _ = tx_gpu.send(WorkerEvent::Gpu(strata::read_gpu_stats()));
        std::thread::sleep(Duration::from_millis(1500));
    });

    // Log tail poller (0.7s)
    std::thread::spawn(move || loop {
        let path = shared_log.lock().unwrap().clone();
        if let Some(p) = path {
            let _ = tx.send(WorkerEvent::Logs(strata::tail_log(&p, 200)));
        }
        std::thread::sleep(Duration::from_millis(700));
    });
}

fn sync_selected_targets(
    app: &App,
    shared_url: &Arc<Mutex<String>>,
    shared_log: &Arc<Mutex<Option<std::path::PathBuf>>>,
) {
    *shared_url.lock().unwrap() = app.base_url();
    *shared_log.lock().unwrap() = app.selected_preset().map(|p| p.log_path());
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
    shared_url: Arc<Mutex<String>>,
    shared_log: Arc<Mutex<Option<std::path::PathBuf>>>,
) -> io::Result<()> {
    loop {
        // Drain background updates
        while let Ok(ev) = rx.try_recv() {
            match ev {
                WorkerEvent::Status(msg) => {
                    app.status = msg;
                    app.status_ok = true;
                }
                WorkerEvent::ActionDone { ok, msg } => {
                    app.busy = false;
                    app.status_ok = ok;
                    app.status = msg;
                }
                WorkerEvent::BenchDone(Ok(b)) => {
                    app.busy = false;
                    app.status_ok = true;
                    app.status = format!(
                        "Bench: {:.1} tok/s decode, {:.1} tok/s prefill (TTFT {:.0} ms)",
                        b.decode_tps, b.prefill_tps, b.ttft_ms
                    );
                    app.last_bench = Some(b);
                }
                WorkerEvent::BenchDone(Err(e)) => {
                    app.busy = false;
                    app.status_ok = false;
                    app.status = e;
                }
                WorkerEvent::ChatChunk(text) => {
                    if let Some((role, body)) = app.messages.last_mut() {
                        if role == "assistant" {
                            body.push_str(&text);
                        }
                    }
                    // Auto-scroll to keep latest lines visible
                    let total_lines: usize = app
                        .messages
                        .iter()
                        .map(|(_, b)| b.lines().count() + 2)
                        .sum();
                    if total_lines > 20 {
                        app.chat_scroll = (total_lines - 18) as u16;
                    }
                }
                WorkerEvent::ChatDone {
                    decode_tps,
                    tokens,
                    err,
                } => {
                    app.chat_streaming = false;
                    if let Some(e) = err {
                        app.status_ok = false;
                        app.status = e;
                    } else {
                        app.last_chat_tps = Some(decode_tps);
                        app.status_ok = true;
                        app.status = format!("Reply done ({tokens} chunks, {decode_tps:.1} tok/s).");
                    }
                }
                WorkerEvent::Health(h) => app.health = h,
                WorkerEvent::Gpu(g) => app.gpu = g,
                WorkerEvent::Mem(m) => app.mem = m,
                WorkerEvent::Logs(lines) => {
                    let len = lines.len() as u16;
                    app.logs = lines;
                    if app.log_follow {
                        app.log_scroll = len.saturating_sub(24);
                    }
                }
            }
        }

        terminal.draw(|f| ui::draw(f, app))?;

        if !event::poll(Duration::from_millis(60))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        // Global Ctrl+C quit (handle raw 0x03 and case variations across terminals)
        if (key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')))
            || key.code == KeyCode::Char('\x03')
        {
            break;
        }
        if key.kind != KeyEventKind::Press {
            continue;
        }

        match app.tab {
            Tab::Chat => handle_chat_key(app, key.code, key.modifiers, &tx),
            Tab::Logs => {
                if handle_logs_key(app, key.code) {
                    break;
                }
            }
            Tab::Dashboard => {
                if handle_dashboard_key(app, key.code, &tx, &shared_url, &shared_log) {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn handle_dashboard_key(
    app: &mut App,
    code: KeyCode,
    tx: &Sender<WorkerEvent>,
    shared_url: &Arc<Mutex<String>>,
    shared_log: &Arc<Mutex<Option<std::path::PathBuf>>>,
) -> bool {
    match code {
        KeyCode::Char('q') => return true,
        KeyCode::Tab => app.tab = app.tab.next(),
        KeyCode::Char('1') => app.tab = Tab::Dashboard,
        KeyCode::Char('2') | KeyCode::Char('c') => app.tab = Tab::Chat,
        KeyCode::Char('3') | KeyCode::Char('l') => {
            app.log_follow = true;
            app.tab = Tab::Logs;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if !app.presets.is_empty() && app.selected > 0 {
                app.selected -= 1;
                sync_selected_targets(app, shared_url, shared_log);
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if app.selected + 1 < app.presets.len() {
                app.selected += 1;
                sync_selected_targets(app, shared_url, shared_log);
            }
        }
        KeyCode::Char('s') if !app.busy => {
            if let Some(name) = app.selected_preset().map(|p| p.name.clone()) {
                app.busy = true;
                strata::spawn_strata_action(tx.clone(), "start", name);
            }
        }
        KeyCode::Char('x') if !app.busy => {
            if let Some(name) = app.selected_preset().map(|p| p.name.clone()) {
                app.busy = true;
                strata::spawn_strata_action(tx.clone(), "stop", name);
            }
        }
        KeyCode::Char('r') if !app.busy => {
            if let Some(name) = app.selected_preset().map(|p| p.name.clone()) {
                app.busy = true;
                strata::spawn_strata_action(tx.clone(), "restart", name);
            }
        }
        KeyCode::Char('b') if !app.busy => {
            if app.health.online && app.health.loaded {
                app.busy = true;
                strata::spawn_benchmark(tx.clone(), app.base_url());
            } else {
                app.status_ok = false;
                app.status = "Start a preset first (s) before benchmarking.".into();
            }
        }
        _ => {}
    }
    false
}

fn handle_chat_key(
    app: &mut App,
    code: KeyCode,
    modifiers: KeyModifiers,
    tx: &Sender<WorkerEvent>,
) {
    match code {
        KeyCode::Esc => app.tab = Tab::Dashboard,
        KeyCode::Tab => app.tab = app.tab.next(),
        KeyCode::Char('t') if modifiers.contains(KeyModifiers::CONTROL) => {
            app.chat_thinking = !app.chat_thinking;
            app.status_ok = true;
            app.status = if app.chat_thinking {
                "Thinking enabled.".into()
            } else {
                "Thinking disabled.".into()
            };
        }
        KeyCode::Char('l') if modifiers.contains(KeyModifiers::CONTROL) => {
            app.messages.clear();
            app.chat_scroll = 0;
            app.last_chat_tps = None;
        }
        KeyCode::Enter if !app.chat_streaming => {
            let prompt = app.input.trim().to_string();
            if prompt.is_empty() {
                return;
            }
            if !app.health.online || !app.health.loaded {
                app.status_ok = false;
                app.status = "Server is offline. Press Esc then s to start.".into();
                return;
            }
            app.input.clear();
            app.messages.push(("user".into(), prompt));
            let history = app.messages.clone();
            app.messages.push(("assistant".into(), String::new()));
            app.chat_streaming = true;
            app.status_ok = true;
            app.status = "Generating...".into();
            strata::spawn_chat_stream(tx.clone(), app.base_url(), history, app.chat_thinking);
        }
        KeyCode::Backspace if modifiers.contains(KeyModifiers::CONTROL) => {
            delete_prev_word(&mut app.input);
        }
        KeyCode::Char('w') | KeyCode::Char('h') if modifiers.contains(KeyModifiers::CONTROL) => {
            delete_prev_word(&mut app.input);
        }
        KeyCode::Backspace => {
            app.input.pop();
        }
        KeyCode::Char(c) if !modifiers.contains(KeyModifiers::CONTROL) => {
            app.input.push(c);
        }
        _ => {}
    }
}

fn delete_prev_word(s: &mut String) {
    let trimmed = s.trim_end_matches(|c: char| c.is_whitespace());
    let cut = trimmed
        .rfind(|c: char| c.is_whitespace())
        .map(|i| i + 1)
        .unwrap_or(0);
    s.truncate(cut);
}

fn handle_logs_key(app: &mut App, code: KeyCode) -> bool {
    match code {
        KeyCode::Char('q') => return true,
        KeyCode::Esc => app.tab = Tab::Dashboard,
        KeyCode::Tab => app.tab = app.tab.next(),
        KeyCode::Char('1') => app.tab = Tab::Dashboard,
        KeyCode::Char('2') => app.tab = Tab::Chat,
        KeyCode::Up | KeyCode::Char('k') => {
            app.log_follow = false;
            app.log_scroll = app.log_scroll.saturating_sub(3);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            app.log_follow = false;
            app.log_scroll = app.log_scroll.saturating_add(3);
        }
        KeyCode::Char('G') => {
            app.log_follow = true;
        }
        _ => {}
    }
    false
}
