//! Minimal Garmin FIT Course (`.fit`) encoder and decoder for Sigma USB Mass Storage GPS devices
//! (ROX 11.1 EVO, ROX 4.0, ROX 2.0, ROX 12.0 SPORT, iD.FREE, iD.TRI).

use crate::model::{haversine_m, Route, RoutePoint, Waypoint};

const FIT_EPOCH_OFFSET_SECS: u64 = 631_065_600; // 1989-12-31T00:00:00Z
const SEMICIRCLES_PER_DEG: f64 = 2_147_483_648.0 / 180.0;

// Global FIT message numbers
const MESG_FILE_ID: u16 = 0;
const MESG_LAP: u16 = 19;
const MESG_RECORD: u16 = 20;
const MESG_EVENT: u16 = 21;
const MESG_COURSE: u16 = 31;
const MESG_COURSE_POINT: u16 = 32;

// FIT base type IDs
const BASE_ENUM: u8 = 0x00;
const BASE_STRING: u8 = 0x07;
const BASE_SINT32: u8 = 0x85;
const BASE_UINT16: u8 = 0x84;
const BASE_UINT32: u8 = 0x86;

/// Compute the Garmin FIT CRC-16 checksum.
pub fn fit_crc16(data: &[u8]) -> u16 {
    const CRC_TABLE: [u16; 16] = [
        0x0000, 0xCC01, 0xD801, 0x1400, 0xF001, 0x3C00, 0x2800, 0xE401,
        0xA001, 0x6C00, 0x7800, 0xB401, 0x5000, 0x9C01, 0x8801, 0x4400,
    ];
    let mut crc: u16 = 0;
    for &byte in data {
        let tmp = CRC_TABLE[(crc & 0x0F) as usize];
        crc = (crc >> 4) & 0x0FFF;
        crc = crc ^ tmp ^ CRC_TABLE[(byte & 0x0F) as usize];

        let tmp = CRC_TABLE[(crc & 0x0F) as usize];
        crc = (crc >> 4) & 0x0FFF;
        crc = crc ^ tmp ^ CRC_TABLE[((byte >> 4) & 0x0F) as usize];
    }
    crc
}

