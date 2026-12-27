use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// Supported Sigma GPS device models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceModel {
    Rox11,
    Rox7,
    Rox10,
    Rox111Evo,
    Rox4,
    Rox2,
    Rox12,
    IdFree,
    IdTri,
    MassStorageGeneric,
}

impl DeviceModel {
    pub fn display_name(self) -> &'static str {
        match self {
            DeviceModel::Rox11 => "SIGMA ROX GPS 11.0",
            DeviceModel::Rox7 => "SIGMA ROX GPS 7.0",
            DeviceModel::Rox10 => "SIGMA ROX 10.0 GPS",
            DeviceModel::Rox111Evo => "SIGMA ROX 11.1 EVO",
            DeviceModel::Rox4 => "SIGMA ROX 4.0",
            DeviceModel::Rox2 => "SIGMA ROX 2.0",
            DeviceModel::Rox12 => "SIGMA ROX 12.0 SPORT",
            DeviceModel::IdFree => "SIGMA iD.FREE",
            DeviceModel::IdTri => "SIGMA iD.TRI",
            DeviceModel::MassStorageGeneric => "SIGMA FIT Mass Storage Device",
        }
    }

    pub fn from_vid_pid(vid: u16, pid: u16) -> Option<Self> {
        match (vid, pid) {
            (0x1D9D, 0x1051) => Some(DeviceModel::Rox11),
            (0x1D9D, 0x1050) => Some(DeviceModel::Rox7),
            (0x0483, 0x5740) => Some(DeviceModel::Rox10),
            _ => None,
        }
    }

    pub fn from_cli_name(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().replace(['-', '_', ' ', '.'], "").as_str() {
            "rox11" | "rox110" | "roxgps11" | "roxgps110" => Some(DeviceModel::Rox11),
            "rox7" | "rox70" | "roxgps7" | "roxgps70" => Some(DeviceModel::Rox7),
            "rox10" | "rox100" | "roxgps10" | "rox100gps" => Some(DeviceModel::Rox10),
            "rox111" | "rox111evo" => Some(DeviceModel::Rox111Evo),
            "rox4" | "rox40" => Some(DeviceModel::Rox4),
            "rox2" | "rox20" => Some(DeviceModel::Rox2),
            "rox12" | "rox120" | "rox120sport" => Some(DeviceModel::Rox12),
            "idfree" => Some(DeviceModel::IdFree),
            "idtri" => Some(DeviceModel::IdTri),
            _ => None,
        }
    }

    pub fn max_track_points(self) -> usize {
        match self {
            DeviceModel::Rox11 | DeviceModel::Rox7 | DeviceModel::Rox10 => 2000,
            _ => 50_000,
        }
    }
}

impl fmt::Display for DeviceModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub model: DeviceModel,
    pub serial_number: String,
    pub firmware_version: String,
    pub connection: String,
}

/// Summary metadata for a route/track stored on a device.
#[derive(Debug, Clone)]
pub struct RouteSummary {
    /// Device-assigned identifier (numeric downloadId on ROX 7/10/11, filename on mass storage).
    pub id: String,
    pub name: String,
    pub description: String,
    pub distance_m: f64,
    pub ascent_m: u16,
    pub descent_m: u16,
    pub rating: u8,
    pub point_count: usize,
    #[allow(dead_code)]
    pub start_lat: f64,
    #[allow(dead_code)]
    pub start_lon: f64,
    pub guid: String,
    pub modified_ms: u64,
}

