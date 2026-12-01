use crate::canvas::{
    Canvas, Rgb, ACCENT_AMBER, ACCENT_GOLD, ACCENT_GREEN, ACCENT_PINK, ACCENT_RED,
    ACCENT_VIOLET, BG_SPACE, TEXT_PRIMARY,
};
use crate::geo::EarthAssets;
use crate::math::{heading_offset_deg, lat_lon_to_vec3, subsolar_point, vec3_to_lat_lon, Camera, CameraBasis, Vec3};
use crate::telemetry::{SatKind, TelemetryState};
use chrono::Utc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightingMode {
    RealTimeSolar,
    FullDaylight,
    NightOps,
}

impl LightingMode {
    pub fn next(self) -> Self {
        match self {
            Self::RealTimeSolar => Self::FullDaylight,
            Self::FullDaylight => Self::NightOps,
            Self::NightOps => Self::RealTimeSolar,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::RealTimeSolar => "SOLAR",
            Self::FullDaylight => "DAY",
            Self::NightOps => "NIGHT",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LayerToggles {
    pub satellites: bool,
    pub earthquakes: bool,
    pub flights: bool,
    pub lightning: bool,
    pub cables: bool,
    pub aurora: bool,
    pub events: bool,
    pub grid: bool,
    pub city_lights: bool,
}

impl Default for LayerToggles {
    fn default() -> Self {
        Self {
            satellites: true,
            earthquakes: true,
            flights: true,
            lightning: true,
            cables: true,
            aurora: true,
            events: true,
            grid: false,
            city_lights: true,
        }
    }
}

/// Geometry parameters of the current globe viewport (for mouse picking & rendering).
#[derive(Debug, Clone, Copy)]
pub struct GlobeViewport {
    pub cols: usize,
    pub rows: usize,
    pub cx_px: f64,
    pub cy_px: f64,
    pub radius_px: f64,
    pub aspect_x: f64,
}

impl GlobeViewport {
    pub fn new(cols: usize, rows: usize, zoom: f64, aspect_x: f64) -> Self {
        let sub_w = (cols * 2) as f64;
        let sub_h = (rows * 4) as f64;
        let radius_px = (sub_w / aspect_x).min(sub_h) * 0.43 * zoom;
        Self {
            cols,
            rows,
            cx_px: sub_w * 0.5,
            cy_px: sub_h * 0.5,
            radius_px,
            aspect_x,
        }
    }

    /// Project a 3D world unit vector (scaled by `alt_scale`) into Braille subpixels.
    /// Returns `Some((px, py, view_z))` if not occluded behind the unit Earth sphere.
    #[inline]
    pub fn project(&self, basis: &CameraBasis, world_unit: Vec3, alt_scale: f64) -> Option<(i32, i32, f64)> {
        let v = basis.world_to_view(world_unit.scale(alt_scale));
        // Visible if in front hemisphere OR orbiting outside the Earth's silhouette disc
        if v.z > 0.0 || (alt_scale > 1.001 && (v.x * v.x + v.y * v.y) > 1.0) {
            let px = (self.cx_px + v.x * self.radius_px * self.aspect_x).round() as i32;
            let py = (self.cy_px - v.y * self.radius_px).round() as i32;
            Some((px, py, v.z))
        } else {
            None
        }
    }

    /// Convert a terminal cell click `(col, row)` back to `(lat_deg, lon_deg)` on the globe.
    pub fn unproject_cell(&self, basis: &CameraBasis, col: usize, row: usize) -> Option<(f64, f64)> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let px = col as f64 * 2.0 + 1.0;
        let py = row as f64 * 4.0 + 2.0;
        let nx = (px - self.cx_px) / (self.radius_px * self.aspect_x);
        let ny = (self.cy_px - py) / self.radius_px;
        let r2 = nx * nx + ny * ny;
        if r2 > 1.0 {
            return None;
        }
        let nz = (1.0 - r2).sqrt();
        let world = basis.view_to_world(Vec3::new(nx, ny, nz));
        Some(vec3_to_lat_lon(world))
    }
}

#[derive(Debug, Clone)]
pub struct LockedMarker {
    pub lat: f64,
    pub lon: f64,
    pub alt_scale: f64,
    pub label: String,
    pub color: Rgb,
}

#[inline]
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[allow(clippy::too_many_arguments)]
pub fn render_globe(
    canvas: &mut Canvas,
    vp: &GlobeViewport,
    camera: &Camera,
    assets: &EarthAssets,
    telemetry: &TelemetryState,
    layers: &LayerToggles,
    lighting: LightingMode,
    locked: Option<&LockedMarker>,
    elapsed_sec: f64,
) {
    let basis = camera.basis();
    let now_utc = Utc::now();
    let (_, _, sun_world) = subsolar_point(now_utc);
    let sun_view = basis.world_to_view(sun_world);
    let half_vec = sun_view.add(Vec3::new(0.0, 0.0, 1.0)).normalize();

    let inv_rx = 1.0 / (vp.radius_px * vp.aspect_x);
    let inv_ry = 1.0 / vp.radius_px;

    // -----------------------------------------------------------------------
    // PASS 1 & 2: Raycasted 3D Earth surface shading + Fresnel atmospheric halo
    // -----------------------------------------------------------------------
    for row in 0..vp.rows {
        let py_center = row as f64 * 4.0 + 2.0;
        let ny = (vp.cy_px - py_center) * inv_ry;
        let ny2 = ny * ny;

        for col in 0..vp.cols {
            let px_center = col as f64 * 2.0 + 1.0;
            let nx = (px_center - vp.cx_px) * inv_rx;
            let r2 = nx * nx + ny2;

            if r2 > 1.0 {
                // Atmospheric limb halo outside the globe silhouette
                if r2 < 1.38 {
                    let dist = r2.sqrt() - 1.0; // 0.0 .. ~0.175
                    let glow = (-dist * 18.0).exp();
                    let limb_dir = Vec3::new(nx, ny, 0.0).normalize();
                    let limb_world = basis.view_to_world(limb_dir);
                    let limb_sun = match lighting {
                        LightingMode::RealTimeSolar => smoothstep(-0.25, 0.45, limb_world.dot(sun_world)),
                        LightingMode::FullDaylight => 0.85,
                        LightingMode::NightOps => 0.12,
                    };
                    let halo_color = Rgb::new(26, 44, 96).lerp(Rgb::new(56, 172, 245), limb_sun);
                    let bg = BG_SPACE.lerp(halo_color, (glow * 0.58).clamp(0.0, 0.72)).quantize();
                    canvas.set_bg(col, row, bg);
                }
                continue;
            }

            let nz = (1.0 - r2).sqrt();
            let n_view = Vec3::new(nx, ny, nz);
            let world = basis.view_to_world(n_view);
            let (lat, lon) = vec3_to_lat_lon(world);
            let is_land = assets.landmask.is_land(lat, lon);

            let sun_dot = match lighting {
                LightingMode::RealTimeSolar => world.dot(sun_world),
                LightingMode::FullDaylight => 0.65 + 0.30 * nz,
                LightingMode::NightOps => -0.35,
            };
            let day_factor = smoothstep(-0.15, 0.22, sun_dot);
            let sun_diffuse = (sun_dot.max(0.0)).powf(0.75);

            let mut color = if is_land {
                let polar = smoothstep(64.0, 76.0, lat.abs());
                let night_land = Rgb::new(19, 31, 50).lerp(Rgb::new(30, 44, 68), polar);
                let biome_day = Rgb::new(24, 72, 58).lerp(Rgb::new(48, 120, 84), sun_diffuse);
                let ice_day = Rgb::new(116, 148, 178).lerp(Rgb::new(186, 214, 236), sun_diffuse);
                let day_land = biome_day.lerp(ice_day, polar);
                night_land.lerp(day_land, day_factor)
            } else {
                let night_ocean = Rgb::new(5, 10, 22);
                let day_ocean = Rgb::new(11, 44, 90).lerp(Rgb::new(22, 88, 148), sun_diffuse);
                let mut ocean = night_ocean.lerp(day_ocean, day_factor);
                if matches!(lighting, LightingMode::RealTimeSolar) && day_factor > 0.2 {
                    let spec = n_view.dot(half_vec).max(0.0).powf(24.0) * 0.42 * day_factor;
                    if spec > 0.02 {
                        ocean = ocean.add_clamped(spec * 130.0, spec * 175.0, spec * 215.0);
                    }
                }
                ocean
            };

            // Twilight sunset/sunrise warm terminator glow
            if matches!(lighting, LightingMode::RealTimeSolar) && sun_dot > -0.17 && sun_dot < 0.14 {
                let tw = (1.0 - ((sun_dot + 0.015) / 0.155).abs()).clamp(0.0, 1.0);
                let tw_glow = tw * tw * 0.36;
                color = color.lerp(Rgb::new(158, 68, 40), tw_glow);
            }

            // Subtle Fresnel atmospheric rim lighting near sphere edge
            let rim = (1.0 - nz).powf(2.6);
            if rim > 0.04 {
                let rim_tint = Rgb::new(28, 54, 118).lerp(Rgb::new(66, 178, 245), day_factor);
                color = color.lerp(rim_tint, (rim * 0.46).clamp(0.0, 0.55));
            }

            // Soft NOAA Aurora Borealis / Australis polar sky glow
            if layers.aurora && telemetry.aurora.loaded && lat.abs() > 48.0 {
                let prob = telemetry.aurora.sample(lat, lon);
                if prob >= 12 {
                    let aur_phase = (elapsed_sec * 1.5).floor() * 0.5;
                    let shimmer = 0.80 + 0.20 * (lon * 0.14 + aur_phase).sin();
                    let strength = ((prob as f64 / 85.0) * shimmer * (0.45 + 0.55 * (1.0 - day_factor))).clamp(0.0, 0.72);
                    let aur_col = if prob > 45 {
                        Rgb::new(34, 211, 152).lerp(Rgb::new(168, 85, 247), ((prob as f64 - 45.0) / 55.0).clamp(0.0, 0.6))
                    } else {
                        Rgb::new(34, 197, 94)
                    };
                    color = color.lerp(aur_col, strength);
                }
            }

            canvas.set_bg(col, row, color.quantize());
        }
    }

    // -----------------------------------------------------------------------
    // PASS 3: High-DPI 2x4 Braille Vector Layers
    // -----------------------------------------------------------------------

    // 3a. Deep-space starfield (outside globe, low-churn discrete twinkle for dirty-diff efficiency)
    let sub_w = (vp.cols * 2) as f64;
    let sub_h = (vp.rows * 4) as f64;
    let star_tick = (elapsed_sec * 2.0).floor() * 0.5;
    for s in &assets.stars {
        let px = (s.x_norm * sub_w) as i32;
        let py = (s.y_norm * sub_h) as i32;
        let nx = (px as f64 - vp.cx_px) * inv_rx;
        let ny = (vp.cy_px - py as f64) * inv_ry;
        if nx * nx + ny * ny > 1.07 {
            let tw = 0.70 + 0.30 * (star_tick + s.phase).sin();
            let b = ((s.brightness as f64 * tw).clamp(48.0, 216.0) as u8) & 0xE0;
            let col = Rgb::new((b as f64 * 0.85) as u8, (b as f64 * 0.92) as u8, b).quantize();
            canvas.set_dot_clipped(px, py, col, 5, vp.cols, vp.rows);
        }
    }

    // 3b. Optional Lat/Lon Graticule [8]
    if layers.grid {
        let grid_col = Rgb::new(44, 72, 108);
        let eq_col = Rgb::new(66, 114, 156);
        // Parallels every 30 deg
        for lat_i in (-60..=60).step_by(30) {
            let col = if lat_i == 0 { eq_col } else { grid_col };
            let mut prev: Option<(i32, i32)> = None;
            for lon_i in (-180..=180).step_by(6) {
                let v = lat_lon_to_vec3(lat_i as f64, lon_i as f64);
                if let Some((px, py, z)) = vp.project(&basis, v, 1.0) {
                    if z > 0.04 {
                        if let Some((x0, y0)) = prev {
                            if (px - x0).abs() + (py - y0).abs() < 40 {
                                canvas.draw_line_clipped(x0, y0, px, py, col, 10, true, vp.cols, vp.rows);
                            }
                        }
                        prev = Some((px, py));
                    } else {
                        prev = None;
                    }
                } else {
                    prev = None;
                }
            }
        }
        // Meridians every 30 deg
        for lon_i in (-180..180).step_by(30) {
            let mut prev: Option<(i32, i32)> = None;
            for lat_i in (-84..=84).step_by(6) {
                let v = lat_lon_to_vec3(lat_i as f64, lon_i as f64);
                if let Some((px, py, z)) = vp.project(&basis, v, 1.0) {
                    if z > 0.04 {
                        if let Some((x0, y0)) = prev {
                            if (px - x0).abs() + (py - y0).abs() < 40 {
                                canvas.draw_line_clipped(x0, y0, px, py, grid_col, 10, true, vp.cols, vp.rows);
                            }
                        }
                        prev = Some((px, py));
                    } else {
                        prev = None;
                    }
                } else {
                    prev = None;
                }
            }
        }
    }

    // 3c. Global Undersea Fiber Optic Cables (TeleGeography) [5]
    if layers.cables {
        let cable_day = Rgb::new(16, 114, 148);
        let cable_night = Rgb::new(20, 144, 178);
        for cable in &assets.cables {
            for seg in &cable.segments {
                let mut prev: Option<(i32, i32)> = None;
                for &pt in seg {
                    if let Some((px, py, z)) = vp.project(&basis, pt, 1.0) {
                        if z > 0.05 {
                            if let Some((x0, y0)) = prev {
                                if (px - x0).abs() + (py - y0).abs() < 34 {
                                    let is_night = matches!(lighting, LightingMode::NightOps)
                                        || (matches!(lighting, LightingMode::RealTimeSolar)
                                            && pt.dot(sun_world) < 0.0);
                                    let col = if is_night { cable_night } else { cable_day };
                                    canvas.draw_line_clipped(x0, y0, px, py, col, 24, true, vp.cols, vp.rows);
                                }
                            }
                            prev = Some((px, py));
                        } else {
                            prev = None;
                        }
                    } else {
                        prev = None;
                    }
                }
            }
        }
    }

    // 3d. Razor-sharp Natural Earth 50m Coastlines
    let coast_day = Rgb::new(134, 232, 204).quantize();
    let coast_mid = Rgb::new(104, 186, 194).quantize();
    let coast_night = Rgb::new(78, 142, 184).quantize();
    for line in &assets.coastlines {
        let mut prev: Option<(i32, i32)> = None;
        for &pt in line {
            if let Some((px, py, z)) = vp.project(&basis, pt, 1.0) {
                if z > 0.015 {
                    if let Some((x0, y0)) = prev {
                        if (px - x0).abs() + (py - y0).abs() < 48 {
                            let col = match lighting {
                                LightingMode::FullDaylight => coast_day,
                                LightingMode::NightOps => coast_night,
                                LightingMode::RealTimeSolar => {
                                    let sd = pt.dot(sun_world);
                                    if sd > 0.14 {
                                        coast_day
                                    } else if sd > -0.10 {
                                        coast_mid
                                    } else {
                                        coast_night
                                    }
                                }
                            };
                            canvas.draw_line_clipped(x0, y0, px, py, col, 35, false, vp.cols, vp.rows);
                        }
                    }
                    prev = Some((px, py));
                } else {
                    prev = None;
                }
            } else {
                prev = None;
            }
        }
    }

    // 3e. Night-Side City Lights [9]
    if layers.city_lights {
        let city_dim = Rgb::new(208, 144, 56);
        let city_bright = Rgb::new(248, 216, 120);
        for city in &assets.cities {
            let show = match lighting {
                LightingMode::RealTimeSolar => city.pos.dot(sun_world) < 0.06,
                LightingMode::FullDaylight => false,
                LightingMode::NightOps => true,
            };
            if !show {
                continue;
            }
            if let Some((px, py, z)) = vp.project(&basis, city.pos, 1.0) {
                if z > 0.06 {
                    let col = if city.intensity > 150 { city_bright } else { city_dim };
                    canvas.set_dot_clipped(px, py, col, 45, vp.cols, vp.rows);
                }
            }
        }
    }

    // 3f. Shimmering Aurora Curtains in Braille [6] (precomputed hot points!)
    if layers.aurora && !telemetry.aurora.hot_points.is_empty() {
        let aur_tick = (elapsed_sec * 4.0).floor() * 0.5;
        for &(v, lon_deg, prob) in &telemetry.aurora.hot_points {
            let wave = ((lon_deg * 0.22 + aur_tick).sin() * 1.5).round() as i32;
            if let Some((px, py, z)) = vp.project(&basis, v, 1.018) {
                if z > 0.05 {
                    let col = if prob > 48 {
                        ACCENT_VIOLET.lerp(ACCENT_GREEN, 0.55).quantize()
                    } else {
                        ACCENT_GREEN
                    };
                    canvas.set_dot_clipped(px, py + wave, col, 50, vp.cols, vp.rows);
                }
            }
        }
    }

    // 3g. Satellite Orbital Ground Tracks [1]
    if layers.satellites {
        for sat in &telemetry.satellites {
            if sat.track.len() < 2 {
                continue;
            }
            let track_col = match sat.kind {
                SatKind::Iss => Rgb::new(235, 185, 38),
                SatKind::Tiangong => Rgb::new(228, 102, 168),
                SatKind::Hubble => Rgb::new(168, 118, 240),
                SatKind::Notable => continue,
            };
            let alt_scale = 1.0 + (sat.pos.alt_km / 6371.0) * 0.35;
            let mut prev: Option<(i32, i32)> = None;
            for &(tlat, tlon) in &sat.track {
                let v = lat_lon_to_vec3(tlat, tlon);
                if let Some((px, py, _)) = vp.project(&basis, v, alt_scale) {
                    if let Some((x0, y0)) = prev {
                        if (px - x0).abs() + (py - y0).abs() < 34 {
                            canvas.draw_line_clipped(x0, y0, px, py, track_col, 58, true, vp.cols, vp.rows);
                        }
                    }
                    prev = Some((px, py));
                } else {
                    prev = None;
                }
            }
        }
    }

    // Floating labels collected for collision-free Pass 4
    let mut labels: Vec<(i32, i32, String, Rgb, u8)> = Vec::new();

    // 3h. USGS Live Earthquakes [2]
    if layers.earthquakes {
        for (idx, eq) in telemetry.earthquakes.iter().enumerate() {
            let v = lat_lon_to_vec3(eq.lat, eq.lon);
            if let Some((px, py, z)) = vp.project(&basis, v, 1.0) {
                if z < 0.03 {
                    continue;
                }
                let col = if eq.mag >= 5.0 {
                    ACCENT_RED
                } else if eq.mag >= 4.0 {
                    ACCENT_AMBER
                } else {
                    ACCENT_GOLD
                };
                canvas.set_dot_clipped(px, py, col, 72, vp.cols, vp.rows);
                canvas.set_dot_clipped(px + 1, py, col, 72, vp.cols, vp.rows);
                // Animated expanding seismic pulse ring on significant quakes (M3.8+, or M3.2+ zoomed in)
                if eq.mag >= 3.8 || (camera.zoom >= 2.0 && eq.mag >= 3.2) {
                    canvas.set_dot_clipped(px, py + 1, col, 72, vp.cols, vp.rows);
                    let anim_t = (elapsed_sec * 8.0).floor() * 0.125;
                    let phase = (anim_t * 1.35 + idx as f64 * 0.73) % 1.0;
                    let base_r = ((eq.mag - 2.6).max(0.6) * 1.65 * camera.zoom.sqrt()).clamp(1.6, 8.0);
                    let ring_r = base_r * (0.45 + phase * 1.15);
                    let ring_col = col.scale(1.0 - phase * 0.65).quantize();
                    canvas.draw_circle_clipped(px, py, ring_r, ring_col, 68, vp.cols, vp.rows);
                }

                if eq.mag >= 4.6 || (camera.zoom >= 1.8 && eq.mag >= 3.5) {
                    labels.push((px + 3, py - 2, format!("M{:.1}", eq.mag), col, 60));
                }
            }
        }
    }

    // 3i. Live ADS-B Flights [3]
    if layers.flights {
        let flt_col = Rgb::new(125, 232, 255);
        let tail_col = Rgb::new(56, 168, 214);
        for (idx, flt) in telemetry.flights.iter().enumerate() {
            let v = lat_lon_to_vec3(flt.lat, flt.lon);
            if let Some((px, py, z)) = vp.project(&basis, v, 1.003) {
                if z < 0.04 {
                    continue;
                }
                // Short heading vector needle
                let dist_deg = (1.1 / camera.zoom.sqrt()).clamp(0.22, 1.1);
                let (dlat, dlon) = heading_offset_deg(flt.lat, flt.heading_deg, dist_deg);
                let head_v = lat_lon_to_vec3(flt.lat + dlat, flt.lon + dlon);
                if let Some((hx, hy, _)) = vp.project(&basis, head_v, 1.003) {
                    canvas.draw_line_clipped(px, py, hx, hy, tail_col, 74, false, vp.cols, vp.rows);
                }
                canvas.set_dot_clipped(px, py, flt_col, 76, vp.cols, vp.rows);
                canvas.set_dot_clipped(px + 1, py, flt_col, 76, vp.cols, vp.rows);

                if camera.zoom >= 2.2 && idx < 12 {
                    labels.push((px + 3, py - 1, flt.callsign.clone(), flt_col, 35));
                }
            }
        }
    }

    // 3j. NASA EONET Natural Events [7]
    if layers.events {
        for (idx, ev) in telemetry.events.iter().enumerate() {
            let v = lat_lon_to_vec3(ev.lat, ev.lon);
            if let Some((px, py, z)) = vp.project(&basis, v, 1.0) {
                if z < 0.04 {
                    continue;
                }
                let lower = ev.category.to_lowercase();
                let col = if lower.contains("volcan") || lower.contains("fire") {
                    Rgb::new(255, 118, 52)
                } else if lower.contains("storm") {
                    ACCENT_VIOLET
                } else {
                    Rgb::new(147, 197, 253)
                };
                let anim_t = (elapsed_sec * 6.0).floor() / 6.0;
                let pulse = 1.6 + ((anim_t * 2.1 + idx as f64).sin() * 0.5 + 0.5) * 2.0;
                canvas.set_dot_clipped(px, py, col, 79, vp.cols, vp.rows);
                canvas.draw_circle_clipped(px, py, pulse, col.scale(0.8).quantize(), 77, vp.cols, vp.rows);
            }
        }
    }

    // 3k. Real-Time Global Lightning Strikes (Blitzortung) [4]
    if layers.lightning {
        let now_inst = Instant::now();
        for strike in &telemetry.lightning {
            let age = now_inst.duration_since(strike.received_at).as_secs_f64();
            if age > 45.0 {
                continue;
            }
            let v = lat_lon_to_vec3(strike.lat, strike.lon);
            if let Some((px, py, z)) = vp.project(&basis, v, 1.004) {
                if z < 0.03 {
                    continue;
                }
                let freshness = (1.0 - age / 45.0).clamp(0.0, 1.0);
                let col = if age < 2.2 {
                    // Blazing white-cyan fresh flash!
                    Rgb::new(245, 252, 255)
                } else if age < 10.0 {
                    Rgb::new(103, 232, 249)
                } else {
                    Rgb::new(56, 132, 224).scale(0.45 + 0.55 * freshness).quantize()
                };
                canvas.set_dot_clipped(px, py, col, 88, vp.cols, vp.rows);
                if age < 2.5 {
                    let r = 1.0 + (age * 4.0).floor() * 0.6;
                    canvas.draw_circle_clipped(px, py, r, Rgb::new(165, 243, 252), 86, vp.cols, vp.rows);
                }
            }
        }
    }

    // 3l. Satellites & Space Stations (elevated above Earth limb!) [1]
    if layers.satellites {
        for sat in &telemetry.satellites {
            let v = lat_lon_to_vec3(sat.pos.lat, sat.pos.lon);
            let alt_scale = (1.0 + (sat.pos.alt_km / 6371.0) * 0.35).clamp(1.022, 1.11);
            if let Some((px, py, _)) = vp.project(&basis, v, alt_scale) {
                let (col, is_major) = match sat.kind {
                    SatKind::Iss => (ACCENT_GOLD, true),
                    SatKind::Tiangong => (ACCENT_PINK, true),
                    SatKind::Hubble => (ACCENT_VIOLET, true),
                    SatKind::Notable => (Rgb::new(186, 230, 253), false),
                };
                if is_major {
                    // Glowing diamond + subtle orbital halo
                    canvas.set_dot_clipped(px, py, Rgb::new(255, 255, 255), 95, vp.cols, vp.rows);
                    canvas.set_dot_clipped(px - 1, py, col, 93, vp.cols, vp.rows);
                    canvas.set_dot_clipped(px + 1, py, col, 93, vp.cols, vp.rows);
                    canvas.set_dot_clipped(px, py - 1, col, 93, vp.cols, vp.rows);
                    canvas.set_dot_clipped(px, py + 1, col, 93, vp.cols, vp.rows);
                    let sat_t = (elapsed_sec * 6.0).floor() / 6.0;
                    let halo = 2.6 + (sat_t * 3.0).sin() * 0.6;
                    canvas.draw_circle_clipped(px, py, halo, col.scale(0.85).quantize(), 90, vp.cols, vp.rows);
                    let prio = if sat.kind == SatKind::Iss { 100 } else { 85 };
                    labels.push((px + 4, py - 2, sat.short_name.clone(), col, prio));
                } else {
                    canvas.set_dot_clipped(px, py, col, 82, vp.cols, vp.rows);
                }
            }
        }
    }

    // 3m. Home Location Beacon
    {
        let hv = lat_lon_to_vec3(telemetry.home.lat, telemetry.home.lon);
        if let Some((px, py, z)) = vp.project(&basis, hv, 1.0) {
            if z > 0.04 {
                canvas.set_dot_clipped(px, py, ACCENT_GREEN, 94, vp.cols, vp.rows);
                canvas.draw_circle_clipped(px, py, 2.2, ACCENT_GREEN.scale(0.8), 91, vp.cols, vp.rows);
                labels.push((px + 4, py + 1, "HOME".to_string(), ACCENT_GREEN, 78));
            }
        }
    }

    // 3n. Locked / Selected Target Reticle
    if let Some(lock) = locked {
        let lv = lat_lon_to_vec3(lock.lat, lock.lon);
        if let Some((px, py, _)) = vp.project(&basis, lv, lock.alt_scale) {
            let cx = (px / 2).clamp(1, (vp.cols.saturating_sub(2)) as i32) as usize;
            let cy = (py / 4).clamp(1, (vp.rows.saturating_sub(2)) as i32) as usize;
            let blink = (elapsed_sec * 4.0).sin() > -0.3;
            let rc = if blink { lock.color } else { TEXT_PRIMARY };
            if cx >= 2 && cy >= 1 && cx + 2 < vp.cols && cy + 1 < vp.rows {
                canvas.set_char(cx - 2, cy - 1, '┌', rc, None, true);
                canvas.set_char(cx + 2, cy - 1, '┐', rc, None, true);
                canvas.set_char(cx - 2, cy + 1, '└', rc, None, true);
                canvas.set_char(cx + 2, cy + 1, '┘', rc, None, true);
            }
            labels.push((px + 6, py - 4, lock.label.clone(), lock.color, 110));
        }
    }

    // -----------------------------------------------------------------------
    // PASS 4: Collision-free floating badges over the globe
    // -----------------------------------------------------------------------
    labels.sort_by(|a, b| b.4.cmp(&a.4));
    let mut occupied: Vec<(usize, usize, usize)> = Vec::new(); // (row, c_start, c_end)
    for (px, py, text, color, _prio) in labels {
        let col = (px / 2).max(1) as usize;
        let row = (py / 4).max(2) as usize;
        let len = text.chars().count();
        if row >= vp.rows.saturating_sub(2) || col + len + 1 >= vp.cols {
            continue;
        }
        let overlaps = occupied.iter().any(|&(r, s, e)| {
            r.abs_diff(row) <= 1 && !(col + len + 1 < s || col > e + 1)
        });
        if overlaps {
            continue;
        }
        occupied.push((row, col, col + len));
        let bg = canvas.get_bg(col, row);
        let badge_bg = bg.lerp(Rgb::new(6, 10, 20), 0.72);
        canvas.draw_text(col, row, &text, color, Some(badge_bg), true, len);
    }
}
