//! Minimal Garmin FIT Course (`.fit`) encoder and decoder for Sigma USB Mass Storage GPS devices
//! (ROX 11.1 EVO, ROX 4.0, ROX 2.0, ROX 12.0 SPORT, iD.FREE, iD.TRI).

use crate::model::{haversine_m, ActivityPoint, ActivitySummary, Lap, Route, RoutePoint, Waypoint};
use crate::time::clock_ms;

const FIT_EPOCH_OFFSET_SECS: u64 = 631_065_600; // 1989-12-31T00:00:00Z
const SEMICIRCLES_PER_DEG: f64 = 2_147_483_648.0 / 180.0;

// Global FIT message numbers
const MESG_FILE_ID: u16 = 0;
const MESG_SESSION: u16 = 18;
const MESG_LAP: u16 = 19;
const MESG_RECORD: u16 = 20;
const MESG_EVENT: u16 = 21;
const MESG_COURSE: u16 = 31;
const MESG_COURSE_POINT: u16 = 32;
const MESG_ACTIVITY: u16 = 34;

const MANUFACTURER_SIGMA: u16 = 70;

// FIT base type IDs
const BASE_ENUM: u8 = 0x00;
const BASE_SINT8: u8 = 0x01;
const BASE_UINT8: u8 = 0x02;
const BASE_STRING: u8 = 0x07;
const BASE_SINT32: u8 = 0x85;
const BASE_UINT16: u8 = 0x84;
const BASE_UINT32: u8 = 0x86;

