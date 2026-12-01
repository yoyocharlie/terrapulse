use chrono::{DateTime, Datelike, Timelike, Utc};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[derive(Debug, Clone, Copy, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    #[inline]
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub fn dot(self, o: Self) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    #[inline]
    pub fn len(self) -> f64 {
        self.dot(self).sqrt()
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let l = self.len();
        if l > 1e-12 {
            Self::new(self.x / l, self.y / l, self.z / l)
        } else {
            Self::new(0.0, 0.0, 1.0)
        }
    }

    #[inline]
    pub fn scale(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline]
    pub fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

/// Convert geographic (lat, lon) in degrees to right-handed 3D unit vector:
/// +Y = North Pole, +Z = Prime Meridian (0°N, 0°E), +X = 90°E on equator.
#[inline]
pub fn lat_lon_to_vec3(lat_deg: f64, lon_deg: f64) -> Vec3 {
    let lat = lat_deg.to_radians();
    let lon = lon_deg.to_radians();
    let clat = lat.cos();
    Vec3::new(clat * lon.sin(), lat.sin(), clat * lon.cos())
}

/// Convert 3D unit vector back to geographic (lat_deg, lon_deg).
#[inline]
pub fn vec3_to_lat_lon(v: Vec3) -> (f64, f64) {
    let lat = v.y.clamp(-1.0, 1.0).asin().to_degrees();
    let lon = v.x.atan2(v.z).to_degrees();
    (lat, lon)
}

/// Great-circle distance in kilometers between two coordinates.
pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const EARTH_R_KM: f64 = 6371.0;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat * 0.5).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon * 0.5).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).max(0.0).sqrt());
    EARTH_R_KM * c
}

/// Normalize longitude to [-180, 180].
#[inline]
pub fn wrap_lon(lon: f64) -> f64 {
    let mut l = (lon + 180.0) % 360.0;
    if l < 0.0 {
        l += 360.0;
    }
    l - 180.0
}

/// Shortest signed angular difference (to - from) in degrees, in [-180, 180].
#[inline]
pub fn shortest_lon_delta(from: f64, to: f64) -> f64 {
    wrap_lon(to - from)
}

/// Precomputed camera rotation basis for fast world <-> view transforms.
/// View coordinates: +X right, +Y up, +Z toward viewer.
#[derive(Debug, Clone, Copy)]
pub struct CameraBasis {
    pub sin_lon: f64,
    pub cos_lon: f64,
    pub sin_lat: f64,
    pub cos_lat: f64,
}

impl CameraBasis {
    pub fn from_lat_lon(lat_deg: f64, lon_deg: f64) -> Self {
        let lat = lat_deg.to_radians();
        let lon = lon_deg.to_radians();
        Self {
            sin_lon: lon.sin(),
            cos_lon: lon.cos(),
            sin_lat: lat.sin(),
            cos_lat: lat.cos(),
        }
    }

    /// World unit vector -> View space (+X right, +Y up, +Z toward camera).
    #[inline]
    pub fn world_to_view(&self, p: Vec3) -> Vec3 {
        // Rotate around Y by -lon so camera longitude faces +Z
        let x1 = p.x * self.cos_lon - p.z * self.sin_lon;
        let z1 = p.x * self.sin_lon + p.z * self.cos_lon;
        let y1 = p.y;
        // Rotate around X by +lat so camera latitude faces +Z
        let y2 = y1 * self.cos_lat - z1 * self.sin_lat;
        let z2 = y1 * self.sin_lat + z1 * self.cos_lat;
        Vec3::new(x1, y2, z2)
    }

    /// View space -> World unit vector (exact inverse of world_to_view).
    #[inline]
    pub fn view_to_world(&self, v: Vec3) -> Vec3 {
        // Undo X rotation (-lat)
        let y1 = v.y * self.cos_lat + v.z * self.sin_lat;
        let z1 = -v.y * self.sin_lat + v.z * self.cos_lat;
        let x1 = v.x;
        // Undo Y rotation (+lon)
        let x = x1 * self.cos_lon + z1 * self.sin_lon;
        let z = -x1 * self.sin_lon + z1 * self.cos_lon;
        Vec3::new(x, y1, z)
    }
}

