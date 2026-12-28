use crate::chats::ChatSession;
use crate::strata::{BenchResult, EngineTelemetry, GpuStats, Health, MemStats, CpuStats, Preset};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, LineGauge, List, ListItem, ListState, Padding, Paragraph,
    RenderDirection, Sparkline, Wrap,
};
use ratatui::Frame;
use std::collections::{HashMap, HashSet};
use std::process::Command;

// Catppuccin Mocha palette (transparent-terminal friendly)
const TEXT: Color = Color::Rgb(205, 214, 244);
const SUBTEXT: Color = Color::Rgb(166, 173, 200);
const DIM: Color = Color::Rgb(108, 112, 134);
const BORDER: Color = Color::Rgb(88, 91, 112);
const SURFACE: Color = Color::Rgb(49, 50, 68);
const GREEN: Color = Color::Rgb(166, 227, 161);
const RED: Color = Color::Rgb(243, 139, 168);
const YELLOW: Color = Color::Rgb(249, 226, 175);
const BLUE: Color = Color::Rgb(137, 180, 250);
const MAUVE: Color = Color::Rgb(203, 166, 247);
const PEACH: Color = Color::Rgb(250, 179, 135);
const TEAL: Color = Color::Rgb(148, 226, 213);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Dashboard,
    Chat,
    Monitor,
    Logs,
}

impl Tab {
    pub fn next(self) -> Self {
        match self {
            Tab::Dashboard => Tab::Chat,
            Tab::Chat => Tab::Monitor,
            Tab::Monitor => Tab::Logs,
            Tab::Logs => Tab::Dashboard,
        }
    }
}

pub struct App {
    pub tab: Tab,
    pub presets: Vec<Preset>,
    pub selected: usize,
    pub health: Health,
    pub gpu: Vec<GpuStats>,
    pub disabled_gpus: HashSet<String>,
    pub show_gpu_picker: bool,
    pub gpu_picker_selected: usize,
    pub gpu_histories: HashMap<String, GpuHistory>,
    pub mem: MemStats,
    pub cpu: CpuStats,
    pub telemetry: EngineTelemetry,
    pub ram_hist: Vec<u64>,
    pub cpu_hist: Vec<u64>,
    pub cpu_temp_hist: Vec<u64>,
    pub logs: Vec<String>,
    pub log_scroll: u16,
    pub log_follow: bool,
    pub status: String,
    pub status_ok: bool,
    pub busy: bool,
    pub last_bench: Option<BenchResult>,
    // Multi-chat sessions
    pub sessions: Vec<ChatSession>,
    pub active_session: ChatSession,
    pub show_sessions: bool,
    pub session_selected: usize,
    pub input: String,
    pub chat_streaming: bool,
    pub chat_thinking: bool,
    pub last_chat_tps: Option<f64>,
    pub chat_scroll: u16,
    // monitor tab, benchmarking and chat
    pub show_api_key: bool,
    pub api_key: Option<Result<String, String>>,
}

#[derive(Default)]
pub struct GpuHistory {
    pub util: Vec<u64>,
    pub vram_pct: Vec<u64>,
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

    pub fn active_gpus(&self) -> Vec<&GpuStats> {
        self.gpu
            .iter()
            .filter(|g| !self.disabled_gpus.contains(&g.id))
            .collect()
    }

    pub fn load_api_key(&mut self) {
        if self.api_key.is_some() {
            return;
        }

        let result = Command::new("strata")
            .args(["launch", "--show-key"])
            .output()
            .map_err(|error| format!("Failed to run strata launch --show-key: {error}"))
            .and_then(|output| {
                if output.status.success() {
                    parse_api_key_output(&output.stdout)
                } else {
                    let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    Err(if error.is_empty() {
                        format!("strata launch --show-key exited with {}", output.status)
                    } else {
                        error
                    })
                }
            });
        self.api_key = Some(result);
    }

    pub fn api_key_for_request(&mut self) -> Option<String> {
        self.load_api_key();
        self.api_key
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .cloned()
    }
}

fn parse_api_key_output(stdout: &[u8]) -> Result<String, String> {
    let key = String::from_utf8_lossy(stdout).trim().to_string();
    if key.is_empty() {
        Err("strata launch --show-key returned an empty key".into())
    } else {
        Ok(key)
    }
}

fn rounded_block(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(SUBTEXT).add_modifier(Modifier::BOLD),
        ))
}

