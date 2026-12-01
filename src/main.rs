mod canvas;
mod geo;
mod globe;
mod math;
mod telemetry;
mod ui;

use canvas::{Canvas, BG_SPACE};
use chrono::Utc;
use crossterm::event::{
    self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute};
use geo::EarthAssets;
use globe::{render_globe, GlobeViewport, LayerToggles, LightingMode, LockedMarker};
use math::{haversine_km, Camera};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use telemetry::TelemetryHub;
use ui::{build_feed_items, fmt_lat, fmt_lon, render_hud, FeedFilter, FeedItem, FollowMode, HudLayout};

#[derive(Debug, PartialEq)]
enum Command {
    Run(CliArgs),
    Uninstall { yes: bool },
    Help,
    UninstallHelp,
}

#[derive(Debug, PartialEq)]
struct CliArgs {
    lat: Option<f64>,
    lon: Option<f64>,
    zoom: f64,
    aspect: f64,
    auto_spin: bool,
    show_hud: bool,
    offline: bool,
    snapshot: Option<(usize, usize)>,
    wait_secs: f64,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            lat: None,
            lon: None,
            zoom: 1.0,
            aspect: 1.0,
            auto_spin: true,
            show_hud: true,
            offline: false,
            snapshot: None,
            wait_secs: 3.0,
        }
    }
}

fn parse_args() -> Result<Command, String> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from<I>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = String>,
{
    let mut args = args.into_iter().peekable();
    if matches!(args.peek().map(|s| s.as_str()), Some("uninstall")) {
        args.next();
        let mut yes = false;
        for a in args {
            match a.as_str() {
                "-y" | "--yes" => yes = true,
                "-h" | "--help" => return Ok(Command::UninstallHelp),
                other => {
                    return Err(format!(
                        "unknown option for uninstall: {other} (try 'terrapulse uninstall --help')"
                    ))
                }
            }
        }
        return Ok(Command::Uninstall { yes });
    }

    let mut cfg = CliArgs::default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--lat" => {
                let v = args.next().ok_or("--lat requires a value")?;
                cfg.lat = Some(v.parse::<f64>().map_err(|_| "invalid --lat")?);
            }
            "--lon" => {
                let v = args.next().ok_or("--lon requires a value")?;
                cfg.lon = Some(v.parse::<f64>().map_err(|_| "invalid --lon")?);
            }
            "--zoom" => {
                let v = args.next().ok_or("--zoom requires a value")?;
                cfg.zoom = v.parse::<f64>().map_err(|_| "invalid --zoom")?.clamp(0.65, 5.0);
            }
            "--aspect" => {
                let v = args.next().ok_or("--aspect requires a value")?;
                cfg.aspect = v.parse::<f64>().map_err(|_| "invalid --aspect")?.clamp(0.6, 1.6);
            }
            "--no-spin" => cfg.auto_spin = false,
            "--no-hud" | "--fullscreen" => cfg.show_hud = false,
            "--offline" => cfg.offline = true,
            "--wait" => {
                let v = args.next().ok_or("--wait requires seconds")?;
                cfg.wait_secs = v.parse::<f64>().map_err(|_| "invalid --wait")?.clamp(0.0, 20.0);
            }
            "--snapshot" => {
                // Optional WxH (e.g. --snapshot 140x42), or default 136x40
                let dims = (136usize, 40usize);
                cfg.snapshot = Some(dims);
            }
            other if other.starts_with("--snapshot=") => {
                let raw = &other["--snapshot=".len()..];
                let parts: Vec<&str> = raw.split('x').collect();
                if parts.len() == 2 {
                    let w = parts[0].parse::<usize>().map_err(|_| "invalid snapshot width")?;
                    let h = parts[1].parse::<usize>().map_err(|_| "invalid snapshot height")?;
                    cfg.snapshot = Some((w.clamp(60, 300), h.clamp(20, 120)));
                } else {
                    return Err("use --snapshot=WxH (e.g. --snapshot=140x42)".into());
                }
            }
            other => return Err(format!("unknown argument: {other} (try --help)")),
        }
    }
    Ok(Command::Run(cfg))
}