/// Interactive orbital camera with smooth inertia and target fly-to animation.
#[derive(Debug, Clone)]
pub struct Camera {
    pub lat: f64,
    pub lon: f64,
    pub zoom: f64,
    pub vel_lat: f64,
    pub vel_lon: f64,
    pub auto_spin: bool,
    pub fly_target: Option<(f64, f64, Option<f64>)>,
}

impl Camera {
    pub fn new(lat: f64, lon: f64) -> Self {
        Self {
            lat: lat.clamp(-85.0, 85.0),
            lon: wrap_lon(lon),
            zoom: 1.0,
            vel_lat: 0.0,
            vel_lon: 0.0,
            auto_spin: true,
            fly_target: None,
        }
    }

    pub fn basis(&self) -> CameraBasis {
        CameraBasis::from_lat_lon(self.lat, self.lon)
    }

    pub fn fly_to(&mut self, lat: f64, lon: f64, zoom: Option<f64>) {
        self.fly_target = Some((lat.clamp(-85.0, 85.0), wrap_lon(lon), zoom));
        self.vel_lat = 0.0;
        self.vel_lon = 0.0;
    }

    pub fn nudge(&mut self, dlat: f64, dlon: f64) {
        self.fly_target = None;
        self.vel_lat += dlat;
        self.vel_lon += dlon;
    }

    pub fn drag(&mut self, dlat: f64, dlon: f64) {
        self.fly_target = None;
        self.auto_spin = false;
        self.lat = (self.lat + dlat).clamp(-85.0, 85.0);
        self.lon = wrap_lon(self.lon + dlon);
        self.vel_lat = dlat * 0.35;
        self.vel_lon = dlon * 0.35;
    }

    pub fn zoom_by(&mut self, factor: f64) {
        self.zoom = (self.zoom * factor).clamp(0.65, 5.0);
    }

    pub fn tick(&mut self, dt: f64) {
        let dt = dt.clamp(0.001, 0.1);
        if let Some((tlat, tlon, tzoom)) = self.fly_target {
            let alpha = 1.0 - (-7.5 * dt).exp();
            let dlat = tlat - self.lat;
            let dlon = shortest_lon_delta(self.lon, tlon);
            self.lat = (self.lat + dlat * alpha).clamp(-85.0, 85.0);
            self.lon = wrap_lon(self.lon + dlon * alpha);
            let mut z_done = true;
            if let Some(tz) = tzoom {
                let dz = tz - self.zoom;
                self.zoom += dz * alpha;
                if dz.abs() > 0.02 {
                    z_done = false;
                }
            }
            if dlat.abs() < 0.08 && dlon.abs() < 0.08 && z_done {
                self.lat = tlat;
                self.lon = tlon;
                if let Some(tz) = tzoom {
                    self.zoom = tz;
                }
                self.fly_target = None;
            }
        } else {
            if self.auto_spin && self.vel_lon.abs() < 0.05 && self.vel_lat.abs() < 0.05 {
                // Gentle planetary rotation (~4.2 deg/sec, scaled down when zoomed in)
                self.lon = wrap_lon(self.lon + (4.2 / self.zoom.sqrt()) * dt);
            }
            self.lat = (self.lat + self.vel_lat * dt * 12.0).clamp(-85.0, 85.0);
            self.lon = wrap_lon(self.lon + self.vel_lon * dt * 12.0);
            let damp = (-6.5 * dt).exp();
            self.vel_lat *= damp;
            self.vel_lon *= damp;
            if self.vel_lat.abs() < 1e-4 {
                self.vel_lat = 0.0;
            }
            if self.vel_lon.abs() < 1e-4 {
                self.vel_lon = 0.0;
            }
        }
    }
}

/// Julian Date from UTC DateTime.
pub fn julian_date(dt: DateTime<Utc>) -> f64 {
    let ts_sec = dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9;
    ts_sec / 86400.0 + 2440587.5
}

/// Greenwich Mean Sidereal Time in radians [0, 2*PI).
pub fn gmst_rad(dt: DateTime<Utc>) -> f64 {
    let jd = julian_date(dt);
    let t = (jd - 2451545.0) / 36525.0;
    let gmst_deg = 280.46061837
        + 360.98564736629 * (jd - 2451545.0)
        + 0.000387933 * t * t
        - (t * t * t) / 38710000.0;
    gmst_deg.rem_euclid(360.0).to_radians()
}

