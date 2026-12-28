mod chats;
mod strata;
mod ui;

use chats::ChatSession;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::collections::HashSet;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use strata::{load_presets, WorkerEvent};
use ui::{App, GpuHistory, Tab};

const HIST_CAP: usize = 80;

fn push_hist(hist: &mut Vec<u64>, val: u64) {
    if hist.len() >= HIST_CAP {
        hist.remove(0);
    }
    hist.push(val);
}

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

    let sessions = chats::load_all();
    let active_session = ChatSession::new();

    let mut app = App {
        tab: Tab::Dashboard,
        presets,
        selected: 0,
        health: Default::default(),
        gpu: Vec::new(),
        disabled_gpus: HashSet::new(),
        show_gpu_picker: false,
        gpu_picker_selected: 0,
        gpu_histories: Default::default(),
        mem: Default::default(),
        cpu: Default::default(),
        telemetry: Default::default(),
        ram_hist: Vec::with_capacity(HIST_CAP),
        cpu_hist: Vec::with_capacity(HIST_CAP),
        cpu_temp_hist: Vec::with_capacity(HIST_CAP),
        logs: vec!["Loading log...".into()],
        log_scroll: 0,
        log_follow: true,
        status: "Ready.".into(),
        status_ok: true,
        busy: false,
        last_bench: None,
        sessions,
        active_session,
        show_sessions: false,
        session_selected: 0,
        input: String::new(),
        chat_streaming: false,
        chat_thinking: false,
        last_chat_tps: None,
        chat_scroll: 0,
        show_api_key: false,
        api_key: None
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
    let tx_sys = tx.clone();
    std::thread::spawn(move || loop {
        let url = shared_url.lock().unwrap().clone();
        let _ = tx_sys.send(WorkerEvent::Health(strata::fetch_health(&url)));
        let _ = tx_sys.send(WorkerEvent::Mem(strata::read_mem_stats()));
        let _ = tx_sys.send(WorkerEvent::Cpu(strata::read_cpu_stats()));
        std::thread::sleep(Duration::from_millis(1000));
    });

    let tx_gpu = tx.clone();
    std::thread::spawn(move || loop {
        let _ = tx_gpu.send(WorkerEvent::Gpu(strata::read_multi_gpu_stats()));
        std::thread::sleep(Duration::from_millis(1500));
    });

    std::thread::spawn(move || loop {
        let path = shared_log.lock().unwrap().clone();
        if let Some(p) = path {
            let (lines, tel) = strata::tail_log_with_telemetry(&p, 200);
            let _ = tx.send(WorkerEvent::Logs(lines, tel));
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

fn persist_active_session(app: &mut App) {
    if app.active_session.messages.is_empty() {
        return;
    }
    app.active_session.touch();
    chats::save(&app.active_session);
    app.sessions = chats::load_all();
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
                    if let Some((role, body)) = app.active_session.messages.last_mut() {
                        if role == "assistant" {
                            body.push_str(&text);
                        }
                    }
                    let total_lines: usize = app
                        .active_session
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
                        persist_active_session(app);
                    }
                }
                WorkerEvent::Health(h) => app.health = h,
                WorkerEvent::Gpu(g) => {
                    for stats in &g {
                        let history = app
                            .gpu_histories
                            .entry(stats.id.clone())
                            .or_insert_with(GpuHistory::default);
                        push_hist(&mut history.util, stats.util_pct as u64);

                        if let Some(pct) = stats
                            .mem_used_mib
                            .checked_mul(100)
                            .and_then(|used| used.checked_div(stats.mem_total_mib))
                        {
                            push_hist(&mut history.vram_pct, pct);
                        }
                    }
                    app.gpu = g;
                }
                WorkerEvent::Mem(m) => {
                    if let Some(pct) = (m.used_mib * 100).checked_div(m.total_mib) {
                        push_hist(&mut app.ram_hist, pct);
                    }
                    app.mem = m;
                }
                WorkerEvent::Cpu(c) => {
                    push_hist(&mut app.cpu_hist, c.util_pct);
                    push_hist(&mut app.cpu_temp_hist, c.temp_c);
                    app.cpu = c;
                }
                WorkerEvent::Logs(lines, tel) => {
                    let len = lines.len() as u16;
                    app.logs = lines;
                    app.telemetry = tel;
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

        // Global Ctrl+C quit
        if (key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')))
            || key.code == KeyCode::Char('\x03')
        {
            break;
        }
        if key.kind != KeyEventKind::Press {
            continue;
        }

        if app.show_gpu_picker {
            handle_gpu_picker_key(app, key.code);
            continue;
        }

        match app.tab {
            Tab::Chat => handle_chat_key(app, key.code, key.modifiers, &tx),
            Tab::Monitor => {
                if handle_monitor_key(app, key.code, &tx) {
                    break;
                }
            }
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
        KeyCode::Char('3') | KeyCode::Char('m') => app.tab = Tab::Monitor,
        KeyCode::Char('4') | KeyCode::Char('l') => {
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
        KeyCode::Char('C') => cycle_selected(app, "context"),
        KeyCode::Char('K') => cycle_selected(app, "kv"),
        KeyCode::Char('V') => cycle_selected(app, "vision"),
        KeyCode::Char('g') => {
            app.gpu_picker_selected = 0;
            app.show_gpu_picker = true;
        }
        KeyCode::Char('s') if !app.busy => {
            let gpu_arg = selected_gpu_arg(app);
            if let Some(name) = app.selected_preset().map(|p| p.name.clone()) {
                app.busy = true;
                strata::spawn_strata_action(tx.clone(), "start", name, gpu_arg);
            }
        }
        KeyCode::Char('x') if !app.busy => {
            if let Some(name) = app.selected_preset().map(|p| p.name.clone()) {
                app.busy = true;
                strata::spawn_strata_action(tx.clone(), "stop", name, None);
            }
        }
        KeyCode::Char('r') if !app.busy => {
            let gpu_arg = selected_gpu_arg(app);
            if let Some(name) = app.selected_preset().map(|p| p.name.clone()) {
                app.busy = true;
                strata::spawn_strata_action(tx.clone(), "restart", name, gpu_arg);
            }
        }
        KeyCode::Char('t') if !app.busy => {
            let gpu_arg = selected_gpu_arg(app);
            if let Some(name) = app.selected_preset().map(|p| p.name.clone()) {
                app.busy = true;
                strata::spawn_strata_action(tx.clone(), "tune", name, gpu_arg);
            }
        }
        KeyCode::Char('b') if !app.busy => {
            if app.health.online && app.health.loaded {
                app.busy = true;
                let api_key = app.api_key_for_request();
                strata::spawn_benchmark(tx.clone(), app.base_url(), api_key);
            } else {
                app.status_ok = false;
                app.status = "Start a preset first (s) before benchmarking.".into();
            }
        }
        _ => {}
    }
    false
}

fn cycle_selected(app: &mut App, field: &str) {
    if let Some(p) = app.presets.get_mut(app.selected) {
        match strata::cycle_preset_field(p, field) {
            Ok(msg) => {
                app.status_ok = true;
                app.status = msg;
            }
            Err(e) => {
                app.status_ok = false;
                app.status = e;
            }
        }
    }
}

fn selected_gpu_arg(app: &App) -> Option<String> {
    if app.disabled_gpus.is_empty() {
        return app.selected_preset().and_then(|p| p.gpus.clone());
    }
    let indices: Vec<&str> = app
        .active_gpus()
        .into_iter()
        .filter_map(|g| g.id.split('-').nth(1))
        .collect();
    if indices.is_empty() {
        None
    } else {
        Some(indices.join(","))
    }
}

fn handle_gpu_picker_key(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Esc => app.show_gpu_picker = false,
        KeyCode::Up | KeyCode::Char('k') => {
            if app.gpu_picker_selected > 0 {
                app.gpu_picker_selected -= 1;
            }
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if app.gpu_picker_selected + 1 < app.gpu.len() {
                app.gpu_picker_selected += 1;
            }
        }
        KeyCode::Char(' ') => {
            if let Some(g) = app.gpu.get(app.gpu_picker_selected) {
                let id = g.id.clone();
                if !app.disabled_gpus.remove(&id) {
                    app.disabled_gpus.insert(id);
                }
            }
        }
        KeyCode::Enter => {
            let gpu_arg = selected_gpu_arg(app);
            if let Some(p) = app.presets.get_mut(app.selected) {
                match strata::save_preset_gpus(p, gpu_arg.clone()) {
                    Ok(()) => {
                        app.status_ok = true;
                        app.status = match gpu_arg {
                            Some(g) => format!("Selected GPUs saved: --gpu {g} (press r to apply)."),
                            None => "Selected GPUs reset to auto.".into(),
                        };
                    }
                    Err(e) => {
                        app.status_ok = false;
                        app.status = e;
                    }
                }
            }
            app.show_gpu_picker = false;
        }
        _ => {}
    }
}

fn handle_monitor_key(app: &mut App, code: KeyCode, tx: &Sender<WorkerEvent>) -> bool {
    match code {
        KeyCode::Char('q') => return true,
        KeyCode::Esc | KeyCode::Char('1') => app.tab = Tab::Dashboard,
        KeyCode::Tab => app.tab = app.tab.next(),
        KeyCode::Char('2') | KeyCode::Char('c') => app.tab = Tab::Chat,
        KeyCode::Char('4') | KeyCode::Char('l') => {
            app.log_follow = true;
            app.tab = Tab::Logs;
        }
        KeyCode::Char('g') => {
            app.gpu_picker_selected = 0;
            app.show_gpu_picker = true;
        }
        KeyCode::Char('b') if !app.busy && app.health.online && app.health.loaded => {
            app.busy = true;
            let api_key = app.api_key_for_request();
            strata::spawn_benchmark(tx.clone(), app.base_url(), api_key);
        }
        KeyCode::Char('k') => {
            app.show_api_key = !app.show_api_key;
            if app.show_api_key {
                if app
                    .api_key
                    .as_ref()
                    .is_some_and(|result| result.is_err())
                {
                    app.api_key = None;
                }
                app.load_api_key();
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
    if app.show_sessions {
        match code {
            KeyCode::Esc => app.show_sessions = false,
            KeyCode::Up | KeyCode::Char('k') => {
                if app.session_selected > 0 {
                    app.session_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if app.session_selected + 1 < app.sessions.len() {
                    app.session_selected += 1;
                }
            }
            KeyCode::Enter => {
                if let Some(sess) = app.sessions.get(app.session_selected).cloned() {
                    app.active_session = sess;
                    app.chat_scroll = 0;
                    app.show_sessions = false;
                    app.status_ok = true;
                    app.status = format!("Loaded '{}'.", app.active_session.title);
                }
            }
            KeyCode::Char('d') => {
                if let Some(sess) = app.sessions.get(app.session_selected).cloned() {
                    chats::delete(&sess.id);
                    app.sessions = chats::load_all();
                    if app.active_session.id == sess.id {
                        app.active_session = ChatSession::new();
                    }
                    if app.session_selected >= app.sessions.len() && app.session_selected > 0 {
                        app.session_selected -= 1;
                    }
                    app.status_ok = true;
                    app.status = format!("Deleted '{}'.", sess.title);
                }
            }
            KeyCode::Char('n') => {
                app.active_session = ChatSession::new();
                app.chat_scroll = 0;
                app.last_chat_tps = None;
                app.show_sessions = false;
                app.status_ok = true;
                app.status = "Started new chat.".into();
            }
            _ => {}
        }
        return;
    }

    match code {
        KeyCode::Esc => app.tab = Tab::Dashboard,
        KeyCode::Tab => app.tab = app.tab.next(),
        KeyCode::Char('o') if modifiers.contains(KeyModifiers::CONTROL) => {
            app.sessions = chats::load_all();
            app.session_selected = 0;
            app.show_sessions = true;
        }
        KeyCode::Char('n') if modifiers.contains(KeyModifiers::CONTROL) => {
            persist_active_session(app);
            app.active_session = ChatSession::new();
            app.chat_scroll = 0;
            app.last_chat_tps = None;
            app.status_ok = true;
            app.status = "Started new chat.".into();
        }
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
            app.active_session.messages.clear();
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
            app.active_session.messages.push(("user".into(), prompt));
            app.active_session.update_title_if_default();
            let history = app.active_session.messages.clone();
            app.active_session
                .messages
                .push(("assistant".into(), String::new()));
            app.chat_streaming = true;
            app.status_ok = true;
            app.status = "Generating...".into();
            let api_key = app.api_key_for_request();
            strata::spawn_chat_stream(
                tx.clone(),
                app.base_url(),
                history,
                app.chat_thinking,
                api_key,
            );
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
        KeyCode::Esc | KeyCode::Char('1') => app.tab = Tab::Dashboard,
        KeyCode::Tab => app.tab = app.tab.next(),
        KeyCode::Char('2') => app.tab = Tab::Chat,
        KeyCode::Char('3') => app.tab = Tab::Monitor,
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
