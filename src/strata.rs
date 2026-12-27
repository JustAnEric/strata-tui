use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Preset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub context: Option<u64>,
    #[serde(default)]
    pub kv: Option<String>,
    #[serde(default)]
    pub mtp: Option<String>,
    #[serde(default)]
    pub parallel: Option<u32>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub vision: Option<String>,
    #[serde(skip)]
    pub file_stem: String,
}

impl Preset {
    pub fn port_or_default(&self) -> u16 {
        self.port.unwrap_or(8080)
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port_or_default())
    }

    pub fn log_path(&self) -> PathBuf {
        home_dir()
            .join(".local/state/strata/launch")
            .join(format!("{}.engine.log", self.file_stem))
    }

    pub fn ctx_label(&self) -> String {
        match self.context {
            Some(c) if c >= 1024 && c % 1024 == 0 => format!("{}K", c / 1024),
            Some(c) => c.to_string(),
            None => "-".into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Health {
    pub online: bool,
    pub loaded: bool,
    pub model: String,
    pub max_context: u64,
}

#[derive(Clone, Debug, Default)]
pub struct GpuStats {
    pub name: String,
    pub mem_used_mib: u64,
    pub mem_total_mib: u64,
    pub power_w: f32,
    pub temp_c: u32,
    pub util_pct: u32,
    pub sm_mhz: u32,
}

#[derive(Clone, Debug, Default)]
pub struct MemStats {
    pub used_mib: u64,
    pub total_mib: u64,
    pub swap_used_mib: u64,
    pub swap_total_mib: u64,
}

#[derive(Clone, Debug)]
pub struct BenchResult {
    pub decode_tps: f64,
    pub prefill_tps: f64,
    pub ttft_ms: f64,
    pub draft_acc: u64,
    pub draft_n: u64,
    pub tokens: u64,
}

#[derive(Debug)]
pub enum WorkerEvent {
    Status(String),
    ActionDone { ok: bool, msg: String },
    BenchDone(Result<BenchResult, String>),
    ChatChunk(String),
    ChatDone {
        decode_tps: f64,
        tokens: u64,
        err: Option<String>,
    },
    Health(Health),
    Gpu(Option<GpuStats>),
    Mem(MemStats),
    Logs(Vec<String>),
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn load_presets() -> Vec<Preset> {
    let dir = home_dir().join(".config/strata/launch-presets");
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut presets = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(mut p) = serde_json::from_str::<Preset>(&raw) {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("preset")
                .to_string();
            if p.name.is_empty() {
                p.name = stem.clone();
            }
            p.file_stem = stem;
            presets.push(p);
        }
    }
    presets.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    presets
}

pub fn fetch_health(base_url: &str) -> Health {
    let url = format!("{}/health", base_url.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(900))
        .build();
    let Ok(resp) = agent.get(&url).call() else {
        return Health::default();
    };
    let Ok(val) = resp.into_json::<Value>() else {
        return Health::default();
    };
    Health {
        online: val.get("status").and_then(|v| v.as_str()) == Some("ok"),
        loaded: val.get("loaded").and_then(|v| v.as_bool()).unwrap_or(false),
        model: val
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        max_context: val
            .get("max_context")
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
    }
}

pub fn read_mem_stats() -> MemStats {
    let Ok(raw) = fs::read_to_string("/proc/meminfo") else {
        return MemStats::default();
    };
    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    for line in raw.lines() {
        let mut it = line.split_whitespace();
        let Some(key) = it.next() else { continue };
        let Some(val) = it.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => mem_total = val,
            "MemAvailable:" => mem_avail = val,
            "SwapTotal:" => swap_total = val,
            "SwapFree:" => swap_free = val,
            _ => {}
        }
    }
    MemStats {
        used_mib: mem_total.saturating_sub(mem_avail) / 1024,
        total_mib: mem_total / 1024,
        swap_used_mib: swap_total.saturating_sub(swap_free) / 1024,
        swap_total_mib: swap_total / 1024,
    }
}

pub fn read_gpu_stats() -> Option<GpuStats> {
    let out = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.used,memory.total,power.draw,temperature.gpu,utilization.gpu,clocks.sm",
            "--format=csv,noheader,nounits",
        ])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let first = line.lines().next()?;
    let parts: Vec<&str> = first.split(',').map(|s| s.trim()).collect();
    if parts.len() < 7 {
        return None;
    }
    Some(GpuStats {
        name: parts[0].to_string(),
        mem_used_mib: parts[1].parse::<f64>().unwrap_or(0.0) as u64,
        mem_total_mib: parts[2].parse::<f64>().unwrap_or(0.0) as u64,
        power_w: parts[3].parse::<f32>().unwrap_or(0.0),
        temp_c: parts[4].parse::<u32>().unwrap_or(0),
        util_pct: parts[5].parse::<u32>().unwrap_or(0),
        sm_mhz: parts[6].parse::<u32>().unwrap_or(0),
    })
}

pub fn tail_log(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return vec![format!("No log yet at {}", path.display())];
    };
    let lines: Vec<String> = raw.lines().map(|l| l.to_string()).collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].to_vec()
}

