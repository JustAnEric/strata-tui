# strata-tui

A fast, simple Rust TUI for running [Strata](https://github.com/Niko1221/Strata) models from the terminal.

Start/stop/restart presets, tweak context/KV/vision, run quick benchmarks, watch live GPU/VRAM/RAM sparklines and expert cache stats, tail logs, and chat with streaming markdown and saved sessions.

## Install

**One-line (Linux x86_64)**
```sh
curl -fsSL https://raw.githubusercontent.com/Rutytoi220/strata-tui/main/install.sh | sh
```

**Or grab the binary directly** from the [Releases page](https://github.com/Rutytoi220/strata-tui/releases/latest).

**Or build with Cargo (any OS)**
```sh
cargo install --git https://github.com/Rutytoi220/strata-tui
```

Requires `strata` in your `PATH`.

## Usage

```sh
strata-tui
```

### Keys

**Dashboard (`1`)**
- `j` / `k` — pick preset
- `s` start · `x` stop · `r` restart · `t` quick tune · `b` 256-token bench
- `C` / `K` / `V` — cycle context / KV format / vision
- `c` Chat · `m` Monitor · `l` Logs · `q` / `Ctrl+C` quit

**Chat (`2`)**
- `Enter` send · `Ctrl+N` new chat · `Ctrl+O` saved chats (`Enter` open, `d` delete)
- `Ctrl+T` toggle thinking · `Ctrl+L` clear · `Ctrl+Backspace` / `Ctrl+W` delete word · `Esc` back

**Monitor (`3`)**
- Live GPU/VRAM/RAM sparklines, expert cache hit rate, PCIe/CPU pool speed, and endpoints
- `b` bench · `l` logs · `c` chat · `q` / `Ctrl+C` quit

**Logs (`4`)**
- `j` / `k` scroll · `G` follow · `Esc` back

## License

MIT
