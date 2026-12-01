use crate::math::{haversine_km, lat_lon_to_vec3, propagate_orbit, subsolar_point, OrbitalElements, SatPosition};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::Message;

#[derive(Debug, Clone)]
pub struct HomeLocation {
    pub city: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
    pub detected: bool,
}

impl Default for HomeLocation {
    fn default() -> Self {
        Self {
            city: "San Francisco".to_string(),
            country: "US".to_string(),
            lat: 37.7749,
            lon: -122.4194,
            detected: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SatKind {
    Iss,
    Tiangong,
    Hubble,
    Notable,
}

#[derive(Debug, Clone)]
pub struct Satellite {
    pub norad_id: u64,
    pub name: String,
    pub short_name: String,
    pub kind: SatKind,
    pub elements: OrbitalElements,
    pub pos: SatPosition,
    /// Ground track points (lat, lon) covering -25 min to +65 min around now.
    pub track: Vec<(f64, f64)>,
}

#[derive(Debug, Clone)]
pub struct Earthquake {
    #[allow(dead_code)]
    pub id: String,
    pub mag: f64,
    pub place: String,
    pub depth_km: f64,
    pub lat: f64,
    pub lon: f64,
    pub time_ms: i64,
    pub tsunami: bool,
    pub alert: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Flight {
    pub hex: String,
    pub callsign: String,
    pub aircraft_type: String,
    pub registration: String,
    pub lat: f64,
    pub lon: f64,
    pub alt_ft: i32,
    pub speed_kt: f64,
    pub heading_deg: f64,
}

#[derive(Debug, Clone)]
pub struct LightningStrike {
    pub lat: f64,
    pub lon: f64,
    pub received_at: Instant,
    pub polarity: i32,
}

#[derive(Debug, Clone)]
pub struct NaturalEvent {
    #[allow(dead_code)]
    pub id: String,
    pub title: String,
    pub category: String,
    pub lat: f64,
    pub lon: f64,
    pub date_str: String,
}

#[derive(Debug, Clone)]
pub struct SolarWeather {
    pub kp_index: f64,
    pub g_scale: String,
    pub current_flare_class: String,
    pub max_flare_class: String,
    pub max_flare_time: String,
    /// Normalized 0.0..1.0 log10 X-ray flux history (last 6h, ~32 points).
    pub flux_history: Vec<f64>,
    pub latest_flux_wm2: f64,
}

impl Default for SolarWeather {
    fn default() -> Self {
        Self {
            kp_index: 0.0,
            g_scale: "G0 Quiet".to_string(),
            current_flare_class: "--".to_string(),
            max_flare_class: "--".to_string(),
            max_flare_time: String::new(),
            flux_history: Vec::new(),
            latest_flux_wm2: 0.0,
        }
    }
}

/// NOAA OVATION global aurora probability grid (lon 0..359, lat -90..90 -> 360 x 181).
#[derive(Debug, Clone)]
pub struct AuroraGrid {
    pub probs: Vec<u8>, // len = 360 * 181
    /// Precomputed polar points with probability >= 18% (unit Vec3, lon_deg, prob) for O(N_hot) rendering.
    pub hot_points: Vec<(crate::math::Vec3, f64, u8)>,
    pub max_prob: u8,
    pub loaded: bool,
}

impl Default for AuroraGrid {
    fn default() -> Self {
        Self {
            probs: vec![0; 360 * 181],
            hot_points: Vec::new(),
            max_prob: 0,
            loaded: false,
        }
    }
}

impl AuroraGrid {
    #[inline]
    pub fn sample(&self, lat_deg: f64, lon_deg: f64) -> u8 {
        if !self.loaded {
            return 0;
        }
        let lon_i = (lon_deg.rem_euclid(360.0).floor() as usize).min(359);
        let lat_i = ((lat_deg + 90.0).round() as isize).clamp(0, 180) as usize;
        self.probs[lat_i * 360 + lon_i]
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum FeedStatus {
    Syncing,
    Live(Instant),
    Error(String),
}

impl FeedStatus {
    pub fn is_live(&self) -> bool {
        matches!(self, FeedStatus::Live(_))
    }
}

pub struct TelemetryState {
    pub home: HomeLocation,
    pub satellites: Vec<Satellite>,
    pub earthquakes: Vec<Earthquake>,
    pub flights: Vec<Flight>,
    pub flights_center: (f64, f64),
    pub lightning: VecDeque<LightningStrike>,
    pub lightning_total_seen: u64,
    pub solar: SolarWeather,
    pub aurora: AuroraGrid,
    pub events: Vec<NaturalEvent>,

    pub status_sats: FeedStatus,
    pub status_quakes: FeedStatus,
    pub status_flights: FeedStatus,
    pub status_lightning: FeedStatus,
    pub status_solar: FeedStatus,
    pub status_eonet: FeedStatus,
}

impl Default for TelemetryState {
    fn default() -> Self {
        Self {
            home: HomeLocation::default(),
            satellites: Vec::new(),
            earthquakes: Vec::new(),
            flights: Vec::new(),
            flights_center: (37.7749, -122.4194),
            lightning: VecDeque::with_capacity(600),
            lightning_total_seen: 0,
            solar: SolarWeather::default(),
            aurora: AuroraGrid::default(),
            events: Vec::new(),
            status_sats: FeedStatus::Syncing,
            status_quakes: FeedStatus::Syncing,
            status_flights: FeedStatus::Syncing,
            status_lightning: FeedStatus::Syncing,
            status_solar: FeedStatus::Syncing,
            status_eonet: FeedStatus::Syncing,
        }
    }
}

impl TelemetryState {
    /// Update all satellite orbital positions in real time (super fast, called every frame).
    pub fn propagate_all_satellites(&mut self, now: DateTime<Utc>, rebuild_tracks: bool) {
        let (_, _, sun_vec) = subsolar_point(now);
        for sat in &mut self.satellites {
            sat.pos = propagate_orbit(&sat.elements, now, sun_vec);
            if rebuild_tracks && matches!(sat.kind, SatKind::Iss | SatKind::Tiangong | SatKind::Hubble)
            {
                let mut pts = Vec::with_capacity(96);
                // -20 min to +70 min in 1-minute steps
                for m in -20..=70 {
                    let t = now + chrono::Duration::minutes(m);
                    let p = propagate_orbit(&sat.elements, t, sun_vec);
                    pts.push((p.lat, p.lon));
                }
                sat.track = pts;
            }
        }
    }

    /// Prune lightning strikes older than 90 seconds and return strikes in last 60s.
    pub fn prune_lightning(&mut self) -> usize {
        let now = Instant::now();
        while let Some(front) = self.lightning.front() {
            if now.duration_since(front.received_at) > Duration::from_secs(90) {
                self.lightning.pop_front();
            } else {
                break;
            }
        }
        self.lightning
            .iter()
            .filter(|s| now.duration_since(s.received_at) <= Duration::from_secs(60))
            .count()
    }

    pub fn live_feed_count(&self) -> (usize, usize) {
        let statuses = [
            &self.status_sats,
            &self.status_quakes,
            &self.status_flights,
            &self.status_lightning,
            &self.status_solar,
            &self.status_eonet,
        ];
        let live = statuses.iter().filter(|s| s.is_live()).count();
        (live, statuses.len())
    }
}

/// Shared handle to control background planetary telemetry workers.
pub struct TelemetryHub {
    pub state: Arc<Mutex<TelemetryState>>,
    shutdown: Arc<AtomicBool>,
    refresh_gen: Arc<AtomicU64>,
    adsb_target: Arc<Mutex<(f64, f64, u64)>>,
}

impl TelemetryHub {
    pub fn start(custom_home: Option<(f64, f64)>, offline: bool) -> Self {
        let mut init = TelemetryState::default();
        if let Some((lat, lon)) = custom_home {
            init.home = HomeLocation {
                city: format!("{:.2}°, {:.2}°", lat, lon),
                country: "CUSTOM".to_string(),
                lat,
                lon,
                detected: true,
            };
            init.flights_center = (lat, lon);
        }
        let state = Arc::new(Mutex::new(init));
        let shutdown = Arc::new(AtomicBool::new(false));
        let refresh_gen = Arc::new(AtomicU64::new(0));
        let init_center = {
            let s = state.lock().unwrap();
            (s.home.lat, s.home.lon, 0u64)
        };
        let adsb_target = Arc::new(Mutex::new(init_center));

        if !offline {
            // 1. Geolocation (if not custom) -> also updates initial ADS-B center
            if custom_home.is_none() {
                let st = Arc::clone(&state);
                let adsb = Arc::clone(&adsb_target);
                thread::spawn(move || {
                    if let Ok(home) = fetch_home_location() {
                        let lat = home.lat;
                        let lon = home.lon;
                        if let Ok(mut s) = st.lock() {
                            s.home = home;
                            s.flights_center = (lat, lon);
                        }
                        if let Ok(mut t) = adsb.lock() {
                            t.0 = lat;
                            t.1 = lon;
                            t.2 += 1;
                        }
                    }
                });
            }

            // 2. Satellites worker (CelesTrak Stations + Visual + WhereTheISS)
            spawn_periodic(
                Arc::clone(&state),
                Arc::clone(&shutdown),
                Arc::clone(&refresh_gen),
                Duration::from_secs(600),
                |st| {
                    match fetch_satellites() {
                        Ok(mut sats) => {
                            let now = Utc::now();
                            let (_, _, sun_vec) = subsolar_point(now);
                            for sat in &mut sats {
                                sat.pos = propagate_orbit(&sat.elements, now, sun_vec);
                                if matches!(sat.kind, SatKind::Iss | SatKind::Tiangong | SatKind::Hubble) {
                                    let mut pts = Vec::with_capacity(96);
                                    for m in -20..=70 {
                                        let t = now + chrono::Duration::minutes(m);
                                        let p = propagate_orbit(&sat.elements, t, sun_vec);
                                        pts.push((p.lat, p.lon));
                                    }
                                    sat.track = pts;
                                }
                            }
                            if let Ok(mut s) = st.lock() {
                                s.satellites = sats;
                                s.status_sats = FeedStatus::Live(Instant::now());
                            }
                        }
                        Err(e) => {
                            if let Ok(mut s) = st.lock() {
                                s.status_sats = FeedStatus::Error(e);
                            }
                        }
                    }
                },
            );

            // 3. USGS Earthquakes worker (every 60s)
            spawn_periodic(
                Arc::clone(&state),
                Arc::clone(&shutdown),
                Arc::clone(&refresh_gen),
                Duration::from_secs(60),
                |st| match fetch_earthquakes() {
                    Ok(eqs) => {
                        if let Ok(mut s) = st.lock() {
                            s.earthquakes = eqs;
                            s.status_quakes = FeedStatus::Live(Instant::now());
                        }
                    }
                    Err(e) => {
                        if let Ok(mut s) = st.lock() {
                            s.status_quakes = FeedStatus::Error(e);
                        }
                    }
                },
            );

            // 4. NOAA Space Weather + Aurora worker (every 300s)
            spawn_periodic(
                Arc::clone(&state),
                Arc::clone(&shutdown),
                Arc::clone(&refresh_gen),
                Duration::from_secs(300),
                |st| {
                    let solar_res = fetch_solar_weather();
                    let aurora_res = fetch_aurora_grid();
                    if let Ok(mut s) = st.lock() {
                        let mut any_ok = false;
                        if let Ok(sw) = solar_res {
                            s.solar = sw;
                            any_ok = true;
                        }
                        if let Ok(ag) = aurora_res {
                            s.aurora = ag;
                            any_ok = true;
                        }
                        if any_ok {
                            s.status_solar = FeedStatus::Live(Instant::now());
                        } else {
                            s.status_solar = FeedStatus::Error("NOAA timeout".to_string());
                        }
                    }
                },
            );

            // 5. NASA EONET Natural Events worker (every 600s)
            spawn_periodic(
                Arc::clone(&state),
                Arc::clone(&shutdown),
                Arc::clone(&refresh_gen),
                Duration::from_secs(600),
                |st| match fetch_eonet_events() {
                    Ok(evs) => {
                        if let Ok(mut s) = st.lock() {
                            s.events = evs;
                            s.status_eonet = FeedStatus::Live(Instant::now());
                        }
                    }
                    Err(e) => {
                        if let Ok(mut s) = st.lock() {
                            s.status_eonet = FeedStatus::Error(e);
                        }
                    }
                },
            );

            // 6. Regional ADS-B Flights worker (every 15s, or immediately on region change)
            {
                let st = Arc::clone(&state);
                let sd = Arc::clone(&shutdown);
                let rg = Arc::clone(&refresh_gen);
                let target = Arc::clone(&adsb_target);
                thread::spawn(move || {
                    let mut last_gen = u64::MAX;
                    let mut last_refresh = u64::MAX;
                    let mut last_fetch = Instant::now() - Duration::from_secs(60);
                    // Wait 400ms briefly so IP geolocation has a shot before first ADS-B fetch
                    thread::sleep(Duration::from_millis(400));
                    while !sd.load(Ordering::Relaxed) {
                        let (lat, lon, tgen) = *target.lock().unwrap();
                        let rgen = rg.load(Ordering::Relaxed);
                        let due = last_fetch.elapsed() >= Duration::from_secs(15)
                            || tgen != last_gen
                            || rgen != last_refresh;
                        if due {
                            last_gen = tgen;
                            last_refresh = rgen;
                            last_fetch = Instant::now();
                            match fetch_adsb_flights(lat, lon) {
                                Ok(flights) => {
                                    if let Ok(mut s) = st.lock() {
                                        s.flights = flights;
                                        s.flights_center = (lat, lon);
                                        s.status_flights = FeedStatus::Live(Instant::now());
                                    }
                                }
                                Err(e) => {
                                    if let Ok(mut s) = st.lock() {
                                        s.status_flights = FeedStatus::Error(e);
                                    }
                                }
                            }
                        }
                        thread::sleep(Duration::from_millis(250));
                    }
                });
            }

            // 7. Live Blitzortung Global Lightning WebSocket worker
            {
                let st = Arc::clone(&state);
                let sd = Arc::clone(&shutdown);
                thread::spawn(move || run_lightning_ws(st, sd));
            }
        }

        Self {
            state,
            shutdown,
            refresh_gen,
            adsb_target,
        }
    }

    pub fn trigger_refresh(&self) {
        self.refresh_gen.fetch_add(1, Ordering::Relaxed);
    }

    pub fn request_flights_at(&self, lat: f64, lon: f64) {
        if let Ok(mut t) = self.adsb_target.lock() {
            if haversine_km(t.0, t.1, lat, lon) > 80.0 {
                t.0 = lat;
                t.1 = lon;
                t.2 += 1;
            } else {
                t.2 += 1;
            }
        }
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

impl Drop for TelemetryHub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_periodic<F>(
    state: Arc<Mutex<TelemetryState>>,
    shutdown: Arc<AtomicBool>,
    refresh_gen: Arc<AtomicU64>,
    interval: Duration,
    work: F,
) where
    F: Fn(&Arc<Mutex<TelemetryState>>) + Send + 'static,
{
    thread::spawn(move || {
        let mut last_gen = refresh_gen.load(Ordering::Relaxed);
        let mut last_run = Instant::now() - interval;
        while !shutdown.load(Ordering::Relaxed) {
            let cur_gen = refresh_gen.load(Ordering::Relaxed);
            if last_run.elapsed() >= interval || cur_gen != last_gen {
                last_gen = cur_gen;
                last_run = Instant::now();
                work(&state);
            }
            thread::sleep(Duration::from_millis(300));
        }
    });
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(7))
        .timeout_read(Duration::from_secs(10))
        .user_agent("terrapulse/0.1 (planetary-telemetry-tui)")
        .build()
}

// --- 1. IP Geolocation ---
fn fetch_home_location() -> Result<HomeLocation, String> {
    #[derive(Deserialize)]
    struct IpWho {
        success: Option<bool>,
        city: Option<String>,
        country_code: Option<String>,
        latitude: Option<f64>,
        longitude: Option<f64>,
    }
    let resp: IpWho = http_agent()
        .get("https://ipwho.is/")
        .call()
        .map_err(|e| e.to_string())?
        .into_json()
        .map_err(|e| e.to_string())?;
    if resp.success == Some(false) {
        return Err("ipwho failed".into());
    }
    let lat = resp.latitude.ok_or("no lat")?;
    let lon = resp.longitude.ok_or("no lon")?;
    Ok(HomeLocation {
        city: resp.city.unwrap_or_else(|| "Home".to_string()),
        country: resp.country_code.unwrap_or_default(),
        lat,
        lon,
        detected: true,
    })
}

// --- 2. Satellites (CelesTrak GP JSON) ---
#[derive(Deserialize)]
struct CelesTrakGp {
    #[serde(rename = "OBJECT_NAME")]
    object_name: String,
    #[serde(rename = "NORAD_CAT_ID")]
    norad_cat_id: u64,
    #[serde(rename = "EPOCH")]
    epoch: String,
    #[serde(rename = "MEAN_MOTION")]
    mean_motion: f64,
    #[serde(rename = "ECCENTRICITY")]
    eccentricity: f64,
    #[serde(rename = "INCLINATION")]
    inclination: f64,
    #[serde(rename = "RA_OF_ASC_NODE")]
    ra_of_asc_node: f64,
    #[serde(rename = "ARG_OF_PERICENTER")]
    arg_of_pericenter: f64,
    #[serde(rename = "MEAN_ANOMALY")]
    mean_anomaly: f64,
}

fn parse_celestrak_epoch(s: &str) -> Option<DateTime<Utc>> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S"))
        .ok()
        .map(|ndt| ndt.and_utc())
}

fn fetch_satellites() -> Result<Vec<Satellite>, String> {
    let agent = http_agent();
    let mut raw: Vec<CelesTrakGp> = agent
        .get("https://celestrak.org/NORAD/elements/gp.php?GROUP=stations&FORMAT=json")
        .call()
        .map_err(|e| format!("celestrak: {e}"))?
        .into_json()
        .map_err(|e| format!("celestrak json: {e}"))?;

    // Also pull brightest visual satellites (Hubble, Earth observation, etc.)
    if let Ok(resp) = agent
        .get("https://celestrak.org/NORAD/elements/gp.php?GROUP=visual&FORMAT=json")
        .call()
    {
        if let Ok(vis) = resp.into_json::<Vec<CelesTrakGp>>() {
            raw.extend(vis);
        }
    }

    let mut sats = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    // Priority NORAD IDs and recognizable names
    let priority_names = [
        "ISS", "CSS", "TIANHE", "HST", "HUBBLE", "NOAA", "TERRA", "AQUA",
        "SENTINEL", "LANDSAT", "SUOMI", "ENVISAT", "CRYOSAT", "ICESAT", "JASON", "ALOS",
    ];

    // First pass: ISS, Tiangong, Hubble
    for item in &raw {
        let upper = item.object_name.to_uppercase();
        let kind = if item.norad_cat_id == 25544 || upper.starts_with("ISS (ZARYA)") {
            Some((SatKind::Iss, "ISS".to_string()))
        } else if item.norad_cat_id == 48274 || upper.contains("CSS (TIANHE)") {
            Some((SatKind::Tiangong, "CSS".to_string()))
        } else if item.norad_cat_id == 20580 || upper == "HST" {
            Some((SatKind::Hubble, "HST".to_string()))
        } else {
            None
        };
        if let Some((k, short)) = kind {
            if seen_ids.insert(item.norad_cat_id) {
                if let Some(epoch) = parse_celestrak_epoch(&item.epoch) {
                    sats.push(build_sat(item, epoch, k, short));
                }
            }
        }
    }

    // Second pass: notable bright satellites (skip rocket bodies / debris)
    for item in &raw {
        if sats.len() >= 22 {
            break;
        }
        if !seen_ids.contains(&item.norad_cat_id) {
            let upper = item.object_name.to_uppercase();
            if upper.contains("R/B") || upper.contains("DEB") || upper.contains("SL-") {
                continue;
            }
            let is_notable = priority_names.iter().any(|p| upper.contains(p));
            if is_notable || sats.len() < 12 {
                if let Some(epoch) = parse_celestrak_epoch(&item.epoch) {
                    seen_ids.insert(item.norad_cat_id);
                    let short = item
                        .object_name
                        .split_whitespace()
                        .next()
                        .unwrap_or("SAT")
                        .chars()
                        .take(8)
                        .collect();
                    sats.push(build_sat(item, epoch, SatKind::Notable, short));
                }
            }
        }
    }

    if sats.is_empty() {
        return Err("no satellites parsed".into());
    }
    Ok(sats)
}

fn build_sat(item: &CelesTrakGp, epoch: DateTime<Utc>, kind: SatKind, short_name: String) -> Satellite {
    Satellite {
        norad_id: item.norad_cat_id,
        name: item.object_name.trim().to_string(),
        short_name,
        kind,
        elements: OrbitalElements {
            epoch,
            mean_motion_rev_day: item.mean_motion,
            eccentricity: item.eccentricity,
            inclination_deg: item.inclination,
            raan_deg: item.ra_of_asc_node,
            arg_pericenter_deg: item.arg_of_pericenter,
            mean_anomaly_deg: item.mean_anomaly,
        },
        pos: SatPosition {
            lat: 0.0,
            lon: 0.0,
            alt_km: 420.0,
            vel_kms: 7.66,
            sunlit: true,
        },
        track: Vec::new(),
    }
}

// --- 3. USGS Earthquakes ---
fn fetch_earthquakes() -> Result<Vec<Earthquake>, String> {
    let val: serde_json::Value = http_agent()
        .get("https://earthquake.usgs.gov/earthquakes/feed/v1.0/summary/2.5_day.geojson")
        .call()
        .map_err(|e| format!("usgs: {e}"))?
        .into_json()
        .map_err(|e| format!("usgs json: {e}"))?;

    let features = val
        .get("features")
        .and_then(|v| v.as_array())
        .ok_or("missing features")?;
    let mut out = Vec::with_capacity(features.len());
    for f in features {
        let id = f
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let props = match f.get("properties") {
            Some(p) => p,
            None => continue,
        };
        let coords = match f
            .get("geometry")
            .and_then(|g| g.get("coordinates"))
            .and_then(|c| c.as_array())
        {
            Some(c) if c.len() >= 2 => c,
            _ => continue,
        };
        let lon = match coords[0].as_f64() {
            Some(x) => x,
            None => continue,
        };
        let lat = match coords[1].as_f64() {
            Some(x) => x,
            None => continue,
        };
        let depth_km = coords.get(2).and_then(|v| v.as_f64()).unwrap_or(10.0);
        let mag = props.get("mag").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let place = props
            .get("place")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown region")
            .to_string();
        let time_ms = props.get("time").and_then(|v| v.as_i64()).unwrap_or(0);
        let tsunami = props.get("tsunami").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
        let alert = props
            .get("alert")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        out.push(Earthquake {
            id,
            mag,
            place,
            depth_km,
            lat,
            lon,
            time_ms,
            tsunami,
            alert,
        });
    }
    // Sort by magnitude desc, then newest
    out.sort_by(|a, b| {
        b.mag
            .partial_cmp(&a.mag)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.time_ms.cmp(&a.time_ms))
    });
    Ok(out)
}

// --- 4. ADSB.lol Live Flights ---
fn fetch_adsb_flights(lat: f64, lon: f64) -> Result<Vec<Flight>, String> {
    let url = format!(
        "https://api.adsb.lol/v2/lat/{:.3}/lon/{:.3}/dist/250",
        lat, lon
    );
    let val: serde_json::Value = http_agent()
        .get(&url)
        .call()
        .map_err(|e| format!("adsb: {e}"))?
        .into_json()
        .map_err(|e| format!("adsb json: {e}"))?;

    let ac_list = val
        .get("ac")
        .and_then(|v| v.as_array())
        .ok_or("missing ac")?;
    let mut flights = Vec::new();
    for ac in ac_list {
        let flat = match ac.get("lat").and_then(|v| v.as_f64()) {
            Some(v) => v,
            None => continue,
        };
        let flon = match ac.get("lon").and_then(|v| v.as_f64()) {
            Some(v) => v,
            None => continue,
        };
        let alt_ft = match ac.get("alt_baro") {
            Some(v) if v.is_i64() => v.as_i64().unwrap() as i32,
            Some(v) if v.is_f64() => v.as_f64().unwrap() as i32,
            _ => continue, // Skip ground vehicles / parked planes
        };
        if alt_ft < 300 {
            continue;
        }
        let hex = ac
            .get("hex")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_uppercase();
        let callsign = ac
            .get("flight")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let callsign = if callsign.is_empty() { hex.clone() } else { callsign };
        let aircraft_type = ac
            .get("t")
            .and_then(|v| v.as_str())
            .unwrap_or("ACFT")
            .to_string();
        let registration = ac
            .get("r")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let speed_kt = ac.get("gs").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let heading_deg = ac
            .get("track")
            .or_else(|| ac.get("true_heading"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        flights.push(Flight {
            hex,
            callsign,
            aircraft_type,
            registration,
            lat: flat,
            lon: flon,
            alt_ft,
            speed_kt,
            heading_deg,
        });
    }
    // Prefer closer & higher-altitude commercial flights, cap at 140
    flights.sort_by(|a, b| {
        let da = haversine_km(lat, lon, a.lat, a.lon);
        let db = haversine_km(lat, lon, b.lat, b.lon);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });
    flights.truncate(140);
    Ok(flights)
}

// --- 5. NOAA Space Weather (Kp + GOES X-Ray Flares + 6h Sparkline) ---
fn kp_to_gscale(kp: f64) -> &'static str {
    if kp >= 9.0 {
        "G5 Extreme"
    } else if kp >= 8.0 {
        "G4 Severe"
    } else if kp >= 7.0 {
        "G3 Strong"
    } else if kp >= 6.0 {
        "G2 Moderate"
    } else if kp >= 5.0 {
        "G1 Minor"
    } else if kp >= 4.0 {
        "G0 Active"
    } else {
        "G0 Quiet"
    }
}

fn fetch_solar_weather() -> Result<SolarWeather, String> {
    let agent = http_agent();
    let mut sw = SolarWeather::default();
    let mut ok_any = false;

    // Planetary Kp index (handles both array-of-objects and legacy array-of-arrays)
    if let Ok(resp) = agent
        .get("https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json")
        .call()
    {
        if let Ok(val) = resp.into_json::<serde_json::Value>() {
            if let Some(arr) = val.as_array() {
                if let Some(last) = arr.last() {
                    let kp_opt = last
                        .get("Kp")
                        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
                        .or_else(|| {
                            last.as_array()
                                .and_then(|a| a.get(1))
                                .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
                        });
                    if let Some(kp) = kp_opt {
                        sw.kp_index = kp;
                        sw.g_scale = kp_to_gscale(kp).to_string();
                        ok_any = true;
                    }
                }
            }
        }
    }

    // GOES X-Ray Latest Flare
    if let Ok(resp) = agent
        .get("https://services.swpc.noaa.gov/json/goes/primary/xray-flares-latest.json")
        .call()
    {
        if let Ok(val) = resp.into_json::<serde_json::Value>() {
            if let Some(first) = val.as_array().and_then(|a| a.first()) {
                if let Some(c) = first.get("current_class").and_then(|v| v.as_str()) {
                    sw.current_flare_class = c.to_string();
                    ok_any = true;
                }
                if let Some(m) = first.get("max_class").and_then(|v| v.as_str()) {
                    sw.max_flare_class = m.to_string();
                }
                if let Some(mt) = first.get("max_time").and_then(|v| v.as_str()) {
                    sw.max_flare_time = mt.chars().skip(11).take(5).collect();
                }
            }
        }
    }

    // GOES X-Ray 6-hour Flux for sparkline (filter 0.1-0.8nm long channel)
    if let Ok(resp) = agent
        .get("https://services.swpc.noaa.gov/json/goes/primary/xrays-6-hour.json")
        .call()
    {
        if let Ok(val) = resp.into_json::<serde_json::Value>() {
            if let Some(arr) = val.as_array() {
                let longs: Vec<f64> = arr
                    .iter()
                    .filter(|e| e.get("energy").and_then(|v| v.as_str()) == Some("0.1-0.8nm"))
                    .filter_map(|e| e.get("flux").and_then(|v| v.as_f64()))
                    .filter(|&f| f > 0.0)
                    .collect();
                if let Some(&last_f) = longs.last() {
                    sw.latest_flux_wm2 = last_f;
                    ok_any = true;
                }
                if !longs.is_empty() {
                    let bins = 28usize;
                    let mut hist = Vec::with_capacity(bins);
                    for i in 0..bins {
                        let start = i * longs.len() / bins;
                        let end = ((i + 1) * longs.len() / bins).max(start + 1).min(longs.len());
                        let avg = longs[start..end].iter().sum::<f64>() / (end - start) as f64;
                        // Map log10(flux) from -8 (A1) .. -3.5 (X3) into 0.0 .. 1.0
                        let norm = ((avg.log10() + 8.0) / 4.5).clamp(0.0, 1.0);
                        hist.push(norm);
                    }
                    sw.flux_history = hist;
                }
            }
        }
    }

    if ok_any {
        Ok(sw)
    } else {
        Err("noaa unavailable".into())
    }
}

// --- 6. NOAA OVATION Aurora Grid ---
fn fetch_aurora_grid() -> Result<AuroraGrid, String> {
    let val: serde_json::Value = http_agent()
        .get("https://services.swpc.noaa.gov/json/ovation_aurora_latest.json")
        .call()
        .map_err(|e| format!("aurora: {e}"))?
        .into_json()
        .map_err(|e| format!("aurora json: {e}"))?;

    let coords = val
        .get("coordinates")
        .and_then(|v| v.as_array())
        .ok_or("missing aurora coordinates")?;
    let mut grid = AuroraGrid::default();
    for entry in coords {
        if let Some(arr) = entry.as_array() {
            if arr.len() >= 3 {
                let lon = arr[0].as_i64().unwrap_or(0).rem_euclid(360) as usize;
                let lat = (arr[1].as_i64().unwrap_or(0) + 90).clamp(0, 180) as usize;
                let prob = arr[2].as_u64().unwrap_or(0).min(100) as u8;
                grid.probs[lat * 360 + lon] = prob;
                if prob > grid.max_prob {
                    grid.max_prob = prob;
                }
            }
        }
    }
    grid.loaded = true;
    // Precompute polar Braille curtain points so rendering never runs 1,500 trig calls per frame
    let mut hot = Vec::new();
    for lat_i in (-84..=-52).step_by(3).chain((52..=84).step_by(3)) {
        for lon_i in (0..360).step_by(5) {
            let prob = grid.sample(lat_i as f64, lon_i as f64);
            if prob >= 18 {
                hot.push((lat_lon_to_vec3(lat_i as f64, lon_i as f64), lon_i as f64, prob));
            }
        }
    }
    grid.hot_points = hot;
    Ok(grid)
}

// --- 7. NASA EONET Active Natural Events ---
fn fetch_eonet_events() -> Result<Vec<NaturalEvent>, String> {
    let val: serde_json::Value = http_agent()
        .get("https://eonet.gsfc.nasa.gov/api/v3/events?status=open&limit=35")
        .call()
        .map_err(|e| format!("eonet: {e}"))?
        .into_json()
        .map_err(|e| format!("eonet json: {e}"))?;

    let arr = val
        .get("events")
        .and_then(|v| v.as_array())
        .ok_or("missing eonet events")?;
    let mut out = Vec::new();
    for ev in arr {
        let id = ev.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let title = ev
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Natural Event")
            .to_string();
        let category = ev
            .get("categories")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("title"))
            .and_then(|t| t.as_str())
            .unwrap_or("Event")
            .to_string();
        let geom = match ev
            .get("geometry")
            .and_then(|v| v.as_array())
            .and_then(|a| a.last())
        {
            Some(g) => g,
            None => continue,
        };
        let coords = match geom.get("coordinates").and_then(|c| c.as_array()) {
            Some(c) if c.len() >= 2 => c,
            _ => continue,
        };
        let (lon, lat) = match (coords[0].as_f64(), coords[1].as_f64()) {
            (Some(lo), Some(la)) => (lo, la),
            _ => continue,
        };
        let date_str = geom
            .get("date")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(10)
            .collect();
        out.push(NaturalEvent {
            id,
            title,
            category,
            lat,
            lon,
            date_str,
        });
    }
    Ok(out)
}

// --- 8. Blitzortung Real-Time Lightning WebSocket ---
fn decode_blitzortung_lzw(input: &str) -> String {
    let mut chars = input.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return String::new(),
    };
    let mut dict: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
    let mut curr_char = first;
    let mut old_phrase = first.to_string();
    let mut out = String::with_capacity(input.len() * 2);
    out.push(first);
    let mut code: u32 = 256;

    for ch in chars {
        let code_val = ch as u32;
        let phrase = if code_val < 256 {
            ch.to_string()
        } else if let Some(entry) = dict.get(&code_val) {
            entry.clone()
        } else {
            let mut s = old_phrase.clone();
            s.push(curr_char);
            s
        };
        out.push_str(&phrase);
        curr_char = phrase.chars().next().unwrap_or(first);
        let mut next_entry = old_phrase;
        next_entry.push(curr_char);
        dict.insert(code, next_entry);
        code += 1;
        old_phrase = phrase;
    }
    out
}

fn run_lightning_ws(state: Arc<Mutex<TelemetryState>>, shutdown: Arc<AtomicBool>) {
    let hosts = [
        "wss://ws1.blitzortung.org/",
        "wss://ws2.blitzortung.org/",
        "wss://ws7.blitzortung.org/",
        "wss://ws8.blitzortung.org/",
    ];
    let mut host_idx = 0usize;

    while !shutdown.load(Ordering::Relaxed) {
        let url = hosts[host_idx % hosts.len()];
        host_idx += 1;

        let mut req = match url.into_client_request() {
            Ok(r) => r,
            Err(_) => {
                thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        if let Ok(origin) = "https://map.blitzortung.org".parse() {
            req.headers_mut().insert("Origin", origin);
        }

        let conn = tungstenite::connect(req);
        let (mut ws, _) = match conn {
            Ok(c) => c,
            Err(e) => {
                if let Ok(mut s) = state.lock() {
                    s.status_lightning = FeedStatus::Error(format!("ws: {}", short_err(&e.to_string())));
                }
                thread::sleep(Duration::from_secs(4));
                continue;
            }
        };

        // Set a read timeout on the underlying TCP stream so shutdown is snappy
        match ws.get_mut() {
            tungstenite::stream::MaybeTlsStream::Plain(tcp) => {
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(3)));
            }
            tungstenite::stream::MaybeTlsStream::Rustls(tls) => {
                let _ = tls.get_mut().set_read_timeout(Some(Duration::from_secs(3)));
            }
            _ => {}
        }

        if ws.send(Message::Text(r#"{"a":111}"#.to_string())).is_err() {
            thread::sleep(Duration::from_secs(3));
            continue;
        }

        if let Ok(mut s) = state.lock() {
            s.status_lightning = FeedStatus::Live(Instant::now());
        }

        while !shutdown.load(Ordering::Relaxed) {
            match ws.read() {
                Ok(Message::Text(txt)) => {
                    let parsed = serde_json::from_str::<serde_json::Value>(&txt)
                        .or_else(|_| serde_json::from_str::<serde_json::Value>(&decode_blitzortung_lzw(&txt)));
                    if let Ok(val) = parsed {
                        if let (Some(lat), Some(lon)) = (
                            val.get("lat").and_then(|v| v.as_f64()),
                            val.get("lon").and_then(|v| v.as_f64()),
                        ) {
                            let pol = val.get("pol").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                            if let Ok(mut s) = state.lock() {
                                if s.lightning.len() >= 600 {
                                    s.lightning.pop_front();
                                }
                                s.lightning.push_back(LightningStrike {
                                    lat,
                                    lon,
                                    received_at: Instant::now(),
                                    polarity: pol,
                                });
                                s.lightning_total_seen += 1;
                                s.status_lightning = FeedStatus::Live(Instant::now());
                            }
                        }
                    }
                }
                Ok(Message::Ping(p)) => {
                    let _ = ws.send(Message::Pong(p));
                }
                Ok(Message::Close(_)) => break,
                Err(tungstenite::Error::Io(ref io_e))
                    if io_e.kind() == std::io::ErrorKind::WouldBlock
                        || io_e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
                _ => {}
            }
        }
        let _ = ws.close(None);
        if !shutdown.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_secs(2));
        }
    }
}

fn short_err(s: &str) -> String {
    s.chars().take(24).collect()
}

/// Helper for unit checks / distance calculations.
#[allow(dead_code)]
pub fn vec3_for_home(home: &HomeLocation) -> crate::math::Vec3 {
    lat_lon_to_vec3(home.lat, home.lon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blitzortung_lzw_decoder_roundtrips_plain() {
        let sample = r#"{"lat":29.11,"lon":-78.01}"#;
        assert_eq!(decode_blitzortung_lzw(sample), sample);
    }

    #[test]
    fn kp_gscale_mapping() {
        assert_eq!(kp_to_gscale(2.0), "G0 Quiet");
        assert_eq!(kp_to_gscale(5.3), "G1 Minor");
        assert_eq!(kp_to_gscale(8.3), "G4 Severe");
    }
}
