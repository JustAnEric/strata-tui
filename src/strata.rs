use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Result as IoResult};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use std::collections::HashMap;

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
    pub gpus: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub vision: Option<String>,
    #[serde(skip)]
    pub file_stem: String,
    #[serde(skip)]
    pub path: PathBuf,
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
    pub id: String,
    pub name: String,
    pub mem_used_mib: u64,
    pub mem_total_mib: u64,
    pub power_w: f32,
    pub temp_c: Option<u32>,
    pub util_pct: u32,
    pub sm_mhz: u32,
    pub vendor: String, // "nvidia", "amd" or "intel"
}

#[derive(Clone, Debug, Default)]
pub struct MemStats {
    pub used_mib: u64,
    pub total_mib: u64,
    pub swap_used_mib: u64,
    pub swap_total_mib: u64,
}

#[derive(Clone, Debug, Default)]
pub struct CpuStats {
    pub temp_c: u64,
    pub util_pct: u64,
}

#[derive(Clone, Debug, Default)]
pub struct EngineTelemetry {
    pub expert_slots: String,
    pub hit_rate_pct: Option<f64>,
    pub pcie_gb_s: Option<f64>,
    pub cpu_pool_gb_s: Option<f64>,
    pub pcie_frac: String,
    pub last_prompt_tps: Option<f64>,
    pub last_decode_tps: Option<f64>,
    pub last_drafts: String,
    pub conv_cache: String,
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
    Gpu(Vec<GpuStats>),
    Mem(MemStats),
    Cpu(CpuStats),
    Logs(Vec<String>, EngineTelemetry),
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
            p.path = path;
            presets.push(p);
        }
    }
    presets.sort_by_key(|p| p.name.to_lowercase());
    presets
}

pub fn cycle_preset_field(preset: &mut Preset, field: &str) -> Result<String, String> {
    let raw = fs::read_to_string(&preset.path).map_err(|e| format!("Read preset failed: {e}"))?;
    let mut val: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Parse preset failed: {e}"))?;

    let msg = match field {
        "context" => {
            let steps = [8192u64, 16384, 32768, 65536];
            let cur = preset.context.unwrap_or(32768);
            let idx = steps.iter().position(|&s| s == cur).unwrap_or(2);
            let next = steps[(idx + 1) % steps.len()];
            preset.context = Some(next);
            val["context"] = json!(next);
            format!("Context set to {}K (press r to apply).", next / 1024)
        }
        "kv" => {
            let steps = ["int8", "q4_0", "k8v4", "fp8"];
            let cur = preset.kv.as_deref().unwrap_or("int8");
            let idx = steps.iter().position(|&s| s == cur).unwrap_or(0);
            let next = steps[(idx + 1) % steps.len()];
            preset.kv = Some(next.into());
            val["kv"] = json!(next);
            format!("KV format set to {next} (press r to apply).")
        }
        "vision" => {
            let steps = ["off", "cpu", "gpu"];
            let cur = preset.vision.as_deref().unwrap_or("off");
            let idx = steps.iter().position(|&s| s == cur).unwrap_or(0);
            let next = steps[(idx + 1) % steps.len()];
            preset.vision = Some(next.into());
            val["vision"] = json!(next);
            format!("Vision set to {next} (press r to apply).")
        }
        _ => return Err(format!("Unknown field: {field}")),
    };

    let out = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
    fs::write(&preset.path, out).map_err(|e| format!("Write preset failed: {e}"))?;
    Ok(msg)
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

pub fn save_preset_gpus(preset: &mut Preset, gpus: Option<String>) -> Result<(), String> {
    let raw = fs::read_to_string(&preset.path).map_err(|e| format!("Read preset failed: {e}"))?;
    let mut val: Value =
        serde_json::from_str(&raw).map_err(|e| format!("Parse preset failed: {e}"))?;
    val["gpus"] = match &gpus {
        Some(g) if !g.is_empty() => json!(g),
        _ => Value::Null,
    };
    let out = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
    fs::write(&preset.path, out).map_err(|e| format!("Write preset failed: {e}"))?;
    preset.gpus = gpus;
    Ok(())
}

fn tool_exists(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn has_nvidia_smi() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| tool_exists("nvidia-smi"))
}

fn has_amd_smi() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| tool_exists("amd-smi"))
}

fn has_xpu_smi() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| tool_exists("xpu-smi"))
}