fn print_help() {
    println!(
        "\
TERRAPULSE — Real-Time Planetary Telemetry 3D Globe in the Terminal

USAGE:
  terrapulse [OPTIONS]
  terrapulse uninstall [-y|--yes]

COMMANDS:
  uninstall            Remove the installed terrapulse binary

OPTIONS:
  --lat <DEG>          Set initial/home latitude  (-85..85)
  --lon <DEG>          Set initial/home longitude (-180..180)
  --zoom <FACTOR>      Initial zoom level (0.65..5.0, default 1.0)
  --aspect <FACTOR>    Horizontal aspect correction (default 1.0)
  --no-spin            Start without gentle planetary auto-rotation
  --fullscreen         Hide side HUD on launch (toggle anytime with Tab)
  --offline            Run offline without fetching live network feeds
  --snapshot[=WxH]     Render one ANSI frame to stdout and exit
  --wait <SECS>        Seconds to warm up live feeds before --snapshot (default 3)
  -h, --help           Show this help message

CONTROLS (IN APP):
  Mouse Drag / WASD / Arrows   Rotate 3D Earth with inertia
  Scroll / + / -               Zoom orbital <-> regional
  Space                        Toggle auto-spin
  1..9                         Toggle Satellites, Quakes, Flights, Lightning,
                               Subsea Cables, Aurora, Events, Grid, City Lights
  f                            Follow ISS -> Tiangong -> Hubble -> Free
  0 / h                        Fly to Home city
  g                            Pull live ADS-B flights around camera center
  [ / ] or n / p / Click       Browse & inspect live telemetry events
  Enter                        Fly & lock reticle onto selected event
  m / t / Tab / ? / q          Filter / Solar mode / HUD / Help / Quit"
    );
}

fn print_uninstall_help() {
    println!(
        "\
USAGE:
  terrapulse uninstall [OPTIONS]

Remove the installed terrapulse binary (terrapulse stores no config or cache files).

OPTIONS:
  -y, --yes    Skip confirmation prompt
  -h, --help   Show this help message"
    );
}

fn find_other_binaries_on_path(removed: &Path, path_var: Option<&OsStr>) -> Vec<PathBuf> {
    let Some(path_var) = path_var else {
        return Vec::new();
    };
    let bin_name = if cfg!(windows) {
        "terrapulse.exe"
    } else {
        "terrapulse"
    };
    let mut found = Vec::new();
    for dir in std::env::split_paths(path_var) {
        let candidate = dir.join(bin_name);
        if candidate == removed || !candidate.is_file() {
            continue;
        }
        let resolved = fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if resolved != removed && !found.iter().any(|p: &PathBuf| p == &candidate || p == &resolved)
        {
            found.push(candidate);
        }
    }
    found
}

fn uninstall_binary(
    target: &Path,
    yes: bool,
    color: bool,
    reader: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<bool> {
    let badge = if color { "\x1b[1;36m◈\x1b[0m" } else { "◈" };
    if !yes {
        write!(out, "{badge} Remove {}? [y/N] ", target.display())?;
        out.flush()?;
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let answer = line.trim().to_ascii_lowercase();
        if answer != "y" && answer != "yes" {
            writeln!(out, "Uninstall cancelled.")?;
            return Ok(false);
        }
    }
    fs::remove_file(target)?;
    writeln!(out, "{badge} Removed {}", target.display())?;
    writeln!(out, "{badge} terrapulse has been uninstalled.")?;
    Ok(true)
}

fn run_uninstall(yes: bool) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let color_out = io::stdout().is_terminal();
    let color_err = io::stderr().is_terminal();
    let err_badge = if color_err { "\x1b[1;31m✗\x1b[0m" } else { "✗" };

    match uninstall_binary(&exe, yes, color_out, &mut io::stdin().lock(), &mut io::stdout()) {
        Ok(true) => {
            let others = find_other_binaries_on_path(&exe, std::env::var_os("PATH").as_deref());
            for other in others {
                println!(
                    "  Note: another terrapulse binary still exists at {} (run it with 'uninstall' to remove it too).",
                    other.display()
                );
            }
            Ok(())
        }
        Ok(false) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            #[cfg(windows)]
            {
                eprintln!("{err_badge} Could not delete running executable {}", exe.display());
                eprintln!("  Remove it manually with: Remove-Item \"{}\"", exe.display());
            }
            #[cfg(not(windows))]
            {
                let escaped = exe.to_string_lossy().replace('\'', "'\\''");
                eprintln!("{err_badge} Permission denied removing {}", exe.display());
                eprintln!("  Try: sudo rm -f '{escaped}'");
            }
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("{err_badge} Failed to remove {}: {e}", exe.display());
            std::process::exit(1);
        }
    }
}

// Enable click + button-drag + scroll wheel + SGR encoding ONLY (no ?1003h hover spam!)
const MOUSE_ENABLE: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const MOUSE_DISABLE: &[u8] = b"\x1b[?1006l\x1b[?1002l\x1b[?1000l";

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut out = io::stdout();
        execute!(out, EnterAlternateScreen, cursor::Hide)?;
        out.write_all(MOUSE_ENABLE)?;
        out.flush()?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = out.write_all(MOUSE_DISABLE);
        let _ = execute!(out, cursor::Show, LeaveAlternateScreen);
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
    }
}