fn keycap(key: &str, label: &str) -> Vec<Span<'static>> {
    vec![
        Span::styled(
            format!(" {key} "),
            Style::default()
                .fg(TEXT)
                .bg(SURFACE)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" {label}  "), Style::default().fg(DIM)),
    ]
}

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(area);

    draw_header(f, chunks[0], app);

    match app.tab {
        Tab::Dashboard => draw_dashboard(f, chunks[1], app),
        Tab::Chat => draw_chat(f, chunks[1], app),
        Tab::Monitor => draw_monitor(f, chunks[1], app),
        Tab::Logs => draw_logs(f, chunks[1], app),
    }

    draw_footer(f, chunks[2], app);
}

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let (dot_color, state_label) = if app.health.online && app.health.loaded {
        (GREEN, "online")
    } else if app.busy {
        (YELLOW, "working")
    } else {
        (RED, "offline")
    };

    let tab_span = |label: &str, active: bool| {
        if active {
            Span::styled(
                format!(" {label} "),
                Style::default()
                    .fg(Color::Rgb(30, 30, 46))
                    .bg(MAUVE)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(format!(" {label} "), Style::default().fg(DIM))
        }
    };

    let narrow = area.width < 68;
    let t1 = if narrow { "1 Dash" } else { "1 Dashboard" };
    let t3 = if narrow { "3 Mon" } else { "3 Monitor" };

    let top = Line::from(vec![
        Span::styled(
            "strata-tui",
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ● ", Style::default().fg(dot_color)),
        Span::styled(state_label, Style::default().fg(dot_color)),
        Span::raw("  "),
        tab_span(t1, app.tab == Tab::Dashboard),
        Span::raw(" "),
        tab_span("2 Chat", app.tab == Tab::Chat),
        Span::raw(" "),
        tab_span(t3, app.tab == Tab::Monitor),
        Span::raw(" "),
        tab_span("4 Logs", app.tab == Tab::Logs),
    ]);

    let sep = Line::from(Span::styled(
        "─".repeat(area.width as usize),
        Style::default().fg(BORDER),
    ));

    f.render_widget(Paragraph::new(vec![top, sep]), area);
}

fn draw_dashboard(f: &mut Frame, area: Rect, app: &App) {
    if app.show_gpu_picker {
        draw_gpu_picker(f, area, app);
        return;
    }

    let active_count = app.active_gpus().len();
    let server_h = active_count.saturating_add(5).clamp(7, u16::MAX as usize) as u16;

    if area.width < 92 {
        let preset_h = (app.presets.len().clamp(1, 5) + 2) as u16;
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(preset_h),
                Constraint::Length(server_h),
                Constraint::Length(8),
                Constraint::Length(5),
                Constraint::Min(0),
            ])
            .split(area);

        draw_presets(f, rows[0], app);
        draw_server_info(f, rows[1], app);
        draw_telemetry(f, rows[2], app);
        draw_benchmark(f, rows[3], app);
    } else {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
            .split(area);

        draw_presets(f, cols[0], app);

        let right = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(server_h),
                Constraint::Length(8),
                Constraint::Length(5),
                Constraint::Min(0),
            ])
            .split(cols[1]);

        draw_server_info(f, right[0], app);
        draw_telemetry(f, right[1], app);
        draw_benchmark(f, right[2], app);
    }
}