fn find_and_read_cpu_temp() -> Option<f64> {
    // check /sys/class/hwmon (intel coretemp, amd k10temp, etc)
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            let dir = entry.path();
            let name = fs::read_to_string(dir.join("name")).unwrap_or_default();

            if matches!(name.trim(), "coretemp" | "k10temp" | "zenpower" | "cpu_thermal") {
                if let Some(temp_c) = read_millidegrees(&dir.join("temp1_input")) {
                    return Some(temp_c);
                }
            }
        }
    }

    // fallback to /sys/class/thermal (acpi, arm, vms...)
    if let Ok(entries) = fs::read_dir("/sys/class/thermal") {
        for entry in entries.flatten() {
            let dir = entry.path();
            let zone_type = fs::read_to_string(dir.join("type")).unwrap_or_default();

            if zone_type.trim().contains("pkg") || zone_type.trim().contains("cpu") {
                if let Some(temp_c) = read_millidegrees(&dir.join("temp")) {
                    return Some(temp_c);
                }
            }
        }
    }

    None
}

fn read_millidegrees(path: &Path) -> Option<f64> {
    // for *C
    let raw = fs::read_to_string(path).ok()?;
    let millidegrees: f64 = raw.trim().parse().ok()?;
    Some(millidegrees / 1000.0)
}

pub fn read_cpu_stats() -> CpuStats {
    let content = fs::read_to_string("/proc/stat")
        .unwrap_or("".to_string());
    let first_line_u: Option<&str> = content
        .lines()
        .next();
    let first_line: &str;

    if first_line_u.is_none() {
        return CpuStats {
            temp_c: 0, util_pct: 0
        };
    }

    first_line = first_line_u.unwrap();

    // Skip the "cpu" label and parse all numeric columns into u64
    let nums: Vec<u64> = first_line
        .split_whitespace()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();

    if nums.len() < 5 {
        return CpuStats { temp_c: 0, util_pct: 0 };
    }

    let total: u64 = nums.iter().sum();
    let idle = nums[3] + nums[4]; // idle (index 3) + iowait (index 4)
    let fp = "/tmp/.stratatui_prev_cpu_stat";
    let mut cpu_usage: f64 = 0.0;

    if let Ok(prev_content) = fs::read_to_string(fp) {
        let prev: Vec<u64> = prev_content
            .split_whitespace()
            .filter_map(|s| s.parse().ok())
            .collect();

        if prev.len() == 2 {
            let diff_total = total.saturating_sub(prev[0]);
            let diff_idle = idle.saturating_sub(prev[1]);

            if diff_total > 0 {
                cpu_usage = 100.0 * (diff_total - diff_idle) as f64 / diff_total as f64;
            }
        }
    };

    let _ = fs::write(fp, format!("{} {}", total, idle));
    CpuStats { temp_c: find_and_read_cpu_temp().unwrap().floor() as u64, util_pct: cpu_usage.floor() as u64 }
}

pub fn read_nvidia_gpu_stats() -> Vec<GpuStats> {
    if !has_nvidia_smi() {
        return Vec::new();
    }
    let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=index,name,memory.used,memory.total,power.draw,temperature.gpu,utilization.gpu,clocks.sm",
            "--format=csv,noheader,nounits",
        ])
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
            if parts.len() < 8 {
                return None;
            }
            Some(GpuStats {
                id: format!("nvidia-{}", parts[0]),
                name: parts[1].to_string(),
                mem_used_mib: parts[2].parse::<f64>().unwrap_or(0.0) as u64,
                mem_total_mib: parts[3].parse::<f64>().unwrap_or(0.0) as u64,
                power_w: parts[4].parse::<f32>().unwrap_or(0.0),
                temp_c: parts[5].parse::<u32>().ok(),
                util_pct: parts[6].parse::<u32>().unwrap_or(0),
                sm_mhz: parts[7].parse::<u32>().unwrap_or(0),
                vendor: "nvidia".to_string(),
            })
        })
        .collect()
}

