# strata-tui

A fast, minimal Rust TUI for launching, monitoring, benchmarking, and chatting with local [Strata](https://github.com/Niko1221/Strata) models.

## Features

- Reads your Strata launch presets directly from `~/.config/strata/launch-presets/`
- Start, stop, and restart presets without leaving the terminal (sets `STRATA_ENGINE_BACKEND=cuda` automatically when an NVIDIA GPU is present)
- Live VRAM, RAM, swap, GPU clock/power/temp, and server health gauges
- Built-in 256-token benchmark (`b`) showing decode tok/s, prefill tok/s, TTFT, and draft acceptance
- Streaming chat tab (`c`) with live tok/s and a thinking toggle (`Ctrl+T`)
- Live engine log tail (`l`)

## Install

Requires Rust (`cargo`) and `strata` in your `PATH`.

```sh
git clone https://github.com/Rutytoi220/strata-tui.git
cd strata-tui
cargo build --release
cp target/release/strata-tui ~/.local/bin/
```

## Usage

```sh
strata-tui
```

### Keybindings

**Dashboard**
- `j` / `k` or `↑` / `↓` — select preset
- `s` — start selected preset
- `x` — stop selected preset
- `r` — restart selected preset
- `b` — run 256-token benchmark
- `c` / `2` — open Chat
- `l` / `3` — open Logs
- `q` — quit (leaves the server running)

**Chat**
- `Enter` — send message
- `Ctrl+T` — toggle thinking
- `Ctrl+L` — clear conversation
- `Esc` — back to Dashboard

**Logs**
- `j` / `k` or `↑` / `↓` — scroll
- `G` — resume auto-follow
- `Esc` — back to Dashboard

## License

MIT