fn draw_presets(f: &mut Frame, area: Rect, app: &App) {
    let items: Vec<ListItem> = if app.presets.is_empty() {
        vec![ListItem::new(Span::styled(
            "No presets found in ~/.config/strata/launch-presets",
            Style::default().fg(DIM),
        ))]
    } else {
        app.presets
            .iter()
            .map(|p| {
                let model = p.model.as_deref().unwrap_or("-");
                let kv = p.kv.as_deref().unwrap_or("-");
                ListItem::new(Line::from(vec![
                    Span::styled(
                        &p.name,
                        Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("  {model} · {} · {kv}", p.ctx_label()),
                        Style::default().fg(SUBTEXT),
                    ),
                ]))
            })
            .collect()
    };

    let list = List::new(items)
        .block(rounded_block("Presets"))
        .highlight_style(
            Style::default()
                .bg(SURFACE)
                .fg(MAUVE)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    if !app.presets.is_empty() {
        state.select(Some(app.selected));
    }
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_server_info(f: &mut Frame, area: Rect, app: &App) {
    let model_str = if app.health.online && !app.health.model.is_empty() {
        format!(
            "{}  ({}K ctx)",
            app.health.model,
            app.health.max_context / 1024
        )
    } else {
        "stopped".into()
    };
    let preset_flags = app
        .selected_preset()
        .map(|p| {
            format!(
                "ctx: {} [C]  kv: {} [K]  vis: {} [V]  mtp: {}",
                p.ctx_label(),
                p.kv.as_deref().unwrap_or("-"),
                p.vision.as_deref().unwrap_or("-"),
                p.mtp.as_deref().unwrap_or("-"),
            )
        })
        .unwrap_or_default();

    let mut lines = vec![
        Line::from(vec![
            Span::styled("endpoint  ", Style::default().fg(DIM)),
            Span::styled(format!("{}/v1", app.base_url()), Style::default().fg(BLUE)),
        ]),
        Line::from(vec![
            Span::styled("model     ", Style::default().fg(DIM)),
            Span::styled(model_str, Style::default().fg(TEXT)),
        ]),
        Line::from(vec![
            Span::styled("flags     ", Style::default().fg(DIM)),
            Span::styled(preset_flags, Style::default().fg(SUBTEXT)),
        ]),
    ];

    let active = app.active_gpus();
    let continuation_indent = "\u{00a0}".repeat(10);
    if active.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("gpu       ", Style::default().fg(DIM)),
            Span::styled("none selected (press g)", Style::default().fg(TEAL)),
        ]));
    } else {
        for (index, gpu) in active.iter().enumerate() {
            let temp = gpu
                .temp_c
                .map(|t| format!("{t}°C"))
                .unwrap_or_else(|| "—".into());
            let short_name = if gpu.vendor == "nvidia" {
                gpu.name.replace("NVIDIA GeForce ", "")
            } else if gpu.vendor == "amd" {
                gpu.name.replace("AMD Radeon ", "")
            } else {
                gpu.name.clone()
            };
            let label = if index == 0 {
                "gpu       "
            } else {
                continuation_indent.as_str()
            };
            lines.push(Line::from(vec![
                Span::styled(label, Style::default().fg(DIM)),
                Span::styled(
                    format!(
                        "{short_name} · {temp} · {:.0}W · {}% · {} MHz",
                        gpu.power_w, gpu.util_pct, gpu.sm_mhz
                    ),
                    Style::default().fg(TEAL),
                ),
            ]));
        }
    }

    f.render_widget(
        Paragraph::new(lines)
            .block(rounded_block("Server"))
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn draw_telemetry(f: &mut Frame, area: Rect, app: &App) {
    let block = rounded_block("Memory");
    let inner = block.inner(area);
    f.render_widget(block, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Length(2),
        ])
        .split(inner);

    let active = app.active_gpus();
    let used_mib: u64 = active.iter().map(|g| g.mem_used_mib).sum();
    let total_mib: u64 = active.iter().map(|g| g.mem_total_mib).sum();
    let (vram_ratio, vram_text) = if total_mib > 0 {
        let r = (used_mib as f64 / total_mib as f64).clamp(0.0, 1.0);
        (
            r,
            format!(
                "{} / {} MiB  ({:.0}%)",
                used_mib,
                total_mib,
                r * 100.0
            ),
        )
    } else {
        (0.0, "n/a".into())
    };
    render_metric_row(f, rows[0], "VRAM", &vram_text, vram_ratio, MAUVE);

    let ram_ratio = if app.mem.total_mib > 0 {
        (app.mem.used_mib as f64 / app.mem.total_mib as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    render_metric_row(
        f,
        rows[1],
        "RAM",
        &format!(
            "{:.1} / {:.1} GiB  ({:.0}%)",
            app.mem.used_mib as f64 / 1024.0,
            app.mem.total_mib as f64 / 1024.0,
            ram_ratio * 100.0
        ),
        ram_ratio,
        BLUE,
    );

    let swap_ratio = if app.mem.swap_total_mib > 0 {
        (app.mem.swap_used_mib as f64 / app.mem.swap_total_mib as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    render_metric_row(
        f,
        rows[2],
        "Swap",
        &format!(
            "{:.1} / {:.1} GiB  ({:.0}%)",
            app.mem.swap_used_mib as f64 / 1024.0,
            app.mem.swap_total_mib as f64 / 1024.0,
            swap_ratio * 100.0
        ),
        swap_ratio,
        PEACH,
    );
}

fn render_metric_row(f: &mut Frame, area: Rect, label: &str, value: &str, ratio: f64, color: Color) {
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let pad = (split[0].width as usize).saturating_sub(label.len() + value.len());
    let header = Line::from(vec![
        Span::styled(
            label,
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" ".repeat(pad)),
        Span::styled(value, Style::default().fg(SUBTEXT)),
    ]);
    f.render_widget(Paragraph::new(header), split[0]);

    let gauge = LineGauge::default()
        .filled_style(Style::default().fg(color))
        .unfilled_style(Style::default().fg(SURFACE))
        .line_set(symbols::line::THICK)
        .ratio(ratio)
        .label("");
    f.render_widget(gauge, split[1]);
}

fn draw_benchmark(f: &mut Frame, area: Rect, app: &App) {
    let lines = match &app.last_bench {
        Some(b) => vec![
            Line::from(vec![
                Span::styled("decode   ", Style::default().fg(DIM)),
                Span::styled(
                    format!("{:.1} tok/s", b.decode_tps),
                    Style::default().fg(GREEN).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  ({} tokens)", b.tokens),
                    Style::default().fg(SUBTEXT),
                ),
            ]),
            Line::from(vec![
                Span::styled("prefill  ", Style::default().fg(DIM)),
                Span::styled(
                    format!("{:.1} tok/s  (TTFT {:.0} ms)", b.prefill_tps, b.ttft_ms),
                    Style::default().fg(TEXT),
                ),
            ]),
            Line::from(vec![
                Span::styled("drafts   ", Style::default().fg(DIM)),
                Span::styled(
                    format!("{}/{} accepted", b.draft_acc, b.draft_n),
                    Style::default().fg(SUBTEXT),
                ),
            ]),
        ],
        None => vec![
            Line::from(""),
            Line::from(vec![
                Span::styled("Press ", Style::default().fg(DIM)),
                Span::styled(" b ", Style::default().fg(TEXT).bg(SURFACE)),
                Span::styled(" to run a 256-token speed check.", Style::default().fg(DIM)),
            ]),
        ],
    };

    f.render_widget(Paragraph::new(lines).block(rounded_block("Benchmark")), area);
}

fn draw_monitor(f: &mut Frame, area: Rect, app: &App) {
    if app.show_gpu_picker {
        draw_gpu_picker(f, area, app);
        return;
    }

    let active = app.active_gpus();
    let gpu_height = active.len().saturating_mul(5).clamp(5, u16::MAX as usize) as u16;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8),
            Constraint::Length(gpu_height),
            Constraint::Length(5),
            Constraint::Length(8),
            Constraint::Min(0),
        ])
        .split(area);

    let t = &app.telemetry;
    let hit = t
        .hit_rate_pct
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "—".into());
    let pcie = t
        .pcie_gb_s
        .map(|v| format!("{v:.1} GB/s"))
        .unwrap_or_else(|| "—".into());
    let cpu = t
        .cpu_pool_gb_s
        .map(|v| format!("{v:.1} GB/s"))
        .unwrap_or_else(|| "—".into());
    let last_dec = t
        .last_decode_tps
        .map(|v| format!("{v:.1} tok/s"))
        .unwrap_or_else(|| "—".into());
    let last_pre = t
        .last_prompt_tps
        .map(|v| format!("{v:.1} tok/s"))
        .unwrap_or_else(|| "—".into());

    let engine_lines = vec![
        Line::from(vec![
            Span::styled("experts   ", Style::default().fg(DIM)),
            Span::styled(
                if t.expert_slots.is_empty() {
                    "—"
                } else {
                    &t.expert_slots
                },
                Style::default().fg(TEXT),
            ),
        ]),
        Line::from(vec![
            Span::styled("hit rate  ", Style::default().fg(DIM)),
            Span::styled(hit, Style::default().fg(GREEN).add_modifier(Modifier::BOLD)),
            Span::styled("   conv cache  ", Style::default().fg(DIM)),
            Span::styled(
                if t.conv_cache.is_empty() {
                    "—"
                } else {
                    &t.conv_cache
                },
                Style::default().fg(SUBTEXT),
            ),
        ]),
        Line::from(vec![
            Span::styled("bandwidth ", Style::default().fg(DIM)),
            Span::styled(format!("PCIe {pcie}  ·  CPU {cpu}"), Style::default().fg(TEAL)),
        ]),
        Line::from(vec![
            Span::styled("pcie_frac ", Style::default().fg(DIM)),
            Span::styled(
                if t.pcie_frac.is_empty() {
                    "—"
                } else {
                    &t.pcie_frac
                },
                Style::default().fg(SUBTEXT),
            ),
            Span::styled("   drafts  ", Style::default().fg(DIM)),
            Span::styled(
                if t.last_drafts.is_empty() {
                    "—"
                } else {
                    &t.last_drafts
                },
                Style::default().fg(SUBTEXT),
            ),
        ]),
        Line::from(vec![
            Span::styled("last req  ", Style::default().fg(DIM)),
            Span::styled(
                format!("{last_dec} decode  ·  {last_pre} prefill"),
                Style::default().fg(BLUE),
            ),
        ]),
    ];
    f.render_widget(
        Paragraph::new(engine_lines).block(rounded_block("Engine Telemetry")),
        rows[0],
    );

    if active.is_empty() {
        f.render_widget(
            Paragraph::new("No GPU selected (press g)").block(rounded_block("GPU Telemetry")),
            rows[1],
        );
    } else {
        let gpu_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![Constraint::Length(5); active.len()])
            .split(rows[1]);

        for (gpu, row) in active.iter().zip(gpu_rows.iter()) {
            let charts = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(*row);
            let display_name = gpu
                .name
                .strip_prefix("NVIDIA GeForce ")
                .unwrap_or(&gpu.name)
                .strip_prefix("AMD Radeon ")
                .unwrap_or(&gpu.name);
            let history = app.gpu_histories.get(&gpu.id);
            let util_history = history.map(|h| h.util.as_slice()).unwrap_or(&[]);
            let vram_history = history.map(|h| h.vram_pct.as_slice()).unwrap_or(&[]);
            let vram_pct = gpu
                .mem_used_mib
                .checked_mul(100)
                .and_then(|v| v.checked_div(gpu.mem_total_mib));
            let vram_label = vram_pct
                .map(|pct| format!("{pct}%"))
                .unwrap_or_else(|| "n/a".into());
            let util_title = format!("{display_name} Util ({}%)", gpu.util_pct);
            let util_block = rounded_block(&util_title);
            let util_data =
                right_aligned_history(util_history, util_block.inner(charts[0]).width as usize);
            let vram_title = format!("{display_name} VRAM ({vram_label})");
            let vram_block = rounded_block(&vram_title);
            let vram_data =
                right_aligned_history(vram_history, vram_block.inner(charts[1]).width as usize);

            f.render_widget(
                Sparkline::default()
                    .block(util_block)
                    .data(util_data)
                    .max(100)
                    .direction(RenderDirection::RightToLeft)
                    .style(Style::default().fg(GREEN)),
                charts[0],
            );
            f.render_widget(
                Sparkline::default()
                    .block(vram_block)
                    .data(vram_data)
                    .max(100)
                    .direction(RenderDirection::RightToLeft)
                    .style(Style::default().fg(MAUVE)),
                charts[1],
            );
        }
    }

    let cpu_charts = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(rows[2]);
    let cpu_util_title = format!("CPU Util ({}%)", app.cpu.util_pct);
    let cpu_util_block = rounded_block(&cpu_util_title);
    let cpu_util_data = right_aligned_history(
        &app.cpu_hist,
        cpu_util_block.inner(cpu_charts[0]).width as usize,
    );
    let cpu_temp_title = format!("CPU Temp ({}°C)", app.cpu.temp_c);
    let cpu_temp_block = rounded_block(&cpu_temp_title);
    let cpu_temp_data = right_aligned_history(
        &app.cpu_temp_hist,
        cpu_temp_block.inner(cpu_charts[1]).width as usize,
    );
    f.render_widget(
        Sparkline::default()
            .block(cpu_util_block)
            .data(cpu_util_data)
            .max(100)
            .direction(RenderDirection::RightToLeft)
            .style(Style::default().fg(BLUE)),
        cpu_charts[0],
    );
    f.render_widget(
        Sparkline::default()
            .block(cpu_temp_block)
            .data(cpu_temp_data)
            .max(120)
            .direction(RenderDirection::RightToLeft)
            .style(Style::default().fg(PEACH)),
        cpu_charts[1],
    );

    let cpu_charts = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(rows[2]);
    let cpu_util_title = format!("CPU Util ({}%)", app.cpu.util_pct);
    let cpu_util_block = rounded_block(&cpu_util_title);
    let cpu_util_data = right_aligned_history(
        &app.cpu_hist,
        cpu_util_block.inner(cpu_charts[0]).width as usize,
    );
    let cpu_temp_title = format!("CPU Temp ({}°C)", app.cpu.temp_c);
    let cpu_temp_block = rounded_block(&cpu_temp_title);
    let cpu_temp_data = right_aligned_history(
        &app.cpu_temp_hist,
        cpu_temp_block.inner(cpu_charts[1]).width as usize,
    );
    f.render_widget(
        Sparkline::default()
            .block(cpu_util_block)
            .data(cpu_util_data)
            .max(100)
            .direction(RenderDirection::RightToLeft)
            .style(Style::default().fg(BLUE)),
        cpu_charts[0],
    );
    f.render_widget(
        Sparkline::default()
            .block(cpu_temp_block)
            .data(cpu_temp_data)
            .max(120)
            .direction(RenderDirection::RightToLeft)
            .style(Style::default().fg(PEACH)),
        cpu_charts[1],
    );

    let ram_pct = app
        .mem
        .used_mib
        .checked_mul(100)
        .and_then(|v| v.checked_div(app.mem.total_mib))
        .unwrap_or(0);
    f.render_widget(
        Sparkline::default()
            .block(rounded_block(&format!("RAM ({ram_pct}%)")))
            .data(&app.ram_hist)
            .max(100)
            .style(Style::default().fg(BLUE)),
        rows[3],
    );

    let (api_key_display, api_key_color) = if app.show_api_key {
        match app.api_key.as_ref() {
            Some(Ok(key)) => (key.clone(), BLUE),
            Some(Err(error)) => (format!("unavailable: {error}"), RED),
            None => ("unavailable: key not loaded".into(), RED),
        }
    } else {
        ("••••••••••••".into(), BLUE)
    };

    let connect_lines = vec![
        Line::from(vec![
            Span::styled("OpenAI     ", Style::default().fg(DIM)),
            Span::styled(format!("{}/v1", app.base_url()), Style::default().fg(BLUE)),
        ]),
        Line::from(vec![
            Span::styled("Anthropic  ", Style::default().fg(DIM)),
            Span::styled(app.base_url(), Style::default().fg(BLUE)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("API key  ", Style::default().fg(DIM)),
            Span::styled(api_key_display, Style::default().fg(api_key_color)),
            Span::styled(format!(" (press k to {})", if app.show_api_key {"hide"} else {"reveal"}), Style::default().fg(DIM))
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Connect apps:  ", Style::default().fg(DIM)),
            Span::styled("strata connect opencode --write", Style::default().fg(SUBTEXT)),
        ]),
        Line::from(vec![
            Span::styled("               ", Style::default().fg(DIM)),
            Span::styled("strata connect claude-code | codex | openclaw", Style::default().fg(DIM)),
        ]),
    ];
    f.render_widget(
        Paragraph::new(connect_lines)
            .block(rounded_block("Endpoints & Connect"))
            .wrap(Wrap { trim: true }),
        rows[4],
    );
}