fn cached_amd_names() -> &'static HashMap<u64, String> {
    static NAMES: OnceLock<HashMap<u64, String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut map = HashMap::new();
        let Ok(out) = Command::new("amd-smi")
            .args(["static", "--json"])
            .stderr(Stdio::null())
            .output()
        else {
            return map;
        };
        if !out.status.success() {
            return map;
        }
        let Ok(root) = serde_json::from_slice::<Value>(&out.stdout) else {
            return map;
        };
        if let Some(list) = root.get("gpu_data").and_then(Value::as_array) {
            for item in list {
                let Some(idx) = item.get("gpu").and_then(Value::as_u64) else {
                    continue;
                };
                if let Some(name) = item
                    .pointer("/asic/market_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && *s != "N/A")
                {
                    map.insert(idx, name.to_string());
                }
            }
        }
        map
    })
}

fn read_amd_gpus() -> Vec<GpuStats> {
    if !has_amd_smi() {
        return Vec::new();
    }
    let Ok(out) = Command::new("amd-smi")
        .args(["metric", "--json"])
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Ok(root) = serde_json::from_slice::<Value>(&out.stdout) else {
        return Vec::new();
    };
    let Some(list) = root.get("gpu_data").and_then(Value::as_array) else {
        return Vec::new();
    };

    let names = cached_amd_names();
    list.iter()
        .map(|item| {
            let idx = item.get("gpu").and_then(Value::as_u64).unwrap_or(0);
            let name = names
                .get(&idx)
                .cloned()
                .unwrap_or_else(|| format!("AMD GPU {idx}"));

            let mem_used_mib = item
                .pointer("/mem_usage/used_vram/value")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let mem_total_mib = item
                .pointer("/mem_usage/total_vram/value")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let power_w = item
                .pointer("/power/socket_power/value")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let temp_c = item
                .pointer("/temperature/edge/value")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let util_pct = item
                .pointer("/usage/gfx_activity/value")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let sm_mhz = item
                .pointer("/clock/gfx_0/clk/value")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;

            GpuStats {
                id: format!("amd-{idx}"),
                name,
                mem_used_mib,
                mem_total_mib,
                power_w,
                temp_c,
                util_pct,
                sm_mhz,
                vendor: "amd".to_string()
            }
        })
        .collect()
}

fn find_pci_devices_by_vendor(target_vendor: u16) -> IoResult<Vec<PathBuf>> {
    let mut matching_devices = Vec::new();

    for entry in fs::read_dir("/sys/bus/pci/devices")? {
        let entry = entry?;
        let device_path = entry.path();
        let vendor_file = device_path.join("vendor");

        let Ok(raw_vendor) = fs::read_to_string(&vendor_file) else {
            continue;
        };

        let cleaned = raw_vendor.trim().trim_start_matches("0x");
        if let Ok(vendor_id) = u16::from_str_radix(cleaned, 16) {
            if vendor_id == target_vendor {
                matching_devices.push(device_path);
            }
        }
    }

    matching_devices.sort();
    Ok(matching_devices)
}

pub fn read_intel_gpus() -> Vec<GpuStats> {
    if has_xpu_smi() {
        if let Ok(out) = Command::new("xpu-smi")
            .args(["query", "--json"])
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                if let Ok(root) = serde_json::from_slice::<Value>(&out.stdout) {
                    if let Some(gpus) = parse_xpu_smi_gpus(&root).filter(|gpus| !gpus.is_empty()) {
                        return gpus;
                    }
                }
            }
        }
    }

    read_intel_gpus_from_sysfs()
}