/// Encode a `Route` into a standard FIT Course (file type = 6) byte vector.
pub fn encode_course_fit(route: &Route) -> Vec<u8> {
    let mut body = Vec::with_capacity(route.points.len() * 24 + 512);
    let fit_time = (route.modified_ms / 1000)
        .saturating_sub(FIT_EPOCH_OFFSET_SECS) as u32;

    // Local msg 0: FileId (0) -> type(0, enum, 1), manufacturer(1, uint16, 2), product(2, uint16, 2), time_created(4, uint32, 4)
    write_def(&mut body, 0, MESG_FILE_ID, &[(0, 1, BASE_ENUM), (1, 2, BASE_UINT16), (2, 2, BASE_UINT16), (4, 4, BASE_UINT32)]);
    body.push(0x00); // data msg local 0
    body.push(6); // file_type = course
    body.extend_from_slice(&70u16.to_le_bytes()); // manufacturer = Sigma Sport (70)
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&fit_time.to_le_bytes());

    // Local msg 1: Course (31) -> name(5, string, 32), sport(4, enum, 1)
    write_def(&mut body, 1, MESG_COURSE, &[(5, 32, BASE_STRING), (4, 1, BASE_ENUM)]);
    body.push(0x01);
    write_fixed_str(&mut body, &route.name, 32);
    body.push(2); // cycling

    // Local msg 2: Lap (19) -> start_pos_lat(3), start_pos_lon(4), end_pos_lat(5), end_pos_lon(6),
    //   total_distance(9, cm), total_ascent(21), total_descent(22)
    if let (Some(first), Some(last)) = (route.points.first(), route.points.last()) {
        write_def(
            &mut body,
            2,
            MESG_LAP,
            &[
                (3, 4, BASE_SINT32),
                (4, 4, BASE_SINT32),
                (5, 4, BASE_SINT32),
                (6, 4, BASE_SINT32),
                (9, 4, BASE_UINT32),
                (21, 2, BASE_UINT16),
                (22, 2, BASE_UINT16),
            ],
        );
        body.push(0x02);
        body.extend_from_slice(&deg_to_semicircles(first.lat).to_le_bytes());
        body.extend_from_slice(&deg_to_semicircles(first.lon).to_le_bytes());
        body.extend_from_slice(&deg_to_semicircles(last.lat).to_le_bytes());
        body.extend_from_slice(&deg_to_semicircles(last.lon).to_le_bytes());
        let dist_cm = (route.distance_m * 100.0).round().clamp(0.0, u32::MAX as f64) as u32;
        body.extend_from_slice(&dist_cm.to_le_bytes());
        body.extend_from_slice(&route.ascent_m.to_le_bytes());
        body.extend_from_slice(&route.descent_m.to_le_bytes());
    }

    // Local msg 3: Event (21) -> timestamp(253), event(0), event_type(1)
    write_def(&mut body, 3, MESG_EVENT, &[(253, 4, BASE_UINT32), (0, 1, BASE_ENUM), (1, 1, BASE_ENUM)]);
    body.push(0x03);
    body.extend_from_slice(&fit_time.to_le_bytes());
    body.push(0); // timer
    body.push(0); // start

    // Local msg 4: Record (20) -> timestamp(253), lat(0), lon(1), altitude(2, (m+500)*5), distance(5, cm)
    write_def(
        &mut body,
        4,
        MESG_RECORD,
        &[
            (253, 4, BASE_UINT32),
            (0, 4, BASE_SINT32),
            (1, 4, BASE_SINT32),
            (2, 2, BASE_UINT16),
            (5, 4, BASE_UINT32),
        ],
    );
    let mut cum_dist_m = 0.0_f64;
    for (i, pt) in route.points.iter().enumerate() {
        if i > 0 {
            let prev = &route.points[i - 1];
            cum_dist_m += haversine_m(prev.lat, prev.lon, pt.lat, pt.lon);
        }
        body.push(0x04);
        body.extend_from_slice(&(fit_time.wrapping_add(i as u32)).to_le_bytes());
        body.extend_from_slice(&deg_to_semicircles(pt.lat).to_le_bytes());
        body.extend_from_slice(&deg_to_semicircles(pt.lon).to_le_bytes());
        let fit_alt = ((pt.altitude_m + 500.0) * 5.0).round().clamp(0.0, 65534.0) as u16;
        body.extend_from_slice(&fit_alt.to_le_bytes());
        let dist_cm = (cum_dist_m * 100.0).round().clamp(0.0, u32::MAX as f64) as u32;
        body.extend_from_slice(&dist_cm.to_le_bytes());
    }

    // Local msg 5: CoursePoint (32) -> position_lat(2), position_lon(3), name(6, string, 32)
    if !route.waypoints.is_empty() {
        write_def(
            &mut body,
            5,
            MESG_COURSE_POINT,
            &[(2, 4, BASE_SINT32), (3, 4, BASE_SINT32), (6, 32, BASE_STRING)],
        );
        for wp in &route.waypoints {
            body.push(0x05);
            body.extend_from_slice(&deg_to_semicircles(wp.lat).to_le_bytes());
            body.extend_from_slice(&deg_to_semicircles(wp.lon).to_le_bytes());
            write_fixed_str(&mut body, &wp.name, 32);
        }
    }

    // Stop event
    body.push(0x03);
    body.extend_from_slice(&(fit_time.wrapping_add(route.points.len() as u32)).to_le_bytes());
    body.push(0); // timer
    body.push(4); // stop_all

    // 14-byte FIT header + body + 2-byte CRC
    let mut header = Vec::with_capacity(14);
    header.push(14); // header size
    header.push(0x20); // protocol version 2.0
    header.extend_from_slice(&2100u16.to_le_bytes()); // profile version
    header.extend_from_slice(&(body.len() as u32).to_le_bytes());
    header.extend_from_slice(b".FIT");
    let hdr_crc = fit_crc16(&header);
    header.extend_from_slice(&hdr_crc.to_le_bytes());

    let mut full = Vec::with_capacity(header.len() + body.len() + 2);
    full.extend_from_slice(&header);
    full.extend_from_slice(&body);
    let file_crc = fit_crc16(&full);
    full.extend_from_slice(&file_crc.to_le_bytes());
    full
}