fn right_aligned_history(history: &[u64], width: usize) -> Vec<Option<u64>> {
    let mut data: Vec<Option<u64>> = history
        .iter()
        .rev()
        .take(width)
        .copied()
        .map(Some)
        .collect();
    data.resize(width, None);
    data
}

fn draw_chat(f: &mut Frame, area: Rect, app: &App) {
    if app.show_sessions {
        draw_sessions_picker(f, area, app);
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(5), Constraint::Length(3)])
        .split(area);

    let mut lines: Vec<Line> = Vec::new();
    if app.active_session.messages.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Type a prompt below and press Enter.",
            Style::default().fg(DIM),
        )));
        lines.push(Line::from(Span::styled(
            "Chats auto-save. Ctrl+O opens saved chats, Ctrl+N starts a new one.",
            Style::default().fg(DIM),
        )));
    } else {
        for (role, content) in &app.active_session.messages {
            let (tag, color) = if role == "user" {
                ("you", BLUE)
            } else {
                ("strata", GREEN)
            };
            lines.push(Line::from(Span::styled(
                format!("▸ {tag}"),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )));
            if role == "user" {
                for l in content.lines() {
                    lines.push(Line::from(Span::styled(
                        l.to_string(),
                        Style::default().fg(TEXT),
                    )));
                }
            } else {
                lines.extend(render_markdown(content));
            }
            lines.push(Line::from(""));
        }
    }

    let tps_badge = match app.last_chat_tps {
        Some(tps) if tps > 0.0 => format!(" · {tps:.1} tok/s"),
        _ => String::new(),
    };
    let think_badge = if app.chat_thinking {
        "think:on"
    } else {
        "think:off"
    };
    let saved_count = app.sessions.len();
    let title = format!(
        "{} · {think_badge}{tps_badge} ({saved_count} saved)",
        app.active_session.title
    );

    f.render_widget(
        Paragraph::new(lines)
            .block(rounded_block(&title))
            .wrap(Wrap { trim: false })
            .scroll((app.chat_scroll, 0)),
        rows[0],
    );

    let prompt_title = if app.chat_streaming {
        "Streaming..."
    } else {
        "Prompt"
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(MAUVE))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            format!(" {prompt_title} "),
            Style::default().fg(MAUVE).add_modifier(Modifier::BOLD),
        ));
    let inner = input_block.inner(rows[1]);
    f.render_widget(
        Paragraph::new(Span::styled(app.input.as_str(), Style::default().fg(TEXT)))
            .block(input_block)
            .wrap(Wrap { trim: false }),
        rows[1],
    );

    if !app.chat_streaming && inner.width > 0 && inner.height > 0 {
        let len = app.input.chars().count() as u16;
        let w = inner.width;
        let cx = inner.x + (len % w);
        let cy = (inner.y + len / w).min(inner.y + inner.height - 1);
        f.set_cursor_position((cx, cy));
    }
}