fn parse_xpu_smi_gpus(root: &Value) -> Option<Vec<GpuStats>> {
    let gpus = root.get("gpus")?.as_array()?;
    Some(
        gpus.iter()
            .enumerate()
            .map(|(index, gpu)| {
                let pci_id = gpu
                    .get("pci_bus_id")
                    .or_else(|| gpu.pointer("/pci/bus_id"))
                    .and_then(Value::as_str);
                let device_index = gpu.get("device_index").and_then(|value| {
                    value
                        .as_u64()
                        .map(|index| index.to_string())
                        .or_else(|| value.as_str().map(str::to_string))
                });
                let id_suffix = pci_id
                    .map(str::to_string)
                    .or(device_index.clone())
                    .unwrap_or_else(|| index.to_string());
                let name = gpu
                    .get("product_name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty() && *name != "N/A")
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Intel GPU {id_suffix}"));
                let metric = |path| parse_xpu_smi_metric(gpu, path);

                GpuStats {
                    id: format!("intel-{id_suffix}"),
                    name,
                    mem_used_mib: metric("/fb_memory_usage/used")
                        .map(|value| value.max(0.0).round() as u64)
                        .unwrap_or(0),
                    mem_total_mib: metric("/fb_memory_usage/total")
                        .map(|value| value.max(0.0).round() as u64)
                        .unwrap_or(0),
                    power_w: metric("/gpu_power_readings/instantaneous_power_draw")
                        .or_else(|| metric("/gpu_power_readings/average_power_draw"))
                        .unwrap_or(0.0) as f32,
                    temp_c: metric("/temperature/gpu_current_temp")
                        .map(|value| value.max(0.0).round() as u32),
                    util_pct: metric("/utilization/gpu")
                        .map(|value| value.max(0.0).round() as u32)
                        .unwrap_or(0),
                    sm_mhz: metric("/clocks/graphics")
                        .map(|value| value.max(0.0).round() as u32)
                        .unwrap_or(0),
                    vendor: "intel".to_string(),
                }
            })
            .collect(),
    )
}

fn parse_xpu_smi_metric(gpu: &Value, path: &str) -> Option<f64> {
    let value = gpu.pointer(path)?;
    value.as_f64().or_else(|| {
        value
            .as_str()?
            .split_whitespace()
            .next()?
            .parse::<f64>()
            .ok()
    })
}

fn read_intel_gpus_from_sysfs() -> Vec<GpuStats> {
    let Ok(devices) = find_pci_devices_by_vendor(0x8086) else {
        return Vec::new();
    };

    devices
        .into_iter()
        .filter_map(|device| {
            let class = fs::read_to_string(device.join("class")).ok()?;
            let class = class.trim().trim_start_matches("0x");
            let class = u32::from_str_radix(class, 16).ok()?;
            if class >> 16 != 0x03 {
                return None;
            }

            let pci_address = device.file_name()?.to_str()?;
            let device_id = fs::read_to_string(device.join("device"))
                .ok()
                .map(|id| id.trim().trim_start_matches("0x").to_ascii_uppercase())
                .filter(|id| !id.is_empty());
            let name = device_id
                .map(|id| format!("Intel GPU 0x{id}"))
                .unwrap_or_else(|| format!("Intel GPU {pci_address}"));

            Some(GpuStats {
                id: format!("intel-{pci_address}"),
                name,
                vendor: "intel".to_string(),
                ..GpuStats::default()
            })
        })
        .collect()
}

pub fn read_multi_gpu_stats() -> Vec<GpuStats> {
    let mut gpus = read_nvidia_gpu_stats();
    gpus.extend(read_amd_gpus());
    gpus.extend(read_intel_gpus());
    gpus
}

pub fn tail_log_with_telemetry(path: &Path, max_lines: usize) -> (Vec<String>, EngineTelemetry) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (
            vec![format!("No log yet at {}", path.display())],
            EngineTelemetry::default(),
        );
    };
    let all_lines: Vec<&str> = raw.lines().collect();
    let telemetry = parse_telemetry(&all_lines);
    let start = all_lines.len().saturating_sub(max_lines);
    let tail = all_lines[start..].iter().map(|s| (*s).to_string()).collect();
    (tail, telemetry)
}

