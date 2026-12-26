//! Binary codecs for Sigma ROX GPS route headers (280 B), track points (12 B),
//! and waypoints (72 B on ROX 7.0/11.0).
//!
//! Layout verified directly from `Rox70Decoder`, `Rox110Decoder`, and `Rox100Decoder`
//! inside SIGMA Data Center 5.9.2.

use crate::model::{format_guid, parse_guid, Route, RoutePoint, RouteSummary, Waypoint};

pub const TRACK_HEADER_SIZE: usize = 280;
pub const TRACK_POINT_SIZE: usize = 12;
pub const TRACK_POINTS_PER_CHUNK: usize = 168;

pub const WAYPOINT_SIZE_V2: usize = 72;
pub const WAYPOINTS_PER_CHUNK_V2: usize = 30;

/// Decode a 280-byte Sigma ROX track header (shared by ROX 7.0, ROX 10.0, and ROX 11.0).
pub fn decode_track_header(buf: &[u8]) -> Result<RouteSummary, String> {
    if buf.len() < TRACK_HEADER_SIZE {
        return Err(format!(
            "Track header too short: expected {} bytes, got {}",
            TRACK_HEADER_SIZE,
            buf.len()
        ));
    }

    let name = decode_padded_latin1(&buf[0..65]);
    let download_id = u16::from_le_bytes([buf[66], buf[67]]);
    let distance_cm = u32::from_le_bytes([buf[68], buf[69], buf[70], buf[71]]);
    let distance_m = distance_cm as f64 / 100.0;
    let ascent_m = u16::from_le_bytes([buf[72], buf[73]]);
    let rating = buf[74];
    let description = decode_padded_latin1(&buf[75..246]);
    let point_count = u16::from_le_bytes([buf[246], buf[247]]) as usize;
    let start_lat = i32::from_le_bytes([buf[248], buf[249], buf[250], buf[251]]) as f64 / 1_000_000.0;
    let start_lon = i32::from_le_bytes([buf[252], buf[253], buf[254], buf[255]]) as f64 / 1_000_000.0;

    let mut guid_bytes = [0u8; 16];
    guid_bytes.copy_from_slice(&buf[256..272]);
    let guid = format_guid(&guid_bytes);

    let mut mod_ms: u64 = 0;
    for &b in &buf[272..278] {
        mod_ms = (mod_ms << 8) | (b as u64);
    }

    let descent_m = u16::from_le_bytes([buf[278], buf[279]]);

    Ok(RouteSummary {
        id: download_id.to_string(),
        name,
        description,
        distance_m,
        ascent_m,
        descent_m,
        rating,
        point_count,
        start_lat,
        start_lon,
        guid,
        modified_ms: mod_ms,
    })
}