fn install_panic_hook() {
    let orig = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut out = io::stdout();
        let _ = out.write_all(MOUSE_DISABLE);
        let _ = execute!(out, cursor::Show, LeaveAlternateScreen);
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
        orig(info);
    }));
}

fn toggle_layer(layers: &mut LayerToggles, num: usize) -> Option<&'static str> {
    match num {
        1 => {
            layers.satellites = !layers.satellites;
            Some(if layers.satellites { "Satellites ON" } else { "Satellites OFF" })
        }
        2 => {
            layers.earthquakes = !layers.earthquakes;
            Some(if layers.earthquakes { "Earthquakes ON" } else { "Earthquakes OFF" })
        }
        3 => {
            layers.flights = !layers.flights;
            Some(if layers.flights { "ADS-B Flights ON" } else { "ADS-B Flights OFF" })
        }
        4 => {
            layers.lightning = !layers.lightning;
            Some(if layers.lightning { "Live Lightning ON" } else { "Live Lightning OFF" })
        }
        5 => {
            layers.cables = !layers.cables;
            Some(if layers.cables { "Subsea Cables ON" } else { "Subsea Cables OFF" })
        }
        6 => {
            layers.aurora = !layers.aurora;
            Some(if layers.aurora { "NOAA Aurora ON" } else { "NOAA Aurora OFF" })
        }
        7 => {
            layers.events = !layers.events;
            Some(if layers.events { "NASA EONET Events ON" } else { "NASA EONET Events OFF" })
        }
        8 => {
            layers.grid = !layers.grid;
            Some(if layers.grid { "Lat/Lon Grid ON" } else { "Lat/Lon Grid OFF" })
        }
        9 => {
            layers.city_lights = !layers.city_lights;
            Some(if layers.city_lights { "Night City Lights ON" } else { "Night City Lights OFF" })
        }
        _ => None,
    }
}