fn parse_telemetry(lines: &[&str]) -> EngineTelemetry {
    let mut t = EngineTelemetry::default();
    for line in lines {
        if let Some(idx) = line.find("mid-coverage expert cache (") {
            let rest = &line[idx + "mid-coverage expert cache (".len()..];
            if let Some(end) = rest.find(')') {
                t.expert_slots = rest[..end].to_string();
            }
        }
        if let Some(idx) = line.find("decode expert cache hit rate: ") {
            let rest = &line[idx + "decode expert cache hit rate: ".len()..];
            if let Some(pct_end) = rest.find('%') {
                if let Ok(v) = rest[..pct_end].parse::<f64>() {
                    t.hit_rate_pct = Some(v);
                }
            }
        }
        if line.contains("CpuMoeMissPool:") && line.contains("link ") {
            if let Some(pos) = line.find("link ") {
                let rest = &line[pos + 5..];
                if let Some(end) = rest.find(" GB/s") {
                    t.pcie_gb_s = rest[..end].parse::<f64>().ok();
                }
            }
            if let Some(pos) = line.find("takes ") {
                if let Some(p_open) = line[pos..].find('(') {
                    let sub = &line[pos + p_open + 1..];
                    if let Some(end) = sub.find(" GB/s") {
                        t.cpu_pool_gb_s = sub[..end].parse::<f64>().ok();
                    }
                }
            }
            if let Some(pos) = line.find("pcie_frac ") {
                let rest = &line[pos + 10..];
                if let Some(tok) = rest.split_whitespace().next() {
                    t.pcie_frac = tok.trim_end_matches(',').to_string();
                }
            }
        }
        if let Some(idx) = line.find("conversation cache sized from the free RAM: ") {
            let rest = &line[idx + "conversation cache sized from the free RAM: ".len()..];
            if let Some(end) = rest.find(" MiB") {
                t.conv_cache = format!("{} MiB", &rest[..end]);
            }
        }
        if line.contains("generated in ") && line.contains("drafts accepted ") {
            // e.g. prompt 55 tokens = 0 reused + 55 read in 735 ms (74.8 tok/s), 256 generated in 5192 ms (49.3 tok/s), drafts accepted 142 of 226
            if let Some(p) = line.find("read in ") {
                if let Some(open) = line[p..].find('(') {
                    let sub = &line[p + open + 1..];
                    if let Some(end) = sub.find(" tok/s") {
                        t.last_prompt_tps = sub[..end].parse::<f64>().ok();
                    }
                }
            }
            if let Some(p) = line.find("generated in ") {
                if let Some(open) = line[p..].find('(') {
                    let sub = &line[p + open + 1..];
                    if let Some(end) = sub.find(" tok/s") {
                        t.last_decode_tps = sub[..end].parse::<f64>().ok();
                    }
                }
            }
            if let Some(p) = line.find("drafts accepted ") {
                let sub = &line[p + "drafts accepted ".len()..];
                if let Some(end) = sub.find(',') {
                    t.last_drafts = sub[..end].trim().to_string();
                }
            }
        }
    }
    t
}

pub fn spawn_strata_action(
    tx: Sender<WorkerEvent>,
    action: &'static str,
    preset_name: String,
    gpu_indices: Option<String>,
) {
    std::thread::spawn(move || {
        let verb = match action {
            "start" => format!("Starting {preset_name}..."),
            "stop" => format!("Stopping {preset_name}..."),
            "restart" => format!("Restarting {preset_name}..."),
            "tune" => format!("Tuning {preset_name} (quick)..."),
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
                if let Some(ref g) = gpu_indices {
                    if !g.is_empty() {
                        cmd.args(["--gpu", g]);
                    }
                }
            }
            "stop" => {
                cmd.args(["--stop", "--preset", &preset_name]);
            }
            "restart" => {
                cmd.args(["--preset", &preset_name, "--restart", "--no-tui"]);
                if let Some(ref g) = gpu_indices {
                    if !g.is_empty() {
                        cmd.args(["--gpu", g]);
                    }
                }
            }
            "tune" => {
                cmd.args([
                    "--preset",
                    &preset_name,
                    "--tune",
                    "quick",
                    "--restart",
                    "--no-tui",
                ]);
                if let Some(ref g) = gpu_indices {
                    if !g.is_empty() {
                        cmd.args(["--gpu", g]);
                    }
                }
            }
            _ => {}
        }

        match cmd.output() {
            Ok(out) if out.status.success() => {
                let msg = match action {
                    "start" => format!("Started {preset_name}."),
                    "stop" => format!("Stopped {preset_name}."),
                    "restart" => format!("Restarted {preset_name}."),
                    "tune" => format!("Tuned & restarted {preset_name}."),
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

pub fn spawn_benchmark(tx: Sender<WorkerEvent>, base_url: String, api_key: Option<String>) {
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
        let request = if let Some(api_key) = api_key.as_deref() {
            agent
                .post(&url)
                .set("Authorization", &format!("Bearer {api_key}"))
        } else {
            agent.post(&url)
        };
        let res = request.send_json(body);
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
    api_key: Option<String>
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
            "chat_template_kwargs": { "enable_thinking": thinking },
        });
        let agent = ureq::AgentBuilder::new()
            .timeout_read(Duration::from_secs(120))
            .timeout_connect(Duration::from_secs(5))
            .build();

        let request = if let Some(api_key) = api_key.as_deref() {
            agent
                .post(&url)
                .set("Authorization", &format!("Bearer {api_key}"))
        } else {
            agent.post(&url)
        };

        let resp = match request.send_json(body) {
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