/// Decode a FIT Course (or Activity) file into a `Route`.
pub fn decode_course_fit(data: &[u8], fallback_name: &str) -> Result<Route, String> {
    if data.len() < 14 {
        return Err("FIT file too short".into());
    }
    let hdr_size = data[0] as usize;
    if hdr_size < 12 || data.len() < hdr_size + 2 || &data[8..12] != b".FIT" {
        return Err("Invalid FIT header".into());
    }
    let data_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let end = (hdr_size + data_size).min(data.len());

    #[derive(Clone)]
    struct MesgDef {
        global_num: u16,
        big_endian: bool,
        fields: Vec<(u8, usize, u8)>,
        dev_size: usize,
    }

    let mut defs: [Option<MesgDef>; 16] = Default::default();
    let mut pos = hdr_size;

    let mut name = String::new();
    let mut distance_m = 0.0_f64;
    let mut ascent_m: u16 = 0;
    let mut descent_m: u16 = 0;
    let mut points = Vec::new();
    let mut waypoints = Vec::new();

    while pos < end {
        let header = data[pos];
        pos += 1;

        if (header & 0x80) != 0 {
            // Compressed timestamp data message
            let local = ((header >> 5) & 0x03) as usize;
            let Some(def) = defs[local].as_ref() else {
                return Err(format!("Undefined local FIT message {}", local));
            };
            let msg_size: usize = def.fields.iter().map(|f| f.1).sum::<usize>() + def.dev_size;
            if pos + msg_size > end {
                break;
            }
            parse_fit_data_msg(
                def.global_num,
                def.big_endian,
                &def.fields,
                &data[pos..pos + msg_size],
                &mut name,
                &mut distance_m,
                &mut ascent_m,
                &mut descent_m,
                &mut points,
                &mut waypoints,
            );
            pos += msg_size;
        } else if (header & 0x40) != 0 {
            // Definition message
            let has_dev = (header & 0x20) != 0;
            let local = (header & 0x0F) as usize;
            if pos + 5 > end {
                break;
            }
            let _reserved = data[pos];
            let arch = data[pos + 1];
            let big_endian = arch != 0;
            let global_num = if big_endian {
                u16::from_be_bytes([data[pos + 2], data[pos + 3]])
            } else {
                u16::from_le_bytes([data[pos + 2], data[pos + 3]])
            };
            let num_fields = data[pos + 4] as usize;
            pos += 5;

            let mut fields = Vec::with_capacity(num_fields);
            for _ in 0..num_fields {
                if pos + 3 > end {
                    break;
                }
                fields.push((data[pos], data[pos + 1] as usize, data[pos + 2]));
                pos += 3;
            }
            let mut dev_size = 0usize;
            if has_dev && pos < end {
                let num_dev = data[pos] as usize;
                pos += 1;
                for _ in 0..num_dev {
                    if pos + 3 > end {
                        break;
                    }
                    dev_size += data[pos + 1] as usize;
                    pos += 3;
                }
            }
            defs[local] = Some(MesgDef {
                global_num,
                big_endian,
                fields,
                dev_size,
            });
        } else {
            // Normal data message
            let local = (header & 0x0F) as usize;
            let Some(def) = defs[local].as_ref() else {
                return Err(format!("Undefined local FIT message {}", local));
            };
            let msg_size: usize = def.fields.iter().map(|f| f.1).sum::<usize>() + def.dev_size;
            if pos + msg_size > end {
                break;
            }
            parse_fit_data_msg(
                def.global_num,
                def.big_endian,
                &def.fields,
                &data[pos..pos + msg_size],
                &mut name,
                &mut distance_m,
                &mut ascent_m,
                &mut descent_m,
                &mut points,
                &mut waypoints,
            );
            pos += msg_size;
        }
    }

    if name.is_empty() {
        name = fallback_name.to_string();
    }

    if distance_m <= 0.0 && points.len() >= 2 {
        distance_m = points
            .windows(2)
            .map(|w| haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon))
            .sum();
    }

    Ok(Route {
        id: String::new(),
        name,
        description: String::new(),
        distance_m,
        ascent_m,
        descent_m,
        rating: 0,
        guid: String::new(),
        modified_ms: 0,
        points,
        waypoints,
    })
}

