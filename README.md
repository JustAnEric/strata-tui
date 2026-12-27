# strata-tui

A fast, minimal Rust TUI for launching, monitoring, benchmarking, and chatting with local [Strata](https://github.com/Niko1221/Strata) models.

## Features

- Reads your Strata launch presets directly from `~/.config/strata/launch-presets/`
- Start, stop, restart, tune (`t`), and edit preset context/KV/vision (`C`/`K`/`V`) right from the Dashboard (sets `STRATA_ENGINE_BACKEND=cuda` automatically when an NVIDIA GPU is present)
- Live VRAM, RAM, swap, GPU clock/power/temp, and server health gauges
- Built-in 256-token benchmark (`b`) showing decode tok/s, prefill tok/s, TTFT, and draft acceptance
- Persistent multi-chat sessions (`~/.local/share/strata-tui/chats/`) with streaming SSE replies, markdown rendering, live tok/s, blinking cursor, `Ctrl+Backspace`/`Ctrl+W` word delete, and thinking toggle (`Ctrl+T`)
- Monitor tab (`3` / `m`) with live GPU/VRAM/RAM sparklines, expert cache hit rate, PCIe/CPU pool bandwidth, conversation cache, last request metrics, and OpenAI/Anthropic endpoints
- Live engine log tail (`4` / `l`)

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

**Dashboard (`1`)**
- `j` / `k` or `↑` / `↓` — select preset
- `s` — start · `x` — stop · `r` — restart · `t` — quick tune · `b` — 256-token benchmark
- `C` / `K` / `V` — cycle context / KV format / vision mode on the selected preset
- `c` / `2` — Chat · `m` / `3` — Monitor · `l` / `4` — Logs
- `q` / `Ctrl+C` — quit (leaves the server running)

**Chat (`2`)**
- `Enter` — send message
- `Ctrl+N` — new chat (auto-saves current)
- `Ctrl+O` — open saved chats (`Enter` open, `d` delete, `n` new)
- `Ctrl+T` — toggle thinking · `Ctrl+L` — clear messages
- `Ctrl+Backspace` / `Ctrl+W` — delete previous word
- `Esc` — back to Dashboard

**Monitor (`3`)**
- `b` — run benchmark · `l` — Logs · `c` — Chat · `q` / `Ctrl+C` — quit

**Logs (`4`)**
- `j` / `k` or `↑` / `↓` — scroll · `G` — resume auto-follow · `Esc` — back to Dashboard

## License

MIT
