use crate::strata::{BenchResult, GpuStats, Health, MemStats, Preset};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Gauge, List, ListItem, ListState, Paragraph, Tabs, Wrap,
};
use ratatui::Frame;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Dashboard,
    Chat,
    Logs,
}

impl Tab {
    pub fn index(self) -> usize {
        match self {
            Tab::Dashboard => 0,
            Tab::Chat => 1,
            Tab::Logs => 2,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Tab::Dashboard => Tab::Chat,
            Tab::Chat => Tab::Logs,
            Tab::Logs => Tab::Dashboard,
        }
    }
}

pub struct App {
    pub tab: Tab,
    pub presets: Vec<Preset>,
    pub selected: usize,
    pub health: Health,
    pub gpu: Option<GpuStats>,
    pub mem: MemStats,
    pub logs: Vec<String>,
    pub log_scroll: u16,
    pub log_follow: bool,
    pub status: String,
    pub status_ok: bool,
    pub busy: bool,
    pub last_bench: Option<BenchResult>,
    pub messages: Vec<(String, String)>,
    pub input: String,
    pub chat_streaming: bool,
    pub chat_thinking: bool,
    pub last_chat_tps: Option<f64>,
    pub chat_scroll: u16,
}

impl App {
    pub fn selected_preset(&self) -> Option<&Preset> {
        self.presets.get(self.selected)
    }

    pub fn base_url(&self) -> String {
        self.selected_preset()
            .map(|p| p.base_url())
            .unwrap_or_else(|| "http://127.0.0.1:8080".into())
    }
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(2),
        ])
        .split(area);

    draw_header(f, chunks[0], app);

    match app.tab {
        Tab::Dashboard => draw_dashboard(f, chunks[1], app),
        Tab::Chat => draw_chat(f, chunks[1], app),
        Tab::Logs => draw_logs(f, chunks[1], app),
    }

    draw_footer(f, chunks[2], app);
}

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let titles = ["1 Dashboard", "2 Chat", "3 Logs"]
        .iter()
        .map(|t| Line::from(*t))
        .collect::<Vec<_>>();

    let (state_label, state_color) = if app.health.online && app.health.loaded {
        ("ONLINE", Color::Green)
    } else if app.busy {
        ("WORKING", Color::Yellow)
    } else {
        ("OFFLINE", Color::Red)
    };

    let tabs = Tabs::new(titles)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(Span::styled(
                    format!(" strata-tui  [{state_label}] "),
                    Style::default()
                        .fg(state_color)
                        .add_modifier(Modifier::BOLD),
                )),
        )
        .select(app.tab.index())
        .style(Style::default().fg(Color::DarkGray))
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );

    f.render_widget(tabs, area);
}