/// Compute the Garmin FIT CRC-16 checksum.
pub fn fit_crc16(data: &[u8]) -> u16 {
    const CRC_TABLE: [u16; 16] = [
        0x0000, 0xCC01, 0xD801, 0x1400, 0xF001, 0x3C00, 0x2800, 0xE401, 0xA001, 0x6C00, 0x7800,
        0xB401, 0x5000, 0x9C01, 0x8801, 0x4400,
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
    let fit_time = (route.modified_ms / 1000).saturating_sub(FIT_EPOCH_OFFSET_SECS) as u32;

    // Local msg 0: FileId (0) -> type(0, enum, 1), manufacturer(1, uint16, 2), product(2, uint16, 2), time_created(4, uint32, 4)
    write_def(
        &mut body,
        0,
        MESG_FILE_ID,
        &[(0, 1, BASE_ENUM), (1, 2, BASE_UINT16), (2, 2, BASE_UINT16), (4, 4, BASE_UINT32)],
    );
    body.push(0x00); // data msg local 0
    body.push(6); // file_type = course
    body.extend_from_slice(&MANUFACTURER_SIGMA.to_le_bytes());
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
    write_def(
        &mut body,
        3,
        MESG_EVENT,
        &[(253, 4, BASE_UINT32), (0, 1, BASE_ENUM), (1, 1, BASE_ENUM)],
    );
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

    wrap_fit(&body)
}

/// Add the 14-byte header and the 2-byte CRC around FIT messages.
fn wrap_fit(body: &[u8]) -> Vec<u8> {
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
    full.extend_from_slice(body);
    let file_crc = fit_crc16(&full);
    full.extend_from_slice(&file_crc.to_le_bytes());
    full
}

/// Encode a recorded activity as a FIT Activity (file type = 4). `utc_offset_s` is the device
/// clock's offset from UTC. Without `laps`, the whole activity becomes one lap.
pub fn encode_activity_fit(
    summary: &ActivitySummary,
    segments: &[Vec<ActivityPoint>],
    laps: &[Lap],
    utc_offset_s: i64,
) -> Vec<u8> {
    const ENUM: (u8, u8) = (1, BASE_ENUM);
    const U8: (u8, u8) = (1, BASE_UINT8);
    const S8: (u8, u8) = (1, BASE_SINT8);
    const U16: (u8, u8) = (2, BASE_UINT16);
    const U32: (u8, u8) = (4, BASE_UINT32);
    const S32: (u8, u8) = (4, BASE_SINT32);
    const TIMER: i64 = 0;
    const START: i64 = 0;
    const STOP: i64 = 1;
    const STOP_ALL: i64 = 4;

    // Seconds since the FIT epoch, on the device clock and in UTC.
    let local = |ms: i64| ms.div_euclid(1000) - FIT_EPOCH_OFFSET_SECS as i64;
    let utc = |ms: i64| local(ms) - utc_offset_s;
    let mm_s = |kmh: f64| (kmh / 3.6 * 1000.0).round() as i64;
    let cm = |m: f64| (m * 100.0).round() as i64;

    let start = clock_ms(&summary.start);
    let end = segments
        .iter()
        .flatten()
        .last()
        .map_or(0, |p| p.clock_ms)
        .max(start + summary.elapsed_s as i64 * 1000);
    let (sport, sub_sport) = fit_sport(summary.sport_id);

    let mut w = FitWriter::default();
    // type, manufacturer, product, time_created
    w.message(
        MESG_FILE_ID,
        &[(0, ENUM, 4), (1, U16, MANUFACTURER_SIGMA as i64), (2, U16, 0), (4, U32, utc(start))],
    );

    let whole = [Lap {
        duration_ms: summary.duration_s as i64 * 1000,
        distance_m: summary.distance_m,
        avg_speed_kmh: summary.avg_speed_kmh,
        max_speed_kmh: summary.max_speed_kmh,
        ascent_m: summary.ascent_m,
        descent_m: summary.descent_m,
        calories: summary.calories,
    }];
    let laps = if laps.is_empty() { &whole } else { laps };
    // Messages have to be in the order of time, so laps are written between the records.
    let (mut next_lap, mut lap_start, mut timer) = (0, start, 0);
    let mut write_laps_until = |w: &mut FitWriter, until: i64| {
        while let Some(lap) = laps.get(next_lap) {
            let is_last = next_lap + 1 == laps.len();
            let lap_end = match is_last {
                true => end,
                false => clock_at_timer(segments, start, timer + lap.duration_ms).min(end),
            };
            if lap_end > until {
                break;
            }
            w.message(
                MESG_LAP,
                &[
                    (254, U16, next_lap as i64),
                    (253, U32, utc(lap_end)),
                    (0, ENUM, 9), // event = lap
                    (1, ENUM, STOP),
                    (2, U32, utc(lap_start)),
                    (7, U32, lap_end - lap_start),
                    (8, U32, lap.duration_ms),
                    (9, U32, cm(lap.distance_m)),
                    (11, U16, lap.calories as i64),
                    (13, U16, mm_s(lap.avg_speed_kmh)),
                    (14, U16, mm_s(lap.max_speed_kmh)),
                    (21, U16, lap.ascent_m as i64),
                    (22, U16, lap.descent_m as i64),
                    (24, ENUM, if is_last { 7 } else { 0 }), // session end or manual
                    (25, ENUM, sport),
                ],
            );
            next_lap += 1;
            lap_start = lap_end;
            timer += lap.duration_ms;
        }
    };

    let event = |w: &mut FitWriter, ms: i64, event_type: i64| {
        w.message(MESG_EVENT, &[(253, U32, utc(ms)), (0, ENUM, TIMER), (1, ENUM, event_type)]);
    };
    event(&mut w, start, START);
    for (i, segment) in segments.iter().enumerate() {
        if i > 0 {
            write_laps_until(&mut w, segment[0].clock_ms);
            event(&mut w, segment[0].clock_ms, START);
        }
        for p in segment {
            write_laps_until(&mut w, p.clock_ms);
            // timestamp, position, altitude, distance, speed, temperature, heart rate, cadence
            w.message(
                MESG_RECORD,
                &[
                    (253, U32, utc(p.clock_ms)),
                    (0, S32, deg_to_semicircles(p.lat) as i64),
                    (1, S32, deg_to_semicircles(p.lon) as i64),
                    (2, U16, ((p.altitude_m + 500.0) * 5.0).round() as i64),
                    (5, U32, cm(p.distance_m)),
                    (6, U16, mm_s(p.speed_kmh)),
                    (13, S8, p.temperature_c.round() as i64),
                    (3, U8, p.heart_rate.unwrap_or(0xFF) as i64),
                    (4, U8, p.cadence.unwrap_or(0xFF) as i64),
                ],
            );
        }
        if i + 1 < segments.len() {
            event(&mut w, segment.last().unwrap().clock_ms, STOP_ALL);
        }
    }
    event(&mut w, end, STOP_ALL);

    write_laps_until(&mut w, end);

    w.message(
        MESG_SESSION,
        &[
            (254, U16, 0),
            (253, U32, utc(end)),
            (0, ENUM, 8), // event = session
            (1, ENUM, STOP),
            (2, U32, utc(start)),
            (5, ENUM, sport),
            (6, ENUM, sub_sport),
            (7, U32, end - start),
            (8, U32, summary.duration_s as i64 * 1000),
            (9, U32, cm(summary.distance_m)),
            (11, U16, summary.calories as i64),
            (14, U16, mm_s(summary.avg_speed_kmh)),
            (15, U16, mm_s(summary.max_speed_kmh)),
            (22, U16, summary.ascent_m as i64),
            (23, U16, summary.descent_m as i64),
            (25, U16, 0),
            (26, U16, laps.len() as i64),
            (28, ENUM, 0), // trigger = activity end
            (57, S8, summary.avg_temperature_c.round() as i64),
            (58, S8, summary.max_temperature_c.round() as i64),
        ],
    );
    // timestamp, total timer time, sessions, type, event, event type, local timestamp
    w.message(
        MESG_ACTIVITY,
        &[
            (253, U32, utc(end)),
            (0, U32, summary.duration_s as i64 * 1000),
            (1, U16, 1),
            (2, ENUM, 0),
            (3, ENUM, 26),
            (4, ENUM, STOP),
            (5, U32, local(end)),
        ],
    );
    wrap_fit(&w.body)
}

/// Clock reading at which the given riding time was reached.
fn clock_at_timer(segments: &[Vec<ActivityPoint>], start: i64, timer_ms: i64) -> i64 {
    match segments.iter().flatten().take_while(|p| p.timer_ms <= timer_ms).last() {
        Some(p) => p.clock_ms + timer_ms - p.timer_ms,
        None => start + timer_ms,
    }
}

/// FIT sport and sub-sport for a SIGMA sport ID.
fn fit_sport(sigma_id: u8) -> (i64, i64) {
    match sigma_id {
        1 => (2, 7),         // road
        2 | 21 => (2, 8),    // mountain
        3 | 25 => (2, 0),    // cycling
        4 => (1, 0),         // running
        5 => (11, 0),        // walking
        6 => (17, 0),        // hiking
        7 => (1, 1),         // treadmill
        9 => (5, 0),         // swimming
        10 => (2, 6),        // indoor cycling
        12 => (30, 0),       // inline skating
        13 => (13, 0),       // alpine skiing
        14 => (14, 0),       // snowboarding
        18 | 23 => (21, 28), // e-bike
        19 => (2, 29),       // BMX
        20 => (2, 11),       // cyclocross
        22 => (2, 46),       // gravel
        24 => (21, 47),      // e-mountain bike
        _ => (0, 0),
    }
}

/// Writes FIT messages, defining each kind of message the first time it is used.
#[derive(Default)]
struct FitWriter {
    body: Vec<u8>,
    defined: Vec<u16>,
}

impl FitWriter {
    /// Fields are (number, (size, base type), value). Values are limited to the range of
    /// their type. A message always needs the same fields.
    fn message(&mut self, global_num: u16, fields: &[(u8, (u8, u8), i64)]) {
        let local = self.defined.iter().position(|&d| d == global_num).unwrap_or_else(|| {
            let defs: Vec<_> =
                fields.iter().map(|&(num, (size, base), _)| (num, size, base)).collect();
            write_def(&mut self.body, self.defined.len() as u8, global_num, &defs);
            self.defined.push(global_num);
            self.defined.len() - 1
        });
        self.body.push(local as u8);
        for &(_, (size, base), value) in fields {
            let (min, max) = match base {
                BASE_SINT8 => (i8::MIN as i64, i8::MAX as i64),
                BASE_SINT32 => (i32::MIN as i64, i32::MAX as i64),
                _ => (0, (1i64 << (size * 8)) - 1),
            };
            let bytes = value.clamp(min, max).to_le_bytes();
            self.body.extend_from_slice(&bytes[..size as usize]);
        }
    }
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
            defs[local] = Some(MesgDef { global_num, big_endian, fields, dev_size });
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
        distance_m =
            points.windows(2).map(|w| haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon)).sum();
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
    if be {
        u16::from_be_bytes([b[0], b[1]])
    } else {
        u16::from_le_bytes([b[0], b[1]])
    }
}