/// Summary of a recorded activity (ride log) stored on a device.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivitySummary {
    /// 1-based position in the device's log memory (oldest first).
    pub number: usize,
    pub sport_id: u8,
    /// Start time exactly as recorded by the device clock (the device stores no time zone).
    pub start: DeviceDateTime,
    /// Riding time, excluding pauses.
    pub duration_s: u32,
    pub distance_m: f64,
    pub avg_speed_kmh: f64,
    pub max_speed_kmh: f64,
    pub ascent_m: u32,
    pub descent_m: u32,
    /// Number of stored records (track points plus pause markers).
    pub record_count: u32,
    /// Where the records start in the device's log memory.
    pub start_index: u16,
    /// Unique ID the device gives each activity.
    pub guid: [u8; 16],
    pub calories: u32,
    /// Time from start to end, including pauses.
    pub elapsed_s: u32,
    pub avg_altitude_m: i16,
    pub max_altitude_m: i16,
    pub avg_temperature_c: f64,
    pub min_temperature_c: f64,
    pub max_temperature_c: f64,
    pub uphill: SlopeStats,
    pub downhill: SlopeStats,
    /// Laps ended with the lap button. The last lap ends with the recording, so there is always one.
    pub manual_laps: LapRange,
    pub auto_laps: LapRange,
}

/// The uphill or downhill part of an activity. Gradients and climb rates are negative downhill.
#[derive(Debug, Clone, PartialEq)]
pub struct SlopeStats {
    pub duration_s: u32,
    pub distance_m: f64,
    pub avg_speed_kmh: f64,
    pub avg_gradient_pct: i16,
    pub max_gradient_pct: i16,
    /// Vertical meters per minute.
    pub avg_climb_rate: i16,
    pub max_climb_rate: i16,
}

/// Where an activity's laps are in the device's lap memory.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LapRange {
    pub start_index: u32,
    pub count: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lap {
    /// Riding time, excluding pauses.
    pub duration_ms: i64,
    pub distance_m: f64,
    pub avg_speed_kmh: f64,
    pub max_speed_kmh: f64,
    pub ascent_m: u32,
    pub descent_m: u32,
    pub calories: u32,
}

/// Lifetime totals kept by the device, including activities that were deleted since.
#[derive(Debug, Clone, PartialEq)]
pub struct Totals {
    pub activity_count: u32,
    pub duration_s: u32,
    pub distance_m: u32,
    pub ascent_m: u32,
    pub descent_m: u32,
    pub calories: u32,
}

/// A recorded track point.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityPoint {
    /// Milliseconds since 1970 on the device clock (not UTC; the device stores no time zone).
    pub clock_ms: i64,
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: f64,
    pub temperature_c: f64,
    pub speed_kmh: f64,
    /// Riding time since the start, excluding pauses.
    pub timer_ms: i64,
    /// Distance since the start.
    pub distance_m: f64,
    /// Only recorded by ROX 11.0, and only with the matching sensor.
    pub heart_rate: Option<u8>,
    pub cadence: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl fmt::Display for DeviceDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute
        )
    }
}

