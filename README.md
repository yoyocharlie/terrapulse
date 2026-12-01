# ◈ TERRAPULSE

**Real-time planetary telemetry 3D globe in the terminal.**

A native Rust TUI rendering a rotatable, high-DPI TrueColor Braille 3D Earth with real-time solar lighting, city night lights, undersea fiber optic cables, and live streaming telemetry from open global feeds — **zero API keys required**.

![TERRAPULSE Live 3D Globe Observatory](docs/preview.png)

## One-Line Install & Run

### macOS & Linux (no Rust required)

Install **and launch immediately**:

```sh
curl -fsSL https://raw.githubusercontent.com/yoyocharlie/terrapulse/main/install.sh | sh -s -- --run
```

Or install only, then run `terrapulse` anytime:

```sh
curl -fsSL https://raw.githubusercontent.com/yoyocharlie/terrapulse/main/install.sh | sh
terrapulse
```

### With Cargo (Rust)

```sh
cargo install --git https://github.com/yoyocharlie/terrapulse --locked && terrapulse
```

*(Downloads a prebuilt binary from GitHub Releases on macOS Apple Silicon/Intel and Linux x86_64/ARM64, or automatically falls back to building from source with Cargo.)*

---

## Live Telemetry Layers

| Key | Layer | Live Open Data Source |
| --- | ----- | --------------------- |
| `1` | **Satellites & Orbital Tracks** | CelesTrak GP (`stations` + `visual`) with live J2/Keplerian propagation for **ISS**, **Tiangong (CSS)**, **Hubble**, and bright LEO satellites |
| `2` | **Global Earthquakes** | USGS 24h M2.5+ feed with animated magnitude-scaled seismic pulse rings |
| `3` | **Live Aircraft (ADS-B)** | `adsb.lol` live regional radar with heading needles, callsigns, and flight levels (press `g` or zoom in over any city on Earth) |
| `4` | **Real-Time Global Lightning** | Blitzortung live WebSocket strike stream with white-cyan discharge bursts & strikes/min counter |
| `5` | **Undersea Fiber Cables** | TeleGeography global submarine cable backbones (386 major cables embedded) |
| `6` | **Aurora Borealis / Australis** | NOAA SWPC OVATION live polar aurora probability oval |
| `7` | **Wildfires, Volcanoes & Storms** | NASA EONET v3 open global natural events |
| `8` | **Lat/Lon Graticule** | Toggleable meridians & parallels |
| `9` | **City Night Lights** | 1,200 world cities illuminating the Earth's real-time night hemisphere |

Also includes a live **Solar & Magnetosphere** HUD (NOAA GOES X-ray flare class, 6-hour flux sparkline, planetary Kp geomagnetic storm gauge) and automatic **Home City** geolocation (`ipwho.is`).

---

## Controls

| Input | Action |
| --- | --- |
| **Mouse Drag** / `WASD` / **Arrows** | Rotate 3D Earth with smooth inertia |
| **Mouse Wheel** / `+` `-` | Zoom orbital ↔ regional |
| `Space` | Toggle gentle planetary auto-spin |
| `f` | Track **ISS** → **Tiangong** → **Hubble** → Free |
| `0` or `h` | Fly smoothly to your Home city |
| `g` | Fetch live ADS-B planes centered on current camera view |
| `1`–`9` (or click bottom bar) | Toggle individual telemetry layers |
| `[` `]` / `n` `p` / **Click Feed** | Browse live events in the Target Inspector |
| `Enter` (or click globe) | Fly camera & lock reticle onto selected event |
| `m` | Cycle feed filter (`ALL / SAT / EQ / FLT / LTG / ENV`) |
| `t` | Cycle lighting mode (`SOLAR` / `DAY` / `NIGHT`) |
| `Tab` or `i` | Toggle side HUD (pure full-screen Earth centerpiece mode) |
| `r` / `?` / `q` | Force refresh / Controls help / Quit |

## CLI Flags

```text
terrapulse [OPTIONS]
terrapulse uninstall [-y|--yes]

  --lat <DEG>          Set initial/home latitude (-85..85)
  --lon <DEG>          Set initial/home longitude (-180..180)
  --zoom <FACTOR>      Initial zoom level (0.65..5.0)
  --aspect <FACTOR>    Horizontal aspect correction (default 1.0)
  --no-spin            Start without gentle planetary auto-rotation
  --fullscreen         Hide side HUD on launch (toggle anytime with Tab)
  --offline            Run offline without live network feeds
  --snapshot[=WxH]     Render one ANSI frame to stdout and exit
  --wait <SECS>        Seconds to warm up live feeds before --snapshot
```

## Uninstall

```sh
terrapulse uninstall
```

Pass `-y` / `--yes` to skip the confirmation prompt. TERRAPULSE stores no config or cache files on disk.

## Building From Source

```sh
git clone https://github.com/yoyocharlie/terrapulse.git
cd terrapulse
cargo run --release
```

All geodata (`assets/` — 88 KB total: Natural Earth 50m landmask, coastlines, populated places, and TeleGeography subsea cables) is baked directly into the binary for instant startup. To refresh embedded geodata:

```sh
python3 scripts/bake_assets.py
```

## License

[MIT](LICENSE)