fn draw_sessions_picker(f: &mut Frame, area: Rect, app: &App) {
    let items: Vec<ListItem> = if app.sessions.is_empty() {
        vec![ListItem::new(Span::styled(
            "No saved chats yet. Start chatting and they save automatically.",
            Style::default().fg(DIM),
        ))]
    } else {
        app.sessions
            .iter()
            .map(|s| {
                let n = s.messages.len();
                let is_cur = s.id == app.active_session.id;
                let marker = if is_cur { "● " } else { "  " };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        marker,
                        Style::default().fg(if is_cur { GREEN } else { DIM }),
                    ),
                    Span::styled(
                        &s.title,
                        Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("  ({n} msgs)"), Style::default().fg(DIM)),
                ]))
            })
            .collect()
    };

    let list = List::new(items)
        .block(rounded_block("Saved Chats  (Enter open · d delete · Esc close)"))
        .highlight_style(
            Style::default()
                .bg(SURFACE)
                .fg(MAUVE)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    if !app.sessions.is_empty() {
        state.select(Some(app.session_selected));
    }
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_logs(f: &mut Frame, area: Rect, app: &App) {
    let title = app
        .selected_preset()
        .map(|p| {
            let mode = if app.log_follow { "follow" } else { "paused" };
            format!("Logs · {mode} · {}", p.file_stem)
        })
        .unwrap_or_else(|| "Logs".into());

    let lines: Vec<Line> = app
        .logs
        .iter()
        .map(|l| Line::from(Span::styled(l.as_str(), Style::default().fg(SUBTEXT))))
        .collect();

    f.render_widget(
        Paragraph::new(lines)
            .block(rounded_block(&title))
            .wrap(Wrap { trim: false })
            .scroll((app.log_scroll, 0)),
        area,
    );
}

fn draw_gpu_picker(f: &mut Frame, area: Rect, app: &App) {
    let items: Vec<ListItem> = if app.gpu.is_empty() {
        vec![ListItem::new(Span::styled(
            "No GPUs detected.",
            Style::default().fg(DIM),
        ))]
    } else {
        app.gpu
            .iter()
            .map(|g| {
                let enabled = !app.disabled_gpus.contains(&g.id);
                let mark = if enabled { "[x] " } else { "[ ] " };
                let vram = if g.mem_total_mib > 0 {
                    format!("{} MiB", g.mem_total_mib)
                } else {
                    "n/a".into()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        mark,
                        Style::default().fg(if enabled { GREEN } else { DIM }),
                    ),
                    Span::styled(
                        format!("{}  ", g.id),
                        Style::default().fg(BLUE).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(&g.name, Style::default().fg(TEXT)),
                    Span::styled(format!("  ({vram})"), Style::default().fg(SUBTEXT)),
                ]))
            })
            .collect()
    };

    let list = List::new(items)
        .block(rounded_block("Select GPUs  (Space toggle · Enter save · Esc close)"))
        .highlight_style(
            Style::default()
                .bg(SURFACE)
                .fg(MAUVE)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut state = ListState::default();
    if !app.gpu.is_empty() {
        state.select(Some(app.gpu_picker_selected));
    }
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let status_color = if app.status_ok { GREEN } else { RED };
    let mut keys: Vec<Span> = Vec::new();
    if app.show_gpu_picker {
        for (k, l) in [
            ("j/k", "move"),
            ("Space", "toggle"),
            ("Enter", "save"),
            ("Esc", "close"),
        ] {
            keys.extend(keycap(k, l));
        }
    } else {
        match app.tab {
            Tab::Dashboard => {
                for (k, l) in [
                    ("s", "start"),
                    ("x", "stop"),
                    ("r", "restart"),
                    ("t", "tune"),
                    ("b", "bench"),
                    ("g", "gpus"),
                    ("c", "chat"),
                    ("q", "quit"),
                ] {
                    keys.extend(keycap(k, l));
                }
            }
            Tab::Chat if app.show_sessions => {
                for (k, l) in [
                    ("j/k", "move"),
                    ("Enter", "open"),
                    ("d", "delete"),
                    ("n", "new"),
                    ("Esc", "back"),
                ] {
                    keys.extend(keycap(k, l));
                }
            }
            Tab::Chat => {
                for (k, l) in [
                    ("Enter", "send"),
                    ("^N", "new"),
                    ("^O", "chats"),
                    ("^T", "think"),
                    ("^L", "clear"),
                    ("Esc", "back"),
                ] {
                    keys.extend(keycap(k, l));
                }
            }
            Tab::Monitor => {
                for (k, l) in [
                    ("g", "gpus"),
                    ("k", "api key"), ("b", "bench"),
                    ("l", "logs"),
                    ("c", "chat"),
                    ("q", "quit"),
                ] {
                    keys.extend(keycap(k, l));
                }
            }
            Tab::Logs => {
                for (k, l) in [("j/k", "scroll"), ("G", "follow"), ("Esc", "back"), ("q", "quit")] {
                    keys.extend(keycap(k, l));
                }
            }
        }
    }

    let lines = vec![
        Line::from(Span::styled(&app.status, Style::default().fg(status_color))),
        Line::from(""),
        Line::from(keys),
    ];
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
}