/// Encode a `Route` into a 280-byte Sigma ROX track header.
pub fn encode_track_header(route: &Route) -> [u8; TRACK_HEADER_SIZE] {
    let mut buf = [0u8; TRACK_HEADER_SIZE];

    // 0..=64: name (up to 65 bytes, zero-padded; byte 65 is routeId low byte)
    encode_padded_latin1(&mut buf[0..65], &route.name);

    // 65..=67: local routeId (24-bit LE; device assigns its own downloadId on upload)
    let route_id: u32 = route.id.parse().unwrap_or(0);
    buf[65] = (route_id & 0xFF) as u8;
    buf[66] = ((route_id >> 8) & 0xFF) as u8;
    buf[67] = ((route_id >> 16) & 0xFF) as u8;

    // 68..=71: distance in cm (u32 LE)
    let dist_cm = (route.distance_m * 100.0).round().clamp(0.0, u32::MAX as f64) as u32;
    buf[68..72].copy_from_slice(&dist_cm.to_le_bytes());

    // 72..=73: uphill in meters (u16 LE)
    buf[72..74].copy_from_slice(&route.ascent_m.to_le_bytes());

    // 74: rating
    buf[74] = route.rating;

    // 75..=245: description (171 bytes)
    encode_padded_latin1(&mut buf[75..246], &route.description);

    // 246..=247: point count (u16 LE)
    let pt_count = route.points.len().min(u16::MAX as usize) as u16;
    buf[246..248].copy_from_slice(&pt_count.to_le_bytes());

    // 248..=255: start lat/lon in microdegrees (i32 LE)
    if let Some(first) = route.points.first() {
        let lat = (first.lat * 1_000_000.0).round() as i32;
        let lon = (first.lon * 1_000_000.0).round() as i32;
        buf[248..252].copy_from_slice(&lat.to_le_bytes());
        buf[252..256].copy_from_slice(&lon.to_le_bytes());
    }

    // 256..=271: 16-byte GUID
    let guid_bytes = parse_guid(&route.guid);
    buf[256..272].copy_from_slice(&guid_bytes);

    // 272..=277: 48-bit big-endian modificationDate (ms since Unix epoch)
    let mod_bytes = route.modified_ms.to_be_bytes();
    buf[272..278].copy_from_slice(&mod_bytes[2..8]);

    // 278..=279: downhill in meters (u16 LE)
    buf[278..280].copy_from_slice(&route.descent_m.to_le_bytes());

    buf
}

/// Decode a 12-byte Sigma ROX track point.
pub fn decode_track_point(buf: &[u8]) -> Result<RoutePoint, String> {
    if buf.len() < TRACK_POINT_SIZE {
        return Err("Track point slice too short".into());
    }
    let lat = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as f64 / 1_000_000.0;
    let lon = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as f64 / 1_000_000.0;
    // Signed altitude in meters (encoded as u16 LE, >50000 => negative via two's complement)
    let raw_alt = u16::from_le_bytes([buf[8], buf[9]]);
    let altitude_m = if raw_alt > 50_000 {
        (raw_alt as i32 - 65_536) as f64
    } else {
        raw_alt as f64
    };
    let waypoint_index = u16::from_le_bytes([buf[10], buf[11]]);

    Ok(RoutePoint {
        lat,
        lon,
        altitude_m,
        waypoint_index,
    })
}

/// Encode a `RoutePoint` into a 12-byte Sigma ROX track point.
pub fn encode_track_point(pt: &RoutePoint) -> [u8; TRACK_POINT_SIZE] {
    let mut buf = [0u8; TRACK_POINT_SIZE];
    let lat = (pt.lat * 1_000_000.0).round() as i32;
    let lon = (pt.lon * 1_000_000.0).round() as i32;
    let alt_i32 = pt.altitude_m.round().clamp(-15_000.0, 50_000.0) as i32;
    let alt_u16 = if alt_i32 < 0 {
        (alt_i32 + 65_536) as u16
    } else {
        alt_i32 as u16
    };
    buf[0..4].copy_from_slice(&lat.to_le_bytes());
    buf[4..8].copy_from_slice(&lon.to_le_bytes());
    buf[8..10].copy_from_slice(&alt_u16.to_le_bytes());
    buf[10..12].copy_from_slice(&pt.waypoint_index.to_le_bytes());
    buf
}

/// Decode a 72-byte ROX 7.0 / ROX 11.0 waypoint record.
pub fn decode_waypoint_v2(buf: &[u8]) -> Result<Waypoint, String> {
    if buf.len() < WAYPOINT_SIZE_V2 {
        return Err("Waypoint slice too short".into());
    }
    let lat = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as f64 / 1_000_000.0;
    let lon = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as f64 / 1_000_000.0;
    let category_id = buf[9];
    let name = decode_padded_latin1(&buf[10..68]);
    let index = u16::from_le_bytes([buf[70], buf[71]]);

    Ok(Waypoint {
        lat,
        lon,
        name,
        category_id,
        index,
    })
}

