use crate::canvas::{
    Canvas, Rgb, ACCENT_AMBER, ACCENT_CYAN, ACCENT_GOLD, ACCENT_GREEN, ACCENT_PINK, ACCENT_RED,
    ACCENT_TEAL, ACCENT_VIOLET, BG_PANEL, BG_PANEL_ALT, BG_SPACE, BORDER_ACTIVE, BORDER_DIM,
    TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY,
};
use crate::globe::{LayerToggles, LightingMode, LockedMarker};
use crate::math::{haversine_km, orbital_period_min, subsolar_point, Camera};
use crate::telemetry::{SatKind, TelemetryState};
use chrono::{TimeZone, Utc};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedFilter {
    All,
    Satellites,
    Quakes,
    Flights,
    Lightning,
    Events,
}

impl FeedFilter {
    pub const ALL: [FeedFilter; 6] = [
        FeedFilter::All,
        FeedFilter::Satellites,
        FeedFilter::Quakes,
        FeedFilter::Flights,
        FeedFilter::Lightning,
        FeedFilter::Events,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Satellites => "SAT",
            Self::Quakes => "EQ",
            Self::Flights => "FLT",
            Self::Lightning => "LTG",
            Self::Events => "ENV",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowMode {
    Free,
    Iss,
    Tiangong,
    Hubble,
}

impl FollowMode {
    pub fn next(self) -> Self {
        match self {
            Self::Free => Self::Iss,
            Self::Iss => Self::Tiangong,
            Self::Tiangong => Self::Hubble,
            Self::Hubble => Self::Free,
        }
    }

    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Free => None,
            Self::Iss => Some("ISS"),
            Self::Tiangong => Some("TIANGONG"),
            Self::Hubble => Some("HUBBLE"),
        }
    }