fn read_u32(b: &[u8], be: bool) -> u32 {
    if be {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    } else {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }
}

fn read_i32(b: &[u8], be: bool) -> i32 {
    if be {
        i32::from_be_bytes([b[0], b[1], b[2], b[3]])
    } else {
        i32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }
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
    fn writes_activity() {
        use crate::protocol::activity_codec::tests::{
            sample_header, sample_lap, sample_marker, sample_record,
        };
        use crate::protocol::activity_codec::{decode_laps, decode_log_header, decode_log_records};
        let summary = decode_log_header(&sample_header(204), 1).unwrap();
        let raw = [
            sample_record(48, 4),
            sample_record(48, 4),
            sample_marker(5, 16),
            sample_marker(6, 30),
            sample_record(48, 4),
        ]
        .concat();
        let segments = decode_log_records(&raw, 48, &summary.start).unwrap();
        // The first lap ends 2 s after the first record, 7.1 s into the ride.
        let laps = decode_laps(&[sample_lap(71, 3000), sample_lap(82, 4650)].concat());
        let fit = encode_activity_fit(&summary, &segments, &laps, 7200);

        assert_eq!(fit_crc16(&fit), 0);
        assert_eq!(&fit[8..12], b".FIT");
        let route = decode_course_fit(&fit, "x").unwrap();
        assert_eq!(route.points.len(), 3);
        assert_eq!((route.points[0].lat.round(), route.points[0].altitude_m), (50.0, -3.0));

        let start = clock_ms(&summary.start);
        assert_eq!(clock_at_timer(&segments, start, 7100), start + 7100);
        assert_eq!(clock_at_timer(&segments, start, 1000), start + 1000);
        // 2 s after the last record, which followed the pause.
        assert_eq!(clock_at_timer(&segments, start, 17_300) - segments[1][0].clock_ms, 2000);
        // Start time in UTC: 2024-05-01 08:15:20.
        let created = 1_714_551_320 - FIT_EPOCH_OFFSET_SECS as u32;
        assert!(fit.windows(4).any(|b| b == created.to_le_bytes()));
        // Without laps there is still one, and an activity without positions is still valid.
        assert_eq!(fit_crc16(&encode_activity_fit(&summary, &[], &[], 0)), 0);
    }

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