/// Encode a `Waypoint` into a 72-byte ROX 7.0 / ROX 11.0 waypoint record.
pub fn encode_waypoint_v2(wp: &Waypoint, download_id: u16) -> [u8; WAYPOINT_SIZE_V2] {
    let mut buf = [0u8; WAYPOINT_SIZE_V2];
    let lat = (wp.lat * 1_000_000.0).round() as i32;
    let lon = (wp.lon * 1_000_000.0).round() as i32;
    buf[0..4].copy_from_slice(&lat.to_le_bytes());
    buf[4..8].copy_from_slice(&lon.to_le_bytes());
    buf[8] = 0;
    buf[9] = wp.category_id;
    encode_padded_latin1(&mut buf[10..68], &wp.name);
    buf[68..70].copy_from_slice(&download_id.to_le_bytes());
    buf[70..72].copy_from_slice(&wp.index.to_le_bytes());
    buf
}

pub fn decode_padded_latin1(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(bytes.len());
    bytes[..end]
        .iter()
        .map(|&b| b as char)
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn encode_padded_latin1(dst: &mut [u8], s: &str) {
    dst.fill(0);
    for (i, ch) in s.chars().enumerate() {
        if i >= dst.len() {
            break;
        }
        let code = ch as u32;
        dst[i] = if code <= 0xFF { code as u8 } else { b'?' };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_header_roundtrip() {
        let mut route = Route {
            id: "0".into(),
            name: "Isar Trail".into(),
            description: "Scenic river route".into(),
            distance_m: 42_350.25,
            ascent_m: 612,
            descent_m: 589,
            rating: 5,
            guid: "12345678-9ABC-4DEF-8012-3456789ABCDE".into(),
            modified_ms: 1_735_000_000_123,
            points: vec![
                RoutePoint { lat: 48.135125, lon: 11.581981, altitude_m: 519.0, waypoint_index: 1 },
                RoutePoint { lat: 48.050000, lon: 11.520000, altitude_m: -12.0, waypoint_index: 0 },
            ],
            waypoints: vec![],
        };
        let mut raw = encode_track_header(&route);
        // Simulate device assigning downloadId = 7
        raw[66..68].copy_from_slice(&7u16.to_le_bytes());

        let summary = decode_track_header(&raw).unwrap();
        assert_eq!(summary.id, "7");
        assert_eq!(summary.name, "Isar Trail");
        assert_eq!(summary.description, "Scenic river route");
        assert!((summary.distance_m - 42_350.25).abs() < 0.02);
        assert_eq!(summary.ascent_m, 612);
        assert_eq!(summary.descent_m, 589);
        assert_eq!(summary.rating, 5);
        assert_eq!(summary.point_count, 2);
        assert!((summary.start_lat - 48.135125).abs() < 1e-6);
        assert!((summary.start_lon - 11.581981).abs() < 1e-6);
        assert_eq!(summary.guid, "12345678-9ABC-4DEF-8012-3456789ABCDE");
        assert_eq!(summary.modified_ms, 1_735_000_000_123);

        // Verify track point encoding including negative altitude
        let p0 = decode_track_point(&encode_track_point(&route.points[0])).unwrap();
        assert_eq!(p0.altitude_m, 519.0);
        assert_eq!(p0.waypoint_index, 1);

        let p1 = decode_track_point(&encode_track_point(&route.points[1])).unwrap();
        assert_eq!(p1.altitude_m, -12.0);
        assert_eq!(p1.waypoint_index, 0);

        // Waypoint roundtrip
        route.waypoints.push(Waypoint {
            lat: 48.135125,
            lon: 11.581981,
            name: "Bakery Stop".into(),
            category_id: 3,
            index: 1,
        });
        let wp_raw = encode_waypoint_v2(&route.waypoints[0], 7);
        let wp_dec = decode_waypoint_v2(&wp_raw).unwrap();
        assert_eq!(wp_dec.name, "Bakery Stop");
        assert_eq!(wp_dec.category_id, 3);
        assert_eq!(wp_dec.index, 1);
    }
}