    pub fn sat_kind(self) -> Option<SatKind> {
        match self {
            Self::Free => None,
            Self::Iss => Some(SatKind::Iss),
            Self::Tiangong => Some(SatKind::Tiangong),
            Self::Hubble => Some(SatKind::Hubble),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FeedItem {
    pub tag: String,
    pub color: Rgb,
    pub title: String,
    pub meta: String,
    pub lat: f64,
    pub lon: f64,
    pub alt_scale: f64,
    pub label: String,
    pub details: Vec<(String, String)>,
}

impl FeedItem {
    pub fn to_locked(&self) -> LockedMarker {
        LockedMarker {
            lat: self.lat,
            lon: self.lon,
            alt_scale: self.alt_scale,
            label: self.label.clone(),
            color: self.color,
        }
    }
}

pub fn build_feed_items(telemetry: &TelemetryState, filter: FeedFilter) -> Vec<FeedItem> {
    let mut items = Vec::new();
    let now_ms = Utc::now().timestamp_millis();
    let now_inst = Instant::now();
    let home = &telemetry.home;

    // 1. Satellites
    if matches!(filter, FeedFilter::All | FeedFilter::Satellites) {
        let limit = if filter == FeedFilter::All { 4 } else { 22 };
        for sat in telemetry.satellites.iter().take(limit) {
            let color = match sat.kind {
                SatKind::Iss => ACCENT_GOLD,
                SatKind::Tiangong => ACCENT_PINK,
                SatKind::Hubble => ACCENT_VIOLET,
                SatKind::Notable => ACCENT_CYAN,
            };
            let dist = haversine_km(home.lat, home.lon, sat.pos.lat, sat.pos.lon);
            let period = orbital_period_min(sat.elements.mean_motion_rev_day);
            items.push(FeedItem {
                tag: "SAT".to_string(),
                color,
                title: sat.name.clone(),
                meta: format!("{:.0}km", sat.pos.alt_km),
                lat: sat.pos.lat,
                lon: sat.pos.lon,
                alt_scale: (1.0 + (sat.pos.alt_km / 6371.0) * 0.35).clamp(1.022, 1.11),
                label: sat.short_name.clone(),
                details: vec![
                    ("OBJECT".into(), format!("{} (#{})", sat.name, sat.norad_id)),
                    (
                        "ORBIT".into(),
                        format!(
                            "{:.0}km | {:.2}km/s | {:.1}m",
                            sat.pos.alt_km, sat.pos.vel_kms, period
                        ),
                    ),
                    (
                        "POS".into(),
                        format!(
                            "{} {} {}",
                            fmt_lat(sat.pos.lat),
                            fmt_lon(sat.pos.lon),
                            if sat.pos.sunlit { "☀" } else { "☾" }
                        ),
                    ),
                    (
                        "RANGE".into(),
                        format!(
                            "{:.0}km | Inc {:.1}°",
                            dist, sat.elements.inclination_deg
                        ),
                    ),
                ],
            });
        }
    }

    // 2. Earthquakes
    if matches!(filter, FeedFilter::All | FeedFilter::Quakes) {
        let limit = if filter == FeedFilter::All { 8 } else { 40 };
        for eq in telemetry.earthquakes.iter().take(limit) {
            let color = if eq.mag >= 5.0 {
                ACCENT_RED
            } else if eq.mag >= 4.0 {
                ACCENT_AMBER
            } else {
                ACCENT_GOLD
            };
            let age = fmt_age_ms(now_ms - eq.time_ms);
            let ts_str = Utc
                .timestamp_millis_opt(eq.time_ms)
                .single()
                .map(|t| t.format("%H:%M UTC").to_string())
                .unwrap_or_default();
            items.push(FeedItem {
                tag: format!("M{:.1}", eq.mag),
                color,
                title: eq.place.clone(),
                meta: age.clone(),
                lat: eq.lat,
                lon: eq.lon,
                alt_scale: 1.0,
                label: format!("M{:.1}", eq.mag),
                details: vec![
                    ("EVENT".into(), eq.place.clone()),
                    (
                        "SEISMIC".into(),
                        format!(
                            "M{:.1} | Depth {:.1} km{}",
                            eq.mag,
                            eq.depth_km,
                            if eq.tsunami { " | TSUNAMI" } else { "" }
                        ),
                    ),
                    (
                        "POS".into(),
                        format!("{}  {}", fmt_lat(eq.lat), fmt_lon(eq.lon)),
                    ),
                    (
                        "TIME".into(),
                        format!(
                            "{} ({}){}",
                            ts_str,
                            age,
                            eq.alert
                                .as_ref()
                                .map(|a| format!(" | Alert: {}", a.to_uppercase()))
                                .unwrap_or_default()
                        ),
                    ),
                ],
            });
        }
    }

    // 3. Natural Events (NASA EONET)
    if matches!(filter, FeedFilter::All | FeedFilter::Events) {
        let limit = if filter == FeedFilter::All { 4 } else { 30 };
        for ev in telemetry.events.iter().take(limit) {
            let lower = ev.category.to_lowercase();
            let color = if lower.contains("volcan") || lower.contains("fire") {
                Rgb::new(255, 118, 52)
            } else if lower.contains("storm") {
                ACCENT_VIOLET
            } else {
                ACCENT_CYAN
            };
            items.push(FeedItem {
                tag: "ENV".to_string(),
                color,
                title: ev.title.clone(),
                meta: short_category(&ev.category).to_string(),
                lat: ev.lat,
                lon: ev.lon,
                alt_scale: 1.0,
                label: short_category(&ev.category).to_string(),
                details: vec![
                    ("EVENT".into(), ev.title.clone()),
                    ("TYPE".into(), ev.category.clone()),
                    (
                        "POS".into(),
                        format!("{}  {}", fmt_lat(ev.lat), fmt_lon(ev.lon)),
                    ),
                    ("UPDATED".into(), ev.date_str.clone()),
                ],
            });
        }
    }

    // 4. Flights (ADS-B)
    if matches!(filter, FeedFilter::All | FeedFilter::Flights) {
        let limit = if filter == FeedFilter::All { 5 } else { 40 };
        for flt in telemetry.flights.iter().take(limit) {
            let dist = haversine_km(home.lat, home.lon, flt.lat, flt.lon);
            items.push(FeedItem {
                tag: "FLT".to_string(),
                color: Rgb::new(125, 232, 255),
                title: format!("{} ({})", flt.callsign, flt.aircraft_type),
                meta: format!("FL{:03}", (flt.alt_ft / 100).max(0)),
                lat: flt.lat,
                lon: flt.lon,
                alt_scale: 1.003,
                label: flt.callsign.clone(),
                details: vec![
                    (
                        "FLIGHT".into(),
                        format!(
                            "{} | {} {}",
                            flt.callsign, flt.aircraft_type, flt.registration
                        ),
                    ),
                    (
                        "VECTOR".into(),
                        format!(
                            "{} ft | {:.0} kt | HDG {:03.0}°",
                            flt.alt_ft, flt.speed_kt, flt.heading_deg
                        ),
                    ),
                    (
                        "POS".into(),
                        format!("{}  {}", fmt_lat(flt.lat), fmt_lon(flt.lon)),
                    ),
                    (
                        "RANGE".into(),
                        format!("{:.0} km from {} | ICAO {}", dist, home.city, flt.hex),
                    ),
                ],
            });
        }
    }

    // 5. Recent Lightning Strikes
    if matches!(filter, FeedFilter::All | FeedFilter::Lightning) {
        let limit = if filter == FeedFilter::All { 4 } else { 30 };
        for s in telemetry.lightning.iter().rev().take(limit) {
            let age_s = now_inst.duration_since(s.received_at).as_secs();
            items.push(FeedItem {
                tag: "LTG".to_string(),
                color: Rgb::new(165, 243, 252),
                title: format!("Lightning {} {}", fmt_lat(s.lat), fmt_lon(s.lon)),
                meta: format!("{}s ago", age_s),
                lat: s.lat,
                lon: s.lon,
                alt_scale: 1.004,
                label: "STRIKE".to_string(),
                details: vec![
                    ("EVENT".into(), "Real-Time Cloud-to-Ground Discharge".into()),
                    (
                        "POS".into(),
                        format!("{}  {}", fmt_lat(s.lat), fmt_lon(s.lon)),
                    ),
                    ("AGE".into(), format!("{}s ago (Blitzortung Live)", age_s)),
                    ("POLARITY".into(), format!("{} (region live)", s.polarity)),
                ],
            });
        }
    }

    items
}

/// Interactive hitboxes recorded during HUD rendering so mouse clicks work cleanly!
#[derive(Debug, Default)]
pub struct HudLayout {
    pub sidebar_col: usize,
    pub sidebar_width: usize,
    pub feed_start_row: usize,
    pub feed_visible_rows: usize,
    pub feed_scroll: usize,
    pub filter_row: usize,
    pub filter_tabs: Vec<(usize, usize, FeedFilter)>,
    pub layer_pills: Vec<(usize, usize, usize)>, // (col_start, col_end, layer_num 1..=9)
}

#[allow(clippy::too_many_arguments)]
pub fn render_hud(
    canvas: &mut Canvas,
    globe_cols: usize,
    show_sidebar: bool,
    camera: &Camera,
    telemetry: &TelemetryState,
    layers: &LayerToggles,
    lighting: LightingMode,
    follow: FollowMode,
    filter: FeedFilter,
    feed_items: &[FeedItem],
    selected_idx: usize,
    lightning_per_min: usize,
    show_help: bool,
    status_toast: Option<&str>,
) -> HudLayout {
    let mut layout = HudLayout::default();
    let cols = canvas.cols;
    let rows = canvas.rows;
    let now_utc = Utc::now();
    let (live_n, total_n) = telemetry.live_feed_count();

    // -----------------------------------------------------------------------
    // 1. Floating Observatory Header (Top-Left over deep space)
    // -----------------------------------------------------------------------
    let hdr_bg = Rgb::new(6, 10, 20);
    let title_bg = Some(hdr_bg);
    canvas.fill_rect(0, 0, globe_cols.min(54), 2, hdr_bg);
    canvas.draw_text(1, 0, "◈ TERRAPULSE", ACCENT_CYAN, title_bg, true, 13);

    let (dot, dot_col, status_txt) = if live_n > 0 {
        ("●", ACCENT_GREEN, format!("LIVE {}/{}", live_n, total_n))
    } else {
        ("◌", ACCENT_AMBER, "SYNCING".to_string())
    };
    canvas.draw_text(15, 0, dot, dot_col, title_bg, true, 2);
    canvas.draw_text(17, 0, &status_txt, dot_col, title_bg, true, 11);

    let utc_str = now_utc.format("%Y-%m-%d %H:%M:%S UTC").to_string();
    if globe_cols > 52 {
        canvas.draw_text(29, 0, &utc_str, TEXT_MUTED, title_bg, false, 24);
    }

    let (_, sun_lon, _) = subsolar_point(now_utc);
    let cam_line = format!(
        "CAM {} {}  {:.1}x  [{}]  ☀ {}",
        fmt_lat(camera.lat),
        fmt_lon(camera.lon),
        camera.zoom,
        lighting.label(),
        fmt_lon(sun_lon)
    );
    canvas.draw_text(
        1,
        1,
        &cam_line,
        TEXT_MUTED,
        title_bg,
        false,
        globe_cols.saturating_sub(2),
    );

    if let Some(flabel) = follow.label() {
        let badge = format!(" ◉ LOCKED: {} ", flabel);
        let bx = globe_cols.saturating_sub(badge.len() + 2);
        if bx > 50 {
            canvas.draw_text(bx, 0, &badge, Rgb::new(8, 12, 22), Some(ACCENT_GOLD), true, badge.len());
        }
    }

    if let Some(toast) = status_toast {
        let msg = format!(" ▸ {} ", toast);
        let r = rows.saturating_sub(3);
        canvas.draw_text(
            2,
            r,
            &msg,
            ACCENT_CYAN,
            Some(BG_PANEL_ALT),
            true,
            globe_cols.saturating_sub(4),
        );
    }

    // -----------------------------------------------------------------------
    // 2. Right Side Observatory Panel (when enabled and terminal wide enough)
    // -----------------------------------------------------------------------
    if show_sidebar && cols > globe_cols + 10 && rows >= 18 {
        let sx = globe_cols;
        let sw = cols - globe_cols;
        let inner_w = sw.saturating_sub(4);
        layout.sidebar_col = sx;
        layout.sidebar_width = sw;

        // Fill sidebar background
        canvas.fill_rect(sx, 0, sw, rows.saturating_sub(1), BG_SPACE);

        let mut cur_y = 0usize;

        // --- Box A: SOLAR & SPACE WEATHER (6 rows) ---
        let solar_h = 6usize;
        canvas.draw_box(
            sx,
            cur_y,
            sw,
            solar_h,
            Some("SOLAR & MAGNETOSPHERE"),
            BORDER_DIM,
            ACCENT_GOLD,
            BG_PANEL,
        );

        let flare_col = flare_class_color(&telemetry.solar.current_flare_class);
        let flare_line = format!(
            "X-RAY {:<5}  PEAK {:<5} {}",
            telemetry.solar.current_flare_class,
            telemetry.solar.max_flare_class,
            telemetry.solar.max_flare_time
        );
        canvas.draw_text(sx + 2, cur_y + 1, &flare_line, flare_col, Some(BG_PANEL), true, inner_w);

        let kp = telemetry.solar.kp_index;
        let kp_col = if kp >= 6.0 {
            ACCENT_RED
        } else if kp >= 4.0 {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        };
        let bar_slots = 10usize;
        let filled = ((kp / 9.0) * bar_slots as f64).round() as usize;
        let bar: String = (0..bar_slots)
            .map(|i| if i < filled { '━' } else { '╌' })
            .collect();
        let kp_line = format!("Kp {:3.1} [{}] {}", kp, bar, telemetry.solar.g_scale);
        canvas.draw_text(sx + 2, cur_y + 2, &kp_line, kp_col, Some(BG_PANEL), false, inner_w);

        // 6-Hour X-Ray Flux Sparkline
        let spark_blocks = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        canvas.draw_text(sx + 2, cur_y + 3, "6H FLUX ", TEXT_MUTED, Some(BG_PANEL), false, 8);
        let spark_avail = inner_w.saturating_sub(8);
        if telemetry.solar.flux_history.is_empty() {
            canvas.draw_text(sx + 10, cur_y + 3, "awaiting GOES-18...", TEXT_DIM, Some(BG_PANEL), false, spark_avail);
        } else {
            let n = telemetry.solar.flux_history.len().min(spark_avail);
            let start = telemetry.solar.flux_history.len() - n;
            for (i, &val) in telemetry.solar.flux_history[start..].iter().enumerate() {
                let idx = ((val * 7.0).round() as usize).min(7);
                let c = ACCENT_GREEN.lerp(ACCENT_RED, val);
                canvas.set_char(sx + 10 + i, cur_y + 3, spark_blocks[idx], c, Some(BG_PANEL), false);
            }
        }

        let aur_line = format!(
            "AURORA {:>2}% max  |  ⚡ {:>2}/m ({})",
            telemetry.aurora.max_prob, lightning_per_min, telemetry.lightning_total_seen
        );
        canvas.draw_text(sx + 2, cur_y + 4, &aur_line, ACCENT_TEAL, Some(BG_PANEL), false, inner_w);
        cur_y += solar_h;

        // --- Box B: ORBITAL TRACKING (6 rows) ---
        let orb_h = 6usize;
        if cur_y + orb_h < rows - 7 {
            canvas.draw_box(
                sx,
                cur_y,
                sw,
                orb_h,
                Some("ORBITAL TRACKING"),
                BORDER_DIM,
                ACCENT_CYAN,
                BG_PANEL,
            );
            if let Some(iss) = telemetry.satellites.iter().find(|s| s.kind == SatKind::Iss) {
                let dist = haversine_km(
                    telemetry.home.lat,
                    telemetry.home.lon,
                    iss.pos.lat,
                    iss.pos.lon,
                );
                let l1 = format!(
                    "ISS  {} {}  {}",
                    fmt_lat(iss.pos.lat),
                    fmt_lon(iss.pos.lon),
                    if iss.pos.sunlit { "☀" } else { "☾" }
                );
                let l2 = format!(
                    "     {:.0}km  {:.2}km/s  {:.0}km RNG",
                    iss.pos.alt_km, iss.pos.vel_kms, dist
                );
                canvas.draw_text(sx + 2, cur_y + 1, &l1, ACCENT_GOLD, Some(BG_PANEL), true, inner_w);
                canvas.draw_text(sx + 2, cur_y + 2, &l2, TEXT_PRIMARY, Some(BG_PANEL), false, inner_w);
            } else {
                canvas.draw_text(sx + 2, cur_y + 1, "ISS  syncing CelesTrak GP...", TEXT_DIM, Some(BG_PANEL), false, inner_w);
            }

            if let Some(css) = telemetry.satellites.iter().find(|s| s.kind == SatKind::Tiangong) {
                let l3 = format!(
                    "CSS  {} {}  Alt {:.0}km",
                    fmt_lat(css.pos.lat),
                    fmt_lon(css.pos.lon),
                    css.pos.alt_km
                );
                canvas.draw_text(sx + 2, cur_y + 3, &l3, ACCENT_PINK, Some(BG_PANEL), false, inner_w);
            }
            let l4 = format!(
                "HOME {} ({}) | {} sats  {} acft",
                telemetry.home.city,
                telemetry.home.country,
                telemetry.satellites.len(),
                telemetry.flights.len()
            );
            canvas.draw_text(sx + 2, cur_y + 4, &l4, ACCENT_GREEN, Some(BG_PANEL), false, inner_w);
            cur_y += orb_h;
        }

        // --- Reserve bottom 6 rows (above status bar) for TARGET INSPECTOR ---
        let inspector_h = 6usize;
        let max_bottom = rows.saturating_sub(1);
        let feed_h = max_bottom.saturating_sub(cur_y + inspector_h);

        // --- Box C: LIVE TELEMETRY FEED ---
        if feed_h >= 5 {
            canvas.draw_box(
                sx,
                cur_y,
                sw,
                feed_h,
                Some("LIVE TELEMETRY FEED"),
                BORDER_ACTIVE,
                ACCENT_CYAN,
                BG_PANEL,
            );

            // Filter tab strip on row cur_y + 1
            let f_row = cur_y + 1;
            layout.filter_row = f_row;
            let mut fx = sx + 2;
            for f in FeedFilter::ALL {
                let lbl = format!(" {} ", f.label());
                let active = f == filter;
                let (fg, bg) = if active {
                    (Rgb::new(8, 12, 22), ACCENT_CYAN)
                } else {
                    (TEXT_MUTED, BG_PANEL_ALT)
                };
                if fx + lbl.len() < sx + sw - 1 {
                    canvas.draw_text(fx, f_row, &lbl, fg, Some(bg), active, lbl.len());
                    layout.filter_tabs.push((fx, fx + lbl.len(), f));
                    fx += lbl.len() + 1;
                }
            }

            let list_start = cur_y + 2;
            let list_rows = feed_h.saturating_sub(3);
            layout.feed_start_row = list_start;
            layout.feed_visible_rows = list_rows;

            if feed_items.is_empty() {
                canvas.draw_text(
                    sx + 2,
                    list_start + 1,
                    "Streaming live planetary feeds...",
                    TEXT_DIM,
                    Some(BG_PANEL),
                    false,
                    inner_w,
                );
            } else {
                let clamped_sel = selected_idx.min(feed_items.len().saturating_sub(1));
                let scroll = if clamped_sel >= list_rows {
                    clamped_sel + 1 - list_rows
                } else {
                    0
                };
                layout.feed_scroll = scroll;

                for r in 0..list_rows {
                    let idx = scroll + r;
                    if idx >= feed_items.len() {
                        break;
                    }
                    let item = &feed_items[idx];
                    let is_sel = idx == clamped_sel;
                    let row_bg = if is_sel { BG_PANEL_ALT } else { BG_PANEL };
                    if is_sel {
                        canvas.fill_rect(sx + 1, list_start + r, sw - 2, 1, row_bg);
                    }
                    let cursor = if is_sel { "▸" } else { " " };
                    canvas.draw_text(sx + 1, list_start + r, cursor, ACCENT_CYAN, Some(row_bg), true, 1);

                    let tag = format!("{:<4}", item.tag);
                    canvas.draw_text(sx + 2, list_start + r, &tag, item.color, Some(row_bg), true, 4);

                    let meta_len = item.meta.chars().count();
                    let title_w = inner_w.saturating_sub(6 + meta_len);
                    canvas.draw_text(
                        sx + 7,
                        list_start + r,
                        &item.title,
                        if is_sel { TEXT_PRIMARY } else { TEXT_MUTED },
                        Some(row_bg),
                        is_sel,
                        title_w,
                    );
                    let meta_x = sx + sw - 2 - meta_len;
                    if meta_x > sx + 8 {
                        canvas.draw_text(meta_x, list_start + r, &item.meta, TEXT_DIM, Some(row_bg), false, meta_len);
                    }
                }
            }
            cur_y += feed_h;
        }

        // --- Box D: TARGET INSPECTOR ---
        if cur_y + inspector_h <= max_bottom {
            let sel_item = feed_items.get(selected_idx);
            let title = sel_item
                .map(|it| format!("INSPECTOR · {}", it.label))
                .unwrap_or_else(|| "INSPECTOR".to_string());
            let border = sel_item.map(|it| it.color).unwrap_or(BORDER_DIM);
            canvas.draw_box(
                sx,
                cur_y,
                sw,
                inspector_h,
                Some(&title),
                border,
                border,
                BG_PANEL,
            );
            if let Some(it) = sel_item {
                for (i, (k, v)) in it.details.iter().take(4).enumerate() {
                    let key_s = format!("{:<7} ", k);
                    canvas.draw_text(sx + 2, cur_y + 1 + i, &key_s, TEXT_DIM, Some(BG_PANEL), true, 8);
                    canvas.draw_text(
                        sx + 10,
                        cur_y + 1 + i,
                        v,
                        TEXT_PRIMARY,
                        Some(BG_PANEL),
                        i == 0,
                        inner_w.saturating_sub(8),
                    );
                }
            } else {
                canvas.draw_text(
                    sx + 2,
                    cur_y + 2,
                    "Click globe or Enter on feed item to fly & lock",
                    TEXT_DIM,
                    Some(BG_PANEL),
                    false,
                    inner_w,
                );
            }
        }
    }

    // -----------------------------------------------------------------------
    // 3. Bottom Layer Dock & Keybind Strip (Row = rows - 1)
    // -----------------------------------------------------------------------
    let bar_row = rows.saturating_sub(1);
    canvas.fill_rect(0, bar_row, cols, 1, BG_PANEL);

    let pills: [(usize, String, bool, Rgb); 9] = [
        (1, format!("1:SAT({})", telemetry.satellites.len()), layers.satellites, ACCENT_GOLD),
        (2, format!("2:EQ({})", telemetry.earthquakes.len()), layers.earthquakes, ACCENT_AMBER),
        (3, format!("3:FLT({})", telemetry.flights.len()), layers.flights, Rgb::new(125, 232, 255)),
        (4, format!("4:LTG({})", lightning_per_min), layers.lightning, Rgb::new(165, 243, 252)),
        (5, "5:CBL".into(), layers.cables, ACCENT_TEAL),
        (6, "6:AUR".into(), layers.aurora, ACCENT_GREEN),
        (7, format!("7:ENV({})", telemetry.events.len()), layers.events, Rgb::new(255, 118, 52)),
        (8, "8:GRD".into(), layers.grid, ACCENT_CYAN),
        (9, "9:CTY".into(), layers.city_lights, ACCENT_GOLD),
    ];

    let mut px = 1usize;
    for (num, txt, on, col) in pills {
        let len = txt.chars().count();
        if px + len + 2 >= cols {
            break;
        }
        let (fg, bg) = if on {
            (col, BG_PANEL_ALT)
        } else {
            (TEXT_DIM, BG_PANEL)
        };
        canvas.draw_text(px, bar_row, &txt, fg, Some(bg), on, len);
        layout.layer_pills.push((px, px + len, num));
        px += len + 1;
    }

    let hint = "Drag/WASD:Spin  +/-:Zoom  f:ISS  g:Planes  t:Sun  Tab:HUD  ?:Help  q:Quit";
    let hlen = hint.chars().count();
    if cols > px + hlen + 2 {
        canvas.draw_text(cols - hlen - 1, bar_row, hint, TEXT_MUTED, Some(BG_PANEL), false, hlen);
    } else if cols > px + 16 {
        let short = "Tab:HUD ?:Help q:Quit";
        let sl = short.len();
        if cols > px + sl + 1 {
            canvas.draw_text(cols - sl - 1, bar_row, short, TEXT_MUTED, Some(BG_PANEL), false, sl);
        }
    }

    // -----------------------------------------------------------------------
    // 4. Optional Centered Help Modal (?)
    // -----------------------------------------------------------------------
    if show_help && cols >= 62 && rows >= 22 {
        let mw = 60usize.min(cols - 4);
        let mh = 20usize.min(rows - 4);
        let mx = (cols - mw) / 2;
        let my = (rows - mh) / 2;
        canvas.draw_box(
            mx,
            my,
            mw,
            mh,
            Some("TERRAPULSE OBSERVATORY · CONTROLS & FEEDS"),
            ACCENT_CYAN,
            ACCENT_CYAN,
            BG_PANEL,
        );
        let lines = [
            ("NAVIGATION", ACCENT_GOLD, true),
            ("  Mouse Drag / WASD / Arrows    Rotate 3D Earth smoothly", TEXT_PRIMARY, false),
            ("  Mouse Scroll / + / -          Zoom orbital <-> regional", TEXT_PRIMARY, false),
            ("  Space                         Toggle gentle auto-spin", TEXT_PRIMARY, false),
            ("  Click Globe                   Fly to coordinates / nearby", TEXT_PRIMARY, false),
            ("  f                             Follow ISS -> CSS -> HST -> Free", TEXT_PRIMARY, false),
            ("  0 / h                         Fly to detected Home City", TEXT_PRIMARY, false),
            ("  g                             Fetch live ADS-B planes at center", TEXT_PRIMARY, false),
            ("LAYERS & INSPECTOR", ACCENT_GOLD, true),
            ("  1..9 (or click bottom bar)    Toggle planetary data layers", TEXT_PRIMARY, false),
            ("  [ / ] or n / p or Feed Click  Select & inspect live events", TEXT_PRIMARY, false),
            ("  Enter                         Fly camera & lock selected event", TEXT_PRIMARY, false),
            ("  m                             Cycle feed filter (ALL/SAT/EQ/..)", TEXT_PRIMARY, false),
            ("  t                             Cycle Solar / Full Day / Night Ops", TEXT_PRIMARY, false),
            ("  Tab / i                       Toggle side HUD (full-screen Earth)", TEXT_PRIMARY, false),
            ("  r / ? / q                     Force refresh / Help / Quit", TEXT_PRIMARY, false),
            ("LIVE OPEN FEEDS", ACCENT_TEAL, true),
            ("  CelesTrak · USGS · adsb.lol · Blitzortung · NOAA SWPC · EONET", TEXT_MUTED, false),
        ];
        for (i, (text, col, bold)) in lines.iter().enumerate() {
            if i + 2 >= mh {
                break;
            }
            canvas.draw_text(mx + 2, my + 1 + i, text, *col, Some(BG_PANEL), *bold, mw - 4);
        }
    }

    layout
}

fn flare_class_color(cls: &str) -> Rgb {
    match cls.chars().next() {
        Some('X') => ACCENT_RED,
        Some('M') => ACCENT_AMBER,
        Some('C') => ACCENT_GOLD,
        Some('B') | Some('A') => ACCENT_GREEN,
        _ => TEXT_MUTED,
    }
}

pub fn fmt_lat(lat: f64) -> String {
    let hemi = if lat >= 0.0 { 'N' } else { 'S' };
    format!("{:5.1}°{}", lat.abs(), hemi)
}

pub fn fmt_lon(lon: f64) -> String {
    let hemi = if lon >= 0.0 { 'E' } else { 'W' };
    format!("{:6.1}°{}", lon.abs(), hemi)
}

fn fmt_age_ms(delta_ms: i64) -> String {
    let mins = (delta_ms / 60_000).max(0);
    if mins < 60 {
        format!("{}m ago", mins)
    } else {
        format!("{}h ago", mins / 60)
    }
}

fn short_category(cat: &str) -> &'static str {
    let l = cat.to_lowercase();
    if l.contains("fire") {
        "FIRE"
    } else if l.contains("volcan") {
        "VOLC"
    } else if l.contains("storm") {
        "STORM"
    } else if l.contains("ice") {
        "ICE"
    } else {
        "EVENT"
    }
}