fn main() -> io::Result<()> {
    let cfg = match parse_args() {
        Ok(Command::Run(c)) => c,
        Ok(Command::Uninstall { yes }) => return run_uninstall(yes),
        Ok(Command::Help) => {
            print_help();
            return Ok(());
        }
        Ok(Command::UninstallHelp) => {
            print_uninstall_help();
            return Ok(());
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };

    let assets = EarthAssets::load();
    let custom_home = match (cfg.lat, cfg.lon) {
        (Some(la), Some(lo)) => Some((la, lo)),
        _ => None,
    };
    let hub = TelemetryHub::start(custom_home, cfg.offline);

    // Snapshot mode: warm up feeds briefly, render a single frame to stdout, and exit
    if let Some((cols, rows)) = cfg.snapshot {
        if !cfg.offline && cfg.wait_secs > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(cfg.wait_secs));
        }
        let mut camera = {
            let st = hub.state.lock().unwrap();
            let lat = cfg.lat.unwrap_or(st.home.lat.clamp(-60.0, 60.0));
            let lon = cfg.lon.unwrap_or(st.home.lon);
            let mut c = Camera::new(lat, lon);
            c.zoom = cfg.zoom;
            c.auto_spin = false;
            c
        };
        camera.tick(0.016);

        let mut canvas = Canvas::new(cols, rows);
        canvas.clear(BG_SPACE);
        let sidebar_w = if cfg.show_hud && cols >= 92 {
            (cols * 30 / 100).clamp(34, 46)
        } else {
            0
        };
        let globe_cols = cols - sidebar_w;
        let vp = GlobeViewport::new(globe_cols, rows.saturating_sub(1), camera.zoom, cfg.aspect);

        let layers = LayerToggles::default();
        let lighting = LightingMode::RealTimeSolar;
        let (feed_items, ltg_rate) = {
            let mut st = hub.state.lock().unwrap();
            st.propagate_all_satellites(Utc::now(), true);
            let ltg = st.prune_lightning();
            let items = build_feed_items(&st, FeedFilter::All);
            render_globe(&mut canvas, &vp, &camera, &assets, &st, &layers, lighting, items.first().map(|i| i.to_locked()).as_ref(), 1.2);
            let _ = render_hud(
                &mut canvas,
                globe_cols,
                sidebar_w > 0,
                &camera,
                &st,
                &layers,
                lighting,
                FollowMode::Free,
                FeedFilter::All,
                &items,
                0,
                ltg,
                false,
                None,
            );
            (items, ltg)
        };
        let _ = (feed_items, ltg_rate);
        let ansi = canvas.render_snapshot_ansi();
        let mut out = io::stdout().lock();
        out.write_all(ansi)?;
        out.write_all(b"\n")?;
        out.flush()?;
        hub.shutdown();
        return Ok(());
    }

    install_panic_hook();
    let _guard = TerminalGuard::enter()?;

    let (init_cols, init_rows) = terminal::size()?;
    let mut canvas = Canvas::new(init_cols as usize, init_rows as usize);

    let mut camera = Camera::new(cfg.lat.unwrap_or(28.0), cfg.lon.unwrap_or(-95.0));
    camera.zoom = cfg.zoom;
    camera.auto_spin = cfg.auto_spin;
    let mut centered_on_detected_home = cfg.lat.is_some() || cfg.lon.is_some();

    let mut layers = LayerToggles::default();
    let mut lighting = LightingMode::RealTimeSolar;
    let mut show_hud = cfg.show_hud;
    let mut show_help = false;
    let mut follow = FollowMode::Free;
    let mut filter = FeedFilter::All;
    let mut selected_idx: usize = 0;
    let mut locked_override: Option<LockedMarker> = None;

    let mut toast: Option<(String, Instant)> = Some((
        "Connecting live planetary streams (CelesTrak, USGS, ADS-B, Blitzortung, NOAA, EONET)...".into(),
        Instant::now() + Duration::from_secs(4),
    ));

    let start_inst = Instant::now();
    let mut last_frame = Instant::now();
    let mut last_render = Instant::now() - Duration::from_secs(1);
    let mut last_track_rebuild = Instant::now() - Duration::from_secs(30);
    let mut last_feed_rebuild = Instant::now() - Duration::from_secs(10);
    let mut feed_dirty = true;
    let mut last_adsb_auto = Instant::now();
    let mut last_adsb_center = (camera.lat, camera.lon);
    let mut camera_settled_since = Instant::now();
    let mut avg_flush_ms: f64 = 3.0;

    // Mouse drag tracking
    let mut dragging = false;
    let mut drag_start_cell: (u16, u16) = (0, 0);
    let mut last_mouse_cell: (u16, u16) = (0, 0);
    let mut drag_moved = false;

    let mut last_layout = HudLayout::default();
    let mut last_vp = GlobeViewport::new(init_cols as usize, init_rows as usize, camera.zoom, cfg.aspect);
    let mut last_feed_items: Vec<FeedItem> = Vec::new();
    let mut cached_ltg_rate: usize = 0;

    let mut out = io::stdout();

    'main: loop {
        // Phase 1: Wait / coalesce input events WITHOUT flooding the terminal emulator.
        // - If idle > 28ms, any key or click renders immediately (~0ms latency).
        // - During 120Hz mouse drags or held keys, coalesce events for >= 28ms (~35 FPS cap)
        //   so the terminal PTY never backs up behind the cursor.
        let actively_moving = dragging
            || camera.fly_target.is_some()
            || camera.vel_lat.abs() > 0.02
            || camera.vel_lon.abs() > 0.02;
        let min_interval_ms = (avg_flush_ms * 2.0).clamp(28.0, 90.0);
        let idle_interval_ms = if camera.auto_spin { 65.0 } else { 120.0 };
        let frame_budget = Duration::from_millis(if actively_moving {
            min_interval_ms as u64
        } else {
            idle_interval_ms as u64
        });
        let min_gap = Duration::from_millis(min_interval_ms as u64);

        let mut drag_dx_total = 0.0f64;
        let mut drag_dy_total = 0.0f64;
        let mut needs_immediate_render = false;

        // crossterm's `use-dev-tty` backend skips checking its parser buffer and
        // polling when given `Duration::ZERO` (crossterm-rs/crossterm#839), so
        // use a 1ms floor for immediate polls and cap burst draining by wall time.
        const POLL_IMMEDIATE: Duration = Duration::from_millis(1);

        loop {
            let since_render = last_render.elapsed();
            let timeout = if needs_immediate_render {
                min_gap.saturating_sub(since_render)
            } else {
                frame_budget.saturating_sub(since_render)
            };

            if !event::poll(timeout.max(POLL_IMMEDIATE))? {
                break;
            }

            // Drain all currently buffered events in one bounded burst
            let burst_start = Instant::now();
            let mut drained = 0usize;
            while drained < 64
                && burst_start.elapsed() < Duration::from_millis(6)
                && event::poll(POLL_IMMEDIATE)?
            {
                drained += 1;
                match event::read()? {
                    Event::Resize(w, h) => {
                        canvas.resize((w as usize).max(40), (h as usize).max(16));
                        needs_immediate_render = true;
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        needs_immediate_render = true;
                        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                            break 'main;
                        }
                        if show_help && !matches!(key.code, KeyCode::Char('?') | KeyCode::Esc | KeyCode::Char('q')) {
                            show_help = false;
                            continue;
                        }
                        match key.code {
                            KeyCode::Char('q') => break 'main,
                            KeyCode::Esc => {
                                if show_help {
                                    show_help = false;
                                } else {
                                    follow = FollowMode::Free;
                                    locked_override = None;
                                }
                            }
                            KeyCode::Char('?') => show_help = !show_help,
                            KeyCode::Tab | KeyCode::Char('i') => show_hud = !show_hud,
                            KeyCode::Char(' ') => {
                                follow = FollowMode::Free;
                                camera.auto_spin = !camera.auto_spin;
                                toast = Some((
                                    if camera.auto_spin { "Auto-spin resumed".into() } else { "Auto-spin paused".into() },
                                    Instant::now() + Duration::from_secs(2),
                                ));
                            }
                            KeyCode::Left | KeyCode::Char('a') => {
                                follow = FollowMode::Free;
                                camera.auto_spin = false;
                                camera.nudge(0.0, -3.2 / camera.zoom.sqrt());
                            }
                            KeyCode::Right | KeyCode::Char('d') => {
                                follow = FollowMode::Free;
                                camera.auto_spin = false;
                                camera.nudge(0.0, 3.2 / camera.zoom.sqrt());
                            }
                            KeyCode::Up | KeyCode::Char('w') => {
                                follow = FollowMode::Free;
                                camera.auto_spin = false;
                                camera.nudge(2.6 / camera.zoom.sqrt(), 0.0);
                            }
                            KeyCode::Down | KeyCode::Char('s') => {
                                follow = FollowMode::Free;
                                camera.auto_spin = false;
                                camera.nudge(-2.6 / camera.zoom.sqrt(), 0.0);
                            }
                            KeyCode::Char('+') | KeyCode::Char('=') => camera.zoom_by(1.18),
                            KeyCode::Char('-') | KeyCode::Char('_') => camera.zoom_by(1.0 / 1.18),
                            KeyCode::Char('t') => {
                                lighting = lighting.next();
                                toast = Some((
                                    format!("Lighting mode: {}", lighting.label()),
                                    Instant::now() + Duration::from_secs(2),
                                ));
                            }
                            KeyCode::Char('f') => {
                                follow = follow.next();
                                if let Some(lbl) = follow.label() {
                                    camera.auto_spin = false;
                                    toast = Some((
                                        format!("Tracking {} in real time", lbl),
                                        Instant::now() + Duration::from_secs(3),
                                    ));
                                } else {
                                    toast = Some((
                                        "Free orbital camera".into(),
                                        Instant::now() + Duration::from_secs(2),
                                    ));
                                }
                            }
                            KeyCode::Char('0') | KeyCode::Char('h') | KeyCode::Home => {
                                follow = FollowMode::Free;
                                camera.auto_spin = false;
                                let (hlat, hlon, city) = {
                                    let st = hub.state.lock().unwrap();
                                    (st.home.lat, st.home.lon, st.home.city.clone())
                                };
                                camera.fly_to(hlat, hlon, Some(1.65));
                                hub.request_flights_at(hlat, hlon);
                                toast = Some((
                                    format!("Flying to HOME ({})", city),
                                    Instant::now() + Duration::from_secs(3),
                                ));
                            }
                            KeyCode::Char('g') => {
                                hub.request_flights_at(camera.lat, camera.lon);
                                last_adsb_center = (camera.lat, camera.lon);
                                last_adsb_auto = Instant::now();
                                feed_dirty = true;
                                toast = Some((
                                    format!(
                                        "Pulling live ADS-B aircraft near {} {}",
                                        fmt_lat(camera.lat),
                                        fmt_lon(camera.lon)
                                    ),
                                    Instant::now() + Duration::from_secs(3),
                                ));
                            }
                            KeyCode::Char('r') => {
                                hub.trigger_refresh();
                                feed_dirty = true;
                                toast = Some((
                                    "Refreshing all live planetary feeds...".into(),
                                    Instant::now() + Duration::from_secs(3),
                                ));
                            }
                            KeyCode::Char('m') => {
                                filter = filter.next();
                                selected_idx = 0;
                                feed_dirty = true;
                            }
                            KeyCode::Char(']') | KeyCode::Char('n') | KeyCode::Char('j') => {
                                if !last_feed_items.is_empty() {
                                    selected_idx = (selected_idx + 1) % last_feed_items.len();
                                }
                            }
                            KeyCode::Char('[') | KeyCode::Char('p') | KeyCode::Char('k') => {
                                if !last_feed_items.is_empty() {
                                    selected_idx = if selected_idx == 0 {
                                        last_feed_items.len() - 1
                                    } else {
                                        selected_idx - 1
                                    };
                                }
                            }
                            KeyCode::Enter => {
                                if let Some(item) = last_feed_items.get(selected_idx) {
                                    follow = FollowMode::Free;
                                    camera.auto_spin = false;
                                    let target_z = if item.tag == "FLT" { Some(2.4) } else { Some(camera.zoom.max(1.35)) };
                                    camera.fly_to(item.lat, item.lon, target_z);
                                    locked_override = Some(item.to_locked());
                                    toast = Some((
                                        format!("Locked onto {}: {}", item.tag, item.title),
                                        Instant::now() + Duration::from_secs(3),
                                    ));
                                }
                            }
                            KeyCode::Char(c @ '1'..='9') => {
                                let n = (c as usize) - ('0' as usize);
                                if let Some(msg) = toggle_layer(&mut layers, n) {
                                    toast = Some((msg.into(), Instant::now() + Duration::from_secs(2)));
                                }
                            }
                            _ => {}
                        }
                    }
                    Event::Mouse(m) => {
                        let col = m.column as usize;
                        let row = m.row as usize;
                        let bar_row = canvas.rows.saturating_sub(1);

                        match m.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                needs_immediate_render = true;
                                if show_help {
                                    show_help = false;
                                    continue;
                                }
                                if row == bar_row {
                                    for &(c0, c1, num) in &last_layout.layer_pills {
                                        if col >= c0 && col < c1 {
                                            if let Some(msg) = toggle_layer(&mut layers, num) {
                                                toast = Some((msg.into(), Instant::now() + Duration::from_secs(2)));
                                            }
                                            break;
                                        }
                                    }
                                } else if last_layout.sidebar_width > 0 && row == last_layout.filter_row && col >= last_layout.sidebar_col {
                                    for &(c0, c1, f) in &last_layout.filter_tabs {
                                        if col >= c0 && col < c1 {
                                            filter = f;
                                            selected_idx = 0;
                                            feed_dirty = true;
                                            break;
                                        }
                                    }
                                } else if last_layout.sidebar_width > 0
                                    && col >= last_layout.sidebar_col
                                    && row >= last_layout.feed_start_row
                                    && row < last_layout.feed_start_row + last_layout.feed_visible_rows
                                {
                                    let idx = last_layout.feed_scroll + (row - last_layout.feed_start_row);
                                    if let Some(item) = last_feed_items.get(idx) {
                                        selected_idx = idx;
                                        follow = FollowMode::Free;
                                        camera.auto_spin = false;
                                        let tz = if item.tag == "FLT" { Some(2.4) } else { Some(camera.zoom.max(1.35)) };
                                        camera.fly_to(item.lat, item.lon, tz);
                                        locked_override = Some(item.to_locked());
                                    }
                                } else if col < last_vp.cols && row < last_vp.rows {
                                    dragging = true;
                                    drag_moved = false;
                                    drag_start_cell = (m.column, m.row);
                                    last_mouse_cell = (m.column, m.row);
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) if dragging => {
                                needs_immediate_render = true;
                                let dx = m.column as f64 - last_mouse_cell.0 as f64;
                                let dy = m.row as f64 - last_mouse_cell.1 as f64;
                                if (m.column as i32 - drag_start_cell.0 as i32).abs()
                                    + (m.row as i32 - drag_start_cell.1 as i32).abs()
                                    > 1
                                {
                                    drag_moved = true;
                                }
                                last_mouse_cell = (m.column, m.row);
                                drag_dx_total += dx;
                                drag_dy_total += dy;
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                needs_immediate_render = true;
                                if dragging && !drag_moved && col < last_vp.cols && row < last_vp.rows {
                                    let basis = camera.basis();
                                    let mut picked: Option<(usize, f64)> = None;
                                    for (i, item) in last_feed_items.iter().enumerate() {
                                        let v = math::lat_lon_to_vec3(item.lat, item.lon);
                                        if let Some((px, py, _)) = last_vp.project(&basis, v, item.alt_scale) {
                                            let ic = (px / 2) as f64;
                                            let ir = (py / 4) as f64;
                                            let d = (ic - col as f64).hypot((ir - row as f64) * 1.8);
                                            if d < 4.5 && picked.map(|p| d < p.1).unwrap_or(true) {
                                                picked = Some((i, d));
                                            }
                                        }
                                    }
                                    if let Some((idx, _)) = picked {
                                        selected_idx = idx;
                                        if let Some(item) = last_feed_items.get(idx) {
                                            follow = FollowMode::Free;
                                            camera.auto_spin = false;
                                            camera.fly_to(item.lat, item.lon, Some(camera.zoom.max(1.3)));
                                            locked_override = Some(item.to_locked());
                                        }
                                    } else if let Some((clat, clon)) = last_vp.unproject_cell(&basis, col, row) {
                                        follow = FollowMode::Free;
                                        camera.auto_spin = false;
                                        camera.fly_to(clat, clon, None);
                                    }
                                }
                                dragging = false;
                            }
                            MouseEventKind::ScrollUp => {
                                needs_immediate_render = true;
                                if last_layout.sidebar_width > 0 && col >= last_layout.sidebar_col {
                                    selected_idx = selected_idx.saturating_sub(1);
                                } else {
                                    camera.zoom_by(1.12);
                                }
                            }
                            MouseEventKind::ScrollDown => {
                                needs_immediate_render = true;
                                if last_layout.sidebar_width > 0 && col >= last_layout.sidebar_col {
                                    if !last_feed_items.is_empty() {
                                        selected_idx = (selected_idx + 1).min(last_feed_items.len() - 1);
                                    }
                                } else {
                                    camera.zoom_by(1.0 / 1.12);
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }

            if needs_immediate_render && last_render.elapsed() >= min_gap {
                break;
            }
        }

        let frame_start = Instant::now();
        let dt = (frame_start - last_frame).as_secs_f64().clamp(0.004, 0.12);
        last_frame = frame_start;
        last_render = frame_start;
        let elapsed = (frame_start - start_inst).as_secs_f64();

        if drag_dx_total.abs() > 0.0 || drag_dy_total.abs() > 0.0 {
            follow = FollowMode::Free;
            let sens = 1.65 / camera.zoom.sqrt();
            camera.drag(drag_dy_total * sens * 1.4, -drag_dx_total * sens);
            camera_settled_since = Instant::now();
        }

        // Single telemetry lock per frame!
        let rebuild_tracks = last_track_rebuild.elapsed() >= Duration::from_secs(20);
        if rebuild_tracks {
            last_track_rebuild = Instant::now();
        }
        let rebuild_feed = feed_dirty || last_feed_rebuild.elapsed() >= Duration::from_millis(500);
        if rebuild_feed {
            feed_dirty = false;
            last_feed_rebuild = Instant::now();
        }

        // Advance camera smoothly BEFORE acquiring the single render lock
        camera.tick(dt);

        // Auto-fetch regional ADS-B flights when zoomed in and settled over a new region
        if !cfg.offline && camera.zoom >= 1.75 && !dragging && camera.fly_target.is_none() {
            let moved_km = haversine_km(last_adsb_center.0, last_adsb_center.1, camera.lat, camera.lon);
            if moved_km > 280.0
                && camera_settled_since.elapsed() >= Duration::from_secs(2)
                && last_adsb_auto.elapsed() >= Duration::from_secs(6)
            {
                last_adsb_center = (camera.lat, camera.lon);
                last_adsb_auto = Instant::now();
                hub.request_flights_at(camera.lat, camera.lon);
                toast = Some((
                    format!(
                        "ADS-B radar shifted to {} {}",
                        fmt_lat(camera.lat),
                        fmt_lon(camera.lon)
                    ),
                    Instant::now() + Duration::from_secs(3),
                ));
            }
        } else {
            camera_settled_since = Instant::now();
        }

        let active_toast = match &toast {
            Some((msg, until)) if Instant::now() < *until => Some(msg.as_str()),
            _ => None,
        };

        let cols = canvas.cols;
        let rows = canvas.rows;
        let sidebar_w = if show_hud && cols >= 92 && rows >= 18 {
            (cols * 30 / 100).clamp(36, 46)
        } else {
            0
        };
        let globe_cols = cols - sidebar_w;
        let globe_rows = rows.saturating_sub(1);
        let vp = GlobeViewport::new(globe_cols, globe_rows, camera.zoom, cfg.aspect);

        canvas.clear(BG_SPACE);

        let layout = {
            let mut st = hub.state.lock().unwrap();
            if !centered_on_detected_home && st.home.detected {
                centered_on_detected_home = true;
                camera.lat = st.home.lat.clamp(-65.0, 65.0);
                camera.lon = st.home.lon;
                last_adsb_center = (camera.lat, camera.lon);
            }
            st.propagate_all_satellites(Utc::now(), rebuild_tracks);
            if rebuild_feed {
                cached_ltg_rate = st.prune_lightning();
                last_feed_items = build_feed_items(&st, filter);
            }
            if selected_idx >= last_feed_items.len() && !last_feed_items.is_empty() {
                selected_idx = last_feed_items.len() - 1;
            }
            if let Some(sk) = follow.sat_kind() {
                if let Some(sat) = st.satellites.iter().find(|s| s.kind == sk) {
                    camera.fly_to(sat.pos.lat, sat.pos.lon, None);
                }
            }
            let locked_marker = locked_override.clone().or_else(|| {
                follow.sat_kind().and_then(|sk| {
                    st.satellites.iter().find(|s| s.kind == sk).map(|s| LockedMarker {
                        lat: s.pos.lat,
                        lon: s.pos.lon,
                        alt_scale: (1.0 + (s.pos.alt_km / 6371.0) * 0.35).clamp(1.022, 1.11),
                        label: s.short_name.clone(),
                        color: canvas::ACCENT_GOLD,
                    })
                })
            });

            render_globe(
                &mut canvas,
                &vp,
                &camera,
                &assets,
                &st,
                &layers,
                lighting,
                locked_marker.as_ref(),
                elapsed,
            );
            render_hud(
                &mut canvas,
                globe_cols,
                sidebar_w > 0,
                &camera,
                &st,
                &layers,
                lighting,
                follow,
                filter,
                &last_feed_items,
                selected_idx,
                cached_ltg_rate,
                show_help,
                active_toast,
            )
        };

        last_layout = layout;
        last_vp = vp;

        // Emit ONLY changed cells!
        let ansi = canvas.render_diff_ansi();
        if !ansi.is_empty() {
            let w_start = Instant::now();
            out.write_all(ansi)?;
            out.flush()?;
            let flush_ms = w_start.elapsed().as_secs_f64() * 1000.0;
            avg_flush_ms = avg_flush_ms * 0.8 + flush_ms * 0.2;
        }
    }

    hub.shutdown();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::SystemTime;

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "terrapulse_test_{name}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parse_uninstall_subcommand_variants() {
        assert_eq!(
            parse_args_from(["uninstall".into()]).unwrap(),
            Command::Uninstall { yes: false }
        );
        assert_eq!(
            parse_args_from(["uninstall".into(), "-y".into()]).unwrap(),
            Command::Uninstall { yes: true }
        );
        assert_eq!(
            parse_args_from(["uninstall".into(), "--yes".into()]).unwrap(),
            Command::Uninstall { yes: true }
        );
        assert_eq!(
            parse_args_from(["uninstall".into(), "--help".into()]).unwrap(),
            Command::UninstallHelp
        );
        assert!(parse_args_from(["uninstall".into(), "--bogus".into()]).is_err());
        assert_eq!(
            parse_args_from(["--help".into()]).unwrap(),
            Command::Help
        );
    }

    #[test]
    fn uninstall_binary_respects_confirmation_and_yes_flag() {
        let dir = unique_temp_dir("confirm");
        let bin = dir.join("terrapulse");
        fs::write(&bin, b"binary").unwrap();

        // Declining keeps the binary intact
        let mut out = Vec::new();
        let removed =
            uninstall_binary(&bin, false, false, &mut Cursor::new(b"n\n"), &mut out).unwrap();
        assert!(!removed);
        assert!(bin.exists());
        assert!(String::from_utf8(out).unwrap().contains("Uninstall cancelled."));

        // Empty enter defaults to No
        let mut out = Vec::new();
        let removed =
            uninstall_binary(&bin, false, false, &mut Cursor::new(b"\n"), &mut out).unwrap();
        assert!(!removed);
        assert!(bin.exists());

        // Confirming with "y" removes the binary
        let mut out = Vec::new();
        let removed =
            uninstall_binary(&bin, false, false, &mut Cursor::new(b"y\n"), &mut out).unwrap();
        assert!(removed);
        assert!(!bin.exists());
        assert!(String::from_utf8(out).unwrap().contains("has been uninstalled."));

        // -y skips confirmation and removes immediately
        fs::write(&bin, b"binary").unwrap();
        let mut out = Vec::new();
        let removed =
            uninstall_binary(&bin, true, false, &mut Cursor::new(b""), &mut out).unwrap();
        assert!(removed);
        assert!(!bin.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_other_binaries_detects_remaining_copies_on_path() {
        let dir1 = unique_temp_dir("path1");
        let dir2 = unique_temp_dir("path2");
        let bin_name = if cfg!(windows) {
            "terrapulse.exe"
        } else {
            "terrapulse"
        };
        let removed = dir1.join(bin_name);
        let remaining = dir2.join(bin_name);
        fs::write(&remaining, b"other").unwrap();

        let joined = std::env::join_paths([&dir1, &dir2]).unwrap();
        let others = find_other_binaries_on_path(&removed, Some(joined.as_os_str()));
        assert_eq!(others, vec![remaining]);

        let _ = fs::remove_dir_all(&dir1);
        let _ = fs::remove_dir_all(&dir2);
    }
}
