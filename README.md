# sysoverlay

Ultra-lightweight Wayland system overlay written in pure Rust for monitoring hardware bottlenecks in real time while gaming.

- **0 MB VRAM** — software-rendered via `wl_shm` (ARGB8888) with an embedded `7×10` bitmap font (no OpenGL, Vulkan, GTK, Qt, Cairo, or Pango).
- **Minimal footprint** — ~485 KB release binary, single-threaded `poll()` loop, sleeps indefinitely when hidden (`0%` CPU).
- **Click-through & fullscreen-ready** — uses `zwlr_layer_shell_v1` (`Layer::Overlay`, `Top | Right`, empty `wl_region` input region).
- **Colorblind-accessible alerts** — Okabe-Ito palette on dark semi-transparent background.

## Preview

```text
GPU   0%   1.1/4.0G
CPU   2%
RAM  8.9/15.6G
SSD R  0K W  4M  14%
```

Fixed-width right-aligned fields keep the overlay box from shifting horizontally as numbers change.

## Metrics & Threshold Colors

| Metric | Source | Attention (`#56B4E9`) | Critical (`#E69F00`) |
|---|---|---|---|
| **GPU %** | `/sys/class/drm/card*/device/gpu_busy_percent` (`amdgpu`) | ≥ 85% | ≥ 95% |
| **VRAM** | `/sys/class/drm/card*/device/mem_info_vram_used` / `_total` | ≥ 75% | ≥ 90% |
| **CPU %** | `/proc/stat` | ≥ 75% | ≥ 90% |
| **RAM** | `/proc/meminfo` (`MemTotal - MemAvailable`) | ≥ 80% | ≥ 90% |
| **SSD R/W & `% busy`** | `/proc/diskstats` (system disk auto-detected via `/proc/self/mountinfo`) | ≥ 60% busy | ≥ 85% busy |

- Normal values use soft white (`#F0F2F5`); labels use muted gray (`#B0B6C0`).
- Read (`R`) and write (`W`) rates are displayed in `K/s` or `M/s` alongside `% busy` (`io_ticks`), which highlights I/O saturation even when throughput looks low.

## Requirements & Compatibility

- **Display server:** Wayland compositor supporting **`zwlr_layer_shell_v1`** (e.g., `kwin_wayland`, Sway, Hyprland, River, Wayfire, Labwc). Pure X11 and stock GNOME/Mutter are **not** supported.
- **CPU / RAM / SSD:** Any Linux distribution (`/proc/stat`, `/proc/meminfo`, `/proc/diskstats`).
- **GPU:** Currently supports **AMD (`amdgpu` sysfs)**. Other GPUs show `?` for GPU/VRAM without crashing.
- **Build:** Rust toolchain (`cargo`), no C Wayland `-devel` headers required (pure-Rust `wayland-client` backend).

## Build & Install

```bash
cargo build --release
install -Dm755 target/release/sysoverlay ~/.local/bin/sysoverlay
install -Dm755 scripts/ovlay ~/.local/bin/ovlay
```

## Usage

### Using the `ovlay` wrapper

```bash
ovlay start    # or: ovlay on | ovlay -d  (starts detached in background, or shows if running)
ovlay stop     # or: ovlay off             (stops the daemon)
ovlay toggle   # toggles visibility (starts detached if stopped)
ovlay show     # shows the overlay
ovlay hide     # hides the overlay (unmaps surface, 0% CPU)
ovlay status   # prints whether the daemon is running
```

Bind `ovlay toggle` to a global desktop shortcut (e.g., in KWin/LXQt or Sway/Hyprland) for quick toggling in-game. When hidden, the Wayland surface is unmapped so the compositor can restore direct scanout.

### Direct `sysoverlay` CLI

```text
sysoverlay [daemon|toggle|show|hide|quit] [options]

Options:
  --interval-ms <ms>   Refresh interval (default: 1000)
  --margin <px>        Top/right margin in px (default: 0)
  --scale <1..4>       Integer font scale (default: 1)
  --disk <dev>         Override system SSD device (e.g. sdb, nvme0n1)
  --no-color           Disable colorblind-accessible threshold colors
  --hidden             Start hidden
  --print              Print one metric snapshot and exit
```

You can also toggle visibility via signal:

```bash
pkill -USR1 sysoverlay
```

## Architecture

- `src/collectors.rs` — auto-detects AMD GPU and root SSD, reads `/proc` and `/sys` with persistent file descriptors and monotonic `Δt`.
- `src/format.rs` — fixed-width formatting and Okabe-Ito threshold coloring.
- `src/font.rs` — embedded `7×10` monospace bitmap font.
- `src/render.rs` — software ARGB8888 renderer.
- `src/wayland.rs` — Wayland client (`zwlr_layer_shell_v1` + `wl_shm` via `memfd_create`).
- `src/ipc.rs` — Unix socket (`$XDG_RUNTIME_DIR/sysoverlay.sock`) and `SIGUSR1` handler.
- `src/main.rs` — CLI parsing and single-thread `poll()` loop.