#[allow(clippy::too_many_arguments)]
fn parse_fit_data_msg<T>(
    global_num: u16,
    big_endian: bool,
    fields: &[T],
    payload: &[u8],
    name: &mut String,
    distance_m: &mut f64,
    ascent_m: &mut u16,
    descent_m: &mut u16,
    points: &mut Vec<RoutePoint>,
    waypoints: &mut Vec<Waypoint>,
) where
    T: FitFieldLike,
{
    let mut off = 0usize;
    let mut lat: Option<f64> = None;
    let mut lon: Option<f64> = None;
    let mut alt: Option<f64> = None;
    let mut enh_alt: Option<f64> = None;
    let mut cp_name = String::new();

    for f in fields {
        let slice = &payload[off..off + f.size()];
        off += f.size();
        match (global_num, f.num()) {
            (MESG_COURSE, 5) => {
                let s = read_cstr(slice);
                if !s.is_empty() {
                    *name = s;
                }
            }
            (MESG_LAP, 9) if slice.len() == 4 => {
                let v = read_u32(slice, big_endian);
                if v != u32::MAX {
                    *distance_m = v as f64 / 100.0;
                }
            }
            (MESG_LAP, 21) if slice.len() == 2 => {
                let v = read_u16(slice, big_endian);
                if v != u16::MAX {
                    *ascent_m = v;
                }
            }
            (MESG_LAP, 22) if slice.len() == 2 => {
                let v = read_u16(slice, big_endian);
                if v != u16::MAX {
                    *descent_m = v;
                }
            }
            (MESG_RECORD, 0) if slice.len() == 4 => {
                let v = read_i32(slice, big_endian);
                if v != i32::MAX {
                    lat = Some(semicircles_to_deg(v));
                }
            }
            (MESG_RECORD, 1) if slice.len() == 4 => {
                let v = read_i32(slice, big_endian);
                if v != i32::MAX {
                    lon = Some(semicircles_to_deg(v));
                }
            }
            (MESG_RECORD, 2) if slice.len() == 2 => {
                let v = read_u16(slice, big_endian);
                if v != u16::MAX {
                    alt = Some((v as f64 / 5.0) - 500.0);
                }
            }
            (MESG_RECORD, 78) if slice.len() == 4 => {
                let v = read_u32(slice, big_endian);
                if v != u32::MAX {
                    enh_alt = Some((v as f64 / 5.0) - 500.0);
                }
            }
            (MESG_COURSE_POINT, 2) if slice.len() == 4 => {
                let v = read_i32(slice, big_endian);
                if v != i32::MAX {
                    lat = Some(semicircles_to_deg(v));
                }
            }
            (MESG_COURSE_POINT, 3) if slice.len() == 4 => {
                let v = read_i32(slice, big_endian);
                if v != i32::MAX {
                    lon = Some(semicircles_to_deg(v));
                }
            }
            (MESG_COURSE_POINT, 6) => {
                cp_name = read_cstr(slice);
            }
            _ => {}
        }
    }

    if global_num == MESG_RECORD {
        if let (Some(la), Some(lo)) = (lat, lon) {
            points.push(RoutePoint {
                lat: la,
                lon: lo,
                altitude_m: enh_alt.or(alt).unwrap_or(0.0),
                waypoint_index: 0,
            });
        }
    } else if global_num == MESG_COURSE_POINT {
        if let (Some(la), Some(lo)) = (lat, lon) {
            let idx = (waypoints.len() + 1) as u16;
            waypoints.push(Waypoint {
                lat: la,
                lon: lo,
                name: cp_name,
                category_id: 0,
                index: idx,
            });
        }
    }
}