/// Sport names by SIGMA sport ID, as defined in Data Center's `SportLoader.initSports`.
pub fn sport_name(id: u8) -> String {
    let name = match id {
        1 => "Racing bicycle",
        2 => "Mountain bike",
        3 => "Cycling",
        4 => "Running",
        5 => "Walking",
        6 => "Hiking",
        7 => "Treadmill",
        8 => "Fitness",
        9 => "Swimming",
        10 => "Indoor cycling",
        11 => "Golf",
        12 => "Inline skating",
        13 => "Skiing",
        14 => "Snowboarding",
        15 => "Other",
        16 => "Activity tracker",
        17 => "Triathlon",
        18 => "E-bike",
        19 => "BMX",
        20 => "Cyclocross",
        21 => "Enduro",
        22 => "Gravel",
        23 => "E-road",
        24 => "E-mountain bike",
        25 => "Cargo bike",
        _ => return format!("Sport {}", id),
    };
    name.to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutePoint {
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: f64,
    /// 1-based index into `Route::waypoints` if a waypoint is attached to this point, else 0.
    pub waypoint_index: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Waypoint {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
    pub category_id: u8,
    /// 1-based waypoint ID on the device.
    pub index: u16,
}

#[derive(Debug, Clone)]
pub struct Route {
    pub id: String,
    pub name: String,
    pub description: String,
    pub distance_m: f64,
    pub ascent_m: u16,
    pub descent_m: u16,
    pub rating: u8,
    pub guid: String,
    pub modified_ms: u64,
    pub points: Vec<RoutePoint>,
    pub waypoints: Vec<Waypoint>,
}

impl Route {
    /// Compute distance, ascent, descent, GUID, modification timestamp, and snap waypoints
    /// onto nearest track points if not already linked.
    pub fn finalize_for_upload(&mut self, max_points: usize) {
        if self.points.len() > max_points && max_points >= 2 {
            self.points = simplify_track(&self.points, max_points);
        }

        // Compute total distance (m), ascent (m), descent (m) if missing.
        if self.points.len() >= 2 {
            let mut dist = 0.0;
            let mut up = 0.0;
            let mut down = 0.0;
            for w in self.points.windows(2) {
                dist += haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon);
                let d_alt = w[1].altitude_m - w[0].altitude_m;
                if d_alt > 0.0 {
                    up += d_alt;
                } else {
                    down += -d_alt;
                }
            }
            if self.distance_m <= 0.0 {
                self.distance_m = dist;
            }
            if self.ascent_m == 0 {
                self.ascent_m = up.round().clamp(0.0, u16::MAX as f64) as u16;
            }
            if self.descent_m == 0 {
                self.descent_m = down.round().clamp(0.0, u16::MAX as f64) as u16;
            }
        }

        // Link waypoints to nearest track point if not already linked.
        for (idx, wp) in self.waypoints.iter_mut().enumerate() {
            let wp_id = (idx + 1) as u16;
            wp.index = wp_id;
            let already_linked = self.points.iter().any(|p| p.waypoint_index == wp_id);
            if !already_linked && !self.points.is_empty() {
                let mut best_i = 0;
                let mut best_d = f64::INFINITY;
                for (i, pt) in self.points.iter().enumerate() {
                    let d = haversine_m(wp.lat, wp.lon, pt.lat, pt.lon);
                    if d < best_d {
                        best_d = d;
                        best_i = i;
                    }
                }
                self.points[best_i].waypoint_index = wp_id;
            }
        }

        if self.modified_ms == 0 {
            self.modified_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
        }

        if self.guid.is_empty() {
            self.guid = generate_guid(&self.name, self.modified_ms, self.points.len());
        }
    }
}

/// Great-circle distance in meters using the Haversine formula.
pub fn haversine_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const R: f64 = 6_371_000.0;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    2.0 * R * a.sqrt().asin()
}

/// Generate a valid uppercase UUID string (8-4-4-4-12) using FNV-1a + timestamp entropy.
pub fn generate_guid(name: &str, timestamp_ms: u64, count: usize) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325 ^ timestamp_ms;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4 ^ (count as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for b in name.bytes() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x100_0000_01b3);
        h2 = h2.wrapping_mul(0x100_0000_01b3) ^ (b as u64).rotate_left(5);
    }
    let mut bytes = [0u8; 16];
    bytes[0..8].copy_from_slice(&h1.to_be_bytes());
    bytes[8..16].copy_from_slice(&h2.to_be_bytes());
    // Set UUID v4 version & RFC 4122 variant bits.
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    format_guid(&bytes)
}

pub fn format_guid(b: &[u8; 16]) -> String {
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3],
        b[4], b[5],
        b[6], b[7],
        b[8], b[9],
        b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn parse_guid(s: &str) -> [u8; 16] {
    let hex: Vec<u8> = s.bytes().filter(|b| b.is_ascii_hexdigit()).collect();
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        let hi = hex.get(i * 2).copied().map(hex_val).unwrap_or(0);
        let lo = hex.get(i * 2 + 1).copied().map(hex_val).unwrap_or(0);
        *byte = (hi << 4) | lo;
    }
    out
}

fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Reduce a track to at most `max_points` using binary-searched Douglas-Peucker simplification
/// while always preserving endpoints and waypoint-referenced points.
pub fn simplify_track(points: &[RoutePoint], max_points: usize) -> Vec<RoutePoint> {
    if points.len() <= max_points || max_points < 2 {
        return points.to_vec();
    }

    let mut lo = 0.0_f64;
    let mut hi = 10_000.0_f64; // meters
    let mut best = points.to_vec();

    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        let candidate = douglas_peucker(points, mid);
        if candidate.len() <= max_points {
            best = candidate;
            hi = mid;
        } else {
            lo = mid;
        }
    }

    // Fallback uniform decimation if even 10 km tolerance left too many points (e.g. > max_points waypoints).
    if best.len() > max_points {
        let step = (best.len() - 1) as f64 / (max_points - 1) as f64;
        let mut out = Vec::with_capacity(max_points);
        for i in 0..max_points {
            let idx = (i as f64 * step).round() as usize;
            out.push(best[idx.min(best.len() - 1)].clone());
        }
        return out;
    }

    best
}

fn douglas_peucker(points: &[RoutePoint], epsilon_m: f64) -> Vec<RoutePoint> {
    let n = points.len();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    for (i, p) in points.iter().enumerate() {
        if p.waypoint_index != 0 {
            keep[i] = true;
        }
    }

    let mut stack = vec![(0usize, n - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let mut max_dist = -1.0_f64;
        let mut max_idx = start;
        for i in (start + 1)..end {
            let d = perpendicular_distance_m(&points[i], &points[start], &points[end]);
            if d > max_dist {
                max_dist = d;
                max_idx = i;
            }
        }
        if max_dist > epsilon_m {
            keep[max_idx] = true;
            stack.push((start, max_idx));
            stack.push((max_idx, end));
        }
    }

    points
        .iter()
        .enumerate()
        .filter_map(|(i, p)| if keep[i] { Some(p.clone()) } else { None })
        .collect()
}

fn perpendicular_distance_m(p: &RoutePoint, a: &RoutePoint, b: &RoutePoint) -> f64 {
    // Local equirectangular projection in meters around point `a`.
    let cos_lat = a.lat.to_radians().cos();
    let m_per_deg_lat = 111_320.0;
    let m_per_deg_lon = 111_320.0 * cos_lat;

    let px = (p.lon - a.lon) * m_per_deg_lon;
    let py = (p.lat - a.lat) * m_per_deg_lat;
    let bx = (b.lon - a.lon) * m_per_deg_lon;
    let by = (b.lat - a.lat) * m_per_deg_lat;

    let len_sq = bx * bx + by * by;
    if len_sq < 1e-9 {
        return (px * px + py * py).sqrt();
    }
    let t = ((px * bx + py * by) / len_sq).clamp(0.0, 1.0);
    let proj_x = t * bx;
    let proj_y = t * by;
    ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_roundtrip() {
        let g = generate_guid("Alpine Loop", 1_700_000_000_000, 420);
        assert_eq!(g.len(), 36);
        let raw = parse_guid(&g);
        assert_eq!(format_guid(&raw), g);
    }

    #[test]
    fn simplify_reduces_large_track() {
        let pts: Vec<RoutePoint> = (0..5000)
            .map(|i| RoutePoint {
                lat: 48.0 + (i as f64) * 0.0001,
                lon: 11.0 + ((i as f64) * 0.01).sin() * 0.002,
                altitude_m: 500.0 + (i % 50) as f64,
                waypoint_index: if i == 1234 { 1 } else { 0 },
            })
            .collect();
        let reduced = simplify_track(&pts, 2000);
        assert!(reduced.len() <= 2000);
        assert!(reduced.len() >= 100);
        assert_eq!(reduced.first().unwrap().lat, pts.first().unwrap().lat);
        assert_eq!(reduced.last().unwrap().lat, pts.last().unwrap().lat);
        assert!(reduced.iter().any(|p| p.waypoint_index == 1));
    }
}