fn draw_dashboard(f: &mut Frame, area: Rect, app: &App) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(area);

    // Left: Presets list
    let items: Vec<ListItem> = if app.presets.is_empty() {
        vec![ListItem::new("No presets in ~/.config/strata/launch-presets")]
    } else {
        app.presets
            .iter()
            .map(|p| {
                let model = p.model.as_deref().unwrap_or("-");
                let kv = p.kv.as_deref().unwrap_or("-");
                let line = Line::from(vec![
                    Span::styled(
                        &p.name,
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("  {model} · {} · {kv}", p.ctx_label()),
                        Style::default().fg(Color::Gray),
                    ),
                ]);
                ListItem::new(line)
            })
            .collect()
    };

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Presets (j/k) "),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    if !app.presets.is_empty() {
        state.select(Some(app.selected));
    }
    f.render_stateful_widget(list, cols[0], &mut state);

    // Right: Server info + gauges + benchmark
    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(6),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(4),
        ])
        .split(cols[1]);

    let model_str = if app.health.online && !app.health.model.is_empty() {
        format!("{} (ctx {})", app.health.model, app.health.max_context)
    } else {
        "not running".into()
    };
    let preset_flags = app
        .selected_preset()
        .map(|p| {
            format!(
                "kv={}  mtp={}  parallel={}  vision={}",
                p.kv.as_deref().unwrap_or("-"),
                p.mtp.as_deref().unwrap_or("-"),
                p.parallel.unwrap_or(1),
                p.vision.as_deref().unwrap_or("-"),
            )
        })
        .unwrap_or_default();

    let info_lines = vec![
        Line::from(vec![
            Span::styled("Endpoint: ", Style::default().fg(Color::Gray)),
            Span::styled(format!("{}/v1", app.base_url()), Style::default().fg(Color::Cyan)),
        ]),
        Line::from(vec![
            Span::styled("Loaded:   ", Style::default().fg(Color::Gray)),
            Span::raw(model_str),
        ]),
        Line::from(vec![
            Span::styled("Flags:    ", Style::default().fg(Color::Gray)),
            Span::raw(preset_flags),
        ]),
        Line::from(vec![
            Span::styled("GPU:      ", Style::default().fg(Color::Gray)),
            Span::raw(match &app.gpu {
                Some(g) => format!(
                    "{} · {}°C · {:.0}W · {}% · {} MHz",
                    g.name.replace("NVIDIA GeForce ", ""),
                    g.temp_c,
                    g.power_w,
                    g.util_pct,
                    g.sm_mhz
                ),
                None => "not detected".into(),
            }),
        ]),
    ];

    f.render_widget(
        Paragraph::new(info_lines)
            .block(Block::default().borders(Borders::ALL).title(" Server "))
            .wrap(Wrap { trim: true }),
        right[0],
    );

    // VRAM gauge
    let (vram_ratio, vram_label) = match &app.gpu {
        Some(g) if g.mem_total_mib > 0 => (
            (g.mem_used_mib as f64 / g.mem_total_mib as f64).clamp(0.0, 1.0),
            format!("{} / {} MiB", g.mem_used_mib, g.mem_total_mib),
        ),
        _ => (0.0, "n/a".into()),
    };
    f.render_widget(
        Gauge::default()
            .block(Block::default().borders(Borders::ALL).title(" VRAM "))
            .gauge_style(Style::default().fg(Color::Magenta))
            .ratio(vram_ratio)
            .label(vram_label),
        right[1],
    );

    // RAM gauge
    let ram_ratio = if app.mem.total_mib > 0 {
        (app.mem.used_mib as f64 / app.mem.total_mib as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    f.render_widget(
        Gauge::default()
            .block(Block::default().borders(Borders::ALL).title(" RAM "))
            .gauge_style(Style::default().fg(Color::Blue))
            .ratio(ram_ratio)
            .label(format!(
                "{:.1} / {:.1} GiB",
                app.mem.used_mib as f64 / 1024.0,
                app.mem.total_mib as f64 / 1024.0
            )),
        right[2],
    );

    // Swap gauge
    let swap_ratio = if app.mem.swap_total_mib > 0 {
        (app.mem.swap_used_mib as f64 / app.mem.swap_total_mib as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    f.render_widget(
        Gauge::default()
            .block(Block::default().borders(Borders::ALL).title(" Swap "))
            .gauge_style(Style::default().fg(Color::Yellow))
            .ratio(swap_ratio)
            .label(format!(
                "{:.1} / {:.1} GiB",
                app.mem.swap_used_mib as f64 / 1024.0,
                app.mem.swap_total_mib as f64 / 1024.0
            )),
        right[3],
    );

    // Last benchmark
    let bench_lines = match &app.last_bench {
        Some(b) => vec![
            Line::from(vec![
                Span::styled("Decode:  ", Style::default().fg(Color::Gray)),
                Span::styled(
                    format!("{:.1} tok/s", b.decode_tps),
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!("  ({} tokens)", b.tokens)),
            ]),
            Line::from(vec![
                Span::styled("Prefill: ", Style::default().fg(Color::Gray)),
                Span::raw(format!("{:.1} tok/s  (TTFT {:.0} ms)", b.prefill_tps, b.ttft_ms)),
            ]),
            Line::from(vec![
                Span::styled("Drafts:  ", Style::default().fg(Color::Gray)),
                Span::raw(format!("{}/{} accepted", b.draft_acc, b.draft_n)),
            ]),
        ],
        None => vec![Line::from(Span::styled(
            "Press b to run a 256-token benchmark.",
            Style::default().fg(Color::DarkGray),
        ))],
    };
    f.render_widget(
        Paragraph::new(bench_lines)
            .block(Block::default().borders(Borders::ALL).title(" Benchmark ")),
        right[4],
    );
}

fn draw_chat(f: &mut Frame, area: Rect, app: &App) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(5), Constraint::Length(3)])
        .split(area);

    let mut lines: Vec<Line> = Vec::new();
    if app.messages.is_empty() {
        lines.push(Line::from(Span::styled(
            "Type a prompt and hit Enter. Ctrl+T toggles thinking. Ctrl+L clears.",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for (role, content) in &app.messages {
            let (tag, color) = if role == "user" {
                ("you", Color::Cyan)
            } else {
                ("strata", Color::Green)
            };
            lines.push(Line::from(Span::styled(
                format!("{tag}:"),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )));
            for l in content.lines() {
                lines.push(Line::from(Span::raw(l.to_string())));
            }
            lines.push(Line::from(""));
        }
    }

    let tps_badge = match app.last_chat_tps {
        Some(tps) if tps > 0.0 => format!(" {tps:.1} tok/s "),
        _ => String::new(),
    };
    let think_badge = if app.chat_thinking { "think:on" } else { "think:off" };
    let title = format!(" Chat [{think_badge}]{tps_badge}");

    let chat_box = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(title))
        .wrap(Wrap { trim: false })
        .scroll((app.chat_scroll, 0));
    f.render_widget(chat_box, rows[0]);

    let prompt_title = if app.chat_streaming {
        " Streaming... "
    } else {
        " Prompt (Enter to send) "
    };
    f.render_widget(
        Paragraph::new(app.input.as_str())
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Cyan))
                    .title(prompt_title),
            )
            .wrap(Wrap { trim: false }),
        rows[1],
    );
}

fn draw_logs(f: &mut Frame, area: Rect, app: &App) {
    let title = app
        .selected_preset()
        .map(|p| {
            let mode = if app.log_follow { "follow" } else { "paused" };
            format!(" Logs: {} [{mode}] ", p.log_path().display())
        })
        .unwrap_or_else(|| " Logs ".into());

    let lines: Vec<Line> = app
        .logs
        .iter()
        .map(|l| Line::from(l.as_str()))
        .collect();

    let para = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(title))
        .wrap(Wrap { trim: false })
        .scroll((app.log_scroll, 0));
    f.render_widget(para, area);
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let hints = match app.tab {
        Tab::Dashboard => "s start  x stop  r restart  b bench  c chat  l logs  Tab switch  q quit",
        Tab::Chat => "Enter send  Ctrl+T thinking  Ctrl+L clear  Esc dashboard  Tab switch",
        Tab::Logs => "j/k scroll  G follow  Esc dashboard  Tab switch  q quit",
    };
    let status_color = if app.status_ok {
        Color::Green
    } else {
        Color::Red
    };
    let lines = vec![
        Line::from(Span::styled(&app.status, Style::default().fg(status_color))),
        Line::from(Span::styled(hints, Style::default().fg(Color::DarkGray))),
    ];
    f.render_widget(Paragraph::new(lines), area);
}