pub fn spawn_strata_action(tx: Sender<WorkerEvent>, action: &'static str, preset_name: String) {
    std::thread::spawn(move || {
        let verb = match action {
            "start" => format!("Starting {preset_name}..."),
            "stop" => format!("Stopping {preset_name}..."),
            "restart" => format!("Restarting {preset_name}..."),
            _ => format!("Running {action} on {preset_name}..."),
        };
        let _ = tx.send(WorkerEvent::Status(verb));

        let mut cmd = Command::new("strata");
        if std::env::var_os("STRATA_ENGINE_BACKEND").is_none() && has_nvidia() {
            cmd.env("STRATA_ENGINE_BACKEND", "cuda");
        }
        cmd.arg("launch");
        match action {
            "start" => {
                cmd.args(["--preset", &preset_name, "--no-tui"]);
            }
            "stop" => {
                cmd.args(["--stop", "--preset", &preset_name]);
            }
            "restart" => {
                cmd.args(["--preset", &preset_name, "--restart", "--no-tui"]);
            }
            _ => {}
        }

        match cmd.output() {
            Ok(out) if out.status.success() => {
                let msg = match action {
                    "start" => format!("Started {preset_name}."),
                    "stop" => format!("Stopped {preset_name}."),
                    "restart" => format!("Restarted {preset_name}."),
                    _ => format!("{action} done."),
                };
                let _ = tx.send(WorkerEvent::ActionDone { ok: true, msg });
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                let last = err
                    .lines()
                    .chain(stdout.lines())
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("strata command failed");
                let _ = tx.send(WorkerEvent::ActionDone {
                    ok: false,
                    msg: last.trim().to_string(),
                });
            }
            Err(e) => {
                let _ = tx.send(WorkerEvent::ActionDone {
                    ok: false,
                    msg: format!("Failed to run strata: {e}"),
                });
            }
        }
    });
}

fn has_nvidia() -> bool {
    Path::new("/dev/nvidia0").exists()
}

pub fn spawn_benchmark(tx: Sender<WorkerEvent>, base_url: String) {
    std::thread::spawn(move || {
        let _ = tx.send(WorkerEvent::Status("Running 256-token benchmark...".into()));
        let url = format!("{}/v1/chat/completions", base_url.trim_end_matches('/'));
        let body = json!({
            "model": "default",
            "messages": [{
                "role": "user",
                "content": "Write a concise Python implementation of binary search with type hints and a short example."
            }],
            "max_tokens": 256,
            "temperature": 0.0,
            "chat_template_kwargs": { "enable_thinking": false }
        });
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(120))
            .build();
        let res = agent.post(&url).send_json(body);
        match res {
            Ok(resp) => match resp.into_json::<Value>() {
                Ok(val) => {
                    let t = val.get("timings").unwrap_or(&Value::Null);
                    let result = BenchResult {
                        decode_tps: t
                            .get("predicted_per_second")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0),
                        prefill_tps: t
                            .get("prompt_per_second")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0),
                        ttft_ms: t.get("prompt_ms").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        draft_acc: t
                            .get("draft_n_accepted")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0),
                        draft_n: t.get("draft_n").and_then(|v| v.as_u64()).unwrap_or(0),
                        tokens: t.get("predicted_n").and_then(|v| v.as_u64()).unwrap_or(0),
                    };
                    let _ = tx.send(WorkerEvent::BenchDone(Ok(result)));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::BenchDone(Err(format!("Invalid JSON: {e}"))));
                }
            },
            Err(e) => {
                let _ = tx.send(WorkerEvent::BenchDone(Err(format!("Request failed: {e}"))));
            }
        }
    });
}

pub fn spawn_chat_stream(
    tx: Sender<WorkerEvent>,
    base_url: String,
    messages: Vec<(String, String)>,
    thinking: bool,
) {
    std::thread::spawn(move || {
        let url = format!("{}/v1/chat/completions", base_url.trim_end_matches('/'));
        let payload_msgs: Vec<Value> = messages
            .into_iter()
            .map(|(role, content)| json!({ "role": role, "content": content }))
            .collect();
        let body = json!({
            "model": "default",
            "messages": payload_msgs,
            "stream": true,
            "temperature": 0.6,
            "chat_template_kwargs": { "enable_thinking": thinking }
        });
        let agent = ureq::AgentBuilder::new()
            .timeout_read(Duration::from_secs(120))
            .timeout_connect(Duration::from_secs(5))
            .build();

        let resp = match agent.post(&url).send_json(body) {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.send(WorkerEvent::ChatDone {
                    decode_tps: 0.0,
                    tokens: 0,
                    err: Some(format!("Request failed: {e}")),
                });
                return;
            }
        };

        let reader = BufReader::new(resp.into_reader());
        let mut t_first: Option<Instant> = None;
        let mut chunks = 0u64;
        let mut server_tps = 0.0f64;

        for line in reader.lines() {
            let Ok(line) = line else { break };
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            if data == "[DONE]" {
                break;
            }
            let Ok(val) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(tps) = val
                .get("timings")
                .and_then(|t| t.get("predicted_per_second"))
                .and_then(|v| v.as_f64())
            {
                server_tps = tps;
            }
            if let Some(delta) = val
                .get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("delta"))
            {
                if let Some(content) = delta.get("content").and_then(|v| v.as_str()) {
                    if !content.is_empty() {
                        if t_first.is_none() {
                            t_first = Some(Instant::now());
                        }
                        chunks += 1;
                        let _ = tx.send(WorkerEvent::ChatChunk(content.to_string()));
                    }
                }
            }
        }

        let decode_tps = if server_tps > 0.0 {
            server_tps
        } else if let Some(start) = t_first {
            let secs = start.elapsed().as_secs_f64().max(0.001);
            chunks as f64 / secs
        } else {
            0.0
        };

        let _ = tx.send(WorkerEvent::ChatDone {
            decode_tps,
            tokens: chunks,
            err: None,
        });
    });
}