trait FitFieldLike {
    fn num(&self) -> u8;
    fn size(&self) -> usize;
}

impl FitFieldLike for (u8, usize, u8) {
    fn num(&self) -> u8 {
        self.0
    }
    fn size(&self) -> usize {
        self.1
    }
}

fn write_def(buf: &mut Vec<u8>, local: u8, global_num: u16, fields: &[(u8, u8, u8)]) {
    buf.push(0x40 | (local & 0x0F));
    buf.push(0x00); // reserved
    buf.push(0x00); // little-endian
    buf.extend_from_slice(&global_num.to_le_bytes());
    buf.push(fields.len() as u8);
    for &(num, size, base_type) in fields {
        buf.push(num);
        buf.push(size);
        buf.push(base_type);
    }
}

fn write_fixed_str(buf: &mut Vec<u8>, s: &str, len: usize) {
    let bytes = s.as_bytes();
    let copy_len = bytes.len().min(len.saturating_sub(1));
    buf.extend_from_slice(&bytes[..copy_len]);
    for _ in copy_len..len {
        buf.push(0);
    }
}

fn read_cstr(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).trim().to_string()
}

fn read_u16(b: &[u8], be: bool) -> u16 {
    if be { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) }
}

fn read_u32(b: &[u8], be: bool) -> u32 {
    if be { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) }
}

fn read_i32(b: &[u8], be: bool) -> i32 {
    if be { i32::from_be_bytes([b[0], b[1], b[2], b[3]]) } else { i32::from_le_bytes([b[0], b[1], b[2], b[3]]) }
}

fn deg_to_semicircles(deg: f64) -> i32 {
    (deg * SEMICIRCLES_PER_DEG).round() as i32
}

fn semicircles_to_deg(sc: i32) -> f64 {
    sc as f64 / SEMICIRCLES_PER_DEG
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_course_roundtrip() {
        let mut route = Route {
            id: "1".into(),
            name: "Black Forest".into(),
            description: String::new(),
            distance_m: 1520.0,
            ascent_m: 140,
            descent_m: 95,
            rating: 0,
            guid: String::new(),
            modified_ms: 1_700_000_000_000,
            points: vec![
                RoutePoint { lat: 48.100000, lon: 8.200000, altitude_m: 710.0, waypoint_index: 1 },
                RoutePoint { lat: 48.105000, lon: 8.210000, altitude_m: 750.0, waypoint_index: 0 },
            ],
            waypoints: vec![Waypoint {
                lat: 48.100000,
                lon: 8.200000,
                name: "Summit".into(),
                category_id: 0,
                index: 1,
            }],
        };
        route.finalize_for_upload(2000);

        let bytes = encode_course_fit(&route);
        let decoded = decode_course_fit(&bytes, "fallback").expect("fit decode");
        assert_eq!(decoded.name, "Black Forest");
        assert_eq!(decoded.points.len(), 2);
        assert!((decoded.points[0].lat - 48.1).abs() < 1e-5);
        assert!((decoded.points[1].altitude_m - 750.0).abs() < 0.5);
        assert_eq!(decoded.waypoints.len(), 1);
        assert_eq!(decoded.waypoints[0].name, "Summit");
    }
}