fn render_markdown(text: &str) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut in_code = false;

    for raw in text.lines() {
        let trimmed = raw.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            in_code = !in_code;
            if in_code {
                let lang = rest.trim();
                let header = if lang.is_empty() {
                    "─── code ───".to_string()
                } else {
                    format!("─── {lang} ───")
                };
                out.push(Line::from(Span::styled(header, Style::default().fg(DIM))));
            } else {
                out.push(Line::from(Span::styled(
                    "────────────",
                    Style::default().fg(DIM),
                )));
            }
            continue;
        }

        if in_code {
            out.push(Line::from(Span::styled(
                format!("  {raw}"),
                Style::default().fg(TEAL).bg(SURFACE),
            )));
            continue;
        }

        if let Some(h) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            out.push(Line::from(parse_inline(
                h,
                Style::default().fg(MAUVE).add_modifier(Modifier::BOLD),
            )));
            continue;
        }

        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let mut spans = vec![Span::styled("• ", Style::default().fg(BLUE))];
            spans.extend(parse_inline(item, Style::default().fg(TEXT)));
            out.push(Line::from(spans));
            continue;
        }

        out.push(Line::from(parse_inline(raw, Style::default().fg(TEXT))));
    }

    out
}

fn parse_inline(input: &str, base: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    let flush = |buf: &mut String, spans: &mut Vec<Span<'static>>, style: Style| {
        if !buf.is_empty() {
            spans.push(Span::styled(std::mem::take(buf), style));
        }
    };

    while i < chars.len() {
        if chars[i] == '`' {
            if let Some(end) = chars[i + 1..].iter().position(|&c| c == '`') {
                flush(&mut buf, &mut spans, base);
                let inner: String = chars[i + 1..i + 1 + end].iter().collect();
                spans.push(Span::styled(inner, Style::default().fg(TEAL).bg(SURFACE)));
                i += end + 2;
                continue;
            }
        }
        if i + 1 < chars.len()
            && ((chars[i] == '*' && chars[i + 1] == '*')
                || (chars[i] == '_' && chars[i + 1] == '_'))
        {
            let delim = chars[i];
            let mut found = None;
            for j in i + 2..chars.len().saturating_sub(1) {
                if chars[j] == delim && chars[j + 1] == delim {
                    found = Some(j);
                    break;
                }
            }
            if let Some(end) = found {
                flush(&mut buf, &mut spans, base);
                let inner: String = chars[i + 2..end].iter().collect();
                spans.push(Span::styled(inner, base.add_modifier(Modifier::BOLD)));
                i = end + 2;
                continue;
            }
        }
        if chars[i] == '*' && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            if let Some(end) = chars[i + 1..].iter().position(|&c| c == '*') {
                if end > 0 && !chars[i + end].is_whitespace() {
                    flush(&mut buf, &mut spans, base);
                    let inner: String = chars[i + 1..i + 1 + end].iter().collect();
                    spans.push(Span::styled(inner, base.add_modifier(Modifier::ITALIC)));
                    i += end + 2;
                    continue;
                }
            }
        }
        buf.push(chars[i]);
        i += 1;
    }

    flush(&mut buf, &mut spans, base);
    spans
}