/// Accurate real-time Subsolar Point (lat_deg, lon_deg) and unit vector for UTC time.
pub fn subsolar_point(dt: DateTime<Utc>) -> (f64, f64, Vec3) {
    let day_of_year = dt.ordinal() as f64;
    let frac_hour = dt.hour() as f64
        + dt.minute() as f64 / 60.0
        + dt.second() as f64 / 3600.0;
    // Fractional year gamma (radians)
    let gamma = TAU / 365.0 * (day_of_year - 1.0 + (frac_hour - 12.0) / 24.0);

    // Solar declination (radians)
    let decl = 0.006918
        - 0.399912 * gamma.cos()
        + 0.070257 * gamma.sin()
        - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();

    // Equation of time (minutes)
    let eqtime = 229.18
        * (0.000075
            + 0.001868 * gamma.cos()
            - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());

    let lat_deg = decl.to_degrees();
    // Subsolar longitude: solar noon is at 0° when UTC = 12:00 - eqtime/60
    let lon_deg = wrap_lon((12.0 - frac_hour) * 15.0 - eqtime * 0.25);
    let sun_vec = lat_lon_to_vec3(lat_deg, lon_deg);
    (lat_deg, lon_deg, sun_vec)
}

/// Orbital Mean-Elements Message (OMM) fields from CelesTrak GP JSON.
#[derive(Debug, Clone)]
pub struct OrbitalElements {
    pub epoch: DateTime<Utc>,
    pub mean_motion_rev_day: f64,
    pub eccentricity: f64,
    pub inclination_deg: f64,
    pub raan_deg: f64,
    pub arg_pericenter_deg: f64,
    pub mean_anomaly_deg: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct SatPosition {
    pub lat: f64,
    pub lon: f64,
    pub alt_km: f64,
    pub vel_kms: f64,
    pub sunlit: bool,
}

/// Propagate satellite position using Keplerian motion + J2 secular perturbations.
/// Accurate to ~0.1–0.3° for LEO stations/satellites over several days from epoch.
pub fn propagate_orbit(el: &OrbitalElements, at: DateTime<Utc>, sun_vec: Vec3) -> SatPosition {
    const MU: f64 = 398600.4418; // Earth gravitational parameter km^3/s^2
    const RE: f64 = 6378.137; // Earth equatorial radius km
    const J2: f64 = 1.08262668e-3;

    let dt_sec = (at - el.epoch).num_milliseconds() as f64 * 1e-3;
    let n_rad_s = el.mean_motion_rev_day * TAU / 86400.0;
    let a = (MU / (n_rad_s * n_rad_s)).cbrt(); // Semi-major axis km
    let e = el.eccentricity.clamp(0.0, 0.95);
    let inc = el.inclination_deg.to_radians();

    // J2 secular nodal regression and apsidal precession
    let p = a * (1.0 - e * e);
    let factor = 1.5 * J2 * (RE / p).powi(2) * n_rad_s;
    let raan_dot = -factor * inc.cos();
    let argp_dot = factor * (2.0 - 2.5 * inc.sin().powi(2));

    let raan = el.raan_deg.to_radians() + raan_dot * dt_sec;
    let argp = el.arg_pericenter_deg.to_radians() + argp_dot * dt_sec;
    let m = (el.mean_anomaly_deg.to_radians() + n_rad_s * dt_sec).rem_euclid(TAU);

    // Solve Kepler's equation M = E - e sin(E) via Newton-Raphson
    let mut eccentric = m;
    for _ in 0..6 {
        let f = eccentric - e * eccentric.sin() - m;
        let fp = 1.0 - e * eccentric.cos();
        eccentric -= f / fp;
    }

    let cos_e = eccentric.cos();
    let sin_e = eccentric.sin();
    let sqrt_1_e2 = (1.0 - e * e).max(1e-9).sqrt();
    let r = a * (1.0 - e * cos_e);

    // Perifocal coordinates
    let x_orb = a * (cos_e - e);
    let y_orb = a * sqrt_1_e2 * sin_e;

    // Perifocal -> ECI (x: vernal equinox, z: North pole)
    let cos_o = raan.cos();
    let sin_o = raan.sin();
    let cos_w = argp.cos();
    let sin_w = argp.sin();
    let cos_i = inc.cos();
    let sin_i = inc.sin();

    let x_eci = (cos_o * cos_w - sin_o * sin_w * cos_i) * x_orb
        + (-cos_o * sin_w - sin_o * cos_w * cos_i) * y_orb;
    let y_eci = (sin_o * cos_w + cos_o * sin_w * cos_i) * x_orb
        + (-sin_o * sin_w + cos_o * cos_w * cos_i) * y_orb;
    let z_eci = (sin_w * sin_i) * x_orb + (cos_w * sin_i) * y_orb;

    // ECI -> ECEF via GMST
    let theta = gmst_rad(at);
    let cos_t = theta.cos();
    let sin_t = theta.sin();
    let x_ecef = cos_t * x_eci + sin_t * y_eci;
    let y_ecef = -sin_t * x_eci + cos_t * y_eci;
    let z_ecef = z_eci;

    let lat = (z_ecef / r).clamp(-1.0, 1.0).asin().to_degrees();
    let lon = y_ecef.atan2(x_ecef).to_degrees();
    let alt_km = (r - 6371.0).max(120.0);
    // Vis-viva orbital velocity
    let vel_kms = (MU * (2.0 / r - 1.0 / a)).max(0.0).sqrt();

    // Cylindrical Earth shadow test for sunlit/eclipse indicator
    let pos_unit = lat_lon_to_vec3(lat, lon);
    let dot_sun = pos_unit.dot(sun_vec);
    let sunlit = if dot_sun >= 0.0 {
        true
    } else {
        // Perpendicular distance from Earth-Sun shadow axis in km
        let perp_sq = (1.0 - dot_sun * dot_sun).max(0.0);
        (r * perp_sq.sqrt()) > 6371.0
    };

    SatPosition {
        lat,
        lon,
        alt_km,
        vel_kms,
        sunlit,
    }
}

/// Compute orbital period in minutes from mean motion.
pub fn orbital_period_min(mean_motion_rev_day: f64) -> f64 {
    if mean_motion_rev_day > 0.01 {
        1440.0 / mean_motion_rev_day
    } else {
        92.0
    }
}

/// Convert heading + speed to a short tangent displacement in degrees for flight needles.
pub fn heading_offset_deg(lat_deg: f64, heading_deg: f64, dist_deg: f64) -> (f64, f64) {
    let rad = heading_deg.to_radians();
    let dlat = dist_deg * rad.cos();
    let cos_lat = lat_deg.to_radians().cos().abs().max(0.2);
    let dlon = dist_deg * rad.sin() / cos_lat;
    (dlat, dlon)
}

#[allow(dead_code)]
pub fn clamp_lat(lat: f64) -> f64 {
    lat.clamp(-FRAC_PI_2.to_degrees(), FRAC_PI_2.to_degrees())
}

#[allow(dead_code)]
pub fn deg_to_rad(d: f64) -> f64 {
    d * PI / 180.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_lat_lon_vec3() {
        for &(lat, lon) in &[(0.0, 0.0), (37.77, -122.42), (-33.86, 151.21), (51.5, -0.12)] {
            let v = lat_lon_to_vec3(lat, lon);
            let (rlat, rlon) = vec3_to_lat_lon(v);
            assert!((lat - rlat).abs() < 1e-6);
            assert!((lon - rlon).abs() < 1e-6);
        }
    }

    #[test]
    fn camera_basis_is_orthogonal() {
        let b = CameraBasis::from_lat_lon(28.5, -95.2);
        let p = lat_lon_to_vec3(48.85, 2.35);
        let v = b.world_to_view(p);
        let back = b.view_to_world(v);
        assert!((p.x - back.x).abs() < 1e-9);
        assert!((p.y - back.y).abs() < 1e-9);
        assert!((p.z - back.z).abs() < 1e-9);
    }

    #[test]
    fn subsolar_point_december_is_southern() {
        let dt = DateTime::parse_from_rfc3339("2026-12-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let (lat, lon, _) = subsolar_point(dt);
        assert!(lat < -20.0 && lat > -24.0, "unexpected lat {lat}");
        assert!(lon.abs() < 5.0, "unexpected lon {lon}");
    }
}
