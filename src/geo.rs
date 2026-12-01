use crate::math::{lat_lon_to_vec3, Vec3};

const LANDMASK_BYTES: &[u8] = include_bytes!("../assets/landmask.bin");
const COASTLINES_BYTES: &[u8] = include_bytes!("../assets/coastlines.bin");
const CABLES_BYTES: &[u8] = include_bytes!("../assets/cables.bin");
const CITIES_BYTES: &[u8] = include_bytes!("../assets/cities.bin");

pub struct LandMask {
    pub width: usize,
    pub height: usize,
    bits: &'static [u8],
}

impl LandMask {
    pub fn load() -> Self {
        let w = u16::from_le_bytes([LANDMASK_BYTES[0], LANDMASK_BYTES[1]]) as usize;
        let h = u16::from_le_bytes([LANDMASK_BYTES[2], LANDMASK_BYTES[3]]) as usize;
        Self {
            width: w,
            height: h,
            bits: &LANDMASK_BYTES[4..],
        }
    }

    #[inline]
    pub fn is_land(&self, lat_deg: f64, lon_deg: f64) -> bool {
        let mut col = (((lon_deg + 180.0) / 360.0) * self.width as f64).floor() as isize;
        col = col.rem_euclid(self.width as isize);
        let row = (((90.0 - lat_deg) / 180.0) * self.height as f64)
            .floor()
            .clamp(0.0, (self.height - 1) as f64) as usize;
        let idx = row * self.width + col as usize;
        let byte_idx = idx >> 3;
        if byte_idx < self.bits.len() {
            (self.bits[byte_idx] & (1 << (idx & 7))) != 0
        } else {
            false
        }
    }
}

pub struct SubseaCable {
    #[allow(dead_code)]
    pub name: String,
    pub segments: Vec<Vec<Vec3>>,
}

pub struct CityLight {
    pub pos: Vec3,
    pub intensity: u8,
}

pub struct Star {
    pub x_norm: f64,
    pub y_norm: f64,
    pub phase: f64,
    pub brightness: u8,
}

pub struct EarthAssets {
    pub landmask: LandMask,
    pub coastlines: Vec<Vec<Vec3>>,
    pub cables: Vec<SubseaCable>,
    pub cities: Vec<CityLight>,
    pub stars: Vec<Star>,
}

impl EarthAssets {
    pub fn load() -> Self {
        let landmask = LandMask::load();
        let coastlines = parse_coastlines(COASTLINES_BYTES);
        let cables = parse_cables(CABLES_BYTES);
        let cities = parse_cities(CITIES_BYTES);
        let stars = generate_starfield(190);
        Self {
            landmask,
            coastlines,
            cables,
            cities,
            stars,
        }
    }
}

fn read_u16(b: &[u8], off: &mut usize) -> u16 {
    let v = u16::from_le_bytes([b[*off], b[*off + 1]]);
    *off += 2;
    v
}

fn read_i16(b: &[u8], off: &mut usize) -> i16 {
    let v = i16::from_le_bytes([b[*off], b[*off + 1]]);
    *off += 2;
    v
}

fn read_u32(b: &[u8], off: &mut usize) -> u32 {
    let v = u32::from_le_bytes([b[*off], b[*off + 1], b[*off + 2], b[*off + 3]]);
    *off += 4;
    v
}

fn parse_coastlines(data: &[u8]) -> Vec<Vec<Vec3>> {
    let mut off = 0;
    let count = read_u32(data, &mut off) as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let n = read_u16(data, &mut off) as usize;
        let mut pts = Vec::with_capacity(n);
        for _ in 0..n {
            let lat = read_i16(data, &mut off) as f64 / 100.0;
            let lon = read_i16(data, &mut off) as f64 / 100.0;
            pts.push(lat_lon_to_vec3(lat, lon));
        }
        out.push(pts);
    }
    out
}

fn parse_cables(data: &[u8]) -> Vec<SubseaCable> {
    let mut off = 0;
    let count = read_u32(data, &mut off) as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let name_len = data[off] as usize;
        off += 1;
        let seg_count = read_u16(data, &mut off) as usize;
        let name = String::from_utf8_lossy(&data[off..off + name_len]).into_owned();
        off += name_len;
        let mut segments = Vec::with_capacity(seg_count);
        for _ in 0..seg_count {
            let n = read_u16(data, &mut off) as usize;
            let mut pts = Vec::with_capacity(n);
            for _ in 0..n {
                let lat = read_i16(data, &mut off) as f64 / 100.0;
                let lon = read_i16(data, &mut off) as f64 / 100.0;
                pts.push(lat_lon_to_vec3(lat, lon));
            }
            segments.push(pts);
        }
        out.push(SubseaCable { name, segments });
    }
    out
}

fn parse_cities(data: &[u8]) -> Vec<CityLight> {
    let mut off = 0;
    let count = read_u32(data, &mut off) as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let lat = read_i16(data, &mut off) as f64 / 100.0;
        let lon = read_i16(data, &mut off) as f64 / 100.0;
        let intensity = data[off];
        off += 1;
        out.push(CityLight {
            pos: lat_lon_to_vec3(lat, lon),
            intensity,
        });
    }
    out
}

fn generate_starfield(count: usize) -> Vec<Star> {
    // Deterministic LCG for crisp deep-space background stars
    let mut seed: u64 = 0x5EED_CAFE_1234_ABCD;
    let mut next_u32 = || -> u32 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 32) as u32
    };
    let mut stars = Vec::with_capacity(count);
    for _ in 0..count {
        let x_norm = next_u32() as f64 / u32::MAX as f64;
        let y_norm = next_u32() as f64 / u32::MAX as f64;
        let phase = (next_u32() as f64 / u32::MAX as f64) * std::f64::consts::TAU;
        let brightness = (70 + (next_u32() % 145)) as u8;
        stars.push(Star {
            x_norm,
            y_norm,
            phase,
            brightness,
        });
    }
    stars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_assets_load_cleanly() {
        let assets = EarthAssets::load();
        assert_eq!(assets.landmask.width, 720);
        assert_eq!(assets.landmask.height, 360);
        // Check a few well-known land & ocean points
        assert!(assets.landmask.is_land(40.0, -100.0), "Kansas should be land");
        assert!(assets.landmask.is_land(48.85, 2.35), "Paris should be land");
        assert!(!assets.landmask.is_land(0.0, -140.0), "Central Pacific should be ocean");
        assert!(!assets.landmask.is_land(30.0, -40.0), "Mid Atlantic should be ocean");
        assert!(assets.coastlines.len() > 500);
        assert!(assets.cables.len() > 200);
        assert!(assets.cities.len() >= 1000);
    }
}
